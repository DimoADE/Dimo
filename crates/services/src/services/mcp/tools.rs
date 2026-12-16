//! MCP server tool discovery, JSON-RPC / SSE probing, cached schema lookup,
//! and built-in fallback tool manifests.

use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::{
    marketplace::marketplace_http_client,
    paths::{configured_dir, home_dir_or_default},
};

const MAX_DISCOVERED_MCP_TOOLS_CACHE: usize = 1024;
const DISCOVERED_MCP_TOOLS_TTL: Duration = Duration::from_secs(3600);

type DiscoveredMcpToolsMap = HashMap<String, (Vec<String>, Instant)>;

pub(super) static DISCOVERED_MCP_TOOLS_CACHE: LazyLock<Mutex<DiscoveredMcpToolsMap>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) fn get_cached_discovered_mcp_tools(key: &str) -> Option<Vec<String>> {
    let now = Instant::now();
    let mut guard = DISCOVERED_MCP_TOOLS_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (tools, cached_at) = guard.get(key)?;
    if now.saturating_duration_since(*cached_at) >= DISCOVERED_MCP_TOOLS_TTL {
        guard.remove(key);
        return None;
    }
    (!tools.is_empty()).then(|| tools.clone())
}

pub(super) fn cache_discovered_mcp_tools(key: String, tools: Vec<String>) {
    if tools.is_empty() {
        return;
    }
    let now = Instant::now();
    let mut guard = DISCOVERED_MCP_TOOLS_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !guard.contains_key(&key) && guard.len() >= MAX_DISCOVERED_MCP_TOOLS_CACHE {
        guard.retain(|_, (_, cached_at)| {
            now.saturating_duration_since(*cached_at) < DISCOVERED_MCP_TOOLS_TTL
        });
        while guard.len() >= MAX_DISCOVERED_MCP_TOOLS_CACHE {
            let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, (_, cached_at))| *cached_at)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            guard.remove(&oldest_key);
        }
    }
    guard.insert(key, (tools, now));
}

pub(super) fn mcp_tools_cache_key(server_id: &str, spec: &Value) -> String {
    let serialized = serde_json::to_string(spec).unwrap_or_default();
    format!("{}:{serialized}", server_id.trim().to_ascii_lowercase())
}

pub(super) fn extract_declared_tools_from_spec(spec: &Value) -> Vec<String> {
    let Some(arr) = spec.get("tools").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        if let Some(name) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            if !out.iter().any(|existing| existing == name) {
                out.push(name.to_string());
            }
        } else if let Some(name) = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && !out.iter().any(|existing| existing == name)
        {
            out.push(name.to_string());
        }
    }
    out
}

pub(super) fn parse_tools_list_from_jsonrpc(payload: &Value) -> Vec<String> {
    let tools_arr = payload
        .pointer("/result/tools")
        .or_else(|| payload.get("tools"))
        .and_then(Value::as_array);
    let Some(arr) = tools_arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| item.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(name) = name
            && !out.iter().any(|existing| existing == name)
        {
            out.push(name.to_string());
        }
    }
    out
}

pub(super) fn parse_jsonrpc_or_sse_tools(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        let tools = parse_tools_list_from_jsonrpc(&val);
        if !tools.is_empty() {
            return tools;
        }
    }
    for line in trimmed.lines() {
        let line = line.trim();
        let json_str = line.strip_prefix("data:").map(str::trim).unwrap_or(line);
        if json_str.starts_with('{')
            && let Ok(val) = serde_json::from_str::<Value>(json_str)
        {
            let tools = parse_tools_list_from_jsonrpc(&val);
            if !tools.is_empty() {
                return tools;
            }
        }
    }
    Vec::new()
}

pub(super) fn scan_cached_agent_mcp_schemas_in(gemini_home: &Path, server_id: &str) -> Vec<String> {
    let conversations = [
        "antigravity-cli",
        "dimo-antigravity/antigravity-cli",
        "dimo-antigravity-api/antigravity-cli",
        "dimo-antigravity-account/antigravity-cli",
        "antigravity-acp",
    ]
    .into_iter()
    .filter_map(|folder| fs::read_dir(gemini_home.join(folder).join("brain")).ok())
    .flatten();
    let target_lower = server_id.trim().to_ascii_lowercase();
    let target_short = target_lower
        .rsplit('/')
        .next()
        .unwrap_or(&target_lower)
        .trim_end_matches("-mcp-server")
        .trim_end_matches("-mcp");

    let mut best_tools: Vec<String> = Vec::new();
    for conv_entry in conversations.flatten() {
        let mcp_dir = conv_entry.path().join("mcp");
        let Ok(servers) = fs::read_dir(&mcp_dir) else {
            continue;
        };
        for srv_entry in servers.flatten() {
            let folder_name = srv_entry.file_name().to_string_lossy().to_ascii_lowercase();
            let folder_short = folder_name
                .rsplit('/')
                .next()
                .unwrap_or(&folder_name)
                .trim_end_matches("-mcp-server")
                .trim_end_matches("-mcp");
            if folder_name != target_lower
                && folder_short != target_short
                && !target_lower.contains(&folder_name)
                && !folder_name.contains(&target_lower)
            {
                continue;
            }
            let Ok(files) = fs::read_dir(srv_entry.path()) else {
                continue;
            };
            let mut tools = Vec::new();
            for file in files.flatten() {
                let path = file.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let clean = stem.trim();
                    if !clean.is_empty() {
                        tools.push(clean.to_string());
                    }
                }
            }
            tools.sort();
            tools.dedup();
            if tools.len() > best_tools.len() {
                best_tools = tools;
            }
        }
    }
    best_tools
}

pub(super) fn builtin_fallback_mcp_tools(server_id: &str, spec: &Value) -> Vec<String> {
    let id_lower = server_id.trim().to_ascii_lowercase();
    let cmd_str = spec
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let args_joined = spec
        .get("args")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    let url_str = spec
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let combined = format!("{id_lower} {cmd_str} {args_joined} {url_str}");

    let names: &[&str] = if id_lower == "github"
        || id_lower.contains("github-mcp-server")
        || combined.contains("server-github")
        || combined.contains("githubcopilot.com/mcp")
    {
        &[
            "add_issue_comment",
            "create_branch",
            "create_issue",
            "create_or_update_file",
            "create_pull_request",
            "create_pull_request_review",
            "create_repository",
            "fork_repository",
            "get_file_contents",
            "get_issue",
            "get_pull_request",
            "get_pull_request_comments",
            "get_pull_request_files",
            "get_pull_request_reviews",
            "get_pull_request_status",
            "list_commits",
            "list_issues",
            "list_pull_requests",
            "merge_pull_request",
            "push_files",
            "search_code",
            "search_issues",
            "search_repositories",
            "search_users",
            "update_issue",
            "update_pull_request_branch",
        ]
    } else if id_lower == "node_repl"
        || id_lower == "node-repl"
        || combined.contains("mcp-Auto-install/node-repl")
        || combined.contains("node_repl")
        || combined.contains("node-repl")
    {
        &["execute_javascript", "reset_repl", "list_globals"]
    } else if id_lower == "filesystem" || combined.contains("server-filesystem") {
        &[
            "read_file",
            "read_multiple_files",
            "write_file",
            "edit_file",
            "create_directory",
            "list_directory",
            "directory_tree",
            "move_file",
            "search_files",
            "get_file_info",
            "list_allowed_directories",
        ]
    } else if id_lower == "fetch" || combined.contains("mcp-server-fetch") {
        &["fetch"]
    } else if id_lower == "memory" || combined.contains("server-memory") {
        &[
            "create_entities",
            "create_relations",
            "add_observations",
            "delete_entities",
            "delete_observations",
            "delete_relations",
            "read_graph",
            "search_nodes",
            "open_nodes",
        ]
    } else if id_lower == "postgres" || combined.contains("server-postgres") {
        &["query"]
    } else if id_lower == "sqlite" || combined.contains("mcp-server-sqlite") {
        &[
            "read_query",
            "write_query",
            "create_table",
            "list_tables",
            "describe_table",
            "append_insight",
        ]
    } else if id_lower == "playwright" || combined.contains("@playwright/mcp") {
        &[
            "browser_navigate",
            "browser_snapshot",
            "browser_click",
            "browser_type",
            "browser_press_key",
            "browser_take_screenshot",
            "browser_tabs",
            "browser_close",
        ]
    } else if id_lower == "puppeteer" || combined.contains("server-puppeteer") {
        &[
            "puppeteer_navigate",
            "puppeteer_screenshot",
            "puppeteer_click",
            "puppeteer_fill",
            "puppeteer_select",
            "puppeteer_hover",
            "puppeteer_evaluate",
        ]
    } else if combined.contains("@oomol-lab/open-connector-mcp") {
        &[
            "list_apps",
            "search_actions",
            "describe_action",
            "execute_action",
            "list_connections",
        ]
    } else {
        &[]
    };

    names.iter().map(|s| (*s).to_string()).collect()
}

pub(super) fn resolve_fast_local_tools(server_id: &str, spec: &Value) -> Vec<String> {
    let key = mcp_tools_cache_key(server_id, spec);
    if let Some(cached) = get_cached_discovered_mcp_tools(&key) {
        return cached;
    }

    let declared = extract_declared_tools_from_spec(spec);
    if !declared.is_empty() {
        return declared;
    }

    let gemini_home = configured_dir("GEMINI_HOME", home_dir_or_default().join(".gemini"));
    let from_schema = scan_cached_agent_mcp_schemas_in(&gemini_home, server_id);
    if !from_schema.is_empty() {
        cache_discovered_mcp_tools(key, from_schema.clone());
        return from_schema;
    }

    builtin_fallback_mcp_tools(server_id, spec)
}

pub(super) async fn probe_stdio_mcp_tools(spec: &Value) -> Vec<String> {
    let Some(command_str) = spec
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Vec::new();
    };

    let mut cmd = tokio::process::Command::new(command_str);
    if let Some(args) = spec.get("args").and_then(Value::as_array) {
        for arg in args.iter().filter_map(Value::as_str) {
            cmd.arg(arg);
        }
    }
    if let Some(cwd) = spec
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cmd.current_dir(cwd);
    }
    if let Some(env_obj) = spec.get("env").and_then(Value::as_object) {
        for (k, v) in env_obj {
            if let Some(val) = v.as_str() {
                cmd.env(k, val);
            }
        }
    }
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }

    let probe_fut = async move {
        let mut child = cmd.spawn().ok()?;
        let mut stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let mut lines = BufReader::new(stdout).lines();

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "dimo-mcp-probe", "version": "1.0.0" }
            }
        });
        let init_notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        let list_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        });

        let init_line = format!("{init_req}\n");
        stdin.write_all(init_line.as_bytes()).await.ok()?;
        stdin.flush().await.ok()?;

        // Wait for initialize response (id == 1) or immediately send notifications/initialized + tools/list
        let mut sent_list = false;
        while let Ok(Some(line)) = lines.next_line().await {
            let trimmed = line.trim();
            if !trimmed.starts_with('{') {
                continue;
            }
            let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let tools = parse_tools_list_from_jsonrpc(&msg);
            if !tools.is_empty() {
                return Some(tools);
            }
            if !sent_list && msg.get("id").and_then(Value::as_i64) == Some(1) {
                sent_list = true;
                let batch = format!("{init_notif}\n{list_req}\n");
                stdin.write_all(batch.as_bytes()).await.ok()?;
                stdin.flush().await.ok()?;
            } else if sent_list && msg.get("id").and_then(Value::as_i64) == Some(2) {
                return Some(parse_tools_list_from_jsonrpc(&msg));
            }
        }
        None
    };

    tokio::time::timeout(Duration::from_millis(2800), probe_fut)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub(super) async fn probe_http_mcp_tools(spec: &Value) -> Vec<String> {
    let Some(url) = spec
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Vec::new();
    };
    let Ok(client) = marketplace_http_client() else {
        return Vec::new();
    };

    let build_post = |body: Value, session_id: Option<&str>| {
        let mut req = client
            .post(url)
            .timeout(Duration::from_millis(2500))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if let Some(sid) = session_id {
            req = req.header("Mcp-Session-Id", sid);
        }
        if let Some(headers) = spec.get("headers").and_then(Value::as_object) {
            for (k, v) in headers {
                if let Some(val) = v.as_str() {
                    req = req.header(k, val);
                }
            }
        }
        req.json(&body)
    };

    let probe_fut = async {
        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "dimo-mcp-probe", "version": "1.0.0" }
            }
        });
        let mut session_id: Option<String> = None;
        if let Ok(init_resp) = build_post(init_req, None).send().await {
            session_id = init_resp
                .headers()
                .get("mcp-session-id")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
        }

        let list_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        });
        let resp = build_post(list_req, session_id.as_deref())
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body = resp.text().await.ok()?;
        let tools = parse_jsonrpc_or_sse_tools(&body);
        (!tools.is_empty()).then_some(tools)
    };

    tokio::time::timeout(Duration::from_millis(3000), probe_fut)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub(super) async fn discover_server_tools(server_id: &str, spec: &Value) -> Vec<String> {
    let key = mcp_tools_cache_key(server_id, spec);
    if let Some(cached) = get_cached_discovered_mcp_tools(&key) {
        return cached;
    }

    let declared = extract_declared_tools_from_spec(spec);
    if !declared.is_empty() {
        cache_discovered_mcp_tools(key, declared.clone());
        return declared;
    }

    let gemini_home = configured_dir("GEMINI_HOME", home_dir_or_default().join(".gemini"));
    let from_schema = scan_cached_agent_mcp_schemas_in(&gemini_home, server_id);
    if !from_schema.is_empty() {
        cache_discovered_mcp_tools(key, from_schema.clone());
        return from_schema;
    }

    let probed = match spec.get("type").and_then(Value::as_str) {
        Some("http" | "sse") => probe_http_mcp_tools(spec).await,
        _ => probe_stdio_mcp_tools(spec).await,
    };
    if !probed.is_empty() {
        cache_discovered_mcp_tools(key, probed.clone());
        return probed;
    }

    let fallback = builtin_fallback_mcp_tools(server_id, spec);
    if !fallback.is_empty() {
        cache_discovered_mcp_tools(key, fallback.clone());
    }
    fallback
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[test]
    fn discovered_mcp_tools_cache_evicts_beyond_cap() {
        let prefix = format!("cap-test-{}", uuid::Uuid::new_v4().simple());
        for i in 0..(MAX_DISCOVERED_MCP_TOOLS_CACHE + 64) {
            cache_discovered_mcp_tools(format!("{prefix}-{i}"), vec!["tool_a".into()]);
        }
        let len = DISCOVERED_MCP_TOOLS_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        assert!(
            len <= MAX_DISCOVERED_MCP_TOOLS_CACHE,
            "cache len {len} exceeded cap {MAX_DISCOVERED_MCP_TOOLS_CACHE}"
        );
    }
}
