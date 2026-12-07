//! Public DTOs, app targets, protocol normalization, and shared value helpers
//! for the MCP marketplace and local configuration service.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub(super) const MARKETPLACE_SMITHERY: &str = "smithery";
pub(super) const MARKETPLACE_OFFICIAL: &str = "official_registry";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAppType {
    ClaudeCode,
    Codex,
    #[serde(rename = "antigravity", alias = "gemini")]
    Antigravity,
    #[serde(rename = "openclaw", alias = "open_claw")]
    OpenClaw,
    #[serde(rename = "opencode", alias = "open_code")]
    OpenCode,
    Cline,
    Hermes,
    #[serde(rename = "codebuddy", alias = "code_buddy")]
    CodeBuddy,
    KimiCode,
    Pi,
    Grok,
    Cursor,
    #[serde(rename = "deepseek_harness", alias = "deepseek")]
    DeepseekHarness,
    Qoder,
    #[serde(rename = "kiro", alias = "kiro_cli")]
    Kiro,
    #[serde(rename = "auggie", alias = "augment")]
    Auggie,
    #[serde(rename = "trae", alias = "trae_cli")]
    Trae,
    #[serde(rename = "command_code", alias = "commandcode")]
    CommandCode,
    #[serde(rename = "zcode", alias = "z_code")]
    ZCode,
    Omp,
    #[serde(rename = "muse_code", alias = "muse")]
    MuseCode,
}

pub(super) const ALL_APPS: [McpAppType; 21] = [
    McpAppType::ClaudeCode,
    McpAppType::Codex,
    McpAppType::Antigravity,
    McpAppType::OpenClaw,
    McpAppType::OpenCode,
    McpAppType::Cline,
    McpAppType::Hermes,
    McpAppType::CodeBuddy,
    McpAppType::KimiCode,
    McpAppType::Grok,
    McpAppType::Cursor,
    McpAppType::DeepseekHarness,
    McpAppType::Qoder,
    McpAppType::Kiro,
    McpAppType::Auggie,
    McpAppType::Trae,
    McpAppType::CommandCode,
    McpAppType::ZCode,
    McpAppType::Omp,
    McpAppType::MuseCode,
    McpAppType::Pi,
];

/// Targets that Dimo exposes for new MCP assignments. OpenClaw and Pi remain
/// in `ALL_APPS` so legacy/extension entries can be scanned and removed, but
/// are not offered for new global assignments.
pub(super) const ASSIGNABLE_APPS: [McpAppType; 19] = [
    McpAppType::ClaudeCode,
    McpAppType::Codex,
    McpAppType::Antigravity,
    McpAppType::OpenCode,
    McpAppType::Cline,
    McpAppType::Hermes,
    McpAppType::CodeBuddy,
    McpAppType::KimiCode,
    McpAppType::Grok,
    McpAppType::Cursor,
    McpAppType::DeepseekHarness,
    McpAppType::Qoder,
    McpAppType::Kiro,
    McpAppType::Auggie,
    McpAppType::Trae,
    McpAppType::CommandCode,
    McpAppType::ZCode,
    McpAppType::Omp,
    McpAppType::MuseCode,
];

#[derive(Debug, Clone, Serialize)]
pub struct LocalMcpServer {
    pub id: String,
    pub spec: Value,
    /// Whether this server is present in every compatible agent config.
    pub global: bool,
    /// Which agent config files currently carry this server.
    pub apps: Vec<McpAppType>,
    /// Discovered or cached MCP tool names exposed by this server.
    #[serde(default)]
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpMarketplaceProvider {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpMarketplaceItem {
    pub provider_id: String,
    pub server_id: String,
    pub name: String,
    pub description: String,
    pub homepage: Option<String>,
    pub remote: bool,
    pub verified: bool,
    pub icon_url: Option<String>,
    pub latest_version: Option<String>,
    pub protocols: Vec<String>,
    pub owner: Option<String>,
    pub namespace: Option<String>,
    pub downloads: Option<u64>,
    pub score: Option<f64>,
    pub is_deployed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_spec: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpMarketplaceInstallParameter {
    pub key: String,
    pub label: String,
    pub description: Option<String>,
    pub required: bool,
    pub secret: bool,
    pub kind: String,
    pub default_value: Option<Value>,
    pub placeholder: Option<String>,
    pub enum_values: Vec<String>,
    pub location: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpMarketplaceInstallOption {
    pub id: String,
    pub protocol: String,
    pub label: String,
    pub description: Option<String>,
    pub spec: Value,
    pub parameters: Vec<McpMarketplaceInstallParameter>,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpMarketplaceServerDetail {
    pub provider_id: String,
    pub server_id: String,
    pub name: String,
    pub description: String,
    pub homepage: Option<String>,
    pub remote: bool,
    pub verified: bool,
    pub icon_url: Option<String>,
    pub latest_version: Option<String>,
    pub protocols: Vec<String>,
    pub owner: Option<String>,
    pub namespace: Option<String>,
    pub downloads: Option<u64>,
    pub score: Option<f64>,
    pub is_deployed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub default_option_id: Option<String>,
    pub install_options: Vec<McpMarketplaceInstallOption>,
    pub spec: Value,
}

// ---------------------------------------------------------------------------
// Protocol normalization
// ---------------------------------------------------------------------------

pub(super) fn normalize_mcp_type(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "stdio" => return Some("stdio"),
        "http" => return Some("http"),
        "sse" => return Some("sse"),
        "local" => return Some("local"),
        "remote" => return Some("remote"),
        _ => {}
    }

    let collapsed: String = lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if collapsed == "streamablehttp" {
        return Some("http");
    }

    None
}

pub(super) fn normalize_protocol_value(raw: &str) -> String {
    normalize_mcp_type(raw)
        .map(str::to_string)
        .unwrap_or_else(|| raw.trim().to_string())
}

pub(super) fn protocol_priority(protocol: &str) -> i32 {
    match normalize_protocol_value(protocol).as_str() {
        "stdio" => 0,
        "http" => 1,
        "sse" => 2,
        _ => 10,
    }
}

pub(super) fn select_default_install_option(
    options: &[McpMarketplaceInstallOption],
) -> Option<&McpMarketplaceInstallOption> {
    options
        .iter()
        .min_by_key(|item| protocol_priority(&item.protocol))
}

pub(super) fn select_install_option<'a>(
    options: &'a [McpMarketplaceInstallOption],
    option_id: &Option<String>,
) -> Option<&'a McpMarketplaceInstallOption> {
    if let Some(id) = option_id
        && let Some(found) = options.iter().find(|item| &item.id == id)
    {
        return Some(found);
    }
    select_default_install_option(options)
}

pub(super) fn collect_protocols_from_options(
    options: &[McpMarketplaceInstallOption],
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    for option in options {
        seen.insert(normalize_protocol_value(&option.protocol));
    }
    seen.into_iter().collect()
}

pub(super) fn obj_as_string_map(value: Option<&Value>) -> Option<Map<String, Value>> {
    let obj = value.and_then(Value::as_object)?;
    let mut output = Map::with_capacity(obj.len());
    for (key, item) in obj {
        let Some(s) = item.as_str() else { continue };
        let trimmed = s.trim();
        if trimmed.is_empty() {
            continue;
        }
        output.insert(key.to_string(), Value::String(trimmed.to_string()));
    }
    if output.is_empty() {
        None
    } else {
        Some(output)
    }
}

pub(super) fn key_looks_secret(name: &str) -> bool {
    let lowered = name.to_ascii_lowercase();
    lowered.contains("token")
        || lowered.contains("secret")
        || lowered.contains("password")
        || lowered.contains("api_key")
        || lowered.ends_with("key")
}

pub(super) fn value_as_text(value: &Value) -> Option<String> {
    match value {
        Value::String(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(raw) => Some(raw.to_string()),
        Value::Bool(raw) => Some(raw.to_string()),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value).ok(),
        Value::Null => None,
    }
}

/// Minimal percent-encoding for URL query components (RFC 3986 unreserved set
/// passes through, everything else is `%XX`). Avoids pulling in a urlencoding
/// crate for the one place Smithery query params need escaping.
pub(super) fn encode_query_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub(super) fn append_query_param(url: &str, key: &str, value: &str) -> String {
    let separator = if url.contains('?') { '&' } else { '?' };
    format!(
        "{url}{separator}{}={}",
        encode_query_component(key),
        encode_query_component(value)
    )
}

pub(super) fn contains_unresolved_placeholder(value: &str) -> bool {
    (value.contains('{') && value.contains('}')) || value.contains("${") || value.contains("<YOUR_")
}
