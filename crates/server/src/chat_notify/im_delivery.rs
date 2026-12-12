use super::*;

#[async_trait]
impl ImReactionAdapter for HttpImReactionAdapter {
    async fn add_ack_reaction(
        &self,
        req: &ImAckRequest,
        creds: &ImChannelCredentials,
    ) -> Result<Option<ImAckHandle>, String> {
        let Some(message_id) = req
            .message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        let known = creds.known_secrets();
        match req.platform {
            ImPlatform::Feishu => {
                let encoded_msg_id = encode_feishu_path_segment("message_id", message_id)?;
                let api_base = self
                    .api_base_override
                    .as_deref()
                    .or(creds.base_url.as_deref())
                    .unwrap_or("https://open.feishu.cn");
                let bearer =
                    resolve_feishu_bearer_token(creds, api_base, self.allow_loopback).await?;
                let url = format!(
                    "{}/open-apis/im/v1/messages/{encoded_msg_id}/reactions",
                    api_base.trim_end_matches('/')
                );
                let client = crate::pulse_outbox::build_safe_outbound_client(
                    &url,
                    self.allow_loopback,
                    Duration::from_secs(10),
                    None,
                )
                .await
                .map_err(|err| redact_im_error(&err, &known))?;
                let emoji_type = feishu_emoji_type(&req.emoji);
                let resp = client
                    .post(&url)
                    .bearer_auth(&bearer)
                    .json(&json!({ "reaction_type": { "emoji_type": emoji_type } }))
                    .send()
                    .await
                    .map_err(|err| {
                        redact_im_error(&format!("Feishu ack reaction failed: {err}"), &known)
                    })?;
                let status = resp.status();
                let payload: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                if !status.is_success() || payload.get("code").and_then(Value::as_i64) != Some(0) {
                    let msg = payload
                        .get("msg")
                        .and_then(Value::as_str)
                        .unwrap_or("feishu reaction error");
                    return Err(redact_im_error(
                        &format!("Feishu ack reaction failed (HTTP {status}): {msg}"),
                        &known,
                    ));
                }
                let reaction_id = payload
                    .pointer("/data/reaction_id")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                Ok(Some(ImAckHandle {
                    platform: ImPlatform::Feishu,
                    channel_id: req.channel_id.clone(),
                    chat_id: req.chat_id.clone(),
                    message_id: message_id.to_string(),
                    reaction_id,
                    emoji: emoji_type.to_string(),
                }))
            }
            ImPlatform::Telegram => {
                let Some(bot_token) = creds.token.as_deref().filter(|s| !s.is_empty()) else {
                    return Ok(None);
                };
                let Ok(msg_id_num) = message_id.parse::<i64>() else {
                    return Ok(None);
                };
                let api_base = self
                    .api_base_override
                    .as_deref()
                    .or(creds.base_url.as_deref())
                    .unwrap_or("https://api.telegram.org");
                let url = format!(
                    "{}/bot{bot_token}/setMessageReaction",
                    api_base.trim_end_matches('/')
                );
                let client = crate::pulse_outbox::build_safe_outbound_client(
                    &url,
                    self.allow_loopback,
                    Duration::from_secs(10),
                    None,
                )
                .await
                .map_err(|err| redact_im_error(&err, &known))?;
                let emoji = if req.emoji.trim().is_empty() {
                    DEFAULT_ACK_EMOJI
                } else {
                    req.emoji.trim()
                };
                let resp = client
                    .post(&url)
                    .json(&json!({
                        "chat_id": req.chat_id,
                        "message_id": msg_id_num,
                        "reaction": [{ "type": "emoji", "emoji": emoji }],
                    }))
                    .send()
                    .await
                    .map_err(|err| {
                        redact_im_error(&format!("Telegram ack reaction failed: {err}"), &known)
                    })?;
                let status = resp.status();
                let payload: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                if !status.is_success() || payload.get("ok").and_then(Value::as_bool) != Some(true)
                {
                    let desc = payload
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("telegram reaction error");
                    return Err(redact_im_error(
                        &format!("Telegram ack reaction failed (HTTP {status}): {desc}"),
                        &known,
                    ));
                }
                Ok(Some(ImAckHandle {
                    platform: ImPlatform::Telegram,
                    channel_id: req.channel_id.clone(),
                    chat_id: req.chat_id.clone(),
                    message_id: message_id.to_string(),
                    reaction_id: None,
                    emoji: emoji.to_string(),
                }))
            }
            ImPlatform::Slack => {
                let Some(bot_token) = creds.token.as_deref().filter(|s| !s.is_empty()) else {
                    return Ok(None);
                };
                let api_base = self
                    .api_base_override
                    .as_deref()
                    .or(creds.base_url.as_deref())
                    .unwrap_or("https://slack.com");
                let url = format!("{}/api/reactions.add", api_base.trim_end_matches('/'));
                let client = crate::pulse_outbox::build_safe_outbound_client(
                    &url,
                    self.allow_loopback,
                    Duration::from_secs(10),
                    None,
                )
                .await
                .map_err(|err| redact_im_error(&err, &known))?;
                let name = slack_reaction_name(&req.emoji);
                let resp = client
                    .post(&url)
                    .bearer_auth(bot_token)
                    .json(&json!({
                        "channel": req.chat_id,
                        "timestamp": message_id,
                        "name": name,
                    }))
                    .send()
                    .await
                    .map_err(|err| {
                        redact_im_error(&format!("Slack ack reaction failed: {err}"), &known)
                    })?;
                let status = resp.status();
                let payload: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                let already_reacted =
                    payload.get("error").and_then(Value::as_str) == Some("already_reacted");
                if !status.is_success()
                    || (payload.get("ok").and_then(Value::as_bool) != Some(true)
                        && !already_reacted)
                {
                    let detail = payload
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("slack reaction error");
                    return Err(redact_im_error(
                        &format!("Slack ack reaction failed (HTTP {status}): {detail}"),
                        &known,
                    ));
                }
                Ok(Some(ImAckHandle {
                    platform: ImPlatform::Slack,
                    channel_id: req.channel_id.clone(),
                    chat_id: req.chat_id.clone(),
                    message_id: message_id.to_string(),
                    reaction_id: None,
                    emoji: name.to_string(),
                }))
            }
            // QQ OneBot 11 and WeCom do not provide a standard reaction API; graceful no-op.
            ImPlatform::Qq | ImPlatform::WeCom => Ok(None),
        }
    }

    async fn remove_ack_reaction(
        &self,
        handle: &ImAckHandle,
        creds: &ImChannelCredentials,
    ) -> Result<(), String> {
        let known = creds.known_secrets();
        match handle.platform {
            ImPlatform::Feishu => {
                let Some(reaction_id) = handle
                    .reaction_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(());
                };
                let encoded_msg_id = encode_feishu_path_segment("message_id", &handle.message_id)?;
                let encoded_reaction_id = encode_feishu_path_segment("reaction_id", reaction_id)?;
                let api_base = self
                    .api_base_override
                    .as_deref()
                    .or(creds.base_url.as_deref())
                    .unwrap_or("https://open.feishu.cn");
                let bearer =
                    resolve_feishu_bearer_token(creds, api_base, self.allow_loopback).await?;
                let url = format!(
                    "{}/open-apis/im/v1/messages/{encoded_msg_id}/reactions/{encoded_reaction_id}",
                    api_base.trim_end_matches('/'),
                );
                let client = crate::pulse_outbox::build_safe_outbound_client(
                    &url,
                    self.allow_loopback,
                    Duration::from_secs(10),
                    None,
                )
                .await
                .map_err(|err| redact_im_error(&err, &known))?;
                let resp = client
                    .delete(&url)
                    .bearer_auth(&bearer)
                    .send()
                    .await
                    .map_err(|err| {
                        redact_im_error(&format!("Feishu remove reaction failed: {err}"), &known)
                    })?;
                let status = resp.status();
                let payload: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                if !status.is_success() || payload.get("code").and_then(Value::as_i64) != Some(0) {
                    let msg = payload
                        .get("msg")
                        .and_then(Value::as_str)
                        .unwrap_or("feishu reaction delete error");
                    return Err(redact_im_error(
                        &format!("Feishu remove reaction failed (HTTP {status}): {msg}"),
                        &known,
                    ));
                }
                Ok(())
            }
            ImPlatform::Telegram => {
                let Some(bot_token) = creds.token.as_deref().filter(|s| !s.is_empty()) else {
                    return Ok(());
                };
                let Ok(msg_id_num) = handle.message_id.parse::<i64>() else {
                    return Ok(());
                };
                let api_base = self
                    .api_base_override
                    .as_deref()
                    .or(creds.base_url.as_deref())
                    .unwrap_or("https://api.telegram.org");
                let url = format!(
                    "{}/bot{bot_token}/setMessageReaction",
                    api_base.trim_end_matches('/')
                );
                let client = crate::pulse_outbox::build_safe_outbound_client(
                    &url,
                    self.allow_loopback,
                    Duration::from_secs(10),
                    None,
                )
                .await
                .map_err(|err| redact_im_error(&err, &known))?;
                let resp = client
                    .post(&url)
                    .json(&json!({
                        "chat_id": handle.chat_id,
                        "message_id": msg_id_num,
                        "reaction": [],
                    }))
                    .send()
                    .await
                    .map_err(|err| {
                        redact_im_error(&format!("Telegram clear reaction failed: {err}"), &known)
                    })?;
                let status = resp.status();
                let payload: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                if !status.is_success() || payload.get("ok").and_then(Value::as_bool) != Some(true)
                {
                    let desc = payload
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("telegram reaction clear error");
                    return Err(redact_im_error(
                        &format!("Telegram clear reaction failed (HTTP {status}): {desc}"),
                        &known,
                    ));
                }
                Ok(())
            }
            ImPlatform::Slack => {
                let Some(bot_token) = creds.token.as_deref().filter(|s| !s.is_empty()) else {
                    return Ok(());
                };
                let api_base = self
                    .api_base_override
                    .as_deref()
                    .or(creds.base_url.as_deref())
                    .unwrap_or("https://slack.com");
                let url = format!("{}/api/reactions.remove", api_base.trim_end_matches('/'));
                let client = crate::pulse_outbox::build_safe_outbound_client(
                    &url,
                    self.allow_loopback,
                    Duration::from_secs(10),
                    None,
                )
                .await
                .map_err(|err| redact_im_error(&err, &known))?;
                let name = slack_reaction_name(&handle.emoji);
                let resp = client
                    .post(&url)
                    .bearer_auth(bot_token)
                    .json(&json!({
                        "channel": handle.chat_id,
                        "timestamp": handle.message_id,
                        "name": name,
                    }))
                    .send()
                    .await
                    .map_err(|err| {
                        redact_im_error(&format!("Slack remove reaction failed: {err}"), &known)
                    })?;
                let status = resp.status();
                let payload: Value = resp.json().await.unwrap_or_else(|_| json!({}));
                let missing = payload.get("error").and_then(Value::as_str) == Some("no_reaction");
                if !status.is_success()
                    || (payload.get("ok").and_then(Value::as_bool) != Some(true) && !missing)
                {
                    let detail = payload
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("slack reaction remove error");
                    return Err(redact_im_error(
                        &format!("Slack remove reaction failed (HTTP {status}): {detail}"),
                        &known,
                    ));
                }
                Ok(())
            }
            ImPlatform::Qq | ImPlatform::WeCom => Ok(()),
        }
    }
}

/// Destination metadata for an outbound bidirectional IM reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImReplyTarget {
    pub platform: ImPlatform,
    pub channel_id: Option<String>,
    pub chat_id: String,
    pub reply_to_message_id: Option<String>,
    pub thread_id: Option<String>,
    pub message_type: Option<String>,
    pub ack_handle: Option<ImAckHandle>,
}

/// Content payload for an outbound IM reply or interactive `NeedsYou` notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImReplyPayload {
    pub text: String,
    pub title: Option<String>,
    pub buttons: Vec<(String, String)>,
    pub is_needs_you: bool,
}

impl ImReplyPayload {
    #[allow(dead_code)]
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            title: None,
            buttons: Vec::new(),
            is_needs_you: false,
        }
    }
}

/// Prepared platform HTTP request (separated for deterministic unit testing across all 5 IMs).
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedImHttpRequest {
    pub url: String,
    pub bearer_token: Option<String>,
    pub body: Value,
}

/// Formats a Feishu/Lark outbound reply request (in-thread/reply API when `reply_to_message_id` is set).
pub fn build_feishu_reply_request(
    target: &ImReplyTarget,
    payload: &ImReplyPayload,
    api_base: &str,
    bearer_token: &str,
) -> Result<PreparedImHttpRequest, String> {
    let base = api_base.trim_end_matches('/');
    let (msg_type, content) = if payload.title.is_some() || payload.is_needs_you {
        let header_template = if payload.is_needs_you {
            "orange"
        } else {
            "blue"
        };
        let title = payload
            .title
            .clone()
            .unwrap_or_else(|| "Dimo Bot".to_string());
        let mut elements = vec![json!({
            "tag": "div",
            "text": { "tag": "lark_md", "content": payload.text },
        })];
        if !payload.buttons.is_empty() {
            let actions: Vec<Value> = payload
                .buttons
                .iter()
                .map(|(label, value)| {
                    json!({
                        "tag": "button",
                        "text": { "tag": "plain_text", "content": label },
                        "type": if value.contains("deny") { "danger" } else { "primary" },
                        "value": { "callback": value },
                    })
                })
                .collect();
            elements.push(json!({ "tag": "action", "actions": actions }));
        }
        let card = json!({
            "config": { "wide_screen_mode": true },
            "header": {
                "template": header_template,
                "title": { "tag": "plain_text", "content": title },
            },
            "elements": elements,
        })
        .to_string();
        ("interactive", card)
    } else {
        ("text", json!({ "text": payload.text }).to_string())
    };

    if let Some(reply_msg_id) = target
        .reply_to_message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let encoded_reply_id = encode_feishu_path_segment("reply_to_message_id", reply_msg_id)?;
        let mut body = json!({
            "msg_type": msg_type,
            "content": content,
        });
        if target
            .thread_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            body["reply_in_thread"] = Value::Bool(true);
        }
        Ok(PreparedImHttpRequest {
            url: format!("{base}/open-apis/im/v1/messages/{encoded_reply_id}/reply"),
            bearer_token: Some(bearer_token.to_string()),
            body,
        })
    } else {
        if target.chat_id.trim().is_empty() {
            return Err(
                "Feishu outbound reply requires chat_id or reply_to_message_id".to_string(),
            );
        }
        Ok(PreparedImHttpRequest {
            url: format!("{base}/open-apis/im/v1/messages?receive_id_type=chat_id"),
            bearer_token: Some(bearer_token.to_string()),
            body: json!({
                "receive_id": target.chat_id,
                "msg_type": msg_type,
                "content": content,
            }),
        })
    }
}

/// Formats a Telegram Bot API `sendMessage` request with in-thread & reply-to support.
pub fn build_telegram_reply_request(
    target: &ImReplyTarget,
    payload: &ImReplyPayload,
    api_base: &str,
    bot_token: &str,
) -> Result<PreparedImHttpRequest, String> {
    if bot_token.trim().is_empty() {
        return Err("Telegram outbound reply missing bot token".to_string());
    }
    if target.chat_id.trim().is_empty() {
        return Err("Telegram outbound reply missing chat_id".to_string());
    }
    let text = match payload.title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => format!("{title}\n\n{}", payload.text),
        _ => payload.text.clone(),
    };
    let mut body = json!({
        "chat_id": target.chat_id,
        "text": text,
    });
    if let Some(thread_id) = target
        .thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Ok(num) = thread_id.parse::<i64>() {
            body["message_thread_id"] = json!(num);
        } else {
            body["message_thread_id"] = json!(thread_id);
        }
    }
    if let Some(reply_id) = target
        .reply_to_message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Ok(num) = reply_id.parse::<i64>()
    {
        body["reply_parameters"] = json!({ "message_id": num });
    }
    if !payload.buttons.is_empty() {
        let rows: Vec<Vec<Value>> = payload
            .buttons
            .chunks(2)
            .map(|chunk| {
                chunk
                    .iter()
                    .map(|(label, data)| json!({ "text": label, "callback_data": data }))
                    .collect()
            })
            .collect();
        body["reply_markup"] = json!({ "inline_keyboard": rows });
    }
    Ok(PreparedImHttpRequest {
        url: format!(
            "{}/bot{bot_token}/sendMessage",
            api_base.trim_end_matches('/')
        ),
        bearer_token: None,
        body,
    })
}

/// Formats a QQ OneBot 11 outbound reply request (with `[CQ:reply,id=...]` when replying).
pub fn build_qq_reply_request(
    target: &ImReplyTarget,
    payload: &ImReplyPayload,
    base_url: &str,
    access_token: Option<&str>,
) -> Result<PreparedImHttpRequest, String> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("QQ OneBot outbound reply missing base_url".to_string());
    }
    let target_id: i64 = target
        .chat_id
        .trim()
        .parse()
        .map_err(|_| format!("QQ OneBot target_id `{}` must be numeric", target.chat_id))?;
    let is_private = target
        .message_type
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("private"));
    let endpoint = if is_private {
        "send_private_msg"
    } else {
        "send_group_msg"
    };
    let mut message = match payload.title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => format!("{title}\n{}", payload.text),
        _ => payload.text.clone(),
    };
    if let Some(reply_id) = target
        .reply_to_message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let safe_reply_id = validate_qq_reply_message_id(reply_id)?;
        message = format!("[CQ:reply,id={safe_reply_id}]{message}");
    }
    let body = if is_private {
        json!({ "user_id": target_id, "message": message })
    } else {
        json!({ "group_id": target_id, "message": message })
    };
    Ok(PreparedImHttpRequest {
        url: format!("{base}/{endpoint}"),
        bearer_token: access_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        body,
    })
}

/// Formats a WeCom (企业微信) outbound reply request (webhook markdown or direct webhook URL).
pub fn build_wecom_reply_request(
    target: &ImReplyTarget,
    payload: &ImReplyPayload,
    creds: &ImChannelCredentials,
    api_base: &str,
) -> Result<PreparedImHttpRequest, String> {
    let url = if let Some(webhook_url) = creds
        .webhook_url
        .as_deref()
        .map(str::trim)
        .filter(|s| s.starts_with("http://") || s.starts_with("https://"))
    {
        webhook_url.to_string()
    } else if let Some(key) = creds
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        format!(
            "{}/cgi-bin/webhook/send?key={key}",
            api_base.trim_end_matches('/')
        )
    } else {
        return Err("WeCom outbound reply missing webhook_url or webhook key".to_string());
    };

    let mut content = String::new();
    if let Some(title) = payload
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        content.push_str(&format!("**{title}**\n"));
    }
    if let Some(reply_id) = target
        .reply_to_message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        content.push_str(&format!("> Reply to `{reply_id}`\n"));
    }
    content.push_str(&payload.text);

    Ok(PreparedImHttpRequest {
        url,
        bearer_token: None,
        body: json!({
            "msgtype": "markdown",
            "markdown": { "content": content },
        }),
    })
}

/// Formats a Slack `chat.postMessage` reply request with `thread_ts` and optional interactive blocks.
pub fn build_slack_reply_request(
    target: &ImReplyTarget,
    payload: &ImReplyPayload,
    api_base: &str,
    bot_token: &str,
) -> Result<PreparedImHttpRequest, String> {
    if bot_token.trim().is_empty() {
        return Err("Slack outbound reply missing bot token".to_string());
    }
    if target.chat_id.trim().is_empty() {
        return Err("Slack outbound reply missing channel/chat_id".to_string());
    }
    let fallback_text = match payload.title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => format!("*{title}*\n{}", payload.text),
        _ => payload.text.clone(),
    };
    let mut body = json!({
        "channel": target.chat_id,
        "text": fallback_text,
    });
    if let Some(thread_ts) = target
        .thread_id
        .as_deref()
        .or(target.reply_to_message_id.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        body["thread_ts"] = json!(thread_ts);
    }
    if payload.is_needs_you || !payload.buttons.is_empty() {
        let mut blocks = vec![json!({
            "type": "section",
            "text": { "type": "mrkdwn", "text": fallback_text },
        })];
        if !payload.buttons.is_empty() {
            let elements: Vec<Value> = payload
                .buttons
                .iter()
                .enumerate()
                .map(|(idx, (label, value))| {
                    let style = if value.contains("deny") {
                        "danger"
                    } else {
                        "primary"
                    };
                    json!({
                        "type": "button",
                        "text": { "type": "plain_text", "text": label },
                        "style": style,
                        "action_id": format!("dimo_action_{idx}"),
                        "value": value,
                    })
                })
                .collect();
            blocks.push(json!({ "type": "actions", "elements": elements }));
        }
        body["blocks"] = Value::Array(blocks);
    }
    Ok(PreparedImHttpRequest {
        url: format!("{}/api/chat.postMessage", api_base.trim_end_matches('/')),
        bearer_token: Some(bot_token.to_string()),
        body,
    })
}

/// Sends a bidirectional IM reply across Feishu/Telegram/QQ/WeCom/Slack using safe outbound HTTP,
/// redacts all errors with [`SecretScanner::redact_text`], and clears any in-progress ack reaction
/// (`👀`) upon successful delivery.
pub async fn deliver_im_reply(
    target: &ImReplyTarget,
    payload: &ImReplyPayload,
    creds: &ImChannelCredentials,
    reaction_adapter: Option<&dyn ImReactionAdapter>,
    allow_loopback: bool,
    api_base_override: Option<&str>,
) -> Result<(), String> {
    let known = creds.known_secrets();
    let prepared = match target.platform {
        ImPlatform::Feishu => {
            let api_base = api_base_override
                .or(creds.base_url.as_deref())
                .unwrap_or("https://open.feishu.cn");
            let bearer = resolve_feishu_bearer_token(creds, api_base, allow_loopback).await?;
            build_feishu_reply_request(target, payload, api_base, &bearer)?
        }
        ImPlatform::Telegram => {
            let api_base = api_base_override
                .or(creds.base_url.as_deref())
                .unwrap_or("https://api.telegram.org");
            let bot_token = creds.token.as_deref().unwrap_or("");
            build_telegram_reply_request(target, payload, api_base, bot_token)?
        }
        ImPlatform::Qq => {
            let base_url = api_base_override
                .or(creds.base_url.as_deref())
                .unwrap_or("");
            build_qq_reply_request(target, payload, base_url, creds.token.as_deref())?
        }
        ImPlatform::WeCom => {
            let api_base = api_base_override
                .or(creds.base_url.as_deref())
                .unwrap_or("https://qyapi.weixin.qq.com");
            build_wecom_reply_request(target, payload, creds, api_base)?
        }
        ImPlatform::Slack => {
            let api_base = api_base_override
                .or(creds.base_url.as_deref())
                .unwrap_or("https://slack.com");
            let bot_token = creds.token.as_deref().unwrap_or("");
            build_slack_reply_request(target, payload, api_base, bot_token)?
        }
    };

    let client = crate::pulse_outbox::build_safe_outbound_client(
        &prepared.url,
        allow_loopback,
        Duration::from_secs(15),
        None,
    )
    .await
    .map_err(|err| redact_im_error(&err, &known))?;

    let mut req = client.post(&prepared.url).json(&prepared.body);
    if let Some(bearer) = prepared.bearer_token.as_deref() {
        req = req.bearer_auth(bearer);
    }

    let response = req.send().await.map_err(|err| {
        redact_im_error(
            &format!("{} reply POST failed: {err}", target.platform.as_str()),
            &known,
        )
    })?;
    let status = response.status();
    let resp_text = response.text().await.unwrap_or_default();
    let parsed: Value = serde_json::from_str(&resp_text).unwrap_or(Value::Null);

    let platform_ok = match target.platform {
        ImPlatform::Feishu => {
            status.is_success() && parsed.get("code").and_then(Value::as_i64) == Some(0)
        }
        ImPlatform::Telegram | ImPlatform::Slack => {
            status.is_success() && parsed.get("ok").and_then(Value::as_bool) == Some(true)
        }
        ImPlatform::WeCom => {
            status.is_success() && parsed.get("errcode").and_then(Value::as_i64) == Some(0)
        }
        ImPlatform::Qq => {
            status.is_success()
                && parsed.get("retcode").and_then(Value::as_i64) != Some(1)
                && parsed.get("status").and_then(Value::as_str) != Some("failed")
        }
    };

    if !platform_ok {
        return Err(redact_im_error(
            &format!(
                "{} reply failed (HTTP {status}): {resp_text}",
                target.platform.as_str()
            ),
            &known,
        ));
    }

    // Best-effort clear of the in-progress ack reaction (`👀`) upon final reply delivery.
    let ack_handle = target.ack_handle.clone().or_else(|| {
        target
            .reply_to_message_id
            .as_deref()
            .and_then(|msg_id| take_pending_ack(target.platform, &target.chat_id, msg_id))
    });
    if let Some(handle) = ack_handle {
        let default_adapter = HttpImReactionAdapter {
            allow_loopback,
            api_base_override: api_base_override.map(ToOwned::to_owned),
        };
        let adapter: &dyn ImReactionAdapter = reaction_adapter.unwrap_or(&default_adapter);
        if let Err(err) = adapter.remove_ack_reaction(&handle, creds).await {
            let redacted = redact_im_error(&err, &known);
            tracing::warn!(
                platform = handle.platform.as_str(),
                chat_id = %handle.chat_id,
                error = %redacted,
                "failed to clear in-progress IM ack reaction after reply delivery"
            );
        }
    }

    Ok(())
}

/// Interactive `NeedsYou` approval or Worker escalation notification delivered to an owner's IM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedsYouImNotification {
    pub bot_id: String,
    pub bot_name: String,
    pub item_id: String,
    pub title: String,
    pub reason: String,
    #[serde(default)]
    pub source_channel: Option<String>,
    #[serde(default)]
    pub sender_id: Option<String>,
    #[serde(default)]
    pub message_preview: Option<String>,
    #[serde(default)]
    pub group_id: Option<String>,
}

/// Formats a [`NeedsYouImNotification`] into an interactive [`ImReplyPayload`] with Approve/Deny actions.
pub fn format_needs_you_reply_payload(notification: &NeedsYouImNotification) -> ImReplyPayload {
    let mut lines = vec![format!(
        "Item: `{}` — {}",
        notification.item_id, notification.title
    )];
    lines.push(format!("Reason: {}", notification.reason));
    if let Some(channel) = notification
        .source_channel
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("Channel: {channel}"));
    }
    if let Some(sender) = notification
        .sender_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("Sender: {sender}"));
    }
    if let Some(preview) = notification
        .message_preview
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let redacted = SecretScanner::redact_text(preview, &[]);
        lines.push(format!("Preview: {redacted}"));
    }
    ImReplyPayload {
        text: lines.join("\n"),
        title: Some(format!("Needs Your Input — {}", notification.bot_name)),
        buttons: vec![
            (
                "Approve".to_string(),
                format!("cb:ny:approve:{}", notification.item_id),
            ),
            (
                "Deny".to_string(),
                format!("cb:ny:deny:{}", notification.item_id),
            ),
        ],
        is_needs_you: true,
    }
}

/// Enqueues durable `user_interaction_mirror` outbox rows to notify the Bot/Group owner's bound IM
/// channel(s) whenever a `BotItem` enters `needs_you` status.
pub async fn enqueue_needs_you_owner_notifications(
    pool: &SqlitePool,
    notification: &NeedsYouImNotification,
) -> Result<usize, String> {
    if ensure_bot_v2_schema(pool).await.is_err() || ensure_pulse_schema(pool).await.is_err() {
        return Ok(0);
    }
    let mut bindings =
        BotConnectorBindingDb::list_by_owner(pool, ConnectorOwnerKind::Bot, &notification.bot_id)
            .await
            .map_err(|err| err.to_string())?;
    if let Some(group_id) = notification
        .group_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Ok(group_bindings) =
            BotConnectorBindingDb::list_by_owner(pool, ConnectorOwnerKind::Group, group_id).await
    {
        bindings.extend(group_bindings);
    }

    let store = SqlitePulseStore::new(pool.clone());
    let now_iso = Utc::now().to_rfc3339();
    let mut enqueued = 0usize;

    for binding in bindings {
        if !binding.enabled || binding.connector_kind != ConnectorBindingKind::ImChannel {
            continue;
        }
        if binding
            .config_json
            .get("notifyOwnerOnNeedsYou")
            .or_else(|| binding.config_json.get("notify_owner_on_needs_you"))
            .and_then(Value::as_bool)
            == Some(false)
        {
            continue;
        }
        let Some(platform) = json_non_empty_str(
            &binding.config_json,
            &["platform", "provider", "kind", "channelKind"],
        )
        .and_then(ImPlatform::parse) else {
            continue;
        };
        let Some(owner_chat_id) = json_non_empty_str(
            &binding.config_json,
            &[
                "ownerChatId",
                "owner_chat_id",
                "chatId",
                "chat_id",
                "targetId",
                "target_id",
            ],
        ) else {
            continue;
        };

        let dedupe_key = format!(
            "needs-you:{}:{}:{}:{}",
            notification.item_id,
            binding.owner_kind.as_str(),
            binding.owner_id,
            binding.binding_id
        );
        let payload = json!({
            "kind": "needs_you",
            "destination": format!("im:{}:{owner_chat_id}", platform.as_str()),
            "channelHint": platform.as_str(),
            "replyChannel": {
                "sourceKind": platform.as_str(),
                "channelId": json_non_empty_str(&binding.config_json, &["channelId", "channel_id"])
                    .unwrap_or(&binding.binding_id),
                "chatId": owner_chat_id,
                "accountId": binding.account_id,
                "bindingId": binding.binding_id,
                "ownerKind": binding.owner_kind.as_str(),
                "ownerId": binding.owner_id,
            },
            "needsYou": notification,
        });
        if store
            .enqueue_outbox(
                &Uuid::new_v4().to_string(),
                &dedupe_key,
                "user_interaction_mirror",
                &payload,
                &now_iso,
            )
            .await
            .map_err(|err| err.to_string())?
        {
            enqueued += 1;
        }
    }

    Ok(enqueued)
}
