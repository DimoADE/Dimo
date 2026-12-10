//! Host-owned IM outbound: one publisher seam for desktop and dimo-server.

use std::{
    collections::HashMap,
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex as StdMutex, OnceLock},
    time::{Duration, Instant},
};

use agents::conversation::{ConversationEvent, ConversationEventEnvelope};
use api_types::bot_v2::{ConnectorBindingKind, ConnectorOwnerKind};
use async_trait::async_trait;
use chrono::Utc;
use conversations::ConversationEventPublisher;
use db::models::{
    bot_v2::{BotConnectorBindingDb, ConnectorAccountDb, ensure_bot_v2_schema},
    conversation_event::ConversationEventRecord,
    pulse::{SqlitePulseStore, ensure_pulse_schema},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use services::{
    services::chat_delivery::{
        ImLang, build_conversation_rich, conversation_event_key, deliver_rich, load_channel_tokens,
        post_event_webhooks, should_send,
    },
    vault::{CredentialVault, PlatformCredentialVault},
};
use sqlx::SqlitePool;
use tokio::sync::{RwLock, mpsc};
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;

const SETTINGS_SECTION: &str = "chat_channels";
const STORE_CACHE_TTL: Duration = Duration::from_secs(2);
const DELIVERY_QUEUE_CAPACITY: usize = 256;
pub(crate) const DEFAULT_ACK_EMOJI: &str = "👀";

#[derive(Clone)]
struct CachedStore {
    path: PathBuf,
    loaded_at: Instant,
    store: ChatChannelStore,
}

static STORE_CACHE: OnceLock<RwLock<Option<CachedStore>>> = OnceLock::new();

fn store_cache() -> &'static RwLock<Option<CachedStore>> {
    STORE_CACHE.get_or_init(|| RwLock::new(None))
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct ChatChannelRecord {
    id: String,
    kind: String,
    enabled: bool,
    #[serde(default)]
    config: Value,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct EventWebhook {
    url: String,
    #[serde(default)]
    enabled: bool,
}

fn default_event_filter() -> Vec<String> {
    services::services::chat_delivery::DEFAULT_CHAT_EVENTS
        .iter()
        .map(|event| (*event).to_string())
        .collect()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ChatChannelStore {
    #[serde(default)]
    channels: Vec<ChatChannelRecord>,
    #[serde(default = "default_event_filter")]
    event_filter: Vec<String>,
    #[serde(default)]
    include_prompt_text: bool,
    #[serde(default)]
    event_webhooks: Vec<EventWebhook>,
    #[serde(default)]
    message_language: String,
}

impl ChatChannelStore {
    fn has_active_targets(&self) -> bool {
        !self.event_filter.is_empty()
            && (self.channels.iter().any(|c| c.enabled)
                || self.event_webhooks.iter().any(|w| w.enabled))
    }
}

impl Default for ChatChannelStore {
    fn default() -> Self {
        Self {
            channels: Vec::new(),
            event_filter: default_event_filter(),
            include_prompt_text: false,
            event_webhooks: Vec::new(),
            message_language: String::new(),
        }
    }
}

struct DeliveryJob {
    envelope: ConversationEventEnvelope,
    event_key: &'static str,
    store: ChatChannelStore,
}

pub struct ChatDeliveryPublisher {
    inner: Arc<dyn ConversationEventPublisher>,
    tx: OnceLock<mpsc::Sender<DeliveryJob>>,
}

impl ChatDeliveryPublisher {
    pub fn new(inner: Arc<dyn ConversationEventPublisher>) -> Self {
        Self {
            inner,
            tx: OnceLock::new(),
        }
    }

    fn sender(&self) -> &mpsc::Sender<DeliveryJob> {
        self.tx.get_or_init(|| {
            let (tx, mut rx) = mpsc::channel::<DeliveryJob>(DELIVERY_QUEUE_CAPACITY);
            tokio::spawn(async move {
                while let Some(job) = rx.recv().await {
                    deliver_conversation_event(&job.envelope, job.event_key, &job.store).await;
                }
            });
            tx
        })
    }

    fn enqueue_record_with_store(
        &self,
        record: &ConversationEventRecord,
        store: &ChatChannelStore,
    ) {
        let Ok(event) = serde_json::from_str::<ConversationEvent>(&record.normalized_json) else {
            return;
        };
        let Some(event_key) = conversation_event_key(&event) else {
            return;
        };
        if !store
            .event_filter
            .iter()
            .any(|enabled| enabled == event_key)
        {
            return;
        }
        let envelope = ConversationEventEnvelope {
            id: record.id,
            conversation_id: record.conversation_id,
            turn_id: record.turn_id,
            sequence: record.sequence,
            source: record.source.clone(),
            event,
            created_at: record.created_at,
        };
        let job = DeliveryJob {
            envelope,
            event_key,
            store: store.clone(),
        };
        if let Err(mpsc::error::TrySendError::Full(_)) = self.sender().try_send(job) {
            tracing::warn!(
                conversation_id = %record.conversation_id,
                event_key,
                "Chat delivery queue full; dropping IM/webhook notification"
            );
        }
    }

    async fn enqueue_record(&self, record: &ConversationEventRecord) {
        let Ok(store) = load_store_cached().await else {
            return;
        };
        if !store.has_active_targets() {
            return;
        }
        self.enqueue_record_with_store(record, &store);
    }
}

#[async_trait]
impl ConversationEventPublisher for ChatDeliveryPublisher {
    async fn publish(&self, record: &ConversationEventRecord) {
        self.inner.publish(record).await;
        self.enqueue_record(record).await;
    }

    async fn publish_batch(&self, records: &[ConversationEventRecord]) {
        self.inner.publish_batch(records).await;
        if records.is_empty() {
            return;
        }
        let Ok(store) = load_store_cached().await else {
            return;
        };
        if !store.has_active_targets() {
            return;
        }
        for record in records {
            self.enqueue_record_with_store(record, &store);
        }
    }

    async fn publish_unpersisted(&self, record: &ConversationEventRecord) {
        self.inner.publish_unpersisted(record).await;
    }

    async fn publish_reset(&self, conversation_id: uuid::Uuid, last_sequence: i64) {
        self.inner
            .publish_reset(conversation_id, last_sequence)
            .await;
    }

    async fn flush_conversation(&self, conversation_id: uuid::Uuid) {
        self.inner.flush_conversation(conversation_id).await;
    }

    async fn publish_session_workspace_switched(
        &self,
        payload: conversations::SessionWorkspaceSwitched,
    ) {
        self.inner
            .publish_session_workspace_switched(payload)
            .await;
    }
}

pub async fn notify_conversation_event(envelope: &ConversationEventEnvelope) {
    let Ok(store) = load_store_cached().await else {
        return;
    };
    notify_conversation_event_with_store(envelope, &store).await;
}

async fn notify_conversation_event_with_store(
    envelope: &ConversationEventEnvelope,
    store: &ChatChannelStore,
) {
    if !store.has_active_targets() {
        return;
    }
    let Some(event) = conversation_event_key(&envelope.event) else {
        return;
    };
    if !store.event_filter.iter().any(|enabled| enabled == event) {
        return;
    }
    deliver_conversation_event(envelope, event, store).await;
}

async fn deliver_conversation_event(
    envelope: &ConversationEventEnvelope,
    event: &str,
    store: &ChatChannelStore,
) {
    let ids: Vec<String> = store
        .channels
        .iter()
        .map(|channel| channel.id.clone())
        .collect();
    let tokens = load_channel_tokens(&ids).await;
    let lang = ImLang::parse(&store.message_language);
    let mut msg = build_conversation_rich(&envelope.event, store.include_prompt_text, lang)
        .with_field("Conversation", envelope.conversation_id.to_string());
    if let Some(turn_id) = envelope.turn_id {
        msg = msg.with_field("Turn", turn_id.to_string());
    }
    let hooks: Vec<(String, bool)> = store
        .event_webhooks
        .iter()
        .map(|hook| (hook.url.clone(), hook.enabled))
        .collect();
    post_event_webhooks(&hooks, event, &msg.to_plain()).await;

    for channel in store.channels.iter().filter(|channel| channel.enabled) {
        if !should_send(&channel.id, event, msg.level) {
            continue;
        }
        let token = tokens.get(&channel.id).map(String::as_str);
        if let Err(error) =
            deliver_rich(&channel.id, &channel.kind, &channel.config, token, &msg).await
        {
            let known: Vec<&str> = token.into_iter().collect();
            let redacted = redact_im_error(&error.to_string(), &known);
            tracing::warn!(
                channel_id = %channel.id,
                kind = %channel.kind,
                error = %redacted,
                "Failed to send chat channel notification"
            );
        }
    }
}

pub async fn chat_event_webhooks() -> Result<Value, String> {
    let store = load_store().await?;
    serde_json::to_value(store.event_webhooks).map_err(|error| error.to_string())
}

pub async fn set_chat_event_webhooks(webhooks: Value) -> Result<Value, String> {
    let cleaned = webhooks
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|hook| {
            let url = hook.get("url")?.as_str()?.trim().to_string();
            if url.starts_with("http://") || url.starts_with("https://") {
                Some(EventWebhook {
                    url,
                    enabled: hook.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                })
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let mut store = load_store().await?;
    store.event_webhooks = cleaned;
    save_store(&store).await?;
    serde_json::to_value(store.event_webhooks).map_err(|error| error.to_string())
}

pub async fn chat_message_language() -> Result<String, String> {
    let lang = load_store().await?.message_language;
    Ok(if lang.trim().is_empty() {
        "en".to_string()
    } else {
        lang
    })
}

pub async fn set_chat_message_language(language: String) -> Result<String, String> {
    let language = match language.as_str() {
        "zh-CN" | "zh" | "zh-cn" => "zh-CN".to_string(),
        _ => "en".to_string(),
    };
    let mut store = load_store().await?;
    store.message_language = language.clone();
    save_store(&store).await?;
    Ok(language)
}

async fn load_store_cached() -> Result<ChatChannelStore, String> {
    let path = utils::assets::settings_path();
    let now = Instant::now();
    {
        let guard = store_cache().read().await;
        if let Some(cached) = guard.as_ref()
            && cached.path == path
            && now.duration_since(cached.loaded_at) < STORE_CACHE_TTL
        {
            return Ok(cached.store.clone());
        }
    }
    let store = load_store().await?;
    let mut guard = store_cache().write().await;
    *guard = Some(CachedStore {
        path,
        loaded_at: Instant::now(),
        store: store.clone(),
    });
    Ok(store)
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

async fn save_store(store: &ChatChannelStore) -> Result<(), String> {
    let path = utils::assets::settings_path();
    let value = serde_json::to_value(store).map_err(|error| error.to_string())?;
    services::services::settings_store::write_section(&path, SETTINGS_SECTION, &value)
        .await
        .map_err(|error| error.to_string())?;
    let mut guard = store_cache().write().await;
    *guard = Some(CachedStore {
        path,
        loaded_at: Instant::now(),
        store: store.clone(),
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Bot v2 Bidirectional IM Outbound, Ack Reactions, Vault Credentials & NeedsYou
// ---------------------------------------------------------------------------

/// Supported bidirectional IM platforms (ADR-0095).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImPlatform {
    Feishu,
    Telegram,
    Qq,
    WeCom,
    Slack,
}

impl ImPlatform {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "feishu" | "lark" => Some(Self::Feishu),
            "telegram" | "tg" => Some(Self::Telegram),
            "qq" | "onebot" | "onebot11" => Some(Self::Qq),
            "wecom" | "weixin" | "wxwork" | "qywx" | "wechat_work" => Some(Self::WeCom),
            "slack" => Some(Self::Slack),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Feishu => "feishu",
            Self::Telegram => "telegram",
            Self::Qq => "qq",
            Self::WeCom => "wecom",
            Self::Slack => "slack",
        }
    }
}

/// Secret-safe credential bundle resolved from Host `CredentialVault` / connector account.
///
/// Custom `Debug` omits all raw secret material so accidental logging never leaks tokens.
#[derive(Clone, Default)]
pub struct ImChannelCredentials {
    pub token: Option<String>,
    pub app_id: Option<String>,
    pub app_secret: Option<String>,
    pub base_url: Option<String>,
    pub webhook_url: Option<String>,
}

impl fmt::Debug for ImChannelCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImChannelCredentials")
            .field(
                "has_token",
                &self.token.as_deref().is_some_and(|s| !s.is_empty()),
            )
            .field("app_id", &self.app_id)
            .field(
                "has_app_secret",
                &self.app_secret.as_deref().is_some_and(|s| !s.is_empty()),
            )
            .field("base_url", &self.base_url)
            .field(
                "has_webhook_url",
                &self.webhook_url.as_deref().is_some_and(|s| !s.is_empty()),
            )
            .finish()
    }
}

impl ImChannelCredentials {
    /// Returns all known non-empty secret substrings for [`SecretScanner::redact_text`].
    pub fn known_secrets(&self) -> Vec<&str> {
        let mut secrets = Vec::new();
        if let Some(tok) = self
            .token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            secrets.push(tok);
        }
        if let Some(sec) = self
            .app_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            secrets.push(sec);
        }
        if let Some(url) = self
            .webhook_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some((_, query_key)) = url.split_once("key=") {
                let key_part = query_key.split('&').next().unwrap_or("");
                if !key_part.is_empty() {
                    secrets.push(key_part);
                }
            }
            secrets.push(url);
        }
        secrets
    }
}

/// Redacts all known credentials and regex-detected secret patterns from error messages.
pub fn redact_im_error(raw: &str, known_secrets: &[&str]) -> String {
    SecretScanner::redact_text(raw, known_secrets)
}

static IM_VAULT_OVERRIDE: OnceLock<RwLock<Option<Arc<dyn CredentialVault>>>> = OnceLock::new();

fn im_vault_slot() -> &'static RwLock<Option<Arc<dyn CredentialVault>>> {
    IM_VAULT_OVERRIDE.get_or_init(|| RwLock::new(None))
}

/// Registers the Host [`CredentialVault`] for IM inbound/outbox credential resolution.
///
/// Integration hook for `W4-A` host composition.
#[allow(dead_code)]
pub async fn set_im_credential_vault(vault: Arc<dyn CredentialVault>) {
    let mut guard = im_vault_slot().write().await;
    *guard = Some(vault);
}

/// Returns the registered Host [`CredentialVault`], opening [`PlatformCredentialVault::open_default`]
/// lazily if none was explicitly registered yet.
pub async fn default_im_credential_vault() -> Option<Arc<dyn CredentialVault>> {
    {
        let guard = im_vault_slot().read().await;
        if let Some(vault) = guard.as_ref() {
            return Some(Arc::clone(vault));
        }
    }
    match PlatformCredentialVault::open_default().await {
        Ok(vault) => {
            let shared: Arc<dyn CredentialVault> = Arc::new(vault);
            let mut guard = im_vault_slot().write().await;
            if let Some(existing) = guard.as_ref() {
                return Some(Arc::clone(existing));
            }
            *guard = Some(Arc::clone(&shared));
            Some(shared)
        }
        Err(err) => {
            tracing::debug!(error = %err, "default IM credential vault unavailable");
            None
        }
    }
}

fn json_non_empty_str<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = obj.get(*key).and_then(Value::as_str) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn apply_raw_vault_secret(
    creds: &mut ImChannelCredentials,
    raw_secret: &str,
    platform_hint: Option<ImPlatform>,
) {
    let trimmed = raw_secret.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(trimmed)
        && parsed.is_object()
    {
        if let Some(tok) = json_non_empty_str(
            &parsed,
            &[
                "botToken",
                "bot_token",
                "token",
                "accessToken",
                "access_token",
                "webhookKey",
                "webhook_key",
                "corpSecret",
                "corp_secret",
                "secret",
            ],
        ) {
            creds.token = Some(tok.to_string());
        }
        if let Some(app_id) = json_non_empty_str(&parsed, &["appId", "app_id", "corpId", "corp_id"])
        {
            creds.app_id = Some(app_id.to_string());
        }
        if let Some(app_secret) =
            json_non_empty_str(&parsed, &["appSecret", "app_secret", "clientSecret"])
        {
            creds.app_secret = Some(app_secret.to_string());
        }
        if let Some(base_url) = json_non_empty_str(&parsed, &["baseUrl", "base_url", "apiBase"]) {
            creds.base_url = Some(base_url.to_string());
        }
        if let Some(webhook_url) = json_non_empty_str(&parsed, &["webhookUrl", "webhook_url"]) {
            creds.webhook_url = Some(webhook_url.to_string());
        }
        return;
    }

    match platform_hint {
        Some(ImPlatform::Feishu) if creds.app_id.is_some() && creds.app_secret.is_none() => {
            creds.app_secret = Some(trimmed.to_string());
        }
        _ => {
            creds.token = Some(trimmed.to_string());
        }
    }
}

/// Resolves IM platform credentials from Host [`CredentialVault`] via `connector_accounts`,
/// falling back to legacy channel token storage and non-secret config metadata.
pub async fn resolve_im_credentials(
    pool: &SqlitePool,
    vault: Option<&dyn CredentialVault>,
    account_id: Option<&str>,
    channel_id: Option<&str>,
    platform_hint: Option<ImPlatform>,
    config: &Value,
) -> ImChannelCredentials {
    let mut creds = ImChannelCredentials {
        token: None,
        app_id: json_non_empty_str(config, &["appId", "app_id", "corpId", "corp_id"])
            .map(ToOwned::to_owned),
        app_secret: None,
        base_url: json_non_empty_str(config, &["baseUrl", "base_url", "apiBase", "api_base"])
            .map(ToOwned::to_owned),
        webhook_url: json_non_empty_str(config, &["webhookUrl", "webhook_url"])
            .map(ToOwned::to_owned),
    };

    if let Some(aid) = account_id.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(Some(account)) = ConnectorAccountDb::get_by_id(pool, aid).await
    {
        let resolved_platform = platform_hint.or_else(|| ImPlatform::parse(&account.provider));
        let raw_secret = if let Some(v) = vault {
            v.get_secret(&account.vault_key).await.ok().flatten()
        } else if let Some(v) = default_im_credential_vault().await {
            v.get_secret(&account.vault_key).await.ok().flatten()
        } else {
            None
        };
        if let Some(secret) = raw_secret {
            apply_raw_vault_secret(&mut creds, &secret, resolved_platform);
        }
    }

    if creds.token.is_none()
        && creds.app_secret.is_none()
        && let Some(cid) = channel_id.map(str::trim).filter(|s| !s.is_empty())
    {
        let tokens = load_channel_tokens(&[cid.to_string()]).await;
        if let Some(tok) = tokens.get(cid).map(String::as_str).map(str::trim)
            && !tok.is_empty()
        {
            apply_raw_vault_secret(&mut creds, tok, platform_hint);
        }
    }

    // Legacy fallback if credentials were still provided in channel runtime config.
    if creds.token.is_none()
        && let Some(tok) = json_non_empty_str(
            config,
            &[
                "bot_token",
                "botToken",
                "access_token",
                "accessToken",
                "webhook_key",
                "webhookKey",
            ],
        )
    {
        creds.token = Some(tok.to_string());
    }
    if creds.app_secret.is_none()
        && let Some(sec) = json_non_empty_str(config, &["app_secret", "appSecret"])
    {
        creds.app_secret = Some(sec.to_string());
    }

    creds
}

/// Request to attach an immediate acknowledgement reaction (`👀`) to an inbound IM message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImAckRequest {
    pub platform: ImPlatform,
    pub channel_id: String,
    pub chat_id: String,
    pub message_id: Option<String>,
    pub thread_id: Option<String>,
    pub emoji: String,
}

impl ImAckRequest {
    pub fn eyes(
        platform: ImPlatform,
        channel_id: impl Into<String>,
        chat_id: impl Into<String>,
        message_id: Option<String>,
        thread_id: Option<String>,
    ) -> Self {
        Self {
            platform,
            channel_id: channel_id.into(),
            chat_id: chat_id.into(),
            message_id,
            thread_id,
            emoji: DEFAULT_ACK_EMOJI.to_string(),
        }
    }
}

/// Handle representing an active in-progress ack reaction so final reply delivery can clear it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImAckHandle {
    pub platform: ImPlatform,
    pub channel_id: String,
    pub chat_id: String,
    pub message_id: String,
    #[serde(default)]
    pub reaction_id: Option<String>,
    pub emoji: String,
}

const MAX_PENDING_ACKS: usize = 1024;
const PENDING_ACK_TTL: Duration = Duration::from_secs(3600);

type PendingAckMap = HashMap<String, (ImAckHandle, Instant)>;

fn pending_ack_registry() -> &'static StdMutex<PendingAckMap> {
    static REGISTRY: OnceLock<StdMutex<PendingAckMap>> = OnceLock::new();
    REGISTRY.get_or_init(|| StdMutex::new(HashMap::new()))
}

fn evict_pending_acks(map: &mut PendingAckMap, now: Instant) {
    map.retain(|_, (_, inserted_at)| now.saturating_duration_since(*inserted_at) < PENDING_ACK_TTL);
    while map.len() >= MAX_PENDING_ACKS {
        let Some(oldest_key) = map
            .iter()
            .min_by_key(|(_, (_, inserted_at))| *inserted_at)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        map.remove(&oldest_key);
    }
}

/// Canonical lookup key for correlating an inbound ack reaction with its final outbound reply.
pub fn pending_ack_key(platform: ImPlatform, chat_id: &str, message_id: &str) -> String {
    format!(
        "{}:{}:{}",
        platform.as_str(),
        chat_id.trim(),
        message_id.trim()
    )
}

/// Stores an active ack handle until final reply delivery clears it.
pub fn register_pending_ack(handle: ImAckHandle) {
    let key = pending_ack_key(handle.platform, &handle.chat_id, &handle.message_id);
    let now = Instant::now();
    let mut map = pending_ack_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !map.contains_key(&key) {
        evict_pending_acks(&mut map, now);
    }
    map.insert(key, (handle, now));
}

/// Removes and returns a pending ack handle for `(platform, chat_id, message_id)`.
pub fn take_pending_ack(
    platform: ImPlatform,
    chat_id: &str,
    message_id: &str,
) -> Option<ImAckHandle> {
    let key = pending_ack_key(platform, chat_id, message_id);
    let mut map = pending_ack_registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let (handle, inserted_at) = map.remove(&key)?;
    (Instant::now().saturating_duration_since(inserted_at) < PENDING_ACK_TTL).then_some(handle)
}

/// Trait abstracting IM platform ack-reaction add/remove hooks for production HTTP and tests.
#[async_trait]
pub trait ImReactionAdapter: Send + Sync {
    async fn add_ack_reaction(
        &self,
        req: &ImAckRequest,
        creds: &ImChannelCredentials,
    ) -> Result<Option<ImAckHandle>, String>;

    async fn remove_ack_reaction(
        &self,
        handle: &ImAckHandle,
        creds: &ImChannelCredentials,
    ) -> Result<(), String>;
}

/// Production HTTP implementation of [`ImReactionAdapter`] across Feishu, Telegram, Slack,
/// QQ (graceful no-op), and WeCom (graceful no-op).
#[derive(Debug, Clone)]
pub struct HttpImReactionAdapter {
    allow_loopback: bool,
    api_base_override: Option<String>,
}

impl HttpImReactionAdapter {
    pub fn new(allow_loopback: bool) -> Self {
        Self {
            allow_loopback,
            api_base_override: None,
        }
    }

    pub fn with_api_base_override(allow_loopback: bool, api_base: impl Into<String>) -> Self {
        Self {
            allow_loopback,
            api_base_override: Some(api_base.into()),
        }
    }
}

fn feishu_emoji_type(emoji: &str) -> &str {
    match emoji.trim() {
        "" | "👀" | "eyes" | "EYES" => "EYES",
        "👍" | "+1" | "thumbsup" => "THUMBSUP",
        "⏳" | "hourglass" => "HOURGLASS",
        other => other,
    }
}

fn slack_reaction_name(emoji: &str) -> &str {
    match emoji.trim() {
        "" | "👀" | "EYES" => "eyes",
        "👍" | "THUMBSUP" => "+1",
        "⏳" | "HOURGLASS" => "hourglass_flowing_sand",
        other => other.trim_matches(':'),
    }
}

async fn resolve_feishu_bearer_token(
    creds: &ImChannelCredentials,
    api_base: &str,
    allow_loopback: bool,
) -> Result<String, String> {
    let known = creds.known_secrets();
    if let (Some(app_id), Some(app_secret)) = (
        creds.app_id.as_deref().filter(|s| !s.is_empty()),
        creds.app_secret.as_deref().filter(|s| !s.is_empty()),
    ) {
        let url = format!(
            "{}/open-apis/auth/v3/tenant_access_token/internal",
            api_base.trim_end_matches('/')
        );
        let client = crate::pulse_outbox::build_safe_outbound_client(
            &url,
            allow_loopback,
            Duration::from_secs(10),
            None,
        )
        .await
        .map_err(|err| redact_im_error(&err, &known))?;
        let resp = client
            .post(&url)
            .json(&json!({ "app_id": app_id, "app_secret": app_secret }))
            .send()
            .await
            .map_err(|err| {
                redact_im_error(&format!("Feishu auth request failed: {err}"), &known)
            })?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
        if !status.is_success() || body.get("code").and_then(Value::as_i64) != Some(0) {
            let detail = body
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("feishu tenant token error");
            return Err(redact_im_error(
                &format!("Feishu auth failed (HTTP {status}): {detail}"),
                &known,
            ));
        }
        return body
            .get("tenant_access_token")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "Feishu auth response missing tenant_access_token".to_string());
    }

    creds
        .token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(|| "Feishu credentials missing app_id/app_secret or tenant token".to_string())
}

fn encode_feishu_path_segment(label: &str, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("Feishu `{label}` must not be empty"));
    }
    if trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
        || trimmed
            .chars()
            .any(|ch| matches!(ch, '/' | '\\' | '?' | '#') || ch.is_control() || ch.is_whitespace())
    {
        return Err(format!(
            "Feishu `{label}` contains forbidden URL path characters"
        ));
    }
    let mut encoded = String::with_capacity(trimmed.len());
    for byte in trimmed.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    Ok(encoded)
}

fn validate_qq_reply_message_id(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("QQ OneBot reply_to_message_id must not be empty".to_string());
    }
    if trimmed
        .chars()
        .any(|ch| matches!(ch, '[' | ']' | ',' | '&') || ch.is_control() || ch.is_whitespace())
    {
        return Err(format!(
            "QQ OneBot reply_to_message_id `{trimmed}` contains forbidden CQ-code characters"
        ));
    }
    Ok(trimmed)
}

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

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use api_types::bot_v2::{
        ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind, ConnectorOwnerKind,
    };
    use axum::{
        Json, Router,
        routing::{delete, post},
    };
    use db::models::bot_v2::{
        BotConnectorBindingDb, ConnectorAccountDb, UpsertBotConnectorBindingRow,
        UpsertConnectorAccountRow, ensure_bot_v2_schema,
    };
    use services::vault::{CredentialVault, MemoryVault};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use tokio::sync::Mutex;

    use super::*;

    async fn memory_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("sqlite memory pool");
        ensure_bot_v2_schema(&pool).await.expect("bot_v2 schema");
        ensure_pulse_schema(&pool).await.expect("pulse schema");
        pool
    }

    #[test]
    fn outbound_reply_payload_formatting_across_all_five_platforms() {
        let payload = ImReplyPayload {
            text: "Build passed on main.".to_string(),
            title: Some("Deploy Ready".to_string()),
            buttons: vec![
                ("Approve".to_string(), "cb:ny:approve:item_1".to_string()),
                ("Deny".to_string(), "cb:ny:deny:item_1".to_string()),
            ],
            is_needs_you: true,
        };

        // 1. Feishu in-thread reply with interactive card
        let feishu_target = ImReplyTarget {
            platform: ImPlatform::Feishu,
            channel_id: Some("ch-fs".into()),
            chat_id: "oc_123".into(),
            reply_to_message_id: Some("om_orig_1".into()),
            thread_id: Some("omt_thread_1".into()),
            message_type: None,
            ack_handle: None,
        };
        let feishu_req =
            build_feishu_reply_request(&feishu_target, &payload, "https://open.feishu.cn", "t-1")
                .expect("feishu req");
        assert_eq!(
            feishu_req.url,
            "https://open.feishu.cn/open-apis/im/v1/messages/om_orig_1/reply"
        );
        assert_eq!(feishu_req.body["msg_type"], "interactive");
        assert_eq!(feishu_req.body["reply_in_thread"], true);

        // 2. Telegram with reply_parameters + message_thread_id + inline_keyboard
        let tg_target = ImReplyTarget {
            platform: ImPlatform::Telegram,
            channel_id: Some("ch-tg".into()),
            chat_id: "-100123456".into(),
            reply_to_message_id: Some("77".into()),
            thread_id: Some("999".into()),
            message_type: None,
            ack_handle: None,
        };
        let tg_req = build_telegram_reply_request(
            &tg_target,
            &payload,
            "https://api.telegram.org",
            "12345:AAFakeSecretToken",
        )
        .expect("telegram req");
        assert!(tg_req.url.ends_with("/sendMessage"));
        assert_eq!(tg_req.body["message_thread_id"], 999);
        assert_eq!(tg_req.body["reply_parameters"]["message_id"], 77);
        assert_eq!(
            tg_req.body["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
            "cb:ny:approve:item_1"
        );

        // 3. QQ OneBot 11 with [CQ:reply,id=...]
        let qq_target = ImReplyTarget {
            platform: ImPlatform::Qq,
            channel_id: Some("ch-qq".into()),
            chat_id: "888888".into(),
            reply_to_message_id: Some("4242".into()),
            thread_id: None,
            message_type: Some("group".into()),
            ack_handle: None,
        };
        let qq_req = build_qq_reply_request(
            &qq_target,
            &payload,
            "http://127.0.0.1:5700",
            Some("qq-tok"),
        )
        .expect("qq req");
        assert_eq!(qq_req.url, "http://127.0.0.1:5700/send_group_msg");
        assert_eq!(qq_req.body["group_id"], 888888);
        assert!(
            qq_req.body["message"]
                .as_str()
                .unwrap()
                .starts_with("[CQ:reply,id=4242]")
        );

        // 4. WeCom markdown webhook
        let wecom_target = ImReplyTarget {
            platform: ImPlatform::WeCom,
            channel_id: Some("ch-wc".into()),
            chat_id: "team-ops".into(),
            reply_to_message_id: Some("wc_msg_9".into()),
            thread_id: None,
            message_type: None,
            ack_handle: None,
        };
        let wecom_creds = ImChannelCredentials {
            token: Some("wecom-key-secret-value".into()),
            ..Default::default()
        };
        let wecom_req = build_wecom_reply_request(
            &wecom_target,
            &payload,
            &wecom_creds,
            "https://qyapi.weixin.qq.com",
        )
        .expect("wecom req");
        assert!(wecom_req.url.contains("cgi-bin/webhook/send?key="));
        assert_eq!(wecom_req.body["msgtype"], "markdown");
        assert!(
            wecom_req.body["markdown"]["content"]
                .as_str()
                .unwrap()
                .contains("> Reply to `wc_msg_9`")
        );

        // 5. Slack chat.postMessage with thread_ts + interactive blocks
        let slack_target = ImReplyTarget {
            platform: ImPlatform::Slack,
            channel_id: Some("ch-sl".into()),
            chat_id: "C01234567".into(),
            reply_to_message_id: Some("1700000000.000100".into()),
            thread_id: Some("1700000000.000050".into()),
            message_type: None,
            ack_handle: None,
        };
        let slack_req = build_slack_reply_request(
            &slack_target,
            &payload,
            "https://slack.com",
            "xoxb-123456-abcdef",
        )
        .expect("slack req");
        assert_eq!(slack_req.url, "https://slack.com/api/chat.postMessage");
        assert_eq!(slack_req.body["thread_ts"], "1700000000.000050");
        assert_eq!(slack_req.body["blocks"][1]["type"], "actions");
    }

    #[test]
    fn secret_redaction_strips_known_and_pattern_tokens_and_debug_never_leaks() {
        let creds = ImChannelCredentials {
            token: Some("xoxb-9999999999-supersecrettokenvalue".into()),
            app_id: Some("cli_a1b2c3".into()),
            app_secret: Some("feishu_secret_9876543210abcdef".into()),
            base_url: Some("https://open.feishu.cn".into()),
            webhook_url: Some(
                "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=wc_secret_123456".into(),
            ),
        };

        let dbg = format!("{creds:?}");
        assert!(!dbg.contains("supersecrettokenvalue"));
        assert!(!dbg.contains("feishu_secret_9876543210abcdef"));
        assert!(!dbg.contains("wc_secret_123456"));

        let raw_err = "POST https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=wc_secret_123456 failed with token xoxb-9999999999-supersecrettokenvalue and secret feishu_secret_9876543210abcdef";
        let redacted = redact_im_error(raw_err, &creds.known_secrets());
        assert!(!redacted.contains("wc_secret_123456"));
        assert!(!redacted.contains("supersecrettokenvalue"));
        assert!(!redacted.contains("feishu_secret_9876543210abcdef"));
        assert!(redacted.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn resolve_im_credentials_reads_vault_secret_via_connector_account() {
        let pool = memory_pool().await;
        let vault = MemoryVault::new();
        vault
            .set_secret(
                "dimo:connector:feishu:acc-fs-1",
                &json!({ "appId": "cli_vault_app", "appSecret": "fs_vault_secret_abcdef" })
                    .to_string(),
            )
            .await
            .expect("set vault secret");
        ConnectorAccountDb::upsert(
            &pool,
            UpsertConnectorAccountRow {
                id: "acc-fs-1".into(),
                provider: "feishu".into(),
                label: "Ops Feishu".into(),
                vault_key: "dimo:connector:feishu:acc-fs-1".into(),
                auth_kind: ConnectorAuthKind::AppSecret,
                status: ConnectorAccountStatus::Active,
            },
        )
        .await
        .expect("upsert account");

        let creds = resolve_im_credentials(
            &pool,
            Some(&vault),
            Some("acc-fs-1"),
            None,
            Some(ImPlatform::Feishu),
            &json!({}),
        )
        .await;
        assert_eq!(creds.app_id.as_deref(), Some("cli_vault_app"));
        assert_eq!(creds.app_secret.as_deref(), Some("fs_vault_secret_abcdef"));
    }

    #[tokio::test]
    async fn ack_reaction_added_and_cleared_on_final_reply_delivery_for_feishu_telegram_slack() {
        let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let app = Router::new()
            .route(
                "/open-apis/auth/v3/tenant_access_token/internal",
                post(|| async {
                    Json(json!({ "code": 0, "tenant_access_token": "tenant-tok-1" }))
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_1/reactions",
                post({
                    let calls = Arc::clone(&calls);
                    move |Json(body): Json<Value>| {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.lock().await.push(("feishu:react:add".into(), body));
                            Json(json!({ "code": 0, "data": { "reaction_id": "rx_99" } }))
                        }
                    }
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_1/reply",
                post({
                    let calls = Arc::clone(&calls);
                    move |Json(body): Json<Value>| {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.lock().await.push(("feishu:reply".into(), body));
                            Json(json!({ "code": 0, "data": { "message_id": "om_2" } }))
                        }
                    }
                }),
            )
            .route(
                "/open-apis/im/v1/messages/om_1/reactions/rx_99",
                delete({
                    let calls = Arc::clone(&calls);
                    move || {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls
                                .lock()
                                .await
                                .push(("feishu:react:delete".into(), Value::Null));
                            Json(json!({ "code": 0 }))
                        }
                    }
                }),
            )
            .route(
                "/api/reactions.add",
                post({
                    let calls = Arc::clone(&calls);
                    move |Json(body): Json<Value>| {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.lock().await.push(("slack:react:add".into(), body));
                            Json(json!({ "ok": true }))
                        }
                    }
                }),
            )
            .route(
                "/api/chat.postMessage",
                post({
                    let calls = Arc::clone(&calls);
                    move |Json(body): Json<Value>| {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.lock().await.push(("slack:reply".into(), body));
                            Json(json!({ "ok": true }))
                        }
                    }
                }),
            )
            .route(
                "/api/reactions.remove",
                post({
                    let calls = Arc::clone(&calls);
                    move |Json(body): Json<Value>| {
                        let calls = Arc::clone(&calls);
                        async move {
                            calls.lock().await.push(("slack:react:remove".into(), body));
                            Json(json!({ "ok": true }))
                        }
                    }
                }),
            )
            .with_state(());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base_url = format!("http://{}", listener.local_addr().expect("addr"));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let adapter = HttpImReactionAdapter::with_api_base_override(true, &base_url);

        // Feishu full ack -> reply -> clear cycle
        let fs_creds = ImChannelCredentials {
            app_id: Some("cli_test".into()),
            app_secret: Some("sec_test_123456".into()),
            ..Default::default()
        };
        let handle = adapter
            .add_ack_reaction(
                &ImAckRequest::eyes(
                    ImPlatform::Feishu,
                    "ch-fs",
                    "oc_1",
                    Some("om_1".into()),
                    Some("omt_1".into()),
                ),
                &fs_creds,
            )
            .await
            .expect("add feishu ack")
            .expect("feishu ack handle");
        assert_eq!(handle.reaction_id.as_deref(), Some("rx_99"));
        register_pending_ack(handle);

        deliver_im_reply(
            &ImReplyTarget {
                platform: ImPlatform::Feishu,
                channel_id: Some("ch-fs".into()),
                chat_id: "oc_1".into(),
                reply_to_message_id: Some("om_1".into()),
                thread_id: Some("omt_1".into()),
                message_type: None,
                ack_handle: None,
            },
            &ImReplyPayload::plain("Done!"),
            &fs_creds,
            Some(&adapter),
            true,
            Some(&base_url),
        )
        .await
        .expect("deliver feishu reply");

        // Slack full ack -> reply -> clear cycle
        let slack_creds = ImChannelCredentials {
            token: Some("xoxb-slack-test-secret".into()),
            ..Default::default()
        };
        let slack_handle = adapter
            .add_ack_reaction(
                &ImAckRequest::eyes(
                    ImPlatform::Slack,
                    "ch-sl",
                    "C123",
                    Some("1700.1".into()),
                    None,
                ),
                &slack_creds,
            )
            .await
            .expect("add slack ack")
            .expect("slack handle");
        deliver_im_reply(
            &ImReplyTarget {
                platform: ImPlatform::Slack,
                channel_id: Some("ch-sl".into()),
                chat_id: "C123".into(),
                reply_to_message_id: Some("1700.1".into()),
                thread_id: Some("1700.1".into()),
                message_type: None,
                ack_handle: Some(slack_handle),
            },
            &ImReplyPayload::plain("All set!"),
            &slack_creds,
            Some(&adapter),
            true,
            Some(&base_url),
        )
        .await
        .expect("deliver slack reply");

        // QQ / WeCom graceful no-op on reactions
        let qq_noop = adapter
            .add_ack_reaction(
                &ImAckRequest::eyes(ImPlatform::Qq, "ch-qq", "888", Some("12".into()), None),
                &ImChannelCredentials::default(),
            )
            .await
            .expect("qq ack no-op");
        assert!(qq_noop.is_none());

        let recorded: Vec<String> = calls
            .lock()
            .await
            .iter()
            .map(|(label, _)| label.clone())
            .collect();
        assert_eq!(
            recorded,
            vec![
                "feishu:react:add",
                "feishu:reply",
                "feishu:react:delete",
                "slack:react:add",
                "slack:reply",
                "slack:react:remove",
            ]
        );
        server.abort();
    }

    #[tokio::test]
    async fn needs_you_notification_formats_actions_and_enqueues_owner_outbox() {
        let pool = memory_pool().await;
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: "bind-owner-im".into(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-ops".into(),
                binding_id: "tg-ops".into(),
                connector_kind: ConnectorBindingKind::ImChannel,
                account_id: None,
                config_json: json!({
                    "platform": "telegram",
                    "channelId": "ch-tg-ops",
                    "ownerChatId": "555000"
                }),
                allowed_tools: Vec::new(),
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert binding");

        let notification = NeedsYouImNotification {
            bot_id: "bot-ops".into(),
            bot_name: "Ops Bot".into(),
            item_id: "item_abc123".into(),
            title: "IM request approval from external-user".into(),
            reason: "sender `external-user` requires owner approval".into(),
            source_channel: Some("ch-tg-ops".into()),
            sender_id: Some("external-user".into()),
            message_preview: Some(
                "Please restart prod with token ghp_1234567890abcdef1234567890abcdef1234".into(),
            ),
            group_id: None,
        };
        let formatted = format_needs_you_reply_payload(&notification);
        assert!(formatted.is_needs_you);
        assert_eq!(formatted.buttons.len(), 2);
        assert_eq!(formatted.buttons[0].1, "cb:ny:approve:item_abc123");
        assert!(!formatted.text.contains("ghp_1234567890"));

        let count = enqueue_needs_you_owner_notifications(&pool, &notification)
            .await
            .expect("enqueue owner notifications");
        assert_eq!(count, 1);

        let store = SqlitePulseStore::new(pool);
        let due = store
            .claim_due_outbox(&Utc::now().to_rfc3339(), 10)
            .await
            .expect("claim outbox");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].target_kind, "user_interaction_mirror");
        assert_eq!(due[0].payload["destination"], "im:telegram:555000");
        assert_eq!(due[0].payload["needsYou"]["itemId"], "item_abc123");
    }

    #[tokio::test]
    async fn feishu_path_injection_and_qq_cq_code_injection_are_rejected() {
        let payload = ImReplyPayload::plain("hello");

        // Feishu reply_to_message_id rejects path traversal, slashes, query, fragment.
        for bad_id in [
            "om_1/../../admin",
            "om_1?foo=bar",
            "om_1#frag",
            "..",
            "om_1..evil",
            "om_1\\evil",
        ] {
            let target = ImReplyTarget {
                platform: ImPlatform::Feishu,
                channel_id: Some("ch-fs".into()),
                chat_id: "oc_1".into(),
                reply_to_message_id: Some(bad_id.into()),
                thread_id: None,
                message_type: None,
                ack_handle: None,
            };
            assert!(
                build_feishu_reply_request(&target, &payload, "https://open.feishu.cn", "tok")
                    .is_err(),
                "Feishu reply_to_message_id `{bad_id}` must be rejected"
            );
        }

        // Feishu reaction add/remove also reject malicious message_id and reaction_id.
        let adapter = HttpImReactionAdapter::new(false);
        let creds = ImChannelCredentials {
            token: Some("tenant-tok".into()),
            ..Default::default()
        };
        assert!(
            adapter
                .add_ack_reaction(
                    &ImAckRequest::eyes(
                        ImPlatform::Feishu,
                        "ch-fs",
                        "oc_1",
                        Some("om_1/../../evil".into()),
                        None,
                    ),
                    &creds,
                )
                .await
                .is_err()
        );
        assert!(
            adapter
                .remove_ack_reaction(
                    &ImAckHandle {
                        platform: ImPlatform::Feishu,
                        channel_id: "ch-fs".into(),
                        chat_id: "oc_1".into(),
                        message_id: "om_1".into(),
                        reaction_id: Some("rx_1?delete_all=1".into()),
                        emoji: "EYES".into(),
                    },
                    &creds,
                )
                .await
                .is_err()
        );

        // QQ OneBot reply_to_message_id rejects CQ-code metacharacters [, ], ,, &.
        for bad_qq_id in [
            "42][CQ:at,qq=all",
            "42,extra=1",
            "42&amp;1",
            "42[CQ:poke]",
            "42\nnext",
        ] {
            let target = ImReplyTarget {
                platform: ImPlatform::Qq,
                channel_id: Some("ch-qq".into()),
                chat_id: "888888".into(),
                reply_to_message_id: Some(bad_qq_id.into()),
                thread_id: None,
                message_type: Some("group".into()),
                ack_handle: None,
            };
            assert!(
                build_qq_reply_request(&target, &payload, "http://127.0.0.1:5700", None).is_err(),
                "QQ reply_to_message_id `{bad_qq_id}` must be rejected"
            );
        }
    }

    #[test]
    fn pending_ack_registry_evicts_beyond_cap() {
        let prefix = format!("ack-cap-{}", Uuid::new_v4().simple());
        for i in 0..(MAX_PENDING_ACKS + 32) {
            register_pending_ack(ImAckHandle {
                platform: ImPlatform::Feishu,
                channel_id: "ch-1".into(),
                chat_id: format!("{prefix}-chat"),
                message_id: format!("msg-{i}"),
                reaction_id: None,
                emoji: DEFAULT_ACK_EMOJI.into(),
            });
        }
        let len = pending_ack_registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        assert!(
            len <= MAX_PENDING_ACKS,
            "pending_ack_registry len {len} exceeded cap {MAX_PENDING_ACKS}"
        );
    }
}
