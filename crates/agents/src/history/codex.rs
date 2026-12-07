use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use api_types::AgentKind;

use super::{
    AgentHistoryError, ImportedAgentMessage, ImportedAgentMessageRole, ImportedAgentSession,
    common::{
        block_text, content_from_value, history_file_session_id, imported_session_from_value,
        json_preview, message_metadata, role_from_value, string_at_any, timestamp_from_value,
        title_from_content,
    },
    jsonl,
};

pub(super) fn parse_codex_rollout(
    path: &Path,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let mut session_id = None;
    let mut workspace_path = None;
    let mut session_timestamp = None;
    let mut messages = Vec::new();
    jsonl::for_each_jsonl_value(path, |value| {
        let envelope = value.get("type").and_then(serde_json::Value::as_str);
        if envelope == Some("session_meta")
            && let Some(payload) = value.get("payload")
        {
            if session_id.is_none() {
                session_id = string_at_any(payload, &["id", "session_id"]);
            }
            if workspace_path.is_none() {
                workspace_path =
                    string_at_any(payload, &["cwd", "workspace_path"]).map(PathBuf::from);
            }
            if session_timestamp.is_none() {
                session_timestamp = timestamp_from_value(AgentKind::Codex, payload)
                    .or_else(|| timestamp_from_value(AgentKind::Codex, &value));
            }
        }
        let Some(payload) = value.get("payload") else {
            return Ok(());
        };
        let parsed = match envelope {
            Some("response_item") => codex_response_item(payload),
            Some("event_msg") => {
                let parsed = codex_event_message(payload);
                match &parsed {
                    Some((role, content))
                        if is_codex_display_event(payload)
                            && messages.iter().any(|message: &ImportedAgentMessage| {
                                message.role == *role
                                    && message.content.trim() == content.as_str().trim()
                            }) =>
                    {
                        None
                    }
                    _ => parsed,
                }
            }
            _ => None,
        };
        if let Some((role, content)) = parsed {
            if role == ImportedAgentMessageRole::User && is_codex_hidden_user_text(&content) {
                return Ok(());
            }
            if messages.len() < jsonl::MAX_HISTORY_MESSAGES {
                messages.push(ImportedAgentMessage {
                    role,
                    content: jsonl::cap_history_text(content),
                    created_at: timestamp_from_value(AgentKind::Codex, &value)
                        .or_else(|| timestamp_from_value(AgentKind::Codex, payload)),
                    metadata: message_metadata(AgentKind::Codex, payload),
                });
            }
        }
        Ok(())
    })?;
    if messages.is_empty() {
        let mut sessions = Vec::new();
        jsonl::for_each_jsonl_value(path, |value| {
            if let Some(record) = imported_session_from_value(AgentKind::Codex, path, &value) {
                sessions.push(record);
            }
            Ok(())
        })?;
        return Ok(sessions);
    }
    if messages.iter().all(|message| message.created_at.is_none())
        && let Some(timestamp) = session_timestamp
    {
        for message in &mut messages {
            message.created_at = Some(timestamp);
        }
    }
    Ok(vec![ImportedAgentSession {
        source_agent: AgentKind::Codex,
        external_session_id: session_id.unwrap_or_else(|| history_file_session_id(path)),
        title: messages
            .iter()
            .find(|message| message.role == ImportedAgentMessageRole::User)
            .map(|message| codex_title_from_content(&message.content)),
        workspace_path,
        messages,
        raw_source_path: Some(path.to_path_buf()),
    }])
}

fn is_codex_display_event(payload: &serde_json::Value) -> bool {
    matches!(
        payload.get("type").and_then(serde_json::Value::as_str),
        Some("user_message" | "agent_message")
    )
}

/// Codex desktop hides these user-role items; Dimo must not re-import them
/// as the user's real prompt. Includes the host-history prefix Dimo used to
/// prepend on cold start, including Windows `\r\n` copies of that blob.
pub(crate) fn is_codex_hidden_user_text(content: &str) -> bool {
    is_codex_injected_context(content) || is_host_history_prompt(content)
}

fn is_host_history_prompt(content: &str) -> bool {
    normalize_history_newlines(content)
        .trim_start()
        .starts_with("Previous conversation:")
}

fn normalize_history_newlines(content: &str) -> String {
    content.replace("\r\n", "\n").replace('\r', "\n")
}

fn is_codex_injected_context(content: &str) -> bool {
    let content = normalize_history_newlines(content);
    let content = content.trim_start();
    [
        "<recommended_plugins>",
        "# AGENTS.md instructions for ",
        "<environment_context>",
        "<permissions instructions>",
        "<app-context>",
        "<skills_instructions>",
        "<apps_instructions>",
        "<plugins_instructions>",
        "Previous conversation:",
    ]
    .iter()
    .any(|prefix| content.starts_with(prefix))
}

fn codex_visible_user_content(payload: &serde_json::Value) -> Option<String> {
    if let Some(items) = payload.get("content").and_then(serde_json::Value::as_array) {
        let parts = items
            .iter()
            .filter_map(block_text)
            .filter(|text| !is_codex_hidden_user_text(text))
            .map(|text| normalize_history_newlines(&text))
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>();
        return (!parts.is_empty()).then(|| parts.join("\n"));
    }
    let content = content_from_value(payload)?;
    let content = normalize_history_newlines(&content);
    (!is_codex_hidden_user_text(&content)).then_some(content)
}

fn codex_title_from_content(content: &str) -> String {
    let content = content
        .split_once("## My request:")
        .map(|(_, request)| request.trim_start())
        .filter(|request| !request.is_empty())
        .unwrap_or(content);
    title_from_content(content)
}

fn codex_response_item(payload: &serde_json::Value) -> Option<(ImportedAgentMessageRole, String)> {
    match payload.get("type").and_then(serde_json::Value::as_str)? {
        "message" => {
            let role = role_from_value(payload);
            let content = if role == ImportedAgentMessageRole::User {
                codex_visible_user_content(payload)?
            } else {
                content_from_value(payload)?
            };
            Some((role, content))
        }
        "function_call" => Some((
            ImportedAgentMessageRole::Tool,
            format!(
                "[tool: {}]\ninput: {}",
                payload
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown"),
                payload
                    .get("arguments")
                    .and_then(json_preview)
                    .unwrap_or_default()
            ),
        )),
        "function_call_output" => Some((
            ImportedAgentMessageRole::Tool,
            format!(
                "[tool result: {}]\n{}",
                payload
                    .get("call_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown"),
                payload
                    .get("output")
                    .and_then(json_preview)
                    .unwrap_or_default()
            ),
        )),
        _ => None,
    }
}

fn codex_event_message(payload: &serde_json::Value) -> Option<(ImportedAgentMessageRole, String)> {
    let role = match payload.get("type").and_then(serde_json::Value::as_str)? {
        "user_message" => ImportedAgentMessageRole::User,
        "agent_message" | "agent_reasoning" => ImportedAgentMessageRole::Assistant,
        _ => return None,
    };
    let content = string_at_any(payload, &["message", "text", "content"])?;
    if role == ImportedAgentMessageRole::User && is_codex_hidden_user_text(&content) {
        return None;
    }
    Some((role, content))
}

pub(super) fn apply_codex_session_index_title(
    session: &mut ImportedAgentSession,
    titles: &mut BTreeMap<PathBuf, BTreeMap<String, String>>,
) {
    let Some(index_path) = session
        .raw_source_path
        .as_ref()
        .and_then(|path| codex_session_index_path(path))
    else {
        return;
    };
    let index = titles
        .entry(index_path.clone())
        .or_insert_with(|| load_codex_session_index(&index_path));
    if let Some(title) = index.get(&session.external_session_id) {
        session.title = Some(title.clone());
    }
}

fn codex_session_index_path(rollout: &Path) -> Option<PathBuf> {
    for ancestor in rollout.ancestors() {
        let name = ancestor.file_name()?.to_str()?;
        if name == "sessions" || name == "archived_sessions" {
            return Some(ancestor.parent()?.join("session_index.jsonl"));
        }
    }
    None
}

fn load_codex_session_index(path: &Path) -> BTreeMap<String, String> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let mut titles = BTreeMap::new();
    for line in raw.lines() {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let Some(id) = value.get("id").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(title) = value
            .get("thread_name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|title| !title.is_empty())
        else {
            continue;
        };
        titles.insert(id.to_string(), title.to_string());
    }
    titles
}
