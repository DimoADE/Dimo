//! Codex `app-server` JSON-RPC 2.0 notification normalization, server-initiated
//! approval/question request parsing, model/policy helpers, rate-limit decoding,
//! and multimodal prompt serialization.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use chrono::{TimeZone, Utc};
use serde_json::{Value, json};

use crate::{
    conversation::ContentBlock,
    engine::{
        CodexAutoCompactionThreadState, EngineAuth, EngineCapabilities, EngineCommandSpec,
        EngineEffortSpec, EngineEvent, EngineModeSpec, EngineModelInfo, EnginePermissionDecision,
        EnginePlanEntry, EngineRateLimits, EngineSelectChoice, PromptMode,
        resolve_home_dir_from_env,
    },
    permissions::{AgentPermissionOption, AgentPermissionOptionKind},
};

pub(crate) fn str_any(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| value.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(crate) fn nested_or_str(
    value: &Value,
    outer: &str,
    inner: &str,
    fallback: &str,
) -> Option<String> {
    value
        .get(outer)
        .and_then(|o| o.get(inner))
        .or_else(|| value.get(fallback))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn rpc_id_display(raw_id: &Value) -> String {
    match raw_id {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Authoritative backend state for a server-initiated JSON-RPC request from `codex app-server`.
#[derive(Debug, Clone)]
pub struct PendingCodexServerRequest {
    pub raw_rpc_id: Value,
    pub method: String,
    pub thread_id: String,
    pub prompt_id: Option<String>,
    pub params: Value,
}

pub fn codex_approval_options() -> Vec<AgentPermissionOption> {
    vec![
        AgentPermissionOption {
            id: "accept".to_string(),
            label: "Allow once".to_string(),
            kind: AgentPermissionOptionKind::AllowOnce,
            description: None,
        },
        AgentPermissionOption {
            id: "acceptForSession".to_string(),
            label: "Allow for session".to_string(),
            kind: AgentPermissionOptionKind::AllowAlways,
            description: None,
        },
        AgentPermissionOption {
            id: "decline".to_string(),
            label: "Decline".to_string(),
            kind: AgentPermissionOptionKind::RejectOnce,
            description: None,
        },
    ]
}

const CODEX_COMMAND_PREFIX_OPTION_PREFIX: &str = "allow-prefix-";

fn execpolicy_amendment_prefix(value: &Value) -> Option<Vec<&str>> {
    let items = value
        .pointer("/acceptWithExecpolicyAmendment/execpolicy_amendment")?
        .as_array()?;
    if items.is_empty() {
        return None;
    }
    items.iter().map(Value::as_str).collect()
}

fn format_command_prefix(tokens: &[&str]) -> String {
    tokens
        .iter()
        .map(|token| {
            if token.is_empty()
                || token
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch == '"' || ch == '\'')
            {
                serde_json::to_string(token).unwrap_or_else(|_| (*token).to_string())
            } else {
                (*token).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn codex_decision_options(
    params: &Value,
    allow_execpolicy_amendment: bool,
) -> Vec<AgentPermissionOption> {
    let Some(decisions) = params.get("availableDecisions").and_then(Value::as_array) else {
        return codex_approval_options();
    };
    let defaults = codex_approval_options();
    let options: Vec<AgentPermissionOption> = decisions
        .iter()
        .enumerate()
        .filter_map(|(index, value)| {
            if let Some(id) = value.as_str() {
                if id == "cancel" {
                    return Some(AgentPermissionOption {
                        id: id.to_string(),
                        label: "Cancel".to_string(),
                        kind: AgentPermissionOptionKind::RejectOnce,
                        description: None,
                    });
                }
                return defaults.iter().find(|option| option.id == id).cloned();
            }
            if !allow_execpolicy_amendment {
                return None;
            }
            let tokens = execpolicy_amendment_prefix(value)?;
            Some(AgentPermissionOption {
                id: format!("{CODEX_COMMAND_PREFIX_OPTION_PREFIX}{index}"),
                label: "Remember command prefix".to_string(),
                description: Some(format_command_prefix(&tokens)),
                kind: AgentPermissionOptionKind::AllowOnce,
            })
        })
        .collect();
    if options.is_empty() {
        defaults
    } else {
        options
    }
}

pub(crate) fn command_approval_options(params: &Value) -> Vec<AgentPermissionOption> {
    codex_decision_options(params, true)
}

pub(crate) fn file_change_approval_options(params: &Value) -> Vec<AgentPermissionOption> {
    codex_decision_options(params, false)
}

pub fn default_codex_models() -> Vec<EngineModelInfo> {
    vec![
        EngineModelInfo {
            id: "gpt-5.4".to_string(),
            label: "GPT-5.4".to_string(),
            description: Some("Flagship coding and reasoning model".to_string()),
            is_default: false,
            ..Default::default()
        },
        EngineModelInfo {
            id: "gpt-5.3-codex".to_string(),
            label: "GPT-5.3 Codex".to_string(),
            description: Some("Specialized agentic software engineering".to_string()),
            is_default: false,
            ..Default::default()
        },
        EngineModelInfo {
            id: "gpt-5.4-mini".to_string(),
            label: "GPT-5.4 Mini".to_string(),
            description: Some("Fast low-latency coding model".to_string()),
            is_default: false,
            ..Default::default()
        },
        EngineModelInfo {
            id: "o3".to_string(),
            label: "o3".to_string(),
            description: Some("Deep analytical reasoning".to_string()),
            is_default: false,
            ..Default::default()
        },
    ]
}

fn codex_effort_label(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "none" => "None".to_string(),
        "minimal" => "Minimal".to_string(),
        "low" => "Low".to_string(),
        "medium" => "Medium".to_string(),
        "high" => "High".to_string(),
        "xhigh" => "Extra High".to_string(),
        "max" => "Max".to_string(),
        "ultra" => "Ultra".to_string(),
        "persistent" => "Persistent".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => value.to_string(),
            }
        }
    }
}

fn parse_codex_supported_efforts(item: &Value) -> Vec<EngineSelectChoice> {
    let Some(entries) = item
        .get("supportedReasoningEfforts")
        .or_else(|| item.get("supported_reasoning_efforts"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out: Vec<EngineSelectChoice> = Vec::new();
    for entry in entries {
        let (id, description) = if let Some(raw) = entry.as_str() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            (trimmed.to_string(), None)
        } else {
            let Some(id) = str_any(
                entry,
                &["reasoningEffort", "reasoning_effort", "value", "id"],
            ) else {
                continue;
            };
            let description = str_any(entry, &["description"]);
            (id, description)
        };
        if out.iter().any(|existing| existing.id == id) {
            continue;
        }
        let label = codex_effort_label(&id);
        out.push(EngineSelectChoice {
            id,
            label,
            description,
        });
    }
    out
}

fn codex_service_tier_label(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "default" | "standard" => "Standard".to_string(),
        "fast" => "Fast".to_string(),
        "ultrafast" | "ultra_fast" | "ultra-fast" => "Ultrafast".to_string(),
        "priority" => "Priority".to_string(),
        "flex" => "Flex".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => value.to_string(),
            }
        }
    }
}

fn parse_codex_service_tiers(item: &Value) -> Vec<EngineSelectChoice> {
    let mut out: Vec<EngineSelectChoice> = Vec::new();
    if let Some(modern) = item
        .get("serviceTiers")
        .or_else(|| item.get("service_tiers"))
        .and_then(Value::as_array)
        && !modern.is_empty()
    {
        for entry in modern {
            let (id, label, description) = if let Some(raw) = entry.as_str() {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                (trimmed.to_string(), codex_service_tier_label(trimmed), None)
            } else {
                let Some(id) = str_any(entry, &["id", "value", "tier"]) else {
                    continue;
                };
                let label = str_any(entry, &["name", "label", "displayName"])
                    .unwrap_or_else(|| codex_service_tier_label(&id));
                let description = str_any(entry, &["description"]);
                (id, label, description)
            };
            if !out.iter().any(|existing| existing.id == id) {
                out.push(EngineSelectChoice {
                    id,
                    label,
                    description,
                });
            }
        }
    } else if let Some(legacy) = item
        .get("additionalSpeedTiers")
        .or_else(|| item.get("additional_speed_tiers"))
        .and_then(Value::as_array)
        && !legacy.is_empty()
    {
        for entry in legacy {
            let Some(raw) = entry.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            if !out.iter().any(|existing| existing.id == raw) {
                out.push(EngineSelectChoice {
                    id: raw.to_string(),
                    label: codex_service_tier_label(raw),
                    description: None,
                });
            }
        }
    }

    if !out.is_empty()
        && !out
            .iter()
            .any(|choice| choice.id.eq_ignore_ascii_case("default"))
    {
        out.insert(
            0,
            EngineSelectChoice {
                id: "default".to_string(),
                label: "Standard".to_string(),
                description: None,
            },
        );
    }
    out
}

pub(crate) fn codex_models_next_cursor(result: &Value) -> Option<String> {
    str_any(result, &["nextCursor", "next_cursor"])
}

pub(crate) fn parse_codex_models_response(result: &Value) -> Vec<EngineModelInfo> {
    let items = result
        .get("data")
        .or_else(|| result.get("models"))
        .and_then(Value::as_array);
    let Some(items) = items else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let is_default = item
            .get("isDefault")
            .or_else(|| item.get("is_default"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let hidden = item.get("hidden").and_then(Value::as_bool).unwrap_or(false);
        if hidden && !is_default {
            continue;
        }
        let Some(id) = str_any(item, &["model", "id", "slug"]) else {
            continue;
        };
        if out
            .iter()
            .any(|existing: &EngineModelInfo| existing.id == id)
        {
            continue;
        }
        let label = str_any(item, &["displayName", "title", "name"]).unwrap_or_else(|| id.clone());
        let description = str_any(item, &["description"]);
        let supported_efforts = parse_codex_supported_efforts(item);
        let default_effort = str_any(
            item,
            &["defaultReasoningEffort", "default_reasoning_effort"],
        );
        let service_tiers = parse_codex_service_tiers(item);
        let default_service_tier = str_any(item, &["defaultServiceTier", "default_service_tier"]);
        out.push(EngineModelInfo {
            id,
            label,
            description,
            is_default,
            supported_efforts,
            default_effort,
            service_tiers,
            default_service_tier,
        });
    }
    out
}

/// Maps Dimo / Codex mode identifiers + workspace directories onto Codex `approvalPolicy`
/// and `turn/start` `sandboxPolicy` (`readOnly`, `workspaceWrite`, `dangerFullAccess`).
pub(crate) fn build_codex_turn_policy(
    permission_mode: Option<&str>,
    working_dir: &Path,
    additional_directories: &[PathBuf],
) -> (Option<&'static str>, Option<Value>) {
    build_codex_turn_policy_with_options(
        permission_mode,
        working_dir,
        additional_directories,
        false,
    )
}

/// Maps Dimo / Codex mode identifiers + workspace directories onto Codex `approvalPolicy`
/// and `turn/start` `sandboxPolicy` (`readOnly`, `workspaceWrite`, `dangerFullAccess`).
///
/// When `allow_local_network` is `true`, `workspaceWrite` policies include `"networkAccess": true`
/// so sandboxed shell commands such as `dimo` CLI can reach `dimo-server` over loopback HTTP.
/// Strict `readOnly` / `plan` mode NEVER sets `"networkAccess": true`.
pub(crate) fn build_codex_turn_policy_with_options(
    permission_mode: Option<&str>,
    working_dir: &Path,
    additional_directories: &[PathBuf],
    allow_local_network: bool,
) -> (Option<&'static str>, Option<Value>) {
    let writable_workspace_policy = || {
        let mut roots = vec![working_dir.to_string_lossy().into_owned()];
        for extra in additional_directories {
            let s = extra.to_string_lossy().into_owned();
            if !s.is_empty() && !roots.contains(&s) {
                roots.push(s);
            }
        }
        if allow_local_network {
            json!({
                "type": "workspaceWrite",
                "writableRoots": roots,
                "networkAccess": true,
            })
        } else {
            json!({
                "type": "workspaceWrite",
                "writableRoots": roots,
            })
        }
    };

    match permission_mode.map(str::trim).filter(|s| !s.is_empty()) {
        Some("plan" | "read-only" | "readOnly") => {
            (Some("on-request"), Some(json!({ "type": "readOnly" })))
        }
        Some(
            "full-access" | "danger-full-access" | "dangerFullAccess" | "bypassPermissions"
            | "yolo",
        ) => (Some("never"), Some(json!({ "type": "dangerFullAccess" }))),
        Some("auto" | "acceptEdits") => (Some("never"), Some(writable_workspace_policy())),
        Some("default" | "on-request") => (Some("on-request"), Some(writable_workspace_policy())),
        _ if !additional_directories.is_empty() || allow_local_network => {
            (None, Some(writable_workspace_policy()))
        }
        _ => (None, None),
    }
}

const MCP_TOOL_APPROVAL_KIND: &str = "mcp_tool_call";

/// Codex marks its own MCP tool-call gate with an empty form and
/// `_meta.codex_approval_kind = "mcp_tool_call"`. Forms that collect fields, URL
/// elicitations, and anything flagged `codex_requires_user_input` stay unhandled:
/// answering those with an empty accept would drop the data the server asked for.
fn is_answerable_mcp_tool_approval(params: &Value) -> bool {
    if params.get("mode").and_then(Value::as_str) != Some("form") {
        return false;
    }
    let meta = params.get("_meta");
    if meta
        .and_then(|value| value.get("codex_approval_kind"))
        .and_then(Value::as_str)
        != Some(MCP_TOOL_APPROVAL_KIND)
    {
        return false;
    }
    if meta
        .and_then(|value| value.get("codex_requires_user_input"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return false;
    }
    params
        .get("requestedSchema")
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .is_none_or(|properties| properties.is_empty())
}

fn mcp_persist_choices(meta: Option<&Value>) -> (bool, bool) {
    let Some(persist) = meta.and_then(|value| value.get("persist")) else {
        return (false, false);
    };
    match persist {
        Value::String(choice) => (choice == "session", choice == "always"),
        Value::Array(choices) => (
            choices
                .iter()
                .any(|choice| choice.as_str() == Some("session")),
            choices
                .iter()
                .any(|choice| choice.as_str() == Some("always")),
        ),
        _ => (false, false),
    }
}

fn mcp_tool_approval_permission_options(meta: Option<&Value>) -> Vec<AgentPermissionOption> {
    let (session, always) = mcp_persist_choices(meta);
    let mut options = vec![AgentPermissionOption {
        id: "accept".to_string(),
        label: "Allow once".to_string(),
        kind: AgentPermissionOptionKind::AllowOnce,
        description: None,
    }];
    if session {
        // AllowOnce, not AllowAlways: Codex "for this session" remembers this MCP
        // tool only. AllowAlways would turn on host-wide auto-approve.
        options.push(AgentPermissionOption {
            id: "acceptForSession".to_string(),
            label: "Allow for session".to_string(),
            kind: AgentPermissionOptionKind::AllowOnce,
            description: None,
        });
    }
    if always {
        options.push(AgentPermissionOption {
            id: "acceptAlways".to_string(),
            label: "Allow and don't ask again".to_string(),
            kind: AgentPermissionOptionKind::AllowOnce,
            description: None,
        });
    }
    options.push(AgentPermissionOption {
        id: "decline".to_string(),
        label: "Decline".to_string(),
        kind: AgentPermissionOptionKind::RejectOnce,
        description: None,
    });
    options
}

fn mcp_tool_approval_title(params: &Value) -> String {
    let server = str_any(params, &["serverName"]).unwrap_or_else(|| "mcp".to_string());
    let tool = params
        .get("_meta")
        .and_then(|meta| str_any(meta, &["tool_name"]))
        .unwrap_or_else(|| "tool".to_string());
    format!("{server}/{tool}")
}

/// Codex app-server expects `{ action, content?, _meta? }` for
/// `mcpServer/elicitation/request`. A `{ decision }` payload fails to
/// deserialize and is recorded as Decline ("user rejected MCP tool call").
fn mcp_tool_approval_elicitation_result(decision: &EnginePermissionDecision) -> (Value, String) {
    let (action, persist) = if decision.interrupt {
        ("cancel", None)
    } else {
        match decision.option_id.as_deref() {
            Some("acceptForSession" | "allow_always") => ("accept", Some("session")),
            Some("acceptAlways") => ("accept", Some("always")),
            Some("accept" | "allow" | "allow_once") => ("accept", None),
            Some("cancel") => ("cancel", None),
            Some("decline" | "deny" | "reject" | "reject_once" | "reject_always") => {
                ("decline", None)
            }
            _ if decision.approved => ("accept", None),
            _ => ("decline", None),
        }
    };
    let mut result = serde_json::Map::new();
    result.insert("action".to_string(), json!(action));
    if action == "accept" {
        result.insert("content".to_string(), json!({}));
    }
    if let Some(persist) = persist {
        result.insert("_meta".to_string(), json!({ "persist": persist }));
    }
    (Value::Object(result), action.to_string())
}

/// Parses a server-initiated Codex JSON-RPC request (`id` AND `method` both present).
/// Emits `PermissionRequested` for command/file approvals and empty-form MCP tool
/// approvals (`mcpServer/elicitation/request`), and `QuestionRequested` for
/// `item/tool/requestUserInput`.
pub fn parse_codex_server_request(
    method: &str,
    raw_rpc_id: &Value,
    params: &Value,
) -> Option<(String, PendingCodexServerRequest, EngineEvent)> {
    let thread_id = str_any(params, &["threadId", "conversationId"]).unwrap_or_default();
    let session_id = (!thread_id.is_empty()).then(|| thread_id.clone());
    let prompt_id = str_any(params, &["promptId", "turnId"]);

    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            let default_tool = if method == "item/commandExecution/requestApproval" {
                "commandExecution"
            } else {
                "fileChange"
            };
            let permission_id =
                str_any(params, &["approvalId", "permissionId", "itemId", "callId"])
                    .unwrap_or_else(|| format!("codex-approval-{}", rpc_id_display(raw_rpc_id)));
            let tool_name =
                str_any(params, &["toolName", "name"]).unwrap_or_else(|| default_tool.to_string());
            let decision_reason = str_any(params, &["reason", "decisionReason"]);

            let record = PendingCodexServerRequest {
                raw_rpc_id: raw_rpc_id.clone(),
                method: method.to_string(),
                thread_id,
                prompt_id: prompt_id.clone(),
                params: params.clone(),
            };
            let event = EngineEvent::PermissionRequested {
                permission_id: permission_id.clone(),
                prompt_id,
                session_id,
                tool_name,
                input: params.clone(),
                decision_reason,
                blocked_path: None,
                options: if default_tool == "commandExecution" {
                    command_approval_options(params)
                } else {
                    file_change_approval_options(params)
                },
            };
            Some((permission_id, record, event))
        }
        "item/tool/requestUserInput" => {
            let request_id = str_any(params, &["requestId", "itemId", "callId"])
                .unwrap_or_else(|| format!("codex-input-{}", rpc_id_display(raw_rpc_id)));
            let tool_call_id = str_any(params, &["itemId", "callId"]);
            let questions = params
                .get("questions")
                .cloned()
                .unwrap_or_else(|| json!([]));
            let record = PendingCodexServerRequest {
                raw_rpc_id: raw_rpc_id.clone(),
                method: method.to_string(),
                thread_id,
                prompt_id: prompt_id.clone(),
                params: params.clone(),
            };
            let event = EngineEvent::QuestionRequested {
                request_id: request_id.clone(),
                prompt_id,
                session_id,
                tool_call_id,
                questions,
            };
            Some((request_id, record, event))
        }
        "mcpServer/elicitation/request" if is_answerable_mcp_tool_approval(params) => {
            let permission_id = format!("codex-mcp-elicitation-{}", rpc_id_display(raw_rpc_id));
            let meta = params.get("_meta");
            let record = PendingCodexServerRequest {
                raw_rpc_id: raw_rpc_id.clone(),
                method: method.to_string(),
                thread_id,
                prompt_id: prompt_id.clone(),
                params: params.clone(),
            };
            let event = EngineEvent::PermissionRequested {
                permission_id: permission_id.clone(),
                prompt_id,
                session_id,
                tool_name: mcp_tool_approval_title(params),
                input: params.clone(),
                decision_reason: str_any(params, &["message"]),
                blocked_path: None,
                options: mcp_tool_approval_permission_options(meta),
            };
            Some((permission_id, record, event))
        }
        "mcpServer/elicitation/request" if is_form_mcp_elicitation(params) => {
            let request_id = format!("codex-mcp-form-{}", rpc_id_display(raw_rpc_id));
            let tool_call_id = str_any(params, &["elicitationId", "callId", "itemId"]);
            let message = str_any(params, &["message"])
                .unwrap_or_else(|| "Agent requested user input".to_string());
            let requested_schema = params
                .get("requestedSchema")
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            let record = PendingCodexServerRequest {
                raw_rpc_id: raw_rpc_id.clone(),
                method: method.to_string(),
                thread_id,
                prompt_id: prompt_id.clone(),
                params: params.clone(),
            };
            let event = EngineEvent::QuestionRequested {
                request_id: request_id.clone(),
                prompt_id,
                session_id,
                tool_call_id,
                questions: json!({
                    "elicitationForm": true,
                    "message": message,
                    "requestedSchema": requested_schema,
                }),
            };
            Some((request_id, record, event))
        }
        _ => None,
    }
}

fn is_form_mcp_elicitation(params: &Value) -> bool {
    if params.get("mode").and_then(Value::as_str) != Some("form") {
        return false;
    }
    params
        .get("requestedSchema")
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .is_some_and(|properties| !properties.is_empty())
}

/// Formats structured user answers into Codex `ToolRequestUserInputResponse` (`{ "answers": { id: { "answers": [...] } } }`)
/// or MCP form elicitation response (`{ "action": "accept" | "cancel", "content"?: ... }`).
pub fn build_codex_question_result(
    pending: &PendingCodexServerRequest,
    answers: &Value,
    cancelled: bool,
) -> Value {
    if pending.method == "mcpServer/elicitation/request" {
        if cancelled {
            return json!({ "action": "cancel" });
        }
        let content = if answers.is_object() {
            answers.clone()
        } else {
            json!({})
        };
        return json!({ "action": "accept", "content": content });
    }
    if cancelled {
        return json!({ "answers": {} });
    }
    let source = answers.get("answers").unwrap_or(answers);
    if let Some(obj) = source.as_object() {
        let mut normalized = serde_json::Map::new();
        for (key, val) in obj {
            let list = match val {
                Value::Object(inner) if inner.contains_key("answers") => {
                    inner.get("answers").cloned().unwrap_or_else(|| json!([]))
                }
                Value::Array(arr) => Value::Array(arr.clone()),
                Value::String(s) if !s.trim().is_empty() => json!([s]),
                _ => json!([]),
            };
            normalized.insert(key.clone(), json!({ "answers": list }));
        }
        return json!({ "answers": Value::Object(normalized) });
    }
    json!({ "answers": synthesize_default_user_input_answers(&pending.params) })
}

/// Builds the JSON-RPC 2.0 `result` payload answering a pending Codex `ServerRequest`
/// together with a normalized behavior label for `EngineEvent::PermissionResolved`.
pub fn build_codex_server_request_result(
    pending: &PendingCodexServerRequest,
    decision: &EnginePermissionDecision,
) -> (Value, String) {
    if pending.method == "mcpServer/elicitation/request" {
        return mcp_tool_approval_elicitation_result(decision);
    }

    if pending.method == "item/tool/requestUserInput" {
        if !decision.approved || decision.interrupt {
            return (json!({ "answers": {} }), "decline".to_string());
        }
        let result = match decision.updated_input {
            Some(ref input) => build_codex_question_result(pending, input, false),
            None => json!({ "answers": synthesize_default_user_input_answers(&pending.params) }),
        };
        return (result, "accept".to_string());
    }

    if let Some(index) = decision
        .option_id
        .as_deref()
        .and_then(|id| id.strip_prefix(CODEX_COMMAND_PREFIX_OPTION_PREFIX))
    {
        let advertised = (!decision.interrupt
            && decision.approved
            && pending.method == "item/commandExecution/requestApproval")
            .then(|| index.parse::<usize>().ok())
            .flatten()
            .and_then(|i| pending.params.get("availableDecisions")?.get(i))
            .filter(|value| execpolicy_amendment_prefix(value).is_some());
        return match advertised {
            Some(rule) => (json!({ "decision": rule }), "accept".to_string()),
            None => (json!({ "decision": "cancel" }), "cancel".to_string()),
        };
    }

    let codex_decision = if decision.interrupt {
        "cancel"
    } else {
        match decision.option_id.as_deref() {
            Some("acceptForSession" | "allow_always") => "acceptForSession",
            Some("accept" | "allow" | "allow_once") => "accept",
            Some("cancel") => "cancel",
            Some("decline" | "deny" | "reject" | "reject_once" | "reject_always") => "decline",
            _ if decision.approved => "accept",
            _ => "decline",
        }
    };

    (
        json!({ "decision": codex_decision }),
        codex_decision.to_string(),
    )
}

fn synthesize_default_user_input_answers(params: &Value) -> Value {
    let mut map = serde_json::Map::new();
    if let Some(questions) = params.get("questions").and_then(Value::as_array) {
        for q in questions {
            let Some(qid) = str_any(q, &["id", "question"]) else {
                continue;
            };
            let first_opt = q
                .get("options")
                .and_then(Value::as_array)
                .and_then(|opts| opts.first())
                .and_then(|o| str_any(o, &["label", "value"]));
            let answer_list = match first_opt {
                Some(label) => json!([label]),
                None => json!([]),
            };
            map.insert(qid, json!({ "answers": answer_list }));
        }
    }
    Value::Object(map)
}

fn extract_agent_message_text(item: &Value) -> Option<String> {
    if let Some(text) = str_any(item, &["text"]) {
        return Some(text);
    }
    let parts = item.get("content").and_then(Value::as_array)?;
    let joined: String = parts
        .iter()
        .filter_map(|p| p.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("");
    (!joined.trim().is_empty()).then_some(joined)
}

fn parse_codex_usage_bucket(
    bucket: &Value,
) -> (Option<u64>, Option<u64>, Option<u64>, Option<u64>) {
    let raw_input = bucket
        .get("inputTokens")
        .or_else(|| bucket.get("input_tokens"))
        .and_then(Value::as_u64);
    let output_tokens = bucket
        .get("outputTokens")
        .or_else(|| bucket.get("output_tokens"))
        .and_then(Value::as_u64);
    let cache_read_tokens = bucket
        .get("cachedInputTokens")
        .or_else(|| bucket.get("cached_input_tokens"))
        .or_else(|| bucket.get("cache_read_input_tokens"))
        .and_then(Value::as_u64);
    let input_includes_cached = bucket.get("cache_read_input_tokens").is_none()
        || bucket.get("cachedInputTokens").is_some()
        || bucket.get("cached_input_tokens").is_some();
    let input_tokens = raw_input.map(|raw| {
        if input_includes_cached {
            raw.saturating_sub(cache_read_tokens.unwrap_or(0))
        } else {
            raw
        }
    });
    let explicit_total = bucket
        .get("totalTokens")
        .or_else(|| bucket.get("total_tokens"))
        .and_then(Value::as_u64);
    let computed_total =
        if input_tokens.is_some() || cache_read_tokens.is_some() || output_tokens.is_some() {
            let sum = input_tokens.unwrap_or(0)
                + cache_read_tokens.unwrap_or(0)
                + output_tokens.unwrap_or(0);
            (sum > 0).then_some(sum)
        } else {
            None
        };
    (
        input_tokens,
        output_tokens,
        cache_read_tokens,
        explicit_total.filter(|&t| t > 0).or(computed_total),
    )
}

fn parse_codex_usage_event(
    params: &Value,
    prompt_id: Option<String>,
    session_id: Option<String>,
    is_turn_completed: bool,
) -> Option<EngineEvent> {
    let token_usage = params
        .get("tokenUsage")
        .or_else(|| params.get("turn").and_then(|t| t.get("usage")))
        .or_else(|| params.get("usage"))?;
    let total_obj = token_usage.get("total").filter(|v| v.is_object());
    let last_obj = token_usage.get("last").filter(|v| v.is_object());
    let spend_bucket = total_obj.or(last_obj).unwrap_or(token_usage);

    let (input_tokens, output_tokens, cache_read_tokens, spend_total) =
        parse_codex_usage_bucket(spend_bucket);
    let context_used = if let Some(last) = last_obj {
        parse_codex_usage_bucket(last).3
    } else if total_obj.is_none() && !is_turn_completed {
        spend_total
    } else {
        None
    };
    let is_turn_summary = is_turn_completed || (total_obj.is_some() && last_obj.is_none());
    let context_window = token_usage
        .get("modelContextWindow")
        .or_else(|| spend_bucket.get("contextWindow"))
        .or_else(|| {
            last_obj
                .and_then(|l| l.get("contextWindow"))
                .or_else(|| token_usage.get("contextWindow"))
        })
        .and_then(Value::as_u64);

    if input_tokens.is_none()
        && output_tokens.is_none()
        && cache_read_tokens.is_none()
        && context_window.is_none()
    {
        return None;
    }

    let context_estimated = if last_obj.is_some() && context_used.is_some() {
        Some(false)
    } else if context_used.is_some() {
        Some(true)
    } else {
        None
    };

    Some(EngineEvent::UsageUpdated {
        prompt_id,
        session_id,
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens: None,
        cost_usd: None,
        context_used,
        context_window,
        context_estimated,
        context_categories: Vec::new(),
        is_turn_summary,
        model: nested_or_str(params, "turn", "model", "model"),
    })
}

#[cfg(test)]
mod codex_model_effort_tests {
    use super::*;

    #[test]
    fn parse_codex_models_response_extracts_supported_efforts_and_cursor() {
        let payload = json!({
            "data": [
                {
                    "id": "gpt-5.6-sol",
                    "displayName": "GPT-5.6 Sol",
                    "isDefault": true,
                    "defaultReasoningEffort": "high",
                    "supportedReasoningEfforts": [
                        { "reasoningEffort": "low", "description": "Fast" },
                        { "reasoningEffort": "medium" },
                        { "reasoningEffort": "high" },
                        { "reasoningEffort": "xhigh" },
                        { "reasoningEffort": "max", "description": "Deepest standard" },
                        { "reasoningEffort": "ultra", "description": "Maximum compute" },
                        { "reasoningEffort": "persistent", "description": "Long-horizon persistence" }
                    ],
                    "serviceTiers": [
                        { "id": "fast", "name": "Fast" },
                        { "id": "ultrafast", "name": "Ultrafast", "description": "Lowest latency" }
                    ],
                    "defaultServiceTier": "fast"
                }
            ],
            "nextCursor": "page-2"
        });
        let models = parse_codex_models_response(&payload);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "gpt-5.6-sol");
        assert_eq!(models[0].default_effort.as_deref(), Some("high"));
        assert_eq!(models[0].default_service_tier.as_deref(), Some("fast"));
        let pairs: Vec<(&str, &str)> = models[0]
            .supported_efforts
            .iter()
            .map(|c| (c.id.as_str(), c.label.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("low", "Low"),
                ("medium", "Medium"),
                ("high", "High"),
                ("xhigh", "Extra High"),
                ("max", "Max"),
                ("ultra", "Ultra"),
                ("persistent", "Persistent"),
            ]
        );
        let tiers: Vec<(&str, &str)> = models[0]
            .service_tiers
            .iter()
            .map(|c| (c.id.as_str(), c.label.as_str()))
            .collect();
        assert_eq!(
            tiers,
            vec![
                ("default", "Standard"),
                ("fast", "Fast"),
                ("ultrafast", "Ultrafast"),
            ]
        );
        assert_eq!(
            codex_models_next_cursor(&payload).as_deref(),
            Some("page-2")
        );
    }
}

mod notifications;
pub use notifications::*;
