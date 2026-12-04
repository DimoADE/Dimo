//! Per-agent MCP config IO for JSON `mcpServers`-based agent configurations
//! (Claude Code, Antigravity, OpenClaw, Cline, CodeBuddy, Kimi Code, Qoder,
//! OMP, Cursor, DeepSeek, Pi, Auggie, ZCode, Kiro, Command Code).

use std::{collections::BTreeMap, path::Path};

use serde_json::{Map, Value, json};

use super::super::{
    error::{McpError, bad},
    paths::{
        antigravity_config_path, auggie_settings_path, claude_config_path, claude_local_plugin_key,
        claude_settings_path, cline_config_path, codebuddy_config_path, codebuddy_settings_path,
        command_code_mcp_json_path, cursor_mcp_json_path, deepseek_mcp_json_path,
        kimi_code_mcp_json_path, kiro_mcp_json_path, omp_mcp_json_path, openclaw_config_path,
        pi_mcp_json_path, qoder_settings_path, read_json_file, remove_json_mcp_server_at,
        write_json_file, zcode_mcp_json_path,
    },
    spec::{
        canonical_to_cline_entry, canonical_to_command_code_entry, canonical_to_cursor_entry,
        canonical_to_kimi_code_entry, canonical_to_kiro_entry, canonicalize_spec,
        command_code_entry_to_canonical, kimi_code_entry_to_canonical,
    },
};

pub(in super::super) fn read_claude_servers() -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(&claude_config_path())?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = canonicalize_spec(spec, "Claude config") {
            out.insert(id.to_string(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn upsert_claude_server(id: &str, spec: &Value) -> Result<(), McpError> {
    let path = claude_config_path();
    let mut root = read_json_file(&path)?;
    if !root.is_object() {
        root = json!({});
    }
    let canonical = canonicalize_spec(spec, "Claude write")?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    let map = obj
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?;
    map.insert(id.to_string(), canonical);
    write_json_file(&path, &root)?;
    enable_claude_local_plugin(id)
}

pub(in super::super) fn remove_claude_server(id: &str) -> Result<bool, McpError> {
    let path = claude_config_path();
    if !path.exists() {
        disable_claude_local_plugin(id)?;
        return Ok(false);
    }
    let mut root = read_json_file(&path)?;
    let Some(obj) = root.as_object_mut() else {
        disable_claude_local_plugin(id)?;
        return Ok(false);
    };
    let Some(servers) = obj.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        disable_claude_local_plugin(id)?;
        return Ok(false);
    };
    let removed = servers.remove(id).is_some();
    if removed {
        write_json_file(&path, &root)?;
    }
    disable_claude_local_plugin(id)?;
    Ok(removed)
}

/// Claude Code gates user-scope MCP servers behind `enabledPlugins`: a server
/// defined in `~/.claude.json` will not load until `<id>@local: true` appears
/// in `~/.claude/settings.json`.
pub(in super::super) fn enable_claude_local_plugin(id: &str) -> Result<(), McpError> {
    let path = claude_settings_path();
    let mut root = read_json_file(&path)?;
    if !root.is_object() {
        root = json!({});
    }
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj
        .get("enabledPlugins")
        .map(Value::is_object)
        .unwrap_or(false)
    {
        obj.insert("enabledPlugins".to_string(), Value::Object(Map::new()));
    }
    let plugins = obj
        .get_mut("enabledPlugins")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid enabledPlugins in {}", path.display())))?;
    let key = claude_local_plugin_key(id);
    if matches!(plugins.get(&key), Some(Value::Bool(true))) {
        return Ok(());
    }
    plugins.insert(key, Value::Bool(true));
    write_json_file(&path, &root)
}

pub(in super::super) fn disable_claude_local_plugin(id: &str) -> Result<(), McpError> {
    let path = claude_settings_path();
    if !path.exists() {
        return Ok(());
    }
    let mut root = read_json_file(&path)?;
    let Some(obj) = root.as_object_mut() else {
        return Ok(());
    };
    let Some(plugins) = obj.get_mut("enabledPlugins").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    if plugins.remove(&claude_local_plugin_key(id)).is_some() {
        write_json_file(&path, &root)?;
    }
    Ok(())
}

pub(in super::super) fn read_antigravity_servers() -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(&antigravity_config_path())?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = canonicalize_spec(spec, "Antigravity config") {
            out.insert(id.to_string(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn upsert_antigravity_server(id: &str, spec: &Value) -> Result<(), McpError> {
    let path = antigravity_config_path();
    let mut root = read_json_file(&path)?;
    if !root.is_object() {
        root = json!({});
    }
    let canonical = canonicalize_spec(spec, "Antigravity write")?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    let map = obj
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?;
    map.insert(id.to_string(), canonical);
    write_json_file(&path, &root)
}

pub(in super::super) fn remove_antigravity_server(id: &str) -> Result<bool, McpError> {
    let path = antigravity_config_path();
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_json_file(&path)?;
    let Some(obj) = root.as_object_mut() else {
        return Ok(false);
    };
    let Some(servers) = obj.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let removed = servers.remove(id).is_some();
    if removed {
        write_json_file(&path, &root)?;
    }
    Ok(removed)
}

pub(in super::super) fn read_openclaw_servers() -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(&openclaw_config_path())?;
    let mut out = BTreeMap::new();
    let Some(mcp) = root.get("mcp").and_then(Value::as_object) else {
        return Ok(out);
    };
    let Some(servers) = mcp.get("servers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = canonicalize_spec(spec, "OpenClaw config") {
            out.insert(id.to_string(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn upsert_openclaw_server(id: &str, spec: &Value) -> Result<(), McpError> {
    let path = openclaw_config_path();
    let mut root = read_json_file(&path)?;
    if !root.is_object() {
        root = json!({});
    }
    let canonical = canonicalize_spec(spec, "OpenClaw write")?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcp").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcp".to_string(), json!({}));
    }
    let mcp = obj
        .get_mut("mcp")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcp in {}", path.display())))?;
    if !mcp.get("servers").map(Value::is_object).unwrap_or(false) {
        mcp.insert("servers".to_string(), Value::Object(Map::new()));
    }
    let servers = mcp
        .get_mut("servers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcp.servers in {}", path.display())))?;
    servers.insert(id.to_string(), canonical);
    write_json_file(&path, &root)
}

pub(in super::super) fn remove_openclaw_server(id: &str) -> Result<bool, McpError> {
    let path = openclaw_config_path();
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_json_file(&path)?;
    let Some(obj) = root.as_object_mut() else {
        return Ok(false);
    };
    let Some(mcp) = obj.get_mut("mcp").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let Some(servers) = mcp.get_mut("servers").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let removed = servers.remove(id).is_some();
    if removed {
        if servers.is_empty() {
            mcp.remove("servers");
        }
        if mcp.is_empty() {
            obj.remove("mcp");
        }
        write_json_file(&path, &root)?;
    }
    Ok(removed)
}

pub(in super::super) fn read_cline_servers() -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(&cline_config_path())?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = canonicalize_spec(spec, "Cline config") {
            out.insert(id.to_string(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn upsert_cline_server(id: &str, spec: &Value) -> Result<(), McpError> {
    let path = cline_config_path();
    let mut root = read_json_file(&path)?;
    if !root.is_object() {
        root = json!({});
    }
    let canonical = canonical_to_cline_entry(spec)?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    let map = obj
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?;
    map.insert(id.to_string(), canonical);
    write_json_file(&path, &root)
}

pub(in super::super) fn remove_cline_server(id: &str) -> Result<bool, McpError> {
    let path = cline_config_path();
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_json_file(&path)?;
    let Some(obj) = root.as_object_mut() else {
        return Ok(false);
    };
    let Some(servers) = obj.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let removed = servers.remove(id).is_some();
    if removed {
        write_json_file(&path, &root)?;
    }
    Ok(removed)
}

pub(in super::super) fn read_codebuddy_servers() -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(&codebuddy_config_path())?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(spec) = canonicalize_spec(spec, "CodeBuddy config") {
            out.insert(id.clone(), spec);
        }
    }
    Ok(out)
}

pub(in super::super) fn set_codebuddy_local_plugin(
    id: &str,
    enabled: bool,
) -> Result<(), McpError> {
    let path = codebuddy_settings_path();
    if !enabled && !path.exists() {
        return Ok(());
    }
    let mut root = read_json_file(&path)?;
    if !root.is_object() {
        root = json!({});
    }
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj
        .get("enabledPlugins")
        .map(Value::is_object)
        .unwrap_or(false)
    {
        if !enabled {
            return Ok(());
        }
        obj.insert("enabledPlugins".to_string(), Value::Object(Map::new()));
    }
    let plugins = obj
        .get_mut("enabledPlugins")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid enabledPlugins in {}", path.display())))?;
    let key = claude_local_plugin_key(id);
    let changed = if enabled {
        plugins.insert(key, Value::Bool(true)) != Some(Value::Bool(true))
    } else {
        plugins.remove(&key).is_some()
    };
    if changed {
        write_json_file(&path, &root)?;
    }
    Ok(())
}

pub(in super::super) fn upsert_codebuddy_server(id: &str, spec: &Value) -> Result<(), McpError> {
    let path = codebuddy_config_path();
    let mut root = read_json_file(&path)?;
    if !root.is_object() {
        root = json!({});
    }
    let canonical = canonicalize_spec(spec, "CodeBuddy write")?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    obj.get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?
        .insert(id.to_string(), canonical);
    write_json_file(&path, &root)?;
    set_codebuddy_local_plugin(id, true)
}

pub(in super::super) fn remove_codebuddy_server(id: &str) -> Result<bool, McpError> {
    let path = codebuddy_config_path();
    let removed = if path.exists() {
        let mut root = read_json_file(&path)?;
        let removed = root
            .get_mut("mcpServers")
            .and_then(Value::as_object_mut)
            .is_some_and(|servers| servers.remove(id).is_some());
        if removed {
            write_json_file(&path, &root)?;
        }
        removed
    } else {
        false
    };
    set_codebuddy_local_plugin(id, false)?;
    Ok(removed)
}

pub(in super::super) fn read_kimi_code_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(path)?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(spec) = kimi_code_entry_to_canonical(spec, id) {
            out.insert(id.clone(), spec);
        }
    }
    Ok(out)
}

pub(in super::super) fn read_kimi_code_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_kimi_code_servers_at(&kimi_code_mcp_json_path())
}

pub(in super::super) fn upsert_kimi_code_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    let mut root = read_json_file(path)?;
    if !root.is_object() {
        root = json!({});
    }
    let entry = canonical_to_kimi_code_entry(spec)?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    obj.get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?
        .insert(id.to_string(), entry);
    write_json_file(path, &root)
}

pub(in super::super) fn upsert_kimi_code_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_kimi_code_server_at(&kimi_code_mcp_json_path(), id, spec)
}

pub(in super::super) fn remove_kimi_code_server(id: &str) -> Result<bool, McpError> {
    remove_json_mcp_server_at(&kimi_code_mcp_json_path(), id)
}

pub(in super::super) fn read_qoder_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(path)?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = canonicalize_spec(spec, "Qoder config") {
            out.insert(id.clone(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn read_qoder_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_qoder_servers_at(&qoder_settings_path())
}

pub(in super::super) fn upsert_qoder_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    let mut root = read_json_file(path)?;
    if !root.is_object() {
        root = json!({});
    }
    let canonical = canonicalize_spec(spec, "Qoder write")?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    obj.get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?
        .insert(id.to_string(), canonical);
    write_json_file(path, &root)
}

pub(in super::super) fn upsert_qoder_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_qoder_server_at(&qoder_settings_path(), id, spec)
}

pub(in super::super) fn remove_qoder_server(id: &str) -> Result<bool, McpError> {
    remove_json_mcp_server_at(&qoder_settings_path(), id)
}

pub(in super::super) fn read_omp_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(path)?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = canonicalize_spec(spec, "OMP config") {
            out.insert(id.clone(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn read_omp_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_omp_servers_at(&omp_mcp_json_path())
}

pub(in super::super) fn upsert_omp_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    let mut root = read_json_file(path)?;
    if !root.is_object() {
        root = json!({});
    }
    let canonical = canonicalize_spec(spec, "OMP write")?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    obj.get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?
        .insert(id.to_string(), canonical);
    write_json_file(path, &root)
}

pub(in super::super) fn upsert_omp_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_omp_server_at(&omp_mcp_json_path(), id, spec)
}

pub(in super::super) fn remove_omp_server(id: &str) -> Result<bool, McpError> {
    remove_json_mcp_server_at(&omp_mcp_json_path(), id)
}

pub(in super::super) fn read_cursor_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(path)?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        let mut spec = spec.clone();
        if let Some(obj) = spec.as_object_mut() {
            obj.remove("type");
            obj.remove("transport");
        }
        if let Ok(spec) = canonicalize_spec(&spec, &format!("Cursor config '{id}'")) {
            out.insert(id.clone(), spec);
        }
    }
    Ok(out)
}

pub(in super::super) fn read_cursor_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_cursor_servers_at(&cursor_mcp_json_path())
}

pub(in super::super) fn upsert_cursor_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    let mut root = read_json_file(path)?;
    if !root.is_object() {
        root = json!({});
    }
    let entry = canonical_to_cursor_entry(spec)?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    obj.get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?
        .insert(id.to_string(), entry);
    write_json_file(path, &root)
}

pub(in super::super) fn upsert_cursor_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_cursor_server_at(&cursor_mcp_json_path(), id, spec)
}

pub(in super::super) fn remove_cursor_server(id: &str) -> Result<bool, McpError> {
    remove_json_mcp_server_at(&cursor_mcp_json_path(), id)
}

pub(in super::super) fn read_deepseek_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    read_qoder_servers_at(path)
}

pub(in super::super) fn read_deepseek_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_deepseek_servers_at(&deepseek_mcp_json_path())
}

pub(in super::super) fn upsert_deepseek_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    upsert_qoder_server_at(path, id, spec)
}

pub(in super::super) fn upsert_deepseek_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_deepseek_server_at(&deepseek_mcp_json_path(), id, spec)
}

pub(in super::super) fn remove_deepseek_server(id: &str) -> Result<bool, McpError> {
    remove_json_mcp_server_at(&deepseek_mcp_json_path(), id)
}

pub(in super::super) fn read_pi_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    read_qoder_servers_at(path)
}

pub(in super::super) fn read_pi_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_pi_servers_at(&pi_mcp_json_path())
}

pub(in super::super) fn upsert_pi_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    upsert_qoder_server_at(path, id, spec)
}

pub(in super::super) fn upsert_pi_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_pi_server_at(&pi_mcp_json_path(), id, spec)
}

pub(in super::super) fn remove_pi_server(id: &str) -> Result<bool, McpError> {
    remove_json_mcp_server_at(&pi_mcp_json_path(), id)
}

pub(in super::super) fn read_auggie_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    read_qoder_servers_at(path)
}

pub(in super::super) fn read_auggie_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_auggie_servers_at(&auggie_settings_path())
}

pub(in super::super) fn upsert_auggie_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    upsert_qoder_server_at(path, id, spec)
}

pub(in super::super) fn upsert_auggie_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_auggie_server_at(&auggie_settings_path(), id, spec)
}

pub(in super::super) fn remove_auggie_server(id: &str) -> Result<bool, McpError> {
    remove_json_mcp_server_at(&auggie_settings_path(), id)
}

pub(in super::super) fn read_zcode_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    read_qoder_servers_at(path)
}

pub(in super::super) fn read_zcode_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_zcode_servers_at(&zcode_mcp_json_path())
}

pub(in super::super) fn upsert_zcode_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    upsert_qoder_server_at(path, id, spec)
}

pub(in super::super) fn upsert_zcode_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_zcode_server_at(&zcode_mcp_json_path(), id, spec)
}

pub(in super::super) fn remove_zcode_server(id: &str) -> Result<bool, McpError> {
    remove_json_mcp_server_at(&zcode_mcp_json_path(), id)
}

pub(in super::super) fn read_kiro_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(path)?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = canonicalize_spec(spec, &format!("Kiro config '{id}'")) {
            out.insert(id.clone(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn read_kiro_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_kiro_servers_at(&kiro_mcp_json_path())
}

pub(in super::super) fn upsert_kiro_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    let mut root = read_json_file(path)?;
    if !root.is_object() {
        root = json!({});
    }
    let entry = canonical_to_kiro_entry(spec)?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    obj.get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?
        .insert(id.to_string(), entry);
    write_json_file(path, &root)
}

pub(in super::super) fn upsert_kiro_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_kiro_server_at(&kiro_mcp_json_path(), id, spec)
}

pub(in super::super) fn remove_kiro_server_at(path: &Path, id: &str) -> Result<bool, McpError> {
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_json_file(path)?;
    let Some(obj) = root.as_object_mut() else {
        return Ok(false);
    };
    let Some(servers) = obj.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let representable = servers
        .get(id)
        .is_some_and(|spec| canonicalize_spec(spec, "Kiro config").is_ok());
    if !representable {
        return Ok(false);
    }
    let removed = servers.remove(id).is_some();
    if removed {
        write_json_file(path, &root)?;
    }
    Ok(removed)
}

pub(in super::super) fn remove_kiro_server(id: &str) -> Result<bool, McpError> {
    remove_kiro_server_at(&kiro_mcp_json_path(), id)
}

pub(in super::super) fn read_command_code_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(path)?;
    let mut out = BTreeMap::new();
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = command_code_entry_to_canonical(spec, id) {
            out.insert(id.clone(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn read_command_code_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_command_code_servers_at(&command_code_mcp_json_path())
}

pub(in super::super) fn upsert_command_code_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    let mut root = read_json_file(path)?;
    if !root.is_object() {
        root = json!({});
    }
    let entry = canonical_to_command_code_entry(spec)?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert("mcpServers".to_string(), Value::Object(Map::new()));
    }
    obj.get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?
        .insert(id.to_string(), entry);
    write_json_file(path, &root)
}

pub(in super::super) fn upsert_command_code_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_command_code_server_at(&command_code_mcp_json_path(), id, spec)
}

pub(in super::super) fn remove_command_code_server(id: &str) -> Result<bool, McpError> {
    remove_json_mcp_server_at(&command_code_mcp_json_path(), id)
}
