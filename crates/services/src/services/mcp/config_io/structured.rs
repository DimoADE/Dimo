//! Per-agent MCP config IO for agents using TOML, YAML, or custom multi-schema
//! JSON layouts (Codex, OpenCode, Grok, Hermes, TRAE, Muse Code).

use std::{collections::BTreeMap, fs, path::Path};

use serde_json::{Map, Value, json};

use super::super::{
    error::{McpError, bad, internal},
    paths::{
        codex_config_toml_path, grok_config_toml_path, hermes_config_yaml_path, muse_mcp_json_path,
        opencode_config_path, read_codex_root_toml, read_grok_root_toml_at, read_json_file,
        trae_config_toml_path, write_codex_root_toml, write_grok_root_toml_at, write_json_file,
    },
    spec::{
        canonical_to_codex_entry, canonical_to_grok_entry, canonical_to_hermes_entry,
        canonical_to_muse_entry, canonical_to_opencode_spec, canonicalize_opencode_spec,
        canonicalize_spec, codex_entry_to_canonical, grok_entry_to_canonical,
        hermes_entry_to_canonical, muse_entry_to_canonical,
    },
    types::McpAppType,
};

/// Whether the Agent's config holds two servers named `id`, in a current and a
/// legacy section. Reading returns only the first, and removing deletes both.
pub(in super::super) fn is_stored_twice(app: McpAppType, id: &str) -> Result<bool, McpError> {
    let (root, sections) = match app {
        McpAppType::Codex => (
            serde_json::to_value(read_codex_root_toml()?)
                .map_err(|error| internal(error.to_string()))?,
            ["/mcp_servers", "/mcp/servers"],
        ),
        McpAppType::OpenCode => (
            read_json_file(&opencode_config_path())?,
            ["/mcpServers", "/mcp"],
        ),
        McpAppType::MuseCode => (
            read_json_file(&muse_mcp_json_path())?,
            ["/mcpServers", "/mcp_servers"],
        ),
        _ => return Ok(false),
    };
    Ok(sections.iter().all(|section| {
        root.pointer(section)
            .is_some_and(|servers| servers.get(id).is_some())
    }))
}

pub(in super::super) fn read_codex_servers() -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_codex_root_toml()?;
    let Some(table) = root.as_table() else {
        return Ok(BTreeMap::new());
    };
    let mut out = BTreeMap::new();
    if let Some(current) = table.get("mcp_servers").and_then(toml::Value::as_table) {
        for (id, spec) in current {
            if let Ok(normalized) = codex_entry_to_canonical(id, spec) {
                out.insert(id.to_string(), normalized);
            }
        }
    }
    if let Some(legacy) = table
        .get("mcp")
        .and_then(toml::Value::as_table)
        .and_then(|mcp| mcp.get("servers"))
        .and_then(toml::Value::as_table)
    {
        for (id, spec) in legacy {
            if out.contains_key(id) {
                continue;
            }
            if let Ok(normalized) = codex_entry_to_canonical(id, spec) {
                out.insert(id.to_string(), normalized);
            }
        }
    }
    Ok(out)
}

pub(in super::super) fn upsert_codex_server(id: &str, spec: &Value) -> Result<(), McpError> {
    let mut root = read_codex_root_toml()?;
    let table = root
        .as_table_mut()
        .ok_or_else(|| bad("Codex root TOML must be a table"))?;
    let codex_entry = canonical_to_codex_entry(spec)?;
    if !table
        .get("mcp_servers")
        .map(toml::Value::is_table)
        .unwrap_or(false)
    {
        table.insert(
            "mcp_servers".to_string(),
            toml::Value::Table(toml::map::Map::new()),
        );
    }
    let mcp_servers = table
        .get_mut("mcp_servers")
        .and_then(toml::Value::as_table_mut)
        .ok_or_else(|| bad("Codex mcp_servers must be a TOML table"))?;
    mcp_servers.insert(id.to_string(), codex_entry);
    if let Some(legacy_mcp) = table.get_mut("mcp").and_then(toml::Value::as_table_mut) {
        if let Some(legacy_servers) = legacy_mcp
            .get_mut("servers")
            .and_then(toml::Value::as_table_mut)
        {
            legacy_servers.remove(id);
            if legacy_servers.is_empty() {
                legacy_mcp.remove("servers");
            }
        }
        if legacy_mcp.is_empty() {
            table.remove("mcp");
        }
    }
    write_codex_root_toml(&root)
}

pub(in super::super) fn remove_codex_server(id: &str) -> Result<bool, McpError> {
    let path = codex_config_toml_path();
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_codex_root_toml()?;
    let Some(table) = root.as_table_mut() else {
        return Ok(false);
    };
    let mut removed = false;
    if let Some(mcp_servers) = table
        .get_mut("mcp_servers")
        .and_then(toml::Value::as_table_mut)
    {
        removed |= mcp_servers.remove(id).is_some();
        if mcp_servers.is_empty() {
            table.remove("mcp_servers");
        }
    }
    if let Some(legacy_mcp) = table.get_mut("mcp").and_then(toml::Value::as_table_mut) {
        if let Some(legacy_servers) = legacy_mcp
            .get_mut("servers")
            .and_then(toml::Value::as_table_mut)
        {
            removed |= legacy_servers.remove(id).is_some();
            if legacy_servers.is_empty() {
                legacy_mcp.remove("servers");
            }
        }
        if legacy_mcp.is_empty() {
            table.remove("mcp");
        }
    }
    if removed {
        write_codex_root_toml(&root)?;
    }
    Ok(removed)
}

pub(in super::super) fn read_opencode_servers() -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(&opencode_config_path())?;
    let mut out = BTreeMap::new();
    if let Some(servers) = root.get("mcpServers").and_then(Value::as_object) {
        for (id, spec) in servers {
            if let Ok(normalized) = canonicalize_spec(spec, "OpenCode mcpServers") {
                out.insert(id.to_string(), normalized);
            }
        }
    }
    if let Some(servers) = root.get("mcp").and_then(Value::as_object) {
        for (id, spec) in servers {
            if out.contains_key(id) {
                continue;
            }
            if let Ok(normalized) = canonicalize_opencode_spec(spec, "OpenCode mcp") {
                out.insert(id.to_string(), normalized);
            }
        }
    }
    Ok(out)
}

pub(in super::super) fn upsert_opencode_server(id: &str, spec: &Value) -> Result<(), McpError> {
    let path = opencode_config_path();
    let mut root = read_json_file(&path)?;
    if !root.is_object() {
        root = json!({});
    }
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;

    if obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        let canonical = canonicalize_spec(spec, "OpenCode write mcpServers")?;
        let map = obj
            .get_mut("mcpServers")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?;
        map.insert(id.to_string(), canonical);
    } else {
        if !obj.get("mcp").map(Value::is_object).unwrap_or(false) {
            obj.insert("mcp".to_string(), Value::Object(Map::new()));
        }
        let converted = canonical_to_opencode_spec(spec)?;
        let map = obj
            .get_mut("mcp")
            .and_then(Value::as_object_mut)
            .ok_or_else(|| bad(format!("invalid mcp in {}", path.display())))?;
        map.insert(id.to_string(), converted);
    }
    write_json_file(&path, &root)
}

pub(in super::super) fn remove_opencode_server(id: &str) -> Result<bool, McpError> {
    let path = opencode_config_path();
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_json_file(&path)?;
    let Some(obj) = root.as_object_mut() else {
        return Ok(false);
    };
    let mut removed = false;
    if let Some(servers) = obj.get_mut("mcpServers").and_then(Value::as_object_mut) {
        removed |= servers.remove(id).is_some();
    }
    if let Some(servers) = obj.get_mut("mcp").and_then(Value::as_object_mut) {
        removed |= servers.remove(id).is_some();
    }
    if removed {
        write_json_file(&path, &root)?;
    }
    Ok(removed)
}

pub(in super::super) fn read_grok_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_grok_root_toml_at(path)?;
    let mut out = BTreeMap::new();
    if let Some(servers) = root.get("mcp_servers").and_then(toml::Value::as_table) {
        for (id, entry) in servers {
            if let Ok(spec) = grok_entry_to_canonical(id, entry) {
                out.insert(id.clone(), spec);
            }
        }
    }
    Ok(out)
}

pub(in super::super) fn read_grok_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_grok_servers_at(&grok_config_toml_path())
}

pub(in super::super) fn upsert_grok_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    let mut root = read_grok_root_toml_at(path)?;
    let table = root
        .as_table_mut()
        .ok_or_else(|| bad("Grok root TOML must be a table"))?;
    if !table
        .get("mcp_servers")
        .map(toml::Value::is_table)
        .unwrap_or(false)
    {
        table.insert(
            "mcp_servers".to_string(),
            toml::Value::Table(toml::map::Map::new()),
        );
    }
    table
        .get_mut("mcp_servers")
        .and_then(toml::Value::as_table_mut)
        .ok_or_else(|| bad("Grok mcp_servers must be a table"))?
        .insert(id.to_string(), canonical_to_grok_entry(spec)?);
    write_grok_root_toml_at(path, &root)
}

pub(in super::super) fn upsert_grok_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_grok_server_at(&grok_config_toml_path(), id, spec)
}

/// Product MCP identities projected into `~/.grok/config.toml`.
pub(in super::super) const GROK_PRODUCT_MCP_IDS: &[&str] = &[
    "Dimo-superagent-mcp",
    "dimo-superagent-mcp",
    "dimo-delegation-mcp",
    "dimo-session-mcp",
    "dimo-workflow-mcp",
    "VibeX-superagent-mcp",
    "vibex-superagent-mcp",
    "vibex-delegation-mcp",
    "vibex-session-mcp",
    "vibex-workflow-mcp",
];

/// Grok waits this long for each native MCP during `session/new` (default 30).
pub(in super::super) const GROK_PRODUCT_MCP_STARTUP_TIMEOUT_SEC: i64 = 5;

/// Cap already-projected Grok product MCP startup waits so a stale Host URL
/// cannot freeze conversation create for the full 30s default.
pub fn patch_grok_product_mcp_startup_timeout() -> Result<bool, McpError> {
    patch_grok_product_mcp_startup_timeout_at(&grok_config_toml_path())
}

pub(in super::super) fn patch_grok_product_mcp_startup_timeout_at(
    path: &Path,
) -> Result<bool, McpError> {
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_grok_root_toml_at(path)?;
    let Some(servers) = root
        .as_table_mut()
        .and_then(|table| table.get_mut("mcp_servers"))
        .and_then(toml::Value::as_table_mut)
    else {
        return Ok(false);
    };
    let mut changed = false;
    for id in GROK_PRODUCT_MCP_IDS {
        let Some(entry) = servers.get_mut(*id).and_then(toml::Value::as_table_mut) else {
            continue;
        };
        if entry
            .get("startup_timeout_sec")
            .and_then(toml::Value::as_integer)
            != Some(GROK_PRODUCT_MCP_STARTUP_TIMEOUT_SEC)
        {
            entry.insert(
                "startup_timeout_sec".to_string(),
                toml::Value::Integer(GROK_PRODUCT_MCP_STARTUP_TIMEOUT_SEC),
            );
            changed = true;
        }
    }
    if changed {
        write_grok_root_toml_at(path, &root)?;
    }
    Ok(changed)
}

pub(in super::super) fn remove_grok_server_at(path: &Path, id: &str) -> Result<bool, McpError> {
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_grok_root_toml_at(path)?;
    let Some(table) = root.as_table_mut() else {
        return Ok(false);
    };
    let removed = table
        .get_mut("mcp_servers")
        .and_then(toml::Value::as_table_mut)
        .is_some_and(|servers| servers.remove(id).is_some());
    if table
        .get("mcp_servers")
        .and_then(toml::Value::as_table)
        .is_some_and(toml::map::Map::is_empty)
    {
        table.remove("mcp_servers");
    }
    if removed {
        write_grok_root_toml_at(path, &root)?;
    }
    Ok(removed)
}

pub(in super::super) fn remove_grok_server(id: &str) -> Result<bool, McpError> {
    remove_grok_server_at(&grok_config_toml_path(), id)
}

pub(in super::super) fn read_hermes_servers() -> Result<BTreeMap<String, Value>, McpError> {
    let path = hermes_config_yaml_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return Ok(BTreeMap::new());
    };
    let root: serde_yaml::Value = match serde_yaml::from_str(&raw) {
        Ok(value) => value,
        Err(_) => return Ok(BTreeMap::new()),
    };
    let mut out = BTreeMap::new();
    let Some(servers) = root
        .get("mcp_servers")
        .and_then(serde_yaml::Value::as_mapping)
    else {
        return Ok(out);
    };
    for (key, entry) in servers {
        let Some(id) = key.as_str() else { continue };
        if let Ok(spec) = hermes_entry_to_canonical(entry, id) {
            out.insert(id.to_string(), spec);
        }
    }
    Ok(out)
}

pub(in super::super) fn upsert_hermes_server(id: &str, spec: &Value) -> Result<(), McpError> {
    use serde_yaml::{Mapping, Value as Yaml};
    let entry = canonical_to_hermes_entry(spec)?;
    let path = hermes_config_yaml_path();

    let mut root: Yaml = match fs::read_to_string(&path) {
        Ok(raw) if !raw.trim().is_empty() => serde_yaml::from_str(&raw)
            .map_err(|e| bad(format!("invalid hermes config.yaml: {e}")))?,
        Ok(_) => Yaml::Mapping(Mapping::new()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Yaml::Mapping(Mapping::new()),
        Err(e) => return Err(internal(format!("read hermes config.yaml failed: {e}"))),
    };
    if !root.is_mapping() {
        root = Yaml::Mapping(Mapping::new());
    }
    let root_map = root.as_mapping_mut().expect("root is a mapping");
    let servers_key = Yaml::String("mcp_servers".to_string());
    if !root_map
        .get(&servers_key)
        .map(Yaml::is_mapping)
        .unwrap_or(false)
    {
        root_map.insert(servers_key.clone(), Yaml::Mapping(Mapping::new()));
    }
    let servers = root_map
        .get_mut(&servers_key)
        .and_then(Yaml::as_mapping_mut)
        .ok_or_else(|| bad("hermes mcp_servers must be a mapping"))?;
    servers.insert(Yaml::String(id.to_string()), entry);

    let yaml = serde_yaml::to_string(&root)
        .map_err(|e| bad(format!("serialize hermes config.yaml failed: {e}")))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| internal(e.to_string()))?;
    }
    fs::write(&path, yaml).map_err(|e| internal(e.to_string()))
}

pub(in super::super) fn remove_hermes_server(id: &str) -> Result<bool, McpError> {
    use serde_yaml::Value as Yaml;
    let path = hermes_config_yaml_path();
    let raw = match fs::read_to_string(&path) {
        Ok(raw) if !raw.trim().is_empty() => raw,
        _ => return Ok(false),
    };
    let mut root: Yaml = match serde_yaml::from_str(&raw) {
        Ok(value) => value,
        Err(_) => return Ok(false),
    };
    let Some(root_map) = root.as_mapping_mut() else {
        return Ok(false);
    };
    let servers_key = Yaml::String("mcp_servers".to_string());
    let Some(servers) = root_map
        .get_mut(&servers_key)
        .and_then(Yaml::as_mapping_mut)
    else {
        return Ok(false);
    };
    let removed = servers.remove(Yaml::String(id.to_string())).is_some();
    if servers.is_empty() {
        root_map.remove(servers_key);
    }
    if removed {
        let yaml = serde_yaml::to_string(&root)
            .map_err(|e| bad(format!("serialize hermes config.yaml failed: {e}")))?;
        fs::write(&path, yaml).map_err(|e| internal(e.to_string()))?;
    }
    Ok(removed)
}

pub(in super::super) fn read_trae_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_grok_root_toml_at(path)?;
    let mut out = BTreeMap::new();
    let Some(servers) = root
        .as_table()
        .and_then(|table| table.get("mcp_servers"))
        .and_then(toml::Value::as_table)
    else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = codex_entry_to_canonical(id, spec) {
            out.insert(id.clone(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn read_trae_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_trae_servers_at(&trae_config_toml_path())
}

pub(in super::super) fn upsert_trae_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    let mut root = read_grok_root_toml_at(path)?;
    let table = root
        .as_table_mut()
        .ok_or_else(|| bad("TRAE CLI root TOML must be a table"))?;
    let entry = canonical_to_codex_entry(spec)?;
    if !table
        .get("mcp_servers")
        .map(toml::Value::is_table)
        .unwrap_or(false)
    {
        table.insert(
            "mcp_servers".to_string(),
            toml::Value::Table(toml::map::Map::new()),
        );
    }
    table
        .get_mut("mcp_servers")
        .and_then(toml::Value::as_table_mut)
        .ok_or_else(|| bad("TRAE CLI mcp_servers must be a TOML table"))?
        .insert(id.to_string(), entry);
    write_grok_root_toml_at(path, &root)
}

pub(in super::super) fn upsert_trae_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_trae_server_at(&trae_config_toml_path(), id, spec)
}

pub(in super::super) fn remove_trae_server(id: &str) -> Result<bool, McpError> {
    remove_grok_server_at(&trae_config_toml_path(), id)
}

pub(in super::super) fn read_muse_servers_at(
    path: &Path,
) -> Result<BTreeMap<String, Value>, McpError> {
    let root = read_json_file(path)?;
    let mut out = BTreeMap::new();
    let servers = root
        .get("mcpServers")
        .and_then(Value::as_object)
        .or_else(|| root.get("mcp_servers").and_then(Value::as_object));
    let Some(servers) = servers else {
        return Ok(out);
    };
    for (id, spec) in servers {
        if let Ok(normalized) = muse_entry_to_canonical(spec, id) {
            out.insert(id.clone(), normalized);
        }
    }
    Ok(out)
}

pub(in super::super) fn read_muse_servers() -> Result<BTreeMap<String, Value>, McpError> {
    read_muse_servers_at(&muse_mcp_json_path())
}

pub(in super::super) fn upsert_muse_server_at(
    path: &Path,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    let mut root = read_json_file(path)?;
    if !root.is_object() {
        root = json!({});
    }
    let entry = canonical_to_muse_entry(spec)?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| bad(format!("invalid JSON root in {}", path.display())))?;
    obj.entry("schema_version".to_string())
        .or_insert_with(|| json!(1));
    // Migrate legacy `mcp_servers` entries into `mcpServers` and delete `mcp_servers`,
    // because Muse disables all MCP servers when both keys coexist.
    let legacy = obj.remove("mcp_servers");
    if !obj.get("mcpServers").map(Value::is_object).unwrap_or(false) {
        obj.insert(
            "mcpServers".to_string(),
            legacy
                .filter(Value::is_object)
                .unwrap_or_else(|| Value::Object(Map::new())),
        );
    } else if let Some(Value::Object(legacy_map)) = legacy
        && let Some(servers) = obj.get_mut("mcpServers").and_then(Value::as_object_mut)
    {
        for (legacy_id, legacy_val) in legacy_map {
            servers.entry(legacy_id).or_insert(legacy_val);
        }
    }
    obj.get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| bad(format!("invalid mcpServers in {}", path.display())))?
        .insert(id.to_string(), entry);
    write_json_file(path, &root)
}

pub(in super::super) fn upsert_muse_server(id: &str, spec: &Value) -> Result<(), McpError> {
    upsert_muse_server_at(&muse_mcp_json_path(), id, spec)
}

pub(in super::super) fn remove_muse_server_at(path: &Path, id: &str) -> Result<bool, McpError> {
    if !path.is_file() {
        return Ok(false);
    }
    let mut root = read_json_file(path)?;
    let Some(obj) = root.as_object_mut() else {
        return Ok(false);
    };
    let mut removed = false;
    for key in ["mcpServers", "mcp_servers"] {
        if let Some(servers) = obj.get_mut(key).and_then(Value::as_object_mut)
            && servers.remove(id).is_some()
        {
            removed = true;
        }
    }
    if removed {
        obj.entry("schema_version".to_string())
            .or_insert_with(|| json!(1));
        write_json_file(path, &root)?;
    }
    Ok(removed)
}

pub(in super::super) fn remove_muse_server(id: &str) -> Result<bool, McpError> {
    remove_muse_server_at(&muse_mcp_json_path(), id)
}
