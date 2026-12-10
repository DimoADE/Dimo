mod headless;
mod relay;

use std::{
    sync::{Arc, LazyLock, RwLock},
    time::Duration,
};

use chrono::Utc;
use remote_protocol::ReachabilityOrigin;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;
use utils::tunnel::{
    DEFAULT_TUNNEL_PORT, TunnelEndpoint, extract_relay_token, install_command,
    parse_tunnel_endpoint, probe_origins, scheme_hint_from_input,
};
use uuid::Uuid;

use self::relay::{
    ensure_quick_tunnel, quick_tunnel_origin, quick_tunnel_snapshot, relay_snapshot,
    set_quick_tunnel_origin, start_relay,
};
pub use self::{
    headless::{
        account_lease_remaining_seconds, current_relay_status, current_status_snapshot,
        refresh_published_reachability, set_headless_listen_port, set_host_tunnel_enabled_headless,
    },
    relay::{stop_quick_tunnel, stop_relay},
};
use super::{error::DesktopError, web_service::DesktopWebServiceContext};

const SETTINGS_SECTION: &str = "host_tunnel";
const LEGACY_OFFICIAL_RELAY_HOST: &str = "vibex.xforever.xin";
const ERR_NEED_COMMAND: &str = "Generate a setup command first";
const ERR_HOST_UNREACHABLE: &str = "Could not reach a Dimo Host at that address. For a new VPS tunnel, generate a setup command first.";
const ERR_RELAY_WAIT: &str = "The public tunnel is waiting for this Host. Confirm the VPS command is still running, then try again.";
const ERR_HEALTH: &str = "Reached the tunnel, but this Host did not answer. Confirm the remote connection service is running.";
const RELAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const HEALTH_RETRY_ATTEMPTS: u32 = 8;
const HEALTH_RETRY_DELAY: Duration = Duration::from_millis(400);
const MAX_ACTIVE_PAIRING_BEACONS: usize = 32;
const MIN_BEACON_TTL_SECONDS: i64 = 60;

#[derive(Debug, Clone)]
struct ActivePairingBeacon {
    topic: String,
    host_id: String,
    expires_at_unix: i64,
}

static HOST_EVENT_BUS: LazyLock<RwLock<Option<Arc<crate::HostEventBus>>>> =
    LazyLock::new(|| RwLock::new(None));

static ACTIVE_PAIRING_BEACONS: LazyLock<AsyncMutex<Vec<ActivePairingBeacon>>> =
    LazyLock::new(|| AsyncMutex::new(Vec::new()));

pub fn attach_event_bus(bus: Arc<crate::HostEventBus>) {
    if let Ok(mut guard) = HOST_EVENT_BUS.write() {
        *guard = Some(bus);
    }
}

fn emit_host_event(event: &str, payload: serde_json::Value) {
    if let Ok(guard) = HOST_EVENT_BUS.read()
        && let Some(bus) = guard.as_ref()
    {
        bus.emit(event, payload);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HostTunnelStore {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    active_id: Option<String>,
    #[serde(default)]
    saved: Vec<SavedTunnel>,
    #[serde(default)]
    pending: Option<PendingSetup>,
    #[serde(default)]
    relays: Vec<RelayCredential>,
    #[serde(default)]
    account_lease: Option<AccountRelayLease>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountRelayLease {
    pub lease_token: String,
    pub expires_at: i64,
    pub relay_host: String,
    pub relay_port: u16,
    pub tenant_origin: String,
    pub host_id: String,
    pub lease_version: i64,
    #[serde(default)]
    pub server_id: Option<String>,
    #[serde(default)]
    pub server_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RelayCredential {
    host: String,
    port: u16,
    token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedTunnel {
    id: String,
    origin: String,
    host: String,
    port: u16,
    kind: String,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingSetup {
    host: String,
    port: u16,
    token: String,
    command: String,
    created_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SavedTunnelView {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub origin: String,
    pub host: String,
    pub port: u16,
    pub kind: String,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingTunnelView {
    pub host: String,
    pub port: u16,
    pub command: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostTunnelStatus {
    pub enabled: bool,
    pub saved: Vec<SavedTunnelView>,
    pub active_id: Option<String>,
    pub pending: Option<PendingTunnelView>,
    pub relay_state: String,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TunnelCheckResult {
    pub origin: String,
    pub http: bool,
}

#[derive(Clone)]
struct RelayState {
    status: String,
    error: Option<String>,
    connected_key: Option<String>,
}

impl Default for RelayState {
    fn default() -> Self {
        Self {
            status: "idle".to_string(),
            error: None,
            connected_key: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RelaySyncMode {
    PendingCustom {
        host: String,
        port: u16,
        token: String,
    },
    OfficialQuickTunnel,
    SavedCustomRelay {
        host: String,
        port: u16,
        token: String,
    },
    Idle,
}

fn migrate_legacy_relay_domain(lease: &mut AccountRelayLease) -> bool {
    let mut changed = false;
    if lease
        .relay_host
        .trim()
        .eq_ignore_ascii_case(LEGACY_OFFICIAL_RELAY_HOST)
    {
        lease.relay_host = utils::tunnel::DEFAULT_OFFICIAL_RELAY_HOST.to_string();
        changed = true;
    }
    if lease.tenant_origin.contains(LEGACY_OFFICIAL_RELAY_HOST) {
        lease.tenant_origin = lease.tenant_origin.replace(
            LEGACY_OFFICIAL_RELAY_HOST,
            utils::tunnel::DEFAULT_OFFICIAL_RELAY_HOST,
        );
        changed = true;
    }
    changed
}

async fn load_store() -> Result<HostTunnelStore, DesktopError> {
    let mut store: HostTunnelStore = services::services::settings_store::read_section(
        &utils::assets::settings_path(),
        SETTINGS_SECTION,
    )
    .await
    .map_err(|error| DesktopError::Internal(error.to_string()))?
    .unwrap_or_default();

    if store
        .account_lease
        .as_mut()
        .is_some_and(migrate_legacy_relay_domain)
        && !cfg!(test)
    {
        let _ = services::services::settings_store::write_section(
            &utils::assets::settings_path(),
            SETTINGS_SECTION,
            &store,
        )
        .await;
    }
    Ok(store)
}

async fn save_store(store: &HostTunnelStore) -> Result<(), DesktopError> {
    services::services::settings_store::write_section(
        &utils::assets::settings_path(),
        SETTINGS_SECTION,
        store,
    )
    .await
    .map_err(|error| DesktopError::Internal(error.to_string()))?;
    publish_browser_origins(store).await;
    Ok(())
}

fn valid_account_lease(store: &HostTunnelStore) -> Option<&AccountRelayLease> {
    let lease = store.account_lease.as_ref()?;
    if lease.lease_token.trim().is_empty()
        || lease.relay_host.trim().is_empty()
        || lease.relay_port == 0
    {
        return None;
    }
    if lease.expires_at > 0 && Utc::now().timestamp() >= lease.expires_at {
        return None;
    }
    Some(lease)
}

fn load_or_create_host_id_sync() -> Option<String> {
    utils::assets::load_or_create_local_host_id(&utils::assets::host_data_dir()).ok()
}

fn default_official_quick_origin(store: &HostTunnelStore) -> Option<String> {
    let lease = valid_account_lease(store)?;
    if let Some(origin) = quick_tunnel_origin() {
        return Some(origin);
    }
    let mut normalized = lease.clone();
    migrate_legacy_relay_domain(&mut normalized);
    if !normalized.tenant_origin.trim().is_empty() {
        return Some(normalized.tenant_origin.trim().to_string());
    }
    let endpoint = TunnelEndpoint {
        host: normalized.relay_host.trim().to_string(),
        port: normalized.relay_port,
    };
    let host_id = if !normalized.host_id.trim().is_empty() {
        normalized.host_id.trim().to_string()
    } else {
        load_or_create_host_id_sync().unwrap_or_else(|| "default".to_string())
    };
    let scheme = if endpoint.port == 443 {
        "https"
    } else {
        "http"
    };
    Some(utils::tunnel::format_tenant_origin(
        scheme, &endpoint, &host_id,
    ))
}

async fn publish_browser_origins(store: &HostTunnelStore) {
    headless::publish_reachability_for_store(store).await;
}

fn view_saved(item: &SavedTunnel) -> SavedTunnelView {
    SavedTunnelView {
        id: item.id.clone(),
        name: None,
        origin: item.origin.clone(),
        host: item.host.clone(),
        port: item.port,
        kind: item.kind.clone(),
        created_at: item.created_at.clone(),
    }
}

fn status_from(store: &HostTunnelStore, relay: &RelayState) -> HostTunnelStatus {
    let mut saved: Vec<SavedTunnelView> = store.saved.iter().map(view_saved).collect();
    let enabled = store.enabled;
    let mut active_id = if enabled {
        store.active_id.clone()
    } else {
        None
    };
    let relay_state = relay.status.clone();

    if let Some(quick_origin) = default_official_quick_origin(store) {
        let lease_port = valid_account_lease(store)
            .map(|l| l.relay_port)
            .unwrap_or(443);
        let lease_name = valid_account_lease(store)
            .and_then(|l| l.server_name.clone())
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty());
        let host = quick_origin
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap_or(&quick_origin)
            .to_string();
        if !saved
            .iter()
            .any(|item| item.id == "auto-quick-tunnel" || item.origin == quick_origin)
        {
            saved.insert(
                0,
                SavedTunnelView {
                    id: "auto-quick-tunnel".to_string(),
                    name: lease_name,
                    origin: quick_origin,
                    host,
                    port: lease_port,
                    kind: "quick".to_string(),
                    created_at: None,
                },
            );
        }
        if enabled && active_id.is_none() {
            active_id = Some("auto-quick-tunnel".to_string());
        }
    } else if active_id.as_deref() == Some("auto-quick-tunnel") {
        active_id = saved.first().map(|item| item.id.clone());
    }

    HostTunnelStatus {
        enabled,
        saved,
        active_id,
        pending: store.pending.as_ref().map(|pending| PendingTunnelView {
            host: pending.host.clone(),
            port: pending.port,
            command: pending.command.clone(),
        }),
        relay_state,
        last_error: relay.error.clone(),
    }
}

async fn host_listen_port() -> u16 {
    if let Some(port) = super::web_service::listening_port()
        .await
        .or_else(headless::headless_listen_port)
    {
        return port;
    }
    #[derive(Deserialize)]
    struct PortOnly {
        port: Option<u16>,
    }
    let config: Option<PortOnly> = services::services::settings_store::read_section(
        &utils::assets::settings_path(),
        "web_service",
    )
    .await
    .ok()
    .flatten();
    config
        .and_then(|item| item.port)
        .filter(|port| *port > 0)
        .unwrap_or(17891)
}

pub async fn published_origins() -> Vec<ReachabilityOrigin> {
    let store = load_store().await.unwrap_or_default();
    let mut origins = headless::store_published_reachability(&store);
    for custom in crate::host::connectivity::custom_public::custom_public_reachability().await {
        if !origins.iter().any(|item| item.origin == custom.origin) {
            origins.push(custom);
        }
    }
    origins
}

pub async fn should_keep_listening() -> bool {
    let Ok(store) = load_store().await else {
        return false;
    };
    store.enabled || store.pending.is_some()
}

pub fn merge_host_reachability(
    lan_addresses: &[String],
    published: Vec<ReachabilityOrigin>,
) -> Vec<ReachabilityOrigin> {
    let mut items: Vec<ReachabilityOrigin> = Vec::new();
    for origin in published {
        if !items.iter().any(|item| item.origin == origin.origin) {
            items.push(origin);
        }
    }
    for origin in lan_addresses
        .iter()
        .filter(|origin| !remote_protocol::is_loopback_origin(origin))
        .map(ReachabilityOrigin::lan)
    {
        if !items.iter().any(|item| item.origin == origin.origin) {
            items.push(origin);
        }
    }
    items
}

fn decide_relay_sync_mode(store: &HostTunnelStore) -> RelaySyncMode {
    if let Some(pending) = store.pending.as_ref() {
        return RelaySyncMode::PendingCustom {
            host: pending.host.clone(),
            port: pending.port,
            token: pending.token.clone(),
        };
    }
    if store.active_id.as_deref() == Some("auto-quick-tunnel")
        || (store.active_id.is_none() && valid_account_lease(store).is_some())
    {
        return RelaySyncMode::OfficialQuickTunnel;
    }
    if store.enabled
        && let Some(active) = store
            .saved
            .iter()
            .find(|item| Some(item.id.as_str()) == store.active_id.as_deref())
        && active.kind == "relay"
        && let Some(token) = active.token.clone()
    {
        return RelaySyncMode::SavedCustomRelay {
            host: active.host.clone(),
            port: active.port,
            token,
        };
    }
    RelaySyncMode::Idle
}

fn sha256_hex(input: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

async fn post_relay_beacon_topics(
    relay_host: &str,
    relay_port: u16,
    topics: &[&str],
    payload: &serde_json::Value,
) {
    let is_domain = relay_host.parse::<std::net::IpAddr>().is_err()
        && !relay_host.eq_ignore_ascii_case("localhost");
    let (base_url, target_port) = if is_domain && (relay_port == 80 || relay_port == 443) {
        (format!("https://{relay_host}/v1/beacon"), 443u16)
    } else {
        (
            format!("http://{relay_host}:{relay_port}/v1/beacon"),
            relay_port,
        )
    };

    let host_owned = relay_host.to_string();
    let resolved = tokio::task::spawn_blocking(move || {
        utils::net::resolve_host_ipv4_direct(&host_owned, target_port)
    })
    .await
    .ok()
    .flatten();

    let client = if let Some(addr) = resolved {
        crate::http_client::configured_client_builder()
            .timeout(Duration::from_secs(4))
            .no_proxy()
            .resolve(relay_host, addr)
            .build()
            .ok()
    } else {
        Some(crate::http_client::shared_loopback_http_client().clone())
    };
    if let Some(client) = client {
        for topic in topics {
            if let Ok(resp) = client
                .post(format!("{base_url}/{topic}"))
                .timeout(Duration::from_secs(4))
                .json(payload)
                .send()
                .await
            {
                crate::http_client::drain_response_body(resp).await;
            }
        }
    }
}

fn build_pairing_beacon_payload(
    host_id: &str,
    origin: &str,
    now_unix: i64,
    expires_at_unix: i64,
) -> serde_json::Value {
    let ttl_seconds = (expires_at_unix - now_unix).max(MIN_BEACON_TTL_SECONDS);
    serde_json::json!({
        "v": 2,
        "host_id": host_id,
        "origin": origin,
        "ts": now_unix,
        "ttl_seconds": ttl_seconds,
        "expires_at": expires_at_unix,
    })
}

async fn register_active_pairing_beacon(topic: String, host_id: String, expires_at_unix: i64) {
    let now = Utc::now().timestamp();
    if expires_at_unix <= now {
        return;
    }
    let mut guard = ACTIVE_PAIRING_BEACONS.lock().await;
    guard.retain(|entry| entry.expires_at_unix > now && entry.topic != topic);
    guard.push(ActivePairingBeacon {
        topic,
        host_id,
        expires_at_unix,
    });
    if guard.len() > MAX_ACTIVE_PAIRING_BEACONS {
        let excess = guard.len() - MAX_ACTIVE_PAIRING_BEACONS;
        guard.drain(0..excess);
    }
}

pub(super) async fn refresh_active_pairing_beacons(
    relay_host: &str,
    relay_port: u16,
    origin: &str,
) {
    let now = Utc::now().timestamp();
    let active: Vec<ActivePairingBeacon> = {
        let mut guard = ACTIVE_PAIRING_BEACONS.lock().await;
        guard.retain(|entry| entry.expires_at_unix > now);
        guard.clone()
    };
    for beacon in active {
        let payload =
            build_pairing_beacon_payload(&beacon.host_id, origin, now, beacon.expires_at_unix);
        post_relay_beacon_topics(relay_host, relay_port, &[beacon.topic.as_str()], &payload).await;
    }
}

pub async fn publish_pairing_code_beacon(
    connection_code: &str,
    host_id: &str,
    expires_at_unix: Option<i64>,
) {
    let clean_code: String = connection_code
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .to_ascii_uppercase();
    if clean_code.is_empty() || host_id.trim().is_empty() {
        return;
    }
    let now = Utc::now().timestamp();
    let effective_expires_at = expires_at_unix
        .filter(|value| *value > now)
        .unwrap_or_else(|| now + remote_protocol::PAIRING_TTL_DEFAULT_SECONDS);
    let code_hash = &sha256_hex(&format!("vibex-pair-code-v1:{clean_code}"))[..32];
    let topic = format!("vbx-p-{code_hash}");
    register_active_pairing_beacon(topic.clone(), host_id.to_string(), effective_expires_at).await;

    let Ok(store) = load_store().await else {
        return;
    };
    let Some((relay_host, relay_port, origin)) = (match decide_relay_sync_mode(&store) {
        RelaySyncMode::OfficialQuickTunnel => valid_account_lease(&store)
            .zip(default_official_quick_origin(&store))
            .map(|(lease, origin)| {
                (
                    lease.relay_host.trim().to_string(),
                    lease.relay_port,
                    origin,
                )
            }),
        RelaySyncMode::SavedCustomRelay { host, port, .. } => store
            .saved
            .iter()
            .find(|item| {
                Some(item.id.as_str()) == store.active_id.as_deref() && item.kind == "relay"
            })
            .map(|custom| (host.trim().to_string(), port, custom.origin.clone())),
        RelaySyncMode::PendingCustom { .. } | RelaySyncMode::Idle => None,
    }) else {
        return;
    };
    let payload = build_pairing_beacon_payload(host_id, &origin, now, effective_expires_at);
    post_relay_beacon_topics(&relay_host, relay_port, &[topic.as_str()], &payload).await;
}

pub async fn sync_relay() {
    let store = load_store().await.unwrap_or_default();
    publish_browser_origins(&store).await;
    let listening_port = super::web_service::listening_port()
        .await
        .or_else(headless::headless_listen_port);
    let local_port = listening_port.unwrap_or(17891);

    match decide_relay_sync_mode(&store) {
        RelaySyncMode::PendingCustom { host, port, token } => {
            stop_quick_tunnel().await;
            start_relay(host, port, token, local_port).await;
        }
        RelaySyncMode::OfficialQuickTunnel => {
            if listening_port.is_some() && valid_account_lease(&store).is_some() {
                ensure_quick_tunnel(local_port).await;
            } else {
                stop_quick_tunnel().await;
            }
            stop_relay().await;
        }
        RelaySyncMode::SavedCustomRelay { host, port, token } => {
            stop_quick_tunnel().await;
            start_relay(host, port, token, local_port).await;
        }
        RelaySyncMode::Idle => {
            stop_quick_tunnel().await;
            stop_relay().await;
        }
    }
}

/// Forgets a lease the relay rejected, unless the frontend already stored a newer one; emits
/// a host event so the frontend can immediately request a fresh lease and reconnect.
async fn drop_rejected_account_lease(rejected_token: &str) {
    let Ok(mut store) = load_store().await else {
        return;
    };
    let still_current = store
        .account_lease
        .as_ref()
        .is_some_and(|lease| lease.lease_token.trim() == rejected_token);
    if !still_current {
        return;
    }
    store.account_lease = None;
    set_quick_tunnel_origin(None);
    if store.active_id.as_deref() == Some("auto-quick-tunnel") {
        store.active_id = store.saved.first().map(|item| item.id.clone());
    }
    if let Err(error) = save_store(&store).await {
        tracing::warn!(%error, "failed to forget the rejected relay lease");
    }
    emit_host_event(
        "host-tunnel-lease-rejected",
        serde_json::json!({ "ts": Utc::now().timestamp() }),
    );
}

async fn promote_pending_if_connected(host: &str, port: u16, token: &str, host_id: &str) {
    let Ok(mut store) = load_store().await else {
        return;
    };
    let Some(pending) = store.pending.as_ref() else {
        return;
    };
    if pending.host != host || pending.port != port || pending.token != token {
        return;
    }
    let created_at = pending.created_at.clone();
    let scheme = if port == 443 { "https" } else { "http" };
    let origin = utils::tunnel::format_tenant_origin(
        scheme,
        &TunnelEndpoint {
            host: host.to_string(),
            port,
        },
        host_id,
    );
    let id = Uuid::new_v4().to_string();
    store.saved.retain(|item| item.origin != origin);
    remember_relay(&mut store, host, port, token);
    store.saved.push(SavedTunnel {
        id: id.clone(),
        origin,
        host: host.to_string(),
        port,
        kind: "relay".to_string(),
        token: Some(token.to_string()),
        created_at: Some(created_at),
    });
    store.active_id = Some(id);
    store.enabled = true;
    store.pending = None;
    let _ = save_store(&store).await;
}

async fn probe_health(origin: &str) -> Result<bool, DesktopError> {
    static INSECURE_PROBE_CLIENT: std::sync::LazyLock<reqwest::Client> =
        std::sync::LazyLock::new(|| {
            crate::http_client::configured_client_builder()
                .timeout(Duration::from_secs(5))
                .danger_accept_invalid_certs(true)
                .no_proxy()
                .build()
                .unwrap_or_else(|_| crate::http_client::shared_loopback_http_client().clone())
        });
    let url = format!("{}/health", origin.trim_end_matches('/'));
    let response = match INSECURE_PROBE_CLIENT
        .get(&url)
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(response) => response,
        Err(_) => return Ok(false),
    };
    if !response.status().is_success() {
        crate::http_client::drain_response_body(response).await;
        return Ok(false);
    }
    let body = response
        .json::<serde_json::Value>()
        .await
        .unwrap_or(serde_json::Value::Null);
    Ok(
        body.get("status").and_then(|value| value.as_str()) == Some("ok")
            || body.get("ok").and_then(|value| value.as_bool()) == Some(true),
    )
}

async fn probe_endpoint(
    endpoint: &TunnelEndpoint,
    scheme_hint: Option<&str>,
) -> Result<Option<String>, DesktopError> {
    probe_endpoint_until(endpoint, scheme_hint, 1, Duration::ZERO).await
}

async fn probe_endpoint_until(
    endpoint: &TunnelEndpoint,
    scheme_hint: Option<&str>,
    attempts: u32,
    delay: Duration,
) -> Result<Option<String>, DesktopError> {
    let host_id = tokio::task::spawn_blocking(load_or_create_host_id_sync)
        .await
        .ok()
        .flatten();
    let attempts = attempts.max(1);
    for attempt in 0..attempts {
        for origin in probe_origins(endpoint, scheme_hint) {
            if let Some(ref hid) = host_id {
                let tenant_origin = format!("{}/t/{}", origin.trim_end_matches('/'), hid);
                if probe_health(&tenant_origin).await? {
                    return Ok(Some(tenant_origin));
                }
            }
            if probe_health(&origin).await? {
                return Ok(Some(origin));
            }
        }
        if attempt + 1 < attempts {
            tokio::time::sleep(delay).await;
        }
    }
    Ok(None)
}

fn pending_setup_ready(store: &HostTunnelStore, relay: &RelayState) -> Result<(), String> {
    if store.pending.is_some() {
        return Ok(());
    }
    let Some(active_id) = store.active_id.as_deref() else {
        return Err(ERR_NEED_COMMAND.to_string());
    };
    let Some(active) = store.saved.iter().find(|item| item.id == active_id) else {
        return Err(ERR_NEED_COMMAND.to_string());
    };
    if active.kind == "relay" && (relay.status == "connected" || relay.status == "connecting") {
        return Ok(());
    }
    Err(ERR_NEED_COMMAND.to_string())
}

fn parse_address(address: &str) -> Result<(TunnelEndpoint, Option<&'static str>), DesktopError> {
    let endpoint =
        parse_tunnel_endpoint(address, DEFAULT_TUNNEL_PORT).map_err(DesktopError::BadRequest)?;
    Ok((endpoint, scheme_hint_from_input(address)))
}

fn upsert_saved(store: &mut HostTunnelStore, tunnel: SavedTunnel) {
    store
        .saved
        .retain(|item| item.origin != tunnel.origin && item.id != tunnel.id);
    store.active_id = Some(tunnel.id.clone());
    store.saved.push(tunnel);
}

fn remember_relay(store: &mut HostTunnelStore, host: &str, port: u16, token: &str) {
    store
        .relays
        .retain(|item| item.host != host || item.port != port);
    store.relays.push(RelayCredential {
        host: host.to_string(),
        port,
        token: token.to_string(),
    });
}

fn relay_token_for(store: &HostTunnelStore, host: &str, port: u16) -> Option<String> {
    if let Some(pending) = store.pending.as_ref()
        && pending.host == host
        && pending.port == port
    {
        return Some(pending.token.clone());
    }
    store
        .saved
        .iter()
        .find(|item| item.host == host && item.port == port)
        .and_then(|item| item.token.clone())
        .or_else(|| {
            store
                .relays
                .iter()
                .find(|item| item.host == host && item.port == port)
                .map(|item| item.token.clone())
        })
}

async fn wait_until_relay_connected(timeout: Duration) -> bool {
    let started = tokio::time::Instant::now();
    loop {
        if relay_snapshot().await.status == "connected" {
            return true;
        }
        if started.elapsed() >= timeout {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

async fn persist_checked_origin(
    endpoint: TunnelEndpoint,
    origin: String,
    token: Option<String>,
) -> Result<TunnelCheckResult, DesktopError> {
    let mut store = load_store().await?;
    if let Some(token) = token.as_deref() {
        remember_relay(&mut store, &endpoint.host, endpoint.port, token);
    }
    let existing_created_at = store
        .saved
        .iter()
        .find(|item| item.origin == origin)
        .and_then(|item| item.created_at.clone());
    let kind = if token.is_some() { "relay" } else { "existing" };
    upsert_saved(
        &mut store,
        SavedTunnel {
            id: Uuid::new_v4().to_string(),
            origin: origin.clone(),
            host: endpoint.host,
            port: endpoint.port,
            kind: kind.to_string(),
            token,
            created_at: Some(existing_created_at.unwrap_or_else(|| Utc::now().to_rfc3339())),
        },
    );
    store.enabled = true;
    store.pending = None;
    save_store(&store).await?;
    sync_relay().await;
    Ok(TunnelCheckResult {
        http: origin.starts_with("http://"),
        origin,
    })
}

async fn current_status() -> Result<HostTunnelStatus, DesktopError> {
    let store = load_store().await?;
    let relay = match decide_relay_sync_mode(&store) {
        RelaySyncMode::OfficialQuickTunnel => quick_tunnel_snapshot().await,
        _ => relay_snapshot().await,
    };
    Ok(status_from(&store, &relay))
}

pub async fn reconnect_active_tunnel() -> Result<HostTunnelStatus, DesktopError> {
    stop_quick_tunnel().await;
    stop_relay().await;
    sync_relay().await;
    current_status().await
}

pub async fn get_host_tunnel(
    ctx: &DesktopWebServiceContext,
) -> Result<HostTunnelStatus, DesktopError> {
    if should_keep_listening().await {
        let _ = super::web_service::ensure_listening(ctx).await;
    }
    sync_relay().await;
    let _ = promote_if_relay_already_up().await;
    current_status().await
}

async fn promote_if_relay_already_up() -> Result<(), DesktopError> {
    let store = load_store().await?;
    let Some(pending) = store.pending.clone() else {
        return Ok(());
    };
    let relay = relay_snapshot().await;
    if relay.status == "connected" {
        let host_id = tokio::task::spawn_blocking(load_or_create_host_id_sync)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "default".to_string());
        promote_pending_if_connected(&pending.host, pending.port, &pending.token, &host_id).await;
    }
    Ok(())
}

pub async fn set_host_tunnel_enabled(
    ctx: &DesktopWebServiceContext,
    enabled: bool,
) -> Result<HostTunnelStatus, DesktopError> {
    let mut store = load_store().await?;
    store.enabled = enabled;
    if !enabled {
        store.pending = None;
    } else if store.active_id.is_none() && valid_account_lease(&store).is_some() {
        store.active_id = Some("auto-quick-tunnel".to_string());
    }
    save_store(&store).await?;
    if enabled {
        super::web_service::ensure_listening(ctx).await?;
    }
    sync_relay().await;
    current_status().await
}

pub async fn check_existing_host_tunnel(
    ctx: &DesktopWebServiceContext,
    address: String,
) -> Result<TunnelCheckResult, DesktopError> {
    super::web_service::ensure_listening(ctx).await?;
    let (endpoint, hint) = parse_address(&address)?;
    let input_token = extract_relay_token(&address);
    if let Some(origin) = probe_endpoint(&endpoint, hint).await? {
        return persist_checked_origin(endpoint, origin, input_token).await;
    }

    let mut store = load_store().await?;
    let Some(token) =
        input_token.or_else(|| relay_token_for(&store, &endpoint.host, endpoint.port))
    else {
        return Err(DesktopError::BadRequest(ERR_HOST_UNREACHABLE.to_string()));
    };
    remember_relay(&mut store, &endpoint.host, endpoint.port, &token);
    store.enabled = true;
    save_store(&store).await?;
    let local_port = host_listen_port().await;
    start_relay(
        endpoint.host.clone(),
        endpoint.port,
        token.clone(),
        local_port,
    )
    .await;
    if !wait_until_relay_connected(RELAY_CONNECT_TIMEOUT).await {
        return Err(DesktopError::BadRequest(ERR_RELAY_WAIT.to_string()));
    }
    let Some(origin) =
        probe_endpoint_until(&endpoint, hint, HEALTH_RETRY_ATTEMPTS, HEALTH_RETRY_DELAY).await?
    else {
        return Err(DesktopError::BadRequest(ERR_HEALTH.to_string()));
    };
    persist_checked_origin(endpoint, origin, Some(token)).await
}

pub async fn select_saved_host_tunnel(
    id: Option<String>,
) -> Result<HostTunnelStatus, DesktopError> {
    let mut store = load_store().await?;
    let target_id = id
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(ref target) = target_id {
        if target == "auto-quick-tunnel" {
            if valid_account_lease(&store).is_none() {
                return Err(DesktopError::BadRequest(
                    "Sign in to your Dimo account to use the Official Cloud Relay".to_string(),
                ));
            }
        } else if !store.saved.iter().any(|item| &item.id == target) {
            return Err(DesktopError::BadRequest("Unknown tunnel".to_string()));
        }
        store.active_id = Some(target.clone());
        store.enabled = true;
    } else {
        store.active_id = None;
        store.enabled = false;
    }
    store.pending = None;
    save_store(&store).await?;
    sync_relay().await;
    current_status().await
}

fn account_lease_changed(
    prev: Option<&AccountRelayLease>,
    next: Option<&AccountRelayLease>,
) -> bool {
    match (prev, next) {
        (Some(prev), Some(next)) => {
            prev.relay_host != next.relay_host
                || prev.relay_port != next.relay_port
                || prev.tenant_origin != next.tenant_origin
                || prev.server_id != next.server_id
                || prev.lease_token.trim() != next.lease_token.trim()
                || prev.expires_at != next.expires_at
        }
        (Some(_), None) | (None, Some(_)) => true,
        (None, None) => false,
    }
}

pub async fn set_account_relay_lease(
    mut lease: Option<AccountRelayLease>,
) -> Result<HostTunnelStatus, DesktopError> {
    if let Some(ref mut next) = lease {
        migrate_legacy_relay_domain(next);
    }
    let mut store = load_store().await?;
    let lease_changed = account_lease_changed(store.account_lease.as_ref(), lease.as_ref());
    store.account_lease = lease;
    if valid_account_lease(&store).is_none() {
        set_quick_tunnel_origin(None);
        if store.active_id.as_deref() == Some("auto-quick-tunnel") {
            store.active_id = store.saved.first().map(|item| item.id.clone());
        }
    } else if store.enabled && store.active_id.is_none() {
        store.active_id = Some("auto-quick-tunnel".to_string());
    }
    if lease_changed {
        set_quick_tunnel_origin(None);
        stop_quick_tunnel().await;
    }
    save_store(&store).await?;
    sync_relay().await;
    current_status().await
}

pub async fn start_create_host_tunnel(
    ctx: &DesktopWebServiceContext,
    address: String,
) -> Result<HostTunnelStatus, DesktopError> {
    super::web_service::ensure_listening(ctx).await?;
    let (endpoint, _) = parse_address(&address)?;
    let mut store = load_store().await?;
    let token = extract_relay_token(&address)
        .or_else(|| relay_token_for(&store, &endpoint.host, endpoint.port))
        .unwrap_or_else(|| format!("vbx_tun_{}", Uuid::new_v4().simple()));
    let command = install_command(&token, endpoint.port, &endpoint.host);
    remember_relay(&mut store, &endpoint.host, endpoint.port, &token);
    store.enabled = true;
    store.pending = Some(PendingSetup {
        host: endpoint.host,
        port: endpoint.port,
        token,
        command,
        created_at: Utc::now().to_rfc3339(),
    });
    save_store(&store).await?;
    sync_relay().await;
    current_status().await
}

pub async fn confirm_create_host_tunnel(
    ctx: &DesktopWebServiceContext,
) -> Result<HostTunnelStatus, DesktopError> {
    super::web_service::ensure_listening(ctx).await?;
    let store = load_store().await?;
    let relay = relay_snapshot().await;
    pending_setup_ready(&store, &relay).map_err(DesktopError::BadRequest)?;
    sync_relay().await;
    let _ = wait_until_relay_connected(Duration::from_secs(3)).await;
    let _ = promote_if_relay_already_up().await;
    current_status().await
}

pub async fn cancel_create_host_tunnel() -> Result<HostTunnelStatus, DesktopError> {
    let mut store = load_store().await?;
    store.pending = None;
    save_store(&store).await?;
    sync_relay().await;
    current_status().await
}

pub async fn remove_saved_host_tunnel(id: String) -> Result<HostTunnelStatus, DesktopError> {
    let mut store = load_store().await?;
    if let Some(item) = store.saved.iter().find(|item| item.id == id).cloned()
        && let Some(token) = item.token.as_deref()
    {
        remember_relay(&mut store, &item.host, item.port, token);
    }
    store.saved.retain(|item| item.id != id);
    if store.active_id.as_deref() == Some(id.as_str()) {
        store.active_id = store.saved.first().map(|item| item.id.clone());
    }
    save_store(&store).await?;
    sync_relay().await;
    current_status().await
}

#[cfg(test)]
mod tests {
    use super::{
        AccountRelayLease, ERR_NEED_COMMAND, HostTunnelStore, RelayState, RelaySyncMode,
        SavedTunnel, account_lease_changed, build_pairing_beacon_payload, decide_relay_sync_mode,
        merge_host_reachability, migrate_legacy_relay_domain, pending_setup_ready,
        relay::terminal_lease_rejection, relay_token_for, remember_relay,
    };

    #[test]
    fn published_plaintext_public_origins_stay_in_reachability() {
        let merged = merge_host_reachability(
            &["http://192.168.1.20:17891".to_string()],
            vec![
                remote_protocol::ReachabilityOrigin::published("http://203.0.113.10:13630"),
                remote_protocol::ReachabilityOrigin::published("https://gate.example.ts.net"),
            ],
        );
        assert_eq!(
            merged
                .iter()
                .map(|item| (item.origin.as_str(), item.kind.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("http://203.0.113.10:13630", "published"),
                ("https://gate.example.ts.net", "published"),
                ("http://192.168.1.20:17891", "lan"),
            ]
        );
    }

    #[test]
    fn published_origins_join_lan_and_drop_loopback() {
        let merged = merge_host_reachability(
            &[
                "http://127.0.0.1:17891".to_string(),
                "http://192.168.1.20:17891".to_string(),
            ],
            vec![remote_protocol::ReachabilityOrigin::published(
                "https://gate.example.ts.net",
            )],
        );
        assert_eq!(
            merged
                .iter()
                .map(|item| (item.origin.as_str(), item.kind.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("https://gate.example.ts.net", "published"),
                ("http://192.168.1.20:17891", "lan"),
            ]
        );
    }

    #[test]
    fn only_unrecoverable_relay_rejections_drop_the_lease() {
        assert_eq!(
            terminal_lease_rejection("relay rejected control session: host_revoked"),
            Some("host_revoked")
        );
        assert_eq!(
            terminal_lease_rejection("relay rejected control session: lease_expired"),
            Some("lease_expired")
        );
        assert_eq!(
            terminal_lease_rejection("relay rejected control session: relay_lease_unconfigured"),
            None
        );
        assert_eq!(terminal_lease_rejection("connection reset"), None);
    }

    #[test]
    fn removed_relay_keeps_token_for_reconnect() {
        let mut store = HostTunnelStore {
            enabled: true,
            active_id: Some("t1".to_string()),
            saved: vec![SavedTunnel {
                id: "t1".to_string(),
                origin: "http://203.0.113.10:13630".to_string(),
                host: "203.0.113.10".to_string(),
                port: 13630,
                kind: "relay".to_string(),
                token: Some("vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
                created_at: None,
            }],
            pending: None,
            relays: Vec::new(),
            account_lease: None,
        };
        let item = store.saved[0].clone();
        remember_relay(
            &mut store,
            &item.host,
            item.port,
            item.token.as_deref().unwrap(),
        );
        store.saved.clear();
        store.active_id = None;
        assert_eq!(
            relay_token_for(&store, "203.0.113.10", 13630).as_deref(),
            Some("vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }

    #[test]
    fn confirm_requires_a_generated_command_until_the_relay_is_saved() {
        let store = HostTunnelStore::default();
        let relay = RelayState::default();
        assert_eq!(
            pending_setup_ready(&store, &relay).unwrap_err(),
            ERR_NEED_COMMAND
        );
    }

    #[test]
    fn confirm_succeeds_after_the_generated_command_is_saved() {
        let store = HostTunnelStore {
            pending: Some(super::PendingSetup {
                host: "203.0.113.10".to_string(),
                port: 17891,
                token: "vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
                command: "curl".to_string(),
                created_at: "now".to_string(),
            }),
            ..HostTunnelStore::default()
        };
        assert!(pending_setup_ready(&store, &RelayState::default()).is_ok());
    }

    #[test]
    fn confirm_succeeds_when_pending_was_already_promoted() {
        let store = HostTunnelStore {
            enabled: true,
            active_id: Some("t1".to_string()),
            saved: vec![SavedTunnel {
                id: "t1".to_string(),
                origin: "http://203.0.113.10:17891".to_string(),
                host: "203.0.113.10".to_string(),
                port: 17891,
                kind: "relay".to_string(),
                token: Some("vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
                created_at: None,
            }],
            pending: None,
            relays: Vec::new(),
            account_lease: None,
        };
        let relay = RelayState {
            status: "connected".to_string(),
            error: None,
            connected_key: Some(
                "203.0.113.10:17891:vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            ),
        };
        assert!(pending_setup_ready(&store, &relay).is_ok());
    }

    #[test]
    fn official_quick_tunnel_requires_valid_account_lease_and_migrates_legacy_domain() {
        let signed_out_store = HostTunnelStore {
            enabled: true,
            ..HostTunnelStore::default()
        };
        let signed_out_status = super::status_from(&signed_out_store, &RelayState::default());
        assert!(
            !signed_out_status
                .saved
                .iter()
                .any(|item| item.id == "auto-quick-tunnel")
        );

        let mut legacy_lease = AccountRelayLease {
            lease_token: "vbx_rly_v1.payload.sig".to_string(),
            expires_at: chrono::Utc::now().timestamp() + 3600,
            relay_host: "vibex.xforever.xin".to_string(),
            relay_port: 443,
            tenant_origin: "https://vibex.xforever.xin/t/my-host".to_string(),
            host_id: "my-host".to_string(),
            lease_version: 1,
            server_id: Some("official-cn-main".to_string()),
            server_name: Some("官方主云中继节点 (华东)".to_string()),
        };
        assert!(migrate_legacy_relay_domain(&mut legacy_lease));
        assert_eq!(legacy_lease.relay_host, "dimo-ai.com");
        assert_eq!(legacy_lease.tenant_origin, "https://dimo-ai.com/t/my-host");
        assert!(!migrate_legacy_relay_domain(&mut legacy_lease));

        let signed_in_store = HostTunnelStore {
            enabled: true,
            account_lease: Some(legacy_lease),
            ..HostTunnelStore::default()
        };
        let signed_in_status = super::status_from(&signed_in_store, &RelayState::default());
        assert!(
            signed_in_status
                .saved
                .iter()
                .any(|item| item.id == "auto-quick-tunnel"
                    && item.origin == "https://dimo-ai.com/t/my-host"
                    && item.host == "dimo-ai.com"
                    && item.name.as_deref() == Some("官方主云中继节点 (华东)"))
        );
        assert_eq!(
            signed_in_status.active_id.as_deref(),
            Some("auto-quick-tunnel")
        );
    }

    #[test]
    fn relay_sync_mode_prevents_quick_tunnel_and_custom_relay_running_together() {
        let lease = AccountRelayLease {
            lease_token: "vbx_rly_v1.payload.sig".to_string(),
            expires_at: chrono::Utc::now().timestamp() + 3600,
            relay_host: "dimo-ai.com".to_string(),
            relay_port: 443,
            tenant_origin: "https://dimo-ai.com/t/my-host".to_string(),
            host_id: "my-host".to_string(),
            lease_version: 1,
            server_id: None,
            server_name: None,
        };
        let custom_saved = SavedTunnel {
            id: "custom-1".to_string(),
            origin: "http://203.0.113.10:17891".to_string(),
            host: "203.0.113.10".to_string(),
            port: 17891,
            kind: "relay".to_string(),
            token: Some("vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
            created_at: None,
        };

        let quick_active = HostTunnelStore {
            enabled: true,
            active_id: Some("auto-quick-tunnel".to_string()),
            saved: vec![custom_saved.clone()],
            account_lease: Some(lease.clone()),
            ..HostTunnelStore::default()
        };
        assert_eq!(
            decide_relay_sync_mode(&quick_active),
            RelaySyncMode::OfficialQuickTunnel
        );

        let default_quick = HostTunnelStore {
            enabled: true,
            active_id: None,
            saved: vec![custom_saved.clone()],
            account_lease: Some(lease.clone()),
            ..HostTunnelStore::default()
        };
        assert_eq!(
            decide_relay_sync_mode(&default_quick),
            RelaySyncMode::OfficialQuickTunnel
        );

        let custom_active = HostTunnelStore {
            enabled: true,
            active_id: Some("custom-1".to_string()),
            saved: vec![custom_saved],
            account_lease: Some(lease),
            ..HostTunnelStore::default()
        };
        assert_eq!(
            decide_relay_sync_mode(&custom_active),
            RelaySyncMode::SavedCustomRelay {
                host: "203.0.113.10".to_string(),
                port: 17891,
                token: "vbx_tun_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            }
        );
    }

    #[test]
    fn account_lease_changed_detects_token_and_expiry_renewal() {
        let base = AccountRelayLease {
            lease_token: "vbx_rly_v1.payload.sig1".to_string(),
            expires_at: 2_000_000_000,
            relay_host: "dimo-ai.com".to_string(),
            relay_port: 443,
            tenant_origin: "https://dimo-ai.com/t/my-host".to_string(),
            host_id: "my-host".to_string(),
            lease_version: 1,
            server_id: None,
            server_name: None,
        };
        assert!(!account_lease_changed(Some(&base), Some(&base)));
        let mut rotated_token = base.clone();
        rotated_token.lease_token = "vbx_rly_v1.payload.sig2".to_string();
        assert!(account_lease_changed(Some(&base), Some(&rotated_token)));
        let mut extended_expiry = base.clone();
        extended_expiry.expires_at += 86_400;
        assert!(account_lease_changed(Some(&base), Some(&extended_expiry)));
    }

    #[test]
    fn status_from_does_not_fabricate_connected_when_idle() {
        let store = HostTunnelStore {
            enabled: true,
            account_lease: Some(AccountRelayLease {
                lease_token: "vbx_rly_v1.payload.sig".to_string(),
                expires_at: chrono::Utc::now().timestamp() + 3600,
                relay_host: "dimo-ai.com".to_string(),
                relay_port: 443,
                tenant_origin: "https://dimo-ai.com/t/my-host".to_string(),
                host_id: "my-host".to_string(),
                lease_version: 1,
                server_id: None,
                server_name: None,
            }),
            ..HostTunnelStore::default()
        };
        let status = super::status_from(&store, &RelayState::default());
        assert_eq!(status.relay_state, "idle");
    }

    #[test]
    fn pairing_beacon_payload_includes_ttl_and_expires_at() {
        let payload = build_pairing_beacon_payload(
            "host-1",
            "https://dimo-ai.com/t/host-1",
            1_700_000_000,
            1_700_604_800,
        );
        assert_eq!(payload["ttl_seconds"], 604_800);
        assert_eq!(payload["expires_at"], 1_700_604_800);
        assert_eq!(payload["origin"], "https://dimo-ai.com/t/host-1");
    }
}
