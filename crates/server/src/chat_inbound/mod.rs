//! Host-owned IM inbound loops. Desktop and `vibex-server` start the same runtime.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, Mutex as StdMutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use agents::{ContentBlock, ConversationTimelineRow, TimelineRow, TurnRole};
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

#[path = "../chat_inbound_commands.rs"]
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

const RECONCILE_SECS: u64 = 30;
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
    reconcile_notify().notify_one();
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
    reconcile_notify().notify_one();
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
    reconcile_notify().notify_one();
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
    let read_pool = conversations.deployment.db().reader().as_pool().clone();
    tokio::spawn(async move {
        let mut running: HashMap<String, RunningChannel> = HashMap::new();
        let mut last_daily_report = String::new();
        let mut store_cache = CachedChannelStore::default();
        loop {
            let store = load_store_cached(&mut store_cache).await;
            if let Ok(targets) = inbound_targets_with_store(&read_pool, store.as_ref()).await {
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
            if let Some(store) = store {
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
                            let summary = today_conversations(&read_pool).await;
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
            let use_ilink =
                mode.is_empty() || mode == "ilink" || !config_str(&config, "base_url").is_empty();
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

#[allow(dead_code)]
async fn inbound_targets(read_pool: &SqlitePool) -> Result<Vec<InboundTarget>, String> {
    let store = load_store().await.ok();
    inbound_targets_with_store(read_pool, store.as_ref()).await
}

async fn inbound_targets_with_store(
    read_pool: &SqlitePool,
    store: Option<&ChatChannelStore>,
) -> Result<Vec<InboundTarget>, String> {
    let mut targets = Vec::new();
    let mut seen_ids = HashSet::new();

    if let Some(store) = store {
        let ids = store
            .channels
            .iter()
            .map(|channel| channel.id.clone())
            .collect::<Vec<_>>();
        let tokens = if ids.is_empty() {
            HashMap::new()
        } else {
            load_channel_tokens(&ids).await
        };
        for channel in store.channels.iter().filter(|channel| channel.enabled) {
            let token = tokens
                .get(&channel.id)
                .cloned()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| config_token(&channel.config));
            let _ = &channel.webhook_url;
            push_inbound_target_for_channel(
                &mut targets,
                &mut seen_ids,
                channel.id.clone(),
                channel.kind.as_str(),
                token,
                channel.config.clone(),
            );
        }
    }

    if let Ok(bindings) =
        BotConnectorBindingDb::list_enabled_by_kind(read_pool, ConnectorBindingKind::ImChannel)
            .await
    {
        let vault = if bindings.is_empty() {
            None
        } else {
            chat_notify::default_im_credential_vault().await
        };
        for binding in bindings {
            let mut config = binding.config_json.clone();
            let mut kind = binding_str(&config, &["platform", "provider", "kind", "channelKind"])
                .map(normalize_im_channel_kind)
                .unwrap_or_default();
            if kind.is_empty()
                && let Some(account_id) = binding.account_id.as_deref()
                && let Ok(Some(account)) =
                    db::models::bot_v2::ConnectorAccountDb::get_by_id(read_pool, account_id).await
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
                read_pool,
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

#[derive(Default)]
struct CachedChannelStore {
    stamp: Option<(Option<SystemTime>, u64)>,
    store: Option<ChatChannelStore>,
}

async fn load_store_cached(cache: &mut CachedChannelStore) -> Option<ChatChannelStore> {
    let path = utils::assets::settings_path();
    let stamp = match tokio::fs::metadata(&path).await {
        Ok(meta) => Some((meta.modified().ok(), meta.len())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return load_store().await.ok(),
    };
    if cache.store.is_some() && cache.stamp == stamp {
        return cache.store.clone();
    }
    let loaded = if stamp.is_none() {
        Some(ChatChannelStore::default())
    } else {
        load_store().await.ok()
    };
    cache.stamp = stamp;
    cache.store = loaded.clone();
    loaded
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

mod receivers;
mod routing;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
use receivers::*;
#[allow(unused_imports)]
use routing::*;
#[allow(unused_imports)]
pub use routing::{
    ImReplyRouteContext, InboundImMessage, InboundImRouteOutcome, ResolvedImTarget,
    cancel_im_conv_reply_route, enqueue_im_conv_reply_route, get_im_reply_route,
    register_im_reply_route, resolve_im_connector_binding, route_inbound_im_message,
    route_inbound_im_message_with_deps, take_im_reply_route, take_im_reply_route_for_turn,
};
#[allow(unused_imports)]
pub(crate) use routing::{
    backfill_group_message_dispatched_turn, emit_bot_v2_group_space_changed,
    extract_assistant_reply_from_timeline_rows, extract_im_assistant_reply_for_turn,
    is_im_binding_owner, normalize_sender_base, register_bot_v2_event_bus,
};
