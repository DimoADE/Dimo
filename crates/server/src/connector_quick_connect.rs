//! Orca-aligned zero-secret quick-connect flows for built-in Bot connectors (`github`, `linear`, `slack`).
//!
//! Eliminates manual Client ID / Client Secret forms and synthetic user chat messages:
//! - **GitHub**: 1-click local `gh` CLI / env token reuse, Host Vault account reuse, or `gh auth login --web`
//!   device-code login with live polling.
//! - **Linear**: 1-click OAuth 2.1 Dynamic Client Registration (RFC 7591) + PKCE against Linear's official
//!   OAuth endpoints (`mcp.linear.app/register`, `/authorize`, `/token`), caching the DCR client in Host Vault.
//! - **Slack**: Exact Orca App Manifest API flow (`tooling.tokens.rotate` + `apps.manifest.create`): paste the
//!   App Configuration Refresh Token (`xoxe-1-...`) once -> encrypted in Host Vault for 1-click reuse on future
//!   bots -> auto-creates a dedicated Slack App and opens Slack's 1-click install screen.

use std::{process::Stdio, sync::Arc, time::Duration};

use api_types::bot_v2::{
    ConnectorAccountStatus, ConnectorAuthKind, ConnectorOwnerKind, ConnectorProviderProbeResponse,
    ConnectorQuickConnectRequest, ConnectorQuickConnectResponse, ConnectorOAuthStartRequest,
};
use bots::{BotConnectorService, BotError, BotResult};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use services::vault::CredentialVault;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
};

use crate::{
    connector_oauth::{
        ConnectorOAuthManager, StoredProviderCredentials, extract_short_account_label,
        normalize_selected_services, provider_token_url, scopes_for_services,
        verify_provider_token,
    },
    connector_providers::BuiltinConnectorProvider,
};

/// Host Vault key storing the cached Linear RFC 7591 Dynamic Client Registration `client_id`.
pub const HOST_LINEAR_DCR_CLIENT_VAULT_KEY: &str = "bot_v2.host_linear_oauth_client";
/// Host Vault key storing the rotated Slack App Configuration Refresh Token (`xoxe-1-...`).
pub const HOST_SLACK_CONFIG_TOKEN_VAULT_KEY: &str = "bot_v2.host_slack_config_token";

const LINEAR_MCP_REGISTER_URL: &str = "https://mcp.linear.app/register";
const LINEAR_MCP_AUTHORIZE_URL: &str = "https://mcp.linear.app/authorize";
const LINEAR_MCP_TOKEN_URL: &str = "https://mcp.linear.app/token";
const LINEAR_MCP_ENDPOINT_URL: &str = "https://mcp.linear.app/mcp";

const SLACK_ROTATE_URL: &str = "https://slack.com/api/tooling.tokens.rotate";
const SLACK_MANIFEST_CREATE_URL: &str = "https://slack.com/api/apps.manifest.create";

const GITHUB_DEVICE_VERIFICATION_URL: &str = "https://github.com/login/device";
const CLI_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const TOKEN_VERIFY_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const GH_DEVICE_CODE_WAIT_TIMEOUT: Duration = Duration::from_secs(10);
const GH_DEVICE_LOGIN_MAX_DURATION: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CachedLinearDcrClient {
    client_id: String,
    redirect_uri: String,
    created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSlackConfigToken {
    refresh_token: String,
    updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlackConfigTokenKind {
    Refresh,
    AccessTokenMistake,
    Invalid,
}

/// Classifies a pasted Slack App Configuration token (`xoxe-1-...` refresh vs `xoxe.xoxp-...` access).
pub fn classify_slack_config_token(raw: &str) -> SlackConfigTokenKind {
    let trimmed = raw.trim();
    if trimmed.starts_with("xoxe.xoxp-") || trimmed.starts_with("xoxe.xoxb-") {
        SlackConfigTokenKind::AccessTokenMistake
    } else if trimmed.starts_with("xoxe-") && trimmed.len() >= 16 {
        SlackConfigTokenKind::Refresh
    } else {
        SlackConfigTokenKind::Invalid
    }
}

/// Probes Host readiness for a built-in connector (`github`, `linear`, `slack`) so the UI
/// can present the shortest zero-secret path immediately.
pub async fn probe_provider(
    oauth: &ConnectorOAuthManager,
    vault: &Arc<dyn CredentialVault>,
    bot_id: &str,
    provider_raw: &str,
) -> BotResult<ConnectorProviderProbeResponse> {
    let provider = BuiltinConnectorProvider::parse(provider_raw).ok_or_else(|| {
        BotError::InvalidInput(format!(
            "unsupported guided connector provider `{provider_raw}`"
        ))
    })?;

    let connectors = oauth.connectors();
    let bot_connected_label = connectors
        .list_bindings(ConnectorOwnerKind::Bot, bot_id.trim())
        .await
        .ok()
        .and_then(|bindings| {
            bindings.into_iter().find(|b| {
                b.enabled && b.binding_id.eq_ignore_ascii_case(provider.as_str())
            })
        })
        .and_then(|binding| {
            binding
                .config_json
                .get("accountLabel")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        });

    let accounts = connectors
        .list_accounts(Some(provider.as_str()))
        .await
        .unwrap_or_default();
    let reusable = accounts.into_iter().find(|acct| {
        acct.status == ConnectorAccountStatus::Active
            && acct.provider.eq_ignore_ascii_case(provider.as_str())
    });
    let reusable_account_id = reusable.as_ref().map(|a| a.id.clone());
    let reusable_account_label = reusable
        .as_ref()
        .map(|a| extract_short_account_label(&a.label, provider));

    let mut gh_cli_installed = false;
    let mut detected_account_label = None;
    let mut has_saved_slack_config_token = false;
    let mut supports_auto_oauth = false;

    match provider {
        BuiltinConnectorProvider::GitHub => {
            gh_cli_installed = probe_gh_cli_installed().await;
            if let Some(token) = read_local_github_token(gh_cli_installed).await {
                if let Ok(Ok(label)) = tokio::time::timeout(
                    TOKEN_VERIFY_PROBE_TIMEOUT,
                    verify_provider_token(
                        oauth.http_client(),
                        BuiltinConnectorProvider::GitHub,
                        &token,
                        None,
                    ),
                )
                .await
                {
                    detected_account_label = Some(label);
                }
            }
        }
        BuiltinConnectorProvider::Slack => {
            has_saved_slack_config_token = load_saved_slack_config_token(vault).await.is_some();
        }
        BuiltinConnectorProvider::Linear => {
            supports_auto_oauth = true;
        }
        BuiltinConnectorProvider::Google => {}
    }

    Ok(ConnectorProviderProbeResponse {
        provider: provider.as_str().to_string(),
        gh_cli_installed,
        detected_account_label,
        reusable_account_id,
        reusable_account_label,
        has_saved_slack_config_token,
        supports_auto_oauth,
        bot_connected_label,
    })
}

/// Executes an Orca-aligned zero-secret quick-connect action for `github`, `linear`, or `slack`.
pub async fn quick_connect(
    oauth: &ConnectorOAuthManager,
    vault: &Arc<dyn CredentialVault>,
    bot_name: &str,
    request: ConnectorQuickConnectRequest,
) -> BotResult<ConnectorQuickConnectResponse> {
    let provider = BuiltinConnectorProvider::parse(&request.provider).ok_or_else(|| {
        BotError::InvalidInput(format!(
            "unsupported guided connector provider `{}`",
            request.provider
        ))
    })?;
    let action = request.action.trim();
    let bot_id = request.bot_id.trim();
    if bot_id.is_empty() {
        return Err(BotError::InvalidInput("botId is required".to_string()));
    }
    let selected_services = normalize_selected_services(provider, &request.selected_services);
    let inheritable = request.inheritable_by_workers.unwrap_or(false);

    match action {
        "reuse_account" => {
            let account_id = request
                .account_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    BotError::InvalidInput("accountId is required for reuse_account".to_string())
                })?;
            let (account_label, binding) = oauth
                .bind_existing_account(
                    bot_id,
                    provider,
                    account_id,
                    &selected_services,
                    inheritable,
                    request.offer_id.as_deref(),
                )
                .await?;
            Ok(ConnectorQuickConnectResponse {
                provider: provider.as_str().to_string(),
                status: "completed".to_string(),
                session_id: None,
                authorize_url: None,
                user_code: None,
                account_label: Some(account_label),
                binding: Some(binding),
                error_code: None,
                error: None,
            })
        }
        "github_gh_cli" => {
            ensure_provider(provider, BuiltinConnectorProvider::GitHub, action)?;
            connect_github_via_local_token(
                oauth,
                bot_id,
                request.offer_id.as_deref(),
                &selected_services,
                inheritable,
            )
            .await
        }
        "github_device_login" => {
            ensure_provider(provider, BuiltinConnectorProvider::GitHub, action)?;
            start_github_device_login(
                oauth,
                bot_id,
                request.offer_id,
                selected_services,
                inheritable,
            )
            .await
        }
        "linear_auto_oauth" => {
            ensure_provider(provider, BuiltinConnectorProvider::Linear, action)?;
            start_linear_dcr_oauth(
                oauth,
                vault,
                bot_id,
                request.offer_id,
                selected_services,
                inheritable,
            )
            .await
        }
        "slack_manifest_oauth" => {
            ensure_provider(provider, BuiltinConnectorProvider::Slack, action)?;
            start_slack_manifest_oauth(
                oauth,
                vault,
                bot_id,
                bot_name,
                request.offer_id,
                request.config_token.as_deref(),
                selected_services,
                inheritable,
            )
            .await
        }
        other => Err(BotError::InvalidInput(format!(
            "unsupported connector quick-connect action `{other}`"
        ))),
    }
}

fn ensure_provider(
    actual: BuiltinConnectorProvider,
    expected: BuiltinConnectorProvider,
    action: &str,
) -> BotResult<()> {
    if actual != expected {
        return Err(BotError::InvalidInput(format!(
            "action `{action}` requires provider `{}`, got `{}`",
            expected.as_str(),
            actual.as_str()
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// GitHub: local `gh` CLI token reuse & `gh auth login --web` device flow
// ---------------------------------------------------------------------------

async fn connect_github_via_local_token(
    oauth: &ConnectorOAuthManager,
    bot_id: &str,
    offer_id: Option<&str>,
    selected_services: &[String],
    inheritable_by_workers: bool,
) -> BotResult<ConnectorQuickConnectResponse> {
    let installed = probe_gh_cli_installed().await;
    let Some(token) = read_local_github_token(installed).await else {
        return Ok(error_response(
            BuiltinConnectorProvider::GitHub,
            "gh_not_authenticated",
            "No local GitHub CLI login found. Sign in with your browser or paste a Personal Access Token.",
        ));
    };

    let account_label = verify_provider_token(
        oauth.http_client(),
        BuiltinConnectorProvider::GitHub,
        &token,
        None,
    )
    .await?;

    let stored = StoredProviderCredentials {
        provider: BuiltinConnectorProvider::GitHub.as_str().to_string(),
        access_token: token,
        user_access_token: None,
        refresh_token: None,
        client_id: None,
        client_secret: None,
        token_uri: Some(provider_token_url(BuiltinConnectorProvider::GitHub).to_string()),
        expires_at: None,
        scopes: scopes_for_services(BuiltinConnectorProvider::GitHub, selected_services),
        account_label: Some(account_label.clone()),
    };

    let binding = oauth
        .persist_account_and_binding_with_config(
            bot_id,
            BuiltinConnectorProvider::GitHub,
            ConnectorAuthKind::Oauth,
            &account_label,
            &stored,
            selected_services,
            inheritable_by_workers,
            offer_id,
            None,
        )
        .await?;

    Ok(ConnectorQuickConnectResponse {
        provider: BuiltinConnectorProvider::GitHub.as_str().to_string(),
        status: "completed".to_string(),
        session_id: None,
        authorize_url: None,
        user_code: None,
        account_label: Some(account_label),
        binding: Some(binding),
        error_code: None,
        error: None,
    })
}

async fn start_github_device_login(
    oauth: &ConnectorOAuthManager,
    bot_id: &str,
    offer_id: Option<String>,
    selected_services: Vec<String>,
    inheritable_by_workers: bool,
) -> BotResult<ConnectorQuickConnectResponse> {
    if !probe_gh_cli_installed().await {
        return Ok(error_response(
            BuiltinConnectorProvider::GitHub,
            "gh_cli_missing",
            "GitHub CLI (`gh`) is not installed on this machine. Install `gh` or use a Personal Access Token.",
        ));
    }

    let scopes = scopes_for_services(BuiltinConnectorProvider::GitHub, &selected_services);
    let scopes_arg = scopes.join(",");

    let mut cmd = build_background_command("gh");
    cmd.args([
        "auth",
        "login",
        "--hostname",
        "github.com",
        "--git-protocol",
        "https",
        "--web",
        "--scopes",
        &scopes_arg,
    ])
    .env("BROWSER", "false")
    .env("NO_COLOR", "1")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|err| {
        BotError::Internal(anyhow::anyhow!("failed to launch `gh auth login`: {err}"))
    })?;

    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let (line_tx, mut line_rx) = mpsc::channel::<String>(64);
    if let Some(out) = stdout {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(out).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                let _ = tx.send(line).await;
            }
        });
    }
    if let Some(err) = stderr {
        let tx = line_tx.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(err).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                let _ = tx.send(line).await;
            }
        });
    }
    drop(line_tx);

    let mut collected_lines = Vec::new();
    let mut detected_code: Option<String> = None;
    let mut detected_url: Option<String> = None;
    let deadline = tokio::time::Instant::now() + GH_DEVICE_CODE_WAIT_TIMEOUT;

    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, line_rx.recv()).await {
            Ok(Some(line)) => {
                if detected_code.is_none() {
                    detected_code = extract_github_device_code(&line);
                }
                if detected_url.is_none() {
                    detected_url = extract_github_device_url(&line);
                }
                collected_lines.push(line);
                if detected_code.is_some() {
                    // Advance past `Press Enter to open ...` so `gh` polls GitHub's device endpoint.
                    if let Some(mut handle) = stdin.take() {
                        let _ = handle.write_all(b"\n").await;
                        let _ = handle.flush().await;
                    }
                    break;
                }
            }
            Ok(None) | Err(_) => break,
        }
    }

    let Some(user_code) = detected_code else {
        let _ = child.kill().await;
        let detail = collected_lines
            .into_iter()
            .filter(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" | ");
        return Ok(error_response(
            BuiltinConnectorProvider::GitHub,
            "gh_device_start_failed",
            if detail.is_empty() {
                "Could not start GitHub browser sign-in via `gh auth login`. Try pasting a Personal Access Token."
            } else {
                &detail
            },
        ));
    };

    let verify_url = detected_url.unwrap_or_else(|| GITHUB_DEVICE_VERIFICATION_URL.to_string());
    let session_id = oauth
        .register_external_session(
            bot_id,
            offer_id.clone(),
            BuiltinConnectorProvider::GitHub,
            selected_services.clone(),
            inheritable_by_workers,
        )
        .await;

    let oauth_clone = oauth.clone();
    let session_id_clone = session_id.clone();
    let bot_id_owned = bot_id.to_string();
    tokio::spawn(async move {
        // Drain remaining output lines in the background so pipes never block `gh`.
        tokio::spawn(async move {
            while line_rx.recv().await.is_some() {}
        });

        let wait_result = tokio::time::timeout(GH_DEVICE_LOGIN_MAX_DURATION, child.wait()).await;
        match wait_result {
            Ok(Ok(status)) if status.success() => {
                let Some(token) = read_local_github_token(true).await else {
                    oauth_clone
                        .fail_external_session(
                            &session_id_clone,
                            "GitHub CLI login finished, but no token could be read.".to_string(),
                        )
                        .await;
                    return;
                };
                match verify_provider_token(
                    oauth_clone.http_client(),
                    BuiltinConnectorProvider::GitHub,
                    &token,
                    None,
                )
                .await
                {
                    Ok(account_label) => {
                        let stored = StoredProviderCredentials {
                            provider: BuiltinConnectorProvider::GitHub.as_str().to_string(),
                            access_token: token,
                            user_access_token: None,
                            refresh_token: None,
                            client_id: None,
                            client_secret: None,
                            token_uri: Some(
                                provider_token_url(BuiltinConnectorProvider::GitHub).to_string(),
                            ),
                            expires_at: None,
                            scopes: scopes_for_services(
                                BuiltinConnectorProvider::GitHub,
                                &selected_services,
                            ),
                            account_label: Some(account_label.clone()),
                        };
                        match oauth_clone
                            .persist_account_and_binding_with_config(
                                &bot_id_owned,
                                BuiltinConnectorProvider::GitHub,
                                ConnectorAuthKind::Oauth,
                                &account_label,
                                &stored,
                                &selected_services,
                                inheritable_by_workers,
                                offer_id.as_deref(),
                                None,
                            )
                            .await
                        {
                            Ok(binding) => {
                                oauth_clone
                                    .complete_external_session(
                                        &session_id_clone,
                                        account_label,
                                        binding,
                                    )
                                    .await;
                            }
                            Err(err) => {
                                oauth_clone
                                    .fail_external_session(&session_id_clone, err.to_string())
                                    .await;
                            }
                        }
                    }
                    Err(err) => {
                        oauth_clone
                            .fail_external_session(&session_id_clone, err.to_string())
                            .await;
                    }
                }
            }
            Ok(Ok(status)) => {
                oauth_clone
                    .fail_external_session(
                        &session_id_clone,
                        format!("GitHub sign-in was cancelled or exited with status {status}."),
                    )
                    .await;
            }
            Ok(Err(err)) => {
                oauth_clone
                    .fail_external_session(
                        &session_id_clone,
                        format!("GitHub sign-in process failed: {err}"),
                    )
                    .await;
            }
            Err(_) => {
                let _ = child.kill().await;
                oauth_clone
                    .fail_external_session(
                        &session_id_clone,
                        "GitHub sign-in timed out. Please try again.".to_string(),
                    )
                    .await;
            }
        }
    });

    Ok(ConnectorQuickConnectResponse {
        provider: BuiltinConnectorProvider::GitHub.as_str().to_string(),
        status: "pending_device".to_string(),
        session_id: Some(session_id),
        authorize_url: Some(verify_url),
        user_code: Some(user_code),
        account_label: None,
        binding: None,
        error_code: None,
        error: None,
    })
}

/// Extracts a GitHub device one-time code (`XXXX-XXXX`, 8 uppercase hex/alnum chars split by `-`).
pub fn extract_github_device_code(line: &str) -> Option<String> {
    for raw_token in line.split_whitespace() {
        let token = raw_token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-');
        if token.len() == 9 {
            let bytes = token.as_bytes();
            if bytes[4] == b'-'
                && bytes[..4]
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                && bytes[5..]
                    .iter()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                return Some(token.to_string());
            }
        }
    }
    None
}

fn extract_github_device_url(line: &str) -> Option<String> {
    for token in line.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| c == '.' || c == ',' || c == ')' || c == '(');
        if trimmed.starts_with("https://github.com/login/device") {
            return Some(trimmed.to_string());
        }
    }
    None
}

async fn probe_gh_cli_installed() -> bool {
    let mut cmd = build_background_command("gh");
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    matches!(
        tokio::time::timeout(CLI_PROBE_TIMEOUT, cmd.status()).await,
        Ok(Ok(status)) if status.success()
    )
}

async fn read_local_github_token(gh_installed: bool) -> Option<String> {
    if gh_installed {
        let mut cmd = build_background_command("gh");
        cmd.args(["auth", "token"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Ok(Ok(output)) = tokio::time::timeout(CLI_PROBE_TIMEOUT, cmd.output()).await
            && output.status.success()
        {
            let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !token.is_empty() {
                return Some(token);
            }
        }
    }
    for env_key in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(val) = std::env::var(env_key) {
            let trimmed = val.trim().to_string();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn build_background_command(program: &str) -> Command {
    let cmd = Command::new(program);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = cmd;
        cmd.creation_flags(CREATE_NO_WINDOW);
        return cmd;
    }
    #[cfg(not(windows))]
    {
        cmd
    }
}

// ---------------------------------------------------------------------------
// Linear: OAuth 2.1 Dynamic Client Registration (RFC 7591) + PKCE
// ---------------------------------------------------------------------------

async fn start_linear_dcr_oauth(
    oauth: &ConnectorOAuthManager,
    vault: &Arc<dyn CredentialVault>,
    bot_id: &str,
    offer_id: Option<String>,
    selected_services: Vec<String>,
    inheritable_by_workers: bool,
) -> BotResult<ConnectorQuickConnectResponse> {
    let redirect_uri = oauth.ensure_redirect_uri().await?;
    let client_id = resolve_or_register_linear_dcr_client(
        oauth.http_client(),
        vault,
        &redirect_uri,
    )
    .await?;

    let started = oauth
        .start_custom_oauth(
            bot_id,
            offer_id,
            BuiltinConnectorProvider::Linear,
            client_id,
            None,
            LINEAR_MCP_AUTHORIZE_URL,
            LINEAR_MCP_TOKEN_URL.to_string(),
            Some(LINEAR_MCP_ENDPOINT_URL.to_string()),
            redirect_uri,
            selected_services,
            inheritable_by_workers,
        )
        .await?;

    Ok(ConnectorQuickConnectResponse {
        provider: BuiltinConnectorProvider::Linear.as_str().to_string(),
        status: "pending_browser".to_string(),
        session_id: Some(started.session_id),
        authorize_url: Some(started.authorize_url),
        user_code: None,
        account_label: None,
        binding: None,
        error_code: None,
        error: None,
    })
}

async fn resolve_or_register_linear_dcr_client(
    http_client: &reqwest::Client,
    vault: &Arc<dyn CredentialVault>,
    redirect_uri: &str,
) -> BotResult<String> {
    if let Ok(Some(raw)) = vault.get_secret(HOST_LINEAR_DCR_CLIENT_VAULT_KEY).await
        && let Ok(cached) = serde_json::from_str::<CachedLinearDcrClient>(&raw)
        && cached.redirect_uri == redirect_uri
        && !cached.client_id.trim().is_empty()
    {
        return Ok(cached.client_id);
    }

    let payload = json!({
        "client_name": "Dimo",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    });
    let resp = http_client
        .post(LINEAR_MCP_REGISTER_URL)
        .header("Accept", "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "Linear OAuth client registration network error: {err}"
            ))
        })?;
    let status = resp.status();
    let body: Value = resp.json().await.map_err(|err| {
        BotError::Internal(anyhow::anyhow!(
            "invalid JSON from Linear OAuth registration endpoint: {err}"
        ))
    })?;
    let client_id = parse_linear_dcr_client_id(status.is_success(), &body)?;

    let cached = CachedLinearDcrClient {
        client_id: client_id.clone(),
        redirect_uri: redirect_uri.to_string(),
        created_at: Utc::now().to_rfc3339(),
    };
    if let Ok(serialized) = serde_json::to_string(&cached) {
        let _ = vault
            .set_secret(HOST_LINEAR_DCR_CLIENT_VAULT_KEY, &serialized)
            .await;
    }

    Ok(client_id)
}

pub fn parse_linear_dcr_client_id(is_success: bool, body: &Value) -> BotResult<String> {
    if !is_success {
        let detail = body
            .get("error_description")
            .or_else(|| body.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("Linear OAuth client registration rejected");
        return Err(BotError::InvalidInput(format!(
            "Linear OAuth registration failed: {detail}"
        )));
    }
    body.get("client_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            BotError::InvalidInput(
                "Linear OAuth registration did not return a client_id".to_string(),
            )
        })
}

// ---------------------------------------------------------------------------
// Slack: Orca App Manifest API (`tooling.tokens.rotate` + `apps.manifest.create`)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
async fn start_slack_manifest_oauth(
    oauth: &ConnectorOAuthManager,
    vault: &Arc<dyn CredentialVault>,
    bot_id: &str,
    bot_name: &str,
    offer_id: Option<String>,
    supplied_config_token: Option<&str>,
    selected_services: Vec<String>,
    inheritable_by_workers: bool,
) -> BotResult<ConnectorQuickConnectResponse> {
    let raw_token = match supplied_config_token
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(token) => token.to_string(),
        None => match load_saved_slack_config_token(vault).await {
            Some(saved) => saved,
            None => {
                return Ok(error_response(
                    BuiltinConnectorProvider::Slack,
                    "slack_config_token_required",
                    "Paste your Slack App Configuration Refresh Token (`xoxe-1-...`) from api.slack.com/apps.",
                ));
            }
        },
    };

    match classify_slack_config_token(&raw_token) {
        SlackConfigTokenKind::AccessTokenMistake => {
            return Ok(error_response(
                BuiltinConnectorProvider::Slack,
                "slack_access_token_pasted",
                "That looks like the Access Token (`xoxe.xoxp-...`). Please copy the Refresh Token (`xoxe-1-...`) instead.",
            ));
        }
        SlackConfigTokenKind::Invalid => {
            return Ok(error_response(
                BuiltinConnectorProvider::Slack,
                "slack_config_token_invalid",
                "Expected a Slack App Configuration Refresh Token starting with `xoxe-1-`.",
            ));
        }
        SlackConfigTokenKind::Refresh => {}
    }

    // 1. Rotate the refresh token to obtain a fresh config access token + rotated refresh token.
    let rotate_resp = oauth
        .http_client()
        .post(SLACK_ROTATE_URL)
        .form(&[("refresh_token", raw_token.as_str())])
        .send()
        .await
        .map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "Slack tooling.tokens.rotate network error: {err}"
            ))
        })?;
    let rotate_body: Value = rotate_resp.json().await.map_err(|err| {
        BotError::Internal(anyhow::anyhow!(
            "invalid JSON from Slack tooling.tokens.rotate: {err}"
        ))
    })?;
    if rotate_body.get("ok").and_then(Value::as_bool) != Some(true) {
        let err_code = rotate_body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("invalid_refresh_token");
        return Ok(error_response(
            BuiltinConnectorProvider::Slack,
            "slack_config_token_rejected",
            &format!(
                "Slack rejected the configuration token ({err_code}). Generate a fresh token at api.slack.com/apps."
            ),
        ));
    }

    let config_access_token = rotate_body
        .get("token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            BotError::InvalidInput("Slack did not return a configuration access token".to_string())
        })?
        .to_string();
    let rotated_refresh_token = rotate_body
        .get("refresh_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&raw_token)
        .to_string();

    save_slack_config_token(vault, &rotated_refresh_token).await;

    // 2. Ensure loopback redirect URI and auto-create a dedicated Slack App via Manifest API.
    let redirect_uri = oauth.ensure_redirect_uri().await?;
    let manifest = build_slack_app_manifest(bot_name, &redirect_uri, &selected_services);
    let manifest_str = serde_json::to_string(&manifest).map_err(|err| {
        BotError::Internal(anyhow::anyhow!("serialize Slack manifest: {err}"))
    })?;

    let create_resp = oauth
        .http_client()
        .post(SLACK_MANIFEST_CREATE_URL)
        .bearer_auth(&config_access_token)
        .json(&json!({ "manifest": manifest_str }))
        .send()
        .await
        .map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "Slack apps.manifest.create network error: {err}"
            ))
        })?;
    let create_body: Value = create_resp.json().await.map_err(|err| {
        BotError::Internal(anyhow::anyhow!(
            "invalid JSON from Slack apps.manifest.create: {err}"
        ))
    })?;
    if create_body.get("ok").and_then(Value::as_bool) != Some(true) {
        let err_code = create_body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("manifest_create_failed");
        return Ok(error_response(
            BuiltinConnectorProvider::Slack,
            "slack_manifest_create_failed",
            &format!("Slack could not create the app automatically ({err_code})."),
        ));
    }

    let credentials = create_body.get("credentials").ok_or_else(|| {
        BotError::InvalidInput("Slack apps.manifest.create did not return credentials".to_string())
    })?;
    let client_id = credentials
        .get("client_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            BotError::InvalidInput("Slack manifest response missing client_id".to_string())
        })?
        .to_string();
    let client_secret = credentials
        .get("client_secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            BotError::InvalidInput("Slack manifest response missing client_secret".to_string())
        })?
        .to_string();

    // 3. Start loopback OAuth with the auto-provisioned credentials (never exposed to the user).
    let started = oauth
        .start_oauth(ConnectorOAuthStartRequest {
            bot_id: bot_id.to_string(),
            offer_id,
            provider: BuiltinConnectorProvider::Slack.as_str().to_string(),
            client_id,
            client_secret: Some(client_secret),
            selected_services,
            inheritable_by_workers: Some(inheritable_by_workers),
            custom_redirect_uri: Some(redirect_uri),
        })
        .await?;

    Ok(ConnectorQuickConnectResponse {
        provider: BuiltinConnectorProvider::Slack.as_str().to_string(),
        status: "pending_browser".to_string(),
        session_id: Some(started.session_id),
        authorize_url: Some(started.authorize_url),
        user_code: None,
        account_label: None,
        binding: None,
        error_code: None,
        error: None,
    })
}

/// Builds a Slack App Manifest JSON with bot identity, scopes, and Dimo loopback redirect URI.
pub fn build_slack_app_manifest(
    bot_name: &str,
    redirect_uri: &str,
    selected_services: &[String],
) -> Value {
    let clean_bot = bot_name.trim();
    let raw_display = if clean_bot.is_empty() {
        "Dimo Bot".to_string()
    } else {
        format!("Dimo - {clean_bot}")
    };
    let app_name = truncate_chars(&raw_display, 35);
    let bot_display = truncate_chars(
        if clean_bot.is_empty() {
            "Dimo Bot"
        } else {
            clean_bot
        },
        35,
    );

    let bot_scopes = scopes_for_services(BuiltinConnectorProvider::Slack, selected_services);
    let mut scopes_obj = json!({
        "bot": bot_scopes,
    });
    if selected_services.iter().any(|s| s == "search") {
        scopes_obj["user"] = json!(["search:read"]);
    }

    json!({
        "display_information": {
            "name": app_name,
            "description": "Connected to Dimo Bot via local OAuth"
        },
        "features": {
            "bot_user": {
                "display_name": bot_display,
                "always_online": false
            }
        },
        "oauth_config": {
            "redirect_urls": [redirect_uri],
            "scopes": scopes_obj
        },
        "settings": {
            "org_deploy_enabled": false,
            "socket_mode_enabled": false,
            "token_rotation_enabled": false
        }
    })
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    raw.chars().take(max_chars).collect()
}

async fn load_saved_slack_config_token(vault: &Arc<dyn CredentialVault>) -> Option<String> {
    let raw = vault
        .get_secret(HOST_SLACK_CONFIG_TOKEN_VAULT_KEY)
        .await
        .ok()??;
    serde_json::from_str::<StoredSlackConfigToken>(&raw)
        .ok()
        .map(|s| s.refresh_token)
        .filter(|t| !t.trim().is_empty())
}

async fn save_slack_config_token(vault: &Arc<dyn CredentialVault>, refresh_token: &str) {
    let payload = StoredSlackConfigToken {
        refresh_token: refresh_token.to_string(),
        updated_at: Utc::now().to_rfc3339(),
    };
    if let Ok(serialized) = serde_json::to_string(&payload) {
        let _ = vault
            .set_secret(HOST_SLACK_CONFIG_TOKEN_VAULT_KEY, &serialized)
            .await;
    }
}

fn error_response(
    provider: BuiltinConnectorProvider,
    code: &str,
    message: &str,
) -> ConnectorQuickConnectResponse {
    ConnectorQuickConnectResponse {
        provider: provider.as_str().to_string(),
        status: "error".to_string(),
        session_id: None,
        authorize_url: None,
        user_code: None,
        account_label: None,
        binding: None,
        error_code: Some(code.to_string()),
        error: Some(message.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_github_device_code_from_gh_cli_output() {
        assert_eq!(
            extract_github_device_code("! First copy your one-time code: A1B2-C3D4"),
            Some("A1B2-C3D4".to_string())
        );
        assert_eq!(
            extract_github_device_code("One-time code: 9F8E-7D6C."),
            Some("9F8E-7D6C".to_string())
        );
        assert_eq!(
            extract_github_device_code("Press Enter to open https://github.com/login/device"),
            None
        );
    }

    #[test]
    fn classifies_slack_config_tokens_and_catches_access_token_mistake() {
        assert_eq!(
            classify_slack_config_token("xoxe-1-MyRefreshTokenValue123456"),
            SlackConfigTokenKind::Refresh
        );
        assert_eq!(
            classify_slack_config_token("xoxe.xoxp-1-MyAccessTokenValue123456"),
            SlackConfigTokenKind::AccessTokenMistake
        );
        assert_eq!(
            classify_slack_config_token("xoxb-1234567890"),
            SlackConfigTokenKind::Invalid
        );
    }

    #[test]
    fn builds_valid_slack_manifest_with_35_char_name_limit_and_scopes() {
        let manifest = build_slack_app_manifest(
            "A Very Long Assistant Bot Name Exceeding Thirty Five Characters",
            "http://127.0.0.1:43821/oauth/callback",
            &["channels_read".to_string(), "chat_write".to_string(), "search".to_string()],
        );
        let name = manifest["display_information"]["name"].as_str().unwrap();
        assert!(name.chars().count() <= 35);
        assert_eq!(
            manifest["oauth_config"]["redirect_urls"][0],
            "http://127.0.0.1:43821/oauth/callback"
        );
        let bot_scopes = manifest["oauth_config"]["scopes"]["bot"].as_array().unwrap();
        assert!(bot_scopes.iter().any(|v| v == "chat:write"));
        assert!(bot_scopes.iter().any(|v| v == "channels:read"));
        assert_eq!(
            manifest["oauth_config"]["scopes"]["user"][0],
            "search:read"
        );
    }

    #[test]
    fn parses_linear_dcr_response() {
        let ok = parse_linear_dcr_client_id(true, &json!({ "client_id": "lin_dcr_123" })).unwrap();
        assert_eq!(ok, "lin_dcr_123");

        let err = parse_linear_dcr_client_id(
            false,
            &json!({ "error": "invalid_redirect_uri", "error_description": "bad uri" }),
        )
        .unwrap_err();
        assert!(err.to_string().contains("bad uri"));
    }
}
