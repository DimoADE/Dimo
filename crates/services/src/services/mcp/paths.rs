//! Per-agent native MCP configuration paths, saved-environment task local,
//! and low-level JSON / TOML file IO primitives.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    future::Future,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use super::error::{McpError, bad, internal};

tokio::task_local! {
    static SAVED_AGENT_ENVIRONMENT: HashMap<String, String>;
}

pub async fn with_saved_agent_environment<F>(
    environment: HashMap<String, String>,
    future: F,
) -> F::Output
where
    F: Future,
{
    SAVED_AGENT_ENVIRONMENT.scope(environment, future).await
}

/// The marketplace suffix Claude Code uses when toggling user-scope MCP
/// servers via `enabledPlugins` ("local" marks user-managed entries).
pub(super) const CLAUDE_LOCAL_PLUGIN_MARKETPLACE: &str = "local";

// ---------------------------------------------------------------------------
// Path helpers
// ---------------------------------------------------------------------------

pub(super) fn home_dir_or_default() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

pub(super) fn configured_value(variable: &str) -> Option<String> {
    SAVED_AGENT_ENVIRONMENT
        .try_with(|environment| environment.get(variable).cloned())
        .ok()
        .flatten()
        .or_else(|| std::env::var(variable).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub(super) fn configured_dir(variable: &str, fallback: PathBuf) -> PathBuf {
    let Some(raw) = configured_value(variable) else {
        return fallback;
    };
    let value = raw.trim();
    if value.is_empty() {
        return fallback;
    }
    if value == "~" {
        return home_dir_or_default();
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return home_dir_or_default().join(rest);
    }
    PathBuf::from(value)
}

pub(super) fn codex_home_dir() -> PathBuf {
    let configured = configured_value("CODEX_HOME");

    match configured {
        Some(value) => {
            if value == "~" {
                home_dir_or_default()
            } else if let Some(remain) = value.strip_prefix("~/") {
                home_dir_or_default().join(remain)
            } else {
                PathBuf::from(value)
            }
        }
        None => home_dir_or_default().join(".codex"),
    }
}

pub(super) fn claude_config_path() -> PathBuf {
    home_dir_or_default().join(".claude.json")
}

pub(super) fn claude_settings_path() -> PathBuf {
    home_dir_or_default().join(".claude").join("settings.json")
}

pub(super) fn claude_local_plugin_key(id: &str) -> String {
    format!("{id}@{CLAUDE_LOCAL_PLUGIN_MARKETPLACE}")
}

pub(super) fn codex_config_toml_path() -> PathBuf {
    codex_home_dir().join("config.toml")
}

pub(super) fn opencode_config_path() -> PathBuf {
    agents::metadata::opencode_config_dir()
        .unwrap_or_else(|| home_dir_or_default().join(".config").join("opencode"))
        .join("opencode.json")
}

pub(super) fn antigravity_config_path() -> PathBuf {
    configured_dir("GEMINI_HOME", home_dir_or_default().join(".gemini"))
        .join("config")
        .join("mcp_config.json")
}

pub(super) fn openclaw_config_path() -> PathBuf {
    configured_dir("OPENCLAW_HOME", home_dir_or_default().join(".openclaw")).join("openclaw.json")
}

pub(super) fn cline_config_path() -> PathBuf {
    configured_dir(
        "CLINE_DIR",
        home_dir_or_default().join(".cline").join("data"),
    )
    .join("settings")
    .join("cline_mcp_settings.json")
}

pub(super) fn hermes_home_dir() -> PathBuf {
    configured_dir("HERMES_HOME", home_dir_or_default().join(".hermes"))
}

pub(super) fn hermes_config_yaml_path() -> PathBuf {
    hermes_home_dir().join("config.yaml")
}

pub(super) fn codebuddy_config_path() -> PathBuf {
    home_dir_or_default().join(".codebuddy.json")
}

pub(super) fn codebuddy_settings_path() -> PathBuf {
    configured_dir(
        "CODEBUDDY_CONFIG_DIR",
        home_dir_or_default().join(".codebuddy"),
    )
    .join("settings.json")
}

pub(super) fn kimi_code_mcp_json_path() -> PathBuf {
    configured_dir("KIMI_CODE_HOME", home_dir_or_default().join(".kimi-code")).join("mcp.json")
}

pub(super) fn grok_config_toml_path() -> PathBuf {
    configured_dir("GROK_HOME", home_dir_or_default().join(".grok")).join("config.toml")
}

pub(super) fn cursor_mcp_json_path() -> PathBuf {
    // Cursor's CLI hard-codes the user MCP file even when its chat/config roots
    // are relocated with CURSOR_CONFIG_DIR or XDG_CONFIG_HOME.
    home_dir_or_default().join(".cursor").join("mcp.json")
}

pub(super) fn qoder_settings_path() -> PathBuf {
    configured_dir("QODER_CONFIG_DIR", home_dir_or_default().join(".qoder")).join("settings.json")
}

pub(super) fn deepseek_mcp_json_path() -> PathBuf {
    configured_dir("DSH_HOME", home_dir_or_default().join(".dsh")).join("mcp.json")
}

pub(super) fn pi_mcp_json_path() -> PathBuf {
    configured_dir(
        "PI_CODING_AGENT_DIR",
        home_dir_or_default().join(".pi").join("agent"),
    )
    .join("mcp.json")
}

pub(super) fn kiro_mcp_json_path() -> PathBuf {
    configured_dir("KIRO_HOME", home_dir_or_default().join(".kiro"))
        .join("settings")
        .join("mcp.json")
}

pub(super) fn auggie_settings_path() -> PathBuf {
    configured_dir("AUGMENT_HOME", home_dir_or_default().join(".augment")).join("settings.json")
}

pub(super) fn trae_config_toml_path() -> PathBuf {
    configured_dir("TRAE_HOME", home_dir_or_default().join(".trae")).join("traecli.toml")
}

pub(super) fn command_code_mcp_json_path() -> PathBuf {
    configured_dir(
        "COMMAND_CODE_HOME",
        home_dir_or_default().join(".commandcode"),
    )
    .join("mcp.json")
}

pub(super) fn zcode_mcp_json_path() -> PathBuf {
    configured_dir("ZCODE_HOME", home_dir_or_default().join(".zcode")).join("mcp.json")
}

pub(super) fn omp_mcp_json_path() -> PathBuf {
    let environment = SAVED_AGENT_ENVIRONMENT
        .try_with(|environment| {
            environment
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default();
    omp_mcp_json_path_in(&home_dir_or_default(), &environment)
}

pub(super) fn omp_mcp_json_path_in(home: &Path, environment: &BTreeMap<String, String>) -> PathBuf {
    // Same rule as launch: a process or saved dir that points at Pi is not OMP.
    agents::omp_agent_dir(home, environment).join("mcp.json")
}

pub(super) fn muse_mcp_json_path() -> PathBuf {
    configured_dir("XDG_CONFIG_HOME", home_dir_or_default().join(".config"))
        .join("muse")
        .join("settings.json")
}

// ---------------------------------------------------------------------------
// File IO helpers
// ---------------------------------------------------------------------------

pub(super) fn read_json_file(path: &Path) -> Result<Value, McpError> {
    if !path.exists() {
        return Ok(json!({}));
    }
    let raw = fs::read_to_string(path).map_err(|e| internal(e.to_string()))?;
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str::<Value>(&raw)
        .map_err(|e| bad(format!("invalid JSON at {}: {e}", path.display())))
}

pub(super) fn write_json_file(path: &Path, value: &Value) -> Result<(), McpError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| internal(e.to_string()))?;
    }
    let serialized = serde_json::to_string_pretty(value).map_err(|e| {
        bad(format!(
            "failed to serialize JSON for {}: {e}",
            path.display()
        ))
    })?;
    fs::write(path, format!("{serialized}\n")).map_err(|e| internal(e.to_string()))
}

pub(super) fn read_codex_root_toml() -> Result<toml::Value, McpError> {
    let path = codex_config_toml_path();
    if !path.exists() {
        return Ok(toml::Value::Table(toml::map::Map::new()));
    }
    let raw = fs::read_to_string(&path).map_err(|e| internal(e.to_string()))?;
    let parsed = raw
        .parse::<toml::Value>()
        .map_err(|e| bad(format!("invalid TOML at {}: {e}", path.display())))?;
    if !parsed.is_table() {
        return Err(bad(format!(
            "invalid TOML root at {}: expected table",
            path.display()
        )));
    }
    Ok(parsed)
}

pub(super) fn write_codex_root_toml(root: &toml::Value) -> Result<(), McpError> {
    let path = codex_config_toml_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| internal(e.to_string()))?;
    }
    let serialized = toml::to_string_pretty(root).map_err(|e| {
        bad(format!(
            "failed to serialize TOML for {}: {e}",
            path.display()
        ))
    })?;
    fs::write(&path, format!("{serialized}\n")).map_err(|e| internal(e.to_string()))
}

pub(super) fn read_grok_root_toml_at(path: &Path) -> Result<toml::Value, McpError> {
    if !path.exists() {
        return Ok(toml::Value::Table(toml::map::Map::new()));
    }
    let raw = fs::read_to_string(path).map_err(|error| internal(error.to_string()))?;
    let root = raw
        .parse::<toml::Value>()
        .map_err(|error| bad(format!("invalid TOML at {}: {error}", path.display())))?;
    if !root.is_table() {
        return Err(bad(format!(
            "invalid TOML root at {}: expected table",
            path.display()
        )));
    }
    Ok(root)
}

pub(super) fn write_grok_root_toml_at(path: &Path, root: &toml::Value) -> Result<(), McpError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| internal(error.to_string()))?;
    }
    let serialized = toml::to_string_pretty(root)
        .map_err(|error| bad(format!("failed to serialize {}: {error}", path.display())))?;
    fs::write(path, format!("{serialized}\n")).map_err(|error| internal(error.to_string()))
}

pub(super) fn remove_json_mcp_server_at(path: &Path, id: &str) -> Result<bool, McpError> {
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_json_file(path)?;
    let removed = root
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .is_some_and(|servers| servers.remove(id).is_some());
    if removed {
        write_json_file(path, &root)?;
    }
    Ok(removed)
}
