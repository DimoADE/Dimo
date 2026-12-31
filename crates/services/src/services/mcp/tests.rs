use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::Path,
};

use serde_json::{Map, Value, json};

use super::{
    config_io::{json_agents::*, structured::*},
    local_servers::*,
    marketplace::{merge_official_search_results, snapshot_matches_official_server_id},
    official_registry::*,
    paths::*,
    spec::*,
    tools::*,
    types::*,
    *,
};

#[tokio::test]
async fn saved_cline_data_root_controls_the_native_mcp_path() {
    let root = tempfile::tempdir().unwrap();
    let data_root = root.path().join(".cline").join("data");
    let environment = HashMap::from([("CLINE_DIR".to_string(), data_root.display().to_string())]);

    let path = with_saved_agent_environment(environment, async { cline_config_path() }).await;

    assert_eq!(
        path,
        data_root.join("settings").join("cline_mcp_settings.json")
    );
}

#[tokio::test]
async fn saved_hermes_home_expands_tilde_for_mcp() {
    let environment =
        HashMap::from([("HERMES_HOME".to_string(), "~/.hermes-dimo-test".to_string())]);

    let path = with_saved_agent_environment(environment, async { hermes_config_yaml_path() }).await;

    assert_eq!(
        path,
        home_dir_or_default()
            .join(".hermes-dimo-test")
            .join("config.yaml")
    );
}

#[test]
fn canonicalizes_http_spec_and_infers_type() {
    let spec = json!({ "url": "https://example.com/mcp" });
    let canonical = canonicalize_spec(&spec, "test").expect("http spec");
    assert_eq!(canonical.get("type").and_then(Value::as_str), Some("http"));
    assert_eq!(
        canonical.get("url").and_then(Value::as_str),
        Some("https://example.com/mcp")
    );
}

#[test]
fn canonicalizes_streamable_http_alias() {
    let spec = json!({ "type": "streamable-http", "url": "https://x/mcp" });
    let canonical = canonicalize_spec(&spec, "test").expect("alias");
    assert_eq!(canonical.get("type").and_then(Value::as_str), Some("http"));
}

#[test]
fn codex_roundtrip_preserves_http_headers() {
    let spec = json!({
        "type": "http",
        "url": "https://x/mcp",
        "headers": { "Authorization": "Bearer t" }
    });
    let entry = canonical_to_codex_entry(&spec).expect("to codex");
    let back = codex_entry_to_canonical("ex", &entry).expect("from codex");
    assert_eq!(back.get("type").and_then(Value::as_str), Some("http"));
    assert_eq!(
        back.pointer("/headers/Authorization")
            .and_then(Value::as_str),
        Some("Bearer t")
    );
}

#[test]
fn codex_native_schema_infers_remote_and_omits_type_while_preserving_cwd() {
    let remote = toml::Value::Table(toml::Table::from_iter([(
        "url".to_string(),
        toml::Value::String("https://x/mcp".to_string()),
    )]));
    let canonical = codex_entry_to_canonical("remote", &remote).expect("native remote");
    assert_eq!(canonical["type"], "http");

    let entry = canonical_to_codex_entry(&json!({
        "type": "stdio",
        "command": "node",
        "cwd": "/workspace"
    }))
    .expect("native stdio");
    let table = entry.as_table().unwrap();
    assert!(!table.contains_key("type"));
    assert_eq!(
        table.get("cwd").and_then(toml::Value::as_str),
        Some("/workspace")
    );
}

#[test]
fn codex_strict_schema_keeps_only_type_valid_passthrough_fields() {
    let entry = canonical_to_codex_entry(&json!({
        "type": "stdio",
        "command": "node",
        "enabled": true,
        "required": false,
        "autoApprove": ["read"],
        "transport": "stdio",
        "name": "foreign",
        "startup_timeout_sec": 5,
        "unknown": { "nested": true }
    }))
    .unwrap();
    let table = entry.as_table().unwrap();

    assert_eq!(
        table.get("enabled").and_then(toml::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        table.get("required").and_then(toml::Value::as_bool),
        Some(false)
    );
    assert_eq!(table.len(), 3);

    let wrong_types = canonical_to_codex_entry(&json!({
        "type": "stdio",
        "command": "node",
        "enabled": "false",
        "required": 1
    }))
    .unwrap();
    assert_eq!(wrong_types.as_table().unwrap().len(), 1);
}

#[tokio::test]
async fn codex_legacy_mcp_servers_are_visible_migrated_and_removed() {
    let root = tempfile::tempdir().unwrap();
    let codex_home = root.path().join("codex");
    std::fs::create_dir_all(&codex_home).unwrap();
    std::fs::write(
        codex_home.join("config.toml"),
        "[mcp.servers.legacy]\ncommand = \"old\"\n[mcp.servers.remove_me]\ncommand = \"gone\"\n",
    )
    .unwrap();
    let environment = HashMap::from([("CODEX_HOME".to_string(), codex_home.display().to_string())]);

    with_saved_agent_environment(environment, async {
        let scanned = read_codex_servers().unwrap();
        assert_eq!(scanned["legacy"]["command"], "old");

        upsert_codex_server("legacy", &json!({ "type": "stdio", "command": "new" })).unwrap();
        let root = read_codex_root_toml().unwrap();
        assert_eq!(
            root.get("mcp_servers")
                .and_then(|value| value.get("legacy"))
                .and_then(|value| value.get("command"))
                .and_then(toml::Value::as_str),
            Some("new")
        );
        assert!(
            root.get("mcp")
                .and_then(|value| value.get("servers"))
                .and_then(|value| value.get("legacy"))
                .is_none()
        );

        assert!(remove_codex_server("remove_me").unwrap());
        assert!(!read_codex_servers().unwrap().contains_key("remove_me"));
    })
    .await;
}

#[test]
fn cline_http_writer_uses_streamable_http_native_type() {
    let entry = canonical_to_cline_entry(&json!({
        "type": "http",
        "url": "https://x/mcp"
    }))
    .expect("Cline native entry");
    assert_eq!(entry["type"], "streamableHttp");
}

#[test]
fn hermes_roundtrip_marks_sse_transport() {
    let spec = json!({ "type": "sse", "url": "https://x/sse" });
    let entry = canonical_to_hermes_entry(&spec).expect("to hermes");
    let yaml = serde_yaml::to_string(&entry).expect("yaml");
    assert!(yaml.contains("transport: sse"), "yaml: {yaml}");
}

#[test]
fn append_query_param_encodes_and_picks_separator() {
    assert_eq!(
        append_query_param("https://x/mcp", "a b", "c&d"),
        "https://x/mcp?a%20b=c%26d"
    );
    assert_eq!(
        append_query_param("https://x/mcp?z=1", "a", "b"),
        "https://x/mcp?z=1&a=b"
    );
}

#[test]
fn opencode_local_command_array_roundtrips() {
    let spec = json!({ "type": "stdio", "command": "npx", "args": ["-y", "pkg"] });
    let oc = canonical_to_opencode_spec(&spec).expect("to opencode");
    assert_eq!(oc.get("type").and_then(Value::as_str), Some("local"));
    let back = canonicalize_opencode_spec(&oc, "test").expect("from opencode");
    assert_eq!(back.get("command").and_then(Value::as_str), Some("npx"));
    assert_eq!(back.pointer("/args/1").and_then(Value::as_str), Some("pkg"));
}

#[test]
fn global_targets_match_codeg_native_mcp_matrix() {
    let targets = ALL_APPS
        .into_iter()
        .map(|app| serde_json::to_value(app).expect("serialize app"))
        .collect::<Vec<_>>();
    assert_eq!(targets.len(), 21);
    for expected in [
        "claude_code",
        "codex",
        "antigravity",
        "openclaw",
        "opencode",
        "cline",
        "hermes",
        "codebuddy",
        "kimi_code",
        "pi",
        "grok",
        "cursor",
        "deepseek_harness",
        "qoder",
        "kiro",
        "auggie",
        "trae",
        "command_code",
        "zcode",
        "omp",
        "muse_code",
    ] {
        assert!(targets.contains(&Value::String(expected.to_string())));
    }
    assert_eq!(ASSIGNABLE_APPS.len(), 19);
    assert!(!ASSIGNABLE_APPS.contains(&McpAppType::OpenClaw));
    assert!(!ASSIGNABLE_APPS.contains(&McpAppType::Pi));
}

#[test]
fn muse_code_settings_json_roundtrips_migrates_legacy_and_rejects_sse() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{"model":{"name":"muse-1"},"mcp_servers":{"legacy":{"transport":"stdio","command":"node","args":["srv.js"]}}}"#,
    )
    .unwrap();

    upsert_muse_server_at(
        &path,
        "remote",
        &json!({"type": "http", "url": "https://example.com/mcp", "headers": {"Authorization": "Bearer tok"}}),
    )
    .unwrap();

    let raw = read_json_file(&path).unwrap();
    assert_eq!(raw["schema_version"], 1);
    assert_eq!(raw["model"]["name"], "muse-1");
    assert!(raw.get("mcp_servers").is_none());
    assert_eq!(raw["mcpServers"]["remote"]["transport"], "streamableHttp");
    assert_eq!(raw["mcpServers"]["legacy"]["command"], "node");

    let servers = read_muse_servers_at(&path).unwrap();
    assert_eq!(servers["remote"]["type"], "http");
    assert_eq!(servers["remote"]["url"], "https://example.com/mcp");
    assert_eq!(servers["legacy"]["type"], "stdio");

    let err = upsert_muse_server_at(
        &path,
        "bad-sse",
        &json!({"type": "sse", "url": "https://example.com/sse"}),
    )
    .unwrap_err();
    assert!(err.to_string().contains("stdio and http"));

    assert!(remove_muse_server_at(&path, "remote").unwrap());
    let after_remove = read_muse_servers_at(&path).unwrap();
    assert!(!after_remove.contains_key("remote"));
    assert!(after_remove.contains_key("legacy"));
}

#[test]
fn omp_assignment_writes_omp_mcp_json_not_pi() {
    let home = Path::new("/tmp/dimo-home");
    let pi = home.join(".pi").join("agent");
    let env = BTreeMap::from([(
        "PI_CODING_AGENT_DIR".to_string(),
        pi.to_string_lossy().into_owned(),
    )]);
    assert_eq!(
        omp_mcp_json_path_in(home, &env),
        home.join(".omp").join("agent").join("mcp.json")
    );

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("mcp.json");
    std::fs::write(
        &path,
        "{\"$schema\":\"keep\",\"disabledServers\":[\"old\"]}\n",
    )
    .unwrap();
    upsert_omp_server_at(
        &path,
        "local",
        &json!({"type": "stdio", "command": "npx", "args": ["-y", "pkg"]}),
    )
    .unwrap();
    let servers = read_omp_servers_at(&path).unwrap();
    assert_eq!(servers["local"]["command"], "npx");
    assert!(remove_json_mcp_server_at(&path, "local").unwrap());
    let root = read_json_file(&path).unwrap();
    assert_eq!(root["$schema"], "keep");
    assert!(
        root.get("mcpServers")
            .and_then(|servers| servers.get("local"))
            .is_none()
    );
}

#[test]
fn global_state_is_derived_from_native_targets() {
    let stdio = json!({ "type": "stdio", "command": "server" });
    let all = ASSIGNABLE_APPS.into_iter().collect();
    assert!(targets_are_global(&stdio, &all));

    let mut missing = all;
    missing.remove(&McpAppType::ClaudeCode);
    assert!(!targets_are_global(&stdio, &missing));

    let sse = json!({ "type": "sse", "url": "https://example.com/sse" });
    let hostable_sse = ASSIGNABLE_APPS
        .into_iter()
        .filter(|app| app_can_host_spec(*app, &sse))
        .collect();
    assert!(targets_are_global(&sse, &hostable_sse));
}

#[test]
fn kimi_code_roundtrip_keeps_remote_transport() {
    for typ in ["http", "sse"] {
        let spec = json!({ "type": typ, "url": "https://x/mcp" });
        let entry = canonical_to_kimi_code_entry(&spec).expect("to Kimi");
        assert_eq!(entry.get("transport").and_then(Value::as_str), Some(typ));
        let back = kimi_code_entry_to_canonical(&entry, "example").expect("from Kimi");
        assert_eq!(back.get("type").and_then(Value::as_str), Some(typ));
    }
}

#[test]
fn cursor_writer_emits_only_cursor_supported_fields() {
    let spec = json!({
        "type": "sse",
        "url": "https://x/sse",
        "headers": { "Authorization": "Bearer t" },
        "enabled": true,
        "transport": "sse"
    });
    let entry = canonical_to_cursor_entry(&spec).expect("to Cursor");
    assert_eq!(
        entry.get("url").and_then(Value::as_str),
        Some("https://x/sse")
    );
    assert!(entry.get("type").is_none());
    assert!(entry.get("transport").is_none());
    assert!(entry.get("enabled").is_none());
}

#[test]
fn kimi_and_cursor_file_writers_preserve_unrelated_json() {
    let temp = tempfile::tempdir().expect("tempdir");
    let kimi = temp.path().join("kimi.json");
    let cursor = temp.path().join("cursor.json");
    fs::write(&kimi, r#"{"other":{"keep":true}}"#).expect("seed Kimi");
    fs::write(&cursor, r#"{"version":1}"#).expect("seed Cursor");

    upsert_kimi_code_server_at(
        &kimi,
        "remote",
        &json!({ "type": "sse", "url": "https://x/sse" }),
    )
    .expect("write Kimi");
    upsert_cursor_server_at(
        &cursor,
        "local",
        &json!({ "type": "stdio", "command": "npx", "args": ["-y", "pkg"] }),
    )
    .expect("write Cursor");

    let kimi_root = read_json_file(&kimi).expect("read Kimi");
    let cursor_root = read_json_file(&cursor).expect("read Cursor");
    assert_eq!(kimi_root.pointer("/other/keep"), Some(&Value::Bool(true)));
    assert_eq!(cursor_root.get("version"), Some(&json!(1)));
    assert_eq!(
        read_kimi_code_servers_at(&kimi)
            .expect("scan Kimi")
            .get("remote")
            .and_then(|spec| spec.get("type"))
            .and_then(Value::as_str),
        Some("sse")
    );
    assert_eq!(
        read_cursor_servers_at(&cursor)
            .expect("scan Cursor")
            .get("local")
            .and_then(|spec| spec.get("command"))
            .and_then(Value::as_str),
        Some("npx")
    );
}

#[test]
fn grok_file_writer_roundtrips_and_preserves_other_sections() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("config.toml");
    fs::write(&path, "[ui]\ntheme = \"dark\"\n").expect("seed Grok");
    upsert_grok_server_at(
        &path,
        "remote",
        &json!({
            "type": "sse",
            "url": "https://x/sse",
            "headers": { "Authorization": "Bearer t" }
        }),
    )
    .expect("write Grok");

    let servers = read_grok_servers_at(&path).expect("scan Grok");
    let remote = servers.get("remote").expect("remote");
    assert_eq!(remote.get("type").and_then(Value::as_str), Some("sse"));
    assert_eq!(
        remote
            .pointer("/headers/Authorization")
            .and_then(Value::as_str),
        Some("Bearer t")
    );
    assert!(
        fs::read_to_string(&path)
            .expect("read Grok")
            .contains("theme = \"dark\"")
    );
    assert!(remove_grok_server_at(&path, "remote").expect("remove Grok"));
    assert!(read_grok_servers_at(&path).expect("rescan Grok").is_empty());
    assert!(
        fs::read_to_string(&path)
            .expect("read preserved Grok")
            .contains("theme = \"dark\"")
    );
}

#[test]
fn grok_http_writes_streamable_http_type_and_headers() {
    let entry = canonical_to_grok_entry(&json!({
        "type": "http",
        "url": "http://127.0.0.1:9/mcp",
        "headers": { "Authorization": "Bearer oct_test" }
    }))
    .expect("grok http");
    let table = entry.as_table().expect("table");
    assert_eq!(
        table.get("type").and_then(toml::Value::as_str),
        Some("http")
    );
    assert_eq!(
        table.get("url").and_then(toml::Value::as_str),
        Some("http://127.0.0.1:9/mcp")
    );
    assert_eq!(
        table
            .get("headers")
            .and_then(toml::Value::as_table)
            .and_then(|headers| headers.get("Authorization"))
            .and_then(toml::Value::as_str),
        Some("Bearer oct_test")
    );
}

#[test]
fn grok_stdio_drops_package_advertisement_fields() {
    let entry = canonical_to_grok_entry(&json!({
        "type": "stdio",
        "command": "node",
        "args": ["runtime/mcp-server.mjs"],
        "cwd": "/plugins/browser",
        "name": "dimo-browser",
        "transport": "stdio",
        "tools": [{ "name": "browser_list_tabs", "group": "browser" }]
    }))
    .expect("grok entry");
    let table = entry.as_table().expect("table");
    assert_eq!(
        table.get("command").and_then(toml::Value::as_str),
        Some("node")
    );
    assert_eq!(
        table.get("cwd").and_then(toml::Value::as_str),
        Some("/plugins/browser")
    );
    assert!(table.get("tools").is_none());
    assert!(table.get("name").is_none());
    assert!(table.get("transport").is_none());
}

#[test]
fn grok_stdio_keeps_host_family_startup_timeout() {
    let entry = canonical_to_grok_entry(&json!({
        "type": "stdio",
        "command": "/opt/dimo-mcp",
        "args": ["--product", "delegation"],
        "startup_timeout_sec": 5
    }))
    .expect("grok entry");
    assert_eq!(
        entry
            .as_table()
            .and_then(|table| table.get("startup_timeout_sec"))
            .and_then(toml::Value::as_integer),
        Some(5)
    );
}

#[test]
fn grok_stdio_companion_forward_writes_command_and_args() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("config.toml");
    fs::write(&path, "[ui]\ntheme = \"dark\"\n").expect("seed Grok");
    upsert_grok_server_at(
        &path,
        "dimo-delegation-mcp",
        &json!({
            "type": "stdio",
            "command": "/opt/dimo-mcp",
            "args": ["--token", "abc", "--features", "delegation"]
        }),
    )
    .expect("write companion");
    let text = fs::read_to_string(&path).expect("read Grok");
    assert!(text.contains("dimo-delegation-mcp"));
    assert!(text.contains("/opt/dimo-mcp"));
    assert!(text.contains("delegation"));
    assert!(text.contains("theme = \"dark\""));
    assert!(remove_grok_server_at(&path, "dimo-delegation-mcp").expect("remove companion"));
    assert!(read_grok_servers_at(&path).expect("rescan Grok").is_empty());
}

#[test]
fn grok_product_mcp_startup_timeout_is_capped_without_dropping_other_fields() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("config.toml");
    fs::write(
        &path,
        r#"[ui]
theme = "dark"

[mcp_servers.dimo-delegation-mcp]
command = "/opt/dimo-mcp"
args = ["--server-url", "http://127.0.0.1:9"]

[mcp_servers.other]
command = "other"
"#,
    )
    .expect("seed Grok");

    assert!(patch_grok_product_mcp_startup_timeout_at(&path).expect("patch"));
    assert!(!patch_grok_product_mcp_startup_timeout_at(&path).expect("idempotent"));

    let text = fs::read_to_string(&path).expect("read Grok");
    assert!(text.contains("theme = \"dark\""));
    assert!(text.contains("http://127.0.0.1:9"));
    let root = read_grok_root_toml_at(&path).expect("parse");
    let servers = root
        .get("mcp_servers")
        .and_then(toml::Value::as_table)
        .expect("servers");
    assert_eq!(
        servers
            .get("dimo-delegation-mcp")
            .and_then(toml::Value::as_table)
            .and_then(|entry| entry.get("startup_timeout_sec"))
            .and_then(toml::Value::as_integer),
        Some(GROK_PRODUCT_MCP_STARTUP_TIMEOUT_SEC)
    );
    assert!(
        servers
            .get("other")
            .and_then(toml::Value::as_table)
            .and_then(|entry| entry.get("startup_timeout_sec"))
            .is_none()
    );
}

#[test]
fn codex_rejects_sse_without_blocking_other_targets() {
    let sse = json!({ "type": "sse", "url": "https://x/sse" });
    let http = json!({ "type": "http", "url": "https://x/mcp" });
    let stdio = json!({ "type": "stdio", "command": "npx" });
    assert!(canonical_to_codex_entry(&sse).is_err());
    assert!(!app_can_host_spec(McpAppType::Codex, &sse));
    assert!(!app_can_host_spec(McpAppType::DeepseekHarness, &sse));
    assert!(!app_can_host_spec(McpAppType::Kiro, &sse));
    assert!(!app_can_host_spec(McpAppType::Trae, &sse));
    assert!(!app_can_host_spec(McpAppType::CommandCode, &sse));
    assert!(!app_can_host_spec(McpAppType::ZCode, &sse));
    assert!(!app_can_host_spec(McpAppType::ZCode, &http));
    assert!(app_can_host_spec(McpAppType::ZCode, &stdio));
    assert!(app_can_host_spec(McpAppType::KimiCode, &sse));
    assert!(app_can_host_spec(McpAppType::Qoder, &sse));
    assert!(app_can_host_spec(McpAppType::Auggie, &sse));
}

#[test]
fn kiro_auggie_trae_command_code_deepseek_zcode_roundtrip() {
    let temp = tempfile::tempdir().expect("tempdir");
    let kiro_path = temp.path().join("kiro_mcp.json");
    let auggie_path = temp.path().join("auggie_settings.json");
    let trae_path = temp.path().join("traecli.toml");
    let cc_path = temp.path().join("commandcode_mcp.json");
    let dsh_path = temp.path().join("dsh_mcp.json");
    let zcode_path = temp.path().join("zcode_mcp.json");

    let stdio_spec = json!({
        "type": "stdio",
        "command": "npx",
        "args": ["-y", "ctx7-mcp"],
        "env": { "API_KEY": "secret" },
        "disabled": false,
        "autoApprove": ["search"]
    });

    upsert_kiro_server_at(&kiro_path, "ctx7", &stdio_spec).expect("upsert kiro");
    let kiro_servers = read_kiro_servers_at(&kiro_path).expect("read kiro");
    assert_eq!(kiro_servers["ctx7"]["command"], "npx");
    assert_eq!(kiro_servers["ctx7"]["autoApprove"], json!(["search"]));
    let raw_kiro = read_json_file(&kiro_path).expect("raw kiro");
    assert!(raw_kiro.pointer("/mcpServers/ctx7/type").is_none());
    assert!(remove_kiro_server_at(&kiro_path, "ctx7").expect("remove kiro"));

    upsert_auggie_server_at(&auggie_path, "ctx7", &stdio_spec).expect("upsert auggie");
    assert_eq!(
        read_auggie_servers_at(&auggie_path).expect("read auggie")["ctx7"]["command"],
        "npx"
    );

    upsert_trae_server_at(&trae_path, "ctx7", &stdio_spec).expect("upsert trae");
    assert_eq!(
        read_trae_servers_at(&trae_path).expect("read trae")["ctx7"]["command"],
        "npx"
    );

    upsert_command_code_server_at(&cc_path, "ctx7", &stdio_spec).expect("upsert command_code");
    let raw_cc = read_json_file(&cc_path).expect("raw command_code");
    assert_eq!(
        raw_cc.pointer("/mcpServers/ctx7/transport"),
        Some(&json!("stdio"))
    );
    assert_eq!(
        read_command_code_servers_at(&cc_path).expect("read command_code")["ctx7"]["command"],
        "npx"
    );

    upsert_deepseek_server_at(&dsh_path, "ctx7", &stdio_spec).expect("upsert dsh");
    assert_eq!(
        read_deepseek_servers_at(&dsh_path).expect("read dsh")["ctx7"]["command"],
        "npx"
    );

    upsert_zcode_server_at(&zcode_path, "ctx7", &stdio_spec).expect("upsert zcode");
    assert_eq!(
        read_zcode_servers_at(&zcode_path).expect("read zcode")["ctx7"]["command"],
        "npx"
    );
}

#[test]
fn qoder_settings_json_round_trips_and_preserves_foreign_keys() {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = temp.path().join("settings.json");
    fs::write(
        &path,
        serde_json::to_string_pretty(&json!({
            "securityScan": true,
            "security": { "auth": { "selectedType": "qoder-browser" } },
            "model": { "name": "qmodel_38max" },
            "mcpServers": {
                "existing": { "command": "uvx", "args": ["mcp-existing"] }
            }
        }))
        .expect("seed json"),
    )
    .expect("seed settings.json");

    upsert_qoder_server_at(
        &path,
        "ctx7",
        &json!({
            "command": "npx",
            "args": ["-y", "ctx7-mcp"],
        }),
    )
    .expect("upsert");
    let servers = read_qoder_servers_at(&path).expect("read back");
    assert!(servers.contains_key("existing"));
    assert!(servers.contains_key("ctx7"));
    let root: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("re-read")).expect("parse");
    assert_eq!(
        root.pointer("/security/auth/selectedType"),
        Some(&json!("qoder-browser"))
    );
    assert_eq!(root.pointer("/model/name"), Some(&json!("qmodel_38max")));
    assert!(remove_json_mcp_server_at(&path, "ctx7").expect("remove"));
    assert!(
        !read_qoder_servers_at(&path)
            .expect("after remove")
            .contains_key("ctx7")
    );
    let after: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("re-read")).expect("parse");
    assert_eq!(after.pointer("/model/name"), Some(&json!("qmodel_38max")));
}

#[tokio::test]
async fn marketplace_catalog_includes_official_and_smithery() {
    let providers = list_marketplaces().await.expect("providers");
    let ids = providers
        .iter()
        .map(|provider| provider.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        vec![
            MARKETPLACE_OFFICIAL,
            MARKETPLACE_SMITHERY,
            MARKETPLACE_CONNECTOR_CATALOG,
            MARKETPLACE_OPEN_CONNECTOR,
        ]
    );
}

#[tokio::test]
async fn connector_catalog_has_over_1700_entries_across_all_8_categories() {
    assert!(
        catalog::catalog_total_count() >= 1700,
        "expected >= 1700 connectors, got {}",
        catalog::catalog_total_count()
    );

    let all_items =
        search_marketplace_with_category(MARKETPLACE_OFFICIAL.to_string(), None, None, Some(100))
            .await
            .expect("full catalog on initial empty query");
    assert_eq!(all_items.len(), catalog::catalog_total_count());

    for expected_cat in catalog::CONNECTOR_CATEGORIES {
        let filtered = search_marketplace_with_category(
            MARKETPLACE_CONNECTOR_CATALOG.to_string(),
            None,
            Some(expected_cat.to_string()),
            Some(500),
        )
        .await
        .expect("category search");
        assert!(
            !filtered.is_empty(),
            "category '{expected_cat}' must have connectors"
        );
        assert!(
            filtered
                .iter()
                .all(|item| item.category.as_deref() == Some(expected_cat))
        );
    }

    // Verify featured items from the reference UI exist with expected status/category
    let composio = all_items
        .iter()
        .find(|item| item.server_id == "composio")
        .expect("composio in catalog");
    assert_eq!(composio.status.as_deref(), Some("available"));
    assert_eq!(composio.category.as_deref(), Some("developer_tools"));

    let aiwyn = all_items
        .iter()
        .find(|item| item.server_id == "aiwyn-tax-mcp")
        .expect("aiwyn-tax-mcp in catalog");
    assert_eq!(aiwyn.status.as_deref(), Some("available"));

    let context7 = all_items
        .iter()
        .find(|item| item.server_id == "context7")
        .expect("context7 in catalog");
    assert_eq!(context7.category.as_deref(), Some("developer_tools"));
}

#[tokio::test]
async fn connector_catalog_detail_and_status_sync_with_installed_servers() {
    let installed = BTreeSet::from(["supabase-mcp".to_string()]);
    let results = catalog::search_builtin_catalog("supabase", Some("开发者工具"), 50, &installed);
    let supa = results
        .iter()
        .find(|item| item.server_id == "supabase")
        .expect("supabase");
    assert_eq!(supa.status.as_deref(), Some("connected"));
    assert_eq!(supa.category.as_deref(), Some("developer_tools"));

    let detail = catalog::get_snapshot_server_detail("supabase-mcp", &installed).expect("detail");
    assert_eq!(detail.status.as_deref(), Some("connected"));
    assert_eq!(detail.category.as_deref(), Some("developer_tools"));
    assert!(!detail.install_options.is_empty());

    // Resolve install spec with required API key parameter
    let err = catalog::resolve_snapshot_install_spec("supabase-mcp", &None, &Map::new());
    assert!(err.is_err(), "missing required API key should error");

    let values = Map::from_iter([(
        "SUPABASE_ACCESS_TOKEN".to_string(),
        Value::String("sbp_test_token".to_string()),
    )]);
    let spec = catalog::resolve_snapshot_install_spec("supabase-mcp", &None, &values)
        .expect("resolved spec");
    assert_eq!(spec.get("type").and_then(Value::as_str), Some("stdio"));
    assert_eq!(
        spec.pointer("/env/SUPABASE_ACCESS_TOKEN")
            .and_then(Value::as_str),
        Some("sbp_test_token")
    );
}

#[test]
fn official_registry_package_resolves_parameters_and_version() {
    let response: OfficialServerResponse = serde_json::from_value(json!({
        "server": {
            "name": "io.example/server",
            "title": "Example",
            "version": "1.2.3",
            "packages": [{
                "registryType": "npm",
                "identifier": "example-mcp",
                "version": "1.2.3",
                "runtimeArguments": [{
                    "type": "named",
                    "name": "--mode",
                    "default": "safe"
                }],
                "packageArguments": [{
                    "name": "workspace",
                    "isRequired": true,
                    "valueHint": "/project"
                }],
                "environmentVariables": [{
                    "name": "API_KEY",
                        "description": "API key",
                        "isRequired": true,
                        "isSecret": true
                }],
                "transport": { "type": "stdio" }
            }]
        },
        "_meta": {
            "io.modelcontextprotocol.registry/official": { "status": "active" }
        }
    }))
    .expect("official response");
    let item = official_entry_to_item(&response);
    assert!(item.verified);
    assert_eq!(item.protocols, vec!["stdio"]);
    let options = build_official_install_options(&response.server).expect("options");
    let option = &options[0];
    assert!(
        option
            .parameters
            .iter()
            .any(|field| field.key == "env.API_KEY" && field.secret && field.required)
    );
    let values = Map::from_iter([
        (
            "package_arguments.0".to_string(),
            Value::String("/repo".to_string()),
        ),
        (
            "env.API_KEY".to_string(),
            Value::String("secret".to_string()),
        ),
    ]);
    let spec = resolve_official_install_spec(&response.server, &Some(option.id.clone()), &values)
        .expect("resolved package");
    assert_eq!(spec.get("command").and_then(Value::as_str), Some("npx"));
    assert_eq!(
        spec.get("args")
            .and_then(Value::as_array)
            .expect("args")
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>(),
        vec!["-y", "--mode", "safe", "example-mcp@1.2.3", "/repo"]
    );
    assert_eq!(
        spec.pointer("/env/API_KEY").and_then(Value::as_str),
        Some("secret")
    );
}

#[test]
fn official_remote_substitutes_variables_and_requires_headers() {
    let transport: OfficialTransport = serde_json::from_value(json!({
        "type": "streamable-http",
        "url": "https://example.com/{tenant}/mcp",
        "variables": [{ "name": "tenant", "isRequired": true }],
        "headers": {
            "Authorization": {
                "isRequired": true,
                "isSecret": true,
                "valueHint": "Bearer ..."
            }
        }
    }))
    .expect("transport");
    assert!(resolve_official_remote(&transport, &Map::new(), true).is_err());
    let values = Map::from_iter([
        (
            "variables.tenant".to_string(),
            Value::String("acme team".to_string()),
        ),
        (
            "headers.Authorization".to_string(),
            Value::String("Bearer token".to_string()),
        ),
    ]);
    let spec = resolve_official_remote(&transport, &values, true).expect("remote");
    assert_eq!(
        spec.get("url").and_then(Value::as_str),
        Some("https://example.com/acme%20team/mcp")
    );
    assert_eq!(
        spec.pointer("/headers/Authorization")
            .and_then(Value::as_str),
        Some("Bearer token")
    );
}

#[test]
fn official_registry_handles_optional_secrets_scoped_npm_and_dual_transports() {
    let response: OfficialServerResponse = serde_json::from_value(json!({
        "server": {
            "name": "ai.keenable/web-search",
            "title": "Keenable Web Search",
            "description": "Live web search and clean-markdown page fetch over the Keenable web index.",
            "version": "0.4.0",
            "websiteUrl": "https://docs.keenable.ai/mcp-server",
            "packages": [{
                "registryType": "npm",
                "identifier": "@keenable/mcp",
                "version": "0.1.4",
                "transport": { "type": "stdio" },
                "environmentVariables": [{
                    "name": "KEENABLE_API_KEY",
                    "description": "Optional Keenable API key. Keyless by default.",
                    "isSecret": true
                }]
            }],
            "remotes": [{
                "type": "streamable-http",
                "url": "https://api.keenable.ai/mcp-public?keenable_title=mcp-registry",
                "headers": [{
                    "name": "X-API-Key",
                    "description": "Optional Keenable API key.",
                    "isSecret": true
                }]
            }]
        },
        "_meta": {
            "io.modelcontextprotocol.registry/official": { "status": "active" }
        }
    }))
    .expect("keenable official response");

    let item = official_entry_to_item(&response);
    assert_eq!(item.server_id, "ai.keenable/web-search");
    assert_eq!(item.namespace.as_deref(), Some("ai.keenable"));
    assert!(item.verified);
    assert!(item.remote);
    assert_eq!(item.protocols, vec!["http", "stdio"]);
    assert_eq!(
        item.default_spec
            .as_ref()
            .and_then(|spec| spec.get("command"))
            .and_then(Value::as_str),
        Some("npx")
    );

    let options = build_official_install_options(&response.server).expect("install options");
    assert_eq!(options.len(), 2);
    assert_eq!(options[0].label, "stdio (npx)");
    assert_eq!(options[1].label, "http (remote)");

    // Optional inputs omitting `isRequired` must not block keyless installation.
    assert!(
        options[0]
            .parameters
            .iter()
            .any(|p| p.key == "env.KEENABLE_API_KEY" && p.secret && !p.required)
    );
    assert!(
        options[1]
            .parameters
            .iter()
            .any(|p| p.key == "headers.X-API-Key" && p.secret && !p.required)
    );

    let stdio_keyless =
        resolve_official_install_spec(&response.server, &Some(options[0].id.clone()), &Map::new())
            .expect("keyless stdio install");
    assert_eq!(
        stdio_keyless.get("command").and_then(Value::as_str),
        Some("npx")
    );
    assert_eq!(
        stdio_keyless
            .get("args")
            .and_then(Value::as_array)
            .expect("args")
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>(),
        vec!["-y", "@keenable/mcp@0.1.4"]
    );

    let http_keyless =
        resolve_official_install_spec(&response.server, &Some(options[1].id.clone()), &Map::new())
            .expect("keyless http install");
    assert_eq!(
        http_keyless.get("type").and_then(Value::as_str),
        Some("http")
    );
    assert_eq!(
        http_keyless.get("url").and_then(Value::as_str),
        Some("https://api.keenable.ai/mcp-public?keenable_title=mcp-registry")
    );

    let with_key = Map::from_iter([(
        "headers.X-API-Key".to_string(),
        Value::String("kn_live_123".to_string()),
    )]);
    let http_with_key =
        resolve_official_install_spec(&response.server, &Some(options[1].id.clone()), &with_key)
            .expect("http install with optional api key");
    assert_eq!(
        http_with_key
            .pointer("/headers/X-API-Key")
            .and_then(Value::as_str),
        Some("kn_live_123")
    );
}

#[test]
fn official_search_merge_preserves_live_results_deduplicates_and_guards_snapshot_ids() {
    let make_item = |server_id: &str, category: &str| McpMarketplaceItem {
        provider_id: MARKETPLACE_OFFICIAL.to_string(),
        server_id: server_id.to_string(),
        name: server_id.to_string(),
        description: "desc".to_string(),
        homepage: None,
        remote: true,
        verified: true,
        icon_url: None,
        latest_version: None,
        protocols: vec!["http".to_string()],
        owner: None,
        namespace: None,
        downloads: None,
        score: None,
        is_deployed: None,
        category: Some(category.to_string()),
        kind: Some("mcp".to_string()),
        status: None,
        default_spec: None,
    };

    let online = vec![
        make_item("ai.keenable/web-search", "model_context_protocol"),
        make_item("io.example/duplicate", "developer_tools"),
    ];
    let snapshot = vec![
        make_item("IO.EXAMPLE/DUPLICATE", "developer_tools"),
        make_item("snapshot-1", "developer_tools"),
        make_item("snapshot-2", "developer_tools"),
    ];
    let installed = BTreeSet::from(["ai.keenable/web-search".to_string()]);

    // Even with max_items == 3 (same as snapshot.len()), live results are kept first and deduped.
    let merged =
        merge_official_search_results(online.clone(), snapshot.clone(), None, 3, &installed);
    let ids = merged
        .iter()
        .map(|item| item.server_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        vec![
            "ai.keenable/web-search",
            "io.example/duplicate",
            "snapshot-1"
        ]
    );
    assert_eq!(merged[0].status.as_deref(), Some("connected"));
    assert_eq!(merged[1].status.as_deref(), Some("available"));

    // Category filter applies to online items as well.
    let mcp_only = merge_official_search_results(
        online,
        vec![],
        Some("model_context_protocol"),
        10,
        &installed,
    );
    assert_eq!(mcp_only.len(), 1);
    assert_eq!(mcp_only[0].server_id, "ai.keenable/web-search");

    // Reverse-DNS IDs must only match exact snapshot server_ids, never short fuzzy slugs.
    assert!(snapshot_matches_official_server_id("github", "github"));
    assert!(snapshot_matches_official_server_id(
        "ac.inference.sh/mcp",
        "AC.INFERENCE.SH/MCP"
    ));
    assert!(!snapshot_matches_official_server_id(
        "github",
        "io.custom/github"
    ));
}

#[test]
fn parses_mcp_tools_list_from_jsonrpc_and_sse_payloads() {
    let jsonrpc = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"search_code","description":"Search"},{"name":"get_issue"},{"name":"search_code"}]}}"#;
    assert_eq!(
        parse_jsonrpc_or_sse_tools(jsonrpc),
        vec!["search_code".to_string(), "get_issue".to_string()]
    );

    let sse = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":\"2024-11-05\"}}\n\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"execute_javascript\"},{\"name\":\"reset_repl\"}]}}\n";
    assert_eq!(
        parse_jsonrpc_or_sse_tools(sse),
        vec!["execute_javascript".to_string(), "reset_repl".to_string()]
    );
}

#[tokio::test]
async fn discovers_mcp_tools_from_spec_cached_brain_schema_and_builtin_fallbacks() {
    let spec_declared = json!({
        "type": "stdio",
        "command": "node",
        "tools": [
            { "name": "alpha_tool" },
            "beta_tool",
            { "name": "alpha_tool" }
        ]
    });
    assert_eq!(
        extract_declared_tools_from_spec(&spec_declared),
        vec!["alpha_tool".to_string(), "beta_tool".to_string()]
    );

    let temp = tempfile::tempdir().expect("tempdir");
    let schema_dir = temp
        .path()
        .join("antigravity-acp")
        .join("brain")
        .join("conv-1")
        .join("mcp")
        .join("rea");
    fs::create_dir_all(&schema_dir).expect("create schema dir");
    fs::write(schema_dir.join("binary_overview.json"), "{}").expect("write tool 1");
    fs::write(schema_dir.join("analyze_function.json"), "{}").expect("write tool 2");
    fs::write(schema_dir.join("instructions.md"), "# docs").expect("write md");

    let rea_tools = scan_cached_agent_mcp_schemas_in(temp.path(), "rea");
    assert_eq!(
        rea_tools,
        vec![
            "analyze_function".to_string(),
            "binary_overview".to_string()
        ]
    );

    let gh_fallback = builtin_fallback_mcp_tools(
        "com.github/github-mcp-server",
        &json!({ "type": "http", "url": "https://api.githubcopilot.com/mcp/" }),
    );
    assert!(gh_fallback.contains(&"create_pull_request".to_string()));
    assert!(gh_fallback.contains(&"search_code".to_string()));

    let repl_fallback = builtin_fallback_mcp_tools(
        "node_repl",
        &json!({
            "type": "stdio",
            "command": "node",
            "args": ["C:/Users/demo/.claude/mcp-Auto-install/node-repl/node_repl.js"]
        }),
    );
    assert_eq!(
        repl_fallback,
        vec![
            "execute_javascript".to_string(),
            "reset_repl".to_string(),
            "list_globals".to_string()
        ]
    );
}

#[tokio::test]
async fn best_effort_uninstall_removes_legacy_vibex_servers_despite_unrelated_bad_config() {
    let root = tempfile::tempdir().expect("tempdir");
    let codex_home = root.path().join("codex");
    let gemini_home = root.path().join("gemini");
    let cline_dir = root.path().join("cline");
    fs::create_dir_all(&codex_home).unwrap();
    fs::create_dir_all(gemini_home.join("config")).unwrap();
    fs::create_dir_all(cline_dir.join("settings")).unwrap();

    fs::write(
        codex_home.join("config.toml"),
        r#"
[mcp_servers.Dimo-superagent-mcp]
command = "C:\\Users\\demo\\AppData\\Local\\Dimo\\dimo-mcp.exe"

[mcp_servers.vibex-delegation-mcp]
command = "C:\\Users\\demo\\AppData\\Local\\VibeX\\vibex-mcp.exe"
"#,
    )
    .unwrap();
    fs::write(
        gemini_home.join("config").join("mcp_config.json"),
        r#"{
  "mcpServers": {
"Dimo-superagent-mcp": { "command": "dimo-mcp.exe" },
"vibex-delegation-mcp": { "command": "vibex-mcp.exe" }
  }
}"#,
    )
    .unwrap();
    // Malformed JSON in an unrelated app must not prevent cleanup of Codex/Antigravity.
    fs::write(
        cline_dir.join("settings").join("cline_mcp_settings.json"),
        "{ not valid json",
    )
    .unwrap();

    let environment = HashMap::from([
        ("CODEX_HOME".to_string(), codex_home.display().to_string()),
        ("GEMINI_HOME".to_string(), gemini_home.display().to_string()),
        ("CLINE_DIR".to_string(), cline_dir.display().to_string()),
    ]);

    with_saved_agent_environment(environment, async {
        let removed = uninstall_servers_for_apps_best_effort(
            &[
                McpAppType::Cline,
                McpAppType::Codex,
                McpAppType::Antigravity,
            ],
            &["dimo-delegation-mcp", "vibex-delegation-mcp"],
        );
        assert_eq!(removed, vec!["vibex-delegation-mcp".to_string()]);

        let codex = read_codex_servers().unwrap();
        assert!(codex.contains_key("Dimo-superagent-mcp"));
        assert!(!codex.contains_key("vibex-delegation-mcp"));

        let antigravity = read_antigravity_servers().unwrap();
        assert!(antigravity.contains_key("Dimo-superagent-mcp"));
        assert!(!antigravity.contains_key("vibex-delegation-mcp"));
    })
    .await;
}

#[tokio::test]
async fn removing_owned_servers_leaves_a_name_stored_in_two_sections_alone() {
    let codex = tempfile::tempdir().unwrap();
    let config = codex.path().join("config.toml");
    let name = |name: &str| format!("{name}-{}", uuid::Uuid::new_v4().simple());
    let (once, twice) = (name("once"), name("twice"));
    std::fs::write(
        &config,
        format!(
            "[mcp_servers.{once}]\ncommand = \"plugin\"\n\
             [mcp_servers.{twice}]\ncommand = \"plugin\"\n\
             [mcp.servers.{twice}]\ncommand = \"mine\"\n"
        ),
    )
    .unwrap();
    let environment =
        HashMap::from([("CODEX_HOME".to_string(), codex.path().display().to_string())]);
    with_saved_agent_environment(environment, async {
        uninstall_owned_servers(|id, _| id == once || id == twice);
    })
    .await;
    let left: toml::Value = toml::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    assert!(left["mcp_servers"].get(&once).is_none());
    assert!(left["mcp_servers"].get(&twice).is_some());
    assert_eq!(
        left["mcp"]["servers"][&twice]["command"].as_str(),
        Some("mine")
    );
}
