//! Cross-Bot 1v1 DM and cross-GroupSpace collaboration bridge for `dimo space list|read|post`.
//!
//! Enables any Bot v2 Coordinator (whether in a 1v1 DM or GroupSpace) to discover all active
//! BotSpaces and GroupSpaces, read recent messages, send 1v1 private messages to peer Bots,
//! and post messages into any GroupSpace — including groups the sender Bot is not a member of.

use bots::group::GroupSpaceV2Detail;

use super::*;
use crate::bot_mcp_tools::BotMcpCallerClaims;

const DEFAULT_SPACE_READ_LIMIT: usize = 20;
const MAX_SPACE_READ_LIMIT: usize = 100;
const MAX_SPACE_POST_DELAY_SECS: u64 = 86_400;

enum ResolvedSpaceTarget {
    Bot(BotRecord),
    Group(GroupSpaceV2Detail),
}

pub(super) fn contains_bot_mention(content: &str, name_or_id: &str) -> bool {
    let needle = name_or_id.trim();
    if needle.is_empty() {
        return false;
    }
    let lower_content = content.to_lowercase();
    let token = format!("@{}", needle.to_lowercase());
    let mut start = 0;
    while let Some(offset) = lower_content[start..].find(&token) {
        let abs = start + offset;
        let after_idx = abs + token.len();
        let before_ok = abs == 0
            || lower_content[..abs].chars().next_back().is_none_or(|c| {
                c.is_whitespace()
                    || matches!(c, '(' | '[' | '{' | ',' | ':' | ';' | '，' | '：' | '（')
            });
        let after_ok = lower_content[after_idx..].chars().next().is_none_or(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    ',' | '.'
                        | ':'
                        | ';'
                        | '!'
                        | '?'
                        | ')'
                        | ']'
                        | '}'
                        | '，'
                        | '。'
                        | '：'
                        | '！'
                        | '？'
                        | '）'
                )
        });
        if before_ok && after_ok {
            return true;
        }
        start = after_idx;
    }
    false
}

impl BotRuntime {
    /// Handles `dimo space list|read|post` (`BrokerMessage::Collaborate`) against Bot v2
    /// Bots and GroupSpaces.
    ///
    /// Returns `Ok(Some(payload))` when handled by Bot v2, or `Ok(None)` when a non-Bot caller
    /// targets a legacy collaboration space so the caller can fall through to `DelegationListener`.
    pub async fn handle_space_collaboration(
        &self,
        claims: Option<BotMcpCallerClaims>,
        tool_name: &str,
        arguments: Value,
    ) -> BotResult<Option<Value>> {
        if let Some(ref c) = claims
            && c.is_worker()
        {
            return Err(BotError::GuardRejected {
                guard: "worker_collaboration_forbidden".to_string(),
                reason: "collaboration is not enabled for Bot Worker tokens".to_string(),
            });
        }

        match tool_name {
            "list_spaces" => self.space_list(claims.as_ref(), &arguments).await,
            "read_space_messages" | "list_space_messages" => {
                self.space_read(claims.as_ref(), &arguments).await
            }
            "post_space_message" | "post_to_space" => {
                self.space_post(claims.as_ref(), &arguments).await
            }
            _ => Ok(None),
        }
    }

    async fn resolve_caller_identity(
        &self,
        claims: Option<&BotMcpCallerClaims>,
    ) -> (Option<String>, String) {
        let Some(claims) = claims else {
            return (None, "User".to_string());
        };
        let bot_name = self
            .homes
            .get_bot(&claims.bot_id)
            .await
            .map(|b| b.name)
            .unwrap_or_else(|_| claims.bot_id.clone());
        (Some(claims.bot_id.clone()), bot_name)
    }

    async fn resolve_space_target(
        &self,
        raw_identifier: &str,
    ) -> BotResult<Option<ResolvedSpaceTarget>> {
        let query = raw_identifier.trim();
        if query.is_empty() {
            return Ok(None);
        }

        // 1. Exact ID lookup (Bot first, then Group).
        if let Ok(bot) = self.homes.get_bot(query).await {
            return Ok(Some(ResolvedSpaceTarget::Bot(bot)));
        }
        if let Ok(group) = self.groups.get_group(query).await {
            return Ok(Some(ResolvedSpaceTarget::Group(group)));
        }

        // 2. Case-insensitive slug or display name lookup across non-archived Bots & Groups.
        let query_lower = query.to_lowercase();
        let bots = self.homes.list_bots(None).await.unwrap_or_default();
        let bot_matches: Vec<BotRecord> = bots
            .into_iter()
            .filter(|b| b.status != BotStatus::Archived)
            .filter(|b| {
                b.slug.to_lowercase() == query_lower || b.name.trim().to_lowercase() == query_lower
            })
            .collect();

        let groups = self.groups.list_groups(None).await.unwrap_or_default();
        let group_matches: Vec<GroupSpaceV2Record> = groups
            .into_iter()
            .filter(|g| g.status != BotStatus::Archived)
            .filter(|g| {
                g.slug.to_lowercase() == query_lower || g.name.trim().to_lowercase() == query_lower
            })
            .collect();

        let total = bot_matches.len() + group_matches.len();
        if total > 1 {
            let candidates: Vec<String> = bot_matches
                .iter()
                .map(|b| format!("{} (bot: {})", b.name, b.id))
                .chain(
                    group_matches
                        .iter()
                        .map(|g| format!("{} (group: {})", g.name, g.id)),
                )
                .collect();
            return Err(BotError::InvalidInput(format!(
                "ambiguous space `{query}` matched multiple targets: {}; pass an exact space_id",
                candidates.join(", ")
            )));
        }
        if let Some(bot) = bot_matches.into_iter().next() {
            return Ok(Some(ResolvedSpaceTarget::Bot(bot)));
        }
        if let Some(group) = group_matches.into_iter().next() {
            let detail = self.groups.get_group(&group.id).await?;
            return Ok(Some(ResolvedSpaceTarget::Group(detail)));
        }

        Ok(None)
    }

    async fn space_list(
        &self,
        claims: Option<&BotMcpCallerClaims>,
        arguments: &Value,
    ) -> BotResult<Option<Value>> {
        let filter = arguments
            .get("space_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (caller_bot_id, caller_bot_name) = self.resolve_caller_identity(claims).await;
        let all_bots = self.homes.list_bots(None).await.unwrap_or_default();
        let bot_by_id: HashMap<String, BotRecord> = all_bots
            .iter()
            .cloned()
            .map(|b| (b.id.clone(), b))
            .collect();

        if let Some(space_id) = filter {
            let Some(target) = self.resolve_space_target(space_id).await? else {
                if claims.is_some() {
                    return Err(BotError::NotFound(format!("space `{space_id}`")));
                }
                return Ok(None);
            };
            let payload = match target {
                ResolvedSpaceTarget::Bot(bot) => {
                    let is_self = caller_bot_id.as_deref() == Some(bot.id.as_str());
                    json!({
                        "space_id": bot.id,
                        "space_name": bot.name,
                        "slug": bot.slug,
                        "kind": "bot",
                        "status": bot.status.as_str(),
                        "is_self": is_self,
                        "can_post": bot.status != BotStatus::Archived && !is_self,
                        "my_bot_id": caller_bot_id,
                        "my_bot_name": caller_bot_name,
                        "default_agent_id": bot.default_agent_id,
                        "default_model": bot.default_model,
                    })
                }
                ResolvedSpaceTarget::Group(detail) => format_group_space_summary(
                    &detail,
                    &bot_by_id,
                    caller_bot_id.as_deref(),
                    &caller_bot_name,
                ),
            };
            return Ok(Some(payload));
        }

        // For non-Bot callers listing all spaces without filter, only take over when there is
        // no legacy session context; callers with a legacy session fall through via product_mcp.
        if claims.is_none() {
            return Ok(None);
        }

        let mut spaces = Vec::new();
        for bot in &all_bots {
            if bot.status == BotStatus::Archived {
                continue;
            }
            let is_self = caller_bot_id.as_deref() == Some(bot.id.as_str());
            spaces.push(json!({
                "space_id": bot.id,
                "space_name": bot.name,
                "slug": bot.slug,
                "kind": "bot",
                "status": bot.status.as_str(),
                "is_self": is_self,
                "can_post": !is_self,
                "default_agent_id": bot.default_agent_id,
                "default_model": bot.default_model,
            }));
        }

        let groups = self.groups.list_groups(None).await.unwrap_or_default();
        for group in groups {
            if group.status == BotStatus::Archived {
                continue;
            }
            if let Ok(detail) = self.groups.get_group(&group.id).await {
                spaces.push(format_group_space_summary(
                    &detail,
                    &bot_by_id,
                    caller_bot_id.as_deref(),
                    &caller_bot_name,
                ));
            }
        }

        Ok(Some(json!({
            "is_space_session": true,
            "my_bot_id": caller_bot_id,
            "my_bot_name": caller_bot_name,
            "spaces": spaces,
            "usage_hint": "Use `dimo space post <space_id> --message \"...\" --json` to send a 1v1 DM to any Bot or post to any GroupSpace (including groups you are not a member of). Pass `--to <member>` to mention specific group members.",
        })))
    }

    async fn space_read(
        &self,
        claims: Option<&BotMcpCallerClaims>,
        arguments: &Value,
    ) -> BotResult<Option<Value>> {
        let space_id = arguments
            .get("space_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BotError::InvalidInput("missing required `space_id`".to_string()))?;

        let Some(target) = self.resolve_space_target(space_id).await? else {
            if claims.is_some() {
                return Err(BotError::NotFound(format!("space `{space_id}`")));
            }
            return Ok(None);
        };

        let since_seq = arguments.get("since_seq").and_then(Value::as_i64);
        let limit = arguments
            .get("limit")
            .and_then(Value::as_u64)
            .map(|n| (n as usize).clamp(1, MAX_SPACE_READ_LIMIT))
            .unwrap_or(DEFAULT_SPACE_READ_LIMIT);

        match target {
            ResolvedSpaceTarget::Group(detail) => {
                let raw_messages = self
                    .list_group_chat_messages(&detail.group.id, Some(MAX_SPACE_READ_LIMIT))
                    .await?;
                let mut messages = Vec::new();
                for (idx, msg) in raw_messages.into_iter().enumerate() {
                    let seq = (idx + 1) as i64;
                    if let Some(since) = since_seq
                        && seq <= since
                    {
                        continue;
                    }
                    let replies: Vec<Value> = msg
                        .dispatched_turns
                        .iter()
                        .filter_map(|turn| {
                            let content = turn
                                .fallback_content
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())?;
                            Some(json!({
                                "bot_id": turn.bot_id,
                                "sender_name": turn.fallback_sender_name.as_deref().unwrap_or(turn.bot_id.as_str()),
                                "content": content,
                                "turn_id": turn.turn_id,
                            }))
                        })
                        .collect();
                    messages.push(json!({
                        "seq": seq,
                        "id": msg.id,
                        "sender_name": msg.sender_name.unwrap_or_else(|| "User".to_string()),
                        "content": msg.content,
                        "routed_bot_ids": msg.routed_bot_ids,
                        "replies": replies,
                        "created_at": msg.created_at,
                    }));
                }
                if messages.len() > limit {
                    messages = messages.split_off(messages.len() - limit);
                }
                Ok(Some(json!({
                    "space_id": detail.group.id,
                    "space_name": detail.group.name,
                    "kind": "group",
                    "messages": messages,
                })))
            }
            ResolvedSpaceTarget::Bot(bot) => {
                let messages = self.read_bot_dm_messages(&bot, since_seq, limit).await?;
                Ok(Some(json!({
                    "space_id": bot.id,
                    "space_name": bot.name,
                    "kind": "bot",
                    "messages": messages,
                })))
            }
        }
    }

    async fn read_bot_dm_messages(
        &self,
        bot: &BotRecord,
        since_seq: Option<i64>,
        limit: usize,
    ) -> BotResult<Vec<Value>> {
        let Some(conv_uuid) = self.find_active_bot_dm_conversation(&bot.id).await else {
            return Ok(Vec::new());
        };
        let rows = sqlx::query(
            "SELECT sort_index, row_json FROM conversation_timeline_rows
             WHERE conversation_id = ?
               AND deleted_sequence IS NULL
             ORDER BY sort_index DESC
             LIMIT ?",
        )
        .bind(conv_uuid)
        .bind((limit * 3).min(MAX_SPACE_READ_LIMIT * 3) as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let mut items = Vec::new();
        for row in rows.into_iter().rev() {
            let sort_index = row.try_get::<i64, _>("sort_index").unwrap_or_default();
            if let Some(since) = since_seq
                && sort_index <= since
            {
                continue;
            }
            let Ok(raw) = row.try_get::<String, _>("row_json") else {
                continue;
            };
            let Ok(timeline_row) = serde_json::from_str::<TimelineRow>(&raw) else {
                continue;
            };
            let ConversationTimelineRow::MessageTurn { turn, .. } = timeline_row.row else {
                continue;
            };
            if turn.role == TurnRole::System {
                continue;
            }
            let text_parts: Vec<&str> = turn
                .blocks
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text { text } => {
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            None
                        } else {
                            Some(trimmed)
                        }
                    }
                    _ => None,
                })
                .collect();
            if text_parts.is_empty() {
                continue;
            }
            let joined = text_parts.join("\n");
            if turn.role == TurnRole::User && is_hidden_internal_user_prompt(&joined) {
                continue;
            }
            let (role, sender_name) = match turn.role {
                TurnRole::Assistant => ("assistant", bot.name.as_str()),
                TurnRole::User => ("user", "User"),
                TurnRole::System => continue,
            };
            let created_at = turn
                .completed_at
                .unwrap_or(turn.timestamp)
                .to_rfc3339_opts(SecondsFormat::Millis, true);
            items.push(json!({
                "seq": sort_index,
                "id": turn.id.to_string(),
                "role": role,
                "sender_name": sender_name,
                "content": joined,
                "created_at": created_at,
            }));
        }
        if items.len() > limit {
            items = items.split_off(items.len() - limit);
        }
        Ok(items)
    }

    async fn find_active_bot_dm_conversation(&self, bot_id: &str) -> Option<Uuid> {
        if ensure_migration_state_table(&self.pool).await.is_err() {
            return None;
        }
        for prefix in [
            COORDINATOR_CHAT_KEY_PREFIX,
            COORDINATOR_PRIMARY_CHAT_KEY_PREFIX,
        ] {
            let key = format!("{prefix}{bot_id}");
            if let Ok(Some(mapping)) =
                get_migration_mapping(&self.pool, MigrationEntityKind::Run, &key).await
                && let Some(raw) = mapping.primary_conversation_id.as_deref()
                && let Ok(uuid) = Uuid::parse_str(raw)
                && Session::find_by_id(&self.pool, uuid)
                    .await
                    .ok()
                    .flatten()
                    .is_some()
            {
                return Some(uuid);
            }
        }
        if let Ok(migrated) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in migrated {
                if entry.v2_id == bot_id
                    && let Some(raw) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw)
                    && Session::find_by_id(&self.pool, uuid)
                        .await
                        .ok()
                        .flatten()
                        .is_some()
                {
                    return Some(uuid);
                }
            }
        }
        None
    }

    async fn space_post(
        &self,
        claims: Option<&BotMcpCallerClaims>,
        arguments: &Value,
    ) -> BotResult<Option<Value>> {
        let space_id = arguments
            .get("space_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BotError::InvalidInput("missing required `space_id`".to_string()))?;

        let content = arguments
            .get("content")
            .or_else(|| arguments.get("message"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BotError::InvalidInput("message content cannot be empty".to_string()))?
            .to_string();

        let to_recipients: Vec<String> = arguments
            .get("to")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let delay_seconds = arguments
            .get("delay_seconds")
            .or_else(|| arguments.get("delaySeconds"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if delay_seconds > MAX_SPACE_POST_DELAY_SECS {
            return Err(BotError::InvalidInput(format!(
                "delay_seconds cannot exceed {MAX_SPACE_POST_DELAY_SECS}"
            )));
        }

        let Some(target) = self.resolve_space_target(space_id).await? else {
            if claims.is_some() {
                return Err(BotError::NotFound(format!("space `{space_id}`")));
            }
            return Ok(None);
        };

        let (caller_bot_id, caller_bot_name) = self.resolve_caller_identity(claims).await;

        match target {
            ResolvedSpaceTarget::Bot(target_bot) => {
                if caller_bot_id.as_deref() == Some(target_bot.id.as_str()) {
                    return Err(BotError::InvalidInput(
                        "cannot send a cross-bot 1v1 DM to yourself; reply directly in your own conversation"
                            .to_string(),
                    ));
                }
                if target_bot.status == BotStatus::Archived {
                    return Err(BotError::InvalidInput(format!(
                        "bot `{}` is archived and cannot accept new messages",
                        target_bot.id
                    )));
                }

                let (agent_text, display_text, sender_bot_tuple) =
                    if let Some(ref sender_id) = caller_bot_id {
                        let (agent_prompt, ui_display) =
                            format_cross_bot_dm_envelope(&caller_bot_name, sender_id, &content);
                        (
                            agent_prompt,
                            Some(ui_display),
                            Some((sender_id.clone(), caller_bot_name.clone())),
                        )
                    } else {
                        (content.clone(), None, None)
                    };

                if delay_seconds > 0 {
                    let runtime = self.clone();
                    let target_id = target_bot.id.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(delay_seconds)).await;
                        if let Ok(bot) = runtime.homes.get_bot(&target_id).await {
                            let sender_ref = sender_bot_tuple
                                .as_ref()
                                .map(|(id, name)| (id.as_str(), name.as_str()));
                            let _ = runtime
                                .send_bot_chat_message_inner(
                                    &bot,
                                    None,
                                    &agent_text,
                                    display_text,
                                    Vec::new(),
                                    Vec::new(),
                                    "bot_space_post",
                                    sender_ref,
                                    false,
                                    ConversationInputVisibility::User,
                                    None,
                                )
                                .await;
                        }
                    });
                    return Ok(Some(json!({
                        "delivered": false,
                        "scheduled": true,
                        "delay_seconds": delay_seconds,
                        "kind": "bot",
                        "space_id": target_bot.id,
                        "space_name": target_bot.name,
                        "sender_bot_id": caller_bot_id,
                        "sender_name": caller_bot_name,
                    })));
                }

                let sender_ref = sender_bot_tuple
                    .as_ref()
                    .map(|(id, name)| (id.as_str(), name.as_str()));
                let sent = self
                    .send_bot_chat_message_inner(
                        &target_bot,
                        None,
                        &agent_text,
                        display_text,
                        Vec::new(),
                        Vec::new(),
                        "bot_space_post",
                        sender_ref,
                        false,
                        ConversationInputVisibility::User,
                        None,
                    )
                    .await?;

                Ok(Some(json!({
                    "delivered": true,
                    "kind": "bot",
                    "space_id": target_bot.id,
                    "space_name": target_bot.name,
                    "sender_bot_id": caller_bot_id,
                    "sender_name": caller_bot_name,
                    "conversation_id": sent.conversation_id,
                    "turn_id": sent.turn_id,
                })))
            }
            ResolvedSpaceTarget::Group(detail) => {
                if detail.group.status != BotStatus::Active {
                    return Err(BotError::InvalidInput(format!(
                        "group `{}` is {} and cannot accept new messages",
                        detail.group.id,
                        detail.group.status.as_str()
                    )));
                }
                let is_member = caller_bot_id
                    .as_deref()
                    .is_some_and(|cid| detail.memberships.iter().any(|m| m.bot_id == cid));
                let all_bots = self.homes.list_bots(None).await.unwrap_or_default();
                let bot_by_id: HashMap<String, BotRecord> =
                    all_bots.into_iter().map(|b| (b.id.clone(), b)).collect();

                let effective_content =
                    prepend_group_mentions(&content, &to_recipients, &detail, &bot_by_id);

                if delay_seconds > 0 {
                    let runtime = self.clone();
                    let group_id = detail.group.id.clone();
                    let sender_label = caller_bot_name.clone();
                    let sender_id = caller_bot_id.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(delay_seconds)).await;
                        let _ = runtime
                            .send_group_chat_message_inner(
                                &group_id,
                                &effective_content,
                                Some(&sender_label),
                                sender_id.as_deref(),
                                Vec::new(),
                                Vec::new(),
                            )
                            .await;
                    });
                    return Ok(Some(json!({
                        "delivered": false,
                        "scheduled": true,
                        "delay_seconds": delay_seconds,
                        "kind": "group",
                        "space_id": detail.group.id,
                        "space_name": detail.group.name,
                        "sender_bot_id": caller_bot_id,
                        "sender_name": caller_bot_name,
                        "is_member": is_member,
                    })));
                }

                let sent = self
                    .send_group_chat_message_inner(
                        &detail.group.id,
                        &effective_content,
                        Some(&caller_bot_name),
                        caller_bot_id.as_deref(),
                        Vec::new(),
                        Vec::new(),
                    )
                    .await?;

                Ok(Some(json!({
                    "delivered": true,
                    "kind": "group",
                    "space_id": sent.group_id,
                    "space_name": detail.group.name,
                    "sender_bot_id": caller_bot_id,
                    "sender_name": caller_bot_name,
                    "is_member": is_member,
                    "message_id": sent.message_id,
                    "created_at": sent.created_at,
                    "routed_bot_ids": sent.routed_bot_ids,
                    "dispatched_turns": sent.dispatched_turns,
                })))
            }
        }
    }
}

fn format_group_space_summary(
    detail: &GroupSpaceV2Detail,
    bot_by_id: &HashMap<String, BotRecord>,
    caller_bot_id: Option<&str>,
    caller_bot_name: &str,
) -> Value {
    let is_member =
        caller_bot_id.is_some_and(|cid| detail.memberships.iter().any(|m| m.bot_id == cid));
    let members: Vec<Value> = detail
        .memberships
        .iter()
        .map(|m| {
            let bot = bot_by_id.get(&m.bot_id);
            json!({
                "bot_id": m.bot_id,
                "name": bot.map(|b| b.name.as_str()).unwrap_or(m.bot_id.as_str()),
                "slug": bot.map(|b| b.slug.as_str()),
                "role": m.role.as_str(),
                "is_self": caller_bot_id == Some(m.bot_id.as_str()),
            })
        })
        .collect();

    json!({
        "space_id": detail.group.id,
        "space_name": detail.group.name,
        "slug": detail.group.slug,
        "kind": "group",
        "status": detail.group.status.as_str(),
        "governance_mode": detail.group.governance_mode.as_str(),
        "is_member": is_member,
        "can_post": detail.group.status == BotStatus::Active,
        "my_bot_id": caller_bot_id,
        "my_bot_name": caller_bot_name,
        "members": members,
    })
}

fn prepend_group_mentions(
    content: &str,
    to_recipients: &[String],
    detail: &GroupSpaceV2Detail,
    bot_by_id: &HashMap<String, BotRecord>,
) -> String {
    if to_recipients.is_empty() {
        return content.to_string();
    }
    let mut prefix_mentions = Vec::new();
    for raw in to_recipients {
        let trimmed = raw.trim().trim_start_matches('@').trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        let resolved_name = detail
            .memberships
            .iter()
            .find_map(|m| {
                let bot = bot_by_id.get(&m.bot_id);
                if m.bot_id.to_lowercase() == lower {
                    return Some(
                        bot.map(|b| b.name.clone())
                            .unwrap_or_else(|| m.bot_id.clone()),
                    );
                }
                if let Some(bot) = bot
                    && (bot.slug.to_lowercase() == lower || bot.name.trim().to_lowercase() == lower)
                {
                    return Some(bot.name.clone());
                }
                None
            })
            .unwrap_or_else(|| trimmed.to_string());

        if !contains_bot_mention(content, &resolved_name) {
            let tag = format!("@{resolved_name}");
            if !prefix_mentions.contains(&tag) {
                prefix_mentions.push(tag);
            }
        }
    }
    if prefix_mentions.is_empty() {
        content.to_string()
    } else {
        format!("{} {content}", prefix_mentions.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use api_types::bot_v2::{CreateBotRequest, GroupGovernanceMode, GroupMemberRole};
    use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};
    use delegation::{
        ChildStatusLookup, ChildStatusRecord, ConnectionSpawner, DelegationBroker,
        DelegationCompletedEvent, DelegationConfig, DelegationError, DelegationEventEmitter,
        DelegationLink, DelegationListener, DelegationMetaWriter, DelegationStartedEvent,
        DepthLookup, SpawnerError, TokenEntry, TokenRegistry,
    };
    use delegation_proto::{BrokerCollaborateRequest, BrokerMessage, BrokerResponse};
    use plugins::OfficialMcpRuntime;

    use super::*;
    use crate::{
        bot_mcp_tools::{BotMcpToolsContext, BotMcpToolsHost, BotSessionTokenRegistry},
        bot_runtime::test_support::build_bot_host_test_harness,
        product_mcp::{
            ProductMcpCommandHost, bot_coordinator_token_permissions, bot_worker_token_permissions,
            start_product_mcp_gateway_with_bot_tools,
        },
    };

    #[tokio::test]
    async fn bot_coordinator_can_list_read_and_post_1v1_dm_and_non_member_group() {
        let harness = build_bot_host_test_harness().await;
        let bots = &harness.bots;

        let researcher = bots
            .homes
            .create_bot(CreateBotRequest {
                name: "调研专家".to_string(),
                slug: Some("researcher".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: Some(false),
                avatar_json: None,
                skip_bootstrap_greeting: true,
                initial_session_mode: None,
                initial_session_config: None,
                preferred_language: None,
            })
            .await
            .expect("create researcher bot");

        let gmail_bot = bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Gmail管家".to_string(),
                slug: Some("gmail-manager".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: Some(false),
                avatar_json: None,
                skip_bootstrap_greeting: true,
                initial_session_mode: None,
                initial_session_config: None,
                preferred_language: None,
            })
            .await
            .expect("create gmail bot");

        let release_bot = bots
            .homes
            .create_bot(CreateBotRequest {
                name: "发布管家".to_string(),
                slug: Some("release-manager".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: Some(false),
                avatar_json: None,
                skip_bootstrap_greeting: true,
                initial_session_mode: None,
                initial_session_config: None,
                preferred_language: None,
            })
            .await
            .expect("create release bot");

        // Group containing ONLY Gmail管家 + 发布管家 (调研专家 is NOT a member!)
        let group_detail = bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "运维联动群".to_string(),
                slug: Some("ops-sync".to_string()),
                charter_markdown: None,
                governance_mode: GroupGovernanceMode::LeadCoordinated,
                tag_hue: None,
                members: vec![
                    GroupMemberAssignment {
                        bot_id: gmail_bot.id.clone(),
                        role: GroupMemberRole::Lead,
                    },
                    GroupMemberAssignment {
                        bot_id: release_bot.id.clone(),
                        role: GroupMemberRole::Member,
                    },
                ],
            })
            .await
            .expect("create group");

        let caller_claims = BotMcpCallerClaims::coordinator(&researcher.id);

        // 1. list_spaces discovers all peer Bots and Groups (including non-member group)
        let listed = bots
            .handle_space_collaboration(Some(caller_claims.clone()), "list_spaces", json!({}))
            .await
            .expect("list_spaces")
            .expect("handled by bot v2");

        assert_eq!(listed["is_space_session"], true);
        assert_eq!(listed["my_bot_id"], researcher.id);
        let spaces = listed["spaces"].as_array().expect("spaces array");
        let gmail_entry = spaces
            .iter()
            .find(|s| s["space_id"] == gmail_bot.id)
            .expect("gmail bot listed");
        assert_eq!(gmail_entry["kind"], "bot");
        assert_eq!(gmail_entry["can_post"], true);

        let self_entry = spaces
            .iter()
            .find(|s| s["space_id"] == researcher.id)
            .expect("self bot listed");
        assert_eq!(self_entry["is_self"], true);
        assert_eq!(self_entry["can_post"], false);

        let group_entry = spaces
            .iter()
            .find(|s| s["space_id"] == group_detail.group.id)
            .expect("non-member group listed");
        assert_eq!(group_entry["kind"], "group");
        assert_eq!(group_entry["is_member"], false);
        assert_eq!(group_entry["can_post"], true);

        // 2. Self-DM is rejected cleanly
        let self_err = bots
            .handle_space_collaboration(
                Some(caller_claims.clone()),
                "post_space_message",
                json!({
                    "space_id": researcher.id,
                    "content": "ping self",
                }),
            )
            .await
            .expect_err("self-DM must fail");
        assert!(matches!(self_err, BotError::InvalidInput(_)));

        // 3. 1v1 DM to peer Bot by display name ("Gmail管家") succeeds with sender attribution
        let dm_res = bots
            .handle_space_collaboration(
                Some(caller_claims.clone()),
                "post_space_message",
                json!({
                    "space_id": "Gmail管家",
                    "content": "请查一下昨天来自 Anthropic 的邮件",
                }),
            )
            .await
            .expect("1v1 DM post")
            .expect("handled");
        assert_eq!(dm_res["delivered"], true);
        assert_eq!(dm_res["kind"], "bot");
        assert_eq!(dm_res["space_id"], gmail_bot.id);
        assert_eq!(dm_res["sender_bot_id"], researcher.id);
        assert_eq!(dm_res["sender_name"], "调研专家");

        // 4. Posting to a GroupSpace the sender Bot is NOT a member of succeeds & resolves `--to`
        let group_res = bots
            .handle_space_collaboration(
                Some(caller_claims.clone()),
                "post_space_message",
                json!({
                    "space_id": group_detail.group.id,
                    "content": "最新调研结论已同步，请评估发布窗口",
                    "to": [release_bot.id.clone()],
                }),
            )
            .await
            .expect("cross-group post")
            .expect("handled");
        assert_eq!(group_res["delivered"], true);
        assert_eq!(group_res["kind"], "group");
        assert_eq!(group_res["space_id"], group_detail.group.id);
        assert_eq!(group_res["sender_name"], "调研专家");
        assert_eq!(group_res["is_member"], false);
        assert_eq!(
            group_res["routed_bot_ids"]
                .as_array()
                .expect("routed_bot_ids"),
            &vec![json!(release_bot.id)]
        );

        // 5. read_space_messages reads back the posted group message
        let group_read = bots
            .handle_space_collaboration(
                Some(caller_claims.clone()),
                "read_space_messages",
                json!({
                    "space_id": "运维联动群",
                    "limit": 10,
                }),
            )
            .await
            .expect("read group messages")
            .expect("handled");
        let msgs = group_read["messages"].as_array().expect("messages array");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["sender_name"], "调研专家");
        assert!(
            msgs[0]["content"]
                .as_str()
                .unwrap_or("")
                .contains("@发布管家")
        );

        // 6. Bot Worker token is strictly rejected from space collaboration
        let worker_claims = BotMcpCallerClaims::worker(&researcher.id, "wrun-1", Vec::new());
        let worker_err = bots
            .handle_space_collaboration(Some(worker_claims), "list_spaces", json!({}))
            .await
            .expect_err("worker must be rejected");
        assert!(matches!(worker_err, BotError::GuardRejected { .. }));
    }

    struct DummyParentLookup;
    #[async_trait]
    impl delegation::ParentSessionLookup for DummyParentLookup {
        async fn contains_session(&self, _connection_id: &str, _session_id: Uuid) -> bool {
            true
        }
    }

    struct DummySpawner;
    #[async_trait]
    impl ConnectionSpawner for DummySpawner {
        async fn spawn(
            &self,
            _: &str,
            _: agents::AgentId,
            _: Option<String>,
            _: Uuid,
        ) -> Result<String, SpawnerError> {
            Err(SpawnerError::Spawn("noop".into()))
        }
        async fn create_child_conversation(
            &self,
            id: Uuid,
            _: &str,
            _: &DelegationLink,
        ) -> Result<Uuid, SpawnerError> {
            Ok(id)
        }
        async fn send_prompt_linked(
            &self,
            _: &str,
            id: Uuid,
            _: String,
            _: DelegationLink,
        ) -> Result<Uuid, SpawnerError> {
            Ok(id)
        }
        async fn cancel(&self, _: &str) -> Result<(), SpawnerError> {
            Ok(())
        }
        async fn release_child(&self, _: Uuid) -> Result<(), SpawnerError> {
            Ok(())
        }
        async fn disconnect(&self, _: &str) -> Result<(), SpawnerError> {
            Ok(())
        }
    }

    struct DummyDepth;
    #[async_trait]
    impl DepthLookup for DummyDepth {
        async fn parent_session_id(&self, _: Uuid) -> Result<Option<Uuid>, DelegationError> {
            Ok(None)
        }
        async fn active_durable_children(&self, _: Uuid) -> Result<u32, DelegationError> {
            Ok(0)
        }
    }

    struct DummyStatus;
    #[async_trait]
    impl ChildStatusLookup for DummyStatus {
        async fn status_by_call_id(&self, _: &str) -> Option<ChildStatusRecord> {
            None
        }
    }

    struct DummyMeta;
    #[async_trait]
    impl DelegationMetaWriter for DummyMeta {
        async fn write_meta(&self, _: &str, _: &str, _: Value) {}
    }

    struct DummyEmitter;
    #[async_trait]
    impl DelegationEventEmitter for DummyEmitter {
        async fn emit_started(&self, _: DelegationStartedEvent) {}
        async fn emit_completed(&self, _: DelegationCompletedEvent) {}
    }

    struct DummySessionLookup;
    #[async_trait]
    impl crate::product_mcp::ProductMcpSessionLookup for DummySessionLookup {
        async fn resolve(&self, _conversation_id: Uuid) -> Option<(String, PathBuf)> {
            None
        }
        async fn is_space_session(&self, _conversation_id: Uuid) -> bool {
            false
        }
    }

    #[tokio::test]
    async fn product_mcp_companion_allows_coordinator_space_collab_and_blocks_worker() {
        let harness = build_bot_host_test_harness().await;
        let runtime = harness.bots.clone();

        let bot_a = runtime
            .homes
            .create_bot(CreateBotRequest {
                name: "Bot Alpha".to_string(),
                slug: Some("bot-alpha".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: Some(false),
                avatar_json: None,
                skip_bootstrap_greeting: true,
                initial_session_mode: None,
                initial_session_config: None,
                preferred_language: None,
            })
            .await
            .expect("create bot_a");
        let bot_b = runtime
            .homes
            .create_bot(CreateBotRequest {
                name: "Bot Beta".to_string(),
                slug: Some("bot-beta".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: Some(false),
                avatar_json: None,
                skip_bootstrap_greeting: true,
                initial_session_mode: None,
                initial_session_config: None,
                preferred_language: None,
            })
            .await
            .expect("create bot_b");

        let runtime_for_handler = runtime.clone();
        let space_handler: crate::bot_mcp_tools::SpaceCollaborationHandler =
            Arc::new(move |claims, tool_name, args| {
                let rt = runtime_for_handler.clone();
                Box::pin(async move {
                    rt.handle_space_collaboration(claims, &tool_name, args)
                        .await
                })
            });

        let mcp_ctx = Arc::new(
            BotMcpToolsContext::new(
                runtime.homes.clone() as Arc<dyn BotHomeService>,
                runtime.items.clone() as Arc<dyn BotItemService>,
                runtime.workers.clone() as Arc<dyn BotWorkerOrchestrator>,
                runtime.memory.clone() as Arc<dyn BotMemoryService>,
                runtime.connectors.clone() as Arc<dyn BotConnectorService>,
            )
            .with_space_collaboration_handler(space_handler),
        );
        let bot_tools = BotMcpToolsHost::new(Some(mcp_ctx));
        let bot_sessions = Arc::new(BotSessionTokenRegistry::new());
        let tokens = Arc::new(TokenRegistry::new());
        let gate = Arc::new(OfficialMcpRuntime::default());

        let coord_conv = Uuid::new_v4();
        let coord_token = "coord-space-tok";
        tokens.register_with_permissions(
            coord_token.to_string(),
            TokenEntry {
                parent_connection_id: String::new(),
                parent_conversation_id: coord_conv,
                working_root: PathBuf::from(&bot_a.home_path),
            },
            bot_coordinator_token_permissions(),
        );
        bot_sessions.register_token(coord_token, BotMcpCallerClaims::coordinator(&bot_a.id));

        let worker_conv = Uuid::new_v4();
        let worker_token = "worker-space-tok";
        tokens.register_with_permissions(
            worker_token.to_string(),
            TokenEntry {
                parent_connection_id: String::new(),
                parent_conversation_id: worker_conv,
                working_root: PathBuf::from(&bot_a.home_path),
            },
            bot_worker_token_permissions(),
        );
        bot_sessions.register_token(
            worker_token,
            BotMcpCallerClaims::worker(&bot_a.id, "wrun-99", Vec::new()),
        );

        let broker = Arc::new(DelegationBroker::new(
            Arc::new(DummySpawner),
            Arc::new(DummyDepth),
            Arc::new(DummyStatus),
            Arc::new(DummyMeta),
            Arc::new(DummyEmitter),
            DelegationConfig::default(),
        ));
        let listener = Arc::new(DelegationListener::new(
            broker,
            tokens.clone(),
            Arc::new(DummyParentLookup),
        ));
        let base = start_product_mcp_gateway_with_bot_tools(
            listener,
            tokens,
            gate,
            Arc::new(DummySessionLookup),
            ProductMcpCommandHost::default(),
            None,
            bot_tools,
            bot_sessions,
        )
        .await
        .expect("start gateway");

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // 1. Coordinator token succeeds on `list_spaces` via `/internal/companion`
        let list_msg = BrokerMessage::Collaborate(BrokerCollaborateRequest {
            token: coord_token.to_string(),
            name: "list_spaces".to_string(),
            arguments: json!({}),
        });
        let resp: BrokerResponse = client
            .post(format!("{base}/internal/companion"))
            .bearer_auth(coord_token)
            .json(&list_msg)
            .send()
            .await
            .expect("send list_spaces")
            .json()
            .await
            .expect("parse BrokerResponse");
        let BrokerResponse::Payload(payload) = resp else {
            panic!("expected Payload response, got {resp:?}");
        };
        assert_eq!(payload["is_space_session"], true);
        assert!(
            payload["spaces"]
                .as_array()
                .expect("spaces")
                .iter()
                .any(|s| s["space_id"] == bot_b.id)
        );

        // 2. Worker token is rejected with `collaboration is not enabled for this token`
        let worker_msg = BrokerMessage::Collaborate(BrokerCollaborateRequest {
            token: worker_token.to_string(),
            name: "list_spaces".to_string(),
            arguments: json!({}),
        });
        let worker_resp: BrokerResponse = client
            .post(format!("{base}/internal/companion"))
            .bearer_auth(worker_token)
            .json(&worker_msg)
            .send()
            .await
            .expect("send worker list_spaces")
            .json()
            .await
            .expect("parse BrokerResponse");
        let BrokerResponse::Payload(worker_payload) = worker_resp else {
            panic!("expected Payload response, got {worker_resp:?}");
        };
        assert_eq!(worker_payload["error_code"], "invalid_token");
        assert!(
            worker_payload["message"]
                .as_str()
                .unwrap_or("")
                .contains("collaboration is not enabled")
        );
    }

    #[test]
    fn cross_bot_dm_envelope_uses_english_without_cjk_bias() {
        let (agent_prompt, ui_display) = format_cross_bot_dm_envelope(
            "Researcher",
            "bot_research",
            "Please summarize yesterday's release notes.",
        );
        assert!(
            agent_prompt
                .starts_with("[Cross-Bot Direct Message]\nFrom: Researcher (bot_id: bot_research)")
        );
        assert!(agent_prompt.contains("dimo space post bot_research --message"));
        assert_eq!(
            ui_display,
            "[From Bot \"Researcher\"] Please summarize yesterday's release notes."
        );
        let has_cjk = |text: &str| {
            text.chars()
                .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
        };
        assert!(
            !has_cjk(&agent_prompt),
            "unexpected CJK in agent prompt: {agent_prompt}"
        );
        assert!(
            !has_cjk(&ui_display),
            "unexpected CJK in ui display: {ui_display}"
        );
    }
}

fn format_cross_bot_dm_envelope(
    caller_bot_name: &str,
    sender_id: &str,
    content: &str,
) -> (String, String) {
    let agent_prompt = format!(
        "[Cross-Bot Direct Message]\nFrom: {caller_bot_name} (bot_id: {sender_id})\n\n{content}\n\n(To reply directly to this Bot, run `dimo space post {sender_id} --message \"...\" --json`)"
    );
    let ui_display = format!("[From Bot \"{caller_bot_name}\"] {content}");
    (agent_prompt, ui_display)
}
