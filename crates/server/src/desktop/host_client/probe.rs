//! Happy Eyeballs multi-endpoint selection, full `dimo-pairing:` parsing,
//! relay beacon resolution, E2EE v2 TOFU pinning, and `HostAccessGrant` exchange
//! for Desktop `host_client`.

use std::time::Duration;

use remote_protocol::{
    DeviceCredential, ReachabilityOrigin, RedeemHostAccessGrantRequest, RedeemPairingRequest,
    ServerCapabilities,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    DeviceCredentialParts, HealthBody, NEEDS_TOKEN, StoredProfile,
    identity::{extract_grant_jti, sign_host_grant_pop},
};
use crate::{
    desktop::{
        error::DesktopError,
        remote_desktop::{RemoteConnectOptions, SecurityFloor, requires_e2ee, validate_base_url},
    },
    host::connectivity::e2ee_client::{
        self, E2eeClientSession, E2eeHandshakeOptions, E2eeHandshakeVersion,
    },
};

#[derive(Debug, Clone, Default)]
pub(super) struct HostRequestSecurity {
    pub expected_host_id: Option<String>,
    pub expected_host_pubkey: Option<String>,
    pub security_floor: SecurityFloor,
    verified_route: Option<(String, E2eeClientSession)>,
}

impl HostRequestSecurity {
    pub(super) fn from_profile(
        profile: Option<&StoredProfile>,
        fallback_host_id: Option<&str>,
        fallback_host_pubkey: Option<&str>,
    ) -> Self {
        let expected_host_id = profile
            .and_then(|p| p.host_id.as_deref())
            .or(fallback_host_id)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let expected_host_pubkey = profile
            .and_then(|p| p.host_identity_pubkey.as_deref())
            .or(fallback_host_pubkey)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let security_floor = profile
            .and_then(|p| p.security_floor)
            .unwrap_or(if expected_host_pubkey.is_some() {
                SecurityFloor::E2eeRequired
            } else {
                SecurityFloor::PlaintextAllowed
            });
        Self {
            expected_host_id,
            expected_host_pubkey,
            security_floor,
            verified_route: None,
        }
    }

    fn handshake_options(&self) -> E2eeHandshakeOptions {
        E2eeHandshakeOptions {
            expected_host_id: self.expected_host_id.clone(),
            expected_host_pubkey: self.expected_host_pubkey.clone(),
            now_unix_sec: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct ParsedPairingInput {
    pub host_id: Option<String>,
    pub host_identity_pubkey: Option<String>,
    pub pairing_token: String,
    pub reachability: Vec<ReachabilityOrigin>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct BeaconLookupResult {
    pub host_id: String,
    pub origin: String,
}

#[derive(Debug, Clone, Deserialize)]
struct FlexibleReachabilityOrigin {
    origin: String,
    #[serde(default)]
    kind: Option<String>,
}

pub(super) fn infer_origin_kind(origin: &str) -> String {
    let lower = origin.to_ascii_lowercase();
    if lower.contains("/t/") {
        return "official_relay".to_string();
    }
    if remote_protocol::is_loopback_origin(origin) {
        return "direct".to_string();
    }
    if lower.starts_with("http://10.")
        || lower.starts_with("http://192.168.")
        || lower.starts_with("http://172.")
    {
        return "lan".to_string();
    }
    "custom_public".to_string()
}

pub(super) fn deserialize_flexible_endpoints<'de, D>(
    deserializer: D,
) -> Result<Vec<ReachabilityOrigin>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw =
        Option::<Vec<FlexibleReachabilityOrigin>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(raw
        .into_iter()
        .filter_map(|item| {
            let origin = item.origin.trim().trim_end_matches('/').to_string();
            if origin.is_empty() {
                return None;
            }
            let kind = item
                .kind
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .unwrap_or_else(|| infer_origin_kind(&origin));
            Some(ReachabilityOrigin { origin, kind })
        })
        .collect())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectWithGrantRequest {
    #[serde(alias = "host_id")]
    pub host_id: String,
    #[serde(default, alias = "host_name", alias = "hostName")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_flexible_endpoints")]
    pub endpoints: Vec<ReachabilityOrigin>,
    #[serde(alias = "grant_token")]
    pub grant_token: String,
    #[serde(default, alias = "profile_id")]
    pub profile_id: Option<String>,
    #[serde(default, alias = "host_identity_pubkey")]
    pub host_identity_pubkey: Option<String>,
}

pub(super) fn parse_pairing_input(raw: &str) -> ParsedPairingInput {
    let trimmed = raw.trim();
    if let Some(payload) = trimmed.strip_prefix("dimo-pairing:")
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(payload)
    {
        let token = value
            .get("pairing_token")
            .and_then(serde_json::Value::as_str)
            .map(remote_protocol::canonical_pairing_token)
            .unwrap_or_default();
        let host_id = value
            .get("host_id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let host_identity_pubkey = value
            .get("host_identity_pubkey")
            .or_else(|| value.get("hostIdentityPubkey"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);
        let reachability = value
            .get("reachability")
            .and_then(|v| serde_json::from_value::<Vec<ReachabilityOrigin>>(v.clone()).ok())
            .unwrap_or_default();
        return ParsedPairingInput {
            host_id,
            host_identity_pubkey,
            pairing_token: token,
            reachability,
        };
    }

    ParsedPairingInput {
        host_id: None,
        host_identity_pubkey: None,
        pairing_token: remote_protocol::canonical_pairing_token(trimmed),
        reachability: Vec::new(),
    }
}

pub(super) fn pairing_token_from_input(token: &str) -> String {
    parse_pairing_input(token).pairing_token
}

fn tier_delay(kind: &str, is_last_good: bool) -> Duration {
    if is_last_good {
        return Duration::ZERO;
    }
    match kind {
        "lan" | "direct" => Duration::ZERO,
        "custom_public" | "custom_relay" | "published" => Duration::from_millis(250),
        "official_relay" => Duration::from_millis(500),
        _ => Duration::from_millis(250),
    }
}

/// Normalizes and filters candidate endpoints for Happy Eyeballs probing.
///
/// When probing a non-SSH remote profile with an explicit `expected_host_id`,
/// loopback origins (`127.0.0.1` / `localhost` / `::1`) are excluded so a
/// remote Host's advertised loopback address never hijacks Desktop's local Host.
pub(super) fn prepare_probe_candidates(
    candidates: &[ReachabilityOrigin],
    last_good_origin: Option<&str>,
    expected_host_id: Option<&str>,
    is_ssh: bool,
) -> Vec<(String, Duration)> {
    let filter_loopback = !is_ssh
        && expected_host_id
            .map(str::trim)
            .is_some_and(|id| !id.is_empty());
    let mut normalized: Vec<(String, Duration)> = Vec::new();

    if let Some(last) = last_good_origin
        && let Ok(clean) = validate_base_url(last)
        && !(filter_loopback && super::is_loopback_http_origin(&clean))
    {
        normalized.push((clean, Duration::ZERO));
    }

    for candidate in candidates {
        let Ok(clean) = validate_base_url(&candidate.origin) else {
            continue;
        };
        if filter_loopback && super::is_loopback_http_origin(&clean) {
            continue;
        }
        if normalized.iter().any(|(existing, _)| existing == &clean) {
            continue;
        }
        let delay = tier_delay(&candidate.kind, false);
        normalized.push((clean, delay));
    }

    normalized
}

/// Staggered Happy Eyeballs prober over candidate Host endpoints.
///
/// Races LAN/last-good immediately, custom public/custom relay at +250ms,
/// and official relay at +500ms, strictly checking `host_id` when known and
/// filtering out loopback origins for non-SSH remote Hosts.
pub(super) async fn select_best_endpoint(
    client: &reqwest::Client,
    candidates: &[ReachabilityOrigin],
    last_good_origin: Option<&str>,
    security: &mut HostRequestSecurity,
    is_ssh: bool,
) -> Result<(String, HealthBody), DesktopError> {
    let normalized = prepare_probe_candidates(
        candidates,
        last_good_origin,
        security.expected_host_id.as_deref(),
        is_ssh,
    );

    let mut set = tokio::task::JoinSet::new();
    for (origin, delay) in normalized {
        let http = client.clone();
        let options = security.handshake_options();
        let must_encrypt = requires_e2ee(
            &origin,
            security.security_floor,
            security.expected_host_pubkey.as_deref(),
        );
        set.spawn(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            let url = format!("{origin}/health");
            let resp = http
                .get(&url)
                .timeout(Duration::from_secs(4))
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            let body = resp.json::<HealthBody>().await.ok()?;
            let ok = body.status.as_deref() == Some("ok") || body.ok == Some(true);
            if !ok {
                return None;
            }
            if let Some(ref want) = options.expected_host_id
                && body.host_id.as_deref().map(str::trim) != Some(want.as_str())
            {
                return None;
            }
            // Only race idempotent probes. The winning route alone may redeem a grant.
            let session = if must_encrypt {
                match tokio::time::timeout(
                    Duration::from_secs(6),
                    e2ee_client::handshake_with_options(&http, &origin, options),
                )
                .await
                {
                    Ok(Ok(session)) => Some(session),
                    Ok(Err(error)) => return Some(Err(error)),
                    Err(_) => return Some(Err(format!("E2EE handshake timed out at {origin}"))),
                }
            } else {
                None
            };
            Some(Ok((origin, body, session)))
        });
    }

    let mut handshake_error = None;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Some(Ok((origin, body, session)))) => {
                security.verified_route = session.map(|s| (origin.clone(), s));
                return Ok((origin, body));
            }
            Ok(Some(Err(error))) => handshake_error = Some(error),
            _ => {}
        }
    }
    Err(DesktopError::BadRequest(match handshake_error {
        Some(error) => format!("E2EE handshake required and failed closed: {error}"),
        None => "could not reach Host on any advertised endpoint".to_string(),
    }))
}

pub async fn lookup_relay_beacon(
    client: &reqwest::Client,
    relay_origin: &str,
    pairing_code: &str,
) -> Result<BeaconLookupResult, DesktopError> {
    let clean_relay = validate_base_url(relay_origin)?;
    let clean_code = remote_protocol::canonical_pairing_token(pairing_code);
    if clean_code.is_empty() {
        return Err(DesktopError::BadRequest(
            "pairing code is required for relay beacon lookup".into(),
        ));
    }
    let mut hasher = Sha256::new();
    hasher.update(format!("vibex-pair-code-v1:{clean_code}").as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    let topic = format!("vbx-p-{}", &hex[..32]);
    let base_origin =
        crate::host::connectivity::browser_origin_of(&clean_relay).unwrap_or(clean_relay);
    let url = format!("{base_origin}/v1/beacon/{topic}");

    let resp = client
        .get(&url)
        .timeout(Duration::from_secs(6))
        .send()
        .await
        .map_err(|e| DesktopError::BadRequest(format!("beacon lookup failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(DesktopError::NotFound(
            "no active Host beacon found for that pairing code".into(),
        ));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| DesktopError::Internal(format!("invalid beacon payload: {e}")))?;
    let host_id = body
        .get("host_id")
        .or_else(|| body.get("hostId"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| DesktopError::Internal("beacon payload missing host_id".into()))?
        .to_string();
    let origin = body
        .get("origin")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| DesktopError::Internal("beacon payload missing origin".into()))?
        .to_string();
    Ok(BeaconLookupResult { host_id, origin })
}

pub(super) async fn send_host_http_request_with_security(
    client: &reqwest::Client,
    method: reqwest::Method,
    origin: &str,
    path: &str,
    bearer_token: Option<&str>,
    json_body: Option<&[u8]>,
    security: &HostRequestSecurity,
) -> Result<(reqwest::StatusCode, Vec<u8>, Option<E2eeClientSession>), DesktopError> {
    let url = format!("{origin}{path}");
    let must_encrypt = requires_e2ee(
        origin,
        security.security_floor,
        security.expected_host_pubkey.as_deref(),
    );
    let use_e2ee = !super::is_loopback_http_origin(origin) || must_encrypt;

    if !use_e2ee {
        let mut req = client
            .request(method, &url)
            .header("x-dimo-protocol-version", remote_protocol::PROTOCOL_VERSION);
        if let Some(token) = bearer_token {
            req = req.bearer_auth(token);
        }
        if let Some(body) = json_body {
            req = req
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.to_vec());
        }
        let response = req
            .send()
            .await
            .map_err(|e| DesktopError::BadRequest(format!("could not reach Host: {e}")))?;
        let status = response.status();
        let bytes = response
            .bytes()
            .await
            .map_err(|e| DesktopError::Internal(e.to_string()))?;
        return Ok((status, bytes.to_vec(), None));
    }

    for attempt in 0..2 {
        let session = if attempt == 0
            && let Some((verified_origin, session)) = &security.verified_route
            && verified_origin == origin
        {
            Some(session.clone())
        } else {
            match e2ee_client::handshake_with_options(client, origin, security.handshake_options())
                .await
            {
                Ok(session) => Some(session),
                Err(error) if must_encrypt => {
                    return Err(DesktopError::BadRequest(format!(
                        "E2EE handshake required and failed closed: {error}"
                    )));
                }
                Err(_) => None,
            }
        };

        let response = if let Some(ref session) = session {
            let enc_headers = e2ee_client::build_encrypted_headers(session, bearer_token)
                .map_err(DesktopError::Internal)?;
            let mut req = client
                .request(method.clone(), &url)
                .header("x-dimo-protocol-version", remote_protocol::PROTOCOL_VERSION)
                .headers(enc_headers);
            if let Some(body) = json_body {
                let encrypted = e2ee_client::encrypt_request_body(session, body)
                    .map_err(|e| DesktopError::Internal(e.to_string()))?;
                req = req.body(encrypted);
            }
            req.send()
                .await
                .map_err(|e| DesktopError::BadRequest(format!("could not reach Host: {e}")))?
        } else {
            let mut req = client
                .request(method.clone(), &url)
                .header("x-dimo-protocol-version", remote_protocol::PROTOCOL_VERSION);
            if let Some(token) = bearer_token {
                req = req.bearer_auth(token);
            }
            if let Some(body) = json_body {
                req = req
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body.to_vec());
            }
            req.send()
                .await
                .map_err(|e| DesktopError::BadRequest(format!("could not reach Host: {e}")))?
        };

        let status = response.status();
        if status.as_u16() == 412 && session.is_some() && attempt == 0 {
            continue;
        }
        let resp_headers = response.headers().clone();
        let raw_bytes = response
            .bytes()
            .await
            .map_err(|e| DesktopError::Internal(e.to_string()))?;
        let body_bytes = if let Some(ref session) = session {
            e2ee_client::decrypt_response_bytes(session, &resp_headers, &raw_bytes)
                .map_err(DesktopError::Internal)?
        } else {
            raw_bytes.to_vec()
        };
        return Ok((status, body_bytes, session));
    }

    Err(DesktopError::BadRequest(
        "Host E2EE session expired during request".into(),
    ))
}

pub(super) async fn obtain_device_credential(
    client: &reqwest::Client,
    origin: &str,
    token: &str,
    device_name: &str,
    security: &HostRequestSecurity,
) -> Result<(DeviceCredentialParts, Option<E2eeClientSession>), DesktopError> {
    let pairing_token = pairing_token_from_input(token);
    if !remote_protocol::is_connection_code(&pairing_token) {
        return Err(DesktopError::BadRequest(NEEDS_TOKEN.to_string()));
    }
    redeem(client, origin, &pairing_token, device_name, security).await
}

async fn redeem(
    client: &reqwest::Client,
    origin: &str,
    pairing_token: &str,
    device_name: &str,
    security: &HostRequestSecurity,
) -> Result<(DeviceCredentialParts, Option<E2eeClientSession>), DesktopError> {
    let payload = serde_json::to_vec(&RedeemPairingRequest {
        pairing_token: pairing_token.to_string(),
        device_name: device_name.to_string(),
        public_key_ed25519: None,
        client_kind: Some("desktop".to_string()),
        replace_existing_mobile: false,
    })
    .map_err(|e| DesktopError::Internal(e.to_string()))?;
    let (status, body_bytes, e2ee) = send_host_http_request_with_security(
        client,
        reqwest::Method::POST,
        origin,
        "/api/v1/auth/pairings/redeem",
        None,
        Some(&payload),
        security,
    )
    .await?;
    if !status.is_success() {
        return Err(DesktopError::BadRequest(NEEDS_TOKEN.to_string()));
    }
    let credential = serde_json::from_slice::<DeviceCredential>(&body_bytes)
        .map_err(|e| DesktopError::Internal(e.to_string()))?;
    Ok((
        DeviceCredentialParts {
            device_id: Some(credential.device_id.to_string()),
            access_token: credential.access_token,
        },
        e2ee,
    ))
}

pub(super) async fn fetch_capabilities_with_e2ee(
    client: &reqwest::Client,
    origin: &str,
    token: &str,
    security: &HostRequestSecurity,
) -> Result<(ServerCapabilities, Option<E2eeClientSession>), DesktopError> {
    let (status, body_bytes, e2ee) = send_host_http_request_with_security(
        client,
        reqwest::Method::GET,
        origin,
        "/api/v1/capabilities",
        Some(token),
        None,
        security,
    )
    .await?;
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(DesktopError::BadRequest(NEEDS_TOKEN.to_string()));
    }
    if !status.is_success() {
        return Err(DesktopError::Internal(format!(
            "remote Server returned HTTP {status}"
        )));
    }
    let capabilities =
        serde_json::from_slice(&body_bytes).map_err(|e| DesktopError::Internal(e.to_string()))?;
    Ok((capabilities, e2ee))
}

pub(super) async fn verify_device_token(
    client: &reqwest::Client,
    origin: &str,
    token: &str,
    security: &HostRequestSecurity,
) -> Result<(ServerCapabilities, Option<E2eeClientSession>), DesktopError> {
    fetch_capabilities_with_e2ee(client, origin, token, security).await
}

pub(super) async fn discover_name(client: &reqwest::Client, origin: &str) -> Option<String> {
    let response = client.get(format!("{origin}/health")).send().await.ok()?;
    let body = response.json::<HealthBody>().await.ok()?;
    super::empty_to_none(body.name.unwrap_or_default())
}

pub(super) async fn revoke_remote_device(
    client: &reqwest::Client,
    origin: &str,
    device_id: &str,
    token: &str,
    security: &HostRequestSecurity,
) -> Result<(), DesktopError> {
    let (status, _, _) = send_host_http_request_with_security(
        client,
        reqwest::Method::DELETE,
        origin,
        &format!("/api/v1/auth/devices/{device_id}"),
        Some(token),
        None,
        security,
    )
    .await?;
    if status.is_success() || status.as_u16() == 401 {
        return Ok(());
    }
    Ok(())
}

pub(super) async fn exchange_host_access_grant(
    client: &reqwest::Client,
    origin: &str,
    host_id: &str,
    grant_token: &str,
    device_name: &str,
    security: &HostRequestSecurity,
) -> Result<(DeviceCredentialParts, Option<E2eeClientSession>), DesktopError> {
    let jti = extract_grant_jti(grant_token)?;
    let (client_pubkey, pop_signature) = sign_host_grant_pop(&jti, host_id)?;

    let payload = RedeemHostAccessGrantRequest {
        grant_token: grant_token.trim().to_string(),
        client_public_key_ed25519: client_pubkey,
        pop_signature,
        device_name: device_name.to_string(),
        client_kind: Some("desktop".to_string()),
        preset: Some(remote_protocol::DevicePermissionPreset::Workstation),
    };
    let plain = serde_json::to_vec(&payload).map_err(|e| DesktopError::Internal(e.to_string()))?;
    let (status, body_bytes, e2ee) = send_host_http_request_with_security(
        client,
        reqwest::Method::POST,
        origin,
        "/api/v1/auth/grant-exchange",
        None,
        Some(&plain),
        security,
    )
    .await?;

    if !status.is_success() {
        let msg = serde_json::from_slice::<remote_protocol::ErrorEnvelope>(&body_bytes)
            .map(|env| env.message)
            .unwrap_or_else(|_| format!("Host grant exchange rejected ({status})"));
        return Err(DesktopError::BadRequest(msg));
    }

    let credential: DeviceCredential =
        serde_json::from_slice(&body_bytes).map_err(|e| DesktopError::Internal(e.to_string()))?;
    Ok((
        DeviceCredentialParts {
            device_id: Some(credential.device_id.to_string()),
            access_token: credential.access_token,
        },
        e2ee,
    ))
}

/// Applies TOFU pinning after a verified E2EE v2 connection to a non-loopback remote Host.
pub(super) fn apply_tofu_e2ee_pinning(
    profile: &mut StoredProfile,
    origin: &str,
    verified_e2ee: Option<&E2eeClientSession>,
) {
    if super::is_loopback_http_origin(origin) {
        return;
    }
    if let Some(session) = verified_e2ee
        && session.version == E2eeHandshakeVersion::V2
        && let Some(ref pubkey) = session.host_identity_pubkey
    {
        if profile.host_identity_pubkey.is_none() {
            profile.host_identity_pubkey = Some(pubkey.clone());
        }
        profile.security_floor = Some(SecurityFloor::E2eeRequired);
    }
}

/// Builds full `RemoteConnectOptions` from a persisted `StoredProfile` so
/// `RemoteDesktopRegistry` enforces pinned E2EE v2 identity, non-downgrade
/// security floor, and multi-endpoint active route failover.
pub(super) fn build_remote_connect_options(
    profile: Option<&StoredProfile>,
    active_origin: &str,
) -> RemoteConnectOptions {
    let Some(profile) = profile else {
        return RemoteConnectOptions::default();
    };
    let is_ssh = profile.provision_kind.as_deref() == Some("ssh");
    let mut candidate_endpoints = Vec::new();
    let mut push_clean = |raw: &str| {
        if let Ok(clean) = validate_base_url(raw)
            && !candidate_endpoints.contains(&clean)
        {
            candidate_endpoints.push(clean);
        }
    };
    push_clean(active_origin);
    push_clean(&profile.origin);
    if let Some(ref last) = profile.last_good_origin {
        push_clean(last);
    }
    for ep in &profile.endpoints {
        push_clean(&ep.origin);
    }
    let security_floor = profile.security_floor.unwrap_or_else(|| {
        if profile.host_identity_pubkey.is_some() {
            SecurityFloor::E2eeRequired
        } else {
            SecurityFloor::PlaintextAllowed
        }
    });
    RemoteConnectOptions {
        candidate_endpoints,
        expected_host_id: profile.host_id.clone(),
        expected_host_pubkey: profile.host_identity_pubkey.clone(),
        security_floor,
        is_ssh,
        active_route_kind: None,
    }
}

impl super::HostClientRuntime {
    pub fn client_identity(&self) -> Result<super::identity::ClientIdentityView, DesktopError> {
        super::identity::load_client_identity_view()
    }

    pub async fn lookup_beacon(
        &self,
        relay_origin: &str,
        pairing_code: &str,
    ) -> Result<BeaconLookupResult, DesktopError> {
        lookup_relay_beacon(&self.client, relay_origin, pairing_code).await
    }

    pub(super) async fn resolve_origin_for_connect(
        &self,
        request: &super::ConnectHostRequest,
        selected: Option<&super::StoredProfile>,
        parsed_pairing: Option<&ParsedPairingInput>,
        security: &mut HostRequestSecurity,
    ) -> Result<String, DesktopError> {
        let mut candidates: Vec<ReachabilityOrigin> = Vec::new();
        let mut push_origin = |origin: &str, kind: &str| {
            let trimmed = origin.trim();
            if trimmed.is_empty() {
                return;
            }
            if let Ok(clean) = super::normalize_origin(trimmed)
                && !candidates.iter().any(|c| c.origin == clean)
            {
                candidates.push(ReachabilityOrigin {
                    origin: clean,
                    kind: kind.to_string(),
                });
            }
        };

        if let Some(explicit) = request.origin.as_deref() {
            let kind = infer_origin_kind(explicit);
            push_origin(explicit, &kind);
        }
        for ep in &request.endpoints {
            push_origin(&ep.origin, &ep.kind);
        }
        if let Some(parsed) = parsed_pairing {
            for ep in &parsed.reachability {
                push_origin(&ep.origin, &ep.kind);
            }
        }
        if let Some(profile) = selected {
            let advertised =
                super::advertised_connect_origin(&profile.origin, profile.provision.as_ref());
            let kind = infer_origin_kind(&advertised);
            push_origin(&advertised, &kind);
            for ep in &profile.endpoints {
                push_origin(&ep.origin, &ep.kind);
            }
        }

        let is_ssh = selected.and_then(|p| p.provision_kind.as_deref()) == Some("ssh");
        if candidates.len() > 1 {
            let last_good = selected.and_then(|p| p.last_good_origin.as_deref());
            let (best, _) = select_best_endpoint(
                &self.client,
                &candidates,
                last_good,
                security,
                is_ssh,
            )
            .await?;
            return Ok(best);
        }

        if let Some(first) = candidates.first() {
            return Ok(first.origin.clone());
        }

        super::normalize_origin(&super::resolve_connect_origin(
            request.origin.as_deref(),
            selected.map(|profile| profile.origin.as_str()),
            selected.and_then(|profile| profile.provision.as_ref()),
        ))
    }

    pub async fn connect_with_grant(
        &self,
        caller_window: &str,
        registry: &crate::desktop::remote_desktop::RemoteDesktopRegistry,
        request: ConnectWithGrantRequest,
    ) -> Result<super::ConnectHostResult, DesktopError> {
        let host_id = request.host_id.trim();
        if host_id.is_empty() {
            return Err(DesktopError::BadRequest("hostId is required".into()));
        }
        if request.endpoints.is_empty() {
            return Err(DesktopError::BadRequest(
                "at least one Host endpoint is required".into(),
            ));
        }

        let mut state = self.load().await?;
        let selected = request
            .profile_id
            .as_deref()
            .and_then(|id| state.profiles.iter().find(|p| p.id == id))
            .or_else(|| {
                state
                    .profiles
                    .iter()
                    .find(|p| p.host_id.as_deref() == Some(host_id))
            })
            .cloned();
        let last_good = selected
            .as_ref()
            .and_then(|p| p.last_good_origin.as_deref());
        let is_ssh = selected
            .as_ref()
            .and_then(|p| p.provision_kind.as_deref())
            == Some("ssh");

        let mut security = HostRequestSecurity::from_profile(
            selected.as_ref(),
            Some(host_id),
            request.host_identity_pubkey.as_deref(),
        );
        if security.expected_host_id.as_deref() != Some(host_id) {
            return Err(DesktopError::BadRequest("Host ID mismatch".into()));
        }
        let (origin, health) = select_best_endpoint(
            &self.client,
            &request.endpoints,
            last_good,
            &mut security,
            is_ssh,
        )
        .await?;
        let device_name = super::local_device_name();
        let (credential, grant_e2ee) = exchange_host_access_grant(
            &self.client,
            &origin,
            host_id,
            &request.grant_token,
            &device_name,
            &security,
        )
        .await?;

        let (capabilities, caps_e2ee) =
            fetch_capabilities_with_e2ee(&self.client, &origin, &credential.access_token, &security)
                .await?;
        let verified_e2ee = caps_e2ee.or(grant_e2ee);
        let resolved_host_id =
            super::empty_to_none(capabilities.host_id).or_else(|| Some(host_id.to_string()));
        let name = request
            .name
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| health.name.and_then(super::empty_to_none))
            .or_else(|| {
                selected
                    .as_ref()
                    .map(|p| p.name.clone())
                    .filter(|v| !v.is_empty())
            })
            .unwrap_or_else(|| origin.clone());

        let now = chrono::Utc::now().to_rfc3339();
        let profile_id = super::upsert_profile(
            &mut state,
            selected.as_ref().map(|p| p.id.as_str()),
            origin.clone(),
            resolved_host_id,
            name,
            credential.clone(),
            now,
        );
        let mut bound_profile = None;
        if let Some(profile) = state.profiles.iter_mut().find(|p| p.id == profile_id) {
            let mut merged = request.endpoints.clone();
            for ep in capabilities.reachability {
                if !merged.iter().any(|existing| existing.origin == ep.origin) {
                    merged.push(ep);
                }
            }
            profile.endpoints = merged;
            profile.last_good_origin = Some(origin.clone());
            profile.trust_source = Some("account_linked".to_string());
            apply_tofu_e2ee_pinning(profile, &origin, verified_e2ee.as_ref());
            bound_profile = Some(profile.clone());
        }
        state.active_profile_id = None;
        self.save(&state).await?;

        self.bind_window_with_options(
            registry,
            &profile_id,
            &origin,
            credential.access_token,
            build_remote_connect_options(bound_profile.as_ref(), &origin),
        )
        .await?;

        let target_window = super::host_window_label(&profile_id);
        let bound_here = caller_window == target_window;
        let views = super::views(&state, bound_here.then_some(profile_id.as_str()));
        let profile = views
            .into_iter()
            .find(|item| item.id == profile_id)
            .expect("connected profile");
        Ok(super::ConnectHostResult {
            profile,
            stopped_host: false,
        })
    }
}

pub(super) async fn fetch_latest_host_version(client: &reqwest::Client) -> Option<String> {
    let repository = std::env::var("DIMO_UPDATE_REPOSITORY")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "DimoADE/Dimo".to_string());
    let url = format!("https://api.github.com/repos/{repository}/releases/latest");
    let response = client
        .get(url)
        .header(reqwest::header::USER_AGENT, "Dimo")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: serde_json::Value = response.json().await.ok()?;
    body.get("tag_name")
        .and_then(serde_json::Value::as_str)
        .map(|tag| tag.trim_start_matches('v').to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_healthy_relay_with_no_handshake_does_not_win_the_route_race() {
        use axum::{Json, Router, routing::get};

        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let health = get(|| async {
            Json(serde_json::json!({ "status": "ok", "host_id": "studio" }))
        });
        let router = Router::new()
            .route("/t/studio/health", health.clone())
            .route("/health", health);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, router).await });
        let broken = format!("{origin}/t/studio");
        let candidates = vec![
            ReachabilityOrigin {
                origin: broken.clone(),
                kind: "official_relay".into(),
            },
            ReachabilityOrigin {
                origin: origin.clone(),
                kind: "direct".into(),
            },
        ];
        let mut security = HostRequestSecurity::from_profile(None, Some("studio"), None);
        let client = reqwest::Client::new();
        let (selected, _) =
            select_best_endpoint(&client, &candidates, Some(&broken), &mut security, true)
                .await
                .expect("the live SSH route is available");
        assert_eq!(selected, origin);
        security.security_floor = SecurityFloor::E2eeRequired;
        assert!(
            select_best_endpoint(&client, &candidates, Some(&broken), &mut security, true)
                .await
                .is_err()
        );
        task.abort();
    }

    #[test]
    fn non_ssh_remote_probe_filters_loopback_endpoints() {
        let candidates = vec![
            ReachabilityOrigin {
                origin: "http://127.0.0.1:17891".into(),
                kind: "direct".into(),
            },
            ReachabilityOrigin {
                origin: "http://localhost:17891".into(),
                kind: "direct".into(),
            },
            ReachabilityOrigin {
                origin: "http://[::1]:17891".into(),
                kind: "direct".into(),
            },
            ReachabilityOrigin {
                origin: "http://192.168.1.50:17891".into(),
                kind: "lan".into(),
            },
            ReachabilityOrigin {
                origin: "https://relay.example/t/host-1".into(),
                kind: "official_relay".into(),
            },
        ];

        let remote_prepared = prepare_probe_candidates(
            &candidates,
            Some("http://127.0.0.1:17891"),
            Some("host-1"),
            false,
        );
        let origins: Vec<&str> = remote_prepared.iter().map(|(o, _)| o.as_str()).collect();
        assert_eq!(
            origins,
            vec![
                "http://192.168.1.50:17891",
                "https://relay.example/t/host-1"
            ]
        );

        // SSH profile keeps loopback candidates.
        let ssh_prepared = prepare_probe_candidates(
            &candidates,
            Some("http://127.0.0.1:17891"),
            Some("host-1"),
            true,
        );
        assert!(
            ssh_prepared
                .iter()
                .any(|(o, _)| o == "http://127.0.0.1:17891")
        );
    }

    #[test]
    fn tofu_pinning_persists_pubkey_and_upgrades_security_floor_for_non_loopback_v2() {
        let mut profile = StoredProfile {
            id: "prof-1".into(),
            origin: "http://192.168.1.50:17891".into(),
            host_id: Some("host-1".into()),
            endpoints: vec![ReachabilityOrigin {
                origin: "https://relay.example/t/host-1".into(),
                kind: "official_relay".into(),
            }],
            ..StoredProfile::default()
        };

        let v2_session = E2eeClientSession {
            session_id: "sess-1".into(),
            key: [0u8; 32],
            client_pub_b64: "client-pub".into(),
            version: E2eeHandshakeVersion::V2,
            host_id: Some("host-1".into()),
            host_identity_pubkey: Some("ed25519-pub-b64url".into()),
        };

        // Loopback does not pin or upgrade security floor.
        apply_tofu_e2ee_pinning(&mut profile, "http://127.0.0.1:17891", Some(&v2_session));
        assert!(profile.host_identity_pubkey.is_none());
        assert!(profile.security_floor.is_none());

        // Non-loopback v2 pins pubkey and upgrades floor to E2eeRequired.
        apply_tofu_e2ee_pinning(&mut profile, "http://192.168.1.50:17891", Some(&v2_session));
        assert_eq!(
            profile.host_identity_pubkey.as_deref(),
            Some("ed25519-pub-b64url")
        );
        assert_eq!(profile.security_floor, Some(SecurityFloor::E2eeRequired));

        let opts = build_remote_connect_options(Some(&profile), "http://192.168.1.50:17891");
        assert_eq!(opts.expected_host_id.as_deref(), Some("host-1"));
        assert_eq!(
            opts.expected_host_pubkey.as_deref(),
            Some("ed25519-pub-b64url")
        );
        assert_eq!(opts.security_floor, SecurityFloor::E2eeRequired);
        assert_eq!(opts.candidate_endpoints.len(), 2);
        assert!(!opts.is_ssh);
    }
}

