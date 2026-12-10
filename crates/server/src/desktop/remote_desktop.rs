use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, RwLock as StdRwLock},
    time::Duration,
};

use futures::{SinkExt, StreamExt};
use remote_protocol::{CommandResponse, ErrorEnvelope, OperationId, ServerCapabilities};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, RwLock, mpsc};
use tokio_tungstenite::tungstenite::Message;
use url::Url;
use uuid::Uuid;

use super::error::DesktopError;
use crate::host::connectivity::e2ee_client::{
    E2eeClientSession, E2eeHandshakeOptions, E2eeHandshakeVersion,
};

pub const HOST_CLIENT_ROUTE_CHANGED: &str = "host-client-route-changed";

const WS_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const WS_PONG_DEADLINE: Duration = Duration::from_secs(45);
const FAILOVER_TRIGGER_FAILURES: u32 = 2;
const FAILOVER_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const WS_INITIAL_BACKOFF_MS: u64 = 500;
const WS_MAX_BACKOFF_MS: u64 = 8_000;

fn pong_deadline_exceeded(last_activity: tokio::time::Instant, now: tokio::time::Instant) -> bool {
    now.saturating_duration_since(last_activity) >= WS_PONG_DEADLINE
}

fn websocket_keepalive_ticker() -> tokio::time::Interval {
    let mut ticker = tokio::time::interval_at(
        tokio::time::Instant::now() + WS_KEEPALIVE_INTERVAL,
        WS_KEEPALIVE_INTERVAL,
    );
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ticker
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SecurityFloor {
    #[default]
    PlaintextAllowed,
    E2eeRequired,
}

#[derive(Debug, Clone, Default)]
pub struct RemoteConnectOptions {
    pub candidate_endpoints: Vec<String>,
    pub expected_host_id: Option<String>,
    pub expected_host_pubkey: Option<String>,
    pub security_floor: SecurityFloor,
    pub is_ssh: bool,
    pub active_route_kind: Option<String>,
}

#[derive(Clone)]
struct RemoteCredential(String);

impl std::fmt::Debug for RemoteCredential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RemoteCredential([REDACTED])")
    }
}

#[derive(Clone)]
struct RemoteConnectionState {
    active_base_url: String,
    active_route_kind: String,
    candidate_endpoints: Vec<String>,
    expected_host_id: Option<String>,
    expected_host_pubkey: Option<String>,
    security_floor: SecurityFloor,
    is_ssh: bool,
    e2ee: Option<E2eeClientSession>,
    consecutive_ws_failures: u32,
    connection_epoch: u64,
}

#[derive(Clone)]
enum SubscriptionDelivery {
    HostEvent {
        emitter: HostFamilyEventEmitter,
        window_label: String,
        channel: String,
        event_name: String,
    },
    EventStream {
        on_event: RemoteEventSink,
        request: Value,
    },
}

struct SubscriptionEntry {
    subscription_id: Uuid,
    after_sequence: i64,
    delivery: SubscriptionDelivery,
}

impl SubscriptionEntry {
    fn build_attach_frame(&self) -> Value {
        match &self.delivery {
            SubscriptionDelivery::HostEvent { event_name, .. } => serde_json::json!({
                "type": "attach",
                "request": {
                    "subscription_id": self.subscription_id,
                    "resource": "host_event",
                    "channel": event_name,
                    "after_sequence": self.after_sequence,
                }
            }),
            SubscriptionDelivery::EventStream { request, .. } => {
                let mut req = request.clone();
                if let Some(object) = req.as_object_mut() {
                    object.insert(
                        "subscription_id".to_string(),
                        serde_json::json!(self.subscription_id),
                    );
                    if self.after_sequence > 0 || object.contains_key("after_sequence") {
                        object.insert(
                            "after_sequence".to_string(),
                            serde_json::json!(self.after_sequence),
                        );
                    }
                }
                serde_json::json!({
                    "type": "attach",
                    "request": req,
                })
            }
        }
    }
}

enum MuxCommand {
    Attach(Uuid),
    Detach(Uuid),
    Shutdown,
}

struct MultiplexedConnection {
    subscriptions: Arc<RwLock<HashMap<Uuid, SubscriptionEntry>>>,
    control_tx: Mutex<Option<mpsc::UnboundedSender<MuxCommand>>>,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl MultiplexedConnection {
    fn new() -> Self {
        Self {
            subscriptions: Arc::new(RwLock::new(HashMap::new())),
            control_tx: Mutex::new(None),
            worker: Mutex::new(None),
        }
    }

    async fn ensure_worker(
        &self,
        http_client: reqwest::Client,
        profile: RemoteProfile,
        events: Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
    ) -> mpsc::UnboundedSender<MuxCommand> {
        let mut worker_guard = self.worker.lock().await;
        let mut tx_guard = self.control_tx.lock().await;
        let alive = worker_guard
            .as_ref()
            .is_some_and(|handle| !handle.is_finished());
        if alive && let Some(tx) = tx_guard.as_ref() {
            return tx.clone();
        }
        let (tx, rx) = mpsc::unbounded_channel();
        *tx_guard = Some(tx.clone());
        let subscriptions = Arc::clone(&self.subscriptions);
        let handle = tokio::spawn(async move {
            run_multiplexed_ws_loop(http_client, profile, subscriptions, rx, events).await;
        });
        *worker_guard = Some(handle);
        tx
    }

    async fn register_and_attach(
        &self,
        entry: SubscriptionEntry,
        http_client: reqwest::Client,
        profile: RemoteProfile,
        events: Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
    ) {
        let id = entry.subscription_id;
        self.subscriptions.write().await.insert(id, entry);
        let tx = self.ensure_worker(http_client, profile, events).await;
        let _ = tx.send(MuxCommand::Attach(id));
    }

    async fn detach(&self, subscription_id: Uuid) -> Option<RemoteEventSink> {
        let removed = self.subscriptions.write().await.remove(&subscription_id);
        if let Some(tx) = self.control_tx.lock().await.as_ref() {
            let _ = tx.send(MuxCommand::Detach(subscription_id));
        }
        removed.and_then(|entry| match entry.delivery {
            SubscriptionDelivery::EventStream { on_event, .. } => Some(on_event),
            SubscriptionDelivery::HostEvent { .. } => None,
        })
    }

    async fn shutdown(&self) {
        if let Some(tx) = self.control_tx.lock().await.take() {
            let _ = tx.send(MuxCommand::Shutdown);
        }
        let closed_sinks = drain_event_stream_sinks(&self.subscriptions).await;
        for sink in closed_sinks {
            emit_subscription_closed(&sink);
        }
        if let Some(handle) = self.worker.lock().await.take() {
            let _ = tokio::time::timeout(Duration::from_millis(250), handle).await;
        }
    }
}

#[derive(Clone)]
struct RemoteProfile {
    window_label: String,
    profile_id: String,
    token: RemoteCredential,
    state: Arc<RwLock<RemoteConnectionState>>,
    mux: Arc<MultiplexedConnection>,
}

pub type RemoteEventSink = Arc<dyn Fn(Value) + Send + Sync>;
pub type HostFamilyEventEmitter = Arc<dyn Fn(&str, &str, &Value) + Send + Sync>;

pub(crate) fn is_loopback_base_url(base_url: &str) -> bool {
    Url::parse(base_url).ok().is_some_and(|url| {
        matches!(
            url.host_str().map(str::to_ascii_lowercase).as_deref(),
            Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
        )
    })
}

fn is_relay_base_url(base_url: &str) -> bool {
    Url::parse(base_url)
        .ok()
        .is_some_and(|url| url.path().starts_with("/t/"))
}

fn is_lan_base_url(base_url: &str) -> bool {
    let Ok(url) = Url::parse(base_url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    if lower.ends_with(".local") {
        return true;
    }
    if let Ok(std::net::IpAddr::V4(ipv4)) = lower.parse::<std::net::IpAddr>() {
        return ipv4.is_private() || ipv4.is_link_local();
    }
    false
}

pub(crate) fn classify_route_kind(base_url: &str, is_ssh: bool) -> String {
    if is_ssh && is_loopback_base_url(base_url) {
        return "ssh".to_string();
    }
    if is_relay_base_url(base_url) {
        return "relay".to_string();
    }
    if is_lan_base_url(base_url) {
        return "lan".to_string();
    }
    "direct".to_string()
}

pub(crate) fn requires_e2ee(
    base_url: &str,
    security_floor: SecurityFloor,
    expected_host_pubkey: Option<&str>,
) -> bool {
    is_relay_base_url(base_url)
        || security_floor == SecurityFloor::E2eeRequired
        || expected_host_pubkey
            .map(str::trim)
            .is_some_and(|key| !key.is_empty())
}

async fn handshake_for_origin(
    client: &reqwest::Client,
    origin: &str,
    expected_host_id: Option<String>,
    expected_host_pubkey: Option<String>,
    security_floor: SecurityFloor,
) -> Result<Option<E2eeClientSession>, DesktopError> {
    let must_encrypt = requires_e2ee(origin, security_floor, expected_host_pubkey.as_deref());
    if is_loopback_base_url(origin) && !must_encrypt {
        return Ok(None);
    }
    let options = E2eeHandshakeOptions {
        expected_host_id,
        expected_host_pubkey,
        now_unix_sec: None,
    };
    match crate::host::connectivity::e2ee_client::handshake_with_options(client, origin, options)
        .await
    {
        Ok(session) => Ok(Some(session)),
        Err(error) => {
            if must_encrypt {
                return Err(DesktopError::Internal(format!(
                    "E2EE handshake required and failed closed: {error}"
                )));
            }
            Ok(None)
        }
    }
}

async fn ensure_profile_e2ee(
    client: &reqwest::Client,
    profile: &RemoteProfile,
    force_refresh: bool,
) -> Result<(String, Option<E2eeClientSession>), DesktopError> {
    let snapshot = profile.state.read().await.clone();
    let must_encrypt = requires_e2ee(
        &snapshot.active_base_url,
        snapshot.security_floor,
        snapshot.expected_host_pubkey.as_deref(),
    );
    if is_loopback_base_url(&snapshot.active_base_url) && !must_encrypt {
        return Ok((snapshot.active_base_url, None));
    }
    if !force_refresh && let Some(existing) = snapshot.e2ee {
        return Ok((snapshot.active_base_url, Some(existing)));
    }
    let session = handshake_for_origin(
        client,
        &snapshot.active_base_url,
        snapshot.expected_host_id,
        snapshot.expected_host_pubkey,
        snapshot.security_floor,
    )
    .await?;

    let mut state = profile.state.write().await;
    if state.active_base_url == snapshot.active_base_url {
        if let Some(ref established) = session {
            if established.version == E2eeHandshakeVersion::V2
                && !is_loopback_base_url(&snapshot.active_base_url)
            {
                if state.expected_host_pubkey.is_none()
                    && let Some(ref pubkey) = established.host_identity_pubkey
                {
                    state.expected_host_pubkey = Some(pubkey.clone());
                }
                state.security_floor = SecurityFloor::E2eeRequired;
            }
            state.e2ee = Some(established.clone());
        } else {
            state.e2ee = None;
        }
    }
    Ok((snapshot.active_base_url, session))
}

#[derive(Clone)]
pub struct RemoteDesktopRegistry {
    profiles: Arc<RwLock<HashMap<(String, String), RemoteProfile>>>,
    subscription_owners: Arc<RwLock<HashMap<Uuid, (String, String)>>>,
    events: Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
    client: reqwest::Client,
}

impl RemoteDesktopRegistry {
    pub fn new() -> Result<Self, DesktopError> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        Ok(Self {
            profiles: Arc::new(RwLock::new(HashMap::new())),
            subscription_owners: Arc::new(RwLock::new(HashMap::new())),
            events: Arc::new(StdRwLock::new(None)),
            client: crate::http_client::configured_client_builder()
                .timeout(Duration::from_secs(60))
                .build()
                .map_err(internal)?,
        })
    }

    pub fn attach_event_bus(&self, events: Arc<crate::HostEventBus>) {
        if let Ok(mut guard) = self.events.write() {
            *guard = Some(events);
        }
    }

    pub async fn connect(
        &self,
        window_label: &str,
        profile_id: &str,
        base_url: &str,
        token: String,
    ) -> Result<(), DesktopError> {
        self.connect_with_options(
            window_label,
            profile_id,
            base_url,
            token,
            RemoteConnectOptions::default(),
        )
        .await
    }

    pub async fn connect_with_options(
        &self,
        window_label: &str,
        profile_id: &str,
        base_url: &str,
        token: String,
        options: RemoteConnectOptions,
    ) -> Result<(), DesktopError> {
        if window_label.trim().is_empty() || profile_id.trim().is_empty() {
            return Err(DesktopError::BadRequest(
                "window and profile identifiers are required".to_string(),
            ));
        }
        if token.len() < 32 {
            return Err(DesktopError::BadRequest(
                "remote Server token must contain at least 32 bytes".to_string(),
            ));
        }
        let active_base_url = validate_base_url(base_url)?;
        let mut candidate_endpoints = Vec::new();
        candidate_endpoints.push(active_base_url.clone());
        for raw in options.candidate_endpoints {
            if let Ok(clean) = validate_base_url(&raw)
                && !candidate_endpoints.contains(&clean)
            {
                candidate_endpoints.push(clean);
            }
        }
        let expected_host_id = options
            .expected_host_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let expected_host_pubkey = options
            .expected_host_pubkey
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let security_floor = if expected_host_pubkey.is_some()
            || is_relay_base_url(&active_base_url)
        {
            SecurityFloor::E2eeRequired
        } else {
            options.security_floor
        };
        let active_route_kind = options
            .active_route_kind
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| classify_route_kind(&active_base_url, options.is_ssh));

        let key = (window_label.to_string(), profile_id.to_string());
        let previous = self.profiles.write().await.insert(
            key.clone(),
            RemoteProfile {
                window_label: window_label.to_string(),
                profile_id: profile_id.to_string(),
                token: RemoteCredential(token),
                state: Arc::new(RwLock::new(RemoteConnectionState {
                    active_base_url,
                    active_route_kind,
                    candidate_endpoints,
                    expected_host_id,
                    expected_host_pubkey,
                    security_floor,
                    is_ssh: options.is_ssh,
                    e2ee: None,
                    consecutive_ws_failures: 0,
                    connection_epoch: 0,
                })),
                mux: Arc::new(MultiplexedConnection::new()),
            },
        );
        if let Some(old_profile) = previous {
            self.subscription_owners
                .write()
                .await
                .retain(|_, owner| owner != &key);
            old_profile.mux.shutdown().await;
        }
        Ok(())
    }

    pub async fn disconnect(&self, window_label: &str, profile_id: &str) {
        let key = (window_label.to_string(), profile_id.to_string());
        let removed = self.profiles.write().await.remove(&key);
        self.subscription_owners
            .write()
            .await
            .retain(|_, owner| owner != &key);
        if let Some(profile) = removed {
            profile.mux.shutdown().await;
        }
    }

    pub async fn disconnect_window(&self, window_label: &str) {
        let removed = {
            let mut profiles = self.profiles.write().await;
            let keys = profiles
                .keys()
                .filter(|(connected_window, _)| connected_window == window_label)
                .cloned()
                .collect::<Vec<_>>();
            keys.into_iter()
                .filter_map(|key| profiles.remove(&key))
                .collect::<Vec<_>>()
        };
        self.subscription_owners
            .write()
            .await
            .retain(|_, (owner_window, _)| owner_window != window_label);
        for profile in removed {
            profile.mux.shutdown().await;
        }
    }

    pub async fn cancel_subscription(&self, subscription_id: Uuid) {
        let owner = self
            .subscription_owners
            .write()
            .await
            .remove(&subscription_id);
        let profile = if let Some(key) = owner {
            self.profiles.read().await.get(&key).cloned()
        } else {
            None
        };
        if let Some(profile) = profile
            && let Some(sink) = profile.mux.detach(subscription_id).await
        {
            emit_subscription_closed(&sink);
        }
    }

    pub async fn active_e2ee_session(
        &self,
        window_label: &str,
        profile_id: &str,
    ) -> Option<E2eeClientSession> {
        let profile = self.profile(window_label, profile_id).await.ok()?;
        profile.state.read().await.e2ee.clone()
    }

    pub async fn active_route_info(
        &self,
        window_label: &str,
        profile_id: &str,
    ) -> Option<(String, String, u64)> {
        let profile = self.profile(window_label, profile_id).await.ok()?;
        let guard = profile.state.read().await;
        Some((
            guard.active_base_url.clone(),
            guard.active_route_kind.clone(),
            guard.connection_epoch,
        ))
    }

    async fn profile(
        &self,
        window_label: &str,
        profile_id: &str,
    ) -> Result<RemoteProfile, DesktopError> {
        let profiles = self.profiles.read().await;
        if let Some(profile) = profiles.get(&(window_label.to_string(), profile_id.to_string())) {
            return Ok(profile.clone());
        }
        if let Some(host_window) = window_label
            .strip_prefix("settings-")
            .filter(|rest| rest.starts_with("host-") && rest.len() > "host-".len())
            && let Some(profile) = profiles.get(&(host_window.to_string(), profile_id.to_string()))
        {
            return Ok(profile.clone());
        }
        Err(DesktopError::NotFound(
            "remote Server profile not connected".to_string(),
        ))
    }

    async fn send_authed_request(
        &self,
        profile: &RemoteProfile,
        method: reqwest::Method,
        path: &str,
        body_json: Option<&Value>,
    ) -> Result<(reqwest::StatusCode, Vec<u8>), DesktopError> {
        let (status, bytes, _) =
            send_authed_request_with_client(&self.client, profile, method, path, body_json).await?;
        Ok((status, bytes))
    }

    pub async fn call(
        &self,
        window_label: &str,
        profile_id: &str,
        command: &str,
        args: Value,
        operation_id: Option<OperationId>,
    ) -> Result<Value, DesktopError> {
        if command.is_empty()
            || !command.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'_' | b'-' | b'.')
            })
        {
            return Err(DesktopError::BadRequest(
                "remote command identifier is invalid".to_string(),
            ));
        }
        let profile = self.profile(window_label, profile_id).await?;
        let payload = serde_json::json!({
            "operation_id": operation_id.unwrap_or_default(),
            "args": args,
        });
        let (status, body) = self
            .send_authed_request(
                &profile,
                reqwest::Method::POST,
                &format!("/api/v1/call/{command}"),
                Some(&payload),
            )
            .await?;
        decode_command_bytes(status, &body)
    }

    pub async fn capabilities(
        &self,
        window_label: &str,
        profile_id: &str,
    ) -> Result<ServerCapabilities, DesktopError> {
        let profile = self.profile(window_label, profile_id).await?;
        let (status, body) = self
            .send_authed_request(&profile, reqwest::Method::GET, "/api/v1/capabilities", None)
            .await?;
        if status.is_success() {
            return serde_json::from_slice(&body).map_err(internal);
        }
        Err(remote_error_from_bytes(status, &body))
    }

    pub async fn listen_host_event(
        &self,
        emitter: HostFamilyEventEmitter,
        window_label: &str,
        profile_id: &str,
        event: String,
        subscription_id: Uuid,
    ) -> Result<Uuid, DesktopError> {
        let profile = self.profile(window_label, profile_id).await?;
        let channel = format!("remote-desktop:{profile_id}:{event}");
        let owner = (profile.window_label.clone(), profile.profile_id.clone());
        self.subscription_owners
            .write()
            .await
            .insert(subscription_id, owner);
        let entry = SubscriptionEntry {
            subscription_id,
            after_sequence: 0,
            delivery: SubscriptionDelivery::HostEvent {
                emitter,
                window_label: window_label.to_string(),
                channel,
                event_name: event,
            },
        };
        profile
            .mux
            .register_and_attach(entry, self.client.clone(), profile.clone(), self.events.clone())
            .await;
        Ok(subscription_id)
    }

    pub async fn subscribe_events(
        &self,
        window_label: &str,
        profile_id: &str,
        request: serde_json::Value,
        on_event: RemoteEventSink,
        subscription_id: Uuid,
    ) -> Result<Uuid, DesktopError> {
        let profile = self.profile(window_label, profile_id).await?;
        let initial_after = request
            .get("after_sequence")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let owner = (profile.window_label.clone(), profile.profile_id.clone());
        self.subscription_owners
            .write()
            .await
            .insert(subscription_id, owner);
        let entry = SubscriptionEntry {
            subscription_id,
            after_sequence: initial_after,
            delivery: SubscriptionDelivery::EventStream { on_event, request },
        };
        profile
            .mux
            .register_and_attach(entry, self.client.clone(), profile.clone(), self.events.clone())
            .await;
        Ok(subscription_id)
    }
}

async fn send_authed_request_with_client(
    client: &reqwest::Client,
    profile: &RemoteProfile,
    method: reqwest::Method,
    path: &str,
    body_json: Option<&Value>,
) -> Result<(reqwest::StatusCode, Vec<u8>, Option<E2eeClientSession>), DesktopError> {
    let plain_body = body_json
        .map(serde_json::to_vec)
        .transpose()
        .map_err(internal)?;

    for attempt in 0..2 {
        let (base_url, session) = ensure_profile_e2ee(client, profile, attempt > 0).await?;
        let url = format!("{base_url}{path}");
        let mut req = client
            .request(method.clone(), &url)
            .header("x-dimo-protocol-version", remote_protocol::PROTOCOL_VERSION);

        if let Some(ref session) = session {
            let enc_headers = crate::host::connectivity::e2ee_client::build_encrypted_headers(
                session,
                Some(&profile.token.0),
            )
            .map_err(internal)?;
            req = req.headers(enc_headers);
            if let Some(ref plain) = plain_body {
                let encrypted =
                    crate::host::connectivity::e2ee_client::encrypt_request_body(session, plain)
                        .map_err(internal)?;
                req = req.body(encrypted);
            }
        } else {
            req = req.bearer_auth(&profile.token.0);
            if let Some(ref plain) = plain_body {
                req = req
                    .header("content-type", "application/json")
                    .body(plain.clone());
            }
        }

        let response = req.send().await.map_err(internal)?;
        let status = response.status();
        if status == reqwest::StatusCode::PRECONDITION_FAILED
            && attempt == 0
            && session.is_some()
        {
            profile.state.write().await.e2ee = None;
            continue;
        }
        let resp_headers = response.headers().clone();
        let raw = response.bytes().await.map_err(internal)?;
        let decoded = if let Some(ref session) = session {
            crate::host::connectivity::e2ee_client::decrypt_response_bytes(
                session,
                &resp_headers,
                &raw,
            )
            .map_err(internal)?
        } else {
            raw.to_vec()
        };
        return Ok((status, decoded, session));
    }

    Err(DesktopError::Internal(
        "remote Server E2EE session re-key failed".to_string(),
    ))
}

enum WsConnectError {
    Unauthorized(String),
    Retryable(String),
}

async fn acquire_ws_auth_protocol(
    client: &reqwest::Client,
    profile: &RemoteProfile,
    force_e2ee_refresh: bool,
) -> Result<(String, String, Option<E2eeClientSession>), WsConnectError> {
    if force_e2ee_refresh {
        profile.state.write().await.e2ee = None;
    }

    for attempt in 0..2 {
        let (base_url, session) = ensure_profile_e2ee(client, profile, attempt > 0)
            .await
            .map_err(|e| WsConnectError::Retryable(e.to_string()))?;
        let ticket_body = match &session {
            Some(s) => serde_json::json!({ "e2ee_session_id": s.session_id }),
            None => serde_json::json!({}),
        };
        let plain_body = serde_json::to_vec(&ticket_body)
            .map_err(|e| WsConnectError::Retryable(e.to_string()))?;
        let url = format!("{base_url}/api/v1/auth/ws-ticket");
        let mut req = client
            .post(&url)
            .header("x-dimo-protocol-version", remote_protocol::PROTOCOL_VERSION);

        if let Some(ref s) = session {
            let enc_headers = crate::host::connectivity::e2ee_client::build_encrypted_headers(
                s,
                Some(&profile.token.0),
            )
            .map_err(WsConnectError::Retryable)?;
            let encrypted =
                crate::host::connectivity::e2ee_client::encrypt_request_body(s, &plain_body)
                    .map_err(WsConnectError::Retryable)?;
            req = req.headers(enc_headers).body(encrypted);
        } else {
            req = req
                .bearer_auth(&profile.token.0)
                .header("content-type", "application/json")
                .body(plain_body);
        }

        let response = req
            .send()
            .await
            .map_err(|e| WsConnectError::Retryable(format!("ws-ticket request failed: {e}")))?;
        let status = response.status();
        if status == reqwest::StatusCode::PRECONDITION_FAILED
            && attempt == 0
            && session.is_some()
        {
            profile.state.write().await.e2ee = None;
            continue;
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(WsConnectError::Unauthorized(format!(
                "ws-ticket authentication rejected with HTTP {}",
                status.as_u16()
            )));
        }
        if status == reqwest::StatusCode::NOT_FOUND
            || status == reqwest::StatusCode::METHOD_NOT_ALLOWED
        {
            return Ok((base_url, token_protocol(&profile.token.0), session));
        }
        if !status.is_success() {
            return Err(WsConnectError::Retryable(format!(
                "ws-ticket endpoint returned HTTP {}",
                status.as_u16()
            )));
        }
        let resp_headers = response.headers().clone();
        let raw = response
            .bytes()
            .await
            .map_err(|e| WsConnectError::Retryable(e.to_string()))?;
        let decoded = if let Some(ref s) = session {
            crate::host::connectivity::e2ee_client::decrypt_response_bytes(s, &resp_headers, &raw)
                .map_err(WsConnectError::Retryable)?
        } else {
            raw.to_vec()
        };
        let issued = serde_json::from_slice::<crate::ws_ticket::IssuedWsTicket>(&decoded)
            .map_err(|e| WsConnectError::Retryable(format!("invalid ws-ticket response: {e}")))?;
        if issued.ticket.trim().is_empty() {
            return Err(WsConnectError::Retryable(
                "ws-ticket response returned empty ticket".to_string(),
            ));
        }
        return Ok((
            base_url,
            format!("dimo.ticket.{}", issued.ticket.trim()),
            session,
        ));
    }

    Err(WsConnectError::Retryable(
        "ws-ticket E2EE re-key exhausted".to_string(),
    ))
}

async fn connect_remote_socket(
    client: &reqwest::Client,
    profile: &RemoteProfile,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        Option<E2eeClientSession>,
    ),
    WsConnectError,
> {
    use tokio_tungstenite::tungstenite::{Error as WsError, client::IntoClientRequest, http::HeaderValue};

    for attempt in 0..2 {
        let (base_url, auth_proto, e2ee) =
            acquire_ws_auth_protocol(client, profile, attempt > 0).await?;
        let mut request = websocket_url(&base_url)
            .into_client_request()
            .map_err(|e| WsConnectError::Retryable(e.to_string()))?;
        let protocol = match &e2ee {
            Some(session) => format!(
                "dimo.v1, {auth_proto}, {}",
                crate::host::connectivity::e2ee_client::ws_e2ee_subprotocol(session)
            ),
            None => format!("dimo.v1, {auth_proto}"),
        };
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&protocol)
                .map_err(|e| WsConnectError::Retryable(e.to_string()))?,
        );
        match tokio_tungstenite::connect_async(request).await {
            Ok((stream, _)) => return Ok((stream, e2ee)),
            Err(WsError::Http(resp)) if resp.status().as_u16() == 401 || resp.status().as_u16() == 403 => {
                return Err(WsConnectError::Unauthorized(format!(
                    "WebSocket upgrade rejected with HTTP {}",
                    resp.status().as_u16()
                )));
            }
            Err(WsError::Http(resp))
                if resp.status().as_u16() == 412 && attempt == 0 && e2ee.is_some() =>
            {
                profile.state.write().await.e2ee = None;
                continue;
            }
            Err(error) => {
                return Err(WsConnectError::Retryable(format!(
                    "WebSocket connect failed: {error}"
                )));
            }
        }
    }

    Err(WsConnectError::Retryable(
        "WebSocket E2EE session re-key failed".to_string(),
    ))
}

#[derive(Deserialize)]
struct FailoverHealthBody {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    host_id: Option<String>,
}

fn failover_probe_delay(origin: &str, current_active: &str) -> Duration {
    if origin == current_active {
        return Duration::from_millis(450);
    }
    if is_relay_base_url(origin) {
        return Duration::from_millis(300);
    }
    if is_lan_base_url(origin) || is_loopback_base_url(origin) {
        return Duration::ZERO;
    }
    Duration::from_millis(150)
}

fn filter_failover_candidates(
    candidates: &[String],
    expected_host_id: Option<&str>,
    is_ssh: bool,
) -> Vec<String> {
    let filter_loopback = !is_ssh && expected_host_id.is_some();
    candidates
        .iter()
        .filter(|origin| !(filter_loopback && is_loopback_base_url(origin)))
        .cloned()
        .collect()
}

async fn try_failover_route(
    client: &reqwest::Client,
    profile: &RemoteProfile,
    events: &Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
) -> bool {
    let snapshot = profile.state.read().await.clone();
    if snapshot.consecutive_ws_failures < FAILOVER_TRIGGER_FAILURES
        || snapshot.candidate_endpoints.len() <= 1
    {
        return false;
    }

    let candidates = filter_failover_candidates(
        &snapshot.candidate_endpoints,
        snapshot.expected_host_id.as_deref(),
        snapshot.is_ssh,
    );
    if candidates.is_empty() {
        return false;
    }

    let mut set = tokio::task::JoinSet::new();
    for origin in candidates {
        let http = client.clone();
        let delay = failover_probe_delay(&origin, &snapshot.active_base_url);
        let expected_host_id = snapshot.expected_host_id.clone();
        set.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let url = format!("{origin}/health");
            let resp = http
                .get(&url)
                .timeout(FAILOVER_PROBE_TIMEOUT)
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                crate::http_client::drain_response_body(resp).await;
                return None;
            }
            let body = resp.json::<FailoverHealthBody>().await.ok()?;
            let ok = body.status.as_deref() == Some("ok") || body.ok == Some(true);
            if !ok {
                return None;
            }
            if let Some(ref want) = expected_host_id
                && body.host_id.as_deref().map(str::trim) != Some(want.as_str())
            {
                return None;
            }
            Some(origin)
        });
    }

    while let Some(joined) = set.join_next().await {
        let Ok(Some(selected_origin)) = joined else {
            continue;
        };
        let new_e2ee = match handshake_for_origin(
            client,
            &selected_origin,
            snapshot.expected_host_id.clone(),
            snapshot.expected_host_pubkey.clone(),
            snapshot.security_floor,
        )
        .await
        {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(
                    origin = %selected_origin,
                    %error,
                    "active route failover rejected endpoint that failed E2EE verification"
                );
                continue;
            }
        };

        set.abort_all();
        let new_route_kind = classify_route_kind(&selected_origin, snapshot.is_ssh);
        let (previous_base_url, previous_route_kind, epoch) = {
            let mut state = profile.state.write().await;
            let prev_url = state.active_base_url.clone();
            let prev_kind = state.active_route_kind.clone();
            state.active_base_url = selected_origin.clone();
            state.active_route_kind = new_route_kind.clone();
            if let Some(ref session) = new_e2ee
                && session.version == E2eeHandshakeVersion::V2
                && !is_loopback_base_url(&selected_origin)
            {
                if state.expected_host_pubkey.is_none()
                    && let Some(ref pubkey) = session.host_identity_pubkey
                {
                    state.expected_host_pubkey = Some(pubkey.clone());
                }
                state.security_floor = SecurityFloor::E2eeRequired;
            }
            state.e2ee = new_e2ee;
            state.consecutive_ws_failures = 0;
            (prev_url, prev_kind, state.connection_epoch)
        };

        if previous_base_url != selected_origin || previous_route_kind != new_route_kind {
            emit_route_changed(
                events,
                &profile.window_label,
                &profile.profile_id,
                snapshot.expected_host_id.as_deref(),
                &previous_base_url,
                &selected_origin,
                &previous_route_kind,
                &new_route_kind,
                epoch,
            );
        }
        return true;
    }

    false
}

#[allow(clippy::too_many_arguments)]
fn emit_route_changed(
    events: &Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
    window_label: &str,
    profile_id: &str,
    host_id: Option<&str>,
    previous_base_url: &str,
    base_url: &str,
    previous_route_kind: &str,
    route_kind: &str,
    connection_epoch: u64,
) {
    let bus = events.read().ok().and_then(|guard| guard.clone());
    if let Some(bus) = bus {
        bus.emit(
            HOST_CLIENT_ROUTE_CHANGED,
            serde_json::json!({
                "windowLabel": window_label,
                "profileId": profile_id,
                "hostId": host_id,
                "previousBaseUrl": previous_base_url,
                "baseUrl": base_url,
                "previousRouteKind": previous_route_kind,
                "routeKind": route_kind,
                "connectionEpoch": connection_epoch,
            }),
        );
    }
}

fn emit_subscription_closed(on_event: &RemoteEventSink) {
    on_event(serde_json::json!({
        "kind": "subscription_closed",
        "payload": null,
        "sequence": 0,
    }));
}

async fn drain_event_stream_sinks(
    subscriptions: &Arc<RwLock<HashMap<Uuid, SubscriptionEntry>>>,
) -> Vec<RemoteEventSink> {
    let mut guard = subscriptions.write().await;
    let mut sinks = Vec::new();
    for (_, entry) in guard.drain() {
        if let SubscriptionDelivery::EventStream { on_event, .. } = entry.delivery {
            sinks.push(on_event);
        }
    }
    sinks
}

async fn run_multiplexed_ws_loop(
    http_client: reqwest::Client,
    profile: RemoteProfile,
    subscriptions: Arc<RwLock<HashMap<Uuid, SubscriptionEntry>>>,
    mut control_rx: mpsc::UnboundedReceiver<MuxCommand>,
    events: Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
) {
    let mut backoff_ms: u64 = WS_INITIAL_BACKOFF_MS;

    loop {
        if subscriptions.read().await.is_empty() {
            match control_rx.recv().await {
                Some(MuxCommand::Attach(_)) | Some(MuxCommand::Detach(_)) => continue,
                Some(MuxCommand::Shutdown) | None => return,
            }
        }

        let (mut stream, e2ee) = match connect_remote_socket(&http_client, &profile).await {
            Ok(pair) => {
                {
                    let mut state = profile.state.write().await;
                    state.connection_epoch = state.connection_epoch.saturating_add(1);
                    state.consecutive_ws_failures = 0;
                }
                backoff_ms = WS_INITIAL_BACKOFF_MS;
                pair
            }
            Err(WsConnectError::Unauthorized(reason)) => {
                tracing::warn!(%reason, "remote desktop multiplexed WS unauthorized");
                let sinks = drain_event_stream_sinks(&subscriptions).await;
                for sink in sinks {
                    sink(serde_json::json!({
                        "kind": "subscription_error",
                        "payload": { "code": "unauthorized", "message": reason },
                        "sequence": 0,
                    }));
                    emit_subscription_closed(&sink);
                }
                return;
            }
            Err(WsConnectError::Retryable(reason)) => {
                tracing::debug!(%reason, "remote desktop multiplexed WS connect failed");
                {
                    let mut state = profile.state.write().await;
                    state.e2ee = None;
                    state.consecutive_ws_failures = state.consecutive_ws_failures.saturating_add(1);
                }
                if try_failover_route(&http_client, &profile, &events).await {
                    backoff_ms = WS_INITIAL_BACKOFF_MS;
                    continue;
                }
                if sleep_or_shutdown(&mut control_rx, backoff_ms).await {
                    return;
                }
                backoff_ms = (backoff_ms * 2).min(WS_MAX_BACKOFF_MS);
                continue;
            }
        };

        let mut attached_ids = HashSet::new();
        let initial_attaches: Vec<(Uuid, Value)> = {
            let guard = subscriptions.read().await;
            guard
                .values()
                .map(|entry| (entry.subscription_id, entry.build_attach_frame()))
                .collect()
        };

        let mut send_failed = false;
        for (id, attach_frame) in initial_attaches {
            let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &attach_frame.to_string()) else {
                send_failed = true;
                break;
            };
            if stream.send(Message::Text(wire.into())).await.is_err() {
                send_failed = true;
                break;
            }
            attached_ids.insert(id);
        }

        if send_failed {
            {
                let mut state = profile.state.write().await;
                state.e2ee = None;
                state.consecutive_ws_failures = state.consecutive_ws_failures.saturating_add(1);
            }
            if try_failover_route(&http_client, &profile, &events).await {
                backoff_ms = WS_INITIAL_BACKOFF_MS;
                continue;
            }
            if sleep_or_shutdown(&mut control_rx, backoff_ms).await {
                return;
            }
            backoff_ms = (backoff_ms * 2).min(WS_MAX_BACKOFF_MS);
            continue;
        }

        let mut keepalive = websocket_keepalive_ticker();
        let mut last_pong = tokio::time::Instant::now();
        let mut auth_revoked = false;

        loop {
            tokio::select! {
                cmd = control_rx.recv() => {
                    match cmd {
                        Some(MuxCommand::Attach(id)) => {
                            if attached_ids.contains(&id) {
                                continue;
                            }
                            let maybe_frame = {
                                let guard = subscriptions.read().await;
                                guard.get(&id).map(SubscriptionEntry::build_attach_frame)
                            };
                            if let Some(frame) = maybe_frame {
                                let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &frame.to_string()) else {
                                    break;
                                };
                                if stream.send(Message::Text(wire.into())).await.is_err() {
                                    break;
                                }
                                attached_ids.insert(id);
                            }
                        }
                        Some(MuxCommand::Detach(id)) => {
                            if attached_ids.remove(&id) {
                                let detach = serde_json::json!({
                                    "type": "detach",
                                    "subscription_id": id,
                                });
                                if let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &detach.to_string()) {
                                    let _ = stream.send(Message::Text(wire.into())).await;
                                }
                            }
                        }
                        Some(MuxCommand::Shutdown) | None => {
                            for id in attached_ids.drain() {
                                let detach = serde_json::json!({
                                    "type": "detach",
                                    "subscription_id": id,
                                });
                                if let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &detach.to_string()) {
                                    let _ = stream.send(Message::Text(wire.into())).await;
                                }
                            }
                            let _ = stream.close(None).await;
                            let sinks = drain_event_stream_sinks(&subscriptions).await;
                            for sink in sinks {
                                emit_subscription_closed(&sink);
                            }
                            return;
                        }
                    }
                }
                _ = keepalive.tick() => {
                    if pong_deadline_exceeded(last_pong, tokio::time::Instant::now()) {
                        tracing::warn!("remote desktop multiplexed WS pong deadline exceeded; reconnecting");
                        let _ = stream.close(None).await;
                        break;
                    }
                    if stream.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
                frame = stream.next() => {
                    let Some(frame) = frame else { break };
                    let Ok(frame) = frame else { break };
                    match frame {
                        Message::Close(_) => break,
                        Message::Ping(payload) => {
                            last_pong = tokio::time::Instant::now();
                            if stream.send(Message::Pong(payload)).await.is_err() {
                                break;
                            }
                        }
                        Message::Pong(_) => {
                            last_pong = tokio::time::Instant::now();
                        }
                        Message::Text(text) => {
                            last_pong = tokio::time::Instant::now();
                            let Some(plain) = decode_ws_frame(e2ee.as_ref(), &text) else {
                                continue;
                            };
                            let Ok(value) = serde_json::from_str::<Value>(&plain) else {
                                continue;
                            };
                            let action = dispatch_incoming_frame(&subscriptions, &value).await;
                            match action {
                                IncomingFrameAction::Continue => {}
                                IncomingFrameAction::ReattachHostEvent(id, frame) => {
                                    if let Ok(wire) = encode_ws_frame(e2ee.as_ref(), &frame.to_string())
                                        && stream.send(Message::Text(wire.into())).await.is_err()
                                    {
                                        break;
                                    }
                                    attached_ids.insert(id);
                                }
                                IncomingFrameAction::RemovedSubscription(id) => {
                                    attached_ids.remove(&id);
                                }
                                IncomingFrameAction::AuthRevoked => {
                                    auth_revoked = true;
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if auth_revoked {
            let sinks = drain_event_stream_sinks(&subscriptions).await;
            for sink in sinks {
                emit_subscription_closed(&sink);
            }
            return;
        }

        if subscriptions.read().await.is_empty() {
            continue;
        }

        {
            let mut state = profile.state.write().await;
            state.e2ee = None;
            state.consecutive_ws_failures = state.consecutive_ws_failures.saturating_add(1);
        }
        if try_failover_route(&http_client, &profile, &events).await {
            backoff_ms = WS_INITIAL_BACKOFF_MS;
            continue;
        }
        if sleep_or_shutdown(&mut control_rx, backoff_ms).await {
            return;
        }
        backoff_ms = (backoff_ms * 2).min(WS_MAX_BACKOFF_MS);
    }
}

async fn sleep_or_shutdown(
    control_rx: &mut mpsc::UnboundedReceiver<MuxCommand>,
    delay_ms: u64,
) -> bool {
    let sleep = tokio::time::sleep(Duration::from_millis(delay_ms));
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            _ = &mut sleep => return false,
            cmd = control_rx.recv() => {
                match cmd {
                    Some(MuxCommand::Shutdown) | None => return true,
                    Some(MuxCommand::Attach(_)) | Some(MuxCommand::Detach(_)) => {}
                }
            }
        }
    }
}

enum IncomingFrameAction {
    Continue,
    ReattachHostEvent(Uuid, Value),
    RemovedSubscription(Uuid),
    AuthRevoked,
}

async fn dispatch_incoming_frame(
    subscriptions: &Arc<RwLock<HashMap<Uuid, SubscriptionEntry>>>,
    value: &Value,
) -> IncomingFrameAction {
    let msg_type = value.get("type").and_then(Value::as_str).unwrap_or("");
    let subscription_id = value
        .get("subscription_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());

    match msg_type {
        "event" => {
            let Some(id) = subscription_id else {
                return IncomingFrameAction::Continue;
            };
            let seq = value.pointer("/event/sequence").and_then(Value::as_i64);
            let delivery = {
                let mut guard = subscriptions.write().await;
                if let Some(entry) = guard.get_mut(&id) {
                    if let Some(seq) = seq {
                        entry.after_sequence = entry.after_sequence.max(seq);
                    }
                    Some(entry.delivery.clone())
                } else {
                    None
                }
            };
            if let Some(delivery) = delivery {
                match delivery {
                    SubscriptionDelivery::HostEvent {
                        emitter,
                        window_label,
                        channel,
                        ..
                    } => {
                        if let Some(payload) = value.pointer("/event/payload") {
                            emitter(&window_label, &channel, payload);
                        }
                    }
                    SubscriptionDelivery::EventStream { on_event, .. } => {
                        if let Some(event) = value.get("event") {
                            on_event(event.clone());
                        }
                    }
                }
            }
            IncomingFrameAction::Continue
        }
        "snapshot" => {
            let Some(id) = subscription_id else {
                return IncomingFrameAction::Continue;
            };
            let seq = value
                .pointer("/snapshot/through_sequence")
                .and_then(Value::as_i64);
            let delivery = {
                let mut guard = subscriptions.write().await;
                if let Some(entry) = guard.get_mut(&id) {
                    if let Some(seq) = seq {
                        entry.after_sequence = entry.after_sequence.max(seq);
                    }
                    Some(entry.delivery.clone())
                } else {
                    None
                }
            };
            if let Some(delivery) = delivery {
                match delivery {
                    SubscriptionDelivery::HostEvent {
                        emitter,
                        window_label,
                        channel,
                        ..
                    } => {
                        if let Some(payload) = value.pointer("/snapshot/payload") {
                            emitter(&window_label, &channel, payload);
                        }
                    }
                    SubscriptionDelivery::EventStream { on_event, .. } => {
                        if let Some(snapshot) = value.get("snapshot") {
                            on_event(serde_json::json!({
                                "kind": "subscription_snapshot",
                                "payload": snapshot.get("payload"),
                                "sequence": snapshot.get("through_sequence"),
                            }));
                        }
                    }
                }
            }
            IncomingFrameAction::Continue
        }
        "error" => {
            let code = value
                .pointer("/error/code")
                .and_then(Value::as_str)
                .unwrap_or("");
            let non_retriable = matches!(
                code,
                "unauthorized" | "forbidden" | "not_found" | "bad_request"
            );
            let Some(id) = subscription_id else {
                if code == "unauthorized" {
                    return IncomingFrameAction::AuthRevoked;
                }
                return IncomingFrameAction::Continue;
            };
            let delivery = {
                let mut guard = subscriptions.write().await;
                if non_retriable {
                    guard.remove(&id).map(|e| e.delivery)
                } else {
                    guard.get(&id).map(|e| e.delivery.clone())
                }
            };
            if let Some(SubscriptionDelivery::EventStream { on_event, .. }) = delivery {
                if let Some(error) = value.get("error") {
                    on_event(serde_json::json!({
                        "kind": "subscription_error",
                        "payload": error,
                        "sequence": 0,
                    }));
                }
                if non_retriable {
                    emit_subscription_closed(&on_event);
                }
            }
            if non_retriable {
                IncomingFrameAction::RemovedSubscription(id)
            } else {
                IncomingFrameAction::Continue
            }
        }
        "detached" => {
            let Some(id) = subscription_id else {
                return IncomingFrameAction::Continue;
            };
            let mut guard = subscriptions.write().await;
            let is_host_event = matches!(
                guard.get(&id).map(|e| &e.delivery),
                Some(SubscriptionDelivery::HostEvent { .. })
            );
            if is_host_event {
                if let Some(entry) = guard.get(&id) {
                    let frame = entry.build_attach_frame();
                    return IncomingFrameAction::ReattachHostEvent(id, frame);
                }
                return IncomingFrameAction::Continue;
            }
            let removed = guard.remove(&id);
            drop(guard);
            if let Some(SubscriptionEntry {
                delivery: SubscriptionDelivery::EventStream { on_event, .. },
                ..
            }) = removed
            {
                emit_subscription_closed(&on_event);
            }
            IncomingFrameAction::RemovedSubscription(id)
        }
        _ => IncomingFrameAction::Continue,
    }
}

fn decode_command_bytes(status: reqwest::StatusCode, body: &[u8]) -> Result<Value, DesktopError> {
    if status.is_success() {
        return serde_json::from_slice::<CommandResponse<Value>>(body)
            .map(|response| response.data)
            .map_err(internal);
    }
    Err(remote_error_from_bytes(status, body))
}

fn remote_error_from_bytes(status: reqwest::StatusCode, body: &[u8]) -> DesktopError {
    match serde_json::from_slice::<ErrorEnvelope>(body) {
        Ok(envelope) => DesktopError::BadRequest(format!(
            "remote Server rejected the request ({status}): {}",
            envelope.message
        )),
        Err(_) => DesktopError::Internal(format!("remote Server returned HTTP {status}")),
    }
}

pub(crate) fn validate_base_url(value: &str) -> Result<String, DesktopError> {
    crate::host::connectivity::validate_remote_base_url(value).map_err(DesktopError::BadRequest)
}

fn internal(error: impl std::fmt::Display) -> DesktopError {
    DesktopError::Internal(error.to_string())
}

fn websocket_url(base_url: &str) -> String {
    format!("{}/api/v1/ws", base_url.replacen("http", "ws", 1))
}

fn token_protocol(token: &str) -> String {
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    format!("dimo.token.{}", URL_SAFE_NO_PAD.encode(token.as_bytes()))
}

fn encode_ws_frame(
    e2ee: Option<&E2eeClientSession>,
    plain: &str,
) -> Result<String, DesktopError> {
    match e2ee {
        Some(session) => crate::host::connectivity::e2ee_client::encrypt_ws_text(session, plain)
            .map_err(internal),
        None => Ok(plain.to_string()),
    }
}

fn decode_ws_frame(e2ee: Option<&E2eeClientSession>, wire: &str) -> Option<String> {
    match e2ee {
        Some(session) => {
            crate::host::connectivity::e2ee_client::decrypt_ws_text(session, wire).ok()
        }
        None => Some(wire.to_string()),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDesktopProfileInput {
    pub profile_id: String,
    pub base_url: String,
    pub token: String,
    #[serde(default)]
    pub endpoints: Vec<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub host_identity_pubkey: Option<String>,
    #[serde(default)]
    pub security_floor: Option<SecurityFloor>,
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{
        Json, Router,
        extract::{
            Request, WebSocketUpgrade,
            ws::{Message as AxumWsMessage, WebSocket},
        },
        http::{HeaderMap, StatusCode, header},
        response::IntoResponse,
        routing::{get, post},
    };
    use futures::{SinkExt, StreamExt};
    use remote_protocol::{CommandResponse, OperationId};
    use tokio::sync::{Mutex, mpsc};
    use uuid::Uuid;

    use super::{
        HOST_CLIENT_ROUTE_CHANGED, RemoteConnectOptions, RemoteCredential, RemoteDesktopRegistry,
        SecurityFloor, filter_failover_candidates, validate_base_url,
    };

    #[test]
    fn remote_server_urls_accept_http_or_https_origins() {
        assert!(validate_base_url("https://server.example").is_ok());
        assert!(validate_base_url("http://127.0.0.1:17891").is_ok());
        assert!(validate_base_url("http://192.168.1.20:17891").is_ok());
        assert!(validate_base_url("http://studio.local:17891").is_ok());
        assert!(validate_base_url("http://[::1]:17891").is_ok());
        assert!(validate_base_url("http://10.8.0.2:17891").is_ok());
        assert_eq!(
            validate_base_url("http://203.0.113.10:13630").expect("tunnel origin"),
            "http://203.0.113.10:13630"
        );
        assert_eq!(
            validate_base_url("http://47.109.140.92:13630").expect("tunnel origin"),
            "http://47.109.140.92:13630"
        );
        assert_eq!(
            validate_base_url("https://relay.dimo-ai.com/t/host-abc123/").expect("relay origin"),
            "https://relay.dimo-ai.com/t/host-abc123"
        );
        assert_eq!(
            validate_base_url("https://my.example.com/dimo/").expect("reverse proxy subpath"),
            "https://my.example.com/dimo"
        );
        assert!(validate_base_url("https://203.0.113.10").is_ok());
        assert!(validate_base_url("ftp://server.example").is_err());
        assert!(validate_base_url("https://user@server.example").is_err());
        assert!(validate_base_url("https://server.example/a/../b").is_err());
        assert!(validate_base_url("https://server.example/dimo?q=1").is_err());
        assert!(validate_base_url("https://server.example/dimo#frag").is_err());
    }

    #[test]
    fn failover_filter_excludes_loopback_for_non_ssh_remote_hosts() {
        let candidates = vec![
            "http://127.0.0.1:17891".to_string(),
            "http://localhost:17891".to_string(),
            "http://[::1]:17891".to_string(),
            "http://192.168.1.20:17891".to_string(),
            "https://relay.example/t/host-1".to_string(),
        ];
        let filtered = filter_failover_candidates(&candidates, Some("host-1"), false);
        assert_eq!(
            filtered,
            vec![
                "http://192.168.1.20:17891".to_string(),
                "https://relay.example/t/host-1".to_string(),
            ]
        );
        // SSH tunnels keep loopback candidates.
        let ssh_filtered = filter_failover_candidates(&candidates, Some("host-1"), true);
        assert_eq!(ssh_filtered.len(), candidates.len());
    }

    #[tokio::test]
    async fn same_profile_name_is_isolated_by_desktop_window() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let address = listener.local_addr().expect("address");
        let router = Router::new().route(
            "/api/v1/call/{command}",
            post(|request: Request| async move {
                let authorization = request
                    .headers()
                    .get(header::AUTHORIZATION)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                Json(CommandResponse::new(
                    OperationId::new(),
                    serde_json::json!(if authorization.ends_with('a') {
                        "window-a"
                    } else {
                        "window-b"
                    }),
                ))
            }),
        );
        let _task = tokio::spawn(async move { axum::serve(listener, router).await });
        let registry = RemoteDesktopRegistry::new().expect("registry");
        let base_url = format!("http://{address}");
        registry
            .connect(
                "window-a",
                "shared-name",
                &base_url,
                format!("{}a", "x".repeat(32)),
            )
            .await
            .expect("window a");
        registry
            .connect(
                "window-b",
                "shared-name",
                &base_url,
                format!("{}b", "x".repeat(32)),
            )
            .await
            .expect("window b");

        assert_eq!(
            registry
                .call(
                    "window-a",
                    "shared-name",
                    "ping",
                    serde_json::json!({}),
                    None
                )
                .await
                .expect("call a"),
            "window-a"
        );
        assert_eq!(
            registry
                .call(
                    "window-b",
                    "shared-name",
                    "ping",
                    serde_json::json!({}),
                    None
                )
                .await
                .expect("call b"),
            "window-b"
        );
        registry.disconnect_window("window-a").await;
        assert!(
            registry
                .call(
                    "window-a",
                    "shared-name",
                    "ping",
                    serde_json::json!({}),
                    None
                )
                .await
                .is_err()
        );
        assert!(
            registry
                .call(
                    "window-b",
                    "shared-name",
                    "ping",
                    serde_json::json!({}),
                    None
                )
                .await
                .is_ok()
        );
        assert_eq!(
            format!("{:?}", RemoteCredential("super-secret".to_string())),
            "RemoteCredential([REDACTED])"
        );
    }

    #[tokio::test]
    async fn remote_calls_stay_on_the_bound_window_and_its_settings() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let address = listener.local_addr().expect("address");
        let router = Router::new().route(
            "/api/v1/call/{command}",
            post(|_request: Request| async move {
                Json(CommandResponse::new(
                    OperationId::new(),
                    serde_json::json!("bound"),
                ))
            }),
        );
        let _task = tokio::spawn(async move { axum::serve(listener, router).await });
        let registry = RemoteDesktopRegistry::new().expect("registry");
        let base_url = format!("http://{address}");
        registry
            .connect("host-abc", "active-host-client", &base_url, "x".repeat(32))
            .await
            .expect("host window");

        assert!(
            registry
                .call(
                    "main",
                    "active-host-client",
                    "get_projects",
                    serde_json::json!({}),
                    None
                )
                .await
                .is_err()
        );
        assert_eq!(
            registry
                .call(
                    "host-abc",
                    "active-host-client",
                    "get_projects",
                    serde_json::json!({}),
                    None
                )
                .await
                .expect("host window"),
            "bound"
        );
        assert_eq!(
            registry
                .call(
                    "settings-host-abc",
                    "active-host-client",
                    "get_projects",
                    serde_json::json!({}),
                    None
                )
                .await
                .expect("host settings window"),
            "bound"
        );
        _task.abort();
    }

    #[tokio::test]
    async fn single_ws_multiplexer_shares_one_socket_and_replays_after_sequence_on_reconnect() {
        let ws_connections = Arc::new(AtomicUsize::new(0));
        let observed_protocols = Arc::new(Mutex::new(Vec::<String>::new()));
        let observed_attaches = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let drop_first_socket = Arc::new(std::sync::atomic::AtomicBool::new(true));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");

        let ws_count = Arc::clone(&ws_connections);
        let protos = Arc::clone(&observed_protocols);
        let attaches = Arc::clone(&observed_attaches);
        let drop_flag = Arc::clone(&drop_first_socket);

        let router = Router::new()
            .route(
                "/api/v1/auth/ws-ticket",
                post(|| async {
                    Json(crate::ws_ticket::IssuedWsTicket {
                        ticket: "single-use-ticket-123".to_string(),
                        expires_at_ms: u64::MAX,
                    })
                }),
            )
            .route(
                "/api/v1/ws",
                get(move |headers: HeaderMap, upgrade: WebSocketUpgrade| {
                    let ws_count = Arc::clone(&ws_count);
                    let protos = Arc::clone(&protos);
                    let attaches = Arc::clone(&attaches);
                    let drop_flag = Arc::clone(&drop_flag);
                    async move {
                        let conn_num = ws_count.fetch_add(1, Ordering::SeqCst) + 1;
                        if let Some(proto) = headers
                            .get("sec-websocket-protocol")
                            .and_then(|v| v.to_str().ok())
                        {
                            protos.lock().await.push(proto.to_string());
                        }
                        upgrade.protocols(["dimo.v1"]).on_upgrade(
                            move |socket: WebSocket| async move {
                                let (mut tx, mut rx) = socket.split();
                                let mut seen_subs = 0usize;
                                while let Some(Ok(AxumWsMessage::Text(text))) = rx.next().await {
                                    let msg: serde_json::Value =
                                        serde_json::from_str(&text).expect("json");
                                    if msg.get("type").and_then(|v| v.as_str()) == Some("attach") {
                                        let req = msg["request"].clone();
                                        attaches.lock().await.push(req.clone());
                                        let sub_id =
                                            req["subscription_id"].as_str().unwrap().to_string();
                                        let resource =
                                            req["resource"].as_str().unwrap().to_string();
                                        let seq = if conn_num == 1 { 7 } else { 8 };
                                        let event = serde_json::json!({
                                            "type": "event",
                                            "subscription_id": sub_id,
                                            "event": {
                                                "sequence": seq,
                                                "kind": resource,
                                                "payload": { "conn": conn_num, "seq": seq }
                                            }
                                        });
                                        let _ = tx
                                            .send(AxumWsMessage::Text(event.to_string().into()))
                                            .await;
                                        seen_subs += 1;
                                        // After all 3 subscriptions attach on conn 1, drop socket to test reconnect replay.
                                        if conn_num == 1
                                            && seen_subs == 3
                                            && drop_flag.swap(false, Ordering::SeqCst)
                                        {
                                            let _ = tx.close().await;
                                            break;
                                        }
                                    }
                                }
                            },
                        )
                    }
                }),
            );
        let server_task = tokio::spawn(async move { axum::serve(listener, router).await });

        let registry = RemoteDesktopRegistry::new().expect("registry");
        let base_url = format!("http://{addr}");
        registry
            .connect("host-1", "active-host-client", &base_url, "t".repeat(32))
            .await
            .expect("connect");

        let (host_tx, mut host_rx) = mpsc::unbounded_channel();
        let (conv1_tx, mut conv1_rx) = mpsc::unbounded_channel();
        let (conv2_tx, mut conv2_rx) = mpsc::unbounded_channel();

        let host_sub_id = Uuid::new_v4();
        let conv1_sub_id = Uuid::new_v4();
        let conv2_sub_id = Uuid::new_v4();

        registry
            .listen_host_event(
                Arc::new(move |_win, _chan, payload| {
                    let _ = host_tx.send(payload.clone());
                }),
                "host-1",
                "active-host-client",
                "projects-changed".to_string(),
                host_sub_id,
            )
            .await
            .expect("host listen");

        registry
            .subscribe_events(
                "host-1",
                "active-host-client",
                serde_json::json!({
                    "resource": "conversation",
                    "conversation_id": Uuid::new_v4(),
                    "after_sequence": 0
                }),
                Arc::new(move |ev| {
                    let _ = conv1_tx.send(ev);
                }),
                conv1_sub_id,
            )
            .await
            .expect("conv1 sub");

        registry
            .subscribe_events(
                "host-1",
                "active-host-client",
                serde_json::json!({
                    "resource": "conversation",
                    "conversation_id": Uuid::new_v4(),
                    "after_sequence": 0
                }),
                Arc::new(move |ev| {
                    let _ = conv2_tx.send(ev);
                }),
                conv2_sub_id,
            )
            .await
            .expect("conv2 sub");

        // All 3 receive conn 1 (seq 7) over a SINGLE WS, then reconnect and receive conn 2 (seq 8).
        let h1 = tokio::time::timeout(std::time::Duration::from_secs(3), host_rx.recv())
            .await
            .expect("h1 timeout")
            .expect("h1");
        let c1 = tokio::time::timeout(std::time::Duration::from_secs(3), conv1_rx.recv())
            .await
            .expect("c1 timeout")
            .expect("c1");
        let c2 = tokio::time::timeout(std::time::Duration::from_secs(3), conv2_rx.recv())
            .await
            .expect("c2 timeout")
            .expect("c2");
        assert_eq!(h1["seq"], 7);
        assert_eq!(c1["sequence"], 7);
        assert_eq!(c2["sequence"], 7);

        // Wait for reconnect delivery (conn 2, seq 8).
        let h2 = tokio::time::timeout(std::time::Duration::from_secs(4), host_rx.recv())
            .await
            .expect("h2 timeout")
            .expect("h2");
        let c1_2 = tokio::time::timeout(std::time::Duration::from_secs(4), conv1_rx.recv())
            .await
            .expect("c1_2 timeout")
            .expect("c1_2");
        let c2_2 = tokio::time::timeout(std::time::Duration::from_secs(4), conv2_rx.recv())
            .await
            .expect("c2_2 timeout")
            .expect("c2_2");
        assert_eq!(h2["seq"], 8);
        assert_eq!(c1_2["sequence"], 8);
        assert_eq!(c2_2["sequence"], 8);

        // Verify ticket protocol was used and exactly 2 connections total (1 initial + 1 reconnect).
        assert_eq!(ws_connections.load(Ordering::SeqCst), 2);
        let protos_guard = observed_protocols.lock().await;
        assert!(protos_guard
            .iter()
            .all(|p| p.contains("dimo.ticket.single-use-ticket-123")));

        // Verify reconnect replayed after_sequence == 7 for all 3 subscriptions!
        let attaches_guard = observed_attaches.lock().await;
        let replayed: Vec<_> = attaches_guard
            .iter()
            .filter(|req| req["after_sequence"] == 7)
            .collect();
        assert_eq!(replayed.len(), 3, "attaches were: {:?}", *attaches_guard);

        // Verify cancel_subscription detaches and emits subscription_closed.
        registry.cancel_subscription(conv1_sub_id).await;
        let closed = tokio::time::timeout(std::time::Duration::from_secs(2), conv1_rx.recv())
            .await
            .expect("closed timeout")
            .expect("closed");
        assert_eq!(closed["kind"], "subscription_closed");
        assert!(
            registry
                .subscription_owners
                .read()
                .await
                .get(&conv1_sub_id)
                .is_none()
        );

        registry.disconnect("host-1", "active-host-client").await;
        server_task.abort();
    }

    #[tokio::test]
    async fn ws_ticket_404_falls_back_to_legacy_token_protocol() {
        let observed_proto = Arc::new(Mutex::new(None::<String>));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let proto_capture = Arc::clone(&observed_proto);

        let router = Router::new()
            .route(
                "/api/v1/auth/ws-ticket",
                post(|| async { StatusCode::NOT_FOUND }),
            )
            .route(
                "/api/v1/ws",
                get(move |headers: HeaderMap, upgrade: WebSocketUpgrade| {
                    let proto_capture = Arc::clone(&proto_capture);
                    async move {
                        if let Some(proto) = headers
                            .get("sec-websocket-protocol")
                            .and_then(|v| v.to_str().ok())
                        {
                            *proto_capture.lock().await = Some(proto.to_string());
                        }
                        upgrade.protocols(["dimo.v1"]).on_upgrade(
                            |mut socket: WebSocket| async move {
                                while let Some(Ok(AxumWsMessage::Text(text))) = socket.recv().await {
                                    let msg: serde_json::Value =
                                        serde_json::from_str(&text).unwrap();
                                    if msg["type"] == "attach" {
                                        let sub_id = msg["request"]["subscription_id"]
                                            .as_str()
                                            .unwrap();
                                        let ev = serde_json::json!({
                                            "type": "event",
                                            "subscription_id": sub_id,
                                            "event": { "sequence": 1, "kind": "ok", "payload": "legacy" }
                                        });
                                        let _ = socket
                                            .send(AxumWsMessage::Text(ev.to_string().into()))
                                            .await;
                                    }
                                }
                            },
                        )
                    }
                }),
            );
        let server_task = tokio::spawn(async move { axum::serve(listener, router).await });

        let registry = RemoteDesktopRegistry::new().expect("registry");
        let token = "legacy-token-0123456789abcdefghij".to_string();
        let expected_proto = super::token_protocol(&token);
        registry
            .connect(
                "host-legacy",
                "active-host-client",
                &format!("http://{addr}"),
                token,
            )
            .await
            .expect("connect");

        let (tx, mut rx) = mpsc::unbounded_channel();
        registry
            .subscribe_events(
                "host-legacy",
                "active-host-client",
                serde_json::json!({
                    "resource": "conversation",
                    "conversation_id": Uuid::new_v4(),
                    "after_sequence": 0
                }),
                Arc::new(move |ev| {
                    let _ = tx.send(ev);
                }),
                Uuid::new_v4(),
            )
            .await
            .expect("subscribe");

        let ev = tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
            .await
            .expect("timeout")
            .expect("event");
        assert_eq!(ev["payload"], "legacy");

        let seen = observed_proto.lock().await.clone().expect("proto");
        assert!(seen.contains(&expected_proto), "got proto: {seen}");

        registry.disconnect("host-legacy", "active-host-client").await;
        server_task.abort();
    }

    #[tokio::test]
    async fn active_route_failover_switches_from_dead_primary_to_healthy_fallback() {
        // Reserve a dead primary port by binding and immediately dropping the listener.
        let dead_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("dead bind");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        drop(dead_listener);

        // Start a healthy fallback server.
        let fallback_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("fallback bind");
        let fallback_addr = fallback_listener.local_addr().expect("fallback addr");

        let fallback_router = Router::new()
            .route(
                "/health",
                get(|| async {
                    Json(serde_json::json!({
                        "status": "ok",
                        "host_id": "host-failover-1",
                        "name": "Fallback Host"
                    }))
                }),
            )
            .route(
                "/api/v1/auth/ws-ticket",
                post(|| async {
                    Json(crate::ws_ticket::IssuedWsTicket {
                        ticket: "fallback-ticket-999".to_string(),
                        expires_at_ms: u64::MAX,
                    })
                }),
            )
            .route(
                "/api/v1/ws",
                get(|upgrade: WebSocketUpgrade| async move {
                    upgrade.protocols(["dimo.v1"]).on_upgrade(
                        |mut socket: WebSocket| async move {
                            while let Some(Ok(AxumWsMessage::Text(text))) = socket.recv().await {
                                let msg: serde_json::Value = serde_json::from_str(&text).unwrap();
                                if msg["type"] == "attach" {
                                    let sub_id =
                                        msg["request"]["subscription_id"].as_str().unwrap();
                                    let ev = serde_json::json!({
                                        "type": "event",
                                        "subscription_id": sub_id,
                                        "event": {
                                            "sequence": 42,
                                            "kind": "failover_ok",
                                            "payload": "from-fallback"
                                        }
                                    });
                                    let _ = socket
                                        .send(AxumWsMessage::Text(ev.to_string().into()))
                                        .await;
                                }
                            }
                        },
                    )
                }),
            );
        let fallback_task =
            tokio::spawn(async move { axum::serve(fallback_listener, fallback_router).await });

        let bus = Arc::new(crate::HostEventBus::new());
        let mut bus_rx = bus.subscribe();
        let registry = RemoteDesktopRegistry::new().expect("registry");
        registry.attach_event_bus(Arc::clone(&bus));

        let dead_url = format!("http://{dead_addr}");
        let fallback_url = format!("http://{fallback_addr}");

        registry
            .connect_with_options(
                "host-failover",
                "active-host-client",
                &dead_url,
                "z".repeat(32),
                RemoteConnectOptions {
                    candidate_endpoints: vec![dead_url.clone(), fallback_url.clone()],
                    expected_host_id: Some("host-failover-1".to_string()),
                    expected_host_pubkey: None,
                    security_floor: SecurityFloor::PlaintextAllowed,
                    // Use is_ssh=true here so local 127.0.0.1 test servers are probed during failover.
                    is_ssh: true,
                    active_route_kind: Some("direct".to_string()),
                },
            )
            .await
            .expect("connect");

        let (tx, mut rx) = mpsc::unbounded_channel();
        registry
            .subscribe_events(
                "host-failover",
                "active-host-client",
                serde_json::json!({
                    "resource": "conversation",
                    "conversation_id": Uuid::new_v4(),
                    "after_sequence": 0
                }),
                Arc::new(move |ev| {
                    let _ = tx.send(ev);
                }),
                Uuid::new_v4(),
            )
            .await
            .expect("subscribe");

        let ev = tokio::time::timeout(std::time::Duration::from_secs(6), rx.recv())
            .await
            .expect("failover event timeout")
            .expect("event");
        assert_eq!(ev["payload"], "from-fallback");

        let (active_url, _kind, epoch) = registry
            .active_route_info("host-failover", "active-host-client")
            .await
            .expect("route info");
        assert_eq!(active_url, fallback_url);
        assert!(epoch >= 1);

        // Verify host-client-route-changed event was emitted on HostEventBus.
        let route_event = tokio::time::timeout(std::time::Duration::from_secs(2), bus_rx.recv())
            .await
            .expect("route event timeout")
            .expect("route event");
        assert_eq!(route_event.channel, HOST_CLIENT_ROUTE_CHANGED);
        assert_eq!(route_event.payload["previousBaseUrl"], dead_url);
        assert_eq!(route_event.payload["baseUrl"], fallback_url);

        registry
            .disconnect("host-failover", "active-host-client")
            .await;
        fallback_task.abort();
    }

    #[tokio::test]
    async fn e2ee_required_security_floor_fails_closed_when_handshake_unavailable() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let router = Router::new().route(
            "/api/v1/e2ee/handshake",
            get(|| async { StatusCode::NOT_FOUND.into_response() }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, router).await });

        let registry = RemoteDesktopRegistry::new().expect("registry");
        registry
            .connect_with_options(
                "host-e2ee",
                "active-host-client",
                &format!("http://{addr}"),
                "k".repeat(32),
                RemoteConnectOptions {
                    security_floor: SecurityFloor::E2eeRequired,
                    ..Default::default()
                },
            )
            .await
            .expect("connect");

        let err = registry
            .call(
                "host-e2ee",
                "active-host-client",
                "ping",
                serde_json::json!({}),
                None,
            )
            .await
            .expect_err("must fail closed when E2eeRequired");
        assert!(err.to_string().contains("E2EE"), "got: {err}");

        task.abort();
    }

    #[test]
    fn pong_deadline_triggers_at_45_seconds() {
        use std::time::Duration;
        let base = tokio::time::Instant::now();
        assert!(!super::pong_deadline_exceeded(base, base + Duration::from_secs(44)));
        assert!(super::pong_deadline_exceeded(base, base + Duration::from_secs(45)));
        assert!(super::pong_deadline_exceeded(base, base + Duration::from_secs(90)));
    }
}

