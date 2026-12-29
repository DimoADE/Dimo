use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, RwLock as StdRwLock},
    time::Duration,
};

use futures::{SinkExt, StreamExt};
use remote_protocol::{CommandResponse, ErrorEnvelope, OperationId, ServerCapabilities};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, RwLock, mpsc, oneshot};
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
    ready: Option<oneshot::Sender<Result<(), String>>>,
    delivery: SubscriptionDelivery,
}

impl SubscriptionEntry {
    fn prepare_reconnect(&mut self) {
        if let SubscriptionDelivery::EventStream { request, on_event } = &self.delivery
            && request["resource"] == "patch_stream"
        {
            self.after_sequence = 0;
            on_event(serde_json::json!({
                "kind": "reconnect",
                "sequence": 0,
                "payload": null,
            }));
        }
    }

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
                    if request["resource"] == "patch_stream" {
                        object.remove("after_sequence");
                    } else if self.after_sequence > 0 || object.contains_key("after_sequence") {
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
    route_probe: Arc<Mutex<()>>,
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
                .connect_timeout(Duration::from_secs(8))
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
        let security_floor =
            if expected_host_pubkey.is_some() || is_relay_base_url(&active_base_url) {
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
                route_probe: Arc::new(Mutex::new(())),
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
        let (status, bytes, _) = send_authed_request_with_client(
            &self.client,
            profile,
            method,
            path,
            body_json,
            &self.events,
        )
        .await?;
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

    pub async fn request_json(
        &self,
        window_label: &str,
        profile_id: &str,
        path: &str,
        method: Option<&str>,
        body: Option<Value>,
    ) -> Result<Value, DesktopError> {
        let method = remote_json_method(path, method)?;
        let profile = self.profile(window_label, profile_id).await?;
        let (status, bytes) = self
            .send_authed_request(&profile, method, path, body.as_ref())
            .await?;
        if !status.is_success() {
            return Err(remote_error_from_bytes(status, &bytes));
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(internal)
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
        let (ready, acknowledged) = oneshot::channel();
        let owner = (profile.window_label.clone(), profile.profile_id.clone());
        self.subscription_owners
            .write()
            .await
            .insert(subscription_id, owner);
        let entry = SubscriptionEntry {
            subscription_id,
            after_sequence: 0,
            ready: Some(ready),
            delivery: SubscriptionDelivery::HostEvent {
                emitter,
                window_label: window_label.to_string(),
                channel,
                event_name: event,
            },
        };
        profile
            .mux
            .register_and_attach(
                entry,
                self.client.clone(),
                profile.clone(),
                self.events.clone(),
            )
            .await;
        let error = match tokio::time::timeout(Duration::from_secs(15), acknowledged).await {
            Ok(Ok(Ok(()))) => return Ok(subscription_id),
            Ok(Ok(Err(message))) => message,
            Ok(Err(_)) => "remote event subscription closed before ready".to_string(),
            Err(_) => "timed out waiting for remote event subscription".to_string(),
        };
        self.cancel_subscription(subscription_id).await;
        Err(DesktopError::Internal(error))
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
            ready: None,
            delivery: SubscriptionDelivery::EventStream { on_event, request },
        };
        profile
            .mux
            .register_and_attach(
                entry,
                self.client.clone(),
                profile.clone(),
                self.events.clone(),
            )
            .await;
        Ok(subscription_id)
    }
}

fn remote_json_method(path: &str, method: Option<&str>) -> Result<reqwest::Method, DesktopError> {
    let valid_id = |id: &str| {
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    let parts: Vec<_> = route.split('/').collect();
    match (method.unwrap_or("GET"), parts.as_slice()) {
        ("GET", ["", "api", "v1", "secrets", "pending"])
            if query.is_empty() || query.strip_prefix("conversation_id=").is_some_and(valid_id) =>
        {
            Ok(reqwest::Method::GET)
        }
        ("GET", ["", "api", "v1", "mcp-oauth", "grants"]) if query.is_empty() => {
            Ok(reqwest::Method::GET)
        }
        ("POST", ["", "api", "v1", "secrets", id, "submit" | "decline"])
            if query.is_empty() && valid_id(id) =>
        {
            Ok(reqwest::Method::POST)
        }
        ("DELETE", ["", "api", "v1", "mcp-oauth", "grants", id])
            if query.is_empty() && valid_id(id) =>
        {
            Ok(reqwest::Method::DELETE)
        }
        _ => Err(DesktopError::BadRequest(
            "unsupported remote JSON request".to_string(),
        )),
    }
}

async fn send_authed_request_with_client(
    client: &reqwest::Client,
    profile: &RemoteProfile,
    method: reqwest::Method,
    path: &str,
    body_json: Option<&Value>,
    events: &Arc<StdRwLock<Option<Arc<crate::HostEventBus>>>>,
) -> Result<(reqwest::StatusCode, Vec<u8>, Option<E2eeClientSession>), DesktopError> {
    let plain_body = body_json
        .map(serde_json::to_vec)
        .transpose()
        .map_err(internal)?;

    let mut switched = false;
    let mut rekeyed = false;
    loop {
        let origin = profile.state.read().await.active_base_url.clone();
        let (base_url, session) = match ensure_profile_e2ee(client, profile, false).await {
            Ok(route) => route,
            Err(error) => {
                if !switched && switch_http_route(client, profile, events, &origin).await {
                    switched = true;
                    continue;
                }
                return Err(error);
            }
        };
        let url = format!("{base_url}{path}");
        let mut req = client
            .request(method.clone(), &url)
            .header("x-dimo-protocol-version", remote_protocol::PROTOCOL_VERSION);

        if matches!(
            path.strip_prefix("/api/v1/call/"),
            Some(
                "agent_new_session"
                    | "agent_connect"
                    | "conversation_create"
                    | "conversation_start_turn"
                    | "create_session"
                    | "create_project_session"
                    | "create_workspace"
                    | "apply_host_upgrade"
            )
        ) {
            req = req.timeout(Duration::from_secs(240));
        }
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

        let response = match req.send().await {
            Ok(response) => response,
            Err(error) => {
                // A write may already have reached the Host. Only retry before
                // connection establishment, or for a read-only request.
                if !switched
                    && (error.is_connect() || method == reqwest::Method::GET)
                    && switch_http_route(client, profile, events, &base_url).await
                {
                    switched = true;
                    continue;
                }
                return Err(internal(error.without_url()));
            }
        };
        let status = response.status();
        if status == reqwest::StatusCode::PRECONDITION_FAILED && !rekeyed && session.is_some() {
            rekeyed = true;
            let mut state = profile.state.write().await;
            if state.active_base_url == base_url {
                state.e2ee = None;
            }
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
}

mod ws_mux;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use ws_mux::RemoteDesktopProfileInput;
#[allow(unused_imports)]
pub(crate) use ws_mux::validate_base_url;
#[allow(unused_imports)]
use ws_mux::*;
