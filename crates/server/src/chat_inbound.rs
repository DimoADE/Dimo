//! Host-owned IM inbound loops. Desktop and `vibex-server` start the same runtime.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex as StdMutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use api_types::{
    bot_v2::{
        BotHostEvent, BotItemPriority, BotItemSourceKind, BotItemStatus, BotRecord, BotStatus,
        ConnectorBindingKind, ConnectorOwnerKind, CreateBotItemRequest, GroupChatDispatchedTurn,
        GroupGovernanceMode, GroupSpaceV2Record,
    },
    pulse::{BotConversationScope, BotMailboxPolicy},
};
use bots::{
    connectors::{WhoCanAskDecision, evaluate_who_can_ask},
    group::{
        DefaultGroupSpaceV2Service, GroupSeatMember, MentionCandidate, parse_markdown_mentions,
        role_priority,
    },
    items::{BotItemService, SqliteBotItemService},
};
use agents::{ContentBlock, ConversationTimelineRow, TimelineRow, TurnRole};
use chrono::Utc;
use conversations::ConversationContext;
use db::models::{
    bot_v2::{
        BotConnectorBindingDb, BotDb, GroupChatMessageV2Db, GroupSpaceV2Db,
        NewGroupChatMessageV2Row, ensure_bot_v2_schema,
    },
    pulse::{PulseBotMailboxItem, SqlitePulseStore, ensure_pulse_schema, pulse_outbox_wake},
};
use futures::{SinkExt, StreamExt};
use prost::Message as ProstMessage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use services::{
    services::chat_delivery::{feishu_tenant_token, http_client, load_channel_tokens},
    vault::CredentialVault,
};
use sqlx::{Row, SqlitePool};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite;
use tokio_util::sync::CancellationToken;
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;

use crate::{
    chat_notify::{
        self, HttpImReactionAdapter, ImAckHandle, ImAckRequest, ImPlatform, ImReactionAdapter,
        NeedsYouImNotification,
    },
    host::events::{BOT_V2_HOST_EVENT, HostEventBus},
};

#[path = "chat_inbound_commands.rs"]
mod commands;
use commands::{handle_telegram_callback, telegram_send_reply, today_conversations};

fn maybe_wake_pulse_outbox_after_needs_you(raw_text: &str, reply_text: &str) -> bool {
    let trimmed = raw_text.trim();
    if (trimmed.starts_with("cb:ny:approve:") || trimmed.starts_with("cb:ny:deny:"))
        && (reply_text.starts_with("Approved ") || reply_text.starts_with("Denied "))
    {
        pulse_outbox_wake().notify_one();
        return true;
    }
    false
}

async fn handle_needs_you_callback_with_wake(
    pool: &SqlitePool,
    msg: &InboundImMessage,
    callback_data: &str,
) -> commands::CommandReply {
    let reply = commands::handle_needs_you_callback(pool, msg, callback_data).await;
    maybe_wake_pulse_outbox_after_needs_you(callback_data, &reply.text);
    reply
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn dispatch_command(
    pool: &SqlitePool,
    conversations: &ConversationContext,
    text: &str,
    sender_id: &str,
    chat_id: &str,
    channel_id: &str,
    kind: &str,
    config: &Value,
) -> String {
    let reply = commands::dispatch_command(
        pool,
        conversations,
        text,
        sender_id,
        chat_id,
        channel_id,
        kind,
        config,
    )
    .await;
    maybe_wake_pulse_outbox_after_needs_you(text, &reply);
    reply
}

async fn dispatch_inbound_im_reply(
    pool: &SqlitePool,
    conversations: &ConversationContext,
    msg: &InboundImMessage,
) -> commands::CommandReply {
    let trimmed = msg.text.trim();
    if trimmed.starts_with("cb:ny:") {
        return handle_needs_you_callback_with_wake(pool, msg, trimmed).await;
    }
    let reply = commands::dispatch_inbound_im_reply(pool, conversations, msg).await;
    maybe_wake_pulse_outbox_after_needs_you(&msg.text, &reply.text);
    reply
}

const RECONCILE_SECS: u64 = 5;
const SETTINGS_SECTION: &str = "chat_channels";
pub(crate) const DEFAULT_WEIXIN_ILINK_BASE_URL: &str = "https://ilinkai.weixin.qq.com";

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct ChatChannelRecord {
    id: String,
    kind: String,
    enabled: bool,
    #[serde(default)]
    config: Value,
    #[serde(default)]
    webhook_url: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct ChatChannelStore {
    #[serde(default)]
    channels: Vec<ChatChannelRecord>,
    #[serde(default)]
    command_prefix: String,
    #[serde(default)]
    event_webhooks: Vec<EventWebhook>,
    #[serde(default)]
    message_language: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct EventWebhook {
    url: String,
    #[serde(default)]
    enabled: bool,
}

#[derive(Clone)]
struct InboundTarget {
    channel_id: String,
    kind: String,
    signature: String,
    token: String,
    config: Value,
}

#[derive(Clone, PartialEq, prost::Message)]
struct LarkFrame {
    #[prost(uint64, tag = "1")]
    seq_id: u64,
    #[prost(uint64, tag = "2")]
    log_id: u64,
    #[prost(int32, tag = "3")]
    service: i32,
    #[prost(int32, tag = "4")]
    method: i32,
    #[prost(message, repeated, tag = "5")]
    headers: Vec<LarkFrameHeader>,
    #[prost(string, tag = "6")]
    payload_encoding: String,
    #[prost(string, tag = "7")]
    payload_type: String,
    #[prost(bytes = "vec", tag = "8")]
    payload: Vec<u8>,
    #[prost(string, tag = "9")]
    log_id_new: String,
}

#[derive(Clone, PartialEq, prost::Message)]
struct LarkFrameHeader {
    #[prost(string, tag = "1")]
    key: String,
    #[prost(string, tag = "2")]
    value: String,
}

impl LarkFrame {
    fn header(&self, key: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|header| header.key == key)
            .map(|header| header.value.as_str())
    }

    fn set_header(&mut self, key: &str, value: &str) {
        if let Some(header) = self.headers.iter_mut().find(|header| header.key == key) {
            header.value = value.to_string();
        } else {
            self.headers.push(LarkFrameHeader {
                key: key.to_string(),
                value: value.to_string(),
            });
        }
    }
}

type SessionBridgeKey = (String, String);
type SessionBridgeMap = HashMap<SessionBridgeKey, String>;

const MAX_IM_BRIDGE_ENTRIES: usize = 2048;
const MAX_IM_CHANNEL_STATE_ENTRIES: usize = 512;
const MAX_FEISHU_PARTIALS: usize = 128;
const IM_WS_PING_INTERVAL: Duration = Duration::from_secs(30);
const IM_WS_PONG_TIMEOUT: Duration = Duration::from_secs(30);
const IM_WS_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const IM_WS_BACKOFF_INITIAL_MS: u64 = 2_000;
const IM_WS_BACKOFF_MAX_MS: u64 = 60_000;
const IM_EVENT_DISPATCH_CONCURRENCY: usize = 16;

fn insert_bounded_map_entry<K: Eq + std::hash::Hash + Clone, V>(
    map: &mut HashMap<K, V>,
    key: K,
    value: V,
    max_entries: usize,
) {
    if !map.contains_key(&key) && map.len() >= max_entries {
        let excess = map.len().saturating_sub(max_entries.saturating_sub(1));
        let evict_keys: Vec<K> = map.keys().take(excess).cloned().collect();
        for evict_key in evict_keys {
            map.remove(&evict_key);
        }
    }
    map.insert(key, value);
}

fn session_bridge() -> &'static StdMutex<SessionBridgeMap> {
    static BRIDGE: OnceLock<StdMutex<SessionBridgeMap>> = OnceLock::new();
    BRIDGE.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn folder_bridge() -> &'static StdMutex<HashMap<SessionBridgeKey, Uuid>> {
    static BRIDGE: OnceLock<StdMutex<HashMap<SessionBridgeKey, Uuid>>> = OnceLock::new();
    BRIDGE.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn agent_bridge() -> &'static StdMutex<HashMap<SessionBridgeKey, String>> {
    static BRIDGE: OnceLock<StdMutex<HashMap<SessionBridgeKey, String>>> = OnceLock::new();
    BRIDGE.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub(super) fn set_session_bridge_entry(channel_id: &str, sender_id: &str, conversation_id: String) {
    if let Ok(mut bridge) = session_bridge().lock() {
        insert_bounded_map_entry(
            &mut bridge,
            (channel_id.to_string(), sender_id.to_string()),
            conversation_id,
            MAX_IM_BRIDGE_ENTRIES,
        );
    }
}

pub(super) fn set_folder_bridge_entry(channel_id: &str, sender_id: &str, project_id: Uuid) {
    if let Ok(mut bridge) = folder_bridge().lock() {
        insert_bounded_map_entry(
            &mut bridge,
            (channel_id.to_string(), sender_id.to_string()),
            project_id,
            MAX_IM_BRIDGE_ENTRIES,
        );
    }
}

pub(super) fn set_agent_bridge_entry(channel_id: &str, sender_id: &str, agent_id: String) {
    if let Ok(mut bridge) = agent_bridge().lock() {
        insert_bounded_map_entry(
            &mut bridge,
            (channel_id.to_string(), sender_id.to_string()),
            agent_id,
            MAX_IM_BRIDGE_ENTRIES,
        );
    }
}

fn prune_removed_channel_state(channel_id: &str) {
    if let Ok(mut bridge) = session_bridge().lock() {
        bridge.retain(|(cid, _), _| cid != channel_id);
    }
    if let Ok(mut bridge) = folder_bridge().lock() {
        bridge.retain(|(cid, _), _| cid != channel_id);
    }
    if let Ok(mut bridge) = agent_bridge().lock() {
        bridge.retain(|(cid, _), _| cid != channel_id);
    }
}

fn im_ws_liveness_expired(
    last_rx: Instant,
    ping_sent_at: Option<Instant>,
    now: Instant,
    idle_timeout: Duration,
    pong_timeout: Duration,
) -> bool {
    if let Some(sent_at) = ping_sent_at
        && now.saturating_duration_since(sent_at) >= pong_timeout
    {
        return true;
    }
    now.saturating_duration_since(last_rx) >= idle_timeout
}

fn im_ws_reconnect_backoff(attempt: u32, jitter_seed: u64) -> Duration {
    let shift = attempt.min(5);
    let base_ms = IM_WS_BACKOFF_INITIAL_MS
        .saturating_mul(1u64 << shift)
        .min(IM_WS_BACKOFF_MAX_MS);
    let jitter_window = (base_ms / 4).max(1);
    let jitter_ms = jitter_seed % jitter_window;
    Duration::from_millis(base_ms.saturating_add(jitter_ms).min(IM_WS_BACKOFF_MAX_MS))
}

fn im_ws_jitter_seed(channel_id: &str, attempt: u32) -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let channel_hash = channel_id
        .bytes()
        .fold(0u64, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u64));
    nanos ^ channel_hash ^ (attempt as u64).wrapping_mul(0x9e37_79b9)
}

fn selected_conversation(channel_id: &str, sender_id: &str) -> Option<Uuid> {
    session_bridge()
        .lock()
        .ok()
        .and_then(|bridge| {
            bridge
                .get(&(channel_id.to_string(), sender_id.to_string()))
                .cloned()
        })
        .and_then(|id| Uuid::parse_str(&id).ok())
}

fn connection_states() -> &'static StdMutex<HashMap<String, String>> {
    static STATES: OnceLock<StdMutex<HashMap<String, String>>> = OnceLock::new();
    STATES.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn paused_channels() -> &'static StdMutex<HashSet<String>> {
    static PAUSED: OnceLock<StdMutex<HashSet<String>>> = OnceLock::new();
    PAUSED.get_or_init(|| StdMutex::new(HashSet::new()))
}

fn reconcile_notify() -> &'static tokio::sync::Notify {
    static NOTIFY: OnceLock<tokio::sync::Notify> = OnceLock::new();
    NOTIFY.get_or_init(tokio::sync::Notify::new)
}

/// Wakes the inbound IM reconciler immediately after channel or Bot IM connector binding changes.
pub fn notify_chat_inbound_reconcile() {
    reconcile_notify().notify_waiters();
}

pub(crate) fn set_connection_state(channel_id: &str, state: &str) {
    if let Ok(mut states) = connection_states().lock() {
        insert_bounded_map_entry(
            &mut states,
            channel_id.to_string(),
            state.to_string(),
            MAX_IM_CHANNEL_STATE_ENTRIES,
        );
    }
}

pub fn chat_channel_connection_states() -> HashMap<String, String> {
    connection_states()
        .lock()
        .map(|states| states.clone())
        .unwrap_or_default()
}

pub fn connect_chat_channel(channel_id: &str) {
    if let Ok(mut paused) = paused_channels().lock() {
        paused.remove(channel_id);
    }
    set_connection_state(channel_id, "connecting");
    reconcile_notify().notify_waiters();
}

pub fn disconnect_chat_channel(channel_id: &str) {
    if let Ok(mut paused) = paused_channels().lock() {
        if !paused.contains(channel_id) && paused.len() >= MAX_IM_CHANNEL_STATE_ENTRIES {
            let excess = paused
                .len()
                .saturating_sub(MAX_IM_CHANNEL_STATE_ENTRIES.saturating_sub(1));
            let evict_keys: Vec<String> = paused.iter().take(excess).cloned().collect();
            for key in evict_keys {
                paused.remove(&key);
            }
        }
        paused.insert(channel_id.to_string());
    }
    set_connection_state(channel_id, "disconnected");
    reconcile_notify().notify_waiters();
}

fn is_paused(channel_id: &str) -> bool {
    paused_channels()
        .lock()
        .ok()
        .map(|paused| paused.contains(channel_id))
        .unwrap_or(false)
}

struct RunningChannel {
    signature: String,
    shutdown: Arc<AtomicBool>,
    cancel: CancellationToken,
    handle: Option<JoinHandle<()>>,
}

impl RunningChannel {
    async fn stop(mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        self.cancel.cancel();
        if let Some(handle) = self.handle.take() {
            handle.abort();
            let _ = handle.await;
        }
    }
}

impl Drop for RunningChannel {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        self.cancel.cancel();
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

/// Start Telegram / Feishu / QQ inbound loops against the current Host.
pub fn start_chat_inbound(pool: SqlitePool, conversations: ConversationContext) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut running: HashMap<String, RunningChannel> = HashMap::new();
        let mut last_daily_report = String::new();
        loop {
            if let Ok(targets) = inbound_targets(&pool).await {
                let desired = targets
                    .iter()
                    .map(|target| target.channel_id.clone())
                    .collect::<HashSet<_>>();
                let removed_ids = running
                    .keys()
                    .filter(|id| !desired.contains(*id))
                    .cloned()
                    .collect::<Vec<_>>();
                for id in removed_ids {
                    if let Some(channel) = running.remove(&id) {
                        channel.stop().await;
                        set_connection_state(&id, "disconnected");
                        prune_removed_channel_state(&id);
                    }
                }
                for target in targets {
                    let restart = running.get(&target.channel_id).is_none_or(|channel| {
                        channel.signature != target.signature
                            || channel.handle.as_ref().is_some_and(JoinHandle::is_finished)
                    });
                    if restart {
                        if let Some(previous) = running.remove(&target.channel_id) {
                            previous.stop().await;
                        }
                        let shutdown = Arc::new(AtomicBool::new(false));
                        let cancel = CancellationToken::new();
                        let handle = spawn_receiver(
                            pool.clone(),
                            conversations.clone(),
                            &target,
                            shutdown.clone(),
                            cancel.clone(),
                        );
                        running.insert(
                            target.channel_id,
                            RunningChannel {
                                signature: target.signature,
                                shutdown,
                                cancel,
                                handle,
                            },
                        );
                    }
                }
            }
            if let Ok(store) = load_store().await {
                let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
                if stamp != last_daily_report {
                    for channel in store.channels.iter().filter(|channel| channel.enabled) {
                        let enabled = channel
                            .config
                            .get("daily_report_enabled")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let time = config_str(&channel.config, "daily_report_time");
                        if enabled && !time.is_empty() && stamp.ends_with(&time) {
                            let summary = today_conversations(&pool).await;
                            let tokens =
                                load_channel_tokens(std::slice::from_ref(&channel.id)).await;
                            let token = tokens.get(&channel.id);
                            let _ = services::services::chat_delivery::deliver_rich(
                                &channel.id,
                                &channel.kind,
                                &channel.config,
                                token.map(String::as_str),
                                &services::services::chat_delivery::RichMessage::info(summary)
                                    .with_title("VibeX daily summary"),
                            )
                            .await;
                            last_daily_report = stamp.clone();
                        }
                    }
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(RECONCILE_SECS)) => {}
                _ = reconcile_notify().notified() => {}
            }
        }
    })
}

fn normalize_im_channel_kind(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "wechat" | "weixin-ilink" | "weixin_ilink" | "wechat-ilink" | "wechat_ilink" => {
            "weixin".to_string()
        }
        other => other.to_string(),
    }
}

fn normalize_bot_v2_im_config(kind: &str, config: &mut Value) {
    let Some(obj) = config.as_object_mut() else {
        return;
    };
    for (camel, snake) in [
        ("baseUrl", "base_url"),
        ("appId", "app_id"),
        ("wsUrl", "ws_url"),
        ("botToken", "bot_token"),
        ("appSecret", "app_secret"),
        ("accessToken", "access_token"),
        ("transportMode", "mode"),
    ] {
        let missing = obj
            .get(snake)
            .and_then(Value::as_str)
            .map(str::trim)
            .is_none_or(str::is_empty);
        if missing
            && let Some(val) = obj
                .get(camel)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToOwned::to_owned)
        {
            obj.insert(snake.to_string(), json!(val));
        }
    }

    if kind == "weixin" {
        let mode_missing = obj
            .get("mode")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_none_or(str::is_empty);
        if mode_missing {
            obj.insert("mode".to_string(), json!("ilink"));
        }
        let is_ilink = obj
            .get("mode")
            .and_then(Value::as_str)
            .map(|v| v.trim().eq_ignore_ascii_case("ilink"))
            .unwrap_or(false);
        let base_url_missing = obj
            .get("base_url")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_none_or(str::is_empty);
        if is_ilink && base_url_missing {
            obj.insert("base_url".to_string(), json!(DEFAULT_WEIXIN_ILINK_BASE_URL));
        }
    }
}

fn push_inbound_target_for_channel(
    targets: &mut Vec<InboundTarget>,
    seen_ids: &mut HashSet<String>,
    channel_id: String,
    kind: &str,
    token: String,
    mut config: Value,
) {
    if is_paused(&channel_id) || !seen_ids.insert(channel_id.clone()) {
        return;
    }
    let normalized_kind = normalize_im_channel_kind(kind);
    match normalized_kind.as_str() {
        "telegram" => {
            if token.is_empty() {
                tracing::warn!(
                    channel_id = %channel_id,
                    platform = "telegram",
                    "skipping Telegram inbound polling: missing bot token"
                );
                set_connection_state(&channel_id, "error");
                return;
            }
            targets.push(InboundTarget {
                channel_id,
                kind: "telegram".into(),
                signature: format!("tg:{token}"),
                token,
                config,
            });
        }
        "feishu" => {
            if token.is_empty() {
                tracing::warn!(
                    channel_id = %channel_id,
                    platform = "feishu",
                    "skipping Feishu inbound listener: missing app_secret/token"
                );
                set_connection_state(&channel_id, "error");
                return;
            }
            targets.push(InboundTarget {
                channel_id,
                kind: "feishu".into(),
                signature: format!("fs:{}:{token}", config_str(&config, "app_id")),
                token,
                config,
            });
        }
        "weixin" => {
            let mode = config_str(&config, "mode").to_ascii_lowercase();
            let use_ilink = mode.is_empty()
                || mode == "ilink"
                || !config_str(&config, "base_url").is_empty();
            if !use_ilink {
                tracing::info!(
                    channel_id = %channel_id,
                    platform = "weixin",
                    mode = %mode,
                    "Weixin channel configured in passive mode; background iLink polling disabled"
                );
                set_connection_state(&channel_id, "webhook");
                return;
            }
            if token.is_empty() {
                tracing::warn!(
                    channel_id = %channel_id,
                    platform = "weixin",
                    mode = "ilink",
                    "skipping Weixin iLink inbound polling: missing bot token"
                );
                set_connection_state(&channel_id, "error");
                return;
            }
            let base_url = {
                let configured = config_str(&config, "base_url");
                if configured.is_empty() {
                    if let Some(obj) = config.as_object_mut() {
                        obj.insert("base_url".to_string(), json!(DEFAULT_WEIXIN_ILINK_BASE_URL));
                        if mode.is_empty() {
                            obj.insert("mode".to_string(), json!("ilink"));
                        }
                    }
                    DEFAULT_WEIXIN_ILINK_BASE_URL.to_string()
                } else {
                    configured
                }
            };
            tracing::debug!(
                channel_id = %channel_id,
                platform = "weixin",
                mode = "ilink",
                base_url = %base_url,
                "enrolling Weixin iLink inbound polling target"
            );
            targets.push(InboundTarget {
                channel_id,
                kind: "weixin".into(),
                signature: format!("wx:{base_url}:{token}"),
                token,
                config,
            });
        }
        "qq" => {
            let ws_url = qq_ws_url(&config);
            if ws_url.is_empty() {
                tracing::warn!(
                    channel_id = %channel_id,
                    platform = "qq",
                    "skipping QQ inbound listener: missing ws_url"
                );
                set_connection_state(&channel_id, "error");
                return;
            }
            targets.push(InboundTarget {
                channel_id,
                kind: "qq".into(),
                signature: format!("qq:{ws_url}:{token}:{}", config_str(&config, "base_url")),
                token,
                config,
            });
        }
        "slack" | "wecom" | "discord" | "dingtalk" | "webhook" => {
            tracing::info!(
                channel_id = %channel_id,
                platform = %normalized_kind,
                "IM channel uses passive webhook ingress (no background polling loop)"
            );
            set_connection_state(&channel_id, "webhook");
        }
        other => {
            tracing::debug!(
                channel_id = %channel_id,
                platform = %other,
                "ignoring unsupported IM inbound platform"
            );
        }
    }
}

async fn inbound_targets(pool: &SqlitePool) -> Result<Vec<InboundTarget>, String> {
    let mut targets = Vec::new();
    let mut seen_ids = HashSet::new();

    if let Ok(store) = load_store().await {
        let ids = store
            .channels
            .iter()
            .map(|channel| channel.id.clone())
            .collect::<Vec<_>>();
        let tokens = load_channel_tokens(&ids).await;
        for channel in store.channels.into_iter().filter(|channel| channel.enabled) {
            let token = tokens
                .get(&channel.id)
                .cloned()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| config_token(&channel.config));
            let kind = channel.kind.clone();
            let _ = channel.webhook_url;
            push_inbound_target_for_channel(
                &mut targets,
                &mut seen_ids,
                channel.id,
                kind.as_str(),
                token,
                channel.config,
            );
        }
    }

    if let Ok(bindings) =
        BotConnectorBindingDb::list_enabled_by_kind(pool, ConnectorBindingKind::ImChannel).await
    {
        let vault = chat_notify::default_im_credential_vault().await;
        for binding in bindings {
            let mut config = binding.config_json.clone();
            let mut kind = binding_str(&config, &["platform", "provider", "kind", "channelKind"])
                .map(normalize_im_channel_kind)
                .unwrap_or_default();
            if kind.is_empty()
                && let Some(account_id) = binding.account_id.as_deref()
                && let Ok(Some(account)) =
                    db::models::bot_v2::ConnectorAccountDb::get_by_id(pool, account_id).await
            {
                kind = normalize_im_channel_kind(&account.provider);
            }
            if kind.is_empty() {
                continue;
            }
            normalize_bot_v2_im_config(&kind, &mut config);

            let channel_id = config
                .get("channel_id")
                .or_else(|| config.get("channelId"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("bot-im:{}:{}", binding.owner_id, binding.binding_id));

            let creds = chat_notify::resolve_im_credentials(
                pool,
                vault.as_deref(),
                binding.account_id.as_deref(),
                Some(&channel_id),
                ImPlatform::parse(&kind),
                &config,
            )
            .await;

            if let Some(obj) = config.as_object_mut() {
                if let Some(app_id) = creds.app_id.as_deref().filter(|v| !v.trim().is_empty())
                    && !obj.contains_key("app_id")
                {
                    obj.insert("app_id".to_string(), json!(app_id));
                }
                if let Some(base_url) = creds.base_url.as_deref().filter(|v| !v.trim().is_empty())
                    && !obj.contains_key("base_url")
                {
                    obj.insert("base_url".to_string(), json!(base_url));
                }
            }
            normalize_bot_v2_im_config(&kind, &mut config);

            let token = creds
                .token
                .or(creds.app_secret)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| config_token(&config));

            push_inbound_target_for_channel(
                &mut targets,
                &mut seen_ids,
                channel_id,
                kind.as_str(),
                token,
                config,
            );
        }
    }

    Ok(targets)
}

fn config_token(config: &Value) -> String {
    config
        .get("bot_token")
        .or_else(|| config.get("botToken"))
        .or_else(|| config.get("app_secret"))
        .or_else(|| config.get("appSecret"))
        .or_else(|| config.get("access_token"))
        .or_else(|| config.get("accessToken"))
        .or_else(|| config.get("token"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn config_str(config: &Value, key: &str) -> String {
    config
        .get(key)
        .and_then(Value::as_str)
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

fn value_to_id(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn explicit_authorized_senders(config: &Value) -> HashSet<String> {
    let mut senders = HashSet::new();
    if let Some(list) = config.get("authorized_senders").and_then(Value::as_array) {
        for item in list {
            if let Some(id) = value_to_id(item) {
                senders.insert(id);
            }
        }
    }
    senders
}

fn is_sender_authorized(kind: &str, config: &Value, sender_id: &str, chat_id: &str) -> bool {
    let trimmed_sender = sender_id.trim();
    let sender_base = trimmed_sender
        .split_once(":topic:")
        .map(|(base, _)| base.trim())
        .unwrap_or(trimmed_sender);
    if sender_base.is_empty() {
        return false;
    }

    let explicit_senders = explicit_authorized_senders(config);
    if !explicit_senders.is_empty() {
        return explicit_senders.contains(trimmed_sender) || explicit_senders.contains(sender_base);
    }

    let trimmed_chat = chat_id.trim();
    if trimmed_chat.is_empty() {
        return false;
    }
    let destination_key = if kind == "qq" { "target_id" } else { "chat_id" };
    config
        .get(destination_key)
        .and_then(value_to_id)
        .is_some_and(|bound_destination| bound_destination == trimmed_chat)
}

pub async fn post_event_webhooks(event: &str, body: &str) {
    let Ok(store) = load_store().await else {
        return;
    };
    for hook in store
        .event_webhooks
        .into_iter()
        .filter(|hook| hook.enabled && !hook.url.trim().is_empty())
    {
        let Ok(client) = crate::pulse_outbox::build_safe_outbound_client(
            &hook.url,
            false,
            Duration::from_secs(5),
            None,
        )
        .await
        else {
            tracing::warn!(url = %hook.url, "blocked unsafe event webhook URL");
            continue;
        };
        let payload = json!({
            "event": event,
            "body": body,
            "source": "vibex",
        });
        if let Ok(response) = client.post(&hook.url).json(&payload).send().await {
            crate::http_client::drain_response_body(response).await;
        }
    }
}

async fn load_store() -> Result<ChatChannelStore, String> {
    let path = utils::assets::settings_path();
    match services::services::settings_store::read_section(&path, SETTINGS_SECTION)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(store) => Ok(store),
        None => Ok(ChatChannelStore::default()),
    }
}

const TELEGRAM_ERROR_BACKOFF_INITIAL: Duration = Duration::from_secs(2);
const TELEGRAM_ERROR_BACKOFF_MAX: Duration = Duration::from_secs(60);

fn next_telegram_error_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(TELEGRAM_ERROR_BACKOFF_MAX)
}

fn parse_telegram_updates(status_ok: bool, body: &Value) -> Option<&Vec<Value>> {
    if !status_ok {
        return None;
    }
    if body.get("ok").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    body.get("result").and_then(Value::as_array)
}

fn spawn_receiver(
    pool: SqlitePool,
    conversations: ConversationContext,
    target: &InboundTarget,
    shutdown: Arc<AtomicBool>,
    cancel: CancellationToken,
) -> Option<JoinHandle<()>> {
    match target.kind.as_str() {
        "telegram" => Some(spawn_telegram_loop(
            pool,
            conversations,
            target.channel_id.clone(),
            target.token.clone(),
            target.config.clone(),
            shutdown,
            cancel,
        )),
        "qq" => Some(spawn_qq_loop(
            pool,
            conversations,
            target.channel_id.clone(),
            target.config.clone(),
            target.token.clone(),
            shutdown,
            cancel,
        )),
        "weixin" => {
            let base_url = {
                let configured = config_str(&target.config, "base_url");
                if configured.is_empty() {
                    DEFAULT_WEIXIN_ILINK_BASE_URL.to_string()
                } else {
                    configured
                }
            };
            crate::weixin_ilink::spawn_weixin_ilink_loop(
                pool,
                conversations,
                target.channel_id.clone(),
                target.token.clone(),
                base_url,
                target.config.clone(),
                shutdown,
            );
            None
        }
        "feishu" => Some(spawn_feishu_loop(
            pool,
            conversations,
            target.channel_id.clone(),
            target.config.clone(),
            target.token.clone(),
            shutdown,
            cancel,
        )),
        _ => None,
    }
}

fn spawn_telegram_loop(
    pool: SqlitePool,
    conversations: ConversationContext,
    channel_id: String,
    bot_token: String,
    config: Value,
    shutdown: Arc<AtomicBool>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let client = http_client();
        let mut offset: i64 = 0;
        let mut error_backoff = TELEGRAM_ERROR_BACKOFF_INITIAL;
        set_connection_state(&channel_id, "connecting");
        while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
            let url = format!(
                "https://api.telegram.org/bot{bot_token}/getUpdates?timeout=25&offset={offset}"
            );
            let response = tokio::select! {
                _ = cancel.cancelled() => break,
                res = client.get(&url).send() => res,
            };
            let (status_ok, body) = match response {
                Ok(response) => {
                    let status_ok = response.status().is_success();
                    let payload = tokio::select! {
                        _ = cancel.cancelled() => break,
                        res = response.json::<Value>() => res.unwrap_or(Value::Null),
                    };
                    (status_ok, payload)
                }
                Err(_) => (false, Value::Null),
            };
            let Some(updates) = parse_telegram_updates(status_ok, &body) else {
                set_connection_state(&channel_id, "error");
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep(error_backoff) => {}
                }
                error_backoff = next_telegram_error_backoff(error_backoff);
                continue;
            };
            error_backoff = TELEGRAM_ERROR_BACKOFF_INITIAL;
            set_connection_state(&channel_id, "connected");
            for update in updates {
                if let Some(update_id) = update.get("update_id").and_then(Value::as_i64) {
                    offset = update_id + 1;
                }
                if let Some(callback) = update.get("callback_query") {
                    let is_needs_you_cb = callback
                        .get("data")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .is_some_and(|data| {
                            data.starts_with("cb:ny:approve:") || data.starts_with("cb:ny:deny:")
                        });
                    handle_telegram_callback(
                        &pool,
                        &conversations,
                        &client,
                        &bot_token,
                        &channel_id,
                        &config,
                        callback,
                    )
                    .await;
                    if is_needs_you_cb {
                        pulse_outbox_wake().notify_one();
                    }
                    continue;
                }
                let Some(text) = update.pointer("/message/text").and_then(Value::as_str) else {
                    continue;
                };
                let Some(chat_id) = update.pointer("/message/chat/id").and_then(value_to_id) else {
                    continue;
                };
                let sender_id = update
                    .pointer("/message/from/id")
                    .and_then(value_to_id)
                    .unwrap_or_default();
                let message_id = update.pointer("/message/message_id").and_then(value_to_id);
                let sender_display_name = update
                    .pointer("/message/from/username")
                    .or_else(|| update.pointer("/message/from/first_name"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                let thread_id = update
                    .pointer("/message/message_thread_id")
                    .and_then(value_to_id);
                let topic_mode = config
                    .get("topic_mode")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if topic_mode && thread_id.is_none() && !text.trim().starts_with('/') {
                    continue;
                }
                let scoped_sender = match thread_id.as_deref() {
                    Some(thread) if topic_mode => format!("{sender_id}:topic:{thread}"),
                    _ => sender_id,
                };
                let inbound = InboundImMessage {
                    platform: ImPlatform::Telegram,
                    channel_id: channel_id.clone(),
                    chat_id: chat_id.clone(),
                    sender_id: scoped_sender,
                    sender_display_name,
                    text: text.trim().to_string(),
                    message_id,
                    thread_id: thread_id.clone(),
                    message_type: update
                        .pointer("/message/chat/type")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    channel_config: config.clone(),
                };
                let reply = dispatch_inbound_im_reply(&pool, &conversations, &inbound).await;
                if reply.is_empty() {
                    continue;
                }
                telegram_send_reply(&client, &bot_token, &chat_id, thread_id.as_deref(), &reply)
                    .await;
            }
        }
        set_connection_state(&channel_id, "disconnected");
    })
}

fn qq_ws_url(config: &Value) -> String {
    let explicit = config_str(config, "ws_url");
    if !explicit.is_empty() {
        return explicit;
    }
    let base = config_str(config, "base_url");
    if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        String::new()
    }
}

fn spawn_qq_loop(
    pool: SqlitePool,
    conversations: ConversationContext,
    channel_id: String,
    config: Value,
    token: String,
    shutdown: Arc<AtomicBool>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let ws_base = qq_ws_url(&config);
        let base_url = config_str(&config, "base_url");
        let dispatch_permits = Arc::new(tokio::sync::Semaphore::new(IM_EVENT_DISPATCH_CONCURRENCY));
        let mut reconnect_attempt: u32 = 0;
        set_connection_state(&channel_id, "connecting");
        while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
            let url = if token.trim().is_empty() {
                ws_base.clone()
            } else {
                let sep = if ws_base.contains('?') { '&' } else { '?' };
                format!("{ws_base}{sep}access_token={token}")
            };
            let connected = tokio::select! {
                _ = cancel.cancelled() => break,
                res = tokio::time::timeout(IM_WS_PING_INTERVAL, tokio_tungstenite::connect_async(&url)) => res,
            };
            match connected {
                Ok(Ok((stream, _))) => {
                    reconnect_attempt = 0;
                    set_connection_state(&channel_id, "connected");
                    let (mut write, mut read) = stream.split();
                    let mut liveness_tick = tokio::time::interval(IM_WS_PING_INTERVAL);
                    liveness_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    liveness_tick.tick().await;
                    let mut last_rx = Instant::now();
                    let mut ping_sent_at: Option<Instant> = None;
                    while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
                        tokio::select! {
                            _ = cancel.cancelled() => {
                                let _ = write.close().await;
                                break;
                            }
                            _ = liveness_tick.tick() => {
                                let now = Instant::now();
                                if im_ws_liveness_expired(
                                    last_rx,
                                    ping_sent_at,
                                    now,
                                    IM_WS_IDLE_TIMEOUT,
                                    IM_WS_PONG_TIMEOUT,
                                ) {
                                    tracing::warn!(channel_id = %channel_id, "QQ ws liveness timeout; reconnecting");
                                    let _ = write.close().await;
                                    break;
                                }
                                if write.send(tungstenite::Message::Ping(Vec::new().into())).await.is_err() {
                                    break;
                                }
                                if ping_sent_at.is_none() {
                                    ping_sent_at = Some(now);
                                }
                            }
                            next_msg = read.next() => {
                                match next_msg {
                                    Some(Ok(tungstenite::Message::Text(text))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                        if let Ok(event) = serde_json::from_str::<Value>(text.as_str()) {
                                            let permits = Arc::clone(&dispatch_permits);
                                            let pool = pool.clone();
                                            let conversations = conversations.clone();
                                            let channel_id = channel_id.clone();
                                            let config = config.clone();
                                            let base_url = base_url.clone();
                                            let token = token.clone();
                                            tokio::spawn(async move {
                                                let Ok(_permit) = permits.acquire_owned().await else {
                                                    return;
                                                };
                                                handle_qq_event(
                                                    &pool,
                                                    &conversations,
                                                    &channel_id,
                                                    &config,
                                                    &base_url,
                                                    &token,
                                                    &event,
                                                )
                                                .await;
                                            });
                                        }
                                    }
                                    Some(Ok(tungstenite::Message::Ping(data))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                        if write.send(tungstenite::Message::Pong(data)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(Ok(tungstenite::Message::Pong(_))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                    }
                                    Some(Ok(tungstenite::Message::Close(_))) | None => break,
                                    Some(Err(_)) => break,
                                    _ => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(Err(error)) => {
                    tracing::warn!(channel_id = %channel_id, %error, "QQ ws connect failed");
                    set_connection_state(&channel_id, "error");
                }
                Err(_) => {
                    tracing::warn!(channel_id = %channel_id, "QQ ws connect timed out");
                    set_connection_state(&channel_id, "error");
                }
            }
            if cancel.is_cancelled() || shutdown.load(Ordering::Relaxed) {
                break;
            }
            let delay = im_ws_reconnect_backoff(
                reconnect_attempt,
                im_ws_jitter_seed(&channel_id, reconnect_attempt),
            );
            reconnect_attempt = reconnect_attempt.saturating_add(1);
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
        set_connection_state(&channel_id, "disconnected");
    })
}

async fn handle_qq_event(
    pool: &SqlitePool,
    conversations: &ConversationContext,
    channel_id: &str,
    config: &Value,
    base_url: &str,
    token: &str,
    event: &Value,
) {
    if event.get("post_type").and_then(Value::as_str) != Some("message") {
        return;
    }
    let text = event
        .get("raw_message")
        .or_else(|| event.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        return;
    }
    let is_group = event.get("message_type").and_then(Value::as_str) == Some("group");
    let Some(source_id) = (if is_group {
        event.get("group_id").and_then(value_to_id)
    } else {
        event.get("user_id").and_then(value_to_id)
    }) else {
        return;
    };
    let sender_id = event
        .pointer("/sender/user_id")
        .and_then(value_to_id)
        .unwrap_or_default();
    let sender_display_name = event
        .pointer("/sender/card")
        .or_else(|| event.pointer("/sender/nickname"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let message_id = event.get("message_id").and_then(value_to_id);
    let inbound = InboundImMessage {
        platform: ImPlatform::Qq,
        channel_id: channel_id.to_string(),
        chat_id: source_id.clone(),
        sender_id,
        sender_display_name,
        text,
        message_id,
        thread_id: None,
        message_type: Some(if is_group { "group" } else { "private" }.to_string()),
        channel_config: config.clone(),
    };
    let reply = dispatch_inbound_im_reply(pool, conversations, &inbound)
        .await
        .text;
    if reply.is_empty() {
        return;
    }
    let endpoint = if is_group {
        "send_group_msg"
    } else {
        "send_private_msg"
    };
    let url = format!("{}/{endpoint}", base_url.trim_end_matches('/'));
    let payload = if is_group {
        json!({ "group_id": source_id.parse::<i64>().ok(), "message": reply })
    } else {
        json!({ "user_id": source_id.parse::<i64>().ok(), "message": reply })
    };
    let mut request = http_client().post(url).json(&payload);
    if !token.trim().is_empty() {
        request = request.bearer_auth(token);
    }
    if let Ok(resp) = request.send().await {
        crate::http_client::drain_response_body(resp).await;
    }
}

async fn feishu_ws_url(app_id: &str, app_secret: &str) -> Result<String, String> {
    let response = http_client()
        .post("https://open.feishu.cn/callback/ws/endpoint")
        .json(&json!({ "AppID": app_id, "AppSecret": app_secret }))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    let payload: Value = response.json().await.map_err(|error| error.to_string())?;
    if payload.get("code").and_then(Value::as_i64) != Some(0) {
        return Err(payload
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("feishu ws endpoint error")
            .to_string());
    }
    payload
        .pointer("/data/URL")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| "feishu ws URL missing".to_string())
}

fn spawn_feishu_loop(
    pool: SqlitePool,
    conversations: ConversationContext,
    channel_id: String,
    config: Value,
    app_secret: String,
    shutdown: Arc<AtomicBool>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let app_id = config_str(&config, "app_id");
        let dispatch_permits = Arc::new(tokio::sync::Semaphore::new(IM_EVENT_DISPATCH_CONCURRENCY));
        let mut reconnect_attempt: u32 = 0;
        set_connection_state(&channel_id, "connecting");
        while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
            let ws_url_res = tokio::select! {
                _ = cancel.cancelled() => break,
                res = feishu_ws_url(&app_id, &app_secret) => res,
            };
            let ws_url = match ws_url_res {
                Ok(url) => url,
                Err(error) => {
                    tracing::warn!(channel_id = %channel_id, %error, "Feishu ws endpoint failed");
                    set_connection_state(&channel_id, "error");
                    let delay = im_ws_reconnect_backoff(
                        reconnect_attempt,
                        im_ws_jitter_seed(&channel_id, reconnect_attempt),
                    );
                    reconnect_attempt = reconnect_attempt.saturating_add(1);
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(delay) => {}
                    }
                    continue;
                }
            };
            let connected = tokio::select! {
                _ = cancel.cancelled() => break,
                res = tokio::time::timeout(IM_WS_PING_INTERVAL, tokio_tungstenite::connect_async(&ws_url)) => res,
            };
            match connected {
                Ok(Ok((stream, _))) => {
                    reconnect_attempt = 0;
                    set_connection_state(&channel_id, "connected");
                    let (mut write, mut read) = stream.split();
                    let mut partials: HashMap<String, (i32, HashMap<i32, Vec<u8>>)> =
                        HashMap::new();
                    let mut liveness_tick = tokio::time::interval(IM_WS_PING_INTERVAL);
                    liveness_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    liveness_tick.tick().await;
                    let mut last_rx = Instant::now();
                    let mut ping_sent_at: Option<Instant> = None;
                    while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
                        tokio::select! {
                            _ = cancel.cancelled() => {
                                let _ = write.close().await;
                                break;
                            }
                            _ = liveness_tick.tick() => {
                                let now = Instant::now();
                                if im_ws_liveness_expired(
                                    last_rx,
                                    ping_sent_at,
                                    now,
                                    IM_WS_IDLE_TIMEOUT,
                                    IM_WS_PONG_TIMEOUT,
                                ) {
                                    tracing::warn!(channel_id = %channel_id, "Feishu ws liveness timeout; reconnecting");
                                    let _ = write.close().await;
                                    break;
                                }
                                if write.send(tungstenite::Message::Ping(Vec::new().into())).await.is_err() {
                                    break;
                                }
                                if ping_sent_at.is_none() {
                                    ping_sent_at = Some(now);
                                }
                            }
                            next_msg = read.next() => {
                                match next_msg {
                                    Some(Ok(tungstenite::Message::Binary(data))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                        let Ok(frame) = LarkFrame::decode(data.as_ref()) else {
                                            continue;
                                        };
                                        let frame_type = frame.header("type").unwrap_or("").to_string();
                                        if frame.method == 0 && frame_type == "ping" {
                                            let mut pong = frame.clone();
                                            pong.set_header("type", "pong");
                                            pong.payload = Vec::new();
                                            let mut buf = Vec::new();
                                            if pong.encode(&mut buf).is_ok()
                                                && write
                                                    .send(tungstenite::Message::Binary(buf.into()))
                                                    .await
                                                    .is_err()
                                            {
                                                break;
                                            }
                                        } else if frame.method == 1 && frame_type == "event" {
                                            let msg_id =
                                                frame.header("message_id").unwrap_or("").to_string();
                                            let sum = frame
                                                .header("sum")
                                                .and_then(|value| value.parse().ok())
                                                .unwrap_or(1);
                                            let seq = frame
                                                .header("seq")
                                                .and_then(|value| value.parse().ok())
                                                .unwrap_or(0);
                                            let full = if sum <= 1 {
                                                Some(frame.payload.clone())
                                            } else {
                                                if !partials.contains_key(&msg_id)
                                                    && partials.len() >= MAX_FEISHU_PARTIALS
                                                {
                                                    partials.clear();
                                                }
                                                let entry = partials
                                                    .entry(msg_id.clone())
                                                    .or_insert((sum, HashMap::new()));
                                                entry.1.insert(seq, frame.payload.clone());
                                                if entry.1.len() as i32 >= entry.0 {
                                                    let mut combined = Vec::new();
                                                    for index in 0..entry.0 {
                                                        if let Some(part) = entry.1.get(&index) {
                                                            combined.extend_from_slice(part);
                                                        }
                                                    }
                                                    partials.remove(&msg_id);
                                                    Some(combined)
                                                } else {
                                                    None
                                                }
                                            };
                                            if let Some(bytes) = full {
                                                let mut ack = frame.clone();
                                                ack.payload = br#"{"code":200}"#.to_vec();
                                                let mut buf = Vec::new();
                                                if ack.encode(&mut buf).is_ok()
                                                    && write
                                                        .send(tungstenite::Message::Binary(buf.into()))
                                                        .await
                                                        .is_err()
                                                {
                                                    break;
                                                }
                                                if let Ok(text) = std::str::from_utf8(&bytes)
                                                    && let Ok(event) = serde_json::from_str::<Value>(text)
                                                {
                                                    let permits = Arc::clone(&dispatch_permits);
                                                    let pool = pool.clone();
                                                    let conversations = conversations.clone();
                                                    let channel_id = channel_id.clone();
                                                    let config = config.clone();
                                                    let app_id = app_id.clone();
                                                    let app_secret = app_secret.clone();
                                                    tokio::spawn(async move {
                                                        let Ok(_permit) = permits.acquire_owned().await else {
                                                            return;
                                                        };
                                                        handle_feishu_event(
                                                            &pool,
                                                            &conversations,
                                                            &channel_id,
                                                            &config,
                                                            &app_id,
                                                            &app_secret,
                                                            &event,
                                                        )
                                                        .await;
                                                    });
                                                }
                                            }
                                        }
                                    }
                                    Some(Ok(tungstenite::Message::Ping(data))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                        if write.send(tungstenite::Message::Pong(data)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(Ok(tungstenite::Message::Pong(_))) => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                    }
                                    Some(Ok(tungstenite::Message::Close(_))) | None => break,
                                    Some(Err(_)) => break,
                                    _ => {
                                        last_rx = Instant::now();
                                        ping_sent_at = None;
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(Err(error)) => {
                    tracing::warn!(channel_id = %channel_id, %error, "Feishu ws connect failed");
                    set_connection_state(&channel_id, "error");
                }
                Err(_) => {
                    tracing::warn!(channel_id = %channel_id, "Feishu ws connect timed out");
                    set_connection_state(&channel_id, "error");
                }
            }
            if cancel.is_cancelled() || shutdown.load(Ordering::Relaxed) {
                break;
            }
            let delay = im_ws_reconnect_backoff(
                reconnect_attempt,
                im_ws_jitter_seed(&channel_id, reconnect_attempt),
            );
            reconnect_attempt = reconnect_attempt.saturating_add(1);
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(delay) => {}
            }
        }
        set_connection_state(&channel_id, "disconnected");
    })
}

async fn handle_feishu_event(
    pool: &SqlitePool,
    conversations: &ConversationContext,
    channel_id: &str,
    config: &Value,
    app_id: &str,
    app_secret: &str,
    event: &Value,
) {
    if event.pointer("/header/event_type").and_then(Value::as_str) != Some("im.message.receive_v1")
    {
        return;
    }
    crate::pulse_connectors::spawn_feishu_inbound_pulse_bridge(
        pool.clone(),
        channel_id.to_string(),
        config.clone(),
        event.clone(),
    );
    if event
        .pointer("/event/message/message_type")
        .and_then(Value::as_str)
        != Some("text")
    {
        return;
    }
    let chat_type = event
        .pointer("/event/message/chat_type")
        .and_then(Value::as_str)
        .unwrap_or("p2p");
    let content = event
        .pointer("/event/message/content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let mut text = serde_json::from_str::<Value>(content)
        .ok()
        .and_then(|value| {
            value
                .get("text")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
        .unwrap_or_default();
    if chat_type == "group" {
        let Some(mentions) = event
            .pointer("/event/message/mentions")
            .and_then(Value::as_array)
            .filter(|mentions| !mentions.is_empty())
        else {
            return;
        };
        let configured_bot_open_id = config
            .get("bot_open_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty());
        let addressed_bot = if let Some(bot_open_id) = configured_bot_open_id {
            mentions.iter().any(|mention| {
                mention
                    .pointer("/id/open_id")
                    .or_else(|| mention.get("open_id"))
                    .and_then(Value::as_str)
                    == Some(bot_open_id)
            })
        } else {
            let store = load_store().await.unwrap_or_default();
            let prefix = if store.command_prefix.trim().is_empty() {
                "/".to_string()
            } else {
                store.command_prefix
            };
            let trimmed_raw = text.trim_start();
            mentions.iter().any(|mention| {
                mention
                    .get("key")
                    .and_then(Value::as_str)
                    .is_some_and(|key| trimmed_raw.starts_with(key))
            }) || trimmed_raw.contains(&prefix)
        };
        if !addressed_bot {
            return;
        }
    }
    if let Some(mentions) = event
        .pointer("/event/message/mentions")
        .and_then(Value::as_array)
    {
        for mention in mentions {
            if let Some(key) = mention.get("key").and_then(Value::as_str) {
                text = text.replace(key, "");
            }
        }
    }
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    let Some(chat_id) = event
        .pointer("/event/message/chat_id")
        .and_then(Value::as_str)
    else {
        return;
    };
    let sender_id = event
        .pointer("/event/sender/sender_id/open_id")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let message_id = event
        .pointer("/event/message/message_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let thread_id = event
        .pointer("/event/message/thread_id")
        .or_else(|| event.pointer("/event/message/root_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let inbound = InboundImMessage {
        platform: ImPlatform::Feishu,
        channel_id: channel_id.to_string(),
        chat_id: chat_id.to_string(),
        sender_id,
        sender_display_name: None,
        text,
        message_id,
        thread_id,
        message_type: Some(chat_type.to_string()),
        channel_config: config.clone(),
    };
    let reply = dispatch_inbound_im_reply(pool, conversations, &inbound)
        .await
        .text;
    if reply.is_empty() {
        return;
    }
    if let Ok(tenant) = feishu_tenant_token(app_id, app_secret).await {
        let content = json!({ "text": reply }).to_string();
        if let Ok(resp) = http_client()
            .post("https://open.feishu.cn/open-apis/im/v1/messages?receive_id_type=chat_id")
            .bearer_auth(tenant)
            .json(&json!({
                "receive_id": chat_id,
                "msg_type": "text",
                "content": content,
            }))
            .send()
            .await
        {
            crate::http_client::drain_response_body(resp).await;
        }
    }
}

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

fn bot_v2_event_bus() -> &'static StdMutex<Option<Arc<HostEventBus>>> {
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
    let row = sqlx::query(
        "SELECT dispatched_turns_json FROM group_chat_messages_v2 WHERE id = ?",
    )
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

fn format_multiline_im_reply(blocks: &[ContentBlock], max_chars: usize) -> Option<String> {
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

const IM_REPLY_ROUTE_TTL: Duration = Duration::from_secs(60 * 60);

fn is_im_reply_route_expired(inserted_at: Instant, now: Instant) -> bool {
    now.saturating_duration_since(inserted_at) >= IM_REPLY_ROUTE_TTL
}

#[derive(Default)]
struct ImReplyRouteStore {
    routes: HashMap<String, (Instant, ImReplyRouteContext)>,
    conv_queues: HashMap<String, VecDeque<(Instant, ImReplyRouteContext)>>,
}

impl ImReplyRouteStore {
    fn prune_routes(&mut self, now: Instant) {
        self.routes
            .retain(|_, (inserted_at, _)| !is_im_reply_route_expired(*inserted_at, now));
    }

    fn prune_conv_queues(&mut self, now: Instant) {
        self.conv_queues.retain(|_, queue| {
            queue.retain(|(inserted_at, _)| !is_im_reply_route_expired(*inserted_at, now));
            !queue.is_empty()
        });
    }

    fn register(&mut self, key: impl Into<String>, route: ImReplyRouteContext, now: Instant) {
        self.prune_routes(now);
        let key = key.into();
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return;
        }
        self.routes.insert(trimmed.to_string(), (now, route));
    }

    fn get(&mut self, key: &str, now: Instant) -> Option<ImReplyRouteContext> {
        self.prune_routes(now);
        self.routes
            .get(key.trim())
            .map(|(_, route)| route.clone())
    }

    fn take(&mut self, key: &str, now: Instant) -> Option<ImReplyRouteContext> {
        self.prune_routes(now);
        self.routes.remove(key.trim()).map(|(_, route)| route)
    }

    fn enqueue_conv(&mut self, conversation_id: &str, route: ImReplyRouteContext, now: Instant) {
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

    fn cancel_conv(&mut self, conversation_id: &str, now: Instant) {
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

    fn take_for_turn(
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

fn im_reply_route_store() -> &'static StdMutex<ImReplyRouteStore> {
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

fn binding_str<'a>(config: &'a Value, keys: &[&str]) -> Option<&'a str> {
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

fn binding_id_set(config: &Value, keys: &[&str]) -> HashSet<String> {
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

fn merge_binding_and_channel_config(binding_config: &Value, channel_config: &Value) -> Value {
    let mut merged = binding_config.as_object().cloned().unwrap_or_default();
    if let Some(ch_obj) = channel_config.as_object() {
        for (k, v) in ch_obj {
            merged.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    Value::Object(merged)
}

fn score_im_binding_match(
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

fn configured_holding_notice(config: &Value) -> Option<String> {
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

fn truncate_preview(input: &str, max_chars: usize) -> String {
    let redacted = SecretScanner::redact_text(input.trim(), &[]);
    if redacted.chars().count() <= max_chars {
        redacted
    } else {
        let mut out: String = redacted.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn select_group_target_bots(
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

fn format_inbound_im_prompt(msg: &InboundImMessage, group: Option<&GroupSpaceV2Record>) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telegram_error_parsing_and_exponential_backoff() {
        assert!(parse_telegram_updates(false, &json!({ "ok": true, "result": [] })).is_none());
        assert!(
            parse_telegram_updates(true, &json!({ "ok": false, "description": "Unauthorized" }))
                .is_none()
        );
        assert!(parse_telegram_updates(true, &json!({ "ok": true })).is_none());
        assert!(parse_telegram_updates(true, &json!({ "result": [] })).is_none());
        let ok_payload = json!({ "ok": true, "result": [{ "update_id": 1 }] });
        let updates =
            parse_telegram_updates(true, &ok_payload).expect("valid ok=true result array");
        assert_eq!(updates.len(), 1);

        let mut backoff = TELEGRAM_ERROR_BACKOFF_INITIAL;
        assert_eq!(backoff, Duration::from_secs(2));
        backoff = next_telegram_error_backoff(backoff);
        assert_eq!(backoff, Duration::from_secs(4));
        backoff = next_telegram_error_backoff(backoff);
        assert_eq!(backoff, Duration::from_secs(8));
        backoff = next_telegram_error_backoff(backoff);
        assert_eq!(backoff, Duration::from_secs(16));
        backoff = next_telegram_error_backoff(backoff);
        assert_eq!(backoff, Duration::from_secs(32));
        backoff = next_telegram_error_backoff(backoff);
        assert_eq!(backoff, Duration::from_secs(60));
        backoff = next_telegram_error_backoff(backoff);
        assert_eq!(backoff, Duration::from_secs(60));
    }

    #[tokio::test]
    async fn running_channel_stop_cancels_and_terminates_blocked_websocket_task() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server_task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            let mut ws = tokio_tungstenite::accept_async(stream)
                .await
                .expect("accept ws");
            // Wait until the client disconnects / closes.
            while let Some(Ok(_)) = ws.next().await {}
        });

        let shutdown = Arc::new(AtomicBool::new(false));
        let cancel = CancellationToken::new();
        let cancel_clone = cancel.clone();
        let shutdown_clone = shutdown.clone();
        let (connected_tx, connected_rx) = tokio::sync::oneshot::channel::<()>();

        let handle = tokio::spawn(async move {
            let (stream, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
                .await
                .expect("connect ws");
            let _ = connected_tx.send(());
            let (mut write, mut read) = stream.split();
            while !cancel_clone.is_cancelled() && !shutdown_clone.load(Ordering::Relaxed) {
                let msg = tokio::select! {
                    _ = cancel_clone.cancelled() => {
                        let _ = write.close().await;
                        break;
                    }
                    msg = read.next() => msg,
                };
                if msg.is_none() {
                    break;
                }
            }
        });

        connected_rx.await.expect("client connected");
        let running = RunningChannel {
            signature: "sig-1".to_string(),
            shutdown: shutdown.clone(),
            cancel: cancel.clone(),
            handle: Some(handle),
        };
        tokio::time::timeout(Duration::from_secs(2), running.stop())
            .await
            .expect("stop must terminate blocked ws task promptly");
        assert!(shutdown.load(Ordering::Relaxed));
        assert!(cancel.is_cancelled());
        tokio::time::timeout(Duration::from_secs(2), server_task)
            .await
            .expect("server must observe client disconnect promptly")
            .expect("server task clean");
    }

    struct RecordingReactionAdapter {
        added: Arc<StdMutex<Vec<ImAckRequest>>>,
        removed: Arc<StdMutex<Vec<ImAckHandle>>>,
    }

    impl RecordingReactionAdapter {
        fn new() -> Self {
            Self {
                added: Arc::new(StdMutex::new(Vec::new())),
                removed: Arc::new(StdMutex::new(Vec::new())),
            }
        }
    }

    #[async_trait::async_trait]
    impl ImReactionAdapter for RecordingReactionAdapter {
        async fn add_ack_reaction(
            &self,
            req: &ImAckRequest,
            _creds: &chat_notify::ImChannelCredentials,
        ) -> Result<Option<ImAckHandle>, String> {
            self.added.lock().expect("lock").push(req.clone());
            Ok(req.message_id.as_ref().map(|mid| ImAckHandle {
                platform: req.platform,
                channel_id: req.channel_id.clone(),
                chat_id: req.chat_id.clone(),
                message_id: mid.clone(),
                reaction_id: Some("rx-mock-1".into()),
                emoji: req.emoji.clone(),
            }))
        }

        async fn remove_ack_reaction(
            &self,
            handle: &ImAckHandle,
            _creds: &chat_notify::ImChannelCredentials,
        ) -> Result<(), String> {
            self.removed.lock().expect("lock").push(handle.clone());
            Ok(())
        }
    }

    async fn bot_v2_test_pool() -> SqlitePool {
        use std::str::FromStr;

        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite opts")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("pool");
        ensure_bot_v2_schema(&pool).await.expect("bot_v2 schema");
        ensure_pulse_schema(&pool).await.expect("pulse schema");
        pool
    }

    #[tokio::test]
    async fn inbound_im_resolves_bot_and_group_connector_bindings_with_specificity() {
        use api_types::bot_v2::{GroupGovernanceMode, GroupMemberRole};
        use db::models::bot_v2::{
            GroupMembershipV2Db, NewBotRow, NewGroupSpaceV2Row, UpsertBotConnectorBindingRow,
            UpsertGroupMembershipV2Row,
        };

        let pool = bot_v2_test_pool().await;
        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-alpha".into(),
                slug: "alpha".into(),
                name: "Alpha Bot".into(),
                home_path: "/tmp/bots/alpha".into(),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create alpha");
        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-beta".into(),
                slug: "beta".into(),
                name: "Beta Bot".into(),
                home_path: "/tmp/bots/beta".into(),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create beta");
        GroupSpaceV2Db::insert(
            &pool,
            NewGroupSpaceV2Row {
                id: "grp-eng".into(),
                slug: "eng".into(),
                name: "Engineering".into(),
                home_path: "/tmp/groups/eng".into(),
                governance_mode: GroupGovernanceMode::SupervisorLed,
                tag_hue: None,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create group");
        GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: "gm-1".into(),
                group_id: "grp-eng".into(),
                bot_id: "bot-alpha".into(),
                role: GroupMemberRole::Supervisor,
            },
        )
        .await
        .expect("add alpha");
        GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: "gm-2".into(),
                group_id: "grp-eng".into(),
                bot_id: "bot-beta".into(),
                role: GroupMemberRole::Member,
            },
        )
        .await
        .expect("add beta");

        // Channel-level binding to bot-alpha
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-bot".into(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-alpha".into(),
                binding_id: "fs-dm".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: None,
                config_json: json!({ "platform": "feishu", "channelId": "ch-fs-main" }),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("bind bot");
        // More specific chatId binding to GroupSpace grp-eng on the same channel
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-grp".into(),
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-eng".into(),
                binding_id: "fs-group".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: None,
                config_json: json!({
                    "platform": "feishu",
                    "channelId": "ch-fs-main",
                    "chatId": "oc_eng_room"
                }),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("bind group");

        let dm_msg = InboundImMessage {
            platform: ImPlatform::Feishu,
            channel_id: "ch-fs-main".into(),
            chat_id: "oc_dm_1".into(),
            sender_id: "ou_owner".into(),
            sender_display_name: None,
            text: "hi".into(),
            message_id: Some("om_1".into()),
            thread_id: None,
            message_type: Some("p2p".into()),
            channel_config: json!({}),
        };
        let resolved_dm = resolve_im_connector_binding(&pool, &dm_msg)
            .await
            .expect("resolve dm");
        assert!(matches!(
            resolved_dm,
            ResolvedImTarget::Bot { ref bot, .. } if bot.id == "bot-alpha"
        ));

        let group_msg = InboundImMessage {
            chat_id: "oc_eng_room".into(),
            message_type: Some("group".into()),
            ..dm_msg.clone()
        };
        let resolved_group = resolve_im_connector_binding(&pool, &group_msg)
            .await
            .expect("resolve group");
        assert!(matches!(
            resolved_group,
            ResolvedImTarget::Group { ref group, ref roster, .. }
                if group.id == "grp-eng" && roster.len() == 2
        ));

        let other_platform = InboundImMessage {
            platform: ImPlatform::Slack,
            channel_id: "ch-other".into(),
            chat_id: "C999".into(),
            ..dm_msg
        };
        assert!(
            resolve_im_connector_binding(&pool, &other_platform)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn who_can_ask_enforces_all_four_modes_ack_reactions_and_needs_you_item() {
        use api_types::bot_v2::{WhoCanAskConfig, WhoCanAskPolicy};
        use db::models::bot_v2::{NewBotRow, UpsertBotConnectorBindingRow};

        let pool = bot_v2_test_pool().await;
        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-sec".into(),
                slug: "sec".into(),
                name: "Sec Bot".into(),
                home_path: "/tmp/bots/sec".into(),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create bot");

        let upsert_mode = |mode: WhoCanAskPolicy, allowlist: Vec<String>| {
            let pool = pool.clone();
            async move {
                BotConnectorBindingDb::upsert(
                    &pool,
                    UpsertBotConnectorBindingRow {
                        id: "bind-sec".into(),
                        owner_kind: ConnectorOwnerKind::Bot,
                        owner_id: "bot-sec".into(),
                        binding_id: "sl-sec".into(),
                        connector_kind: ConnectorBindingKind::ImChannel,
                        account_id: None,
                        config_json: json!({
                            "platform": "slack",
                            "channelId": "ch-sl-sec",
                            "ownerIds": ["U_OWNER"],
                            "ownerChatId": "D_OWNER"
                        }),
                        allowed_tools: Vec::new(),
                        inheritable_by_workers: false,
                        who_can_ask: Some(WhoCanAskConfig {
                            policy: mode,
                            allowlist,
                        }),
                        enabled: true,
                    },
                )
                .await
                .expect("upsert binding");
            }
        };

        let make_msg = |sender: &str, mid: &str, text: &str| InboundImMessage {
            platform: ImPlatform::Slack,
            channel_id: "ch-sl-sec".into(),
            chat_id: "C_SEC".into(),
            sender_id: sender.into(),
            sender_display_name: None,
            text: text.into(),
            message_id: Some(mid.into()),
            thread_id: Some(mid.into()),
            message_type: Some("channel".into()),
            channel_config: json!({}),
        };

        // 1. OwnerOnly: owner allowed (+ ack), non-owner denied (no ack)
        upsert_mode(WhoCanAskPolicy::OwnerOnly, vec![]).await;
        let adapter = RecordingReactionAdapter::new();
        let owner_res = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &make_msg("U_OWNER", "1700.1", "status?"),
        )
        .await;
        match &owner_res {
            InboundImRouteOutcome::DeliveredToBot {
                bot_id,
                thread_key,
                ack_handle,
                ..
            } => {
                assert_eq!(bot_id, "bot-sec");
                assert!(ack_handle.is_some());
                assert!(get_im_reply_route(thread_key).is_some());
            }
            other => panic!("expected DeliveredToBot, got {other:?}"),
        }
        assert_eq!(adapter.added.lock().expect("lock").len(), 1);
        assert_eq!(adapter.added.lock().expect("lock")[0].emoji, "👀");

        let denied = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &make_msg("U_OUTSIDER", "1700.2", "secret?"),
        )
        .await;
        assert!(matches!(denied, InboundImRouteOutcome::Denied { .. }));
        assert_eq!(adapter.added.lock().expect("lock").len(), 1);

        // 2. Allowlist: allowlisted user allowed (+ ack), outsider denied
        upsert_mode(WhoCanAskPolicy::Allowlist, vec!["U_FRIEND".into()]).await;
        let friend_res = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &make_msg("U_FRIEND", "1700.3", "help"),
        )
        .await;
        assert!(matches!(
            friend_res,
            InboundImRouteOutcome::DeliveredToBot { .. }
        ));
        assert_eq!(adapter.added.lock().expect("lock").len(), 2);

        let outsider_res = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &make_msg("U_OUTSIDER", "1700.4", "help"),
        )
        .await;
        assert!(matches!(outsider_res, InboundImRouteOutcome::Denied { .. }));
        assert_eq!(adapter.added.lock().expect("lock").len(), 2);

        // 3. AllowlistWithApproval: outsider blocked (no ack), creates BotItem(needs_you) + owner outbox
        upsert_mode(
            WhoCanAskPolicy::AllowlistWithApproval,
            vec!["U_FRIEND".into()],
        )
        .await;
        let approval_res = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &make_msg("U_EXTERNAL", "1700.5", "Can we rotate prod keys?"),
        )
        .await;
        let item_id = match approval_res {
            InboundImRouteOutcome::ApprovalRequired {
                bot_id,
                item_id,
                holding_notice,
                ..
            } => {
                assert_eq!(bot_id, "bot-sec");
                assert!(holding_notice.is_some());
                item_id
            }
            other => panic!("expected ApprovalRequired, got {other:?}"),
        };
        assert_eq!(adapter.added.lock().expect("lock").len(), 2);

        let item = SqliteBotItemService::new(pool.clone())
            .get_item(&item_id)
            .await
            .expect("needs_you item exists");
        assert_eq!(item.status, BotItemStatus::NeedsYou);
        assert_eq!(item.source_kind, BotItemSourceKind::Im);
        let payload = item.needs_you_payload.expect("needs_you payload");
        assert_eq!(payload["senderId"], "U_EXTERNAL");
        assert_eq!(payload["channelId"], "ch-sl-sec");

        let outbox_rows = SqlitePulseStore::new(pool.clone())
            .claim_due_outbox(&Utc::now().to_rfc3339(), 10)
            .await
            .expect("claim outbox");
        assert_eq!(outbox_rows.len(), 1);
        assert_eq!(outbox_rows[0].target_kind, "user_interaction_mirror");
        assert_eq!(outbox_rows[0].payload["destination"], "im:slack:D_OWNER");

        // 4. Open: any sender allowed (+ ack)
        upsert_mode(WhoCanAskPolicy::Open, vec![]).await;
        let open_res = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &make_msg("U_ANYONE", "1700.6", "hello world"),
        )
        .await;
        assert!(matches!(
            open_res,
            InboundImRouteOutcome::DeliveredToBot { .. }
        ));
        assert_eq!(adapter.added.lock().expect("lock").len(), 3);
    }

    #[tokio::test]
    async fn inbound_im_group_space_routes_markdown_mentions_broadcast_and_governance_fallback() {
        use api_types::bot_v2::{GroupMemberRole, WhoCanAskConfig, WhoCanAskPolicy};
        use db::models::bot_v2::{
            GroupMembershipV2Db, NewBotRow, NewGroupSpaceV2Row, UpsertBotConnectorBindingRow,
            UpsertGroupMembershipV2Row,
        };

        let pool = bot_v2_test_pool().await;
        for (id, slug, name) in [
            ("bot-sup", "lead", "Lead Bot"),
            ("bot-code", "coder", "Coder Bot"),
            ("bot-qa", "qa", "QA Bot"),
        ] {
            BotDb::insert(
                &pool,
                NewBotRow {
                    id: id.into(),
                    slug: slug.into(),
                    name: name.into(),
                    home_path: format!("/tmp/bots/{slug}"),
                    default_agent_id: None,
                    default_model: None,
                    avatar_json: None,
                    is_supervisor: false,
                    status: BotStatus::Active,
                },
            )
            .await
            .expect("create bot");
        }
        GroupSpaceV2Db::insert(
            &pool,
            NewGroupSpaceV2Row {
                id: "grp-squad".into(),
                slug: "squad".into(),
                name: "Release Squad".into(),
                home_path: "/tmp/groups/squad".into(),
                governance_mode: GroupGovernanceMode::SupervisorLed,
                tag_hue: None,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create group");
        for (mid, bot_id, role) in [
            ("gm-sup", "bot-sup", GroupMemberRole::Supervisor),
            ("gm-code", "bot-code", GroupMemberRole::Member),
            ("gm-qa", "bot-qa", GroupMemberRole::Member),
        ] {
            GroupMembershipV2Db::upsert(
                &pool,
                UpsertGroupMembershipV2Row {
                    id: mid.into(),
                    group_id: "grp-squad".into(),
                    bot_id: bot_id.into(),
                    role,
                },
            )
            .await
            .expect("upsert member");
        }
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-squad".into(),
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-squad".into(),
                binding_id: "feishu-squad".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: None,
                config_json: json!({
                    "platform": "feishu",
                    "channelId": "ch-squad",
                    "chatId": "oc_squad"
                }),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: Some(WhoCanAskConfig {
                    policy: WhoCanAskPolicy::Open,
                    allowlist: vec![],
                }),
                enabled: true,
            },
        )
        .await
        .expect("bind squad");

        let make_msg = |mid: &str, text: &str| InboundImMessage {
            platform: ImPlatform::Feishu,
            channel_id: "ch-squad".into(),
            chat_id: "oc_squad".into(),
            sender_id: "ou_user".into(),
            sender_display_name: None,
            text: text.into(),
            message_id: Some(mid.into()),
            thread_id: None,
            message_type: Some("group".into()),
            channel_config: json!({}),
        };

        // Explicit Markdown @mention routes only to mentioned bot (ignoring code spans!)
        let adapter = RecordingReactionAdapter::new();
        let explicit = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &make_msg("om_1", "Hey @coder please fix this (do not ping `@qa`)"),
        )
        .await;
        match explicit {
            InboundImRouteOutcome::DeliveredToGroup {
                target_bot_ids,
                mailbox_item_ids,
                ..
            } => {
                assert_eq!(target_bot_ids, vec!["bot-code".to_string()]);
                assert_eq!(mailbox_item_ids.len(), 1);
            }
            other => panic!("expected DeliveredToGroup, got {other:?}"),
        }

        // Broadcast @all routes to all 3 active bots ordered by governance role priority
        let broadcast = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &make_msg("om_2", "@all standup time"),
        )
        .await;
        match broadcast {
            InboundImRouteOutcome::DeliveredToGroup { target_bot_ids, .. } => {
                assert_eq!(target_bot_ids, vec!["bot-sup", "bot-code", "bot-qa"]);
            }
            other => panic!("expected broadcast DeliveredToGroup, got {other:?}"),
        }

        // Unmentioned message in SupervisorLed group routes to Supervisor
        let fallback = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &make_msg("om_3", "What is the release status?"),
        )
        .await;
        match fallback {
            InboundImRouteOutcome::DeliveredToGroup { target_bot_ids, .. } => {
                assert_eq!(target_bot_ids, vec!["bot-sup".to_string()]);
            }
            other => panic!("expected fallback DeliveredToGroup, got {other:?}"),
        }
    }

    #[test]
    fn extract_im_assistant_reply_preserves_multiline_markdown_and_never_echoes_user_or_tool_only_turns()
     {
        let make_row = |row_id: &str, turn_id: &str, role: &str, blocks: Value| -> TimelineRow {
            serde_json::from_value(json!({
                "row_id": row_id,
                "revision": 1,
                "row": {
                    "kind": "message_turn",
                    "phase": "complete",
                    "turn": {
                        "id": turn_id,
                        "role": role,
                        "blocks": blocks,
                        "timestamp": "2026-01-01T00:00:00Z"
                    }
                }
            }))
            .expect("valid TimelineRow")
        };

        let target_turn_id = Uuid::new_v4();
        let older_turn_id = Uuid::new_v4();

        // 1. Multiline Markdown reply from matching Assistant turn is preserved verbatim (newlines intact)
        let multiline_md = "## Release Summary\r\n- Item A\r\n- Item B\n\n```rust\nfn ok() {}\n```";
        let rows = vec![
            make_row(
                &format!("assistant:{target_turn_id}"),
                &target_turn_id.to_string(),
                "assistant",
                json!([
                    { "type": "text", "text": multiline_md },
                    { "type": "text", "text": "Next steps:\n1. Ship it" }
                ]),
            ),
            make_row(
                "user:1",
                "u1",
                "user",
                json!([{ "type": "text", "text": "Please summarize the release" }]),
            ),
        ];
        let extracted = extract_assistant_reply_from_timeline_rows(&rows, Some(target_turn_id), 4000)
            .expect("assistant reply should be extracted");
        assert!(extracted.contains("## Release Summary\n- Item A\n- Item B"));
        assert!(extracted.contains("```rust\nfn ok() {}\n```\nNext steps:\n1. Ship it"));

        // 2. Tool-only Assistant turn returns None (NEVER echoes user input or replays older turn)
        let tool_only_rows = vec![
            make_row(
                &format!("assistant:{target_turn_id}"),
                &target_turn_id.to_string(),
                "assistant",
                json!([
                    { "type": "thinking", "text": "calling tool..." }
                ]),
            ),
            make_row(
                "user:2",
                "u2",
                "user",
                json!([{ "type": "text", "text": "Do NOT echo this user prompt" }]),
            ),
            make_row(
                &format!("assistant:{older_turn_id}"),
                &older_turn_id.to_string(),
                "assistant",
                json!([{ "type": "text", "text": "Old stale assistant message" }]),
            ),
        ];
        assert_eq!(
            extract_assistant_reply_from_timeline_rows(&tool_only_rows, Some(target_turn_id), 4000),
            None
        );

        // 3. When newest row is a User turn (assistant produced no row yet), returns None (never echoes user)
        let user_latest_rows = vec![
            make_row(
                "user:3",
                "u3",
                "user",
                json!([{ "type": "text", "text": "User message only" }]),
            ),
            make_row(
                &format!("assistant:{older_turn_id}"),
                &older_turn_id.to_string(),
                "assistant",
                json!([{ "type": "text", "text": "Earlier assistant reply" }]),
            ),
        ];
        assert_eq!(
            extract_assistant_reply_from_timeline_rows(&user_latest_rows, None, 4000),
            None
        );
        assert_eq!(
            extract_assistant_reply_from_timeline_rows(&user_latest_rows, Some(target_turn_id), 4000),
            None
        );
    }

    #[tokio::test]
    async fn group_im_inbound_emits_group_space_changed_and_backfills_dispatched_turns() {
        use api_types::bot_v2::{GroupMemberRole, WhoCanAskConfig, WhoCanAskPolicy};
        use db::models::bot_v2::{
            GroupMembershipV2Db, NewBotRow, NewGroupSpaceV2Row, UpsertBotConnectorBindingRow,
            UpsertGroupMembershipV2Row,
        };

        let pool = bot_v2_test_pool().await;
        let bus = Arc::new(HostEventBus::new());
        let mut rx = bus.subscribe();
        register_bot_v2_event_bus(bus);

        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-im-grp-1".into(),
                slug: "ops".into(),
                name: "Ops Bot".into(),
                home_path: "/tmp/bots/ops".into(),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create bot");
        GroupSpaceV2Db::insert(
            &pool,
            NewGroupSpaceV2Row {
                id: "grp-im-live".into(),
                slug: "im-live".into(),
                name: "IM Live Group".into(),
                home_path: "/tmp/groups/im-live".into(),
                governance_mode: GroupGovernanceMode::SupervisorLed,
                tag_hue: None,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create group");
        GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: "gm-im-live".into(),
                group_id: "grp-im-live".into(),
                bot_id: "bot-im-grp-1".into(),
                role: GroupMemberRole::Supervisor,
            },
        )
        .await
        .expect("upsert member");
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-im-live".into(),
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-im-live".into(),
                binding_id: "feishu-live".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: None,
                config_json: json!({
                    "platform": "feishu",
                    "channelId": "ch-im-live",
                    "chatId": "oc_im_live"
                }),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: Some(WhoCanAskConfig {
                    policy: WhoCanAskPolicy::Open,
                    allowlist: vec![],
                }),
                enabled: true,
            },
        )
        .await
        .expect("bind group");

        let adapter = RecordingReactionAdapter::new();
        let outcome = route_inbound_im_message_with_deps(
            &pool,
            None,
            Some(&adapter),
            &InboundImMessage {
                platform: ImPlatform::Feishu,
                channel_id: "ch-im-live".into(),
                chat_id: "oc_im_live".into(),
                sender_id: "ou_tester".into(),
                sender_display_name: Some("Alice".into()),
                text: "Check prod health".into(),
                message_id: Some("om_live_1".into()),
                thread_id: None,
                message_type: Some("group".into()),
                channel_config: json!({}),
            },
        )
        .await;

        let mailbox_item_id = match outcome {
            InboundImRouteOutcome::DeliveredToGroup {
                mailbox_item_ids, ..
            } => mailbox_item_ids.into_iter().next().expect("mailbox item"),
            other => panic!("expected DeliveredToGroup, got {other:?}"),
        };

        // 1. Verify GroupSpaceChanged was broadcast live on the HostEventBus
        let mut saw_group_changed = false;
        while let Ok(evt) = rx.try_recv() {
            if evt.channel == BOT_V2_HOST_EVENT
                && evt.payload.get("kind").and_then(Value::as_str) == Some("group_space_changed")
                && evt.payload.get("groupId").and_then(Value::as_str) == Some("grp-im-live")
            {
                saw_group_changed = true;
                break;
            }
        }
        assert!(
            saw_group_changed,
            "expected BotHostEvent::GroupSpaceChanged to be emitted on inbound Group IM message"
        );

        // 2. Verify route carries group_message_id and backfill updates dispatched_turns_json
        let route = take_im_reply_route(&mailbox_item_id).expect("route registered");
        let group_msg_id = route
            .group_message_id
            .clone()
            .expect("group_message_id attached to route");
        let updated = backfill_group_message_dispatched_turn(
            &pool,
            &group_msg_id,
            GroupChatDispatchedTurn {
                bot_id: "bot-im-grp-1".into(),
                conversation_id: "conv-grp-1".into(),
                turn_id: "turn-grp-1".into(),
            },
        )
        .await
        .expect("backfill dispatched turn");
        assert!(updated);

        let messages = GroupChatMessageV2Db::list_by_group(&pool, "grp-im-live", Some(10))
            .await
            .expect("list group messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, group_msg_id);
        assert_eq!(messages[0].dispatched_turns.len(), 1);
        assert_eq!(messages[0].dispatched_turns[0].bot_id, "bot-im-grp-1");
        assert_eq!(messages[0].dispatched_turns[0].conversation_id, "conv-grp-1");
        assert_eq!(messages[0].dispatched_turns[0].turn_id, "turn-grp-1");
    }

    #[tokio::test]
    async fn weixin_bot_v2_channel_defaults_to_ilink_transport_and_base_url() {
        use db::models::bot_v2::{NewBotRow, UpsertBotConnectorBindingRow};

        let pool = bot_v2_test_pool().await;
        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-wx-1".into(),
                slug: "wx-bot".into(),
                name: "Weixin Bot".into(),
                home_path: "/tmp/bots/wx-bot".into(),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create bot");

        // Binding omits `mode` and `base_url` — must default to `ilink` + DEFAULT_WEIXIN_ILINK_BASE_URL
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-wx-ilink".into(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-wx-1".into(),
                binding_id: "wx-default".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: None,
                config_json: json!({
                    "platform": "weixin",
                    "channelId": "ch-wx-default-test",
                    "botToken": "ilink-token-xyz"
                }),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert weixin binding");

        let targets = inbound_targets(&pool).await.expect("load inbound targets");
        let wx_target = targets
            .iter()
            .find(|t| t.channel_id == "ch-wx-default-test")
            .expect("Weixin Bot V2 binding without explicit mode must default to ilink target");
        assert_eq!(wx_target.kind, "weixin");
        assert_eq!(wx_target.token, "ilink-token-xyz");
        assert_eq!(config_str(&wx_target.config, "mode"), "ilink");
        assert_eq!(
            config_str(&wx_target.config, "base_url"),
            DEFAULT_WEIXIN_ILINK_BASE_URL
        );

        // Explicit `wecom` passive mode should NOT enroll into ilink polling and should report `webhook` state
        let mut passive_targets = Vec::new();
        let mut seen = HashSet::new();
        push_inbound_target_for_channel(
            &mut passive_targets,
            &mut seen,
            "ch-wx-wecom-passive".into(),
            "weixin",
            "tok".into(),
            json!({ "mode": "wecom" }),
        );
        assert!(passive_targets.is_empty());
        assert_eq!(
            connection_states()
                .lock()
                .expect("lock connection states")
                .get("ch-wx-wecom-passive")
                .map(String::as_str),
            Some("webhook")
        );
    }

    #[tokio::test]
    async fn needs_you_im_approve_and_deny_callbacks_wake_pulse_outbox_immediately() {
        use db::models::bot_v2::{NewBotRow, UpsertBotConnectorBindingRow};

        let pool = bot_v2_test_pool().await;
        ensure_pulse_schema(&pool).await.expect("pulse schema");

        BotDb::insert(
            &pool,
            NewBotRow {
                id: "bot-ny-wake".into(),
                slug: "ny-wake-bot".into(),
                name: "NY Wake Bot".into(),
                home_path: "/tmp/bots/ny-wake-bot".into(),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create bot");

        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-ny-wake".into(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-ny-wake".into(),
                binding_id: "tg-ny".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: None,
                config_json: json!({
                    "platform": "telegram",
                    "channelId": "ch-tg-ny",
                    "ownerId": "owner-99"
                }),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert owner binding");

        let item_service = SqliteBotItemService::new(pool.clone());
        let approve_item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-ny-wake".into(),
                group_id: None,
                parent_item_id: None,
                title: "Approve external ask".into(),
                summary: "Guest asked for status".into(),
                status: BotItemStatus::NeedsYou,
                priority: BotItemPriority::High,
                source_kind: BotItemSourceKind::Im,
                source_ref: Some("ch-tg-ny".into()),
                needs_you_reason: Some("WhoCanAsk owner approval required".into()),
                needs_you_payload: Some(json!({
                    "kind": "im_who_can_ask_approval",
                    "platform": "telegram",
                    "chatId": "chat-guest",
                    "senderId": "guest-1",
                    "originalText": "Please summarize today's release"
                })),
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create approve item");

        let approve_cb = InboundImMessage {
            platform: ImPlatform::Telegram,
            channel_id: "ch-tg-ny".into(),
            chat_id: "chat-owner".into(),
            sender_id: "owner-99".into(),
            sender_display_name: Some("Owner".into()),
            text: format!("cb:ny:approve:{}", approve_item.id),
            message_id: Some("m-approve".into()),
            thread_id: None,
            message_type: Some("private".into()),
            channel_config: json!({}),
        };

        // Arm listener BEFORE resolving so any synchronous notify_one() is captured immediately.
        let approve_woken = pulse_outbox_wake().notified();
        tokio::pin!(approve_woken);
        approve_woken.as_mut().enable();

        let approve_reply =
            handle_needs_you_callback_with_wake(&pool, &approve_cb, &approve_cb.text).await;
        assert!(
            approve_reply.text.starts_with("Approved "),
            "expected Approved reply, got {:?}",
            approve_reply.text
        );
        tokio::time::timeout(Duration::from_millis(250), approve_woken)
            .await
            .expect("cb:ny:approve must immediately wake pulse_outbox_wake()");

        // Verify the approved mailbox item was enqueued for immediate pickup.
        let store = SqlitePulseStore::new(pool.clone());
        let claimed = store
            .claim_next_bot_turn("bot-ny-wake", &Utc::now().to_rfc3339())
            .await
            .expect("claim bot turn");
        assert!(
            claimed.is_some(),
            "approved im_who_can_ask_approval item must be queued in pulse_bot_mailbox"
        );

        // Also verify cb:ny:deny triggers instant wake.
        let deny_item = item_service
            .create_item(CreateBotItemRequest {
                bot_id: "bot-ny-wake".into(),
                group_id: None,
                parent_item_id: None,
                title: "Deny external ask".into(),
                summary: "Guest asked for secrets".into(),
                status: BotItemStatus::NeedsYou,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::Im,
                source_ref: Some("ch-tg-ny".into()),
                needs_you_reason: Some("WhoCanAsk owner approval required".into()),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create deny item");

        let deny_cb = InboundImMessage {
            text: format!("cb:ny:deny:{}", deny_item.id),
            message_id: Some("m-deny".into()),
            ..approve_cb
        };
        let deny_woken = pulse_outbox_wake().notified();
        tokio::pin!(deny_woken);
        deny_woken.as_mut().enable();

        let deny_reply = handle_needs_you_callback_with_wake(&pool, &deny_cb, &deny_cb.text).await;
        assert!(
            deny_reply.text.starts_with("Denied "),
            "expected Denied reply, got {:?}",
            deny_reply.text
        );
        tokio::time::timeout(Duration::from_millis(250), deny_woken)
            .await
            .expect("cb:ny:deny must immediately wake pulse_outbox_wake()");
    }

    fn make_test_reply_route(tag: &str) -> ImReplyRouteContext {
        ImReplyRouteContext {
            platform: ImPlatform::Telegram,
            channel_id: format!("ch-{tag}"),
            chat_id: format!("chat-{tag}"),
            reply_to_message_id: Some(format!("msg-{tag}")),
            thread_id: Some(format!("thread-{tag}")),
            message_type: Some("private".to_string()),
            account_id: Some(format!("acct-{tag}")),
            binding_id: Some(format!("bind-{tag}")),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: format!("bot-{tag}"),
            group_message_id: None,
            ack_handle: None,
        }
    }

    #[test]
    fn im_conv_reply_queue_resolves_two_queued_turns_in_strict_fifo_order() {
        let conv_id = Uuid::new_v4();
        let conv_str = conv_id.to_string();
        let real_turn_1 = Uuid::new_v4();
        let real_turn_2 = Uuid::new_v4();

        enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("first"));
        enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("second"));

        let r1 = take_im_reply_route_for_turn(conv_id, real_turn_1)
            .expect("first queued turn must resolve first route");
        assert_eq!(r1.chat_id, "chat-first");
        assert_eq!(r1.reply_to_message_id.as_deref(), Some("msg-first"));

        let r2 = take_im_reply_route_for_turn(conv_id, real_turn_2)
            .expect("second queued turn must resolve second route");
        assert_eq!(r2.chat_id, "chat-second");
        assert_eq!(r2.reply_to_message_id.as_deref(), Some("msg-second"));

        assert!(
            take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).is_none(),
            "queue must be empty after draining all enqueued routes"
        );
    }

    #[test]
    fn cancel_im_conv_reply_route_pops_failed_dispatch_without_disturbing_earlier_routes() {
        let conv_id = Uuid::new_v4();
        let conv_str = conv_id.to_string();

        enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("keep-1"));
        enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("keep-2"));
        enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("failed-dispatch"));

        cancel_im_conv_reply_route(&conv_str);

        let r1 = take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).expect("keep-1 route");
        assert_eq!(r1.chat_id, "chat-keep-1");
        let r2 = take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).expect("keep-2 route");
        assert_eq!(r2.chat_id, "chat-keep-2");
        assert!(
            take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).is_none(),
            "cancelled route must not remain in FIFO queue"
        );

        // Cancelling an empty/unknown conversation is a safe no-op.
        cancel_im_conv_reply_route(&conv_str);
    }

    #[test]
    fn im_reply_route_store_prunes_expired_routes_and_queues() {
        let mut store = ImReplyRouteStore::default();
        let t0 = Instant::now();
        let t_fresh = t0 + Duration::from_secs(60);
        let t_expired = t0 + IM_REPLY_ROUTE_TTL + Duration::from_secs(1);

        let conv_expired = Uuid::new_v4();
        let conv_mixed = Uuid::new_v4();

        store.register("thread:stale", make_test_reply_route("stale-thread"), t0);
        store.register("thread:fresh", make_test_reply_route("fresh-thread"), t_fresh);
        store.enqueue_conv(
            &conv_expired.to_string(),
            make_test_reply_route("expired-q"),
            t0,
        );
        store.enqueue_conv(
            &conv_mixed.to_string(),
            make_test_reply_route("mixed-old"),
            t0,
        );
        store.enqueue_conv(
            &conv_mixed.to_string(),
            make_test_reply_route("mixed-new"),
            t_fresh,
        );

        // At `t_expired`, `t0` entries have exceeded TTL while `t_fresh` entries are still live.
        assert!(store.get("thread:stale", t_expired).is_none());
        assert_eq!(
            store
                .get("thread:fresh", t_expired)
                .expect("fresh thread route stays live")
                .chat_id,
            "chat-fresh-thread"
        );
        assert!(
            !store.routes.contains_key("thread:stale"),
            "expired route entry must be evicted from map"
        );

        assert!(
            store
                .take_for_turn(conv_expired, Uuid::new_v4(), t_expired)
                .is_none()
        );
        assert!(
            !store.conv_queues.contains_key(&conv_expired.to_string()),
            "expired conversation queue key must be evicted"
        );

        let mixed = store
            .take_for_turn(conv_mixed, Uuid::new_v4(), t_expired)
            .expect("fresh entry in mixed queue must survive pruning of older entry");
        assert_eq!(mixed.chat_id, "chat-mixed-new");
        assert!(
            !store.conv_queues.contains_key(&conv_mixed.to_string()),
            "emptied conversation queue key must be removed"
        );
    }

    #[test]
    fn turn_exact_route_takes_precedence_over_conv_queue_and_legacy_conv_fallback() {
        let conv_id = Uuid::new_v4();
        let conv_str = conv_id.to_string();
        let exact_turn_id = Uuid::new_v4();
        let queued_turn_id = Uuid::new_v4();
        let legacy_turn_id = Uuid::new_v4();

        register_im_reply_route(
            format!("conv:{conv_id}"),
            make_test_reply_route("legacy-conv"),
        );
        enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("fifo-queued"));
        register_im_reply_route(
            format!("turn:{exact_turn_id}"),
            make_test_reply_route("exact-turn"),
        );

        // 1. Exact `turn:{turn_id}` wins first without consuming the FIFO queue.
        let r_exact = take_im_reply_route_for_turn(conv_id, exact_turn_id)
            .expect("exact turn route must resolve first");
        assert_eq!(r_exact.chat_id, "chat-exact-turn");

        // 2. Next turn resolves from the per-conversation FIFO queue.
        let r_queued = take_im_reply_route_for_turn(conv_id, queued_turn_id)
            .expect("FIFO queued route must resolve second");
        assert_eq!(r_queued.chat_id, "chat-fifo-queued");

        // 3. Once the FIFO queue is empty, legacy `conv:{conv_id}` fallback resolves.
        let r_legacy = take_im_reply_route_for_turn(conv_id, legacy_turn_id)
            .expect("legacy conv fallback must resolve third");
        assert_eq!(r_legacy.chat_id, "chat-legacy-conv");

        assert!(take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).is_none());
    }

    #[test]
    fn im_ws_reconnect_backoff_grows_exponentially_with_jitter_and_caps_at_60s() {
        let d0 = im_ws_reconnect_backoff(0, 0);
        let d1 = im_ws_reconnect_backoff(1, 0);
        let d2 = im_ws_reconnect_backoff(2, 0);
        let d3 = im_ws_reconnect_backoff(3, 0);
        let d4 = im_ws_reconnect_backoff(4, 0);
        let d5 = im_ws_reconnect_backoff(5, 0);
        let d9 = im_ws_reconnect_backoff(9, 999_999);
        assert_eq!(d0, Duration::from_secs(2));
        assert_eq!(d1, Duration::from_secs(4));
        assert_eq!(d2, Duration::from_secs(8));
        assert_eq!(d3, Duration::from_secs(16));
        assert_eq!(d4, Duration::from_secs(32));
        assert_eq!(d5, Duration::from_secs(60));
        assert_eq!(d9, Duration::from_secs(60));

        let with_jitter = im_ws_reconnect_backoff(1, 350);
        assert!(with_jitter > Duration::from_secs(4));
        assert!(with_jitter < Duration::from_secs(5));
    }

    #[test]
    fn im_ws_liveness_detects_missing_pong_and_idle_timeout() {
        let t0 = Instant::now();
        assert!(!im_ws_liveness_expired(
            t0,
            None,
            t0 + Duration::from_secs(25),
            IM_WS_IDLE_TIMEOUT,
            IM_WS_PONG_TIMEOUT,
        ));
        // Pending ping unanswered past pong_timeout -> expired
        let ping_at = t0 + Duration::from_secs(30);
        assert!(!im_ws_liveness_expired(
            t0,
            Some(ping_at),
            ping_at + Duration::from_secs(10),
            IM_WS_IDLE_TIMEOUT,
            IM_WS_PONG_TIMEOUT,
        ));
        assert!(im_ws_liveness_expired(
            t0,
            Some(ping_at),
            ping_at + Duration::from_secs(30),
            IM_WS_IDLE_TIMEOUT,
            IM_WS_PONG_TIMEOUT,
        ));
        // Idle past idle_timeout without ping -> expired
        assert!(im_ws_liveness_expired(
            t0,
            None,
            t0 + Duration::from_secs(60),
            IM_WS_IDLE_TIMEOUT,
            IM_WS_PONG_TIMEOUT,
        ));
    }

    #[test]
    fn chat_inbound_static_maps_enforce_bounded_caps() {
        for idx in 0..(MAX_IM_BRIDGE_ENTRIES + 16) {
            set_session_bridge_entry("ch-cap", &format!("u-{idx}"), format!("conv-{idx}"));
            set_folder_bridge_entry("ch-cap", &format!("u-{idx}"), Uuid::new_v4());
            set_agent_bridge_entry("ch-cap", &format!("u-{idx}"), "claude".to_string());
        }
        assert!(session_bridge().lock().expect("lock").len() <= MAX_IM_BRIDGE_ENTRIES);
        assert!(folder_bridge().lock().expect("lock").len() <= MAX_IM_BRIDGE_ENTRIES);
        assert!(agent_bridge().lock().expect("lock").len() <= MAX_IM_BRIDGE_ENTRIES);

        for idx in 0..(MAX_IM_CHANNEL_STATE_ENTRIES + 16) {
            set_connection_state(&format!("cap-chan-{idx}"), "connected");
            disconnect_chat_channel(&format!("cap-paused-{idx}"));
        }
        assert!(
            connection_states().lock().expect("lock").len() <= MAX_IM_CHANNEL_STATE_ENTRIES
        );
        assert!(paused_channels().lock().expect("lock").len() <= MAX_IM_CHANNEL_STATE_ENTRIES);
        prune_removed_channel_state("ch-cap");
    }
}

