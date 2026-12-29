use super::*;

/// Parsed bidirectional IM destination metadata extracted from a `pulse_outbox` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedImOutboxTarget {
    pub platform: ImPlatform,
    pub chat_id: String,
    pub channel_id: Option<String>,
    pub reply_to_message_id: Option<String>,
    pub thread_id: Option<String>,
    pub message_type: Option<String>,
    pub account_id: Option<String>,
    pub binding_id: Option<String>,
    pub owner_kind: Option<ConnectorOwnerKind>,
    pub owner_id: Option<String>,
    pub ack_handle: Option<ImAckHandle>,
    pub ack_action: Option<String>,
    pub ack_emoji: Option<String>,
    pub ack_reaction_id: Option<String>,
}

pub(super) fn non_empty_str_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(s) = value.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

pub(super) fn parse_prefixed_im_destination(dest: &str) -> Option<(ImPlatform, String)> {
    let trimmed = dest.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("space:")
        || trimmed.starts_with("github:")
    {
        return None;
    }
    let body = trimmed.strip_prefix("im:").unwrap_or(trimmed);
    let (prefix, rest) = body.split_once(':')?;
    let platform = ImPlatform::parse(prefix)?;
    let chat_id = rest.trim();
    if chat_id.is_empty() {
        return None;
    }
    Some((platform, chat_id.to_string()))
}

pub(super) fn reply_channel_object(payload: &Value) -> Option<&Value> {
    payload
        .get("replyChannel")
        .or_else(|| payload.get("reply_channel"))
        .filter(|v| v.is_object())
        .or_else(|| {
            payload
                .get("replyChannels")
                .or_else(|| payload.get("reply_channels"))
                .and_then(|v| v.get(0))
                .filter(|v| v.is_object())
        })
}

/// Parses IM platform routing metadata from a `pulse_outbox` record (`reply_channel`,
/// `user_interaction_mirror`, or `im_reaction_ack`), consulting the inbound IM reply route
/// cache when `threadKey` is supplied with `destination: "auto"`.
pub(crate) fn parse_im_outbox_target(record: &PulseOutboxRecord) -> Option<ParsedImOutboxTarget> {
    let payload = &record.payload;
    let raw_dest = extract_outbox_destination(payload);
    let channel_hint = non_empty_str_field(payload, &["channelHint", "channel_hint"]);
    let rc_obj = reply_channel_object(payload);
    let thread_key = non_empty_str_field(payload, &["threadKey", "thread_key"]);
    let cached_route = thread_key.and_then(crate::chat_inbound::get_im_reply_route);

    let mut platform: Option<ImPlatform> = None;
    let mut chat_id: Option<String> = None;

    if let Some((p, cid)) = parse_prefixed_im_destination(&raw_dest) {
        platform = Some(p);
        chat_id = Some(cid);
    }

    if let Some(rc) = rc_obj {
        if platform.is_none() {
            platform = non_empty_str_field(
                rc,
                &["sourceKind", "source_kind", "platform", "provider", "kind"],
            )
            .and_then(ImPlatform::parse);
        }
        if chat_id.is_none() {
            if let Some(raw_cid) = non_empty_str_field(rc, &["chatId", "chat_id", "targetId"]) {
                if let Some((p, cid)) = parse_prefixed_im_destination(raw_cid) {
                    platform = platform.or(Some(p));
                    chat_id = Some(cid);
                } else {
                    chat_id = Some(raw_cid.to_string());
                }
            } else if let Some(raw_ch) = non_empty_str_field(rc, &["channelId", "channel_id"])
                && let Some((p, cid)) = parse_prefixed_im_destination(raw_ch)
            {
                platform = platform.or(Some(p));
                chat_id = Some(cid);
            }
        }
    }

    if platform.is_none() {
        platform = channel_hint.and_then(ImPlatform::parse).or_else(|| {
            non_empty_str_field(payload, &["platform", "provider"]).and_then(ImPlatform::parse)
        });
    }

    if chat_id.is_none() {
        if let Some(cid) = non_empty_str_field(payload, &["chatId", "chat_id", "targetId"]) {
            chat_id = Some(cid.to_string());
        } else if platform.is_some()
            && !raw_dest.is_empty()
            && !raw_dest.eq_ignore_ascii_case("auto")
            && !raw_dest.eq_ignore_ascii_case("reply")
            && !raw_dest.starts_with("http://")
            && !raw_dest.starts_with("https://")
            && !raw_dest.starts_with("space:")
            && !raw_dest.starts_with("github:")
        {
            chat_id = Some(raw_dest.clone());
        }
    }

    if (platform.is_none() || chat_id.is_none())
        && let Some(route) = cached_route.as_ref()
    {
        platform = platform.or(Some(route.platform));
        chat_id = chat_id.or_else(|| Some(route.chat_id.clone()));
    }

    let platform = platform?;
    let chat_id = chat_id?;

    let channel_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["channelId", "channel_id"]))
        .or_else(|| non_empty_str_field(payload, &["channelId", "channel_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().map(|r| r.channel_id.clone()));

    let reply_to_message_id = rc_obj
        .and_then(|rc| {
            non_empty_str_field(
                rc,
                &[
                    "replyToMessageId",
                    "reply_to_message_id",
                    "messageId",
                    "message_id",
                ],
            )
        })
        .or_else(|| {
            non_empty_str_field(
                payload,
                &[
                    "replyToMessageId",
                    "reply_to_message_id",
                    "messageId",
                    "message_id",
                ],
            )
        })
        .map(ToOwned::to_owned)
        .or_else(|| {
            cached_route
                .as_ref()
                .and_then(|r| r.reply_to_message_id.clone())
        });

    let thread_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["threadId", "thread_id"]))
        .or_else(|| non_empty_str_field(payload, &["threadId", "thread_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().and_then(|r| r.thread_id.clone()));

    let message_type = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["messageType", "message_type"]))
        .or_else(|| non_empty_str_field(payload, &["messageType", "message_type"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().and_then(|r| r.message_type.clone()));

    let account_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["accountId", "account_id"]))
        .or_else(|| non_empty_str_field(payload, &["accountId", "account_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().and_then(|r| r.account_id.clone()));

    let binding_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["bindingId", "binding_id"]))
        .or_else(|| non_empty_str_field(payload, &["bindingId", "binding_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().and_then(|r| r.binding_id.clone()));

    let owner_kind = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["ownerKind", "owner_kind"]))
        .or_else(|| non_empty_str_field(payload, &["ownerKind", "owner_kind"]))
        .and_then(|s| ConnectorOwnerKind::from_str(s).ok())
        .or_else(|| cached_route.as_ref().map(|r| r.owner_kind));

    let owner_id = rc_obj
        .and_then(|rc| non_empty_str_field(rc, &["ownerId", "owner_id"]))
        .or_else(|| non_empty_str_field(payload, &["ownerId", "owner_id"]))
        .map(ToOwned::to_owned)
        .or_else(|| cached_route.as_ref().map(|r| r.owner_id.clone()));

    let ack_handle = payload
        .get("ackHandle")
        .or_else(|| payload.get("ack_handle"))
        .or_else(|| rc_obj.and_then(|rc| rc.get("ackHandle").or_else(|| rc.get("ack_handle"))))
        .and_then(|v| serde_json::from_value::<ImAckHandle>(v.clone()).ok())
        .or_else(|| cached_route.as_ref().and_then(|r| r.ack_handle.clone()));

    let ack_action =
        non_empty_str_field(payload, &["action", "ackAction", "ack_action"]).map(ToOwned::to_owned);
    let ack_emoji = non_empty_str_field(payload, &["emoji", "ackEmoji"]).map(ToOwned::to_owned);
    let ack_reaction_id =
        non_empty_str_field(payload, &["reactionId", "reaction_id"]).map(ToOwned::to_owned);

    Some(ParsedImOutboxTarget {
        platform,
        chat_id,
        channel_id,
        reply_to_message_id,
        thread_id,
        message_type,
        account_id,
        binding_id,
        owner_kind,
        owner_id,
        ack_handle,
        ack_action,
        ack_emoji,
        ack_reaction_id,
    })
}

pub(super) fn extract_outbox_buttons(payload: &Value) -> Vec<(String, String)> {
    let Some(items) = payload.get("buttons").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            if let Some(obj) = item.as_object() {
                let label = obj
                    .get("label")
                    .or_else(|| obj.get("text"))
                    .and_then(Value::as_str)?
                    .trim();
                let value = obj
                    .get("value")
                    .or_else(|| obj.get("callbackData"))
                    .or_else(|| obj.get("callback_data"))
                    .and_then(Value::as_str)?
                    .trim();
                if label.is_empty() || value.is_empty() {
                    None
                } else {
                    Some((label.to_string(), value.to_string()))
                }
            } else if let Some(pair) = item.as_array()
                && pair.len() >= 2
            {
                let label = pair[0].as_str()?.trim();
                let value = pair[1].as_str()?.trim();
                if label.is_empty() || value.is_empty() {
                    None
                } else {
                    Some((label.to_string(), value.to_string()))
                }
            } else {
                None
            }
        })
        .collect()
}

pub(super) fn build_outbox_im_reply_payload(record: &PulseOutboxRecord) -> ImReplyPayload {
    if let Some(ny_val) = record
        .payload
        .get("needsYou")
        .or_else(|| record.payload.get("needs_you"))
        && let Ok(notification) = serde_json::from_value::<NeedsYouImNotification>(ny_val.clone())
    {
        return chat_notify::format_needs_you_reply_payload(&notification);
    }

    let text = extract_outbox_message_content(&record.payload);
    let title = non_empty_str_field(&record.payload, &["title"]).map(ToOwned::to_owned);
    let buttons = extract_outbox_buttons(&record.payload);
    let is_needs_you = record.target_kind == "user_interaction_mirror"
        || non_empty_str_field(&record.payload, &["kind"])
            .is_some_and(|k| k.eq_ignore_ascii_case("needs_you"));

    ImReplyPayload {
        text,
        title,
        buttons,
        is_needs_you,
    }
}

pub(super) async fn enrich_im_binding_metadata(
    pool: &SqlitePool,
    parsed: &mut ParsedImOutboxTarget,
) -> Value {
    if ensure_bot_v2_schema(pool).await.is_err() {
        return Value::Object(Default::default());
    }

    if let (Some(owner_kind), Some(owner_id)) = (parsed.owner_kind, parsed.owner_id.as_deref()) {
        if let Some(binding_id) = parsed.binding_id.as_deref()
            && let Ok(Some(row)) = BotConnectorBindingDb::get_by_owner_and_binding_id(
                pool, owner_kind, owner_id, binding_id,
            )
            .await
        {
            if parsed.account_id.is_none() {
                parsed.account_id = row.account_id;
            }
            return row.config_json;
        }
        if let Ok(rows) = BotConnectorBindingDb::list_by_owner(pool, owner_kind, owner_id).await {
            for row in rows {
                if !row.enabled || row.connector_kind != ConnectorBindingKind::ImChannel {
                    continue;
                }
                let row_platform = non_empty_str_field(
                    &row.config_json,
                    &["platform", "provider", "kind", "channelKind"],
                )
                .and_then(ImPlatform::parse);
                if row_platform == Some(parsed.platform) {
                    if parsed.account_id.is_none() {
                        parsed.account_id = row.account_id;
                    }
                    return row.config_json;
                }
            }
        }
    }

    if let Ok(rows) =
        BotConnectorBindingDb::list_enabled_by_kind(pool, ConnectorBindingKind::ImChannel).await
    {
        for row in rows {
            let row_channel = non_empty_str_field(&row.config_json, &["channelId", "channel_id"]);
            let row_chat = non_empty_str_field(
                &row.config_json,
                &["chatId", "chat_id", "ownerChatId", "owner_chat_id"],
            );
            let channel_matches = parsed
                .channel_id
                .as_deref()
                .is_some_and(|cid| row_channel == Some(cid) || row.binding_id == cid);
            let chat_matches = row_chat == Some(parsed.chat_id.as_str());
            if channel_matches || chat_matches {
                if parsed.account_id.is_none() {
                    parsed.account_id = row.account_id;
                }
                return row.config_json;
            }
        }
    }

    Value::Object(Default::default())
}

/// Delivers an IM `pulse_outbox` record (`reply_channel`, `user_interaction_mirror`, or
/// `im_reaction_ack`) using credentials resolved from [`CredentialVault`] / `connector_accounts`
/// and automatically clearing any pending `👀` ack reaction upon final reply delivery.
///
/// Exposed with injectable dependencies for deterministic unit tests and `W4-A` host composition.
pub(crate) async fn deliver_im_outbox_record_with_deps(
    pool: &SqlitePool,
    vault: Option<&dyn CredentialVault>,
    reaction_adapter: Option<&dyn ImReactionAdapter>,
    record: &PulseOutboxRecord,
    allow_loopback: bool,
    api_base_override: Option<&str>,
) -> Result<(), String> {
    let mut parsed = parse_im_outbox_target(record).ok_or_else(|| {
        format!(
            "outbox record `{}` ({}) is not an IM target",
            record.id, record.target_kind
        )
    })?;

    let mut config_json = enrich_im_binding_metadata(pool, &mut parsed).await;
    if let Some(rc_config) = record
        .payload
        .get("config")
        .or_else(|| reply_channel_object(&record.payload).and_then(|rc| rc.get("config")))
        && let (Some(dst), Some(src)) = (config_json.as_object_mut(), rc_config.as_object())
    {
        for (k, v) in src {
            dst.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }

    let creds = chat_notify::resolve_im_credentials(
        pool,
        vault,
        parsed.account_id.as_deref(),
        parsed.channel_id.as_deref(),
        Some(parsed.platform),
        &config_json,
    )
    .await;
    let known = creds.known_secrets();

    if record.target_kind == "im_reaction_ack" {
        let default_adapter = match api_base_override {
            Some(base) => HttpImReactionAdapter::with_api_base_override(allow_loopback, base),
            None => HttpImReactionAdapter::new(allow_loopback),
        };
        let adapter: &dyn ImReactionAdapter = reaction_adapter.unwrap_or(&default_adapter);
        let action = parsed.ack_action.as_deref().unwrap_or("add");
        if action.eq_ignore_ascii_case("remove") || action.eq_ignore_ascii_case("clear") {
            let handle = parsed
                .ack_handle
                .clone()
                .or_else(|| {
                    parsed.reply_to_message_id.as_deref().and_then(|mid| {
                        chat_notify::take_pending_ack(parsed.platform, &parsed.chat_id, mid)
                    })
                })
                .or_else(|| {
                    parsed.reply_to_message_id.as_ref().map(|mid| ImAckHandle {
                        platform: parsed.platform,
                        channel_id: parsed.channel_id.clone().unwrap_or_default(),
                        chat_id: parsed.chat_id.clone(),
                        message_id: mid.clone(),
                        reaction_id: parsed.ack_reaction_id.clone(),
                        emoji: parsed
                            .ack_emoji
                            .clone()
                            .unwrap_or_else(|| chat_notify::DEFAULT_ACK_EMOJI.to_string()),
                    })
                });
            if let Some(handle) = handle {
                adapter
                    .remove_ack_reaction(&handle, &creds)
                    .await
                    .map_err(|err| chat_notify::redact_im_error(&err, &known))?;
            }
            return Ok(());
        }

        let mut req = ImAckRequest::eyes(
            parsed.platform,
            parsed.channel_id.clone().unwrap_or_default(),
            parsed.chat_id.clone(),
            parsed.reply_to_message_id.clone(),
            parsed.thread_id.clone(),
        );
        if let Some(emoji) = parsed.ack_emoji.clone() {
            req.emoji = emoji;
        }
        if let Some(handle) = adapter
            .add_ack_reaction(&req, &creds)
            .await
            .map_err(|err| chat_notify::redact_im_error(&err, &known))?
        {
            chat_notify::register_pending_ack(handle);
        }
        return Ok(());
    }

    let reply_payload = build_outbox_im_reply_payload(record);
    let target = ImReplyTarget {
        platform: parsed.platform,
        channel_id: parsed.channel_id.clone(),
        chat_id: parsed.chat_id.clone(),
        reply_to_message_id: parsed.reply_to_message_id.clone(),
        thread_id: parsed.thread_id.clone(),
        message_type: parsed.message_type.clone(),
        ack_handle: parsed.ack_handle.clone(),
    };

    chat_notify::deliver_im_reply(
        &target,
        &reply_payload,
        &creds,
        reaction_adapter,
        allow_loopback,
        api_base_override,
    )
    .await
    .map_err(|err| chat_notify::redact_im_error(&err, &known))
}

pub(super) fn extract_reply_channel_destination(payload: &Value) -> Option<String> {
    let from_rc = |rc: &Value| -> Option<String> {
        if let Some(s) = rc.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
        let obj = rc.as_object()?;
        let source_kind = obj
            .get("sourceKind")
            .or_else(|| obj.get("source_kind"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let thread_id = obj
            .get("threadId")
            .or_else(|| obj.get("thread_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let channel_id = obj
            .get("channelId")
            .or_else(|| obj.get("channel_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if source_kind.eq_ignore_ascii_case("github") {
            return thread_id
                .map(str::to_string)
                .or_else(|| channel_id.map(|c| c.to_string()));
        }
        thread_id.or(channel_id).map(str::to_string)
    };

    if let Some(rc) = payload
        .get("replyChannel")
        .or_else(|| payload.get("reply_channel"))
        && let Some(found) = from_rc(rc)
    {
        return Some(found);
    }
    if let Some(rc) = payload
        .get("replyChannels")
        .or_else(|| payload.get("reply_channels"))
        .and_then(|v| v.get(0))
        && let Some(found) = from_rc(rc)
    {
        return Some(found);
    }
    payload
        .get("threadKey")
        .or_else(|| payload.get("thread_key"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub(super) fn looks_like_github_comment_target(destination: &str) -> bool {
    let trimmed = destination
        .trim()
        .strip_prefix("github:")
        .unwrap_or(destination.trim())
        .trim();
    if trimmed.contains("api.github.com/repos/") {
        return true;
    }
    if let Some((repo, num)) = trimmed.split_once('#') {
        let segs: Vec<&str> = repo.trim().split('/').filter(|s| !s.is_empty()).collect();
        return segs.len() == 2
            && !num.trim().is_empty()
            && num.trim().chars().all(|c| c.is_ascii_digit());
    }
    if let Some((repo, sha)) = trimmed.split_once('@') {
        let segs: Vec<&str> = repo.trim().split('/').filter(|s| !s.is_empty()).collect();
        return segs.len() == 2 && !sha.trim().is_empty() && !sha.contains('/');
    }
    false
}

pub(super) fn extract_github_repo_hint(destination: &str) -> Option<String> {
    let trimmed = destination
        .trim()
        .strip_prefix("github:")
        .unwrap_or(destination.trim())
        .trim();
    if let Some((_, after_repos)) = trimmed.split_once("/repos/") {
        let segs: Vec<&str> = after_repos.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() >= 2 {
            return Some(format!("{}/{}", segs[0], segs[1]));
        }
    }
    if let Some((repo_part, _)) = trimmed.split_once('#').or_else(|| trimmed.split_once('@')) {
        let segs: Vec<&str> = repo_part
            .trim()
            .trim_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if segs.len() == 2 {
            return Some(format!("{}/{}", segs[0], segs[1]));
        }
    }
    None
}

pub(super) fn extract_outbox_destination(payload: &Value) -> String {
    for key in ["destination", "channel", "target", "url"] {
        if let Some(raw) = payload.get(key).and_then(Value::as_str) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

pub(super) fn extract_outbox_headers(payload: &Value) -> Vec<(String, String)> {
    let Some(obj) = payload.get("headers").and_then(Value::as_object) else {
        return Vec::new();
    };
    obj.iter()
        .filter_map(|(k, v)| {
            let key = k.trim();
            let val = v.as_str()?.trim();
            if key.is_empty() {
                None
            } else {
                Some((key.to_string(), val.to_string()))
            }
        })
        .collect()
}

pub(super) fn extract_outbox_message_content(payload: &Value) -> String {
    if let Some(rt) = payload.get("renderedText").and_then(Value::as_str) {
        return rt.to_string();
    }
    if let Some(inner) = payload.get("payload") {
        if let Some(s) = inner.as_str() {
            return s.to_string();
        }
        for key in ["content", "text", "message", "body"] {
            if let Some(s) = inner.get(key).and_then(Value::as_str) {
                return s.to_string();
            }
        }
    }
    if let (Some(title), Some(body)) = (
        payload.get("title").and_then(Value::as_str),
        payload.get("body").and_then(Value::as_str),
    ) {
        return if body.trim().is_empty() {
            title.to_string()
        } else {
            format!("{title}\n\n{body}")
        };
    }
    serde_json::to_string(payload.get("payload").unwrap_or(payload))
        .unwrap_or_else(|_| "{}".to_string())
}

pub(super) fn parse_github_comment_destination_with_base(
    destination: &str,
    api_base: &str,
) -> Result<(String, Option<String>, Option<String>), String> {
    let trimmed = destination
        .trim()
        .strip_prefix("github:")
        .unwrap_or(destination.trim())
        .trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let dest_url = Url::parse(trimmed)
            .map_err(|err| format!("invalid github_comment URL `{trimmed}`: {err}"))?;
        let base_url = Url::parse(api_base.trim())
            .map_err(|err| format!("invalid GitHub apiBaseUrl `{api_base}`: {err}"))?;
        if dest_url.origin() != base_url.origin() {
            return Err(format!(
                "github_comment URL `{trimmed}` origin does not match configured GitHub API origin `{api_base}`"
            ));
        }
        let gh_endpoint = trimmed
            .split("/repos/")
            .nth(1)
            .map(|p| format!("repos/{}", p.trim_start_matches('/')))
            .filter(|p| p.len() > "repos/".len());
        let repo_hint = gh_endpoint.as_deref().and_then(|ep| {
            let segs: Vec<&str> = ep.split('/').collect();
            if segs.len() >= 3 && segs[0] == "repos" {
                Some(format!("{}/{}", segs[1], segs[2]))
            } else {
                None
            }
        });
        return Ok((trimmed.to_string(), gh_endpoint, repo_hint));
    }

    let base = api_base.trim().trim_end_matches('/');
    if let Some((repo_part, num_part)) = trimmed.split_once('#') {
        let repo = repo_part.trim().trim_matches('/');
        let number = num_part.trim();
        let segs: Vec<&str> = repo.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() == 2 && !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
            let norm_repo = format!("{}/{}", segs[0], segs[1]);
            let endpoint = format!("repos/{norm_repo}/issues/{number}/comments");
            let url = format!("{base}/{endpoint}");
            return Ok((url, Some(endpoint), Some(norm_repo)));
        }
    }

    if let Some((repo_part, sha_part)) = trimmed.split_once('@') {
        let repo = repo_part.trim().trim_matches('/');
        let sha = sha_part.trim();
        let segs: Vec<&str> = repo.split('/').filter(|s| !s.is_empty()).collect();
        if segs.len() == 2
            && !sha.is_empty()
            && !sha.contains('/')
            && !sha.contains(char::is_whitespace)
        {
            let norm_repo = format!("{}/{}", segs[0], segs[1]);
            let endpoint = format!("repos/{norm_repo}/commits/{sha}/comments");
            let url = format!("{base}/{endpoint}");
            return Ok((url, Some(endpoint), Some(norm_repo)));
        }
    }

    Err(format!(
        "invalid github_comment destination `{trimmed}` (expected `owner/repo#number`, `owner/repo@sha`, or `http(s)://.../comments`)"
    ))
}

pub(super) async fn post_github_comment_via_gh_cli(
    endpoint: &str,
    body: &str,
) -> Result<(), String> {
    let body_arg = format!("body={body}");
    let child = tokio::process::Command::new("gh")
        .args(["api", endpoint, "-f", &body_arg])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to spawn `gh api`: {err}"))?;
    let output = tokio::time::timeout(Duration::from_secs(8), child.wait_with_output())
        .await
        .map_err(|_| "`gh api` timed out after 8s".to_string())?
        .map_err(|err| format!("`gh api` failed: {err}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(format!("`gh api {endpoint}` failed: {}", stderr.trim()))
    }
}

pub(super) async fn post_json_webhook(
    url: &str,
    body: &Value,
    headers: &[(String, String)],
    allow_loopback: bool,
) -> Result<(), String> {
    let client =
        build_safe_outbound_client(url, allow_loopback, Duration::from_secs(5), None).await?;
    let mut req = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json");
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let response = req
        .json(body)
        .send()
        .await
        .map_err(|err| format!("outbox webhook POST `{url}` failed: {err}"))?;

    if response.status().is_success() {
        Ok(())
    } else {
        Err(format!(
            "outbox webhook POST `{url}` returned HTTP {}",
            response.status()
        ))
    }
}
