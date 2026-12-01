//! Host-owned IM inbound loops. Desktop and `vibex-server` start the same runtime.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex as StdMutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use api_types::{
    bot_v2::{
        BotItemPriority, BotItemSourceKind, BotItemStatus, BotRecord, BotStatus,
        ConnectorBindingKind, ConnectorOwnerKind, CreateBotItemRequest, GroupGovernanceMode,
        GroupSpaceV2Record,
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
    bot_v2::{BotConnectorBindingDb, BotDb, GroupSpaceV2Db, ensure_bot_v2_schema},
    pulse::{PulseBotMailboxItem, SqlitePulseStore, ensure_pulse_schema},
};
use futures::{SinkExt, StreamExt};
use prost::Message as ProstMessage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use services::{
    services::chat_delivery::{feishu_tenant_token, http_client, load_channel_tokens},
    vault::CredentialVault,
};
use sqlx::SqlitePool;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite;
use tokio_util::sync::CancellationToken;
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;

use crate::chat_notify::{
    self, HttpImReactionAdapter, ImAckHandle, ImAckRequest, ImPlatform, ImReactionAdapter,
    NeedsYouImNotification,
};

#[path = "chat_inbound_commands.rs"]
mod commands;
pub(crate) use commands::dispatch_command;
use commands::{
    dispatch_inbound_im_reply, handle_telegram_callback, telegram_send_reply, today_conversations,
};

const RECONCILE_SECS: u64 = 5;
const SETTINGS_SECTION: &str = "chat_channels";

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

pub(crate) fn set_connection_state(channel_id: &str, state: &str) {
    if let Ok(mut states) = connection_states().lock() {
        states.insert(channel_id.to_string(), state.to_string());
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
    async fn stop(self) {
        self.shutdown.store(true, Ordering::Relaxed);
        self.cancel.cancel();
        if let Some(handle) = self.handle {
            handle.abort();
            let _ = handle.await;
        }
    }
}

/// Start Telegram / Feishu / QQ inbound loops against the current Host.
pub fn start_chat_inbound(pool: SqlitePool, conversations: ConversationContext) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut running: HashMap<String, RunningChannel> = HashMap::new();
        let mut last_daily_report = String::new();
        loop {
            if let Ok(targets) = inbound_targets().await {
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

async fn inbound_targets() -> Result<Vec<InboundTarget>, String> {
    let store = load_store().await?;
    let ids = store
        .channels
        .iter()
        .map(|channel| channel.id.clone())
        .collect::<Vec<_>>();
    let tokens = load_channel_tokens(&ids).await;
    let mut targets = Vec::new();
    for channel in store.channels.into_iter().filter(|channel| channel.enabled) {
        if is_paused(&channel.id) {
            continue;
        }
        let token = tokens
            .get(&channel.id)
            .cloned()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| config_token(&channel.config));
        match channel.kind.as_str() {
            "telegram" if !token.is_empty() => targets.push(InboundTarget {
                channel_id: channel.id,
                kind: "telegram".into(),
                signature: format!("tg:{token}"),
                token,
                config: channel.config,
            }),
            "feishu" if !token.is_empty() => targets.push(InboundTarget {
                channel_id: channel.id,
                kind: "feishu".into(),
                signature: format!("fs:{}:{token}", config_str(&channel.config, "app_id")),
                token,
                config: channel.config,
            }),
            "weixin"
                if !token.is_empty()
                    && (config_str(&channel.config, "mode") == "ilink"
                        || !config_str(&channel.config, "base_url").is_empty()) =>
            {
                targets.push(InboundTarget {
                    channel_id: channel.id,
                    kind: "weixin".into(),
                    signature: format!("wx:{}:{token}", config_str(&channel.config, "base_url")),
                    token,
                    config: channel.config,
                });
            }
            "qq" => {
                let ws_url = qq_ws_url(&channel.config);
                if !ws_url.is_empty() {
                    targets.push(InboundTarget {
                        channel_id: channel.id,
                        kind: "qq".into(),
                        signature: format!(
                            "qq:{ws_url}:{token}:{}",
                            config_str(&channel.config, "base_url")
                        ),
                        token,
                        config: channel.config,
                    });
                }
            }
            _ => {
                let _ = channel.webhook_url;
            }
        }
    }
    Ok(targets)
}

fn config_token(config: &Value) -> String {
    config
        .get("bot_token")
        .or_else(|| config.get("app_secret"))
        .or_else(|| config.get("access_token"))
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
        let _ = client.post(&hook.url).json(&payload).send().await;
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
            crate::weixin_ilink::spawn_weixin_ilink_loop(
                pool,
                conversations,
                target.channel_id.clone(),
                target.token.clone(),
                config_str(&target.config, "base_url"),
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
                res = tokio_tungstenite::connect_async(&url) => res,
            };
            match connected {
                Ok((stream, _)) => {
                    set_connection_state(&channel_id, "connected");
                    let (mut write, mut read) = stream.split();
                    while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
                        let next_msg = tokio::select! {
                            _ = cancel.cancelled() => {
                                let _ = write.close().await;
                                break;
                            }
                            msg = read.next() => msg,
                        };
                        match next_msg {
                            Some(Ok(tungstenite::Message::Text(text))) => {
                                if let Ok(event) = serde_json::from_str::<Value>(text.as_str()) {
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
                                }
                            }
                            Some(Ok(tungstenite::Message::Ping(data))) => {
                                let _ = write.send(tungstenite::Message::Pong(data)).await;
                            }
                            Some(Ok(tungstenite::Message::Close(_))) | None => break,
                            Some(Err(_)) => break,
                            _ => {}
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(channel_id = %channel_id, %error, "QQ ws connect failed");
                    set_connection_state(&channel_id, "error");
                }
            }
            if cancel.is_cancelled() || shutdown.load(Ordering::Relaxed) {
                break;
            }
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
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
    let _ = request.send().await;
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
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    }
                    continue;
                }
            };
            let connected = tokio::select! {
                _ = cancel.cancelled() => break,
                res = tokio_tungstenite::connect_async(&ws_url) => res,
            };
            match connected {
                Ok((stream, _)) => {
                    set_connection_state(&channel_id, "connected");
                    let (mut write, mut read) = stream.split();
                    let mut partials: HashMap<String, (i32, HashMap<i32, Vec<u8>>)> =
                        HashMap::new();
                    while !cancel.is_cancelled() && !shutdown.load(Ordering::Relaxed) {
                        let next_msg = tokio::select! {
                            _ = cancel.cancelled() => {
                                let _ = write.close().await;
                                break;
                            }
                            msg = read.next() => msg,
                        };
                        match next_msg {
                            Some(Ok(tungstenite::Message::Binary(data))) => {
                                let Ok(frame) = LarkFrame::decode(data.as_ref()) else {
                                    continue;
                                };
                                let frame_type = frame.header("type").unwrap_or("").to_string();
                                if frame.method == 0 && frame_type == "ping" {
                                    let mut pong = frame.clone();
                                    pong.set_header("type", "pong");
                                    pong.payload = Vec::new();
                                    let mut buf = Vec::new();
                                    if pong.encode(&mut buf).is_ok() {
                                        let _ = write
                                            .send(tungstenite::Message::Binary(buf.into()))
                                            .await;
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
                                        if let Ok(text) = std::str::from_utf8(&bytes)
                                            && let Ok(event) = serde_json::from_str::<Value>(text)
                                        {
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
                                        }
                                        let mut ack = frame.clone();
                                        ack.payload = br#"{"code":200}"#.to_vec();
                                        let mut buf = Vec::new();
                                        if ack.encode(&mut buf).is_ok() {
                                            let _ = write
                                                .send(tungstenite::Message::Binary(buf.into()))
                                                .await;
                                        }
                                    }
                                }
                            }
                            Some(Ok(tungstenite::Message::Ping(data))) => {
                                let _ = write.send(tungstenite::Message::Pong(data)).await;
                            }
                            Some(Ok(tungstenite::Message::Close(_))) | None => break,
                            Some(Err(_)) => break,
                            _ => {}
                        }
                    }
                }
                Err(error) => {
                    tracing::warn!(channel_id = %channel_id, %error, "Feishu ws connect failed");
                    set_connection_state(&channel_id, "error");
                }
            }
            if cancel.is_cancelled() || shutdown.load(Ordering::Relaxed) {
                break;
            }
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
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
        let _ = http_client()
            .post("https://open.feishu.cn/open-apis/im/v1/messages?receive_id_type=chat_id")
            .bearer_auth(tenant)
            .json(&json!({
                "receive_id": chat_id,
                "msg_type": "text",
                "content": content,
            }))
            .send()
            .await;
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
    pub ack_handle: Option<ImAckHandle>,
}

fn im_reply_routes() -> &'static StdMutex<HashMap<String, ImReplyRouteContext>> {
    static ROUTES: OnceLock<StdMutex<HashMap<String, ImReplyRouteContext>>> = OnceLock::new();
    ROUTES.get_or_init(|| StdMutex::new(HashMap::new()))
}

/// Registers an inbound IM reply route keyed by `thread_key` or `mailbox_item_id`.
pub fn register_im_reply_route(key: impl Into<String>, route: ImReplyRouteContext) {
    if let Ok(mut map) = im_reply_routes().lock() {
        map.insert(key.into(), route);
    }
}

/// Looks up a previously registered inbound IM reply route by `thread_key` or `mailbox_item_id`.
pub fn get_im_reply_route(key: &str) -> Option<ImReplyRouteContext> {
    im_reply_routes()
        .lock()
        .ok()
        .and_then(|map| map.get(key.trim()).cloned())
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
                        register_im_reply_route(&mailbox_item_id, route_ctx.clone());
                        mailbox_item_ids.push(mailbox_item_id);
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
}
