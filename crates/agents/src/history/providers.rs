use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use api_types::AgentKind;

use super::{
    AgentHistoryError, ImportedAgentMessage, ImportedAgentMessageMetadata,
    ImportedAgentMessageRole, ImportedAgentSession,
    common::{
        content_from_blocks, content_from_value, history_file_session_id, json_preview,
        message_metadata, parse_json_history, parse_json_value, parse_jsonl_values,
        parse_timestamp_string, role_from_value, string_at_any, timestamp_from_value,
        title_from_content,
    },
};

pub(super) fn parse_pi_session(
    path: &Path,
    raw: &str,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let values = parse_jsonl_values(path, raw)?;
    let header = values
        .iter()
        .find(|value| value.get("type").and_then(serde_json::Value::as_str) == Some("session"));
    let session_id = header
        .and_then(|value| string_at_any(value, &["id", "session_id"]))
        .unwrap_or_else(|| history_file_session_id(path));
    let workspace_path = header
        .and_then(|value| string_at_any(value, &["cwd", "workspace_path"]))
        .map(PathBuf::from);
    let mut messages = Vec::new();
    for (index, value) in values.iter().enumerate() {
        match value.get("type").and_then(serde_json::Value::as_str) {
            Some("message") => {
                let Some(message) = value.get("message") else {
                    continue;
                };
                let Some(content) = content_from_value(message) else {
                    continue;
                };
                messages.push(ImportedAgentMessage {
                    role: role_from_value(message),
                    content,
                    created_at: timestamp_from_value(AgentKind::Pi, value)
                        .or_else(|| timestamp_from_value(AgentKind::Pi, message)),
                    metadata: message_metadata(AgentKind::Pi, message),
                });
            }
            Some("bash_execution") => {
                messages.extend(pi_bash_execution_messages(value, index));
            }
            _ => {}
        }
    }
    Ok((!messages.is_empty())
        .then(|| ImportedAgentSession {
            source_agent: AgentKind::Pi,
            external_session_id: session_id,
            title: messages
                .iter()
                .find(|message| message.role == ImportedAgentMessageRole::User)
                .map(|message| title_from_content(&message.content)),
            workspace_path,
            messages,
            raw_source_path: Some(path.to_path_buf()),
        })
        .into_iter()
        .collect())
}

pub(super) fn parse_omp_session(
    path: &Path,
    raw: &str,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let mut sessions = parse_pi_session(path, raw)?;
    let values = parse_jsonl_values(path, raw)?;
    let title = values.iter().find_map(|value| {
        (value.get("type").and_then(serde_json::Value::as_str) == Some("title"))
            .then(|| string_at_any(value, &["title"]))
            .flatten()
            .filter(|title| !title.trim().is_empty())
    });
    for session in &mut sessions {
        session.source_agent = AgentKind::Omp;
        if let Some(title) = title.clone() {
            session.title = Some(title);
        }
    }
    Ok(sessions)
}

fn pi_bash_execution_messages(
    value: &serde_json::Value,
    index: usize,
) -> Vec<ImportedAgentMessage> {
    let command = value
        .get("command")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let output = value
        .get("output")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let exit_code = value
        .get("exitCode")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    let created_at = timestamp_from_value(AgentKind::Pi, value);
    let tool_call_id = value
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(|id| format!("bash-{id}"))
        .unwrap_or_else(|| format!("bash-{index}"));
    vec![
        ImportedAgentMessage {
            role: ImportedAgentMessageRole::Tool,
            content: format!("[tool: bash]\ninput: {command}"),
            created_at,
            metadata: ImportedAgentMessageMetadata {
                kind: Some("tool_call".to_string()),
                tool_call_id: Some(tool_call_id.clone()),
                tool_name: Some("bash".to_string()),
                raw_input: Some(serde_json::json!({ "command": command })),
                ..Default::default()
            },
        },
        ImportedAgentMessage {
            role: ImportedAgentMessageRole::Tool,
            content: output.to_string(),
            created_at,
            metadata: ImportedAgentMessageMetadata {
                kind: Some("tool_result".to_string()),
                tool_call_id: Some(tool_call_id),
                tool_name: Some("bash".to_string()),
                tool_status: Some(
                    if exit_code == 0 {
                        "completed"
                    } else {
                        "failed"
                    }
                    .to_string(),
                ),
                raw_output: Some(serde_json::Value::String(output.to_string())),
                ..Default::default()
            },
        },
    ]
}

pub(super) fn parse_gemini_chat(
    path: &Path,
    raw: &str,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let value = parse_json_value(path, raw)?;
    let Some(messages) = value.get("messages").and_then(serde_json::Value::as_array) else {
        return parse_json_history(AgentKind::Antigravity, path, raw);
    };
    let imported = messages
        .iter()
        .filter_map(|message| {
            let role = match message.get("type").and_then(serde_json::Value::as_str) {
                Some("gemini") | Some("assistant") => ImportedAgentMessageRole::Assistant,
                Some("user") => ImportedAgentMessageRole::User,
                _ => role_from_value(message),
            };
            Some(ImportedAgentMessage {
                role,
                content: content_from_value(message)?,
                created_at: timestamp_from_value(AgentKind::Antigravity, message),
                metadata: message_metadata(AgentKind::Antigravity, message),
            })
        })
        .collect::<Vec<_>>();
    Ok((!imported.is_empty())
        .then(|| ImportedAgentSession {
            source_agent: AgentKind::Antigravity,
            external_session_id: string_at_any(&value, &["sessionId", "session_id", "id"])
                .unwrap_or_else(|| history_file_session_id(path)),
            title: string_at_any(&value, &["title", "summary"]).or_else(|| {
                imported
                    .iter()
                    .find(|message| message.role == ImportedAgentMessageRole::User)
                    .map(|message| title_from_content(&message.content))
            }),
            workspace_path: string_at_any(&value, &["cwd", "workspace", "workspace_path"])
                .map(PathBuf::from),
            messages: imported,
            raw_source_path: Some(path.to_path_buf()),
        })
        .into_iter()
        .collect())
}

pub(super) fn parse_gemini_jsonl_chat(
    path: &Path,
    raw: &str,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let values = parse_jsonl_values(path, raw)?;
    let mut root = serde_json::Map::new();
    let mut messages = Vec::<serde_json::Value>::new();
    let mut indexes = HashMap::<String, usize>::new();
    for value in values {
        let Some(object) = value.as_object() else {
            continue;
        };
        for key in [
            "kind",
            "sessionId",
            "projectHash",
            "startTime",
            "lastUpdated",
            "cwd",
        ] {
            if let Some(field) = object.get(key)
                && (key == "lastUpdated" || !root.contains_key(key))
            {
                root.insert(key.to_string(), field.clone());
            }
        }
        if object
            .get("type")
            .and_then(serde_json::Value::as_str)
            .is_none()
        {
            continue;
        }
        if let Some(id) = object.get("id").and_then(serde_json::Value::as_str) {
            if let Some(index) = indexes.get(id).copied()
                && let (Some(existing), Some(update)) =
                    (messages[index].as_object_mut(), value.as_object())
            {
                existing.extend(update.clone());
                continue;
            }
            indexes.insert(id.to_string(), messages.len());
        }
        messages.push(value);
    }
    root.insert("messages".to_string(), serde_json::Value::Array(messages));
    let document = serde_json::to_string(&root).map_err(|error| AgentHistoryError::Parse {
        path: path.to_path_buf(),
        error: error.to_string(),
    })?;
    parse_gemini_chat(path, &document)
}

pub(super) fn parse_cline_task(
    path: &Path,
    raw: &str,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let mut sessions = parse_json_history(AgentKind::Cline, path, raw)?;
    let session_id = path
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| history_file_session_id(path));
    for session in &mut sessions {
        session.external_session_id.clone_from(&session_id);
    }
    Ok(sessions)
}

pub(super) fn kimi_message(
    value: &serde_json::Value,
) -> Option<(ImportedAgentMessageRole, String)> {
    match value.get("type").and_then(serde_json::Value::as_str)? {
        "turn.prompt" => {
            let content = content_from_blocks(value.get("input")?)?;
            Some((ImportedAgentMessageRole::User, content))
        }
        "context.append_loop_event" => {
            let event = value.get("event")?;
            match event.get("type").and_then(serde_json::Value::as_str)? {
                "content.part" => {
                    let part = event.get("part")?;
                    let part_type = part.get("type").and_then(serde_json::Value::as_str)?;
                    let text = match part_type {
                        "text" => part.get("text"),
                        "think" => part.get("think"),
                        _ => None,
                    }
                    .and_then(serde_json::Value::as_str)?
                    .trim();
                    (!text.is_empty()).then(|| {
                        let content = if part_type == "think" {
                            format!("[reasoning]\n{text}")
                        } else {
                            text.to_string()
                        };
                        (ImportedAgentMessageRole::Assistant, content)
                    })
                }
                "tool.call" => {
                    let name = event
                        .get("name")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown");
                    let args = event.get("args").and_then(json_preview);
                    Some((
                        ImportedAgentMessageRole::Tool,
                        format!(
                            "[tool: {name}]{}",
                            args.map(|value| format!("\ninput: {value}"))
                                .unwrap_or_default()
                        ),
                    ))
                }
                "tool.result" => {
                    let id = event
                        .get("toolCallId")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown");
                    let output = event
                        .pointer("/result/output")
                        .and_then(json_preview)
                        .unwrap_or_default();
                    Some((
                        ImportedAgentMessageRole::Tool,
                        format!("[tool result: {id}]\n{output}"),
                    ))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

pub(super) fn grok_message(
    value: &serde_json::Value,
) -> Option<(ImportedAgentMessageRole, String)> {
    let update = value.pointer("/params/update")?;
    let kind = update
        .get("sessionUpdate")
        .and_then(serde_json::Value::as_str)?;
    if kind == "user_message_chunk"
        && update
            .pointer("/_meta/hideFromScrollback")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    {
        return None;
    }
    match kind {
        "user_message_chunk" | "agent_message_chunk" | "agent_thought_chunk" => {
            let text = update
                .pointer("/content/text")
                .and_then(serde_json::Value::as_str)?
                .trim();
            if text.is_empty() {
                return None;
            }
            let role = if kind == "user_message_chunk" {
                ImportedAgentMessageRole::User
            } else {
                ImportedAgentMessageRole::Assistant
            };
            let content = if kind == "agent_thought_chunk" {
                format!("[reasoning]\n{text}")
            } else {
                text.to_string()
            };
            Some((role, content))
        }
        "tool_call" => {
            let name = update
                .pointer("/_meta/x.ai~1tool/name")
                .or_else(|| update.get("title"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            let input = update.get("rawInput").and_then(json_preview);
            Some((
                ImportedAgentMessageRole::Tool,
                format!(
                    "[tool: {name}]{}",
                    input
                        .map(|value| format!("\ninput: {value}"))
                        .unwrap_or_default()
                ),
            ))
        }
        "tool_call_update" => {
            let id = update
                .get("toolCallId")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            let status = update
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("updated");
            let output = update
                .get("rawOutput")
                .or_else(|| update.get("content"))
                .and_then(json_preview);
            Some((
                ImportedAgentMessageRole::Tool,
                format!(
                    "[tool result: {id}] {status}{}",
                    output.map(|value| format!("\n{value}")).unwrap_or_default()
                ),
            ))
        }
        _ => None,
    }
}

pub(super) fn apply_grok_summary(session: &mut ImportedAgentSession) -> bool {
    let Some(session_dir) = session
        .raw_source_path
        .as_ref()
        .and_then(|path| path.parent())
    else {
        return true;
    };
    let Ok(raw) = std::fs::read_to_string(session_dir.join("summary.json")) else {
        return true;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return true;
    };
    if value
        .get("session_kind")
        .and_then(serde_json::Value::as_str)
        == Some("subagent")
    {
        return false;
    }
    if session.workspace_path.is_none() {
        session.workspace_path = value
            .pointer("/info/cwd")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
    }
    if let Some(title) = string_at_any(&value, &["generated_title", "session_summary"]) {
        session.title = Some(title);
    }
    if session
        .messages
        .iter()
        .all(|message| message.created_at.is_none())
    {
        let created = value
            .get("created_at")
            .and_then(serde_json::Value::as_str)
            .and_then(parse_timestamp_string);
        let updated = value
            .get("updated_at")
            .and_then(serde_json::Value::as_str)
            .and_then(parse_timestamp_string);
        if let Some(timestamp) = updated.or(created) {
            for message in &mut session.messages {
                message.created_at = Some(timestamp);
            }
        }
    }
    true
}

pub(super) fn apply_grok_ask_answers(session: &mut ImportedAgentSession) {
    let Some(session_dir) = session
        .raw_source_path
        .as_ref()
        .and_then(|path| path.parent())
    else {
        return;
    };
    let ask_ids = session
        .messages
        .iter()
        .filter(|message| {
            message.metadata.kind.as_deref() == Some("tool_call")
                && message.metadata.tool_name.as_deref() == Some("ask_user_question")
        })
        .filter_map(|message| message.metadata.tool_call_id.clone())
        .collect::<BTreeSet<_>>();
    if ask_ids.is_empty() {
        return;
    }
    let answers = read_grok_ask_answers(&session_dir.join("chat_history.jsonl"), &ask_ids);
    if answers.is_empty() {
        return;
    }
    let mut filled = BTreeSet::new();
    for message in &mut session.messages {
        if message.metadata.kind.as_deref() != Some("tool_result") {
            continue;
        }
        let Some(id) = message.metadata.tool_call_id.as_deref() else {
            continue;
        };
        let Some(envelope) = answers.get(id) else {
            continue;
        };
        message.content = envelope.clone();
        message.metadata.tool_status = Some("completed".to_string());
        message.metadata.raw_output = serde_json::from_str(envelope).ok();
        filled.insert(id.to_string());
    }
    let mut extras = Vec::new();
    for (index, message) in session.messages.iter().enumerate() {
        if message.metadata.kind.as_deref() != Some("tool_call") {
            continue;
        }
        let Some(id) = message.metadata.tool_call_id.clone() else {
            continue;
        };
        if filled.contains(&id) {
            continue;
        }
        let Some(envelope) = answers.get(&id) else {
            continue;
        };
        extras.push((
            index + 1,
            ImportedAgentMessage {
                role: ImportedAgentMessageRole::Tool,
                content: envelope.clone(),
                created_at: message.created_at,
                metadata: ImportedAgentMessageMetadata {
                    kind: Some("tool_result".to_string()),
                    tool_call_id: Some(id),
                    tool_name: message.metadata.tool_name.clone(),
                    tool_status: Some("completed".to_string()),
                    raw_output: serde_json::from_str(envelope).ok(),
                    ..Default::default()
                },
            },
        ));
    }
    for (offset, (index, extra)) in extras.into_iter().enumerate() {
        session.messages.insert(index + offset, extra);
    }
}

fn read_grok_ask_answers(path: &Path, ask_ids: &BTreeSet<String>) -> BTreeMap<String, String> {
    let mut answers = BTreeMap::new();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return answers;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        if value.get("type").and_then(serde_json::Value::as_str) != Some("tool_result") {
            continue;
        }
        let Some(id) = value
            .get("tool_call_id")
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        if !ask_ids.contains(id) {
            continue;
        }
        let content = value
            .get("content")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        if let Some(envelope) = grok_history_answer_to_envelope(content) {
            answers.insert(id.to_string(), envelope.to_string());
        }
    }
    answers
}

fn grok_history_answer_to_envelope(content: &str) -> Option<serde_json::Value> {
    let content = content.trim();
    if content.starts_with("The user has indicated they have provided enough answers")
        || content.contains("(No answer provided)")
    {
        return Some(serde_json::json!({ "answers": [], "declined": true }));
    }
    if !content.starts_with("User has answered your questions:") {
        return None;
    }
    let tokens: Vec<&str> = content.split('"').collect();
    let mut answers = Vec::new();
    let mut index = 1;
    while index + 2 < tokens.len() {
        if tokens[index + 1] != "=" {
            break;
        }
        let selected = tokens[index + 2]
            .split(", ")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        answers.push(serde_json::json!({
            "header": "",
            "question": tokens[index],
            "selected": selected,
        }));
        index += 4;
    }
    (!answers.is_empty()).then(|| serde_json::json!({ "answers": answers, "declined": false }))
}

pub(super) fn apply_kimi_workspace(
    root: &Path,
    session: &mut ImportedAgentSession,
    cache: &mut Option<BTreeMap<String, PathBuf>>,
) {
    let workspaces = cache.get_or_insert_with(|| {
        let Some(home) = root.parent() else {
            return BTreeMap::new();
        };
        let Ok(raw) = std::fs::read_to_string(home.join("session_index.jsonl")) else {
            return BTreeMap::new();
        };
        raw.lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter_map(|value| {
                let id = value.get("sessionId")?.as_str()?.to_string();
                let work_dir = value.get("workDir")?.as_str()?.trim().to_string();
                (!work_dir.is_empty()).then_some((id, PathBuf::from(work_dir)))
            })
            .collect()
    });
    if let Some(workspace) = workspaces.get(&session.external_session_id) {
        session.workspace_path = Some(workspace.clone());
    }
}
