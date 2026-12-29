//! Native Host CLI gateway for built-in SaaS connectors (`google`, `slack`, `linear`, `github`):
//! - `connector.list`
//! - `connector.call`
//!
//! Reuses the 32 native Rust tools in [`crate::connector_providers`] backed by Host
//! [`CredentialVault`] automatic OAuth refresh and [`SecretScanner`] redaction.

use std::{sync::OnceLock, time::Duration};

use api_types::bot_v2::{
    BotConnectorBindingRecord, ConnectorAccountRecord, ConnectorAccountStatus,
    ConnectorBindingKind, ConnectorOwnerKind,
};
use application::{ApplicationError, Principal};
use db::models::bot_v2::{BotConnectorBindingDb, ConnectorAccountDb};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use utils::secret_scanner::SecretScanner;

use crate::{
    connector_providers::{self, BuiltinConnectorProvider},
    domains::{ServerApplicationDomains, internal_error, parse},
};

const ALL_BUILTIN_PROVIDERS: [BuiltinConnectorProvider; 4] = [
    BuiltinConnectorProvider::Google,
    BuiltinConnectorProvider::Slack,
    BuiltinConnectorProvider::Linear,
    BuiltinConnectorProvider::GitHub,
];

static CONNECTOR_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn connector_http_client() -> &'static reqwest::Client {
    CONNECTOR_HTTP_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .expect("connector HTTP client")
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectorListArgs {
    #[serde(default, alias = "bot_id")]
    bot_id: Option<String>,
    #[serde(default)]
    provider: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectorCallArgs {
    provider: String,
    tool: String,
    #[serde(default, alias = "args")]
    arguments: Option<Value>,
    #[serde(default, alias = "bot_id")]
    bot_id: Option<String>,
}

/// Resolved binding/account state for one built-in connector provider.
#[derive(Debug, Clone)]
struct ResolvedProviderBinding {
    binding: BotConnectorBindingRecord,
    account: Option<ConnectorAccountRecord>,
    selected_services: Vec<String>,
    connected: bool,
}

impl ServerApplicationDomains {
    /// `connector.list`: Lists built-in SaaS connector providers (`google`, `slack`, `linear`, `github`),
    /// connection/binding status, enabled `selectedServices`, and exact granted tool descriptors.
    pub(crate) async fn connector_list(
        &self,
        principal: &Principal,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ConnectorListArgs = parse(args).unwrap_or_default();
        let effective_bot_id = resolve_effective_bot_id(principal, args.bot_id.as_deref())?;

        let providers: Vec<BuiltinConnectorProvider> = match args
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw) => {
                let parsed = BuiltinConnectorProvider::parse(raw).ok_or_else(|| {
                    ApplicationError::bad_request(format!(
                        "unknown built-in connector provider `{raw}` (expected one of: google, slack, linear, github)"
                    ))
                })?;
                vec![parsed]
            }
            None => ALL_BUILTIN_PROVIDERS.to_vec(),
        };

        connector_list_from_pool(&self.pool, effective_bot_id.as_deref(), &providers).await
    }

    /// `connector.call`: Authorizes and invokes one native built-in SaaS connector tool,
    /// returning a `SecretScanner`-redacted result.
    pub(crate) async fn connector_call(
        &self,
        principal: &Principal,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: ConnectorCallArgs = parse(args)?;
        let effective_bot_id = resolve_effective_bot_id(principal, args.bot_id.as_deref())?;

        let provider = BuiltinConnectorProvider::parse(&args.provider).ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "unknown built-in connector provider `{}` (expected one of: google, slack, linear, github)",
                args.provider
            ))
        })?;
        let tool_name = args.tool.trim();
        if tool_name.is_empty() {
            return Err(ApplicationError::bad_request(
                "connector.call requires a non-empty `tool` name",
            ));
        }
        let arguments = match args.arguments {
            None | Some(Value::Null) => json!({}),
            Some(val @ Value::Object(_)) => val,
            Some(_) => {
                return Err(ApplicationError::bad_request(
                    "connector.call `arguments` must be a JSON object",
                ));
            }
        };

        let resolved =
            resolve_callable_binding(&self.pool, provider, effective_bot_id.as_deref()).await?;
        authorize_tool_call(
            provider,
            &resolved.binding,
            &resolved.selected_services,
            tool_name,
        )?;

        let outcome = connector_providers::call_tool(
            &self.pool,
            &self.bots.vault,
            connector_http_client(),
            provider,
            &resolved.binding,
            tool_name,
            &arguments,
        )
        .await
        .map_err(|err| map_connector_call_error(&err))?;

        let redacted = redact_json_value(outcome);

        Ok(json!({
            "provider": provider.as_str(),
            "tool": tool_name,
            "botId": effective_bot_id,
            "bindingId": resolved.binding.binding_id,
            "result": redacted,
        }))
    }
}

/// Extracts an authenticated Bot ID from `Principal::Remote { subject, .. }` if the caller is
/// bound to a Bot Coordinator or Bot Worker session token, enforcing cross-bot isolation.
fn resolve_effective_bot_id(
    principal: &Principal,
    requested_bot_id: Option<&str>,
) -> Result<Option<String>, ApplicationError> {
    let requested = requested_bot_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let authenticated_bot_id = match principal {
        Principal::Remote { subject, .. } => subject
            .strip_prefix("dimo-bot-coordinator:")
            .or_else(|| subject.strip_prefix("dimo-bot-worker:"))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        Principal::LocalDesktop => None,
    };

    if let Some(auth_bot) = authenticated_bot_id {
        if let Some(req_bot) = requested
            && req_bot != auth_bot
        {
            return Err(ApplicationError::forbidden(format!(
                "authenticated Bot `{auth_bot}` cannot access connectors for Bot `{req_bot}`"
            )));
        }
        return Ok(Some(auth_bot));
    }

    Ok(requested)
}

fn binding_matches_provider(
    binding: &BotConnectorBindingRecord,
    provider: BuiltinConnectorProvider,
) -> bool {
    if binding.connector_kind != ConnectorBindingKind::McpServer {
        return false;
    }
    let transport = binding
        .config_json
        .get("transport")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());
    let is_builtin = matches!(
        transport.as_deref(),
        Some("builtin_provider" | "native_provider" | "builtin")
    );
    if !is_builtin {
        return false;
    }
    let binding_provider = binding
        .config_json
        .get("provider")
        .and_then(Value::as_str)
        .and_then(BuiltinConnectorProvider::parse)
        .or_else(|| BuiltinConnectorProvider::parse(&binding.binding_id));
    binding_provider == Some(provider)
}

fn synthesize_vault_binding(
    provider: BuiltinConnectorProvider,
    account: &ConnectorAccountRecord,
) -> BotConnectorBindingRecord {
    let services: Vec<String> = provider
        .supported_services()
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    BotConnectorBindingRecord {
        id: format!("vault-{}", account.id),
        owner_kind: ConnectorOwnerKind::Bot,
        owner_id: "user-vault".to_owned(),
        binding_id: provider.as_str().to_owned(),
        connector_kind: ConnectorBindingKind::McpServer,
        account_id: Some(account.id.clone()),
        config_json: json!({
            "transport": "builtin_provider",
            "provider": provider.as_str(),
            "selectedServices": services,
            "accountLabel": account.label,
        }),
        allowed_tools: vec!["*".to_owned()],
        inheritable_by_workers: false,
        who_can_ask: None,
        enabled: true,
        created_at: account.created_at.clone(),
        updated_at: account.updated_at.clone(),
    }
}

async fn find_provider_binding(
    pool: &SqlitePool,
    provider: BuiltinConnectorProvider,
    bot_id: Option<&str>,
) -> Result<Option<ResolvedProviderBinding>, ApplicationError> {
    if let Some(bot_id) = bot_id {
        let bindings = BotConnectorBindingDb::list_by_owner(pool, ConnectorOwnerKind::Bot, bot_id)
            .await
            .map_err(internal_error)?;
        let Some(binding) = bindings
            .into_iter()
            .find(|b| binding_matches_provider(b, provider))
        else {
            return Ok(None);
        };
        let account = match binding
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(account_id) => ConnectorAccountDb::get_by_id(pool, account_id)
                .await
                .map_err(internal_error)?,
            None => None,
        };
        let selected_services = connector_providers::binding_selected_services(provider, &binding);
        let connected = binding.enabled
            && account
                .as_ref()
                .is_some_and(|acc| acc.status != ConnectorAccountStatus::Revoked);
        return Ok(Some(ResolvedProviderBinding {
            binding,
            account,
            selected_services,
            connected,
        }));
    }

    // No botId specified: prefer an active enabled builtin binding linked to an active account.
    let enabled_bindings =
        BotConnectorBindingDb::list_enabled_by_kind(pool, ConnectorBindingKind::McpServer)
            .await
            .map_err(internal_error)?;
    for binding in enabled_bindings {
        if !binding_matches_provider(&binding, provider) {
            continue;
        }
        if let Some(account_id) = binding
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(account) = ConnectorAccountDb::get_by_id(pool, account_id)
                .await
                .map_err(internal_error)?
            && account.status != ConnectorAccountStatus::Revoked
        {
            let selected_services =
                connector_providers::binding_selected_services(provider, &binding);
            return Ok(Some(ResolvedProviderBinding {
                binding,
                account: Some(account),
                selected_services,
                connected: true,
            }));
        }
    }

    // Fallback to an active User Vault connector account for this provider.
    let accounts = ConnectorAccountDb::list(pool, Some(provider.as_str()))
        .await
        .map_err(internal_error)?;
    if let Some(account) = accounts
        .into_iter()
        .find(|acc| acc.status == ConnectorAccountStatus::Active)
    {
        let binding = synthesize_vault_binding(provider, &account);
        let selected_services = connector_providers::binding_selected_services(provider, &binding);
        return Ok(Some(ResolvedProviderBinding {
            binding,
            account: Some(account),
            selected_services,
            connected: true,
        }));
    }

    Ok(None)
}

async fn connector_list_from_pool(
    pool: &SqlitePool,
    bot_id: Option<&str>,
    providers: &[BuiltinConnectorProvider],
) -> Result<Value, ApplicationError> {
    let mut entries = Vec::with_capacity(providers.len());

    for &provider in providers {
        let resolved = find_provider_binding(pool, provider, bot_id).await?;
        match resolved {
            Some(res) => {
                let account_label = res.account.as_ref().map(|a| a.label.clone()).or_else(|| {
                    res.binding
                        .config_json
                        .get("accountLabel")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                });
                let tools = if res.connected {
                    connector_providers::list_tools(provider, &res.selected_services)
                } else {
                    Vec::new()
                };
                entries.push(json!({
                    "provider": provider.as_str(),
                    "displayName": provider.display_name(),
                    "connected": res.connected,
                    "enabled": res.binding.enabled,
                    "bindingId": res.binding.binding_id,
                    "accountId": res.binding.account_id,
                    "accountLabel": account_label,
                    "selectedServices": res.selected_services,
                    "supportedServices": provider.supported_services(),
                    "defaultServices": provider.default_services(),
                    "tools": tools,
                }));
            }
            None => {
                entries.push(json!({
                    "provider": provider.as_str(),
                    "displayName": provider.display_name(),
                    "connected": false,
                    "enabled": false,
                    "bindingId": Value::Null,
                    "accountId": Value::Null,
                    "accountLabel": Value::Null,
                    "selectedServices": Vec::<String>::new(),
                    "supportedServices": provider.supported_services(),
                    "defaultServices": provider.default_services(),
                    "tools": Vec::<Value>::new(),
                }));
            }
        }
    }

    Ok(json!({
        "botId": bot_id,
        "providers": entries,
    }))
}

async fn resolve_callable_binding(
    pool: &SqlitePool,
    provider: BuiltinConnectorProvider,
    bot_id: Option<&str>,
) -> Result<ResolvedProviderBinding, ApplicationError> {
    let Some(resolved) = find_provider_binding(pool, provider, bot_id).await? else {
        return Err(ApplicationError::not_found(match bot_id {
            Some(bot) => format!(
                "{} connector is not bound for bot `{bot}`",
                provider.display_name()
            ),
            None => format!(
                "no active {} connector binding or vault account found",
                provider.display_name()
            ),
        }));
    };

    if !resolved.binding.enabled {
        return Err(ApplicationError::forbidden(format!(
            "{} connector binding `{}` is disabled",
            provider.display_name(),
            resolved.binding.binding_id
        )));
    }

    let account = resolved.account.as_ref().ok_or_else(|| {
        ApplicationError::not_found(format!(
            "{} connector binding `{}` is not linked to an authenticated account",
            provider.display_name(),
            resolved.binding.binding_id
        ))
    })?;
    if account.status == ConnectorAccountStatus::Revoked {
        return Err(ApplicationError::forbidden(format!(
            "{} connector account `{}` has been revoked",
            provider.display_name(),
            account.id
        )));
    }

    Ok(resolved)
}

fn authorize_tool_call(
    provider: BuiltinConnectorProvider,
    binding: &BotConnectorBindingRecord,
    selected_services: &[String],
    tool_name: &str,
) -> Result<(), ApplicationError> {
    let all_services: Vec<String> = provider
        .supported_services()
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    let known_tool = connector_providers::list_tools(provider, &all_services)
        .iter()
        .any(|t| t.get("name").and_then(Value::as_str) == Some(tool_name));
    if !known_tool {
        return Err(ApplicationError::bad_request(format!(
            "unknown {} connector tool `{tool_name}`",
            provider.display_name()
        )));
    }

    let enabled_by_services = connector_providers::list_tools(provider, selected_services)
        .iter()
        .any(|t| t.get("name").and_then(Value::as_str) == Some(tool_name));
    if !enabled_by_services {
        return Err(ApplicationError::forbidden(format!(
            "tool `{tool_name}` is not enabled for {} connector (selectedServices: {:?})",
            provider.display_name(),
            selected_services
        )));
    }

    if !binding.allowed_tools.is_empty()
        && !binding
            .allowed_tools
            .iter()
            .any(|allowed| allowed.trim() == "*" || allowed.trim() == tool_name)
    {
        return Err(ApplicationError::forbidden(format!(
            "tool `{tool_name}` is not permitted by allowed_tools on {} binding `{}`",
            provider.display_name(),
            binding.binding_id
        )));
    }

    Ok(())
}

fn map_connector_call_error(err: &str) -> ApplicationError {
    let safe = SecretScanner::redact_text(err, &[]);
    let lower = safe.to_ascii_lowercase();
    if lower.contains("not enabled for") || lower.contains("forbidden") || lower.contains("revoked")
    {
        ApplicationError::forbidden(safe)
    } else if lower.contains("not linked")
        || lower.contains("not found")
        || lower.contains("missing credential")
    {
        ApplicationError::not_found(safe)
    } else if lower.contains("missing required") || lower.contains("invalid") {
        ApplicationError::bad_request(safe)
    } else {
        ApplicationError::internal(safe)
    }
}

fn redact_json_value(value: Value) -> Value {
    match value {
        Value::String(s) => Value::String(SecretScanner::redact_text(&s, &[])),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_json_value).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, redact_json_value(v)))
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use db::models::bot_v2::{
        UpsertBotConnectorBindingRow, UpsertConnectorAccountRow, ensure_bot_v2_schema,
    };
    use remote_protocol::ErrorCode;
    use sqlx::sqlite::SqlitePoolOptions;

    use super::*;

    async fn test_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("sqlite memory");
        ensure_bot_v2_schema(&pool)
            .await
            .expect("ensure bot_v2 schema");
        pool
    }

    async fn seed_account_and_binding(
        pool: &SqlitePool,
        bot_id: &str,
        provider: BuiltinConnectorProvider,
        services: &[&str],
        enabled: bool,
    ) {
        let account_id = format!("acc-{bot_id}-{}", provider.as_str());
        ConnectorAccountDb::upsert(
            pool,
            UpsertConnectorAccountRow {
                id: account_id.clone(),
                provider: provider.as_str().to_owned(),
                label: format!("{} Test", provider.display_name()),
                vault_key: format!("vault.{account_id}"),
                auth_kind: api_types::bot_v2::ConnectorAuthKind::Oauth,
                status: ConnectorAccountStatus::Active,
            },
        )
        .await
        .expect("upsert account");

        BotConnectorBindingDb::upsert(
            pool,
            UpsertBotConnectorBindingRow {
                id: format!("bind-{bot_id}-{}", provider.as_str()),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: bot_id.to_owned(),
                binding_id: provider.as_str().to_owned(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(account_id),
                config_json: json!({
                    "transport": "builtin_provider",
                    "provider": provider.as_str(),
                    "selectedServices": services,
                    "accountLabel": format!("{} Test", provider.display_name()),
                }),
                allowed_tools: vec!["*".to_owned()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled,
            },
        )
        .await
        .expect("upsert binding");
    }

    #[tokio::test]
    async fn connector_list_reports_all_four_providers_and_selected_tools() {
        let pool = test_pool().await;
        seed_account_and_binding(
            &pool,
            "bot-alpha",
            BuiltinConnectorProvider::Slack,
            &["channels_read"],
            true,
        )
        .await;

        let listed = connector_list_from_pool(&pool, Some("bot-alpha"), &ALL_BUILTIN_PROVIDERS)
            .await
            .expect("list");
        let providers = listed["providers"].as_array().expect("providers array");
        assert_eq!(providers.len(), 4);

        let slack = providers
            .iter()
            .find(|p| p["provider"] == "slack")
            .expect("slack entry");
        assert_eq!(slack["connected"], true);
        assert_eq!(slack["selectedServices"], json!(["channels_read"]));
        let slack_tool_names: Vec<&str> = slack["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(slack_tool_names.contains(&"slack_list_channels"));
        assert!(!slack_tool_names.contains(&"slack_post_message"));

        let github = providers
            .iter()
            .find(|p| p["provider"] == "github")
            .expect("github entry");
        assert_eq!(github["connected"], false);
        assert_eq!(github["tools"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn connector_call_enforces_not_found_disabled_and_selected_services_forbidden() {
        let pool = test_pool().await;

        // 1. Missing binding -> NotFound
        let missing =
            resolve_callable_binding(&pool, BuiltinConnectorProvider::Linear, Some("bot-1"))
                .await
                .expect_err("missing binding");
        assert_eq!(missing.envelope().code, ErrorCode::NotFound);

        // 2. Disabled binding -> Forbidden
        seed_account_and_binding(
            &pool,
            "bot-1",
            BuiltinConnectorProvider::Linear,
            &["read"],
            false,
        )
        .await;
        let disabled =
            resolve_callable_binding(&pool, BuiltinConnectorProvider::Linear, Some("bot-1"))
                .await
                .expect_err("disabled binding");
        assert_eq!(disabled.envelope().code, ErrorCode::Forbidden);

        // 3. Enabled binding with read-only service rejects write tool -> Forbidden
        seed_account_and_binding(
            &pool,
            "bot-1",
            BuiltinConnectorProvider::Slack,
            &["channels_read"],
            true,
        )
        .await;
        let resolved =
            resolve_callable_binding(&pool, BuiltinConnectorProvider::Slack, Some("bot-1"))
                .await
                .expect("enabled slack binding");
        let denied = authorize_tool_call(
            BuiltinConnectorProvider::Slack,
            &resolved.binding,
            &resolved.selected_services,
            "slack_post_message",
        )
        .expect_err("write tool must be forbidden");
        assert_eq!(denied.envelope().code, ErrorCode::Forbidden);

        // Read tool succeeds authorization.
        authorize_tool_call(
            BuiltinConnectorProvider::Slack,
            &resolved.binding,
            &resolved.selected_services,
            "slack_list_channels",
        )
        .expect("read tool allowed");
    }

    #[test]
    fn principal_enforces_bot_isolation() {
        let bot_principal = Principal::remote(
            "dimo-bot-coordinator:bot-a",
            ["application.call".to_owned()],
        );
        assert_eq!(
            resolve_effective_bot_id(&bot_principal, None).unwrap(),
            Some("bot-a".to_owned())
        );
        assert_eq!(
            resolve_effective_bot_id(&bot_principal, Some("bot-a")).unwrap(),
            Some("bot-a".to_owned())
        );
        let cross_bot = resolve_effective_bot_id(&bot_principal, Some("bot-b")).unwrap_err();
        assert_eq!(cross_bot.envelope().code, ErrorCode::Forbidden);

        let local = Principal::local_desktop();
        assert_eq!(
            resolve_effective_bot_id(&local, Some("bot-b")).unwrap(),
            Some("bot-b".to_owned())
        );
        assert_eq!(resolve_effective_bot_id(&local, None).unwrap(), None);
    }

    #[test]
    fn redact_json_value_scrubs_secrets_recursively() {
        let secret = "ghp_1234567890abcdef1234567890abcdef1234";
        let input = json!({
            "content": [{ "type": "text", "text": format!("token={secret}") }]
        });
        let redacted = redact_json_value(input);
        let text = redacted["content"][0]["text"].as_str().unwrap();
        assert!(!text.contains(secret));
    }
}
