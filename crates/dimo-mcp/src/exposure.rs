//! Adaptive MCP tool exposure (`full` vs `deferred_proxy`) and standard MCP
//! tool annotation enforcement for `dimo-mcp`.
//!
//! When `--exposure-mode deferred_proxy` (or `DIMO_MCP_EXPOSURE_MODE=deferred_proxy`)
//! is active, `tools/list` advertises only the high-frequency core tools plus the
//! `tool_search` / `tool_call` proxy meta-tools so the initial tool catalog stays
//! compact (< 12 KB) while every enabled tool remains discoverable and callable
//! on Turn 1.

use serde_json::{Map, Value, json};

use crate::{is_orchestration_tool, pulse, workflow};

pub const DIMO_MCP_EXPOSURE_MODE_ENV: &str = "DIMO_MCP_EXPOSURE_MODE";
pub const TOOL_SEARCH_NAME: &str = "tool_search";
pub const TOOL_CALL_NAME: &str = "tool_call";

/// High-frequency core tools advertised directly in `tools/list` under
/// `ExposureMode::DeferredProxy` (subject to `CompanionFeatures::allows_tool`).
pub const DEFERRED_PROXY_CORE_TOOLS: &[&str] = &[
    "orchestrator_capabilities",
    "delegate_task",
    "task_status",
    "worktree_status",
    "worktree_switch",
    "ask_user_question",
    "request_secret",
];

const DEFAULT_SEARCH_LIMIT: usize = 10;
const MAX_SEARCH_LIMIT: usize = 25;
const MAX_MATCH_DESCRIPTION_CHARS: usize = 320;
const MAX_SCHEMA_PROP_DESCRIPTION_CHARS: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExposureMode {
    #[default]
    Full,
    DeferredProxy,
}

impl ExposureMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" => Some(Self::Full),
            "deferred_proxy" | "deferred-proxy" | "deferredproxy" | "deferred" => {
                Some(Self::DeferredProxy)
            }
            _ => None,
        }
    }

    pub fn resolve(cli_flag: Option<&str>) -> Result<Self, String> {
        let env_val = std::env::var(DIMO_MCP_EXPOSURE_MODE_ENV).ok();
        Self::resolve_with_env(cli_flag, env_val.as_deref())
    }

    pub fn resolve_with_env(
        cli_flag: Option<&str>,
        env_val: Option<&str>,
    ) -> Result<Self, String> {
        if let Some(raw) = cli_flag {
            return Self::parse(raw).ok_or_else(|| {
                format!(
                    "invalid --exposure-mode '{raw}': expected 'full' or 'deferred_proxy'"
                )
            });
        }
        if let Some(raw) = env_val.map(str::trim).filter(|value| !value.is_empty()) {
            return Self::parse(raw).ok_or_else(|| {
                format!(
                    "invalid {DIMO_MCP_EXPOSURE_MODE_ENV}='{raw}': expected 'full' or 'deferred_proxy'"
                )
            });
        }
        Ok(Self::Full)
    }
}

pub fn is_core_tool(name: &str) -> bool {
    DEFERRED_PROXY_CORE_TOOLS.contains(&name)
}

pub fn tool_group(name: &str) -> &'static str {
    match name {
        other if is_orchestration_tool(other) => "orchestration",
        "check_user_feedback" | "ask_user_question" | "request_secret" => "feedback",
        "get_session_info"
        | "thread_read_history"
        | "send_session_input"
        | "cancel_session_turn"
        | "wait_for_session" => "sessions",
        "list_conversations" | "create_conversation" | "list_spaces" | "manage_bot" => {
            "collaboration"
        }
        "read_space_messages"
        | "post_space_message"
        | "manage_group"
        | "request_approval"
        | "memory_search"
        | "memory_write" => "space",
        other if delegation_proto::is_bot_v2_tool(other) => "bot",
        other if delegation_proto::is_browser_tool(other) => "browser",
        other if pulse::is_pulse_tool(other) => "pulse",
        other if workflow::is_workflow_tool(other) => "workflow",
        _ => "general",
    }
}

/// Read-only MCP tools whose fallback annotations must declare `readOnlyHint: true`.
const READ_ONLY_MCP_TOOLS: &[&str] = &[
    "orchestrator_capabilities",
    "environment_links",
    "task_status",
    "thread_list",
    "thread_read",
    "thread_wait",
    "project_list",
    "project_read",
    "worktree_status",
    "check_user_feedback",
    "get_session_info",
    "thread_read_history",
    "wait_for_session",
    "list_conversations",
    "list_spaces",
    "read_space_messages",
    "memory_search",
    "bot_item_list",
    "worker_inspect",
    "workspace_topology",
    "memory_read",
    "bot_automation_list",
    "pulse_catalog_inspect",
    "pulse_rule_dry_run",
    "workflow_source_read",
    "workflow_validate",
    "workflow_catalog",
    "workflow_run_inspect",
    "browser_list_tabs",
    "browser_snapshot",
    "browser_console_messages",
    "browser_screenshot",
    TOOL_SEARCH_NAME,
];

/// Guarantee every tool schema exposes a complete standard MCP `annotations`
/// object (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`),
/// preserving explicit hints authored in the JSON schema files.
pub fn ensure_tool_annotations(mut tool: Value) -> Value {
    let name = tool
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let default_read_only = READ_ONLY_MCP_TOOLS.contains(&name.as_str());
    let Some(object) = tool.as_object_mut() else {
        return tool;
    };
    let annotations = object
        .entry("annotations".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !annotations.is_object() {
        *annotations = Value::Object(Map::new());
    }
    if let Some(map) = annotations.as_object_mut() {
        map.entry("readOnlyHint".to_string())
            .or_insert_with(|| json!(default_read_only));
        let read_only = map
            .get("readOnlyHint")
            .and_then(Value::as_bool)
            .unwrap_or(default_read_only);
        map.entry("destructiveHint".to_string())
            .or_insert_with(|| json!(false));
        map.entry("idempotentHint".to_string())
            .or_insert_with(|| json!(read_only));
        map.entry("openWorldHint".to_string())
            .or_insert_with(|| json!(false));
    }
    tool
}

pub fn tool_search_schema() -> Value {
    json!({
        "name": TOOL_SEARCH_NAME,
        "description": "Search all enabled Dimo MCP tools by keyword or group (orchestration, feedback, sessions, collaboration, space, bot, browser, pulse, workflow) to discover deferred tools with their bounded inputSchema and annotations. Invoke any discovered tool with `tool_call`.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Optional keywords matched against tool name, group, description, and parameter names. Omit or pass empty string to list enabled tools."
                },
                "group": {
                    "type": "string",
                    "enum": [
                        "all",
                        "orchestration",
                        "feedback",
                        "sessions",
                        "collaboration",
                        "space",
                        "bot",
                        "browser",
                        "pulse",
                        "workflow"
                    ],
                    "description": "Optional tool group filter."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_SEARCH_LIMIT,
                    "default": DEFAULT_SEARCH_LIMIT,
                    "description": "Maximum number of matches to return (default 10, max 25)."
                }
            }
        },
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

pub fn tool_call_schema() -> Value {
    json!({
        "name": TOOL_CALL_NAME,
        "description": "Invoke any enabled Dimo MCP tool (including deferred tools discovered via `tool_search`) by exact `name` and JSON `arguments`, returning the exact underlying tool result.",
        "inputSchema": {
            "type": "object",
            "required": ["name"],
            "properties": {
                "name": {
                    "type": "string",
                    "minLength": 1,
                    "description": "Exact name of the enabled target tool to invoke."
                },
                "arguments": {
                    "type": "object",
                    "additionalProperties": true,
                    "description": "JSON arguments object matching the target tool's inputSchema."
                }
            }
        },
        "annotations": {
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": false,
            "openWorldHint": true
        }
    })
}

/// Compute the `tools/list` array for the configured [`ExposureMode`].
pub fn advertised_tools(all_enabled: &[Value], mode: ExposureMode) -> Vec<Value> {
    match mode {
        ExposureMode::Full => all_enabled.to_vec(),
        ExposureMode::DeferredProxy => {
            let mut listed: Vec<Value> = all_enabled
                .iter()
                .filter(|tool| {
                    tool.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(is_core_tool)
                })
                .cloned()
                .collect();
            listed.push(tool_search_schema());
            listed.push(tool_call_schema());
            listed
        }
    }
}

/// Parse and validate `{ "name": "...", "arguments": { ... } }` for `tool_call`.
pub fn parse_tool_call_target(arguments: &Value) -> Result<(String, Value), String> {
    let target_name = arguments
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "tool_call requires a non-empty string 'name'".to_string())?;

    if matches!(target_name, TOOL_CALL_NAME | TOOL_SEARCH_NAME) {
        return Err(format!(
            "recursive proxy call to '{target_name}' is not allowed"
        ));
    }

    let target_args = match arguments.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(value) if value.is_object() => value.clone(),
        Some(_) => return Err("tool_call 'arguments' must be a JSON object".to_string()),
    };

    Ok((target_name.to_string(), target_args))
}

/// Execute `tool_search` across all enabled tools, returning concise matches
/// with bounded `inputSchema` and `annotations` ready for immediate `tool_call`.
pub fn execute_tool_search(all_enabled: &[Value], arguments: &Value) -> Value {
    let raw_query = arguments
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let normalized_query = raw_query.to_ascii_lowercase();
    let group_filter = arguments
        .get("group")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "all");
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .map(|value| (value as usize).clamp(1, MAX_SEARCH_LIMIT))
        .unwrap_or(DEFAULT_SEARCH_LIMIT);

    let tokens: Vec<&str> = normalized_query
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .filter(|token| !token.is_empty())
        .collect();

    let mut scored: Vec<(u32, String, &Value)> = Vec::new();
    for tool in all_enabled {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            continue;
        };
        let group = tool_group(name);
        if let Some(wanted) = group_filter.as_deref()
            && group != wanted
        {
            continue;
        }
        if normalized_query.is_empty() {
            // Empty/broad listing prioritizes deferred tools first, then core tools.
            let priority = if is_core_tool(name) { 1 } else { 2 };
            scored.push((priority, name.to_string(), tool));
            continue;
        }

        let score = score_tool_match(name, group, tool, &normalized_query, &tokens);
        if score > 0 {
            scored.push((score, name.to_string(), tool));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let total_matched = scored.len();
    let matches: Vec<Value> = scored
        .into_iter()
        .take(limit)
        .map(|(_, name, tool)| format_search_match(&name, tool))
        .collect();

    json!({
        "query": raw_query,
        "group": group_filter.unwrap_or_else(|| "all".to_string()),
        "totalEnabled": all_enabled.len(),
        "totalMatched": total_matched,
        "returned": matches.len(),
        "matches": matches,
        "usageHint": "Invoke any returned tool via tool_call({ \"name\": \"<tool_name>\", \"arguments\": { ... } })."
    })
}

fn score_tool_match(
    name: &str,
    group: &str,
    tool: &Value,
    query: &str,
    tokens: &[&str],
) -> u32 {
    let name_lc = name.to_ascii_lowercase();
    let desc_lc = tool
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let prop_keys: Vec<String> = tool
        .get("inputSchema")
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
        .map(|props| props.keys().map(|k| k.to_ascii_lowercase()).collect())
        .unwrap_or_default();

    let mut score = 0u32;
    if name_lc == query {
        score += 120;
    } else if name_lc.contains(query) {
        score += 70;
    }
    if group == query {
        score += 55;
    } else if group.contains(query) {
        score += 30;
    }
    if desc_lc.contains(query) {
        score += 25;
    }

    let mut matched_tokens = 0usize;
    for token in tokens {
        let mut token_hit = false;
        if name_lc.contains(token) {
            score += 24;
            token_hit = true;
        }
        if group.contains(token) {
            score += 18;
            token_hit = true;
        }
        if desc_lc.contains(token) {
            score += 8;
            token_hit = true;
        }
        if prop_keys.iter().any(|k| k.contains(token)) {
            score += 6;
            token_hit = true;
        }
        if token_hit {
            matched_tokens += 1;
        }
    }

    if !tokens.is_empty() && matched_tokens == tokens.len() {
        score += 35;
    }
    score
}

fn format_search_match(name: &str, tool: &Value) -> Value {
    let description = tool
        .get("description")
        .and_then(Value::as_str)
        .map(|d| truncate_chars(d, MAX_MATCH_DESCRIPTION_CHARS))
        .unwrap_or_default();
    let input_schema = tool
        .get("inputSchema")
        .map(bound_schema_descriptions)
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
    let annotations = tool
        .get("annotations")
        .cloned()
        .unwrap_or_else(|| json!({}));

    json!({
        "name": name,
        "group": tool_group(name),
        "deferred": !is_core_tool(name),
        "description": description,
        "annotations": annotations,
        "inputSchema": input_schema
    })
}

fn bound_schema_descriptions(node: &Value) -> Value {
    match node {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (key, value) in map {
                if key == "description"
                    && let Some(text) = value.as_str()
                {
                    out.insert(
                        key.clone(),
                        Value::String(truncate_chars(text, MAX_SCHEMA_PROP_DESCRIPTION_CHARS)),
                    );
                } else {
                    out.insert(key.clone(), bound_schema_descriptions(value));
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(bound_schema_descriptions).collect()),
        other => other.clone(),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let prefix: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_none() {
        return text.to_string();
    }
    format!("{}...", prefix.trim_end())
}
