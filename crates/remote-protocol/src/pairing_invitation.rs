use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{DevicePermissionPreset, PairingChallenge, PairingId};

/// One reachable origin for a Host, never a Host identity by itself.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize, TS)]
pub struct ReachabilityOrigin {
    pub origin: String,
    pub kind: String,
}

impl ReachabilityOrigin {
    pub fn lan(origin: impl Into<String>) -> Self {
        Self {
            origin: origin.into(),
            kind: "lan".to_string(),
        }
    }

    pub fn published(origin: impl Into<String>) -> Self {
        Self {
            origin: origin.into(),
            kind: "published".to_string(),
        }
    }

    pub fn custom_public(origin: impl Into<String>) -> Self {
        Self {
            origin: origin.into(),
            kind: "custom_public".to_string(),
        }
    }

    pub fn custom_relay(origin: impl Into<String>) -> Self {
        Self {
            origin: origin.into(),
            kind: "custom_relay".to_string(),
        }
    }

    pub fn official_relay(origin: impl Into<String>) -> Self {
        Self {
            origin: origin.into(),
            kind: "official_relay".to_string(),
        }
    }
}

/// Payload inside a `dimo-pairing:` invitation. Long-lived credentials must
/// never appear here.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PairingInvitationPayload {
    pub version: u32,
    pub host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_identity_pubkey: Option<String>,
    pub preset: String,
    pub expires_at: String,
    pub pairing_id: String,
    pub pairing_token: String,
    pub reachability: Vec<ReachabilityOrigin>,
}

impl PairingInvitationPayload {
    pub const VERSION: u32 = 1;

    pub fn from_challenge(
        host_id: impl Into<String>,
        preset: DevicePermissionPreset,
        challenge: &PairingChallenge,
        reachability: impl IntoIterator<Item = ReachabilityOrigin>,
    ) -> Self {
        Self {
            version: Self::VERSION,
            host_id: host_id.into(),
            host_identity_pubkey: None,
            preset: preset.as_str().to_string(),
            expires_at: challenge.expires_at.clone(),
            pairing_id: challenge.pairing_id.to_string(),
            pairing_token: challenge.pairing_token.clone(),
            reachability: reachability
                .into_iter()
                .filter(|item| !is_loopback_origin(&item.origin))
                .collect(),
        }
    }

    pub fn with_host_identity_pubkey(mut self, pubkey: impl Into<String>) -> Self {
        let trimmed = pubkey.into().trim().to_string();
        self.host_identity_pubkey = (!trimmed.is_empty()).then_some(trimmed);
        self
    }

    pub fn encode(&self) -> String {
        format!(
            "dimo-pairing:{}",
            serde_json::to_string(self).expect("pairing invitation serializes")
        )
    }
}

/// Host-console issuance: the redeemable challenge plus the scannable text.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct IssuedPairingInvitation {
    pub host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_identity_pubkey: Option<String>,
    pub pairing_id: PairingId,
    pub pairing_token: String,
    pub expires_at: String,
    pub requested_scopes: Vec<String>,
    pub preset: String,
    pub reachability: Vec<ReachabilityOrigin>,
    pub invitation: String,
    pub connection_code: String,
}

impl IssuedPairingInvitation {
    pub fn from_payload(challenge: PairingChallenge, payload: PairingInvitationPayload) -> Self {
        Self {
            host_id: payload.host_id.clone(),
            host_identity_pubkey: payload.host_identity_pubkey.clone(),
            pairing_id: challenge.pairing_id,
            pairing_token: challenge.pairing_token.clone(),
            expires_at: challenge.expires_at,
            requested_scopes: challenge.requested_scopes,
            preset: payload.preset.clone(),
            reachability: payload.reachability.clone(),
            invitation: payload.encode(),
            connection_code: challenge.pairing_token,
        }
    }
}

/// Default connection-code lifetime. Still one-time; only the waiting window
/// is longer than the original five-minute default.
pub const PAIRING_TTL_DEFAULT_SECONDS: i64 = 30 * 60;

/// Allowed connection-code lifetimes, including long-lived Host-issued codes.
pub const PAIRING_TTL_CHOICES_SECONDS: &[i64] = &[
    5 * 60,
    15 * 60,
    30 * 60,
    60 * 60,
    6 * 60 * 60,
    24 * 60 * 60,
    7 * 24 * 60 * 60,
    30 * 24 * 60 * 60,
];

pub fn resolve_pairing_ttl_seconds(requested: Option<i64>) -> i64 {
    requested
        .filter(|seconds| PAIRING_TTL_CHOICES_SECONDS.contains(seconds))
        .unwrap_or(PAIRING_TTL_DEFAULT_SECONDS)
}

/// Parse a Host command TTL (`30m`, `7d`, or an allowed second count).
pub fn parse_pairing_ttl_seconds(value: &str) -> Option<i64> {
    let trimmed = value.trim();
    let seconds = match trimmed {
        "5m" => Some(5 * 60),
        "15m" => Some(15 * 60),
        "30m" => Some(30 * 60),
        "1h" => Some(60 * 60),
        "6h" => Some(6 * 60 * 60),
        "1d" => Some(24 * 60 * 60),
        "7d" => Some(7 * 24 * 60 * 60),
        "30d" => Some(30 * 24 * 60 * 60),
        _ => trimmed.parse::<i64>().ok(),
    }?;
    PAIRING_TTL_CHOICES_SECONDS
        .contains(&seconds)
        .then_some(seconds)
}

/// Eight-character Host console code for manual pairing. Unambiguous alphabet.
pub const CONNECTION_CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
pub const CONNECTION_CODE_LEN: usize = 8;

pub fn issue_connection_code() -> String {
    uuid::Uuid::new_v4()
        .as_bytes()
        .iter()
        .take(CONNECTION_CODE_LEN)
        .map(|byte| {
            CONNECTION_CODE_ALPHABET[(*byte as usize) % CONNECTION_CODE_ALPHABET.len()] as char
        })
        .collect()
}

pub fn is_connection_code(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.len() == CONNECTION_CODE_LEN
        && trimmed
            .bytes()
            .all(|byte| CONNECTION_CODE_ALPHABET.contains(&byte.to_ascii_uppercase()))
}

/// Connection codes compare case-insensitively. Other pairing secrets stay exact.
pub fn canonical_pairing_token(value: &str) -> String {
    let trimmed = value.trim();
    if is_connection_code(trimmed) {
        trimmed.to_ascii_uppercase()
    } else {
        trimmed.to_string()
    }
}

pub fn is_loopback_origin(origin: &str) -> bool {
    let Some((_, host)) = origin_scheme_and_host(origin) else {
        let lowered = origin.to_ascii_lowercase();
        return lowered.contains("127.0.0.1")
            || lowered.contains("localhost")
            || lowered.contains("[::1]");
    };
    host_is_loopback(&host)
}

/// Public HTTP origins cannot carry device credentials. Loopback, RFC1918,
/// link-local, unique-local, CGNAT/tailnet, and `.local` mDNS may use HTTP.
pub fn origin_allows_plaintext_http(origin: &str) -> bool {
    let Some((scheme, host)) = origin_scheme_and_host(origin) else {
        return false;
    };
    scheme == "http" && host_is_private_or_loopback(&host)
}

pub fn is_public_plaintext_http_origin(origin: &str) -> bool {
    let Some((scheme, host)) = origin_scheme_and_host(origin) else {
        return false;
    };
    scheme == "http" && !host_is_private_or_loopback(&host)
}

fn origin_scheme_and_host(origin: &str) -> Option<(&'static str, String)> {
    let origin = origin.trim();
    let (scheme, rest) = if let Some(rest) = origin.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = origin.strip_prefix("http://") {
        ("http", rest)
    } else {
        return None;
    };
    let hostport = rest.split('/').next().unwrap_or(rest);
    let host = if let Some(rest) = hostport.strip_prefix('[') {
        let end = rest.find(']')?;
        rest[..end].to_string()
    } else {
        match hostport.rsplit_once(':') {
            Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => {
                host.to_string()
            }
            _ => hostport.to_string(),
        }
    };
    if host.is_empty() {
        None
    } else {
        Some((scheme, host))
    }
}

fn host_is_loopback(host: &str) -> bool {
    let lowered = host.to_ascii_lowercase();
    if lowered == "localhost" || lowered.ends_with(".localhost") {
        return true;
    }
    if let Ok(ip) = lowered.parse::<std::net::Ipv4Addr>() {
        return ip.is_loopback();
    }
    if let Ok(ip) = lowered.parse::<std::net::Ipv6Addr>() {
        return ip.is_loopback();
    }
    false
}

fn host_is_private_or_loopback(host: &str) -> bool {
    if host_is_loopback(host) {
        return true;
    }
    let lowered = host.to_ascii_lowercase();
    if lowered.ends_with(".local") {
        return true;
    }
    if let Ok(ip) = lowered.parse::<std::net::Ipv4Addr>() {
        return ip.is_private() || ip.is_link_local() || is_cgnat_v4(ip);
    }
    if let Ok(ip) = lowered.parse::<std::net::Ipv6Addr>() {
        return ip.is_unique_local() || ip.is_unicast_link_local();
    }
    false
}

fn is_cgnat_v4(ip: std::net::Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && octets[1] & 0xc0 == 64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_invitation_propagates_and_serializes_optional_host_identity_pubkey() {
        let challenge = PairingChallenge {
            pairing_id: PairingId::new(),
            pairing_token: "K7M2NPQX".to_string(),
            expires_at: "2026-08-18T06:00:00Z".to_string(),
            requested_scopes: vec!["conversation.read".to_string()],
        };
        let payload = PairingInvitationPayload::from_challenge(
            "host-1",
            DevicePermissionPreset::Workstation,
            &challenge,
            [ReachabilityOrigin::lan("http://192.168.1.20:17891")],
        )
        .with_host_identity_pubkey("ed25519-host-pub-b64url");

        let encoded = payload.encode();
        assert!(encoded.contains("\"host_identity_pubkey\":\"ed25519-host-pub-b64url\""));

        let issued = IssuedPairingInvitation::from_payload(challenge.clone(), payload);
        assert_eq!(
            issued.host_identity_pubkey.as_deref(),
            Some("ed25519-host-pub-b64url")
        );
        let issued_json = serde_json::to_value(&issued).expect("serialize issued");
        assert_eq!(
            issued_json["host_identity_pubkey"],
            "ed25519-host-pub-b64url"
        );

        // Without pubkey, field is omitted on serialization and defaults to None on deserialize.
        let payload_without_key = PairingInvitationPayload::from_challenge(
            "host-1",
            DevicePermissionPreset::Workstation,
            &challenge,
            [],
        );
        assert!(
            !payload_without_key
                .encode()
                .contains("host_identity_pubkey")
        );
        let issued_without_key =
            IssuedPairingInvitation::from_payload(challenge, payload_without_key);
        assert_eq!(issued_without_key.host_identity_pubkey, None);
        let without_json = serde_json::to_value(&issued_without_key).expect("serialize");
        assert!(without_json.get("host_identity_pubkey").is_none());
    }
}
