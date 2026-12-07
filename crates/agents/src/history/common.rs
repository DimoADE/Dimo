use std::path::{Path, PathBuf};

use api_types::AgentKind;
use chrono::{DateTime, NaiveDateTime, Utc};

use super::{
    AgentHistoryError, ImportedAgentMessage, ImportedAgentMessageMetadata,
    ImportedAgentMessageRole, ImportedAgentSession, providers,
};

pub(super) fn parse_jsonl_values(
    path: &Path,
    raw: &str,
) -> Result<Vec<serde_json::Value>, AgentHistoryError> {
    raw.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            serde_json::from_str(line.trim()).map_err(|error| AgentHistoryError::Parse {
                path: path.to_path_buf(),
                error: format!("line {}: {error}", index + 1),
            })
        })
        .collect()
}

pub(super) fn parse_json_value(
    path: &Path,
    raw: &str,
) -> Result<serde_json::Value, AgentHistoryError> {
    serde_json::from_str(raw).map_err(|error| AgentHistoryError::Parse {
        path: path.to_path_buf(),
        error: error.to_string(),
    })
}

pub(super) fn history_file_session_id(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("unknown")
        .to_string()
}

pub(super) fn parse_jsonl_history(
    agent_type: AgentKind,
    path: &Path,
    raw: &str,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let mut sessions = Vec::new();
    for (index, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value = serde_json::from_str::<serde_json::Value>(trimmed).map_err(|error| {
            AgentHistoryError::Parse {
                path: path.to_path_buf(),
                error: format!("line {}: {error}", index + 1),
            }
        })?;
        if let Some(record) = imported_session_from_value(agent_type, path, &value) {
            sessions.push(record);
        }
    }
    Ok(sessions)
}

pub(super) fn parse_json_history(
    agent_type: AgentKind,
    path: &Path,
    raw: &str,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let value = serde_json::from_str::<serde_json::Value>(raw).map_err(|error| {
        AgentHistoryError::Parse {
            path: path.to_path_buf(),
            error: error.to_string(),
        }
    })?;

    let values = value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(&value));
    Ok(values
        .iter()
        .filter_map(|value| imported_session_from_value(agent_type, path, value))
        .collect())
}

pub(super) fn imported_session_from_value(
    agent_type: AgentKind,
    path: &Path,
    value: &serde_json::Value,
) -> Option<ImportedAgentSession> {
    let (role, content) = message_from_value(agent_type, value)?;
    let external_session_id = session_id_from_value(agent_type, path, value);
    let title = string_at_any(value, &["title", "summary"])
        .or_else(|| (role == ImportedAgentMessageRole::User).then(|| title_from_content(&content)));
    let workspace_path =
        string_at_any(value, &["cwd", "workspace", "workspace_path"]).map(PathBuf::from);
    let created_at = timestamp_from_value(agent_type, value);

    Some(ImportedAgentSession {
        source_agent: agent_type,
        external_session_id,
        title,
        workspace_path,
        messages: vec![ImportedAgentMessage {
            role,
            content,
            created_at,
            metadata: message_metadata(agent_type, value),
        }],
        raw_source_path: Some(path.to_path_buf()),
    })
}

pub(super) fn message_metadata(
    agent_type: AgentKind,
    value: &serde_json::Value,
) -> ImportedAgentMessageMetadata {
    let mut metadata = ImportedAgentMessageMetadata {
        model: string_at_any(value, &["model", "model_id"]),
        input_tokens: u32_at_any(value, &["input_tokens", "prompt_tokens"]),
        output_tokens: u32_at_any(value, &["output_tokens", "completion_tokens"]),
        cost: value
            .get("cost")
            .or_else(|| value.pointer("/usage/cost"))
            .and_then(serde_json::Value::as_f64),
        parent_session_id: string_at_any(value, &["parentSessionId", "parent_session_id"]),
        ..Default::default()
    };
    match agent_type {
        AgentKind::KimiCode => {
            if let Some(event) = value.get("event") {
                match event.get("type").and_then(serde_json::Value::as_str) {
                    Some("content.part")
                        if event
                            .pointer("/part/type")
                            .and_then(serde_json::Value::as_str)
                            == Some("think") =>
                    {
                        metadata.kind = Some("reasoning".to_string());
                    }
                    Some("tool.call") => {
                        metadata.kind = Some("tool_call".to_string());
                        metadata.tool_call_id = string_at_any(event, &["toolCallId", "id"]);
                        metadata.tool_name = string_at_any(event, &["name", "tool"]);
                        metadata.raw_input = event.get("args").cloned();
                    }
                    Some("tool.result") => {
                        metadata.kind = Some("tool_result".to_string());
                        metadata.tool_call_id = string_at_any(event, &["toolCallId", "id"]);
                        metadata.tool_status = Some("completed".to_string());
                        metadata.raw_output = event
                            .pointer("/result/output")
                            .or_else(|| event.get("result"))
                            .cloned();
                    }
                    _ => {}
                }
            }
        }
        AgentKind::Grok => {
            if let Some(update) = value.pointer("/params/update") {
                match update
                    .get("sessionUpdate")
                    .and_then(serde_json::Value::as_str)
                {
                    Some("agent_thought_chunk") => {
                        metadata.kind = Some("reasoning".to_string());
                    }
                    Some("tool_call") => {
                        metadata.kind = Some("tool_call".to_string());
                        metadata.tool_call_id = string_at_any(update, &["toolCallId", "id"]);
                        metadata.tool_name = update
                            .pointer("/_meta/x.ai~1tool/name")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string)
                            .or_else(|| string_at_any(update, &["title"]));
                        metadata.raw_input = update.get("rawInput").cloned();
                    }
                    Some("tool_call_update") => {
                        metadata.kind = Some("tool_result".to_string());
                        metadata.tool_call_id = string_at_any(update, &["toolCallId", "id"]);
                        metadata.tool_status = string_at_any(update, &["status"]);
                        metadata.raw_output = update
                            .get("rawOutput")
                            .or_else(|| update.get("content"))
                            .cloned();
                    }
                    _ => {}
                }
            }
        }
        _ => {
            let kind = string_at_any(value, &["type", "kind"]);
            if matches!(kind.as_deref(), Some("reasoning" | "thinking" | "thought")) {
                metadata.kind = Some("reasoning".to_string());
            }
            metadata.tool_call_id = string_at_any(value, &["toolCallId", "tool_call_id"]);
            metadata.tool_name = string_at_any(value, &["tool", "tool_name", "name"]);
            metadata.tool_status = string_at_any(value, &["status"]);
            metadata.raw_input = value
                .get("rawInput")
                .or_else(|| value.get("input"))
                .cloned();
            metadata.raw_output = value
                .get("rawOutput")
                .or_else(|| value.get("output"))
                .cloned();
        }
    }
    metadata
}

fn message_from_value(
    agent_type: AgentKind,
    value: &serde_json::Value,
) -> Option<(ImportedAgentMessageRole, String)> {
    match agent_type {
        AgentKind::KimiCode => providers::kimi_message(value),
        AgentKind::Grok => providers::grok_message(value),
        _ => Some((role_from_value(value), content_from_value(value)?)),
    }
}

pub(super) fn session_id_from_value(
    agent_type: AgentKind,
    path: &Path,
    value: &serde_json::Value,
) -> String {
    string_at_any(value, &["sessionId", "session_id", "conversation_id", "id"])
        .or_else(|| {
            value
                .get("params")
                .and_then(|params| string_at_any(params, &["sessionId", "session_id"]))
        })
        .or_else(|| match agent_type {
            AgentKind::KimiCode => path
                .ancestors()
                .nth(3)
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .map(str::to_string),
            AgentKind::Grok | AgentKind::DeepseekHarness => path
                .parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .map(str::to_string),
            _ => None,
        })
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("unknown")
                .to_string()
        })
}

pub(super) fn timestamp_from_value(
    agent_type: AgentKind,
    value: &serde_json::Value,
) -> Option<DateTime<Utc>> {
    if let Some(timestamp) = string_at_any(value, &["timestamp", "created_at", "createdAt"])
        .and_then(|raw| parse_timestamp_string(&raw))
    {
        return Some(timestamp);
    }
    let numeric = match agent_type {
        AgentKind::KimiCode => numeric_timestamp(value.get("time")),
        AgentKind::Grok | AgentKind::Codex => numeric_timestamp(value.get("timestamp")),
        _ => numeric_timestamp(value.get("timestamp")),
    }?;
    datetime_from_epoch(numeric)
}

pub(super) fn parse_timestamp_string(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .map(|timestamp| timestamp.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S%.f")
                .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S"))
                .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S%.f"))
                .or_else(|_| NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S"))
                .ok()
                .map(|timestamp| timestamp.and_utc())
        })
}

fn numeric_timestamp(value: Option<&serde_json::Value>) -> Option<i64> {
    let value = value?;
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|number| i64::try_from(number).ok()))
        .or_else(|| value.as_f64().map(|number| number as i64))
}

fn datetime_from_epoch(numeric: i64) -> Option<DateTime<Utc>> {
    if numeric.abs() >= 1_000_000_000_000 {
        DateTime::from_timestamp_millis(numeric)
    } else {
        DateTime::from_timestamp(numeric, 0)
    }
}

pub(super) fn title_from_content(content: &str) -> String {
    let line = content.lines().next().unwrap_or(content).trim();
    let mut chars = line.chars();
    let title = chars.by_ref().take(80).collect::<String>();
    if chars.next().is_some() {
        format!("{title}…")
    } else {
        title
    }
}

pub(super) fn json_preview(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_string)
        .or_else(|| serde_json::to_string(value).ok())
}

pub(super) fn role_from_value(value: &serde_json::Value) -> ImportedAgentMessageRole {
    let role = value
        .get("role")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            value
                .get("message")
                .and_then(|message| string_at_any(message, &["role", "type"]))
        })
        // Envelope types such as `message` are not roles. Only consult the
        // outer type after the nested message has had a chance to identify it.
        .or_else(|| {
            value
                .get("type")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
        .to_ascii_lowercase();
    match role.as_str() {
        "user" | "human" => ImportedAgentMessageRole::User,
        "assistant" | "agent" => ImportedAgentMessageRole::Assistant,
        "system" => ImportedAgentMessageRole::System,
        "tool" | "tool_result" | "tool_use" => ImportedAgentMessageRole::Tool,
        _ => ImportedAgentMessageRole::Unknown,
    }
}

pub(super) fn content_from_value(value: &serde_json::Value) -> Option<String> {
    string_at_any(value, &["content", "text", "message"])
        .or_else(|| {
            value
                .get("message")
                .and_then(|message| string_at_any(message, &["content", "text"]))
        })
        .or_else(|| {
            value
                .get("item")
                .and_then(|item| string_at_any(item, &["content", "text"]))
        })
        .or_else(|| content_from_blocks(value.get("content")?))
}

pub(super) fn content_from_blocks(value: &serde_json::Value) -> Option<String> {
    let parts = value
        .as_array()?
        .iter()
        .filter_map(block_text)
        .collect::<Vec<_>>();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

pub(super) fn block_text(item: &serde_json::Value) -> Option<String> {
    if let Some(text) =
        string_at_any(item, &["text", "content"]).filter(|text| !text.trim().is_empty())
    {
        return Some(text);
    }
    match item.get("type").and_then(serde_json::Value::as_str) {
        Some("image") | Some("image_url") => Some(image_placeholder(item)),
        _ => None,
    }
}

pub(super) fn image_placeholder(item: &serde_json::Value) -> String {
    let attachment = item.get("attachment").unwrap_or(item);
    let label = string_at_any(attachment, &["name", "mediaType", "mime_type", "mime"])
        .or_else(|| string_at_any(item, &["name", "mediaType", "mime_type", "filename"]))
        .unwrap_or_else(|| "image".to_string());
    format!("[image: {label}]")
}

pub(super) fn first_explicit_title(values: &[serde_json::Value], keys: &[&str]) -> Option<String> {
    values.iter().find_map(|value| {
        string_at_any(value, keys).filter(|title| !title.trim().is_empty() && title != "/compact")
    })
}

pub(super) fn string_at_any(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| value.get(*key))
        .find_map(|value| match value {
            serde_json::Value::String(value) => Some(value.clone()),
            serde_json::Value::Array(_) => content_from_blocks(value),
            serde_json::Value::Object(_) => None,
            serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {
                None
            }
        })
}

fn u32_at_any(value: &serde_json::Value, keys: &[&str]) -> Option<u32> {
    keys.iter()
        .find_map(|key| {
            value
                .get(*key)
                .or_else(|| value.get("usage").and_then(|usage| usage.get(*key)))
                .and_then(serde_json::Value::as_u64)
        })
        .and_then(|value| u32::try_from(value).ok())
}
