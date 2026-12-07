use std::path::{Path, PathBuf};

use api_types::AgentKind;
use chrono::{DateTime, Utc};

use super::{
    AgentHistoryError, ImportedAgentMessage, ImportedAgentMessageMetadata,
    ImportedAgentMessageRole, ImportedAgentSession,
    common::{
        content_from_blocks, first_explicit_title, history_file_session_id, image_placeholder,
        json_preview, message_metadata, parse_jsonl_history, parse_jsonl_values, role_from_value,
        string_at_any, timestamp_from_value, title_from_content,
    },
    jsonl,
    sources::expand_configured_history_path,
};

/// Derive the project path from a Claude Code session file's location.
///
/// Claude Code stores sessions under `~/.claude/projects/<encoded-path>/`.
/// The directory name encodes the filesystem path: `--` maps to `:\` (the
/// drive separator on Windows) and `-` maps to `\` (path separator). On
/// POSIX systems the first segment maps to `/`. Returns `None` when the
/// file is not inside a `projects/` directory or the encoding cannot be
/// decoded.
pub(super) fn claude_project_path_from_file(file: &Path, agent_type: AgentKind) -> Option<PathBuf> {
    if !matches!(
        agent_type,
        AgentKind::ClaudeCode | AgentKind::Codebuddy | AgentKind::Qoder
    ) {
        return None;
    }
    // Walk up from the session file looking for a "projects" ancestor.
    let current = file.parent()?;
    let mut project_dir_name = None;
    for ancestor in current.ancestors() {
        if ancestor
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| name.eq_ignore_ascii_case("projects"))
            .unwrap_or(false)
        {
            break;
        }
        project_dir_name = ancestor.file_name().and_then(|name| name.to_str());
    }
    let encoded = project_dir_name?;
    Some(decode_claude_project_dir(encoded))
}

/// Decode a Claude Code project directory name back to a filesystem path.
///
/// The encoding replaces the Windows drive separator (`C:\`) with `C--`
/// and path separators (`\`) with `-`. On POSIX the leading `/` is also
/// encoded as `-`, so `/home/user/projects` becomes `-home-user-projects`.
pub(super) fn decode_claude_project_dir(encoded: &str) -> PathBuf {
    if encoded.len() >= 2
        && encoded.as_bytes()[1] == b'-'
        && encoded.as_bytes()[0].is_ascii_alphabetic()
    {
        // Windows-style: "C--Users-18190-Documents-projects-Dimo"
        // Drive letter + "--" → "C:\" then "-" → "\"
        let drive = &encoded[..1];
        let rest_start = if encoded.as_bytes().get(2) == Some(&b'-') {
            3
        } else {
            2
        };
        let rest = &encoded[rest_start..];
        let decoded = rest.replace('-', "\\");
        PathBuf::from(format!("{drive}:\\{decoded}"))
    } else {
        // POSIX-style: "-home-user-projects-Dimo" → "/home/user/projects/Dimo"
        let decoded = encoded.replace('-', "/");
        PathBuf::from(decoded)
    }
}

pub(super) fn parse_structured_jsonl(
    agent_type: AgentKind,
    path: &Path,
    raw: &str,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let values = parse_jsonl_values(path, raw)?;
    let session_id = values
        .iter()
        .find_map(|value| {
            string_at_any(value, &["sessionId", "session_id"]).or_else(|| {
                (value.get("type").and_then(serde_json::Value::as_str) == Some("session"))
                    .then(|| string_at_any(value, &["id"]))
                    .flatten()
            })
        })
        .unwrap_or_else(|| history_file_session_id(path));
    let cwd_from_records = values
        .iter()
        .find_map(|value| string_at_any(value, &["cwd", "workspace", "workspace_path"]))
        .map(PathBuf::from);
    let workspace_path = cwd_from_records.clone().or_else(|| {
        (agent_type == AgentKind::Openclaw)
            .then(|| {
                values.iter().find_map(|value| {
                    value
                        .pointer("/message/content")
                        .and_then(content_value_text)
                        .or_else(|| {
                            value
                                .pointer("/message/content")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_string)
                        })
                        .and_then(|text| openclaw_working_dir(&text))
                })
            })
            .flatten()
    });
    // Claude Code stores sessions under ~/.claude/projects/<encoded-path>/.
    // The cwd recorded in session records is often just the home directory,
    // which collapses distinct projects into one folder during import.
    // Derive the real project path from the session file's parent directory
    // and prefer it when the recorded cwd is no more specific than home.
    let workspace_path = workspace_path
        .or_else(|| claude_project_path_from_file(path, agent_type))
        .or(cwd_from_records);
    let mut messages = Vec::new();
    for value in &values {
        messages.extend(match agent_type {
            AgentKind::ClaudeCode | AgentKind::Qoder => claude_code_messages(value),
            AgentKind::Openclaw => openclaw_messages(value),
            AgentKind::Codebuddy => codebuddy_messages(value),
            _ => Vec::new(),
        });
    }
    if messages.is_empty() {
        return parse_jsonl_history(agent_type, path, raw);
    }
    let explicit_title = first_explicit_title(&values, &["customTitle"])
        .or_else(|| first_explicit_title(&values, &["aiTitle"]))
        .or_else(|| first_explicit_title(&values, &["title", "summary", "topic"]));
    Ok(vec![ImportedAgentSession {
        source_agent: agent_type,
        external_session_id: session_id,
        title: explicit_title.or_else(|| {
            messages
                .iter()
                .find(|message| message.role == ImportedAgentMessageRole::User)
                .map(|message| title_from_content(&message.content))
        }),
        workspace_path,
        messages,
        raw_source_path: Some(path.to_path_buf()),
    }])
}

fn claude_code_messages(value: &serde_json::Value) -> Vec<ImportedAgentMessage> {
    if value
        .get("isSidechain")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
        || value.get("isMeta").and_then(serde_json::Value::as_bool) == Some(true)
        || value
            .get("isCompactSummary")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    {
        return Vec::new();
    }
    let envelope_type = value.get("type").and_then(serde_json::Value::as_str);
    if !matches!(envelope_type, Some("user" | "assistant" | "message")) {
        return Vec::new();
    }
    let message = value.get("message").unwrap_or(value);
    let role = role_from_value(message);
    structured_content_messages(AgentKind::ClaudeCode, value, message, role, false)
}

fn openclaw_messages(value: &serde_json::Value) -> Vec<ImportedAgentMessage> {
    if value.get("type").and_then(serde_json::Value::as_str) != Some("message") {
        return Vec::new();
    }
    let Some(message) = value.get("message") else {
        return Vec::new();
    };
    let role_name = message
        .get("role")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    if role_name == "toolResult" {
        let raw_output = message.get("content").cloned();
        let content = raw_output
            .as_ref()
            .and_then(content_value_text)
            .or_else(|| raw_output.as_ref().and_then(json_preview))
            .unwrap_or_default();
        let is_error = message
            .get("isError")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        return nonempty_message(
            ImportedAgentMessageRole::Tool,
            content,
            timestamp_from_value(AgentKind::Openclaw, value)
                .or_else(|| timestamp_from_value(AgentKind::Openclaw, message)),
            ImportedAgentMessageMetadata {
                kind: Some("tool_result".to_string()),
                tool_call_id: string_at_any(message, &["toolCallId", "tool_call_id"]),
                tool_name: string_at_any(message, &["toolName", "tool_name"]),
                tool_status: Some(if is_error { "failed" } else { "completed" }.to_string()),
                raw_output,
                ..message_metadata(AgentKind::Openclaw, message)
            },
        )
        .into_iter()
        .collect();
    }
    structured_content_messages(
        AgentKind::Openclaw,
        value,
        message,
        role_from_value(message),
        true,
    )
}

fn structured_content_messages(
    agent_type: AgentKind,
    envelope: &serde_json::Value,
    message: &serde_json::Value,
    default_role: ImportedAgentMessageRole,
    openclaw: bool,
) -> Vec<ImportedAgentMessage> {
    let created_at = timestamp_from_value(agent_type, envelope)
        .or_else(|| timestamp_from_value(agent_type, message));
    let Some(content) = message.get("content") else {
        return Vec::new();
    };
    if let Some(text) = content.as_str() {
        let text = if openclaw && default_role == ImportedAgentMessageRole::User {
            strip_openclaw_user_text(text)
        } else {
            text.to_string()
        };
        return nonempty_message(
            default_role,
            text,
            created_at,
            message_metadata(agent_type, message),
        )
        .into_iter()
        .collect();
    }
    let Some(blocks) = content.as_array() else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| {
            let kind = block
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            match kind {
                "text" | "input_text" | "output_text" => {
                    let mut text = string_at_any(block, &["text", "content"])?;
                    if openclaw {
                        text = text
                            .strip_prefix("[[reply_to_current]] ")
                            .unwrap_or(&text)
                            .to_string();
                        if default_role == ImportedAgentMessageRole::User {
                            text = strip_openclaw_user_text(&text);
                        }
                    }
                    nonempty_message(
                        default_role.clone(),
                        text,
                        created_at,
                        message_metadata(agent_type, message),
                    )
                }
                "thinking" | "reasoning" => nonempty_message(
                    ImportedAgentMessageRole::Assistant,
                    string_at_any(block, &["thinking", "text", "content"])?,
                    created_at,
                    ImportedAgentMessageMetadata {
                        kind: Some("reasoning".to_string()),
                        ..message_metadata(agent_type, message)
                    },
                ),
                "image" | "image_url" => nonempty_message(
                    default_role.clone(),
                    image_placeholder(block),
                    created_at,
                    ImportedAgentMessageMetadata {
                        kind: Some("image".to_string()),
                        ..message_metadata(agent_type, message)
                    },
                ),
                "tool_use" | "toolCall" => {
                    let name = string_at_any(block, &["name", "tool"])
                        .unwrap_or_else(|| "unknown".to_string());
                    let raw_input = block
                        .get("input")
                        .or_else(|| block.get("arguments"))
                        .cloned();
                    nonempty_message(
                        ImportedAgentMessageRole::Tool,
                        format!(
                            "[tool: {name}]{}",
                            raw_input
                                .as_ref()
                                .and_then(json_preview)
                                .map(|input| format!("\ninput: {input}"))
                                .unwrap_or_default()
                        ),
                        created_at,
                        ImportedAgentMessageMetadata {
                            kind: Some("tool_call".to_string()),
                            tool_call_id: string_at_any(block, &["id", "toolCallId"]),
                            tool_name: Some(name),
                            raw_input,
                            ..message_metadata(agent_type, message)
                        },
                    )
                }
                "tool_result" => {
                    let raw_output = block.get("content").cloned();
                    let content = raw_output
                        .as_ref()
                        .and_then(content_value_text)
                        .or_else(|| raw_output.as_ref().and_then(json_preview))
                        .unwrap_or_default();
                    let failed = block
                        .get("is_error")
                        .or_else(|| block.get("isError"))
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    nonempty_message(
                        ImportedAgentMessageRole::Tool,
                        content,
                        created_at,
                        ImportedAgentMessageMetadata {
                            kind: Some("tool_result".to_string()),
                            tool_call_id: string_at_any(
                                block,
                                &["tool_use_id", "toolCallId", "id"],
                            ),
                            tool_status: Some(
                                if failed { "failed" } else { "completed" }.to_string(),
                            ),
                            raw_output,
                            ..message_metadata(agent_type, message)
                        },
                    )
                }
                _ => None,
            }
        })
        .collect()
}

fn codebuddy_messages(value: &serde_json::Value) -> Vec<ImportedAgentMessage> {
    let created_at = timestamp_from_value(AgentKind::Codebuddy, value);
    match value.get("type").and_then(serde_json::Value::as_str) {
        Some("message") => {
            let message = value.get("message").unwrap_or(value);
            let role = role_from_value(message);
            structured_content_messages(AgentKind::Codebuddy, value, message, role, false)
        }
        Some("reasoning") => value
            .get("rawContent")
            .or_else(|| value.get("content"))
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|block| {
                nonempty_message(
                    ImportedAgentMessageRole::Assistant,
                    string_at_any(block, &["text", "content"])?,
                    created_at,
                    ImportedAgentMessageMetadata {
                        kind: Some("reasoning".to_string()),
                        model: value
                            .pointer("/providerData/requestModelName")
                            .or_else(|| value.pointer("/providerData/model"))
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string),
                        ..Default::default()
                    },
                )
            })
            .collect(),
        Some("function_call") => {
            let name = string_at_any(value, &["name"]).unwrap_or_else(|| "unknown".to_string());
            let raw_input = value.get("arguments").map(decoded_json_value);
            nonempty_message(
                ImportedAgentMessageRole::Tool,
                format!(
                    "[tool: {name}]{}",
                    raw_input
                        .as_ref()
                        .and_then(json_preview)
                        .map(|input| format!("\ninput: {input}"))
                        .unwrap_or_default()
                ),
                created_at,
                ImportedAgentMessageMetadata {
                    kind: Some("tool_call".to_string()),
                    tool_call_id: string_at_any(value, &["callId", "call_id", "id"]),
                    tool_name: Some(name),
                    raw_input,
                    ..message_metadata(AgentKind::Codebuddy, value)
                },
            )
            .into_iter()
            .collect()
        }
        Some("function_call_result") => {
            let provider_result = value.pointer("/providerData/toolResult");
            let raw_output = provider_result
                .cloned()
                .or_else(|| value.get("output").cloned());
            let content = value
                .pointer("/output/text")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    value
                        .get("output")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                })
                .or_else(|| {
                    provider_result
                        .and_then(|result| result.get("content"))
                        .and_then(content_value_text)
                })
                .or_else(|| raw_output.as_ref().and_then(json_preview))
                .unwrap_or_default();
            let failed = provider_result
                .and_then(|result| result.get("error"))
                .is_some_and(|error| {
                    !error.is_null() && error.as_str().is_none_or(|text| !text.trim().is_empty())
                })
                || value
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|status| {
                        matches!(
                            status,
                            "error" | "failed" | "failure" | "cancelled" | "canceled"
                        )
                    });
            nonempty_message(
                ImportedAgentMessageRole::Tool,
                content,
                created_at,
                ImportedAgentMessageMetadata {
                    kind: Some("tool_result".to_string()),
                    tool_call_id: string_at_any(value, &["callId", "call_id", "id"]),
                    tool_name: string_at_any(value, &["name"]),
                    tool_status: Some(if failed { "failed" } else { "completed" }.to_string()),
                    raw_output,
                    ..message_metadata(AgentKind::Codebuddy, value)
                },
            )
            .into_iter()
            .collect()
        }
        _ => Vec::new(),
    }
}

fn decoded_json_value(value: &serde_json::Value) -> serde_json::Value {
    value
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_else(|| value.clone())
}

fn content_value_text(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .map(str::to_string)
        .or_else(|| content_from_blocks(value))
        .or_else(|| string_at_any(value, &["text", "content"]))
}

fn nonempty_message(
    role: ImportedAgentMessageRole,
    content: String,
    created_at: Option<DateTime<Utc>>,
    metadata: ImportedAgentMessageMetadata,
) -> Option<ImportedAgentMessage> {
    let content = jsonl::cap_history_text(content);
    (!content.trim().is_empty()).then_some(ImportedAgentMessage {
        role,
        content,
        created_at,
        metadata: ImportedAgentMessageMetadata {
            raw_input: metadata.raw_input.map(crate::conversation::cap_json_value),
            raw_output: metadata.raw_output.map(crate::conversation::cap_json_value),
            ..metadata
        },
    })
}

fn strip_openclaw_user_text(text: &str) -> String {
    let mut text = text.trim_start();
    if let Some(rest) = text.strip_prefix("Sender (untrusted metadata):")
        && let Some(after_open) = rest.find("```").map(|index| &rest[index + 3..])
        && let Some(after_close) = after_open.find("```").map(|index| &after_open[index + 3..])
    {
        text = after_close.trim_start();
    }
    while let Some(inner) = text.strip_prefix('[').and_then(|rest| {
        rest.find(']')
            .map(|end| (&rest[..end], rest[end + 1..].trim_start()))
    }) {
        let (label, rest) = inner;
        if label.starts_with("Working directory:")
            || label.chars().any(|ch| ch.is_ascii_digit()) && label.contains(':')
        {
            text = rest;
            continue;
        }
        break;
    }
    text.to_string()
}

fn openclaw_working_dir(text: &str) -> Option<PathBuf> {
    let start = text.find("[Working directory:")?;
    let rest = &text[start + "[Working directory:".len()..];
    let end = rest.find(']')?;
    let path = rest[..end].trim();
    (!path.is_empty()).then(|| {
        if path.starts_with('~') {
            expand_configured_history_path(PathBuf::from(path), dirs::home_dir().as_deref())
        } else {
            PathBuf::from(path)
        }
    })
}
