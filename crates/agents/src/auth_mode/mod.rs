use std::{
    collections::HashMap,
    env::split_paths,
    ffi::OsStr,
    path::{Path, PathBuf},
};

use api_types::{AgentAuthModeKind, AgentId, AgentKind};
use serde_json::Value;

use crate::{
    cli_exposure::{published_cli_shim_agent, published_cli_shim_target},
    native_config::NativeConfigSnapshot,
    permissions::AgentAutoApproveMode,
    pi_trust::PI_COMMAND_ENV,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltInAuthModePolicy {
    pub mode_env: &'static str,
    pub credential_env: &'static str,
    pub modes: &'static [&'static str],
    pub credential_modes: &'static [&'static str],
    pub subscription_scrub_env: &'static [&'static str],
    pub default_mode: &'static str,
}

const CLAUDE_MODES: &[&str] = &[
    "official_subscription",
    "official_api",
    "custom",
    "model_provider",
];
const CLAUDE_CREDENTIAL_MODES: &[&str] = &["official_api", "custom"];
const CLAUDE_SCRUB_ENV: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "OPENAI_BASE_URL",
    "API_BASE_URL",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "OPENAI_API_KEY",
];
const ANTIGRAVITY_MODES: &[&str] = &[
    "oauth-personal",
    "oauth-business",
    "gemini-api-key",
    "agent-platform",
    "model_provider",
];
const ANTIGRAVITY_CREDENTIAL_MODES: &[&str] = &["gemini-api-key", "agent-platform"];
const ANTIGRAVITY_ALL_AUTH_ENV: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
];
const GROK_MODES: &[&str] = &["subscription", "api_key", "custom", "model_provider"];
const GROK_CREDENTIAL_MODES: &[&str] = &["api_key"];
const GROK_SCRUB_ENV: &[&str] = &["XAI_API_KEY"];
const CURSOR_MODES: &[&str] = &["subscription", "custom"];
const CURSOR_CREDENTIAL_MODES: &[&str] = &["custom"];
const CURSOR_SCRUB_ENV: &[&str] = &["CURSOR_API_KEY", "CURSOR_API_BASE_URL"];
const DSH_MODES: &[&str] = &["deepseek", "custom"];
const DSH_CREDENTIAL_MODES: &[&str] = &["deepseek", "custom"];
const DSH_OFFICIAL_SCRUB_ENV: &[&str] = &["DEEPSEEK_BASE_URL"];

pub fn built_in_auth_mode_policy(agent_id: &AgentId) -> Option<BuiltInAuthModePolicy> {
    match agent_id.as_str() {
        "claude_code" => Some(BuiltInAuthModePolicy {
            mode_env: "CLAUDE_AUTH_MODE",
            credential_env: "ANTHROPIC_API_KEY",
            modes: CLAUDE_MODES,
            credential_modes: CLAUDE_CREDENTIAL_MODES,
            subscription_scrub_env: CLAUDE_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "muse_code" => Some(BuiltInAuthModePolicy {
            mode_env: "MUSE_AUTH_MODE",
            credential_env: "META_API_KEY",
            modes: MUSE_MODES,
            credential_modes: MUSE_CREDENTIAL_MODES,
            subscription_scrub_env: MUSE_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        id if AgentKind::Antigravity.matches_id(id) => Some(BuiltInAuthModePolicy {
            mode_env: "AGY_AUTH_METHOD",
            credential_env: "GEMINI_API_KEY",
            modes: ANTIGRAVITY_MODES,
            credential_modes: ANTIGRAVITY_CREDENTIAL_MODES,
            subscription_scrub_env: ANTIGRAVITY_ALL_AUTH_ENV,
            default_mode: "oauth-personal",
        }),
        "grok" => Some(BuiltInAuthModePolicy {
            mode_env: "GROK_AUTH_MODE",
            credential_env: "XAI_API_KEY",
            modes: GROK_MODES,
            credential_modes: GROK_CREDENTIAL_MODES,
            subscription_scrub_env: GROK_SCRUB_ENV,
            default_mode: "subscription",
        }),
        "cursor" => Some(BuiltInAuthModePolicy {
            mode_env: "CURSOR_AUTH_MODE",
            credential_env: "CURSOR_API_KEY",
            modes: CURSOR_MODES,
            credential_modes: CURSOR_CREDENTIAL_MODES,
            subscription_scrub_env: CURSOR_SCRUB_ENV,
            default_mode: "subscription",
        }),
        "deepseek_harness" => Some(BuiltInAuthModePolicy {
            mode_env: "DSH_AUTH_MODE",
            credential_env: "DEEPSEEK_API_KEY",
            modes: DSH_MODES,
            credential_modes: DSH_CREDENTIAL_MODES,
            subscription_scrub_env: DSH_OFFICIAL_SCRUB_ENV,
            default_mode: "deepseek",
        }),
        "opencode" => Some(BuiltInAuthModePolicy {
            mode_env: "OPENCODE_AUTH_MODE",
            credential_env: "OPENCODE_API_KEY",
            modes: OPENCODE_MODES,
            credential_modes: OPENCODE_CREDENTIAL_MODES,
            subscription_scrub_env: &[],
            default_mode: "official_subscription",
        }),
        "hermes" => Some(BuiltInAuthModePolicy {
            mode_env: "HERMES_AUTH_MODE",
            credential_env: "NOUS_API_KEY",
            modes: HERMES_MODES,
            credential_modes: HERMES_CREDENTIAL_MODES,
            subscription_scrub_env: &[],
            default_mode: "official_subscription",
        }),
        "kimi_code" => Some(BuiltInAuthModePolicy {
            mode_env: "KIMI_AUTH_MODE",
            credential_env: "KIMI_API_KEY",
            modes: KIMI_MODES,
            credential_modes: KIMI_CREDENTIAL_MODES,
            subscription_scrub_env: KIMI_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "cline" => Some(BuiltInAuthModePolicy {
            mode_env: "CLINE_AUTH_MODE",
            credential_env: "CLINE_API_KEY",
            modes: CLINE_MODES,
            credential_modes: CLINE_CREDENTIAL_MODES,
            subscription_scrub_env: &[],
            default_mode: "official_subscription",
        }),
        "codebuddy" => Some(BuiltInAuthModePolicy {
            mode_env: "CODEBUDDY_AUTH_MODE",
            credential_env: "CODEBUDDY_API_KEY",
            modes: CODEBUDDY_MODES,
            credential_modes: CODEBUDDY_CREDENTIAL_MODES,
            subscription_scrub_env: CODEBUDDY_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "pi" => Some(BuiltInAuthModePolicy {
            mode_env: "PI_AUTH_MODE",
            credential_env: "PI_API_KEY",
            modes: PI_MODES,
            credential_modes: &[],
            subscription_scrub_env: &[],
            default_mode: "model_provider",
        }),
        "openclaw" => Some(BuiltInAuthModePolicy {
            mode_env: "OPENCLAW_AUTH_MODE",
            credential_env: "OPENCLAW_API_KEY",
            modes: OPENCLAW_MODES,
            credential_modes: &[],
            subscription_scrub_env: &[],
            default_mode: "model_provider",
        }),
        "qoder" => Some(BuiltInAuthModePolicy {
            mode_env: "QODER_AUTH_MODE",
            credential_env: "QODER_API_KEY",
            modes: QODER_MODES,
            credential_modes: QODER_CREDENTIAL_MODES,
            subscription_scrub_env: QODER_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "kiro" => Some(BuiltInAuthModePolicy {
            mode_env: "KIRO_AUTH_MODE",
            credential_env: "KIRO_API_KEY",
            modes: KIRO_MODES,
            credential_modes: KIRO_CREDENTIAL_MODES,
            subscription_scrub_env: KIRO_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "auggie" => Some(BuiltInAuthModePolicy {
            mode_env: "AUGGIE_AUTH_MODE",
            credential_env: "AUGMENT_API_TOKEN",
            modes: STANDARD_THREE_MODES,
            credential_modes: STANDARD_CREDENTIAL_MODES,
            subscription_scrub_env: AUGGIE_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "trae" => Some(BuiltInAuthModePolicy {
            mode_env: "TRAE_AUTH_MODE",
            credential_env: "TRAE_API_KEY",
            modes: STANDARD_THREE_MODES,
            credential_modes: STANDARD_CREDENTIAL_MODES,
            subscription_scrub_env: TRAE_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "command_code" => Some(BuiltInAuthModePolicy {
            mode_env: "COMMAND_CODE_AUTH_MODE",
            credential_env: "COMMAND_CODE_API_KEY",
            modes: STANDARD_THREE_MODES,
            credential_modes: STANDARD_CREDENTIAL_MODES,
            subscription_scrub_env: COMMAND_CODE_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "zcode" => Some(BuiltInAuthModePolicy {
            mode_env: "ZCODE_AUTH_MODE",
            credential_env: "ZHIPU_API_KEY",
            modes: STANDARD_THREE_MODES,
            credential_modes: STANDARD_CREDENTIAL_MODES,
            subscription_scrub_env: ZCODE_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "mimo_code" => Some(BuiltInAuthModePolicy {
            mode_env: "MIMO_AUTH_MODE",
            credential_env: "MIMO_API_KEY",
            modes: MIMO_MODES,
            credential_modes: MIMO_CREDENTIAL_MODES,
            subscription_scrub_env: MIMO_SCRUB_ENV,
            default_mode: "official_subscription",
        }),
        "omp" => Some(BuiltInAuthModePolicy {
            mode_env: "OMP_AUTH_MODE",
            credential_env: "OMP_API_KEY",
            modes: OMP_MODES,
            credential_modes: &[],
            subscription_scrub_env: &[],
            default_mode: "official_subscription",
        }),
        _ => None,
    }
}

const OPENCODE_MODES: &[&str] = &["official_subscription", "model_provider"];
const OPENCODE_CREDENTIAL_MODES: &[&str] = &[];
const OMP_MODES: &[&str] = &["official_subscription", "model_provider"];
const HERMES_MODES: &[&str] = &["official_subscription", "official_api", "model_provider"];
const HERMES_CREDENTIAL_MODES: &[&str] = &["official_api"];
const KIMI_MODES: &[&str] = &["official_subscription", "official_api", "model_provider"];
const KIMI_CREDENTIAL_MODES: &[&str] = &["official_api"];
const KIMI_SCRUB_ENV: &[&str] = &[
    "KIMI_API_KEY",
    "KIMI_BASE_URL",
    "KIMI_MODEL_API_KEY",
    "KIMI_MODEL_NAME",
    "KIMI_MODEL_BASE_URL",
    "KIMI_MODEL_PROVIDER_TYPE",
    "KIMI_MODEL_MAX_CONTEXT_SIZE",
    "KIMI_MODEL_CAPABILITIES",
];
const CLINE_MODES: &[&str] = &["official_subscription", "official_api", "model_provider"];
const CLINE_CREDENTIAL_MODES: &[&str] = &["official_api"];
const CODEBUDDY_MODES: &[&str] = &["official_subscription", "official_api", "model_provider"];
const CODEBUDDY_CREDENTIAL_MODES: &[&str] = &["official_api"];
const CODEBUDDY_SCRUB_ENV: &[&str] = &["CODEBUDDY_API_KEY", "CODEBUDDY_BASE_URL"];
const QODER_MODES: &[&str] = &["official_subscription", "official_api", "model_provider"];
const QODER_CREDENTIAL_MODES: &[&str] = &["official_api"];
const QODER_SCRUB_ENV: &[&str] = &["QODER_API_KEY"];
const STANDARD_THREE_MODES: &[&str] = &["official_subscription", "official_api", "model_provider"];
const STANDARD_CREDENTIAL_MODES: &[&str] = &["official_api"];
const AUGGIE_SCRUB_ENV: &[&str] = &["AUGMENT_API_TOKEN", "AUGMENT_API_URL"];
const TRAE_SCRUB_ENV: &[&str] = &["TRAE_API_KEY"];
const COMMAND_CODE_SCRUB_ENV: &[&str] = &["COMMAND_CODE_API_KEY"];
const ZCODE_SCRUB_ENV: &[&str] = &["ZHIPU_API_KEY"];
const KIRO_MODES: &[&str] = &["official_subscription", "official_api"];
const KIRO_CREDENTIAL_MODES: &[&str] = &["official_api"];
const KIRO_SCRUB_ENV: &[&str] = &["KIRO_API_KEY"];
const MUSE_MODES: &[&str] = &["official_subscription", "official_api", "model_provider"];
const MUSE_CREDENTIAL_MODES: &[&str] = &["official_api"];
const MUSE_SCRUB_ENV: &[&str] = &["META_API_KEY"];
const MIMO_MODES: &[&str] = &["official_subscription", "official_api", "model_provider"];
const MIMO_CREDENTIAL_MODES: &[&str] = &["official_api"];
const MIMO_SCRUB_ENV: &[&str] = &["MIMO_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"];
const PI_MODES: &[&str] = &["model_provider"];
const OPENCLAW_MODES: &[&str] = &["model_provider"];

pub fn auth_mode_kind(agent_id: &AgentId, mode: &str) -> AgentAuthModeKind {
    match (agent_id.as_str(), mode) {
        (_, "model_provider") => AgentAuthModeKind::Provider,
        ("grok" | "deepseek_harness" | "kimi_code", "custom") => AgentAuthModeKind::Provider,
        ("claude_code", "official_api" | "custom") => AgentAuthModeKind::OfficialApi,
        ("codex", "api_key") => AgentAuthModeKind::OfficialApi,
        ("cursor", "custom") => AgentAuthModeKind::OfficialApi,
        ("deepseek_harness", "deepseek") => AgentAuthModeKind::OfficialApi,
        ("grok", "api_key") => AgentAuthModeKind::OfficialApi,
        (id, "gemini-api-key" | "agent-platform") if AgentKind::Antigravity.matches_id(id) => {
            AgentAuthModeKind::OfficialApi
        }
        (id, "oauth-personal" | "oauth-business" | "login_google")
            if AgentKind::Antigravity.matches_id(id) =>
        {
            AgentAuthModeKind::Subscription
        }
        (_, mode)
            if mode == "subscription"
                || mode == "official_subscription"
                || mode.ends_with("_subscription") =>
        {
            AgentAuthModeKind::Subscription
        }
        _ => AgentAuthModeKind::OfficialApi,
    }
}

pub fn resolve_built_in_auth_mode(
    agent_id: &AgentId,
    policy: BuiltInAuthModePolicy,
    env: &HashMap<String, String>,
    bound_provider: bool,
    native_custom_endpoint: bool,
    snapshot: Option<&NativeConfigSnapshot>,
) -> String {
    let uses_model_provider =
        policy.modes.contains(&"model_provider") && (bound_provider || native_custom_endpoint);
    // Agent native config is the source of truth. A stale Dimo mode overlay
    // must not hide a Provider the runtime is already using; switching away
    // from Provider routing writes the native files first, then this overlay.
    if uses_model_provider {
        return "model_provider".to_string();
    }
    if let Some(mode) = env
        .get(policy.mode_env)
        .filter(|mode| policy.modes.contains(&mode.as_str()))
        .filter(|mode| mode.as_str() != "model_provider")
    {
        return mode.clone();
    }
    if agent_id.as_str() == "claude_code" {
        if snapshot.is_some_and(|snapshot| snapshot.field_present("anthropic_api_key")) {
            return "official_api".to_string();
        }
        return "official_subscription".to_string();
    }
    if agent_id.as_str() == "antigravity"
        && let Some(method) = snapshot.and_then(|snapshot| snapshot.field_text("antigravity_auth"))
        && ANTIGRAVITY_MODES.contains(&method)
        && method != "model_provider"
    {
        return method.to_owned();
    }
    if snapshot.is_some_and(|snapshot| snapshot.field_present("antigravity_api_key")) {
        return "gemini-api-key".to_string();
    }
    if snapshot.is_some_and(|snapshot| {
        snapshot.field_present("antigravity_google_api_key")
            || snapshot.field_text("antigravity_cloud_project").is_some()
    }) {
        return "agent-platform".to_string();
    }
    if policy.modes.contains(&"oauth-personal") {
        return "oauth-personal".to_string();
    }
    if agent_id.as_str() == "deepseek_harness"
        && env
            .get("DEEPSEEK_BASE_URL")
            .is_some_and(|value| !value.trim().is_empty() && !is_deepseek_official_base_url(value))
    {
        return "custom".to_string();
    }
    env.get(policy.credential_env)
        .filter(|value| !value.trim().is_empty())
        .and_then(|_| policy.credential_modes.first().copied())
        .map(str::to_string)
        .unwrap_or_else(|| policy.default_mode.to_string())
}

pub fn native_uses_custom_endpoint(agent_id: &AgentId, snapshot: &NativeConfigSnapshot) -> bool {
    let Some(url) = (match agent_id.as_str() {
        "claude_code" => snapshot.field_text("anthropic_base_url"),
        "grok" => snapshot.field_text("grok_base_url"),
        "kimi_code" => snapshot.field_text("kimi_base_url"),
        "cline" => snapshot.field_text("cline_base_url"),
        "hermes" => snapshot.field_text("hermes_base_url"),
        "codex" => snapshot.field_text("codex_openai_base_url"),
        "muse_code" => snapshot.field_text("muse_base_url"),
        "codebuddy" => snapshot.field_text("codebuddy_base_url"),
        _ => None,
    }) else {
        return false;
    };
    is_non_official_api_url(agent_id, url)
}

pub fn is_non_official_api_url(agent_id: &AgentId, url: &str) -> bool {
    let normalized = normalize_api_url(url);
    if normalized.is_empty() {
        return false;
    }
    if agent_id.as_str() == "deepseek_harness" && is_deepseek_official_base_url(url) {
        return false;
    }
    let official = official_api_url(agent_id, "official_api")
        .or_else(|| official_api_url(agent_id, "custom"))
        .or_else(|| official_api_url(agent_id, "api_key"))
        .or_else(|| official_api_url(agent_id, "gemini-api-key"))
        .or_else(|| official_api_url(agent_id, "deepseek"))
        .map(normalize_api_url)
        .unwrap_or_default();
    official.is_empty() || normalized != official
}

fn normalize_api_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/').to_ascii_lowercase();
    trimmed
        .strip_suffix("/v1")
        .unwrap_or(trimmed.as_str())
        .trim_end_matches('/')
        .to_string()
}

pub const DEEPSEEK_OFFICIAL_BASE_URL: &str = "https://api.deepseek.com";
pub const DEEPSEEK_OFFICIAL_ANTHROPIC_BASE_URL: &str = "https://api.deepseek.com/anthropic";

pub fn is_deepseek_official_base_url(url: &str) -> bool {
    let normalized = url.trim().trim_end_matches('/');
    normalized.eq_ignore_ascii_case(DEEPSEEK_OFFICIAL_BASE_URL)
        || normalized.eq_ignore_ascii_case(DEEPSEEK_OFFICIAL_ANTHROPIC_BASE_URL)
}

fn is_deepseek_official_anthropic_base_url(url: &str) -> bool {
    url.trim()
        .trim_end_matches('/')
        .eq_ignore_ascii_case(DEEPSEEK_OFFICIAL_ANTHROPIC_BASE_URL)
}

pub fn official_api_url(agent_id: &AgentId, mode: &str) -> Option<&'static str> {
    match (agent_id.as_str(), mode) {
        ("claude_code", "official_api" | "custom") => Some("https://api.anthropic.com"),
        ("codex", "api_key") => Some("https://api.openai.com/v1"),
        ("muse_code", "official_api") => Some("https://api.meta.ai"),
        ("grok", "api_key") => Some("https://api.x.ai/v1"),
        ("deepseek_harness", "deepseek") => Some(DEEPSEEK_OFFICIAL_BASE_URL),
        (id, "gemini-api-key") if AgentKind::Antigravity.matches_id(id) => {
            Some("https://generativelanguage.googleapis.com")
        }
        ("kimi_code", "official_api") => Some("https://api.moonshot.ai/v1"),
        ("cline", "official_api") => Some("https://api.cline.bot"),
        ("hermes", "official_api") => Some("https://inference-api.nousresearch.com/v1"),
        ("codebuddy", "official_api") => Some("https://www.codebuddy.ai"),
        ("qoder", "official_api") => Some("https://openapi.qoder.com"),
        ("auggie", "official_api") => Some("https://api.augmentcode.com"),
        ("trae", "official_api") => Some("https://api.trae.ai"),
        ("command_code", "official_api") => Some("https://api.commandcode.ai"),
        ("zcode", "official_api") => Some("https://open.bigmodel.cn/api/paas/v4"),
        _ => None,
    }
}

fn resolved_auth_mode<'a>(
    agent_id: &AgentId,
    policy: BuiltInAuthModePolicy,
    env: &'a HashMap<String, String>,
) -> &'a str {
    env.get(policy.mode_env)
        .map(String::as_str)
        .filter(|mode| policy.modes.contains(mode))
        .unwrap_or_else(|| {
            if agent_id.as_str() == "deepseek_harness"
                && env.get("DEEPSEEK_BASE_URL").is_some_and(|value| {
                    !value.trim().is_empty() && !is_deepseek_official_base_url(value)
                })
            {
                "custom"
            } else {
                policy.default_mode
            }
        })
}

pub fn apply_built_in_auth_mode_policy(agent_id: &AgentId, env: &mut HashMap<String, String>) {
    let Some(policy) = built_in_auth_mode_policy(agent_id) else {
        return;
    };
    migrate_legacy_antigravity_auth_mode(agent_id, env);
    if agent_id.as_str() == "antigravity" && !env.contains_key("AGY_AUTH_METHOD") {
        return;
    }
    let mode = resolved_auth_mode(agent_id, policy, env).to_string();
    let preserve_deepseek_anthropic_url = agent_id.as_str() == "deepseek_harness"
        && mode == "deepseek"
        && env
            .get("DEEPSEEK_BASE_URL")
            .is_some_and(|value| is_deepseek_official_anthropic_base_url(value));
    if mode != "official_api" {
        match agent_id.as_str() {
            "qoder" => {
                if env.get("QODER_PERSONAL_ACCESS_TOKEN").map(|v| v.trim())
                    == env.get("QODER_API_KEY").map(|v| v.trim())
                {
                    env.remove("QODER_PERSONAL_ACCESS_TOKEN");
                }
            }
            "trae" => {
                if env.get("TRAECLI_PERSONAL_ACCESS_TOKEN").map(|v| v.trim())
                    == env.get("TRAE_API_KEY").map(|v| v.trim())
                {
                    env.remove("TRAECLI_PERSONAL_ACCESS_TOKEN");
                }
            }
            _ => {}
        }
    }
    for key in auth_mode_scrubbed_env_keys(agent_id, &mode) {
        if *key == "DEEPSEEK_BASE_URL" && preserve_deepseek_anthropic_url {
            env.insert(
                "DEEPSEEK_BASE_URL".to_string(),
                DEEPSEEK_OFFICIAL_ANTHROPIC_BASE_URL.to_string(),
            );
            continue;
        }
        env.remove(*key);
    }
    if agent_id.as_str() == "cursor" {
        env.remove("CURSOR_API_BASE_URL");
    }
    if AgentKind::Antigravity.matches_id(agent_id.as_str()) {
        crate::apply_antigravity_env_policy(env);
    }
    if mode == "official_api" {
        match agent_id.as_str() {
            "qoder" => {
                if let Some(key) = env
                    .get("QODER_API_KEY")
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                {
                    env.insert("QODER_PERSONAL_ACCESS_TOKEN".to_string(), key);
                }
            }
            "trae" => {
                if let Some(key) = env
                    .get("TRAE_API_KEY")
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                {
                    env.insert("TRAECLI_PERSONAL_ACCESS_TOKEN".to_string(), key);
                }
            }
            _ => {}
        }
    }
}

fn migrate_legacy_antigravity_auth_mode(agent_id: &AgentId, env: &mut HashMap<String, String>) {
    if !AgentKind::Antigravity.matches_id(agent_id.as_str()) {
        return;
    }
    if env
        .get("AGY_AUTH_METHOD")
        .is_some_and(|value| ANTIGRAVITY_MODES.contains(&value.as_str()))
    {
        return;
    }
    let mapped = match env.get("GEMINI_AUTH_MODE").map(String::as_str) {
        Some("gemini_api_key" | "custom") => "gemini-api-key",
        Some("vertex_adc" | "vertex_service_account" | "vertex_api_key") => "agent-platform",
        Some("login_google") => "oauth-personal",
        _ => return,
    };
    env.insert("AGY_AUTH_METHOD".to_string(), mapped.to_string());
}

pub fn built_in_auth_mode_scrubbed_env_keys(
    agent_id: &AgentId,
    env: &HashMap<String, String>,
) -> &'static [&'static str] {
    let Some(policy) = built_in_auth_mode_policy(agent_id) else {
        return &[];
    };
    if agent_id.as_str() == "antigravity" && !env.contains_key("AGY_AUTH_METHOD") {
        return &[];
    }
    let mode = resolved_auth_mode(agent_id, policy, env);
    if agent_id.as_str() == "deepseek_harness"
        && mode == "deepseek"
        && env
            .get("DEEPSEEK_BASE_URL")
            .is_some_and(|value| is_deepseek_official_anthropic_base_url(value))
    {
        return &[];
    }
    auth_mode_scrubbed_env_keys(agent_id, mode)
}

pub fn auth_mode_credential_env(agent_id: &AgentId, mode: &str) -> Option<&'static str> {
    match (agent_id.as_str(), mode) {
        (id, "agent-platform") if AgentKind::Antigravity.matches_id(id) => Some("GOOGLE_API_KEY"),
        (id, "gemini-api-key") if AgentKind::Antigravity.matches_id(id) => Some("GEMINI_API_KEY"),
        ("claude_code", "official_api" | "custom") => Some("ANTHROPIC_API_KEY"),
        ("muse_code", "official_api") => Some("META_API_KEY"),
        ("grok", "api_key") => Some("XAI_API_KEY"),
        ("cursor", "custom") => Some("CURSOR_API_KEY"),
        ("deepseek_harness", "deepseek" | "custom") => Some("DEEPSEEK_API_KEY"),
        ("opencode", "official_api") => Some("OPENCODE_API_KEY"),
        ("hermes", "official_api") => Some("NOUS_API_KEY"),
        ("kimi_code", "official_api") => Some("KIMI_API_KEY"),
        ("cline", "official_api") => Some("CLINE_API_KEY"),
        ("codebuddy", "official_api") => Some("CODEBUDDY_API_KEY"),
        ("qoder", "official_api") => Some("QODER_API_KEY"),
        ("kiro", "official_api") => Some("KIRO_API_KEY"),
        ("auggie", "official_api") => Some("AUGMENT_API_TOKEN"),
        ("trae", "official_api") => Some("TRAE_API_KEY"),
        ("command_code", "official_api") => Some("COMMAND_CODE_API_KEY"),
        ("zcode", "official_api") => Some("ZHIPU_API_KEY"),
        _ => None,
    }
}

/// Same-account secret for a headless machine. This is not an official API
/// mode: the settings API-key field stays hidden, and subscription login keeps
/// the value.
pub fn headless_account_env(agent_id: &AgentId) -> Option<&'static str> {
    match agent_id.as_str() {
        "codebuddy" => Some("CODEBUDDY_AUTH_TOKEN"),
        "qoder" => Some("QODER_PERSONAL_ACCESS_TOKEN"),
        "auggie" => Some("AUGMENT_SESSION_AUTH"),
        "trae" => Some("TRAECLI_PERSONAL_ACCESS_TOKEN"),
        "command_code" => Some("COMMAND_CODE_AUTH_TOKEN"),
        "zcode" => Some("ZCODE_AUTH_TOKEN"),
        _ => None,
    }
}

fn auth_mode_scrubbed_env_keys(agent_id: &AgentId, mode: &str) -> &'static [&'static str] {
    match (agent_id.as_str(), mode) {
        ("claude_code", "official_subscription" | "model_provider") => CLAUDE_SCRUB_ENV,
        ("muse_code", "official_subscription" | "model_provider") => MUSE_SCRUB_ENV,
        (id, "oauth-personal" | "model_provider") if AgentKind::Antigravity.matches_id(id) => {
            ANTIGRAVITY_ALL_AUTH_ENV
        }
        (id, "oauth-business") if AgentKind::Antigravity.matches_id(id) => {
            &["GEMINI_API_KEY", "GOOGLE_API_KEY"]
        }
        (id, "gemini-api-key") if AgentKind::Antigravity.matches_id(id) => &[
            "GOOGLE_API_KEY",
            "GOOGLE_CLOUD_PROJECT",
            "GOOGLE_CLOUD_LOCATION",
        ],
        (id, "agent-platform") if AgentKind::Antigravity.matches_id(id) => &["GEMINI_API_KEY"],
        ("grok", "subscription" | "model_provider") => GROK_SCRUB_ENV,
        ("cursor", "subscription") => built_in_auth_mode_policy(agent_id)
            .map(|policy| policy.subscription_scrub_env)
            .unwrap_or_default(),
        ("deepseek_harness", "deepseek") => DSH_OFFICIAL_SCRUB_ENV,
        ("kimi_code", "official_subscription" | "model_provider") => KIMI_SCRUB_ENV,
        ("codebuddy", "official_subscription" | "model_provider") => CODEBUDDY_SCRUB_ENV,
        ("qoder", "official_subscription" | "model_provider") => QODER_SCRUB_ENV,
        ("kiro", "official_subscription") => KIRO_SCRUB_ENV,
        ("auggie", "official_subscription" | "model_provider") => AUGGIE_SCRUB_ENV,
        ("trae", "official_subscription" | "model_provider") => TRAE_SCRUB_ENV,
        ("command_code", "official_subscription" | "model_provider") => COMMAND_CODE_SCRUB_ENV,
        ("zcode", "official_subscription" | "model_provider") => ZCODE_SCRUB_ENV,
        ("mimo_code", "official_subscription" | "model_provider") => MIMO_SCRUB_ENV,
        _ => &[],
    }
}

pub fn apply_built_in_launch_argument_policy(
    agent_id: &AgentId,
    env: &HashMap<String, String>,
    args: &mut Vec<String>,
) {
    apply_built_in_launch_argument_policy_for_program(agent_id, None, env, args);
}

pub fn apply_built_in_launch_argument_policy_for_program(
    agent_id: &AgentId,
    program: Option<&Path>,
    env: &HashMap<String, String>,
    args: &mut Vec<String>,
) {
    if let Some(profile) = crate::profiles::BuiltInProfileCatalog::management().profile(agent_id)
        && profile.topology == crate::profiles::ProfileTopology::NativeAcp
    {
        crate::profiles::normalize_acp_launch_args_for_program(
            profile,
            crate::profiles::ProfileComponent::CombinedRuntime,
            program,
            args,
        );
    }
    let mut prefix = Vec::new();
    match agent_id.as_str() {
        "cursor" => {
            if env
                .get("CURSOR_FORCE")
                .map(|value| value.trim())
                .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
            {
                prefix.push("--force".to_string());
            }
            if let Some(model) = env
                .get("CURSOR_MODEL")
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
            {
                prefix.extend(["--model".to_string(), model.to_string()]);
            }
        }
        "grok" => {
            prefix.push("--no-auto-update".to_string());
            let mode = env
                .get("GROK_PERMISSION_MODE")
                .map(|value| value.trim())
                .filter(|value| !value.is_empty());
            if grok_mode_skips_permission_prompts(mode) {
                if let Some(index) = args.iter().position(|argument| argument == "agent") {
                    args.insert(index + 1, "--always-approve".to_string());
                } else {
                    args.insert(0, "--always-approve".to_string());
                }
            } else if let Some(cli_mode) = grok_cli_permission_mode(mode) {
                prefix.extend(["--permission-mode".to_string(), cli_mode.to_string()]);
            }
        }
        "openclaw" => {
            if let Some(url) = env
                .get("OPENCLAW_GATEWAY_URL")
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
            {
                args.extend(["--url".to_string(), url.to_string()]);
            }
            if let Some(session) = env
                .get("OPENCLAW_SESSION_KEY")
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
            {
                args.extend(["--session".to_string(), session.to_string()]);
            }
        }
        _ => {}
    }
    args.splice(0..0, prefix);
}

pub fn apply_built_in_launch_policy(
    agent_id: &AgentId,
    env: &mut HashMap<String, String>,
    args: &mut Vec<String>,
) {
    apply_built_in_launch_policy_for_program(agent_id, None, env, args);
}

pub fn apply_built_in_launch_policy_for_program(
    agent_id: &AgentId,
    program: Option<&Path>,
    env: &mut HashMap<String, String>,
    args: &mut Vec<String>,
) {
    apply_built_in_auth_mode_policy(agent_id, env);
    if AgentKind::Antigravity.matches_id(agent_id.as_str()) {
        let report = crate::apply_antigravity_launch_env(env);
        if report.status == crate::AntigravitySyncStatus::Skipped
            && let Some(reason) = report.reason
        {
            tracing::warn!(
                path = %report.path.display(),
                reason = %reason,
                "antigravity auth settings sync skipped on launch"
            );
        }
    }
    match agent_id.as_str() {
        "codex" => {
            if codex_uses_chatgpt_subscription(env) {
                env.remove("OPENAI_API_KEY");
                env.remove("OPENAI_BASE_URL");
            }
            apply_codex_initial_agent_mode(env);
        }
        "muse_code" => {
            env.entry("MUSE_NO_AUTO_UPDATE".to_string())
                .or_insert_with(|| "1".to_string());
        }
        // pi-acp only advertises embedded-context support behind this switch.
        "pi" => {
            env.insert(
                "PI_ACP_ENABLE_EMBEDDED_CONTEXT".to_string(),
                "true".to_string(),
            );
            // pi-acp 0.0.33 hardcodes includeExtensionCommands=false. Newer
            // adapters honor this env; Dimo also merges discovered extension
            // commands into the ACP catalog so `/` can list them either way.
            env.insert(
                "PI_ACP_ENABLE_EXTENSION_COMMANDS".to_string(),
                "true".to_string(),
            );
            let home = env
                .get("HOME")
                .or_else(|| env.get("USERPROFILE"))
                .map(PathBuf::from)
                .or_else(dirs::home_dir);
            if let Some(home) = home {
                apply_pi_native_launch_env(&home, env);
            }
            let requested = env.get(PI_COMMAND_ENV).cloned();
            bind_pi_acp_pi_command(env, requested.as_deref());
        }
        "grok" => apply_grok_native_launch_env(env),
        "deepseek_harness" => apply_dsh_native_launch_env(env),
        "kimi_code" => apply_kimi_native_launch_env(env),
        // In-process Cline runtime so model switches apply, and no
        // `npm update -g cline` after stdin closes (Codeg pin 3.0.73).
        "cline" => {
            env.entry("CLINE_SESSION_BACKEND_MODE".to_string())
                .or_insert_with(|| "local".into());
            env.entry("CLINE_NO_AUTO_UPDATE".to_string())
                .or_insert_with(|| "1".into());
        }
        // OMP reads PI_CODING_AGENT_DIR. The parent process often has that
        // variable for Pi. Pin this child to the OMP directory Dimo writes,
        // and do not inherit Pi's ACP switches. MCP stays on session/new.
        "omp" => apply_omp_native_launch_env(env),
        _ => {}
    }
    apply_built_in_launch_argument_policy_for_program(agent_id, program, env, args);
}


mod native_launch;
pub use native_launch::*;

#[cfg(test)]
mod tests;

