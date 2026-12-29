use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::Duration,
};

use chrono::Utc;
use futures::{StreamExt, stream};
use remote_protocol::{CommandResponse, OperationId};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use url::Url;
use uuid::Uuid;

pub mod identity;
pub mod probe;
pub mod ssh;
pub mod sync;

#[cfg(test)]
use probe::pairing_token_from_input;

use super::{
    error::DesktopError,
    remote_desktop::{
        RemoteConnectOptions, RemoteDesktopRegistry, SecurityFloor, validate_base_url,
    },
};

pub const ACTIVE_PROFILE_ID: &str = "active-host-client";
pub const HOST_CLIENT_CHANGED: &str = "host-client-changed";
const STORE_FILE_NAME: &str = "host-client-profiles.json";
pub(crate) const DEFAULT_PORT: u16 = 17891;
const DISCOVERY_TIMEOUT: Duration = Duration::from_millis(400);
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const HOST_UPGRADE_TIMEOUT: Duration = Duration::from_secs(180);
const NEEDS_TOKEN: &str = "needs_token";
const HOST_UPDATE_UNREACHABLE: &str = "host_update_unreachable";

static RUNTIME: LazyLock<HostClientRuntime> = LazyLock::new(HostClientRuntime::new);

pub fn runtime() -> &'static HostClientRuntime {
    &RUNTIME
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct StoredState {
    #[serde(default)]
    pub(crate) active_profile_id: Option<String>,
    #[serde(default)]
    pub(crate) profiles: Vec<StoredProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) signed_in_account_id: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub(crate) archived_account_profiles: HashMap<String, Vec<StoredProfile>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) pending_cloud_deletes: Vec<self::sync::PendingCloudDelete>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct StoredProfile {
    pub(crate) id: String,
    pub(crate) origin: String,
    #[serde(default)]
    pub(crate) host_id: Option<String>,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) device_id: Option<String>,
    #[serde(default)]
    pub(crate) access_token: Option<String>,
    #[serde(default)]
    pub(crate) last_connected_at: Option<String>,
    #[serde(default)]
    pub(crate) needs_token: bool,
    #[serde(default)]
    pub(crate) provision_kind: Option<String>,
    #[serde(default)]
    pub(crate) provision: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) account_user_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) cloud_synced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) endpoints: Vec<remote_protocol::ReachabilityOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_good_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) trust_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) host_identity_pubkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) security_floor: Option<SecurityFloor>,
}

#[derive(Clone, Debug, Serialize)]
pub struct HostClientProfileView {
    pub id: String,
    pub origin: String,
    pub host_id: Option<String>,
    pub name: String,
    pub last_connected_at: Option<String>,
    pub needs_token: bool,
    pub has_credential: bool,
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_window_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provision_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provision: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub endpoints: Vec<remote_protocol::ReachabilityOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_identity_pubkey: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_floor: Option<SecurityFloor>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoveredHost {
    pub origin: String,
    pub host_id: Option<String>,
    pub name: Option<String>,
    pub saved: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ConnectHostRequest {
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default, deserialize_with = "probe::deserialize_flexible_endpoints")]
    pub endpoints: Vec<remote_protocol::ReachabilityOrigin>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ConnectHostResult {
    pub profile: HostClientProfileView,
    pub stopped_host: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct LocalSshTargetView {
    pub user: String,
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, Serialize)]
pub struct HostClientStatus {
    pub connected: bool,
    pub profile: Option<HostClientProfileView>,
    pub profiles: Vec<HostClientProfileView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_ssh: Option<LocalSshTargetView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_host_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SavedHostUpdateView {
    pub profile_id: String,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub reachable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyHostUpdateResult {
    pub from_version: String,
    pub to_version: String,
}

#[derive(Clone, Debug, Deserialize)]
struct HealthBody {
    status: Option<String>,
    ok: Option<bool>,
    host_id: Option<String>,
    name: Option<String>,
    version: Option<String>,
    /// Published Host family builds set this true. Source/debug Hosts set false.
    /// Older Servers omit it; treat missing as a published build.
    #[serde(default)]
    release: Option<bool>,
}

pub struct HostClientRuntime {
    path: PathBuf,
    client: reqwest::Client,
    probe_client: reqwest::Client,
    version_client: reqwest::Client,
    active: Mutex<HashMap<String, String>>,
    local_host_id: Mutex<Option<String>>,
}

pub use super::host_windows::{host_app_window_label, host_window_label};

impl Default for HostClientRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl HostClientRuntime {
    pub fn new() -> Self {
        Self::with_path(utils::assets::asset_dir().join(STORE_FILE_NAME))
    }

    pub fn with_path(path: PathBuf) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        Self {
            path,
            client: crate::http_client::configured_client_builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| crate::http_client::shared_http_client().clone()),
            probe_client: crate::http_client::configured_client_builder()
                .connect_timeout(DISCOVERY_TIMEOUT)
                .timeout(DISCOVERY_TIMEOUT)
                .build()
                .unwrap_or_else(|_| crate::http_client::shared_http_client().clone()),
            version_client: crate::http_client::configured_client_builder()
                .connect_timeout(VERSION_PROBE_TIMEOUT)
                .timeout(VERSION_PROBE_TIMEOUT)
                .build()
                .unwrap_or_else(|_| crate::http_client::shared_http_client().clone()),
            active: Mutex::new(HashMap::new()),
            local_host_id: Mutex::new(None),
        }
    }

    pub async fn set_local_host_id(&self, host_id: Option<String>) {
        *self.local_host_id.lock().await = host_id.filter(|value| !value.is_empty());
    }

    pub async fn status(
        &self,
        registry: &RemoteDesktopRegistry,
        window_label: &str,
    ) -> Result<HostClientStatus, DesktopError> {
        self.refresh_active(registry).await?;
        let state = self.load().await?;
        let lookup = host_app_window_label(window_label).unwrap_or(window_label);
        let active_snapshot = self.active.lock().await.clone();
        let active_id = active_snapshot.get(lookup).cloned();
        let profiles = views_with_active_windows(&state, active_id.as_deref(), &active_snapshot);
        let mut profile = active_id
            .as_deref()
            .and_then(|id| profiles.iter().find(|item| item.id == id).cloned());
        if let Some(current) = profile.as_mut()
            && let Some((origin, _, _)) =
                registry.active_route_info(lookup, ACTIVE_PROFILE_ID).await
        {
            current.origin = origin;
        }
        let local_host_id = self.local_host_id.lock().await.clone();
        Ok(HostClientStatus {
            connected: profile.is_some(),
            profile,
            profiles,
            local_ssh: local_ssh_target(),
            local_host_id,
        })
    }

    pub async fn list_profiles(&self) -> Result<Vec<HostClientProfileView>, DesktopError> {
        let state = self.load().await?;
        Ok(views(&state, None))
    }

    pub async fn probe_updates(&self) -> Result<Vec<SavedHostUpdateView>, DesktopError> {
        let latest = fetch_latest_host_version(&self.client).await;
        let state = self.load().await?;
        let mut updates = Vec::with_capacity(state.profiles.len());
        for profile in &state.profiles {
            let health = probe_health_version(&self.version_client, &profile.origin).await;
            let current_version = health.as_ref().and_then(|body| {
                body.version
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_string)
            });
            let reachable = health.is_some();
            let release = health.as_ref().is_none_or(is_release_host);
            let update_available = host_update_available(
                latest.as_deref(),
                current_version.as_deref(),
                reachable,
                release,
            );
            updates.push(SavedHostUpdateView {
                profile_id: profile.id.clone(),
                current_version,
                latest_version: latest.clone(),
                update_available,
                reachable,
            });
        }
        Ok(updates)
    }

    pub async fn apply_host_upgrade(
        &self,
        origin: &str,
        token: &str,
    ) -> Result<ApplyHostUpdateResult, DesktopError> {
        let response = crate::http_client::shared_http_client()
            .post(format!("{origin}/api/v1/call/apply_host_upgrade"))
            .timeout(HOST_UPGRADE_TIMEOUT)
            .bearer_auth(token)
            .header("x-dimo-protocol-version", remote_protocol::PROTOCOL_VERSION)
            .json(&serde_json::json!({
                "operation_id": OperationId::new(),
                "args": {}
            }))
            .send()
            .await
            .map_err(|_| DesktopError::BadRequest(HOST_UPDATE_UNREACHABLE.to_string()))?;
        let status = response.status();
        let body = response
            .bytes()
            .await
            .map_err(|_| DesktopError::BadRequest(HOST_UPDATE_UNREACHABLE.to_string()))?;
        if !status.is_success() {
            if let Ok(envelope) = serde_json::from_slice::<remote_protocol::ErrorEnvelope>(&body) {
                return Err(DesktopError::BadRequest(envelope.message));
            }
            return Err(DesktopError::BadRequest(
                HOST_UPDATE_UNREACHABLE.to_string(),
            ));
        }
        let payload = serde_json::from_slice::<CommandResponse<ApplyHostUpdateResult>>(&body)
            .map_err(internal)?;
        Ok(payload.data)
    }

    pub async fn windows_bound_to(&self, profile_id: &str) -> Vec<String> {
        self.active
            .lock()
            .await
            .iter()
            .filter(|(_, bound)| *bound == profile_id)
            .map(|(window, _)| window.clone())
            .collect()
    }

    pub async fn unbind_window(&self, window_label: &str) {
        self.active.lock().await.remove(window_label);
    }

    pub async fn bind_window(
        &self,
        registry: &RemoteDesktopRegistry,
        profile_id: &str,
        origin: &str,
        token: String,
    ) -> Result<String, DesktopError> {
        let stored = self
            .load()
            .await
            .ok()
            .and_then(|state| state.profiles.into_iter().find(|p| p.id == profile_id));
        let options = probe::build_remote_connect_options(stored.as_ref(), origin);
        self.bind_window_with_options(registry, profile_id, origin, token, options)
            .await
    }

    pub(super) async fn bind_window_with_options(
        &self,
        registry: &RemoteDesktopRegistry,
        profile_id: &str,
        origin: &str,
        token: String,
        options: RemoteConnectOptions,
    ) -> Result<String, DesktopError> {
        let target_window = host_window_label(profile_id);
        registry
            .connect_with_options(&target_window, ACTIVE_PROFILE_ID, origin, token, options)
            .await?;
        self.active
            .lock()
            .await
            .insert(target_window.clone(), profile_id.to_string());
        Ok(target_window)
    }

    pub async fn bind_saved_profile_window(
        &self,
        registry: &RemoteDesktopRegistry,
        profile_id: &str,
    ) -> Result<(), DesktopError> {
        let state = self.load().await?;
        let Some(profile) = state.profiles.into_iter().find(|p| p.id == profile_id) else {
            return Err(DesktopError::NotFound(
                "saved Host was not found".to_string(),
            ));
        };
        let Some(token) = profile.access_token.clone().filter(|t| !t.is_empty()) else {
            return Err(DesktopError::BadRequest(NEEDS_TOKEN.to_string()));
        };
        let origin = profile.origin.clone();
        let options = probe::build_remote_connect_options(Some(&profile), &origin);
        self.bind_window_with_options(registry, profile_id, &origin, token, options)
            .await?;
        Ok(())
    }

    /// Window close is async. A saved-Host reconnect may reuse the same label
    /// before this runs; skip teardown when that replacement is already live.
    pub async fn drop_binding_for_destroyed_window(
        &self,
        registry: &RemoteDesktopRegistry,
        window_label: &str,
        window_still_open: bool,
    ) {
        if window_still_open {
            return;
        }
        self.unbind_window(window_label).await;
        registry.disconnect_window(window_label).await;
    }

    pub async fn discover(&self) -> Result<Vec<DiscoveredHost>, DesktopError> {
        let saved = self.load().await?;
        let skip_host_id = self.local_host_id.lock().await.clone();
        let own_ips: Vec<_> = utils::net::lan_ipv4_addrs()
            .into_iter()
            .map(|ip| ip.to_string())
            .collect();
        let candidates = utils::net::lan_probe_ipv4s();
        let probe = self.probe_client.clone();
        let probed: Vec<_> = stream::iter(candidates)
            .map(move |ip| {
                let probe = probe.clone();
                async move { probe_origin_with(&probe, format!("http://{ip}:{DEFAULT_PORT}")).await }
            })
            .buffer_unordered(48)
            .collect()
            .await;
        let mut found = Vec::new();
        let mut seen = HashSet::new();
        for result in probed {
            let Some(host) = result else {
                continue;
            };
            if own_ips.iter().any(|ip| host.origin.contains(ip)) {
                continue;
            }
            if skip_host_id
                .as_ref()
                .is_some_and(|id| host.host_id.as_ref() == Some(id))
            {
                continue;
            }
            let key = host.host_id.clone().unwrap_or_else(|| host.origin.clone());
            if !seen.insert(key) {
                continue;
            }
            found.push(host);
        }
        found.sort_by(|left, right| left.origin.cmp(&right.origin));
        Ok(found
            .into_iter()
            .map(|host| DiscoveredHost {
                saved: saved
                    .profiles
                    .iter()
                    .any(|profile| same_host(profile, host.host_id.as_deref(), &host.origin)),
                origin: host.origin,
                host_id: host.host_id,
                name: host.name,
            })
            .collect())
    }

    pub async fn connect(
        &self,
        caller_window: &str,
        registry: &RemoteDesktopRegistry,
        request: ConnectHostRequest,
    ) -> Result<ConnectHostResult, DesktopError> {
        let mut state = self.load().await?;
        let selected = request
            .profile_id
            .as_deref()
            .and_then(|id| state.profiles.iter().find(|profile| profile.id == id))
            .cloned();
        let supplied_token = request
            .token
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let parsed_pairing = supplied_token.map(probe::parse_pairing_input);
        let stored_token = selected
            .as_ref()
            .and_then(|profile| profile.access_token.clone())
            .filter(|value| !value.is_empty());
        let device_name = local_device_name();
        let mut security = probe::HostRequestSecurity::from_profile(
            selected.as_ref(),
            parsed_pairing.as_ref().and_then(|p| p.host_id.as_deref()),
            parsed_pairing
                .as_ref()
                .and_then(|p| p.host_identity_pubkey.as_deref()),
        );
        let origin = self
            .resolve_origin_for_connect(
                &request,
                selected.as_ref(),
                parsed_pairing.as_ref(),
                &mut security,
            )
            .await?;

        let (credential, auth_e2ee) = if let Some(token) = supplied_token {
            match probe::obtain_device_credential(
                &self.client,
                &origin,
                token,
                &device_name,
                &security,
            )
            .await
            {
                Ok(result) => result,
                Err(error) if is_needs_token(&error) => {
                    if let Some(profile) = selected.as_ref() {
                        mark_needs_token(&mut state, &profile.id);
                        self.save(&state).await?;
                    }
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        } else if let Some(token) = stored_token {
            match probe::verify_device_token(&self.client, &origin, &token, &security).await {
                Ok((_, e2ee)) => (
                    DeviceCredentialParts {
                        device_id: selected
                            .as_ref()
                            .and_then(|profile| profile.device_id.clone()),
                        access_token: token,
                    },
                    e2ee,
                ),
                Err(error) if is_needs_token(&error) => {
                    if let Some(profile) = selected.as_ref() {
                        mark_needs_token(&mut state, &profile.id);
                        self.save(&state).await?;
                    }
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        } else {
            return Err(DesktopError::BadRequest(NEEDS_TOKEN.to_string()));
        };

        let (capabilities, caps_e2ee) = probe::fetch_capabilities_with_e2ee(
            &self.client,
            &origin,
            &credential.access_token,
            &security,
        )
        .await
        .map_err(|error| {
            if is_needs_token(&error) {
                DesktopError::BadRequest(NEEDS_TOKEN.to_string())
            } else {
                error
            }
        })?;
        let verified_e2ee = caps_e2ee.or(auth_e2ee);
        let host_id = empty_to_none(capabilities.host_id);
        let discovered_name = probe::discover_name(&self.client, &origin).await;
        let name = selected
            .as_ref()
            .map(|profile| profile.name.clone())
            .filter(|value| !value.is_empty() && !value.contains("127.0.0.1"))
            .or_else(|| {
                discovered_name.filter(|value| !value.is_empty() && !value.contains("127.0.0.1"))
            })
            .or_else(|| {
                selected
                    .as_ref()
                    .map(|profile| profile.name.clone())
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or_else(|| origin.clone());

        let origin_for_bind = origin.clone();
        let now = Utc::now().to_rfc3339();
        let profile_id = upsert_profile(
            &mut state,
            selected.as_ref().map(|profile| profile.id.as_str()),
            origin,
            host_id,
            name,
            credential.clone(),
            now,
        );
        let mut bound_profile = None;
        if let Some(profile) = state.profiles.iter_mut().find(|item| item.id == profile_id) {
            profile.last_good_origin = Some(origin_for_bind.clone());
            for ep in capabilities.reachability {
                if !profile
                    .endpoints
                    .iter()
                    .any(|existing| existing.origin == ep.origin)
                {
                    profile.endpoints.push(ep);
                }
            }
            if profile.trust_source.is_none() {
                profile.trust_source = Some("paired".to_string());
            }
            probe::apply_tofu_e2ee_pinning(profile, &origin_for_bind, verified_e2ee.as_ref());
            bound_profile = Some(profile.clone());
        }
        state.active_profile_id = None;
        self.save(&state).await?;

        self.bind_window_with_options(
            registry,
            &profile_id,
            &origin_for_bind,
            credential.access_token.clone(),
            probe::build_remote_connect_options(bound_profile.as_ref(), &origin_for_bind),
        )
        .await?;

        let target_window = host_window_label(&profile_id);
        let bound_here = caller_window == target_window;
        let views = views(&state, bound_here.then_some(profile_id.as_str()));
        let profile = views
            .into_iter()
            .find(|item| item.id == profile_id)
            .expect("connected profile");
        Ok(ConnectHostResult {
            profile,
            stopped_host: false,
        })
    }

    pub async fn disconnect_window(
        &self,
        registry: &RemoteDesktopRegistry,
        window_label: &str,
    ) -> Result<(), DesktopError> {
        let root = host_app_window_label(window_label)
            .unwrap_or(window_label)
            .to_string();
        registry.disconnect_window(&root).await;
        self.unbind_window(&root).await;
        Ok(())
    }

    pub async fn delete(
        &self,
        registry: &RemoteDesktopRegistry,
        profile_id: &str,
    ) -> Result<Vec<String>, DesktopError> {
        let mut state = self.load().await?;
        let Some(index) = state
            .profiles
            .iter()
            .position(|profile| profile.id == profile_id)
        else {
            return Err(DesktopError::NotFound(
                "saved Host was not found".to_string(),
            ));
        };
        let removed = state.profiles.remove(index);
        self::sync::record_pending_cloud_delete(&mut state, &removed);
        remove_saved_ssh_host_file(&self.path, profile_id);
        let bound_windows = self.windows_bound_to(profile_id).await;
        for window in &bound_windows {
            registry.disconnect_window(window).await;
            self.unbind_window(window).await;
        }
        if state.active_profile_id.as_deref() == Some(profile_id) {
            state.active_profile_id = None;
        }
        self.save(&state).await?;
        if let (Some(device_id), Some(token)) = (
            removed.device_id.as_deref(),
            removed.access_token.as_deref(),
        ) {
            let security = probe::HostRequestSecurity::from_profile(Some(&removed), None, None);
            let _ = probe::revoke_remote_device(
                &self.client,
                &removed.origin,
                device_id,
                token,
                &security,
            )
            .await;
        }
        Ok(bound_windows)
    }

    pub async fn upsert_provisioned(
        &self,
        draft_id: Option<&str>,
        origin: String,
        name: Option<String>,
        provision_kind: String,
        provision: Option<serde_json::Value>,
    ) -> Result<HostClientProfileView, DesktopError> {
        let origin = normalize_origin(&origin)?;
        let kind = provision_kind.trim();
        if kind.is_empty() {
            return Err(DesktopError::BadRequest(
                "provision kind is required".to_string(),
            ));
        }
        let mut state = self.load().await?;
        let now = Utc::now().to_rfc3339();
        let account_owner = state.signed_in_account_id.clone();
        let named = name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let display_name = named.clone().unwrap_or_else(|| origin.clone());
        let target_key = provision_target_key(kind, provision.as_ref());
        let existing_index = draft_id
            .and_then(|id| state.profiles.iter().position(|profile| profile.id == id))
            .or_else(|| {
                target_key.as_ref().and_then(|key| {
                    state.profiles.iter().position(|profile| {
                        provision_target_key(
                            profile.provision_kind.as_deref().unwrap_or(""),
                            profile.provision.as_ref(),
                        )
                        .as_ref()
                            == Some(key)
                    })
                })
            })
            .or_else(|| {
                state
                    .profiles
                    .iter()
                    .position(|profile| profile.origin == origin)
            });
        let id = if let Some(index) = existing_index {
            let profile = &mut state.profiles[index];
            profile.origin = origin.clone();
            if named.is_some() || profile.name.is_empty() || profile.name == profile.origin {
                profile.name = display_name.clone();
            }
            profile.provision_kind = Some(kind.to_string());
            profile.provision = provision;
            if profile.account_user_id.is_none() {
                profile.account_user_id = account_owner;
            }
            profile.cloud_synced = false;
            profile.updated_at = Some(now);
            profile.id.clone()
        } else {
            let id = Uuid::new_v4().to_string();
            state.profiles.push(StoredProfile {
                id: id.clone(),
                origin: origin.clone(),
                host_id: None,
                name: display_name,
                device_id: None,
                access_token: None,
                last_connected_at: None,
                needs_token: true,
                provision_kind: Some(kind.to_string()),
                provision,
                account_user_id: account_owner,
                cloud_synced: false,
                updated_at: Some(now),
                ..StoredProfile::default()
            });
            id
        };
        self.save(&state).await?;
        if let Some(profile) = state.profiles.iter().find(|profile| profile.id == id) {
            write_saved_ssh_host_file(&self.path, profile);
        }
        Ok(views(&state, None)
            .into_iter()
            .find(|profile| profile.id == id)
            .expect("upserted profile"))
    }

    pub async fn profile(
        &self,
        profile_id: &str,
    ) -> Result<Option<HostClientProfileView>, DesktopError> {
        let state = self.load().await?;
        Ok(views(&state, None)
            .into_iter()
            .find(|profile| profile.id == profile_id))
    }

    pub async fn access_token(&self, profile_id: &str) -> Result<Option<String>, DesktopError> {
        let state = self.load().await?;
        Ok(state
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .and_then(|profile| profile.access_token.clone())
            .filter(|token| !token.is_empty()))
    }

    async fn refresh_active(&self, registry: &RemoteDesktopRegistry) -> Result<(), DesktopError> {
        let entries: Vec<(String, String)> = self
            .active
            .lock()
            .await
            .iter()
            .map(|(window, profile_id)| (window.clone(), profile_id.clone()))
            .collect();
        if entries.is_empty() {
            return Ok(());
        }
        let mut state = self.load().await?;
        let mut needs_token = false;
        for (window, profile_id) in entries {
            let Some(profile) = state
                .profiles
                .iter()
                .find(|profile| profile.id == profile_id)
                .cloned()
            else {
                registry.disconnect_window(&window).await;
                self.unbind_window(&window).await;
                continue;
            };
            let Some(token) = profile.access_token.clone() else {
                self.forget_window(registry, &mut state, &window, &profile_id)
                    .await?;
                continue;
            };
            let security = probe::HostRequestSecurity::from_profile(Some(&profile), None, None);
            match probe::verify_device_token(&self.client, &profile.origin, &token, &security).await
            {
                Ok(_) => {}
                Err(error) if is_needs_token(&error) => {
                    mark_needs_token(&mut state, &profile_id);
                    self.forget_window(registry, &mut state, &window, &profile_id)
                        .await?;
                    needs_token = true;
                }
                Err(_) => {
                    // An advertised origin can be unreachable (SSH tunnel, LAN
                    // address, brief network blip) while the window still has a
                    // live connection. Only a revoked credential drops it.
                }
            }
        }
        if needs_token {
            return Err(DesktopError::BadRequest(NEEDS_TOKEN.to_string()));
        }
        Ok(())
    }

    async fn forget_window(
        &self,
        registry: &RemoteDesktopRegistry,
        state: &mut StoredState,
        window_label: &str,
        profile_id: &str,
    ) -> Result<(), DesktopError> {
        registry.disconnect_window(window_label).await;
        self.unbind_window(window_label).await;
        if state.active_profile_id.as_deref() == Some(profile_id) {
            state.active_profile_id = None;
        }
        self.save(state).await
    }

    pub(crate) fn store_path(&self) -> &Path {
        &self.path
    }

    pub(crate) async fn local_host_id(&self) -> Option<String> {
        self.local_host_id.lock().await.clone()
    }

    pub(crate) async fn active_bound_profile_ids(&self) -> HashSet<String> {
        self.active.lock().await.values().cloned().collect()
    }

    pub(crate) async fn disconnect_bound_profiles(
        &self,
        registry: &RemoteDesktopRegistry,
        profile_ids: &[String],
    ) -> Vec<String> {
        let mut closed = Vec::new();
        for profile_id in profile_ids {
            let windows = self.windows_bound_to(profile_id).await;
            for window in windows {
                registry.disconnect_window(&window).await;
                self.unbind_window(&window).await;
                closed.push(window);
            }
        }
        closed
    }

    pub(crate) async fn load_state(&self) -> Result<StoredState, DesktopError> {
        self.load().await
    }

    pub(crate) async fn save_state(&self, state: &StoredState) -> Result<(), DesktopError> {
        self.save(state).await
    }

    async fn load(&self) -> Result<StoredState, DesktopError> {
        if !self.path.exists() {
            return Ok(StoredState::default());
        }
        let bytes = tokio::fs::read(&self.path).await.map_err(internal)?;
        let mut state: StoredState = serde_json::from_slice(&bytes).map_err(internal)?;
        if collapse_provisioned_duplicates(&mut state) {
            self.save(&state).await?;
        }
        Ok(state)
    }

    async fn save(&self, state: &StoredState) -> Result<(), DesktopError> {
        if let Some(parent) = self.path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(internal)?;
        }
        let encoded = serde_json::to_vec_pretty(state).map_err(internal)?;
        tokio::fs::write(&self.path, encoded)
            .await
            .map_err(internal)?;
        restrict_store(&self.path);
        Ok(())
    }
}

async fn probe_origin_with(client: &reqwest::Client, origin: String) -> Option<DiscoveredProbe> {
    let url = format!("{origin}/health");
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.json::<HealthBody>().await.ok()?;
    parse_health(&origin, body)
}

struct DiscoveredProbe {
    origin: String,
    host_id: Option<String>,
    name: Option<String>,
}

#[derive(Clone)]
struct DeviceCredentialParts {
    device_id: Option<String>,
    access_token: String,
}

fn parse_health(origin: &str, body: HealthBody) -> Option<DiscoveredProbe> {
    let ok = body.status.as_deref() == Some("ok") || body.ok == Some(true);
    if !ok {
        return None;
    }
    Some(DiscoveredProbe {
        origin: origin.trim_end_matches('/').to_string(),
        host_id: empty_to_none(body.host_id.unwrap_or_default()),
        name: empty_to_none(body.name.unwrap_or_default()),
    })
}

fn views(state: &StoredState, active_id: Option<&str>) -> Vec<HostClientProfileView> {
    let empty = HashMap::new();
    views_with_active_windows(state, active_id, &empty)
}

fn views_with_active_windows(
    state: &StoredState,
    active_id: Option<&str>,
    active_windows: &HashMap<String, String>,
) -> Vec<HostClientProfileView> {
    let mut profiles: Vec<_> = state
        .profiles
        .iter()
        .map(|profile| {
            let connected_window_label = active_windows
                .iter()
                .find_map(|(window, bound_id)| (bound_id == &profile.id).then(|| window.clone()));
            HostClientProfileView {
                id: profile.id.clone(),
                origin: profile.origin.clone(),
                host_id: profile.host_id.clone(),
                name: if profile.name.is_empty() {
                    profile.origin.clone()
                } else {
                    profile.name.clone()
                },
                last_connected_at: profile.last_connected_at.clone(),
                needs_token: profile.needs_token || profile.access_token.is_none(),
                has_credential: profile.access_token.is_some() && !profile.needs_token,
                connected: active_id == Some(profile.id.as_str()),
                connected_window_label,
                provision_kind: profile.provision_kind.clone(),
                provision: profile.provision.clone(),
                endpoints: profile.endpoints.clone(),
                trust_source: profile.trust_source.clone(),
                host_identity_pubkey: profile.host_identity_pubkey.clone(),
                security_floor: profile.security_floor,
            }
        })
        .collect();
    profiles.sort_by(|left, right| {
        right
            .connected
            .cmp(&left.connected)
            .then(right.last_connected_at.cmp(&left.last_connected_at))
            .then(left.name.cmp(&right.name))
    });
    profiles
}

fn upsert_profile(
    state: &mut StoredState,
    selected_id: Option<&str>,
    origin: String,
    host_id: Option<String>,
    name: String,
    credential: DeviceCredentialParts,
    now: String,
) -> String {
    let account_owner = state.signed_in_account_id.clone();
    let existing_index = selected_id
        .and_then(|id| state.profiles.iter().position(|profile| profile.id == id))
        .or_else(|| {
            state
                .profiles
                .iter()
                .position(|profile| same_host(profile, host_id.as_deref(), &origin))
        });
    if let Some(index) = existing_index {
        let profile = &mut state.profiles[index];
        profile.origin = origin;
        if host_id.is_some() {
            profile.host_id = host_id;
        }
        profile.name = name;
        profile.device_id = credential.device_id.or(profile.device_id.clone());
        profile.access_token = Some(credential.access_token);
        profile.last_connected_at = Some(now.clone());
        profile.needs_token = false;
        if profile.account_user_id.is_none() {
            profile.account_user_id = account_owner;
        }
        profile.cloud_synced = false;
        profile.updated_at = Some(now);
        return profile.id.clone();
    }
    let id = Uuid::new_v4().to_string();
    state.profiles.push(StoredProfile {
        id: id.clone(),
        origin,
        host_id,
        name,
        device_id: credential.device_id,
        access_token: Some(credential.access_token),
        last_connected_at: Some(now.clone()),
        needs_token: false,
        provision_kind: None,
        provision: None,
        account_user_id: account_owner,
        cloud_synced: false,
        updated_at: Some(now),
        ..StoredProfile::default()
    });
    id
}

fn mark_needs_token(state: &mut StoredState, profile_id: &str) {
    if let Some(profile) = state
        .profiles
        .iter_mut()
        .find(|profile| profile.id == profile_id)
    {
        profile.access_token = None;
        profile.device_id = None;
        profile.needs_token = true;
        profile.cloud_synced = false;
        profile.updated_at = Some(Utc::now().to_rfc3339());
    }
}

fn same_host(profile: &StoredProfile, host_id: Option<&str>, origin: &str) -> bool {
    if let (Some(saved), Some(found)) = (profile.host_id.as_deref(), host_id) {
        return saved == found;
    }
    profile.origin == origin
}

fn hosts_dir(store_path: &Path) -> PathBuf {
    store_path.parent().unwrap_or(store_path).join("hosts")
}

pub(crate) fn ssh_host_alias(name: &str) -> String {
    let alias = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    let alias = alias
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let alias: String = alias.chars().take(32).collect();
    if alias.is_empty() {
        "host".to_string()
    } else {
        alias
    }
}

pub(crate) fn format_ssh_host_config(
    name: &str,
    alias: &str,
    host: &str,
    user: &str,
    port: u64,
    jump: Option<&str>,
) -> String {
    let mut body = format!(
        "# Dimo Host: {name}\nHost {alias}\n  HostName {host}\n  User {user}\n  Port {port}\n"
    );
    if let Some(jump) = jump.map(str::trim).filter(|value| !value.is_empty()) {
        body.push_str("  ProxyJump ");
        body.push_str(jump);
        body.push('\n');
    }
    body
}

pub(crate) fn write_saved_ssh_host_file(store_path: &Path, profile: &StoredProfile) {
    if profile.provision_kind.as_deref() != Some("ssh") {
        return;
    }
    let Some(provision) = profile.provision.as_ref() else {
        return;
    };
    let Some(host) = provision
        .get("host")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    let Some(user) = provision
        .get("user")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    let port = provision
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .filter(|port| *port > 0)
        .unwrap_or(22);
    let jump = provision
        .get("jump")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let alias = ssh_host_alias(&profile.name);
    let content = format_ssh_host_config(&profile.name, &alias, host, user, port, jump);
    let dir = hosts_dir(store_path);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(format!("{}.sshconfig", profile.id));
    if std::fs::write(&path, content).is_ok() {
        restrict_store(&path);
    }
}

pub(crate) fn remove_saved_ssh_host_file(store_path: &Path, profile_id: &str) {
    let path = hosts_dir(store_path).join(format!("{profile_id}.sshconfig"));
    let _ = std::fs::remove_file(path);
}

fn local_ssh_target() -> Option<LocalSshTargetView> {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())?;
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("localhost"))
        .or_else(|| {
            let mut command = std::process::Command::new("hostname");
            utils::process::configure_std_command_no_window(&mut command);
            let output = command.output().ok()?;
            let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if name.is_empty() || name.eq_ignore_ascii_case("localhost") {
                None
            } else {
                Some(name)
            }
        })?;
    Some(LocalSshTargetView {
        user,
        host,
        port: 22,
    })
}

pub(crate) fn provision_target_key(
    kind: &str,
    provision: Option<&serde_json::Value>,
) -> Option<String> {
    let kind = kind.trim();
    if kind.is_empty() || kind == "manual" || kind == "discovered" {
        return None;
    }
    let provision = provision?.as_object()?;
    let host = provision
        .get("host")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let user = provision
        .get("user")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let port = provision
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(22);
    Some(format!("{kind}\n{user}\n{host}\n{port}"))
}

fn collapse_provisioned_duplicates(state: &mut StoredState) -> bool {
    let mut keepers: HashMap<String, usize> = HashMap::new();
    let mut drop = HashSet::new();
    for (index, profile) in state.profiles.iter().enumerate() {
        let Some(key) = provision_target_key(
            profile.provision_kind.as_deref().unwrap_or(""),
            profile.provision.as_ref(),
        ) else {
            continue;
        };
        if let Some(&kept) = keepers.get(&key) {
            let kept_profile = &state.profiles[kept];
            let keep_current = match (
                profile.access_token.is_some(),
                kept_profile.access_token.is_some(),
            ) {
                (true, false) => true,
                (false, true) => false,
                _ => profile.last_connected_at >= kept_profile.last_connected_at,
            };
            if keep_current {
                drop.insert(kept);
                keepers.insert(key, index);
            } else {
                drop.insert(index);
            }
        } else {
            keepers.insert(key, index);
        }
    }
    if drop.is_empty() {
        return false;
    }
    let mut merged = Vec::with_capacity(state.profiles.len() - drop.len());
    for (index, profile) in state.profiles.drain(..).enumerate() {
        if !drop.contains(&index) {
            merged.push(profile);
        }
    }
    state.profiles = merged;
    true
}

pub fn advertised_connect_origin(origin: &str, provision: Option<&serde_json::Value>) -> String {
    let origin = origin.trim().trim_end_matches('/');
    if !origin.is_empty() && !is_loopback_http_origin(origin) {
        return origin.to_string();
    }
    origin_from_provision(provision).unwrap_or_else(|| origin.to_string())
}

/// An explicit connect origin wins, including a live SSH tunnel on loopback.
/// Advertised Host addresses only replace a stored loopback when the caller
/// did not pass an origin (reconnect from a saved profile).
pub(crate) fn resolve_connect_origin(
    requested: Option<&str>,
    stored: Option<&str>,
    provision: Option<&serde_json::Value>,
) -> String {
    let requested = requested
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.trim_end_matches('/').to_string());
    if let Some(origin) = requested {
        return origin;
    }
    advertised_connect_origin(stored.unwrap_or(""), provision)
}

pub(crate) fn is_loopback_http_origin(origin: &str) -> bool {
    let candidate = if origin.contains("://") {
        origin.to_string()
    } else {
        format!("http://{origin}")
    };
    match Url::parse(&candidate) {
        Ok(url) => matches!(
            url.host_str()
                .map(|host| host.to_ascii_lowercase())
                .as_deref(),
            Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
        ),
        Err(_) => false,
    }
}

fn origin_from_provision(provision: Option<&serde_json::Value>) -> Option<String> {
    let provision = provision?;
    if let Some(addresses) = provision
        .get("addresses")
        .and_then(serde_json::Value::as_array)
    {
        for address in addresses {
            let Some(value) = address.as_str() else {
                continue;
            };
            let value = value.trim().trim_end_matches('/');
            if !value.is_empty() && !is_loopback_http_origin(value) {
                return Some(value.to_string());
            }
        }
    }
    let host = provision
        .get("host")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && !is_loopback_http_origin(value))?;
    let port = provision
        .get("servicePort")
        .and_then(serde_json::Value::as_u64)
        .filter(|port| *port > 0 && *port <= u64::from(u16::MAX))
        .unwrap_or(u64::from(DEFAULT_PORT));
    Some(format!("http://{host}:{port}"))
}

pub(crate) fn normalize_origin(value: &str) -> Result<String, DesktopError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(DesktopError::BadRequest(
            "Host address is required".to_string(),
        ));
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let mut url = Url::parse(&with_scheme)
        .map_err(|error| DesktopError::BadRequest(format!("invalid Host address: {error}")))?;
    if url.scheme() == "http" && url.port().is_none() && !trimmed.contains(":80") {
        url.set_port(Some(DEFAULT_PORT))
            .map_err(|_| DesktopError::BadRequest("invalid Host address".to_string()))?;
    }
    validate_base_url(url.as_str())
}

fn local_device_name() -> String {
    utils::net::local_hostname()
        .map(|name| format!("Dimo ({name})"))
        .unwrap_or_else(|| "Dimo Workstation".to_string())
        .chars()
        .take(128)
        .collect()
}

async fn fetch_latest_host_version(client: &reqwest::Client) -> Option<String> {
    probe::fetch_latest_host_version(client).await
}

async fn probe_health_version(client: &reqwest::Client, origin: &str) -> Option<HealthBody> {
    let response = client.get(format!("{origin}/health")).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.json::<HealthBody>().await.ok()?;
    let ok = body.status.as_deref() == Some("ok") || body.ok == Some(true);
    ok.then_some(body)
}

fn is_release_host(body: &HealthBody) -> bool {
    body.release != Some(false)
}

fn host_update_available(
    latest: Option<&str>,
    current: Option<&str>,
    reachable: bool,
    release: bool,
) -> bool {
    release
        && reachable
        && latest
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_some_and(|latest| {
                current
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .is_none_or(|current| utils::version::is_newer(latest, current))
            })
}

fn empty_to_none(value: String) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn is_needs_token(error: &DesktopError) -> bool {
    matches!(error, DesktopError::BadRequest(message) if message == NEEDS_TOKEN)
}

fn internal(error: impl std::fmt::Display) -> DesktopError {
    DesktopError::Internal(error.to_string())
}

fn restrict_store(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests;
