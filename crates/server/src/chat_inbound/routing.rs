use super::*;

/// Normalized inbound IM message across Feishu/Lark, Telegram, QQ, WeCom, and Slack.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboundImMessage {
    pub platform: ImPlatform,
    pub channel_id: String,
    pub chat_id: String,
    pub sender_id: String,
    #[serde(default)]
    pub sender_display_name: Option<String>,
    pub text: String,
    #[serde(default)]
    pub message_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub message_type: Option<String>,
    #[serde(default)]
    pub channel_config: Value,
}

/// Correlation metadata stored for each accepted inbound IM turn so `pulse_outbox` can reply
/// in-thread and clear the `👀` ack reaction using the originating connector account.
///
/// Integration hook for `W4-A` Bot turn runtime -> `pulse_outbox` reply loop.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImReplyRouteContext {
    pub platform: ImPlatform,
    pub channel_id: String,
    pub chat_id: String,
    #[serde(default)]
    pub reply_to_message_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub message_type: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub binding_id: Option<String>,
    pub owner_kind: ConnectorOwnerKind,
    pub owner_id: String,
    #[serde(default)]
    pub group_message_id: Option<String>,
    #[serde(default)]
    pub ack_handle: Option<ImAckHandle>,
}

pub(super) fn bot_v2_event_bus() -> &'static StdMutex<Option<Arc<HostEventBus>>> {
    static BUS: OnceLock<StdMutex<Option<Arc<HostEventBus>>>> = OnceLock::new();
    BUS.get_or_init(|| StdMutex::new(None))
}

/// Registers the Host event bus so inbound IM group routing can broadcast
/// [`BotHostEvent::GroupSpaceChanged`] live to connected UI clients.
pub(crate) fn register_bot_v2_event_bus(events: Arc<HostEventBus>) {
    if let Ok(mut guard) = bot_v2_event_bus().lock() {
        *guard = Some(events);
    }
}

pub(crate) fn emit_bot_v2_group_space_changed(group_id: &str) {
    let bus = bot_v2_event_bus()
        .lock()
        .ok()
        .and_then(|guard| guard.clone());
    if let Some(events) = bus
        && let Ok(payload) = serde_json::to_value(BotHostEvent::GroupSpaceChanged {
            group_id: group_id.to_string(),
        })
    {
        events.emit(BOT_V2_HOST_EVENT, payload);
    }
}

/// Atomically appends a dispatched Bot turn into a persisted `group_chat_messages_v2` row
/// so inbound IM messages appear with live turn references in the Group V2 UI.
pub(crate) async fn backfill_group_message_dispatched_turn(
    pool: &SqlitePool,
    group_message_id: &str,
    turn: GroupChatDispatchedTurn,
) -> Result<bool, String> {
    let trimmed_id = group_message_id.trim();
    if trimmed_id.is_empty() {
        return Ok(false);
    }
    let row = sqlx::query("SELECT dispatched_turns_json FROM group_chat_messages_v2 WHERE id = ?")
        .bind(trimmed_id)
        .fetch_optional(pool)
        .await
        .map_err(|err| err.to_string())?;
    let Some(row) = row else {
        return Ok(false);
    };
    let existing_json: String = row
        .try_get("dispatched_turns_json")
        .unwrap_or_else(|_| "[]".to_string());
    let mut turns: Vec<GroupChatDispatchedTurn> =
        serde_json::from_str(&existing_json).unwrap_or_default();
    if let Some(existing) = turns
        .iter_mut()
        .find(|t| t.bot_id == turn.bot_id && t.conversation_id == turn.conversation_id)
    {
        if existing.turn_id == turn.turn_id {
            return Ok(false);
        }
        existing.turn_id = turn.turn_id;
    } else {
        turns.push(turn);
    }
    let serialized = serde_json::to_string(&turns).map_err(|err| err.to_string())?;
    sqlx::query("UPDATE group_chat_messages_v2 SET dispatched_turns_json = ? WHERE id = ?")
        .bind(serialized)
        .bind(trimmed_id)
        .execute(pool)
        .await
        .map_err(|err| err.to_string())?;
    Ok(true)
}

pub(super) fn format_multiline_im_reply(
    blocks: &[ContentBlock],
    max_chars: usize,
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for block in blocks {
        if let ContentBlock::Text { text } = block {
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            let trimmed = normalized.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    let combined = parts.join("\n");
    if max_chars == 0 || combined.chars().count() <= max_chars {
        Some(combined)
    } else {
        let mut truncated: String = combined.chars().take(max_chars).collect();
        truncated.push('…');
        Some(truncated)
    }
}

/// Extracts the outbound IM reply text strictly from an [`TurnRole::Assistant`] turn.
///
/// Expects `rows` ordered newest-first (`ORDER BY sort_index DESC`).
/// Never echoes [`TurnRole::User`] input and returns `None` when the completed assistant
/// turn has no text blocks (e.g. a tool-only turn), while preserving multiline Markdown.
pub(crate) fn extract_assistant_reply_from_timeline_rows(
    rows: &[TimelineRow],
    turn_id: Option<Uuid>,
    max_chars: usize,
) -> Option<String> {
    if let Some(target_tid) = turn_id {
        let target_tid_str = target_tid.to_string();
        for timeline_row in rows {
            if let ConversationTimelineRow::MessageTurn { turn, .. } = &timeline_row.row
                && turn.role == TurnRole::Assistant
                && (turn.id == target_tid_str
                    || timeline_row.row_id == target_tid_str
                    || timeline_row.row_id.contains(&target_tid_str)
                    || turn.id.contains(&target_tid_str))
            {
                return format_multiline_im_reply(&turn.blocks, max_chars);
            }
        }
    }

    for timeline_row in rows {
        let ConversationTimelineRow::MessageTurn { turn, .. } = &timeline_row.row else {
            continue;
        };
        match turn.role {
            TurnRole::System => continue,
            TurnRole::User => return None,
            TurnRole::Assistant => return format_multiline_im_reply(&turn.blocks, max_chars),
        }
    }
    None
}

/// Loads recent timeline rows for `conversation_id` and extracts the assistant reply
/// strictly for `TurnRole::Assistant` (matching `turn_id` when supplied), preserving
/// multiline Markdown line breaks and never echoing user messages.
#[allow(dead_code)]
pub(crate) async fn extract_im_assistant_reply_for_turn(
    pool: &SqlitePool,
    conversation_id: Uuid,
    turn_id: Option<Uuid>,
    max_chars: usize,
) -> Option<String> {
    let raw_rows = sqlx::query(
        "SELECT row_json FROM conversation_timeline_rows
         WHERE conversation_id = ?
           AND deleted_sequence IS NULL
         ORDER BY sort_index DESC
         LIMIT 32",
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
    .ok()?;

    let timeline_rows: Vec<TimelineRow> = raw_rows
        .into_iter()
        .filter_map(|row| row.try_get::<String, _>("row_json").ok())
        .filter_map(|raw| serde_json::from_str::<TimelineRow>(&raw).ok())
        .collect();

    extract_assistant_reply_from_timeline_rows(&timeline_rows, turn_id, max_chars)
}

pub(super) const IM_REPLY_ROUTE_TTL: Duration = Duration::from_secs(60 * 60);

pub(super) fn is_im_reply_route_expired(inserted_at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(inserted_at) >= IM_REPLY_ROUTE_TTL
}

#[derive(Default)]
pub(super) struct ImReplyRouteStore {
    pub(super) routes: HashMap<String, (Instant, ImReplyRouteContext)>,
    pub(super) conv_queues: HashMap<String, VecDeque<(Instant, ImReplyRouteContext)>>,
}

impl ImReplyRouteStore {
    pub(super) fn prune_routes(&mut self, now: Instant) {
        self.routes
            .retain(|_, (inserted_at, _)| !is_im_reply_route_expired(*inserted_at, now));
    }

    pub(super) fn prune_conv_queues(&mut self, now: Instant) {
        self.conv_queues.retain(|_, queue| {
            queue.retain(|(inserted_at, _)| !is_im_reply_route_expired(*inserted_at, now));
            !queue.is_empty()
        });
    }

    pub(super) fn register(
        &mut self,
        key: impl Into<String>,
        route: ImReplyRouteContext,
        now: Instant,
    ) {
        self.prune_routes(now);
        let key = key.into();
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return;
        }
        self.routes.insert(trimmed.to_string(), (now, route));
    }

    pub(super) fn get(&mut self, key: &str, now: Instant) -> Option<ImReplyRouteContext> {
        self.prune_routes(now);
        self.routes.get(key.trim()).map(|(_, route)| route.clone())
    }

    pub(super) fn take(&mut self, key: &str, now: Instant) -> Option<ImReplyRouteContext> {
        self.prune_routes(now);
        self.routes.remove(key.trim()).map(|(_, route)| route)
    }

    pub(super) fn enqueue_conv(
        &mut self,
        conversation_id: &str,
        route: ImReplyRouteContext,
        now: Instant,
    ) {
        self.prune_conv_queues(now);
        let conv_id = conversation_id.trim();
        if conv_id.is_empty() {
            return;
        }
        self.conv_queues
            .entry(conv_id.to_string())
            .or_default()
            .push_back((now, route));
    }

    pub(super) fn cancel_conv(&mut self, conversation_id: &str, now: Instant) {
        self.prune_conv_queues(now);
        let conv_id = conversation_id.trim();
        if conv_id.is_empty() {
            return;
        }
        let remove_key = if let Some(queue) = self.conv_queues.get_mut(conv_id) {
            queue.pop_back();
            queue.is_empty()
        } else {
            false
        };
        if remove_key {
            self.conv_queues.remove(conv_id);
        }
    }

    pub(super) fn take_for_turn(
        &mut self,
        conv_id: Uuid,
        turn_id: Uuid,
        now: Instant,
    ) -> Option<ImReplyRouteContext> {
        self.prune_routes(now);
        self.prune_conv_queues(now);

        let turn_key = format!("turn:{turn_id}");
        if let Some((_, route)) = self.routes.remove(&turn_key) {
            return Some(route);
        }

        let conv_key = conv_id.to_string();
        if let Some(queue) = self.conv_queues.get_mut(&conv_key) {
            let popped = queue.pop_front().map(|(_, route)| route);
            if queue.is_empty() {
                self.conv_queues.remove(&conv_key);
            }
            if popped.is_some() {
                return popped;
            }
        }

        let legacy_conv_key = format!("conv:{conv_id}");
        self.routes.remove(&legacy_conv_key).map(|(_, route)| route)
    }
}

pub(super) fn im_reply_route_store() -> &'static StdMutex<ImReplyRouteStore> {
    static STORE: OnceLock<StdMutex<ImReplyRouteStore>> = OnceLock::new();
    STORE.get_or_init(|| StdMutex::new(ImReplyRouteStore::default()))
}

/// Registers an inbound IM reply route keyed by `thread_key`, `mailbox_item_id`, `turn:{id}`, or `conv:{id}`.
pub fn register_im_reply_route(key: impl Into<String>, route: ImReplyRouteContext) {
    if let Ok(mut store) = im_reply_route_store().lock() {
        store.register(key, route, Instant::now());
    }
}

/// Looks up a previously registered inbound IM reply route by `thread_key` or `mailbox_item_id`.
pub fn get_im_reply_route(key: &str) -> Option<ImReplyRouteContext> {
    im_reply_route_store()
        .lock()
        .ok()
        .and_then(|mut store| store.get(key, Instant::now()))
}

/// Removes and returns a registered inbound IM reply route once claimed for outbound delivery.
pub fn take_im_reply_route(key: &str) -> Option<ImReplyRouteContext> {
    im_reply_route_store()
        .lock()
        .ok()
        .and_then(|mut store| store.take(key, Instant::now()))
}

/// Enqueues an inbound IM reply route in FIFO order for a conversation before turn submission.
pub fn enqueue_im_conv_reply_route(conversation_id: &str, route: ImReplyRouteContext) {
    if let Ok(mut store) = im_reply_route_store().lock() {
        store.enqueue_conv(conversation_id, route, Instant::now());
    }
}

/// Pops the most recently enqueued IM reply route for a conversation when dispatch fails before submission.
pub fn cancel_im_conv_reply_route(conversation_id: &str) {
    if let Ok(mut store) = im_reply_route_store().lock() {
        store.cancel_conv(conversation_id, Instant::now());
    }
}

/// Resolves the IM reply route for a completed turn:
/// 1. Exact `turn:{turn_id}` route if explicitly registered.
/// 2. Front non-expired route from the per-conversation FIFO queue.
/// 3. Legacy `conv:{conv_id}` fallback route.
pub fn take_im_reply_route_for_turn(conv_id: Uuid, turn_id: Uuid) -> Option<ImReplyRouteContext> {
    im_reply_route_store()
        .lock()
        .ok()
        .and_then(|mut store| store.take_for_turn(conv_id, turn_id, Instant::now()))
}

/// Resolved Bot v2 owner target for an inbound IM connector binding.
#[derive(Debug, Clone)]
pub enum ResolvedImTarget {
    Bot {
        binding: api_types::bot_v2::BotConnectorBindingRecord,
        bot: BotRecord,
    },
    Group {
        binding: api_types::bot_v2::BotConnectorBindingRecord,
        group: GroupSpaceV2Record,
        roster: Vec<GroupSeatMember>,
    },
}

impl ResolvedImTarget {
    pub fn binding(&self) -> &api_types::bot_v2::BotConnectorBindingRecord {
        match self {
            Self::Bot { binding, .. } | Self::Group { binding, .. } => binding,
        }
    }
}

/// Outcome of routing an inbound IM message through `bot_connector_bindings` + `WhoCanAsk`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundImRouteOutcome {
    DeliveredToBot {
        bot_id: String,
        bot_name: String,
        mailbox_item_id: String,
        thread_key: String,
        ack_handle: Option<ImAckHandle>,
    },
    DeliveredToGroup {
        group_id: String,
        group_name: String,
        target_bot_ids: Vec<String>,
        mailbox_item_ids: Vec<String>,
        thread_key: String,
        ack_handle: Option<ImAckHandle>,
    },
    ApprovalRequired {
        bot_id: String,
        group_id: Option<String>,
        item_id: String,
        reason: String,
        holding_notice: Option<String>,
    },
    Denied {
        owner_kind: ConnectorOwnerKind,
        owner_id: String,
        reason: String,
    },
    Unmatched,
}

pub(super) fn binding_str<'a>(config: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = config.get(*key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

pub(super) fn binding_id_set(config: &Value, keys: &[&str]) -> HashSet<String> {
    let mut out = HashSet::new();
    for key in keys {
        match config.get(*key) {
            Some(Value::Array(items)) => {
                for item in items {
                    if let Some(id) = value_to_id(item) {
                        out.insert(id);
                    }
                }
            }
            Some(other) => {
                if let Some(id) = value_to_id(other) {
                    out.insert(id);
                }
            }
            None => {}
        }
    }
    out
}

pub(super) fn merge_binding_and_channel_config(
    binding_config: &Value,
    channel_config: &Value,
) -> Value {
    let mut merged = binding_config.as_object().cloned().unwrap_or_default();
    if let Some(ch_obj) = channel_config.as_object() {
        for (k, v) in ch_obj {
            merged.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    Value::Object(merged)
}

pub(super) fn score_im_binding_match(
    binding: &api_types::bot_v2::BotConnectorBindingRecord,
    msg: &InboundImMessage,
) -> Option<u32> {
    let cfg = &binding.config_json;
    if let Some(raw_platform) = binding_str(cfg, &["platform", "provider", "kind", "channelKind"])
        && ImPlatform::parse(raw_platform) != Some(msg.platform)
    {
        return None;
    }

    let mut score = 0u32;

    if let Some(bound_channel) = binding_str(cfg, &["channelId", "channel_id"]) {
        if bound_channel == msg.channel_id {
            score += 4;
        } else {
            return None;
        }
    } else if !msg.channel_id.trim().is_empty() && binding.binding_id == msg.channel_id {
        score += 4;
    }

    let bound_chats = binding_id_set(
        cfg,
        &[
            "chatId",
            "chat_id",
            "chatIds",
            "chat_ids",
            "targetId",
            "target_id",
            "groupChatId",
            "group_chat_id",
        ],
    );
    if !bound_chats.is_empty() {
        if bound_chats.contains(msg.chat_id.trim()) {
            score += 8;
        } else {
            return None;
        }
    }

    if let Some(bound_app) = binding_str(cfg, &["appId", "app_id", "corpId", "corp_id"]) {
        let msg_app = binding_str(
            &msg.channel_config,
            &["appId", "app_id", "corpId", "corp_id"],
        );
        if msg_app == Some(bound_app) {
            score += 2;
        } else {
            return None;
        }
    }

    (score > 0).then_some(score)
}

/// Resolves an inbound IM message against enabled `bot_connector_bindings` (`connector_kind = 'im_channel'`)
/// to either a single active `Bot` or an active `GroupSpaceV2` with its hydrated roster.
pub async fn resolve_im_connector_binding(
    pool: &SqlitePool,
    msg: &InboundImMessage,
) -> Option<ResolvedImTarget> {
    if ensure_bot_v2_schema(pool).await.is_err() {
        return None;
    }
    let bindings =
        BotConnectorBindingDb::list_enabled_by_kind(pool, ConnectorBindingKind::ImChannel)
            .await
            .ok()?;

    let mut matched: Vec<(u32, api_types::bot_v2::BotConnectorBindingRecord)> = bindings
        .into_iter()
        .filter_map(|binding| score_im_binding_match(&binding, msg).map(|score| (score, binding)))
        .collect();
    matched.sort_by(|(score_a, a), (score_b, b)| {
        score_b
            .cmp(score_a)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    for (_, binding) in matched {
        match binding.owner_kind {
            ConnectorOwnerKind::Bot => {
                if let Ok(Some(bot)) = BotDb::get_by_id(pool, &binding.owner_id).await
                    && bot.status == BotStatus::Active
                {
                    return Some(ResolvedImTarget::Bot { binding, bot });
                }
            }
            ConnectorOwnerKind::Group => {
                if let Ok(Some(group)) = GroupSpaceV2Db::get_by_id(pool, &binding.owner_id).await
                    && group.status == BotStatus::Active
                {
                    let roster = DefaultGroupSpaceV2Service::new(pool.clone())
                        .load_group_roster(&group.id)
                        .await
                        .unwrap_or_default();
                    return Some(ResolvedImTarget::Group {
                        binding,
                        group,
                        roster,
                    });
                }
            }
        }
    }

    None
}

pub(crate) fn normalize_sender_base(sender_id: &str) -> &str {
    let trimmed = sender_id.trim();
    trimmed
        .split_once(":topic:")
        .map(|(base, _)| base.trim())
        .unwrap_or(trimmed)
}

/// Evaluates whether an inbound IM sender is considered the Bot/Group owner for `WhoCanAsk`
/// and `NeedsYou` approval callbacks.
pub(crate) fn is_im_binding_owner(
    binding: &api_types::bot_v2::BotConnectorBindingRecord,
    msg: &InboundImMessage,
) -> bool {
    let sender_trimmed = msg.sender_id.trim();
    let sender_base = normalize_sender_base(sender_trimmed);
    if sender_base.is_empty() {
        return false;
    }

    let owner_keys = [
        "ownerId",
        "owner_id",
        "ownerIds",
        "owner_ids",
        "ownerSenderIds",
        "owner_sender_ids",
        "authorized_senders",
    ];
    let mut owners = binding_id_set(&binding.config_json, &owner_keys);
    owners.extend(binding_id_set(&msg.channel_config, &owner_keys));

    if !owners.is_empty() {
        return owners.contains(sender_trimmed) || owners.contains(sender_base);
    }

    // 1:1 DM fallback when `ownerChatId` explicitly matches both `chat_id` and `sender_base`.
    let owner_chats = binding_id_set(&binding.config_json, &["ownerChatId", "owner_chat_id"]);
    owner_chats.contains(msg.chat_id.trim()) && sender_base == msg.chat_id.trim()
}

pub(super) fn configured_holding_notice(config: &Value) -> Option<String> {
    let val = config
        .get("holdingNotice")
        .or_else(|| config.get("holding_notice"));
    match val {
        Some(Value::Bool(false)) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        _ => Some("Your request has been queued for owner approval.".to_string()),
    }
}

pub(super) fn truncate_preview(input: &str, max_chars: usize) -> String {
    let redacted = SecretScanner::redact_text(input.trim(), &[]);
    if redacted.chars().count() <= max_chars {
        redacted
    } else {
        let mut out: String = redacted.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

pub(super) fn select_group_target_bots(
    group: &GroupSpaceV2Record,
    roster: &[GroupSeatMember],
    text: &str,
) -> Vec<String> {
    let mut active: Vec<&GroupSeatMember> = roster.iter().filter(|m| m.active).collect();
    if active.is_empty() {
        return Vec::new();
    }
    active.sort_by(|a, b| {
        role_priority(a.role)
            .cmp(&role_priority(b.role))
            .then_with(|| a.slug.cmp(&b.slug))
    });

    let candidates: Vec<MentionCandidate> = active
        .iter()
        .map(|m| MentionCandidate::new(m.seat.bot_id(), &m.slug, &m.name))
        .collect();
    let parsed = parse_markdown_mentions(text, &candidates);

    if parsed.is_broadcast {
        return active.iter().map(|m| m.seat.bot_id().to_string()).collect();
    }
    if !parsed.bot_ids.is_empty() {
        return parsed.bot_ids;
    }

    match group.governance_mode {
        GroupGovernanceMode::SupervisorLed | GroupGovernanceMode::LeadCoordinated => {
            vec![active[0].seat.bot_id().to_string()]
        }
        GroupGovernanceMode::PeerRoundRobin => {
            active.iter().map(|m| m.seat.bot_id().to_string()).collect()
        }
    }
}

pub(super) fn format_inbound_im_prompt(
    msg: &InboundImMessage,
    group: Option<&GroupSpaceV2Record>,
) -> String {
    let sender = match msg.sender_display_name.as_deref() {
        Some(name) if !name.trim().is_empty() => format!("{} ({})", name.trim(), msg.sender_id),
        _ => msg.sender_id.clone(),
    };
    let mut header = format!(
        "[IM:{platform} channel={channel} chat={chat} sender={sender}",
        platform = msg.platform.as_str(),
        channel = msg.channel_id,
        chat = msg.chat_id,
    );
    if let Some(mid) = msg.message_id.as_deref() {
        header.push_str(&format!(" message_id={mid}"));
    }
    if let Some(tid) = msg.thread_id.as_deref() {
        header.push_str(&format!(" thread_id={tid}"));
    }
    if let Some(g) = group {
        header.push_str(&format!(" group={}({})", g.slug, g.id));
    }
    header.push(']');
    format!("{header}\n{}", msg.text)
}

/// Routes an inbound IM message using the default Host [`CredentialVault`] and HTTP reaction adapter.
///
/// Integration hook for `W4-A` Slack / WeCom webhook endpoints and desktop IM loops.
pub async fn route_inbound_im_message(
    pool: &SqlitePool,
    msg: &InboundImMessage,
) -> InboundImRouteOutcome {
    let adapter = HttpImReactionAdapter::new(false);
    route_inbound_im_message_with_deps(pool, None, Some(&adapter), msg).await
}

/// Routes an inbound IM message through `bot_connector_bindings` -> `WhoCanAsk` gate ->
/// immediate `👀` ack reaction -> Bot mailbox / GroupSpace `@mention` delivery (or `BotItem(needs_you)`).
pub async fn route_inbound_im_message_with_deps(
    pool: &SqlitePool,
    vault: Option<&dyn CredentialVault>,
    reaction_adapter: Option<&dyn ImReactionAdapter>,
    msg: &InboundImMessage,
) -> InboundImRouteOutcome {
    let Some(target) = resolve_im_connector_binding(pool, msg).await else {
        return InboundImRouteOutcome::Unmatched;
    };

    let binding = target.binding().clone();
    let sender_base = normalize_sender_base(&msg.sender_id);
    let is_owner = is_im_binding_owner(&binding, msg);
    let who_can_ask = binding.who_can_ask.clone().unwrap_or_default();

    match evaluate_who_can_ask(&who_can_ask, sender_base, is_owner) {
        WhoCanAskDecision::Deny { reason } => {
            tracing::info!(
                owner_kind = binding.owner_kind.as_str(),
                owner_id = %binding.owner_id,
                platform = msg.platform.as_str(),
                channel_id = %msg.channel_id,
                sender_id = %sender_base,
                "inbound IM message denied by WhoCanAsk gate"
            );
            InboundImRouteOutcome::Denied {
                owner_kind: binding.owner_kind,
                owner_id: binding.owner_id,
                reason,
            }
        }
        WhoCanAskDecision::RequireApproval { reason } => {
            let (owner_bot_id, owner_bot_name, group_id) = match &target {
                ResolvedImTarget::Bot { bot, .. } => (bot.id.clone(), bot.name.clone(), None),
                ResolvedImTarget::Group { group, roster, .. } => {
                    let mut sorted: Vec<&GroupSeatMember> =
                        roster.iter().filter(|m| m.active).collect();
                    sorted.sort_by(|a, b| {
                        role_priority(a.role)
                            .cmp(&role_priority(b.role))
                            .then_with(|| a.slug.cmp(&b.slug))
                    });
                    let Some(lead) = sorted.first().copied().or_else(|| roster.first()) else {
                        return InboundImRouteOutcome::Denied {
                            owner_kind: ConnectorOwnerKind::Group,
                            owner_id: group.id.clone(),
                            reason: "group has no member bots to own approval item".to_string(),
                        };
                    };
                    (
                        lead.seat.bot_id().to_string(),
                        group.name.clone(),
                        Some(group.id.clone()),
                    )
                }
            };

            let preview = truncate_preview(&msg.text, 240);
            let source_ref = format!(
                "im:{}:{}:{}",
                msg.platform.as_str(),
                msg.chat_id,
                msg.message_id.as_deref().unwrap_or("msg")
            );
            let item_service = SqliteBotItemService::new(pool.clone());
            let created = match item_service
                .create_item(CreateBotItemRequest {
                    bot_id: owner_bot_id.clone(),
                    group_id: group_id.clone(),
                    parent_item_id: None,
                    title: format!(
                        "IM request approval from {} ({})",
                        sender_base,
                        msg.platform.as_str()
                    ),
                    summary: preview.clone(),
                    status: BotItemStatus::NeedsYou,
                    priority: BotItemPriority::High,
                    source_kind: BotItemSourceKind::Im,
                    source_ref: Some(source_ref),
                    needs_you_reason: Some(reason.clone()),
                    needs_you_payload: Some(json!({
                        "kind": "im_who_can_ask_approval",
                        "platform": msg.platform.as_str(),
                        "channelId": msg.channel_id,
                        "chatId": msg.chat_id,
                        "senderId": sender_base,
                        "senderDisplayName": msg.sender_display_name,
                        "messageId": msg.message_id,
                        "threadId": msg.thread_id,
                        "messageType": msg.message_type,
                        "bindingId": binding.binding_id,
                        "accountId": binding.account_id,
                        "ownerKind": binding.owner_kind.as_str(),
                        "ownerId": binding.owner_id,
                        "messagePreview": preview,
                        "originalText": SecretScanner::redact_text(&msg.text, &[]),
                        "reason": reason,
                    })),
                    waiting_until: None,
                    waiting_event_topic: None,
                })
                .await
            {
                Ok(item) => item,
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        bot_id = %owner_bot_id,
                        "failed to create BotItem(needs_you) for WhoCanAsk approval gate"
                    );
                    return InboundImRouteOutcome::Denied {
                        owner_kind: binding.owner_kind,
                        owner_id: binding.owner_id,
                        reason: "failed to queue approval item".to_string(),
                    };
                }
            };

            let _ = chat_notify::enqueue_needs_you_owner_notifications(
                pool,
                &NeedsYouImNotification {
                    bot_id: owner_bot_id.clone(),
                    bot_name: owner_bot_name,
                    item_id: created.id.clone(),
                    title: created.title.clone(),
                    reason: reason.clone(),
                    source_channel: Some(msg.channel_id.clone()),
                    sender_id: Some(sender_base.to_string()),
                    message_preview: Some(preview),
                    group_id: group_id.clone(),
                },
            )
            .await;

            InboundImRouteOutcome::ApprovalRequired {
                bot_id: owner_bot_id,
                group_id,
                item_id: created.id,
                reason,
                holding_notice: configured_holding_notice(&binding.config_json),
            }
        }
        WhoCanAskDecision::Allow => {
            let merged_config =
                merge_binding_and_channel_config(&binding.config_json, &msg.channel_config);
            let creds = chat_notify::resolve_im_credentials(
                pool,
                vault,
                binding.account_id.as_deref(),
                Some(&msg.channel_id),
                Some(msg.platform),
                &merged_config,
            )
            .await;
            let known = creds.known_secrets();

            let ack_handle = if let Some(adapter) = reaction_adapter {
                let req = ImAckRequest::eyes(
                    msg.platform,
                    &msg.channel_id,
                    &msg.chat_id,
                    msg.message_id.clone(),
                    msg.thread_id.clone(),
                );
                match adapter.add_ack_reaction(&req, &creds).await {
                    Ok(Some(handle)) => {
                        chat_notify::register_pending_ack(handle.clone());
                        Some(handle)
                    }
                    Ok(None) => None,
                    Err(err) => {
                        let redacted = chat_notify::redact_im_error(&err, &known);
                        tracing::warn!(
                            platform = msg.platform.as_str(),
                            channel_id = %msg.channel_id,
                            error = %redacted,
                            "failed to dispatch immediate IM ack reaction"
                        );
                        None
                    }
                }
            } else {
                None
            };

            let thread_anchor = msg
                .thread_id
                .as_deref()
                .or(msg.message_id.as_deref())
                .unwrap_or("main");
            let thread_key = format!(
                "im:{}:{}:{}",
                msg.platform.as_str(),
                msg.chat_id,
                thread_anchor
            );
            let route_ctx = ImReplyRouteContext {
                platform: msg.platform,
                channel_id: msg.channel_id.clone(),
                chat_id: msg.chat_id.clone(),
                reply_to_message_id: msg.message_id.clone(),
                thread_id: msg.thread_id.clone(),
                message_type: msg.message_type.clone(),
                account_id: binding.account_id.clone(),
                binding_id: Some(binding.binding_id.clone()),
                owner_kind: binding.owner_kind,
                owner_id: binding.owner_id.clone(),
                group_message_id: None,
                ack_handle: ack_handle.clone(),
            };
            register_im_reply_route(&thread_key, route_ctx.clone());

            let _ = ensure_pulse_schema(pool).await;
            let store = SqlitePulseStore::new(pool.clone());
            let now_iso = Utc::now().to_rfc3339();
            let scope = if msg.thread_id.is_some() {
                BotConversationScope::PerThreadTopic
            } else {
                BotConversationScope::FixedPrimary
            };

            match target {
                ResolvedImTarget::Bot { bot, .. } => {
                    let mailbox_item_id = Uuid::new_v4().to_string();
                    let event_id = format!(
                        "im:{}:{}:{}",
                        msg.platform.as_str(),
                        msg.chat_id,
                        msg.message_id.as_deref().unwrap_or(&mailbox_item_id)
                    );
                    let item = PulseBotMailboxItem {
                        id: mailbox_item_id.clone(),
                        member_id: bot.id.clone(),
                        conversation_scope: scope,
                        mailbox_policy: BotMailboxPolicy::FifoSerial,
                        thread_key: Some(thread_key.clone()),
                        event_id,
                        rule_id: None,
                        prompt_text: format_inbound_im_prompt(msg, None),
                        status: "queued".to_string(),
                        created_at: now_iso,
                        claimed_at: None,
                    };
                    if let Err(err) = store.enqueue_bot_mailbox(&item).await {
                        tracing::warn!(error = %err, bot_id = %bot.id, "failed to enqueue IM turn into bot mailbox");
                    }
                    register_im_reply_route(&mailbox_item_id, route_ctx);
                    pulse_outbox_wake().notify_one();
                    InboundImRouteOutcome::DeliveredToBot {
                        bot_id: bot.id,
                        bot_name: bot.name,
                        mailbox_item_id,
                        thread_key,
                        ack_handle,
                    }
                }
                ResolvedImTarget::Group { group, roster, .. } => {
                    let target_bot_ids = select_group_target_bots(&group, &roster, &msg.text);
                    let prompt_text = format_inbound_im_prompt(msg, Some(&group));
                    let group_message_id = Uuid::new_v4().to_string();
                    let mut group_route_ctx = route_ctx;
                    group_route_ctx.group_message_id = Some(group_message_id.clone());
                    register_im_reply_route(&thread_key, group_route_ctx.clone());

                    let sender_label = msg
                        .sender_display_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .unwrap_or(sender_base);
                    if let Err(err) = GroupChatMessageV2Db::insert(
                        pool,
                        NewGroupChatMessageV2Row {
                            id: group_message_id.clone(),
                            group_id: group.id.clone(),
                            session_id: None,
                            sender_name: Some(format!(
                                "{} ({})",
                                sender_label,
                                msg.platform.as_str()
                            )),
                            content: msg.text.clone(),
                            routed_bot_ids: target_bot_ids.clone(),
                            dispatched_turns: Vec::new(),
                        },
                    )
                    .await
                    {
                        tracing::warn!(
                            error = %err,
                            group_id = %group.id,
                            "failed to persist inbound IM group message in group_chat_messages_v2"
                        );
                    }
                    emit_bot_v2_group_space_changed(&group.id);

                    let mut mailbox_item_ids = Vec::with_capacity(target_bot_ids.len());
                    for bot_id in &target_bot_ids {
                        let mailbox_item_id = Uuid::new_v4().to_string();
                        let event_id = format!(
                            "im-group:{}:{}:{}:{}",
                            group.id,
                            msg.platform.as_str(),
                            msg.message_id.as_deref().unwrap_or(&mailbox_item_id),
                            bot_id
                        );
                        let item = PulseBotMailboxItem {
                            id: mailbox_item_id.clone(),
                            member_id: bot_id.clone(),
                            conversation_scope: scope,
                            mailbox_policy: BotMailboxPolicy::FifoSerial,
                            thread_key: Some(thread_key.clone()),
                            event_id,
                            rule_id: None,
                            prompt_text: prompt_text.clone(),
                            status: "queued".to_string(),
                            created_at: now_iso.clone(),
                            claimed_at: None,
                        };
                        if let Err(err) = store.enqueue_bot_mailbox(&item).await {
                            tracing::warn!(error = %err, group_id = %group.id, bot_id = %bot_id, "failed to enqueue IM group turn");
                        }
                        register_im_reply_route(&mailbox_item_id, group_route_ctx.clone());
                        mailbox_item_ids.push(mailbox_item_id);
                    }
                    if !mailbox_item_ids.is_empty() {
                        pulse_outbox_wake().notify_one();
                    }
                    InboundImRouteOutcome::DeliveredToGroup {
                        group_id: group.id,
                        group_name: group.name,
                        target_bot_ids,
                        mailbox_item_ids,
                        thread_key,
                        ack_handle,
                    }
                }
            }
        }
    }
}
