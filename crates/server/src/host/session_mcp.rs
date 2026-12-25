//! Session-scoped MCP server status, toggle/reconnect controls, and MCP Apps
//! `ui://` resource reading with CSP domain sanitization.

use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::{OnceLock, RwLock},
    time::Duration,
};

use application::ApplicationError;
use deployment::Deployment;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

const MCP_APP_RESOURCE_READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_MCP_APP_HTML_BYTES: usize = 2 * 1024 * 1024;

static SESSION_DISABLED_SERVERS: OnceLock<RwLock<HashMap<Uuid, HashSet<String>>>> = OnceLock::new();

fn disabled_servers_map() -> &'static RwLock<HashMap<Uuid, HashSet<String>>> {
    SESSION_DISABLED_SERVERS.get_or_init(|| RwLock::new(HashMap::new()))
}

pub fn session_disabled_servers(conversation_id: Uuid) -> HashSet<String> {
    disabled_servers_map()
        .read()
        .ok()
        .and_then(|map| map.get(&conversation_id).cloned())
        .unwrap_or_default()
}

pub fn set_session_server_enabled(conversation_id: Uuid, server_name: &str, enabled: bool) {
    let key = server_name.trim().to_string();
    if key.is_empty() {
        return;
    }
    if let Ok(mut map) = disabled_servers_map().write() {
        let entry = map.entry(conversation_id).or_default();
        if enabled {
            entry.remove(&key);
            if entry.is_empty() {
                map.remove(&conversation_id);
            }
        } else {
            entry.insert(key);
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionMcpStatusArgs {
    #[serde(alias = "conversation_id", alias = "sessionId", alias = "session_id")]
    conversation_id: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionMcpToggleArgs {
    #[serde(alias = "conversation_id", alias = "sessionId", alias = "session_id")]
    conversation_id: Uuid,
    #[serde(alias = "server_name", alias = "name")]
    server_name: String,
    enabled: bool,
    #[serde(default, alias = "plugin_id")]
    plugin_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionMcpReconnectArgs {
    #[serde(alias = "conversation_id", alias = "sessionId", alias = "session_id")]
    conversation_id: Uuid,
    #[serde(alias = "server_name", alias = "name")]
    server_name: String,
    #[serde(default)]
    source: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionMcpReadResourceArgs {
    #[serde(default, alias = "conversation_id", alias = "sessionId", alias = "session_id")]
    conversation_id: Option<Uuid>,
    #[serde(alias = "server_name", alias = "server")]
    server_name: String,
    #[serde(alias = "resource_uri", alias = "uri")]
    resource_uri: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMcpServerView {
    pub name: String,
    pub display_name: String,
    pub source: String,
    pub transport: String,
    pub status: String,
    pub enabled: bool,
    pub tool_count: usize,
    pub tools: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMcpStatusReport {
    pub conversation_id: Uuid,
    pub servers: Vec<SessionMcpServerView>,
    pub connected_count: usize,
    pub total_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SanitizedMcpAppCsp {
    #[serde(default)]
    pub connect_domains: Vec<String>,
    #[serde(default)]
    pub resource_domains: Vec<String>,
    #[serde(default)]
    pub frame_domains: Vec<String>,
    #[serde(default)]
    pub base_uri_domains: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMcpAppResource {
    pub uri: String,
    pub mime_type: String,
    pub html: String,
    pub csp: SanitizedMcpAppCsp,
    pub prefers_border: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

fn unwrap_request(args: Value) -> Value {
    if let Some(inner) = args.get("request")
        && inner.is_object()
    {
        return inner.clone();
    }
    args
}

async fn build_status_report(
    domains: &ServerApplicationDomains,
    conversation_id: Uuid,
) -> Result<SessionMcpStatusReport, ApplicationError> {
    let disabled_set = session_disabled_servers(conversation_id);
    let mut servers = Vec::new();

    if let Ok(plugins) = domains.plugin_control_plane.catalog().await {
        let host_collaboration_enabled = domains
            .deployment
            .config()
            .read()
            .await
            .multi_agent_enabled;
        let binary_runnable = |binary_id: &str| {
            utils::host_bin::locate_runnable_host_family_binary(binary_id).is_some()
        };
        let mut report = plugins::with_host_collaboration_mcp(
            plugins::plugin_mcp_status_report(&plugins, binary_runnable),
            host_collaboration_enabled,
            binary_runnable,
        );
        if let Some(service) = delegation::DelegationService::current() {
            report.listening = service.is_listening().await;
        }
        for plugin in report.plugins {
            let session_disabled = disabled_set.contains(&plugin.plugin_id);
            let enabled = plugin.enabled && !session_disabled;
            let status = if !enabled {
                "disabled"
            } else {
                match plugin.connection.as_str() {
                    "running" => "connected",
                    "unavailable" => "failed",
                    "stopped" => "stopped",
                    "disabled" => "disabled",
                    other => other,
                }
            };
            let tools: Vec<String> = plugin
                .servers
                .iter()
                .flat_map(|s| s.tools.iter().map(|t| t.name.clone()))
                .collect();
            let tool_count = tools.len();
            servers.push(SessionMcpServerView {
                name: plugin.plugin_id.clone(),
                display_name: plugin.name,
                source: "plugin".to_string(),
                transport: "plugin".to_string(),
                status: status.to_string(),
                enabled,
                tool_count,
                tools,
                url: None,
                error: None,
                plugin_id: Some(plugin.plugin_id),
            });
        }
    }

    let local_servers = tokio::task::spawn_blocking(|| {
        services::services::mcp::scan_local_sync().unwrap_or_default()
    })
    .await
    .unwrap_or_default();

    for server in local_servers {
        let lower = server.id.to_ascii_lowercase();
        if lower.starts_with("dimo-") && lower.ends_with("-mcp") {
            continue;
        }
        let spec = server.spec.as_object();
        let transport = spec
            .and_then(|s| s.get("type"))
            .and_then(Value::as_str)
            .map(|t| t.trim().to_ascii_lowercase())
            .unwrap_or_else(|| {
                if spec.and_then(|s| s.get("url")).is_some() {
                    "http".to_string()
                } else {
                    "stdio".to_string()
                }
            });
        let url = spec
            .and_then(|s| s.get("url"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let config_disabled = spec
            .and_then(|s| s.get("disabled"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let enabled = !config_disabled && !disabled_set.contains(&server.id);
        let status = if !enabled { "disabled" } else { "connected" };

        servers.push(SessionMcpServerView {
            name: server.id.clone(),
            display_name: server.id,
            source: "local".to_string(),
            transport,
            status: status.to_string(),
            enabled,
            tool_count: 0,
            tools: Vec::new(),
            url,
            error: None,
            plugin_id: None,
        });
    }

    let connected_count = servers
        .iter()
        .filter(|item| item.status == "connected")
        .count();
    let total_count = servers.len();
    Ok(SessionMcpStatusReport {
        conversation_id,
        servers,
        connected_count,
        total_count,
    })
}

pub(crate) async fn status(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let input: SessionMcpStatusArgs = parse(unwrap_request(args))?;
    let report = build_status_report(domains, input.conversation_id).await?;
    serialize(report)
}

async fn mark_conversation_agent_stale(domains: &ServerApplicationDomains, conversation_id: Uuid) {
    if let Ok(Some(session)) =
        db::models::session::Session::find_by_id(domains.writer_pool(), conversation_id).await
        && let Some(exec) = session.executor.as_deref()
        && let Ok(agent_id) = agents::AgentId::parse(exec)
    {
        domains
            .conversations
            .agent_runtime
            .mark_agent_sessions_config_stale(&agent_id, "session_mcp_changed")
            .await;
    }
}

pub(crate) async fn toggle_server(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let input: SessionMcpToggleArgs = parse(unwrap_request(args))?;
    let server_key = input.plugin_id.as_deref().unwrap_or(&input.server_name);
    set_session_server_enabled(input.conversation_id, server_key, input.enabled);
    mark_conversation_agent_stale(domains, input.conversation_id).await;
    let report = build_status_report(domains, input.conversation_id).await?;
    serialize(report)
}

pub(crate) async fn reconnect_server(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let input: SessionMcpReconnectArgs = parse(unwrap_request(args))?;
    if input.source.as_deref() == Some("plugin")
        && let Some(service) = delegation::DelegationService::current()
    {
        let _ = service.ensure_running().await;
    } else {
        set_session_server_enabled(input.conversation_id, &input.server_name, true);
        mark_conversation_agent_stale(domains, input.conversation_id).await;
    }
    let report = build_status_report(domains, input.conversation_id).await?;
    serialize(report)
}

/// Validates that an MCP App resource URI uses the `ui://` scheme.
pub fn validate_mcp_app_resource_uri(uri: &str) -> Result<String, ApplicationError> {
    let trimmed = uri.trim();
    if !trimmed.starts_with("ui://") || trimmed.len() <= 5 || trimmed.contains(char::is_whitespace) {
        return Err(ApplicationError::bad_request(format!(
            "Invalid MCP App resource URI `{trimmed}`: must be a valid `ui://` URI"
        )));
    }
    Ok(trimmed.to_string())
}

fn is_disallowed_csp_host(host: &str) -> bool {
    let lower = host.trim().to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower == "0.0.0.0"
        || lower == "*"
    {
        return true;
    }
    // Reject overly broad wildcard TLDs like `*.com` or `*.org` (must have >= 2 labels after `*.`).
    if let Some(rest) = lower.strip_prefix("*.") {
        if rest.split('.').count() < 2 {
            return true;
        }
        return is_disallowed_csp_host(rest);
    }
    let unbracketed = lower.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
            }
            IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified(),
        };
    }
    false
}

/// Sanitizes an MCP App CSP domain list, keeping only safe `https://` / `wss://`
/// origins and non-loopback, non-private, non-wildcard-TLD hostnames.
pub fn sanitize_csp_domains(raw: Option<&Value>) -> Vec<String> {
    let Some(items) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(s) = item.as_str().map(str::trim) else {
            continue;
        };
        if s.is_empty() || s.contains([';', '\r', '\n', ' ', '"', '\'']) {
            continue;
        }
        let Ok(parsed) = url::Url::parse(s) else {
            continue;
        };
        if !matches!(parsed.scheme(), "https" | "wss") {
            continue;
        }
        let Some(host) = parsed.host_str() else {
            continue;
        };
        if is_disallowed_csp_host(host) {
            continue;
        }
        let origin = match parsed.port() {
            Some(port) => format!("{}://{}:{}", parsed.scheme(), host, port),
            None => format!("{}://{}", parsed.scheme(), host),
        };
        if !out.contains(&origin) {
            out.push(origin);
        }
    }
    out
}

fn extract_csp(meta: Option<&Value>) -> (SanitizedMcpAppCsp, bool, Option<String>) {
    let ui = meta.and_then(|m| m.get("ui"));
    let csp_obj = ui.and_then(|u| u.get("csp"));
    let csp = SanitizedMcpAppCsp {
        connect_domains: sanitize_csp_domains(csp_obj.and_then(|c| c.get("connectDomains"))),
        resource_domains: sanitize_csp_domains(csp_obj.and_then(|c| c.get("resourceDomains"))),
        frame_domains: sanitize_csp_domains(csp_obj.and_then(|c| c.get("frameDomains"))),
        base_uri_domains: sanitize_csp_domains(csp_obj.and_then(|c| c.get("baseUriDomains"))),
    };
    let prefers_border = ui
        .and_then(|u| u.get("prefersBorder"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let title = ui
        .and_then(|u| u.get("title"))
        .and_then(Value::as_str)
        .map(str::to_string);
    (csp, prefers_border, title)
}

fn parse_resource_read_result(
    uri: &str,
    result: &Value,
) -> Result<SessionMcpAppResource, ApplicationError> {
    let contents = result
        .get("contents")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .ok_or_else(|| {
            ApplicationError::not_found(format!("MCP server returned empty contents for `{uri}`"))
        })?;
    let mime_type = contents
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("text/html;profile=mcp-app")
        .to_string();
    if !mime_type.to_ascii_lowercase().starts_with("text/html") {
        return Err(ApplicationError::bad_request(format!(
            "Unsupported MCP App MIME type `{mime_type}`; expected text/html"
        )));
    }
    let html = contents
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "MCP App resource `{uri}` did not return inline HTML text"
            ))
        })?;
    if html.len() > MAX_MCP_APP_HTML_BYTES {
        return Err(ApplicationError::bad_request(
            "MCP App HTML resource exceeds 2 MiB safety limit",
        ));
    }
    let (csp, prefers_border, title) = extract_csp(contents.get("_meta"));
    Ok(SessionMcpAppResource {
        uri: contents
            .get("uri")
            .and_then(Value::as_str)
            .unwrap_or(uri)
            .to_string(),
        mime_type,
        html,
        csp,
        prefers_border,
        title,
    })
}

async fn read_resource_over_http(
    url: &str,
    headers_map: Option<&serde_json::Map<String, Value>>,
    uri: &str,
) -> Result<Value, ApplicationError> {
    let client = reqwest::Client::builder()
        .timeout(MCP_APP_RESOURCE_READ_TIMEOUT)
        .build()
        .map_err(internal_error)?;
    let mut req = client.post(url).json(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "resources/read",
        "params": { "uri": uri },
    }));
    if let Some(headers) = headers_map {
        for (k, v) in headers {
            if let Some(val) = v.as_str() {
                req = req.header(k.as_str(), val);
            }
        }
    }
    let resp = req
        .send()
        .await
        .map_err(|err| ApplicationError::internal(format!("MCP HTTP request failed: {err}")))?;
    let body: Value = resp
        .json()
        .await
        .map_err(|err| ApplicationError::internal(format!("Invalid MCP JSON response: {err}")))?;
    if let Some(err) = body.get("error") {
        return Err(ApplicationError::bad_request(format!(
            "MCP server error: {err}"
        )));
    }
    body.get("result")
        .cloned()
        .ok_or_else(|| ApplicationError::internal("MCP response missing result"))
}

async fn read_resource_over_stdio(
    command: &str,
    args: &[String],
    env_map: &HashMap<String, String>,
    uri: &str,
) -> Result<Value, ApplicationError> {
    let mut cmd = tokio::process::Command::new(command);
    cmd.args(args)
        .envs(env_map)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|err| {
        ApplicationError::internal(format!("Failed to spawn MCP server `{command}`: {err}"))
    })?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| ApplicationError::internal("MCP stdio child missing stdin"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ApplicationError::internal("MCP stdio child missing stdout"))?;

    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "Dimo", "version": utils::version::runtime_app_version() }
        }
    });
    let initialized_notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
        "params": {}
    });
    let read_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "resources/read",
        "params": { "uri": uri }
    });

    let exchange = async move {
        stdin
            .write_all(format!("{init_req}\n{initialized_notif}\n{read_req}\n").as_bytes())
            .await
            .map_err(internal_error)?;
        stdin.flush().await.map_err(internal_error)?;

        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            if msg.get("id").and_then(Value::as_i64) == Some(2) {
                if let Some(err) = msg.get("error") {
                    return Err(ApplicationError::bad_request(format!(
                        "MCP server error: {err}"
                    )));
                }
                return msg
                    .get("result")
                    .cloned()
                    .ok_or_else(|| ApplicationError::internal("MCP response missing result"));
            }
        }
        Err(ApplicationError::internal(
            "MCP server exited before answering resources/read",
        ))
    };

    tokio::time::timeout(MCP_APP_RESOURCE_READ_TIMEOUT, exchange)
        .await
        .map_err(|_| ApplicationError::internal("Timed out reading MCP App resource"))?
}

pub(crate) async fn read_resource(
    _domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let input: SessionMcpReadResourceArgs = parse(unwrap_request(args))?;
    let _ = input.conversation_id;
    let uri = validate_mcp_app_resource_uri(&input.resource_uri)?;
    let target_name = input.server_name.trim().to_string();

    let local_servers = tokio::task::spawn_blocking(|| {
        services::services::mcp::scan_local_sync().unwrap_or_default()
    })
    .await
    .unwrap_or_default();

    let server = local_servers
        .into_iter()
        .find(|s| s.id.eq_ignore_ascii_case(&target_name))
        .ok_or_else(|| {
            ApplicationError::not_found(format!(
                "MCP server `{target_name}` not found in local configuration"
            ))
        })?;

    let spec = server
        .spec
        .as_object()
        .ok_or_else(|| ApplicationError::bad_request("Invalid MCP server spec"))?;

    let raw_result = if let Some(url) = spec.get("url").and_then(Value::as_str) {
        read_resource_over_http(url, spec.get("headers").and_then(Value::as_object), &uri).await?
    } else if let Some(command) = spec.get("command").and_then(Value::as_str) {
        let cmd_args: Vec<String> = spec
            .get("args")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let env_map: HashMap<String, String> = spec
            .get("env")
            .and_then(Value::as_object)
            .map(|obj| {
                obj.iter()
                    .filter_map(|(k, v)| v.as_str().map(|val| (k.clone(), val.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        read_resource_over_stdio(command, &cmd_args, &env_map, &uri).await?
    } else {
        return Err(ApplicationError::bad_request(format!(
            "MCP server `{target_name}` has neither `url` nor `command`"
        )));
    };

    let resource = parse_resource_read_result(&uri, &raw_result)?;
    serialize(resource)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_mcp_app_ui_uri_strictly() {
        assert!(validate_mcp_app_resource_uri("ui://charts/dashboard").is_ok());
        assert!(validate_mcp_app_resource_uri("http://example.com").is_err());
        assert!(validate_mcp_app_resource_uri("javascript:alert(1)").is_err());
        assert!(validate_mcp_app_resource_uri("ui://").is_err());
    }

    #[test]
    fn sanitizes_csp_domains_rejecting_loopback_private_and_wildcard_tlds() {
        let raw = json!([
            "https://cdn.example.com/assets",
            "wss://stream.example.com:8443/live",
            "http://insecure.example.com",
            "https://localhost:3000",
            "https://127.0.0.1:8080",
            "https://192.168.1.10",
            "https://*.com",
            "https://*.sub.example.com",
            "https://evil.com; script-src 'unsafe-inline'"
        ]);
        let sanitized = sanitize_csp_domains(Some(&raw));
        assert_eq!(
            sanitized,
            vec![
                "https://cdn.example.com",
                "wss://stream.example.com:8443",
                "https://*.sub.example.com",
            ]
        );
    }

    #[test]
    fn session_server_toggle_tracks_and_clears_overrides() {
        let conv = Uuid::new_v4();
        assert!(session_disabled_servers(conv).is_empty());

        set_session_server_enabled(conv, "linear", false);
        assert!(session_disabled_servers(conv).contains("linear"));

        set_session_server_enabled(conv, "linear", true);
        assert!(session_disabled_servers(conv).is_empty());
    }
}
