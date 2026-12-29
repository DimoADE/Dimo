//! Native Slack Web API MCP tools backed by Host-managed OAuth2 or Bot Token credentials.

use serde_json::{Value, json};

use super::{optional_str, optional_u64, required_str, truncate_chars};
use crate::connector_oauth::StoredProviderCredentials;

pub fn list_tools(selected_services: &[String]) -> Vec<Value> {
    let mut tools = Vec::new();

    if selected_services.iter().any(|s| s == "channels_read") {
        tools.extend([
            json!({
                "name": "slack_list_channels",
                "description": "List public and private Slack channels accessible to the connected app.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
                    }
                }
            }),
            json!({
                "name": "slack_read_channel_history",
                "description": "Read recent messages from a Slack channel by channel_id.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "channel_id": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                    },
                    "required": ["channel_id"]
                }
            }),
            json!({
                "name": "slack_list_users",
                "description": "List workspace members in Slack (names, display names, IDs).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
                    }
                }
            }),
        ]);
    }

    if selected_services.iter().any(|s| s == "chat_write") {
        tools.push(json!({
            "name": "slack_post_message",
            "description": "Post a message to a Slack channel or reply to a thread. Confirm with the user before posting externally.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "channel_id": { "type": "string" },
                    "text": { "type": "string" },
                    "thread_ts": { "type": "string", "description": "Optional parent message timestamp to reply in thread." }
                },
                "required": ["channel_id", "text"]
            }
        }));
    }

    if selected_services.iter().any(|s| s == "search") {
        tools.push(json!({
            "name": "slack_search_messages",
            "description": "Search Slack workspace messages by query string (requires user search:read scope).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "count": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 }
                },
                "required": ["query"]
            }
        }));
    }

    tools
}

pub async fn call_tool(
    client: &reqwest::Client,
    creds: &StoredProviderCredentials,
    tool_name: &str,
    args: &Value,
) -> Result<Value, String> {
    match tool_name {
        "slack_list_channels" => {
            let limit = optional_u64(args, "limit", 50, 200);
            let body = slack_api_get(
                client,
                &creds.access_token,
                "conversations.list",
                &[
                    ("types", "public_channel,private_channel".to_string()),
                    ("exclude_archived", "true".to_string()),
                    ("limit", limit.to_string()),
                ],
            )
            .await?;
            let channels: Vec<Value> = body
                .get("channels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|c| {
                            json!({
                                "id": c.get("id"),
                                "name": c.get("name"),
                                "is_private": c.get("is_private"),
                                "topic": c.get("topic").and_then(|t| t.get("value")),
                                "purpose": c.get("purpose").and_then(|p| p.get("value")),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "channels": channels }))
        }
        "slack_read_channel_history" => {
            let channel_id = required_str(args, "channel_id")?;
            let limit = optional_u64(args, "limit", 20, 100);
            let body = slack_api_get(
                client,
                &creds.access_token,
                "conversations.history",
                &[
                    ("channel", channel_id.to_string()),
                    ("limit", limit.to_string()),
                ],
            )
            .await?;
            let messages: Vec<Value> = body
                .get("messages")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|m| {
                            json!({
                                "ts": m.get("ts"),
                                "user": m.get("user"),
                                "text": m.get("text"),
                                "thread_ts": m.get("thread_ts"),
                                "reply_count": m.get("reply_count"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "messages": messages }))
        }
        "slack_list_users" => {
            let limit = optional_u64(args, "limit", 50, 200);
            let body = slack_api_get(
                client,
                &creds.access_token,
                "users.list",
                &[("limit", limit.to_string())],
            )
            .await?;
            let users: Vec<Value> = body
                .get("members")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter(|u| u.get("deleted").and_then(Value::as_bool) != Some(true))
                        .map(|u| {
                            json!({
                                "id": u.get("id"),
                                "name": u.get("name"),
                                "real_name": u.get("real_name"),
                                "display_name": u.get("profile").and_then(|p| p.get("display_name")),
                                "email": u.get("profile").and_then(|p| p.get("email")),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "users": users }))
        }
        "slack_post_message" => {
            let channel_id = required_str(args, "channel_id")?;
            let text = required_str(args, "text")?;
            let mut payload = json!({ "channel": channel_id, "text": text });
            if let Some(thread_ts) = optional_str(args, "thread_ts") {
                payload["thread_ts"] = json!(thread_ts);
            }
            let body =
                slack_api_post(client, &creds.access_token, "chat.postMessage", &payload).await?;
            Ok(json!({
                "ok": true,
                "channel": body.get("channel"),
                "ts": body.get("ts"),
            }))
        }
        "slack_search_messages" => {
            let query = required_str(args, "query")?;
            let count = optional_u64(args, "count", 15, 50);
            let search_token = creds
                .user_access_token
                .as_deref()
                .unwrap_or(creds.access_token.as_str());
            let body = slack_api_get(
                client,
                search_token,
                "search.messages",
                &[("query", query.to_string()), ("count", count.to_string())],
            )
            .await?;
            let matches: Vec<Value> = body
                .get("messages")
                .and_then(|m| m.get("matches"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|item| {
                            json!({
                                "channel": item.get("channel").and_then(|c| c.get("name")),
                                "user": item.get("username"),
                                "text": item.get("text"),
                                "ts": item.get("ts"),
                                "permalink": item.get("permalink"),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({ "matches": matches }))
        }
        other => Err(format!("unknown Slack tool `{other}`")),
    }
}

async fn slack_api_get(
    client: &reqwest::Client,
    token: &str,
    method: &str,
    query: &[(&str, String)],
) -> Result<Value, String> {
    let resp = client
        .get(format!("https://slack.com/api/{method}"))
        .bearer_auth(token)
        .query(query)
        .send()
        .await
        .map_err(|err| format!("Slack `{method}` network error: {err}"))?;
    parse_slack_response(method, resp).await
}

async fn slack_api_post(
    client: &reqwest::Client,
    token: &str,
    method: &str,
    payload: &Value,
) -> Result<Value, String> {
    let resp = client
        .post(format!("https://slack.com/api/{method}"))
        .bearer_auth(token)
        .json(payload)
        .send()
        .await
        .map_err(|err| format!("Slack `{method}` network error: {err}"))?;
    parse_slack_response(method, resp).await
}

async fn parse_slack_response(method: &str, resp: reqwest::Response) -> Result<Value, String> {
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|err| format!("Slack `{method}` body error: {err}"))?;
    if !status.is_success() {
        return Err(format!(
            "Slack `{method}` failed (HTTP {status}): {}",
            truncate_chars(&text, 400)
        ));
    }
    let body: Value = serde_json::from_str(&text)
        .map_err(|err| format!("Slack `{method}` invalid JSON: {err}"))?;
    if body.get("ok").and_then(Value::as_bool) != Some(true) {
        let err = body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("unknown_slack_error");
        return Err(format!("Slack `{method}` error: {err}"));
    }
    Ok(body)
}
