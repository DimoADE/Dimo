//! Antigravity subscription quota via the official `agy` CLI.
//!
//! Invokes `agy -p /usage --output-format json --print-timeout 20s` (with
//! `AGY_CLI_DISABLE_AUTO_UPDATE=true`) after verifying `agy --version >= 1.1.11`
//! so `/usage` executes as a zero-token built-in slash command instead of a
//! billed prompt. Does not read OAuth tokens or call internal Google endpoints
//! directly.

use std::{
    collections::HashMap,
    env,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime},
};

use serde_json::Value;
use tokio::time::timeout;
use workspace_utils::process::new_hidden_tokio_command;

use crate::{
    antigravity_auth::{antigravity_acp_dir, resolve_gemini_home},
    plan_usage::{
        AgentPlanUsage, PlanProbeContext, PlanUsageResult, PlanUsageUnavailableReason,
        PlanUsageWindow,
    },
};

type Semver = (u64, u64, u64);
type VersionCache = HashMap<BinaryFingerprint, Option<Semver>>;

const MIN_HEADLESS_USAGE_VERSION: Semver = (1, 1, 11);
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
const USAGE_PRINT_TIMEOUT_ARG: &str = "20s";
const USAGE_PROCESS_TIMEOUT: Duration = Duration::from_secs(25);
const FORWARDED_ENV_KEYS: &[&str] = &[
    "GEMINI_HOME",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
];

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BinaryFingerprint {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}

fn version_cache() -> &'static Mutex<VersionCache> {
    static CACHE: OnceLock<Mutex<VersionCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) async fn probe_antigravity_plan_usage(context: &PlanProbeContext) -> PlanUsageResult {
    if !subscription_env_allowed(context)
        || crate::antigravity_native_auth_mode(dirs::home_dir().as_deref(), &context.environment)
            .is_some()
    {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
    }

    let home = dirs::home_dir();
    if let Ok(acp_dir) = antigravity_acp_dir(&context.environment, home.as_deref())
        && !subscription_auth_allowed(&acp_dir.join("settings.json"))
    {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
    }
    if let Ok(gemini_home) = resolve_gemini_home(&context.environment, home.as_deref()) {
        if !subscription_auth_allowed(&gemini_home.join("antigravity-cli").join("settings.json")) {
            return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
        }
        if !has_local_antigravity_state(&gemini_home) {
            return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
        }
    } else {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
    }

    let Some(agy_path) = resolve_agy_command_path(context) else {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::CliNotFound);
    };

    if let Err(result) = ensure_agy_supports_headless_usage(&agy_path, context).await {
        return result;
    }

    run_agy_usage_command(&agy_path, context).await
}

fn subscription_env_allowed(context: &PlanProbeContext) -> bool {
    match context
        .environment
        .get("AGY_AUTH_METHOD")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None | Some("oauth-personal" | "oauth-business") => true,
        Some(_) => false,
    }
}

fn subscription_auth_allowed(settings_path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(settings_path) else {
        return true;
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return true;
    };
    match value
        .pointer("/auth/type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        None | Some("oauth-personal" | "oauth-business") => true,
        Some(_) => false,
    }
}

/// Guard against spawning `agy -p /usage` on a completely unsigned-in machine
/// where `agy` could fall back to launching an interactive OAuth browser window.
fn has_local_antigravity_state(gemini_home: &Path) -> bool {
    if crate::antigravity_cli_token_path(gemini_home).is_file() {
        return true;
    }
    let cli_dir = gemini_home.join("antigravity-cli");
    if cli_dir.join("installation_id").is_file() || cli_dir.join("settings.json").is_file() {
        return true;
    }
    false
}

fn existing_file(path: impl Into<PathBuf>) -> Option<PathBuf> {
    let path = path.into();
    path.is_file().then_some(path)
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

pub fn standard_agy_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    #[cfg(windows)]
    {
        if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
            let bin = PathBuf::from(local_app_data).join("agy").join("bin");
            candidates.push(bin.join("agy.exe"));
            candidates.push(bin.join("agy.cmd"));
        }
        if let Some(profile) = env::var_os("USERPROFILE") {
            let profile = PathBuf::from(profile);
            let local_bin = profile
                .join("AppData")
                .join("Local")
                .join("agy")
                .join("bin");
            candidates.push(local_bin.join("agy.exe"));
            candidates.push(local_bin.join("agy.cmd"));
            candidates.push(profile.join(".agy").join("bin").join("agy.exe"));
            candidates.push(profile.join(".local").join("bin").join("agy.exe"));
        }
        if let Some(app_data) = env::var_os("APPDATA") {
            let npm = PathBuf::from(app_data).join("npm");
            candidates.push(npm.join("agy.exe"));
            candidates.push(npm.join("agy.cmd"));
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local").join("bin").join("agy"));
            candidates.push(home.join(".agy").join("bin").join("agy"));
        }
        candidates.push(PathBuf::from("/opt/homebrew/bin/agy"));
        candidates.push(PathBuf::from("/usr/local/bin/agy"));
    }

    candidates
}

fn resolve_agy_command_path(context: &PlanProbeContext) -> Option<PathBuf> {
    if let Some(path) = context.antigravity_executable.clone().and_then(existing_file) {
        return Some(path);
    }
    if let Some(path) = context_env(context, "AGY_BIN")
        .map(PathBuf::from)
        .and_then(existing_file)
    {
        return Some(path);
    }

    let names: &[&str] = if cfg!(windows) {
        &["agy.exe", "agy.cmd", "agy"]
    } else {
        &["agy"]
    };
    for name in names {
        if let Ok(path) = which::which(name) {
            return Some(path);
        }
    }

    standard_agy_candidates()
        .into_iter()
        .find_map(existing_file)
}

fn apply_agy_child_env(command: &mut tokio::process::Command, context: &PlanProbeContext) {
    // Must be lowercase "true" — `agy` ignores "1" and would spawn its
    // background updater (causing bandwidth spikes and Windows console flashes).
    command.env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    for key in FORWARDED_ENV_KEYS {
        if let Some(value) = context
            .environment
            .get(*key)
            .map(String::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            command.env(key, value);
        }
    }
}

fn binary_fingerprint(path: &Path) -> Option<BinaryFingerprint> {
    let meta = std::fs::metadata(path).ok()?;
    Some(BinaryFingerprint {
        path: path.to_path_buf(),
        modified: meta.modified().ok(),
        len: meta.len(),
    })
}

async fn ensure_agy_supports_headless_usage(
    agy_path: &Path,
    context: &PlanProbeContext,
) -> Result<(), PlanUsageResult> {
    let fingerprint = binary_fingerprint(agy_path);
    if let Some(fp) = &fingerprint
        && let Ok(cache) = version_cache().lock()
        && let Some(cached) = cache.get(fp)
    {
        return validate_agy_version(*cached);
    }

    let mut command = new_hidden_tokio_command(agy_path, ["--version"]);
    apply_agy_child_env(&mut command, context);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = match timeout(VERSION_TIMEOUT, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            return Err(PlanUsageResult::error(format!(
                "Failed to run {} --version: {error}",
                agy_path.display()
            )));
        }
        Err(_) => {
            return Err(PlanUsageResult::error(
                "Timed out checking Antigravity CLI version.",
            ));
        }
    };

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed = parse_semver(&combined);

    if let Some(fp) = fingerprint
        && let Ok(mut cache) = version_cache().lock()
    {
        cache.insert(fp, parsed);
    }

    validate_agy_version(parsed)
}

fn validate_agy_version(version: Option<(u64, u64, u64)>) -> Result<(), PlanUsageResult> {
    let Some(version) = version else {
        return Err(PlanUsageResult::error(
            "Could not determine Antigravity CLI version; agy >= 1.1.11 is required for /usage.",
        ));
    };
    if version < MIN_HEADLESS_USAGE_VERSION {
        return Err(PlanUsageResult::error(format!(
            "Antigravity CLI {}.{}.{} is too old for headless /usage (requires >= {}.{}.{}).",
            version.0,
            version.1,
            version.2,
            MIN_HEADLESS_USAGE_VERSION.0,
            MIN_HEADLESS_USAGE_VERSION.1,
            MIN_HEADLESS_USAGE_VERSION.2
        )));
    }
    Ok(())
}

pub(crate) fn parse_semver(text: &str) -> Option<(u64, u64, u64)> {
    for token in text.split(|ch: char| ch.is_whitespace() || ch == ',' || ch == ')') {
        let trimmed = token.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.');
        let trimmed = trimmed.strip_prefix('v').unwrap_or(trimmed);
        let core = trimmed
            .split(['-', '+'])
            .next()
            .unwrap_or(trimmed);
        let mut parts = core.split('.');
        let (Some(major), Some(minor), Some(patch)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if parts.next().is_some() {
            continue;
        }
        if let (Ok(major), Ok(minor), Ok(patch)) = (
            major.parse::<u64>(),
            minor.parse::<u64>(),
            patch.parse::<u64>(),
        ) {
            return Some((major, minor, patch));
        }
    }
    None
}

async fn run_agy_usage_command(
    agy_path: &Path,
    context: &PlanProbeContext,
) -> PlanUsageResult {
    let mut command = new_hidden_tokio_command(
        agy_path,
        [
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--print-timeout",
            USAGE_PRINT_TIMEOUT_ARG,
        ],
    );
    apply_agy_child_env(&mut command, context);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = match timeout(USAGE_PROCESS_TIMEOUT, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            return PlanUsageResult::error(format!(
                "Failed to run {} -p /usage: {error}",
                agy_path.display()
            ));
        }
        Err(_) => {
            return PlanUsageResult::error("Timed out waiting for agy -p /usage.");
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !output.status.success() {
        return classify_cli_failure(&stdout, &stderr, output.status.code());
    }

    parse_agy_usage_stdout(&stdout, &stderr)
}

fn parse_agy_usage_stdout(stdout: &str, stderr: &str) -> PlanUsageResult {
    let Some(payload) = extract_json_value(stdout) else {
        return classify_cli_failure(stdout, stderr, None);
    };

    if let Some(status) = text_field(&payload, "status")
        && !status.eq_ignore_ascii_case("success")
    {
        let detail = text_field(&payload, "error")
            .or_else(|| text_field(&payload, "message"))
            .or_else(|| text_field(&payload, "response"))
            .unwrap_or_else(|| format!("agy -p /usage returned status {status}"));
        return classify_error_text(&detail);
    }

    let data = payload
        .pointer("/command/data")
        .or_else(|| payload.get("data"))
        .unwrap_or(&payload);

    let windows = windows_from_quota_summary(data);
    if windows.is_empty() {
        if let Some(detail) = text_field(&payload, "error")
            .or_else(|| text_field(&payload, "message"))
            .or_else(|| {
                text_field(&payload, "response")
                    .filter(|text| !text.contains('\t') && text.len() < 300)
            })
        {
            return classify_error_text(&detail);
        }
        return PlanUsageResult::error("Antigravity CLI returned no quota windows.");
    }

    let plan_type = plan_type_from_payload(&payload, data);
    PlanUsageResult::Ok {
        usage: AgentPlanUsage {
            plan_type,
            windows,
            credits: None,
        },
    }
}

fn extract_json_value(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed)
        && value.is_object()
    {
        return Some(value);
    }
    // Fallback if diagnostic lines were printed before or after the JSON object.
    for line in trimmed.lines().rev() {
        let candidate = line.trim();
        if candidate.starts_with('{')
            && candidate.ends_with('}')
            && let Ok(value) = serde_json::from_str::<Value>(candidate)
            && value.is_object()
        {
            return Some(value);
        }
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&trimmed[start..=end])
        .ok()
        .filter(Value::is_object)
}

fn classify_cli_failure(stdout: &str, stderr: &str, exit_code: Option<i32>) -> PlanUsageResult {
    if let Some(payload) = extract_json_value(stdout)
        && let Some(detail) = text_field(&payload, "error")
            .or_else(|| text_field(&payload, "message"))
            .or_else(|| text_field(&payload, "response"))
    {
        return classify_error_text(&detail);
    }

    let detail = first_meaningful_line(stderr)
        .or_else(|| first_meaningful_line(stdout))
        .unwrap_or_else(|| match exit_code {
            Some(code) => format!("agy -p /usage exited with code {code}."),
            None => "Antigravity CLI returned invalid /usage output.".to_string(),
        });
    classify_error_text(&detail)
}

fn classify_error_text(detail: &str) -> PlanUsageResult {
    let lower = detail.to_ascii_lowercase();
    if lower.contains("token expired")
        || lower.contains("expired token")
        || lower.contains("invalid_grant")
        || lower.contains("re-authenticate")
        || lower.contains("reauthenticate")
        || lower.contains("401")
    {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::TokenExpired);
    }
    if lower.contains("not logged in")
        || lower.contains("not signed in")
        || lower.contains("sign in")
        || lower.contains("login required")
        || lower.contains("unauthenticated")
        || lower.contains("no credentials")
    {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
    }
    PlanUsageResult::error(detail.trim().to_string())
}

fn first_meaningful_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| {
            if line.len() > 240 {
                format!("{}...", &line[..240])
            } else {
                line.to_string()
            }
        })
}

fn plan_type_from_payload(payload: &Value, data: &Value) -> Option<String> {
    for container in [data, payload] {
        for key in ["plan_type", "planType", "plan_name", "planName", "tier"] {
            if let Some(plan) = text_field(container, key) {
                return Some(plan);
            }
        }
    }
    None
}

fn text_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn windows_from_quota_summary(payload: &Value) -> Vec<PlanUsageWindow> {
    let summary = payload
        .get("response")
        .filter(|value| value.is_object())
        .or_else(|| payload.get("summary").filter(|value| value.is_object()))
        .unwrap_or(payload);
    let Some(groups) = summary.get("groups").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut windows: Vec<PlanUsageWindow> = Vec::new();
    for group in groups {
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        let group_display = group
            .get("name")
            .or_else(|| group.get("displayName"))
            .or_else(|| group.get("display_name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let group_name = quota_group_name(group_display, buckets);
        for bucket in buckets {
            let Some(kind) = quota_bucket_kind(bucket) else {
                continue;
            };
            if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(remaining) = remaining_fraction(bucket) else {
                continue;
            };
            let effective_group = bucket_group_override(bucket).unwrap_or(group_name.as_str());
            let id = window_id(effective_group, kind);
            if windows.iter().any(|existing| existing.id == id) {
                continue;
            }
            windows.push(PlanUsageWindow {
                id,
                used_percent: Some(used_percent(remaining)),
                window_minutes: Some(if kind == "session" { 300 } else { 10_080 }),
                resets_at_ms: reset_millis(
                    bucket.get("reset_time").or_else(|| bucket.get("resetTime")),
                ),
            });
        }
    }
    windows.sort_by(|left, right| window_rank(&left.id).cmp(&window_rank(&right.id)));
    windows
}

fn bucket_group_override(bucket: &Value) -> Option<&'static str> {
    for key in ["id", "bucketId", "bucket_id", "name", "displayName", "display_name"] {
        let Some(raw) = bucket.get(key).and_then(Value::as_str) else {
            continue;
        };
        let lower = raw.trim().to_ascii_lowercase();
        if lower.contains("argon") {
            return Some("Gemini 4 Argon");
        }
    }
    None
}

fn quota_group_name(display_name: &str, buckets: &[Value]) -> String {
    let lower = display_name.trim().to_ascii_lowercase();
    if lower.contains("argon") {
        return "Gemini 4 Argon".to_string();
    }
    if lower == "gemini" || lower == "gemini models" || lower.starts_with("gemini") {
        return "Gemini".to_string();
    }
    if lower.contains("claude") || lower.contains("gpt") {
        return "Claude/GPT".to_string();
    }
    for bucket in buckets {
        let bucket_id = bucket
            .get("id")
            .or_else(|| bucket.get("bucketId"))
            .or_else(|| bucket.get("bucket_id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if bucket_id.contains("argon") {
            return "Gemini 4 Argon".to_string();
        }
        if bucket_id.starts_with("gemini") {
            return "Gemini".to_string();
        }
        if bucket_id.starts_with("3p") || bucket_id.contains("claude") || bucket_id.contains("gpt")
        {
            return "Claude/GPT".to_string();
        }
    }
    if display_name.trim().is_empty() {
        "Quota".to_string()
    } else {
        display_name.trim().to_string()
    }
}

fn quota_bucket_kind(bucket: &Value) -> Option<&'static str> {
    for key in [
        "window",
        "id",
        "bucketId",
        "bucket_id",
        "name",
        "displayName",
        "display_name",
    ] {
        let Some(raw) = bucket.get(key).and_then(Value::as_str) else {
            continue;
        };
        let normalized = raw.trim().to_ascii_lowercase().replace(['_', '-'], " ");
        if normalized.contains("weekly") {
            return Some("weekly");
        }
        if normalized.contains("session")
            || normalized.contains("five hour")
            || normalized.contains("5 hour")
            || normalized.contains("5h")
        {
            return Some("session");
        }
    }
    None
}

fn window_id(group: &str, kind: &str) -> String {
    let group_id = match group {
        "Gemini" => "gemini",
        "Claude/GPT" => "claude_gpt",
        "Gemini 4 Argon" => "argon",
        _ => "quota",
    };
    let period = if kind == "session" {
        "five_hour"
    } else {
        "weekly"
    };
    format!("{group_id}_{period}")
}

fn window_rank(id: &str) -> u8 {
    match id {
        "gemini_five_hour" => 0,
        "gemini_weekly" => 1,
        "claude_gpt_five_hour" => 2,
        "claude_gpt_weekly" => 3,
        "argon_five_hour" => 4,
        "argon_weekly" => 5,
        _ => 6,
    }
}

fn remaining_fraction(bucket: &Value) -> Option<f64> {
    number_value(bucket.get("remaining_fraction"))
        .or_else(|| number_value(bucket.get("remainingFraction")))
        .or_else(|| {
            bucket
                .get("remaining")
                .and_then(|remaining| {
                    number_value(remaining.get("remaining_fraction"))
                        .or_else(|| number_value(remaining.get("remainingFraction")))
                })
        })
        .map(|value| value.clamp(0.0, 1.0))
}

fn number_value(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    value
        .as_f64()
        .or_else(|| value.as_i64().map(|number| number as f64))
        .or_else(|| value.as_str().and_then(|raw| raw.trim().parse().ok()))
}

fn used_percent(remaining: f64) -> f64 {
    let used = (100.0 - remaining * 100.0).clamp(0.0, 100.0);
    (used * 100.0).round() / 100.0
}

fn reset_millis(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(number) = value.as_f64() {
        let millis = if number > 20_000_000_000.0 {
            number
        } else {
            number * 1000.0
        };
        let millis = millis as i64;
        return (millis > 0).then_some(millis);
    }
    if let Some(number) = value.as_i64() {
        let millis = if number > 20_000_000_000 {
            number
        } else {
            number * 1000
        };
        return (millis > 0).then_some(millis);
    }
    let text = value.as_str()?;
    chrono_millis(text).filter(|millis| *millis > 0)
}

fn chrono_millis(text: &str) -> Option<i64> {
    let parsed = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    Some(parsed.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_agy_print_usage_json_and_ignores_epoch_reset() {
        let raw = r#"{
            "conversation_id": "",
            "status": "SUCCESS",
            "response": "Gemini Models\tWeekly Limit Remaining\t83%\t2026-12-07T03:13:21Z\n",
            "duration_seconds": 0,
            "num_turns": 0,
            "usage": { "input_tokens": 0, "output_tokens": 0, "total_tokens": 0 },
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 0.8259992599487305,
                                    "reset_time": "2026-12-07T03:13:21Z"
                                },
                                {
                                    "id": "gemini-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 0.85,
                                    "reset_time": "2026-12-01T06:00:37Z"
                                }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {
                                    "id": "3p-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 0.845,
                                    "reset_time": "2026-12-07T13:39:56Z"
                                },
                                {
                                    "id": "3p-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 1,
                                    "reset_time": "1970-01-01T00:00:00Z"
                                }
                            ]
                        }
                    ]
                }
            }
        }"#;

        let PlanUsageResult::Ok { usage } = parse_agy_usage_stdout(raw, "") else {
            panic!("expected Ok plan usage");
        };
        assert_eq!(
            usage
                .windows
                .iter()
                .map(|window| window.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "gemini_five_hour",
                "gemini_weekly",
                "claude_gpt_five_hour",
                "claude_gpt_weekly"
            ]
        );
        assert_eq!(usage.windows[0].used_percent, Some(15.0));
        assert_eq!(usage.windows[0].window_minutes, Some(300));
        assert!(usage.windows[0].resets_at_ms.is_some());
        assert_eq!(usage.windows[1].used_percent, Some(17.4));
        assert_eq!(usage.windows[1].window_minutes, Some(10_080));
        assert_eq!(usage.windows[2].used_percent, Some(0.0));
        assert_eq!(usage.windows[2].resets_at_ms, None);
        assert_eq!(usage.windows[3].used_percent, Some(15.5));
        assert!(usage.windows[3].resets_at_ms.is_some());
    }

    #[test]
    fn maps_argon_bucket_even_inside_gemini_group() {
        let raw = r#"{
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "window": "weekly",
                                    "remaining_fraction": 0.9
                                },
                                {
                                    "id": "gemini-argon-wtu-weekly",
                                    "window": "weekly",
                                    "remaining_fraction": 0.65
                                }
                            ]
                        }
                    ]
                }
            }
        }"#;

        let PlanUsageResult::Ok { usage } = parse_agy_usage_stdout(raw, "") else {
            panic!("expected Ok plan usage");
        };
        assert_eq!(
            usage
                .windows
                .iter()
                .map(|window| window.id.as_str())
                .collect::<Vec<_>>(),
            vec!["gemini_weekly", "argon_weekly"]
        );
        assert_eq!(usage.windows[0].used_percent, Some(10.0));
        assert_eq!(usage.windows[1].used_percent, Some(35.0));
    }

    #[test]
    fn parses_json_envelope_with_surrounding_cli_noise() {
        let raw = "checking update...\n{\"status\":\"SUCCESS\",\"command\":{\"name\":\"usage\",\"data\":{\"groups\":[{\"name\":\"Gemini Models\",\"buckets\":[{\"id\":\"gemini-5h\",\"window\":\"5h\",\"remaining_fraction\":0.75}]}]}}}\n";
        let PlanUsageResult::Ok { usage } = parse_agy_usage_stdout(raw, "") else {
            panic!("expected Ok plan usage");
        };
        assert_eq!(usage.windows.len(), 1);
        assert_eq!(usage.windows[0].id, "gemini_five_hour");
        assert_eq!(usage.windows[0].used_percent, Some(25.0));
    }

    #[test]
    fn version_gate_requires_agy_1_1_11_or_newer() {
        assert_eq!(parse_semver("1.5.15\n"), Some((1, 5, 15)));
        assert_eq!(parse_semver("agy version v1.1.11-rc.1"), Some((1, 1, 11)));
        assert_eq!(parse_semver("no version here"), None);

        assert!(validate_agy_version(Some((1, 1, 11))).is_ok());
        assert!(validate_agy_version(Some((1, 5, 15))).is_ok());
        assert!(validate_agy_version(Some((1, 1, 10))).is_err());
        assert!(validate_agy_version(None).is_err());
    }

    #[test]
    fn classifies_auth_and_eligibility_cli_errors() {
        assert_eq!(
            classify_cli_failure("", "Error: user is not logged in", Some(1)),
            PlanUsageResult::Unavailable {
                reason: PlanUsageUnavailableReason::NotLoggedIn
            }
        );
        assert_eq!(
            classify_cli_failure("", "HTTP 401 token expired", Some(1)),
            PlanUsageResult::Unavailable {
                reason: PlanUsageUnavailableReason::TokenExpired
            }
        );
        let eligibility = classify_cli_failure(
            "",
            "Eligibility check failed: Your current account is not eligible for Antigravity.",
            Some(1),
        );
        assert!(matches!(
            eligibility,
            PlanUsageResult::Error { message } if message.contains("Eligibility check failed")
        ));
    }

    #[test]
    fn api_key_auth_is_not_a_subscription() {
        let dir = std::env::temp_dir().join(format!("dimo-agy-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"auth":{"type":"gemini-api-key"}}"#,
        )
        .unwrap();
        assert!(!subscription_auth_allowed(&dir.join("settings.json")));
        std::fs::write(
            dir.join("settings.json"),
            r#"{"auth":{"type":"oauth-personal"}}"#,
        )
        .unwrap();
        assert!(subscription_auth_allowed(&dir.join("settings.json")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
