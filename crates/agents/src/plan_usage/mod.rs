//! Subscription plan / rate-limit usage probes for agents that expose them.
//!
//! Codex is probed through the ACP-installed `codex app-server` and the
//! `auth.json` Settings login already writes. Claude Code uses the OAuth
//! usage endpoint and `CLAUDE_CONFIG_DIR` from Settings. OpenCode Go and Kimi
//! Code use their official usage HTTP APIs and the same credential files as
//! Settings login. Grok and Cursor keep their official account endpoints.
//! Antigravity invokes the official `agy -p /usage --output-format json` CLI
//! command without touching OAuth tokens directly. None of the probes touch
//! live agent connections.
//!
//! Gemini, Qoder, and CodeBuddy stay unsupported: Gemini has no separate ACP
//! login, and the other two only expose quota through private cookies.

use std::{
    collections::HashMap,
    env,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Duration,
};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::ChildStdout,
    time::timeout,
};
use ts_rs::TS;
use workspace_utils::process::new_hidden_tokio_command;

use crate::{AgentId, cursor_auth, metadata};

const CODEX_APP_SERVER_TIMEOUT_SECS: u64 = 20;
const CLAUDE_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const CLAUDE_OAUTH_BETA_HEADER: &str = "oauth-2025-04-20";
/// The usage endpoint expects a Claude Code user agent; other agents land in
/// an aggressively rate-limited bucket.
const CLAUDE_USAGE_USER_AGENT: &str = "claude-code/2.1.2";
const CLAUDE_USAGE_TIMEOUT_SECS: u64 = 15;
const GROK_SETTINGS_URL: &str = "https://cli-chat-proxy.grok.com/v1/settings";
/// `format=credits` is the shape the Grok CLI itself reads. The unparameterized
/// response only describes pay-as-you-go monthly billing, so subscription
/// accounts get `monthlyLimit: 0` and no usable window.
const GROK_BILLING_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
const GROK_USAGE_USER_AGENT: &str = "grok-cli";
const GROK_USAGE_TIMEOUT_SECS: u64 = 15;
const GROK_OIDC_DISCOVERY_URL: &str = "https://auth.x.ai/.well-known/openid-configuration";
/// Nginx routes the CLI proxy to OAuth only when this header is present.
const GROK_TOKEN_AUTH_HEADER: &str = "xai-grok-cli";
const GROK_CLIENT_VERSION: &str = "1.0.13";
const CURSOR_PERIOD_USAGE_URL: &str =
    "https://api2.cursor.sh/aiserver.v1.DashboardService/GetCurrentPeriodUsage";
const CURSOR_PLAN_INFO_URL: &str =
    "https://api2.cursor.sh/aiserver.v1.DashboardService/GetPlanInfo";
const CURSOR_USAGE_USER_AGENT: &str = "cursor-agent";
const CURSOR_USAGE_TIMEOUT_SECS: u64 = 15;
const OPENCODE_GO_USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
const OPENCODE_GO_USAGE_TIMEOUT_SECS: u64 = 15;
const KIMI_CODING_BASE_CN: &str = "https://api.kimi.com/coding/v1";
const KIMI_CODING_BASE_GLOBAL: &str = "https://api.kimi.ai/coding/v1";
const KIMI_TOKEN_URL: &str = "https://auth.kimi.com/api/oauth/token";
const KIMI_OAUTH_CLIENT_ID: &str = "17e5f671-d194-4dfb-9706-5516cb48c098";
const KIMI_USAGE_TIMEOUT_SECS: u64 = 15;

/// Where a plan probe should look, beyond process environment and default homes.
/// The application service fills this from the ACP installation and the
/// Settings environment the subscription login already saved.
#[derive(Debug, Clone, Default)]
pub struct PlanProbeContext {
    pub codex_executable: Option<PathBuf>,
    pub antigravity_executable: Option<PathBuf>,
    pub claude_config_dir: Option<PathBuf>,
    pub environment: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlanUsageWindow {
    /// Stable window identifier the frontend maps to a localized label.
    /// Codex: `primary` / `secondary`. Claude: `five_hour` / `seven_day` /
    /// `seven_day_opus` / `seven_day_sonnet` / `extra_usage`. Grok: `weekly` /
    /// `monthly` / `plan_period`. Cursor: `cursor_models` / `other_models`.
    /// Antigravity: `gemini_five_hour` / `gemini_weekly` /
    /// `claude_gpt_five_hour` / `claude_gpt_weekly` / `argon_five_hour` /
    /// `argon_weekly`.
    pub id: String,
    pub used_percent: Option<f64>,
    #[ts(type = "number | null")]
    pub window_minutes: Option<i64>,
    #[ts(type = "number | null")]
    pub resets_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlanCredits {
    pub balance: Option<String>,
    pub unlimited: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentPlanUsage {
    pub plan_type: Option<String>,
    pub windows: Vec<PlanUsageWindow>,
    pub credits: Option<PlanCredits>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[ts(use_ts_enum)]
#[ts(export)]
pub enum PlanUsageUnavailableReason {
    UnsupportedAgent,
    CliNotFound,
    NotLoggedIn,
    TokenExpired,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
#[ts(export)]
pub enum PlanUsageResult {
    Ok { usage: AgentPlanUsage },
    Unavailable { reason: PlanUsageUnavailableReason },
    Error { message: String },
}

impl PlanUsageResult {
    pub(crate) fn unavailable(reason: PlanUsageUnavailableReason) -> Self {
        Self::Unavailable { reason }
    }

    pub(crate) fn error(message: impl Into<String>) -> Self {
        Self::Error {
            message: message.into(),
        }
    }
}

const PLAN_USAGE_CACHE_TTL: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
struct CachedPlanUsage {
    usage: AgentPlanUsage,
    cached_at: std::time::Instant,
}

fn plan_usage_cache() -> &'static Mutex<HashMap<AgentId, CachedPlanUsage>> {
    static CACHE: OnceLock<Mutex<HashMap<AgentId, CachedPlanUsage>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn cached_plan_usage(agent_id: &AgentId) -> Option<AgentPlanUsage> {
    plan_usage_cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(agent_id).map(|entry| entry.usage.clone()))
}

fn fresh_cached_plan_usage(agent_id: &AgentId) -> Option<AgentPlanUsage> {
    plan_usage_cache().lock().ok().and_then(|cache| {
        cache
            .get(agent_id)
            .filter(|entry| entry.cached_at.elapsed() < PLAN_USAGE_CACHE_TTL)
            .map(|entry| entry.usage.clone())
    })
}

pub async fn probe_plan_usage(agent_id: &AgentId) -> PlanUsageResult {
    probe_plan_usage_with(agent_id, &PlanProbeContext::default()).await
}

pub async fn probe_plan_usage_with(
    agent_id: &AgentId,
    context: &PlanProbeContext,
) -> PlanUsageResult {
    if let Some(usage) = fresh_cached_plan_usage(agent_id) {
        return PlanUsageResult::Ok { usage };
    }
    let result = match agent_id.as_str() {
        "claude_code" => probe_claude_plan_usage(context).await,
        "codex" => probe_codex_plan_usage(context).await,
        "grok" => probe_grok_plan_usage().await,
        "cursor" => probe_cursor_plan_usage().await,
        "opencode" => probe_opencode_go_plan_usage(context).await,
        "kimi_code" => probe_kimi_plan_usage(context).await,
        "antigravity" => crate::antigravity_plan::probe_antigravity_plan_usage(context).await,
        // Gemini has no ACP credential of its own. Qoder and CodeBuddy have no
        // stable public quota API.
        _ => PlanUsageResult::unavailable(PlanUsageUnavailableReason::UnsupportedAgent),
    };
    if let PlanUsageResult::Ok { usage } = &result
        && let Ok(mut cache) = plan_usage_cache().lock()
    {
        cache.insert(
            agent_id.clone(),
            CachedPlanUsage {
                usage: usage.clone(),
                cached_at: std::time::Instant::now(),
            },
        );
    }
    result
}

// ── Codex: one-shot `codex app-server` JSON-RPC probe ──────────────────────

fn existing_file(path: impl Into<PathBuf>) -> Option<PathBuf> {
    let path = path.into();
    path.is_file().then_some(path)
}

fn npm_codex_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    if let Some(app_data) = env::var_os("APPDATA") {
        let npm_dir = PathBuf::from(app_data).join("npm");
        candidates.push(npm_dir.join("codex.exe"));
        candidates.push(npm_dir.join("codex.cmd"));
        candidates.push(npm_dir.join("codex"));
    }

    if let Some(profile) = env::var_os("USERPROFILE") {
        let npm_dir = PathBuf::from(profile)
            .join("AppData")
            .join("Roaming")
            .join("npm");
        candidates.push(npm_dir.join("codex.exe"));
        candidates.push(npm_dir.join("codex.cmd"));
        candidates.push(npm_dir.join("codex"));
    }

    candidates
}

fn context_env(context: &PlanProbeContext, key: &str) -> Option<String> {
    context
        .environment
        .get(key)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            env::var(key)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
}

fn resolve_codex_command_path(context: &PlanProbeContext) -> Option<PathBuf> {
    if let Some(path) = context.codex_executable.clone().and_then(existing_file) {
        return Some(path);
    }
    if let Some(path) = context_env(context, "CODEX_BIN")
        .map(PathBuf::from)
        .and_then(existing_file)
    {
        return Some(path);
    }
    if let Some(path) = env::var_os("CODEX_BIN").and_then(existing_file) {
        return Some(path);
    }

    for name in ["codex.exe", "codex.cmd", "codex"] {
        if let Ok(path) = which::which(name) {
            return Some(path);
        }
    }

    npm_codex_candidates().into_iter().find_map(existing_file)
}

async fn write_app_server_message(
    stdin: &mut tokio::process::ChildStdin,
    value: Value,
) -> Result<(), String> {
    let mut line = serde_json::to_string(&value).map_err(|error| error.to_string())?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|error| error.to_string())
}

fn response_error_message(value: &Value) -> Option<String> {
    let error = value.get("error")?;
    if let Some(message) = error.as_str() {
        return Some(message.to_string());
    }
    if let Some(message) = error.get("message").and_then(Value::as_str) {
        return Some(message.to_string());
    }
    Some(error.to_string())
}

async fn read_app_server_response(
    lines: &mut Lines<BufReader<ChildStdout>>,
    target_id: u64,
) -> Result<Value, String> {
    loop {
        let line = lines
            .next_line()
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "Codex app-server closed before responding.".to_string())?;

        if line.trim().is_empty() {
            continue;
        }

        let value: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(_) => continue,
        };

        if value.get("id").and_then(Value::as_u64) != Some(target_id) {
            continue;
        }

        if let Some(message) = response_error_message(&value) {
            return Err(message);
        }

        return Ok(value.get("result").cloned().unwrap_or(value));
    }
}

fn codex_auth_file(context: &PlanProbeContext) -> Option<PathBuf> {
    if let Some(home) = context_env(context, "CODEX_HOME") {
        return Some(PathBuf::from(home).join("auth.json"));
    }
    metadata::codex_auth_path()
}

async fn probe_codex_plan_usage(context: &PlanProbeContext) -> PlanUsageResult {
    if !codex_auth_file(context).is_some_and(|path| path.is_file()) {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
    }

    let Some(codex_path) = resolve_codex_command_path(context) else {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::CliNotFound);
    };

    let mut command = new_hidden_tokio_command(&codex_path, ["app-server"]);
    if let Some(home) = context_env(context, "CODEX_HOME") {
        command.env("CODEX_HOME", home);
    }
    let mut child = match command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return PlanUsageResult::error(format!(
                "Failed to start Codex app-server from {}: {error}",
                codex_path.display()
            ));
        }
    };

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill().await;
        return PlanUsageResult::error("Codex app-server stdin is unavailable.");
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill().await;
        return PlanUsageResult::error("Codex app-server stdout is unavailable.");
    };

    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while matches!(lines.next_line().await, Ok(Some(_))) {}
        });
    }

    let mut stdout_lines = BufReader::new(stdout).lines();
    let init_params = json!({
        "clientInfo": {
            "name": "dimo",
            "title": "Dimo",
            "version": env!("CARGO_PKG_VERSION")
        },
        "capabilities": {
            "experimentalApi": true
        }
    });

    let exchange = timeout(Duration::from_secs(CODEX_APP_SERVER_TIMEOUT_SECS), async {
        write_app_server_message(
            &mut stdin,
            json!({ "id": 1, "method": "initialize", "params": init_params }),
        )
        .await?;
        read_app_server_response(&mut stdout_lines, 1).await?;

        write_app_server_message(&mut stdin, json!({ "method": "initialized" })).await?;
        write_app_server_message(
            &mut stdin,
            json!({ "id": 2, "method": "account/rateLimits/read", "params": null }),
        )
        .await?;
        read_app_server_response(&mut stdout_lines, 2).await
    })
    .await;

    let _ = child.kill().await;

    match exchange {
        Ok(Ok(result)) => match map_codex_rate_limits(&result) {
            Some(usage) => PlanUsageResult::Ok { usage },
            None => PlanUsageResult::error("Codex app-server returned no rate-limit data."),
        },
        Ok(Err(message)) => PlanUsageResult::error(message),
        Err(_) => PlanUsageResult::error("Timed out while reading Codex account rate limits."),
    }
}

/// Reset timestamps arrive as epoch seconds or milliseconds depending on the
/// Codex version; normalize to milliseconds.
fn normalize_epoch_ms(value: f64) -> i64 {
    if value > 1_000_000_000_000.0 {
        value as i64
    } else {
        (value * 1000.0) as i64
    }
}

fn map_codex_window(id: &str, window: &Value) -> Option<PlanUsageWindow> {
    if !window.is_object() {
        return None;
    }
    Some(PlanUsageWindow {
        id: id.to_string(),
        used_percent: window.get("usedPercent").and_then(Value::as_f64),
        window_minutes: window.get("windowDurationMins").and_then(Value::as_i64),
        resets_at_ms: window
            .get("resetsAt")
            .and_then(Value::as_f64)
            .map(normalize_epoch_ms),
    })
}

fn map_codex_rate_limits(result: &Value) -> Option<AgentPlanUsage> {
    let snapshot = result
        .get("rateLimitsByLimitId")
        .and_then(|by_id| by_id.get("codex"))
        .filter(|value| value.is_object())
        .or_else(|| result.get("rateLimits").filter(|value| value.is_object()))?;

    let mut windows = Vec::new();
    if let Some(window) = snapshot
        .get("primary")
        .and_then(|value| map_codex_window("primary", value))
    {
        windows.push(window);
    }
    if let Some(window) = snapshot
        .get("secondary")
        .and_then(|value| map_codex_window("secondary", value))
    {
        windows.push(window);
    }

    let credits = snapshot
        .get("credits")
        .filter(|value| value.is_object())
        .map(|credits| PlanCredits {
            balance: credits
                .get("balance")
                .and_then(Value::as_str)
                .map(str::to_string),
            unlimited: credits
                .get("unlimited")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        });

    Some(AgentPlanUsage {
        plan_type: snapshot
            .get("planType")
            .and_then(Value::as_str)
            .map(str::to_string),
        windows,
        credits,
    })
}

// ── Claude Code: OAuth usage endpoint with locally stored credentials ──────

struct ClaudeOauthCredentials {
    access_token: String,
    expires_at_ms: Option<i64>,
    subscription_type: Option<String>,
}

fn parse_claude_credentials_json(raw: &str) -> Option<ClaudeOauthCredentials> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let oauth = value.get("claudeAiOauth")?;
    let access_token = oauth.get("accessToken").and_then(Value::as_str)?;
    if access_token.is_empty() {
        return None;
    }
    Some(ClaudeOauthCredentials {
        access_token: access_token.to_string(),
        expires_at_ms: oauth.get("expiresAt").and_then(Value::as_i64),
        subscription_type: oauth
            .get("subscriptionType")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

fn claude_credential_paths(context: &PlanProbeContext) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut push = |path: PathBuf| {
        if !paths.contains(&path) {
            paths.push(path);
        }
    };
    if let Some(dir) = &context.claude_config_dir {
        push(dir.join(".credentials.json"));
    }
    if let Some(dir) = context_env(context, "CLAUDE_CONFIG_DIR") {
        push(PathBuf::from(dir).join(".credentials.json"));
    }
    if let Some(home) = dirs::home_dir() {
        push(home.join(".claude").join(".credentials.json"));
    }
    paths
}

#[cfg(target_os = "macos")]
async fn read_claude_keychain_credentials() -> Option<String> {
    let output = new_hidden_tokio_command(
        "security",
        [
            "find-generic-password",
            "-s",
            "Claude Code-credentials",
            "-w",
        ],
    )
    .output()
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8(output.stdout).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

#[cfg(not(target_os = "macos"))]
async fn read_claude_keychain_credentials() -> Option<String> {
    None
}

async fn load_claude_credentials(
    context: &PlanProbeContext,
) -> Result<ClaudeOauthCredentials, PlanUsageResult> {
    if let Some(token) = context_env(context, "CLAUDE_CODE_OAUTH_TOKEN") {
        return Ok(ClaudeOauthCredentials {
            access_token: token,
            expires_at_ms: None,
            subscription_type: None,
        });
    }

    for path in claude_credential_paths(context) {
        if let Ok(raw) = tokio::fs::read_to_string(&path).await
            && let Some(credentials) = parse_claude_credentials_json(&raw)
        {
            return Ok(credentials);
        }
    }

    if let Some(raw) = read_claude_keychain_credentials().await
        && let Some(credentials) = parse_claude_credentials_json(&raw)
    {
        return Ok(credentials);
    }

    Err(PlanUsageResult::unavailable(
        PlanUsageUnavailableReason::NotLoggedIn,
    ))
}

fn is_token_expired(expires_at_ms: Option<i64>, now_ms: i64) -> bool {
    expires_at_ms.is_some_and(|expires_at| expires_at <= now_ms)
}

async fn probe_claude_plan_usage(context: &PlanProbeContext) -> PlanUsageResult {
    let credentials = match load_claude_credentials(context).await {
        Ok(credentials) => credentials,
        Err(result) => return result,
    };

    let now_ms = chrono::Utc::now().timestamp_millis();
    if is_token_expired(credentials.expires_at_ms, now_ms) {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::TokenExpired);
    }

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(CLAUDE_USAGE_TIMEOUT_SECS))
        .build()
    {
        Ok(client) => client,
        Err(error) => return PlanUsageResult::error(error.to_string()),
    };

    let response = match client
        .get(CLAUDE_USAGE_URL)
        .header(
            "Authorization",
            format!("Bearer {}", credentials.access_token),
        )
        .header("anthropic-beta", CLAUDE_OAUTH_BETA_HEADER)
        .header("User-Agent", CLAUDE_USAGE_USER_AGENT)
        .header("Content-Type", "application/json")
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return PlanUsageResult::error(error.to_string()),
    };

    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::TokenExpired);
    }
    if !status.is_success() {
        return PlanUsageResult::error(format!("Claude usage endpoint returned {status}."));
    }

    match response.json::<Value>().await {
        Ok(value) => PlanUsageResult::Ok {
            usage: map_claude_usage(&value, credentials.subscription_type),
        },
        Err(error) => PlanUsageResult::error(error.to_string()),
    }
}

fn parse_rfc3339_ms(value: &Value) -> Option<i64> {
    let raw = value.as_str()?;
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|instant| instant.timestamp_millis())
}

fn map_claude_window(
    id: &str,
    window: &Value,
    window_minutes: Option<i64>,
) -> Option<PlanUsageWindow> {
    if !window.is_object() {
        return None;
    }
    Some(PlanUsageWindow {
        id: id.to_string(),
        used_percent: window.get("utilization").and_then(Value::as_f64),
        window_minutes,
        resets_at_ms: window.get("resets_at").and_then(parse_rfc3339_ms),
    })
}

fn map_claude_usage(value: &Value, subscription_type: Option<String>) -> AgentPlanUsage {
    let mut windows = Vec::new();
    for (id, minutes) in [
        ("five_hour", Some(300)),
        ("seven_day", Some(10_080)),
        ("seven_day_opus", Some(10_080)),
        ("seven_day_sonnet", Some(10_080)),
    ] {
        if let Some(window) = value
            .get(id)
            .and_then(|window| map_claude_window(id, window, minutes))
        {
            windows.push(window);
        }
    }

    if let Some(extra) = value.get("extra_usage")
        && extra
            .get("is_enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        windows.push(PlanUsageWindow {
            id: "extra_usage".to_string(),
            used_percent: extra.get("utilization").and_then(Value::as_f64),
            window_minutes: None,
            resets_at_ms: None,
        });
    }

    AgentPlanUsage {
        plan_type: subscription_type.map(|plan| capitalize_plan(&plan)),
        windows,
        credits: None,
    }
}

fn capitalize_plan(raw: &str) -> String {
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn json_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().map(|n| n as i64))
        .or_else(|| value.as_f64().map(|n| n as i64))
        .or_else(|| value.as_str().and_then(|raw| raw.parse().ok()))
}

fn wrapped_number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| {
        value
            .get("val")
            .and_then(|inner| inner.as_f64().or_else(|| inner.as_i64().map(|n| n as f64)))
    })
}

fn http_client(timeout_secs: u64) -> Result<reqwest::Client, PlanUsageResult> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|error| PlanUsageResult::error(error.to_string()))
}

fn plan_usage_from_status(status: reqwest::StatusCode, agent: &str) -> Option<PlanUsageResult> {
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Some(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::TokenExpired,
        ));
    }
    if !status.is_success() {
        return Some(PlanUsageResult::error(format!(
            "{agent} usage endpoint returned {status}."
        )));
    }
    None
}


mod grok;
use grok::*;

#[cfg(test)]
mod tests;
