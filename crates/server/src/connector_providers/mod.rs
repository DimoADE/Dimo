//! Built-in native Host MCP connector providers (`google`, `slack`, `linear`, `github`).
//!
//! Exposed dynamically through the loopback per-Bot MCP relay (`POST /mcp/bot/{bot_id}`)
//! whenever a Bot holds an active `transport: "builtin_provider"` binding. All OAuth and API
//! credentials stay inside Host [`CredentialVault`], refresh automatically, and never leak
//! into LLM contexts or child processes.

pub mod github;
pub mod google;
pub mod linear;
pub mod slack;

use std::sync::Arc;

use api_types::bot_v2::BotConnectorBindingRecord;
use serde_json::{Value, json};
use services::vault::CredentialVault;
use sqlx::SqlitePool;
use utils::secret_scanner::SecretScanner;

use crate::connector_oauth::{
    StoredProviderCredentials, normalize_selected_services, resolve_valid_provider_credentials,
};

/// Canonical built-in guided connector providers supported natively by Dimo Host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinConnectorProvider {
    Google,
    Slack,
    Linear,
    GitHub,
}

impl BuiltinConnectorProvider {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "google" | "google-workspace" | "google_workspace" | "gmail" | "google-drive"
            | "google-calendar" => Some(Self::Google),
            "slack" => Some(Self::Slack),
            "linear" => Some(Self::Linear),
            "github" | "gh" => Some(Self::GitHub),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Slack => "slack",
            Self::Linear => "linear",
            Self::GitHub => "github",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Slack => "Slack",
            Self::Linear => "Linear",
            Self::GitHub => "GitHub",
        }
    }

    pub const fn supported_services(self) -> &'static [&'static str] {
        match self {
            Self::Google => &["gmail", "calendar", "drive"],
            Self::Slack => &["channels_read", "chat_write", "search"],
            Self::Linear => &["read", "write"],
            Self::GitHub => &["repo_read", "issues_prs", "actions"],
        }
    }

    pub const fn default_services(self) -> &'static [&'static str] {
        match self {
            Self::Google => &["gmail"],
            Self::Slack => &["channels_read", "chat_write"],
            Self::Linear => &["read", "write"],
            Self::GitHub => &["repo_read", "issues_prs"],
        }
    }
}

/// Extracts the normalized `selectedServices` list stored on a `builtin_provider` binding.
pub fn binding_selected_services(
    provider: BuiltinConnectorProvider,
    binding: &BotConnectorBindingRecord,
) -> Vec<String> {
    let raw: Vec<String> = binding
        .config_json
        .get("selectedServices")
        .or_else(|| binding.config_json.get("selected_services"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    normalize_selected_services(provider, &raw)
}

/// Returns MCP tool descriptors for `provider` gated by `selected_services`.
pub fn list_tools(provider: BuiltinConnectorProvider, selected_services: &[String]) -> Vec<Value> {
    match provider {
        BuiltinConnectorProvider::Google => google::list_tools(selected_services),
        BuiltinConnectorProvider::Slack => slack::list_tools(selected_services),
        BuiltinConnectorProvider::Linear => linear::list_tools(selected_services),
        BuiltinConnectorProvider::GitHub => github::list_tools(selected_services),
    }
}

/// Executes a native provider MCP tool call with Host-managed credentials and secret redaction.
pub async fn call_tool(
    pool: &SqlitePool,
    vault: &Arc<dyn CredentialVault>,
    http_client: &reqwest::Client,
    provider: BuiltinConnectorProvider,
    binding: &BotConnectorBindingRecord,
    tool_name: &str,
    arguments: &Value,
) -> Result<Value, String> {
    let selected_services = binding_selected_services(provider, binding);
    let allowed_tool_names: Vec<String> = list_tools(provider, &selected_services)
        .into_iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str).map(ToOwned::to_owned))
        .collect();
    if !allowed_tool_names.iter().any(|name| name == tool_name) {
        return Err(format!(
            "tool `{tool_name}` is not enabled for {} connector (enabled services: {:?})",
            provider.display_name(),
            selected_services
        ));
    }

    let account_id = binding
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            format!(
                "{} connector binding `{}` is not linked to an authenticated account",
                provider.display_name(),
                binding.binding_id
            )
        })?;

    let creds = resolve_valid_provider_credentials(pool, vault, http_client, account_id).await?;
    let outcome = match provider {
        BuiltinConnectorProvider::Google => {
            google::call_tool(http_client, &creds, tool_name, arguments).await
        }
        BuiltinConnectorProvider::Slack => {
            slack::call_tool(http_client, &creds, tool_name, arguments).await
        }
        BuiltinConnectorProvider::Linear => {
            linear::call_tool(http_client, &creds, tool_name, arguments).await
        }
        BuiltinConnectorProvider::GitHub => {
            github::call_tool(http_client, &creds, tool_name, arguments).await
        }
    };

    let known_secrets = collect_credential_secrets(&creds);
    match outcome {
        Ok(value) => {
            let pretty = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            let redacted = redact_with_known_secrets(&pretty, &known_secrets);
            Ok(json!({
                "content": [{ "type": "text", "text": redacted }],
                "isError": false,
            }))
        }
        Err(err) => Err(redact_with_known_secrets(&err, &known_secrets)),
    }
}

fn collect_credential_secrets(creds: &StoredProviderCredentials) -> Vec<String> {
    let mut secrets = Vec::new();
    for candidate in [
        Some(creds.access_token.as_str()),
        creds.user_access_token.as_deref(),
        creds.refresh_token.as_deref(),
        creds.client_secret.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if candidate.len() >= 8 {
            secrets.push(candidate.to_string());
        }
    }
    secrets
}

fn redact_with_known_secrets(input: &str, known_secrets: &[String]) -> String {
    let refs: Vec<&str> = known_secrets.iter().map(String::as_str).collect();
    SecretScanner::redact_text(input, &refs)
}

pub(crate) fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing required string argument `{key}`"))
}

pub(crate) fn optional_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn optional_u64(args: &Value, key: &str, default: u64, max: u64) -> u64 {
    args.get(key)
        .and_then(Value::as_u64)
        .unwrap_or(default)
        .clamp(1, max)
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("\n...[truncated]");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_tools_always_include_contacts_and_gate_selected_services() {
        let gmail_only = list_tools(BuiltinConnectorProvider::Google, &["gmail".to_string()]);
        let names: Vec<&str> = gmail_only
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert!(names.contains(&"google_contacts_search"));
        assert!(names.contains(&"gmail_search_messages"));
        assert!(names.contains(&"gmail_create_draft"));
        assert!(names.contains(&"gmail_send_message"));
        assert!(!names.contains(&"google_calendar_list_events"));
        assert!(!names.contains(&"google_drive_search_files"));

        let all = list_tools(
            BuiltinConnectorProvider::Google,
            &[
                "gmail".to_string(),
                "calendar".to_string(),
                "drive".to_string(),
            ],
        );
        let all_names: Vec<&str> = all
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert!(all_names.contains(&"google_contacts_search"));
        assert!(all_names.contains(&"google_calendar_create_event"));
        assert!(all_names.contains(&"google_drive_read_file"));
        assert!(all_names.contains(&"google_sheets_read_range"));
    }

    #[test]
    fn slack_linear_github_tools_gate_by_selected_services() {
        let slack_read = list_tools(
            BuiltinConnectorProvider::Slack,
            &["channels_read".to_string()],
        );
        let slack_names: Vec<&str> = slack_read
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert!(slack_names.contains(&"slack_list_channels"));
        assert!(!slack_names.contains(&"slack_post_message"));
        assert!(!slack_names.contains(&"slack_search_messages"));

        let linear_read = list_tools(BuiltinConnectorProvider::Linear, &["read".to_string()]);
        let linear_names: Vec<&str> = linear_read
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert!(linear_names.contains(&"linear_search_issues"));
        assert!(!linear_names.contains(&"linear_create_issue"));

        let gh_all = list_tools(
            BuiltinConnectorProvider::GitHub,
            &[
                "repo_read".to_string(),
                "issues_prs".to_string(),
                "actions".to_string(),
            ],
        );
        let gh_names: Vec<&str> = gh_all
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        assert!(gh_names.contains(&"github_list_repos"));
        assert!(gh_names.contains(&"github_create_issue"));
        assert!(gh_names.contains(&"github_list_workflow_runs"));
    }
}
