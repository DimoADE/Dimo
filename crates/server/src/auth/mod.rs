use std::{
    collections::BTreeSet,
    fmt,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use application::Principal;
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{DateTime, Utc};
use hkdf::Hkdf;
use remote_protocol::{
    CHANNEL_BINDING_MAX_SKEW_SECONDS, ChannelBindingClaims, CreateDeviceConnectRequest,
    CreatePairingRequest, DeviceConnectRequestStatus, DeviceCredential, DeviceId,
    DevicePermissionPreset, PAIRING_TTL_DEFAULT_SECONDS, PairingChallenge, PairingId,
    PendingDeviceConnectRequest, PollDeviceConnectResponse, RedeemPairingRequest,
    RevokeDeviceResponse, resolve_pairing_ttl_seconds,
};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

const DEVICE_SCOPES: &[&str] = DevicePermissionPreset::workstation_scopes();

pub(crate) const ADMIN_SCOPES: &[&str] = &[
    "conversation.read",
    "conversation.write",
    "conversation.attach",
    "conversation.permission",
    "conversation.question",
    "conversation.cancel",
    "conversation.steer",
    "application.call",
    "plugin.read",
    "plugin.write",
    "plugin.surface",
    "plugin.cli",
    "artifact.read",
    "artifact.preview",
    "automation.read",
    "automation.write",
    "delegation.read",
    "delegation.cancel",
    "workflow.read",
    "workflow.write",
    "workflow.run",
    "workflow.approve",
    "workflow.internal",
    "device.pair",
    "device.revoke",
    "notification.summary",
    "offline.read",
    "workspace.terminal",
];

/// Plaintext bearer token accepted only at the composition boundary.
///
/// The server runtime immediately converts this value to a SHA-256 digest and
/// never stores the plaintext in router state.
#[derive(Clone)]
pub struct ServerToken(String);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("server token must contain at least 32 bytes and 12 distinct byte values")]
pub struct ServerTokenError;

impl ServerToken {
    pub fn new(value: impl Into<String>) -> Self {
        Self::try_new(value).expect("server token must contain at least 32 bytes")
    }

    pub fn try_new(value: impl Into<String>) -> Result<Self, ServerTokenError> {
        let value = value.into();
        let distinct = value.bytes().collect::<BTreeSet<_>>().len();
        if value.len() < 32 || distinct < 12 {
            return Err(ServerTokenError);
        }
        Ok(Self(value))
    }

    pub(crate) fn digest(&self) -> TokenDigest {
        TokenDigest::from_secret(&self.0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume a newly-issued token so a composition root can display it once.
    pub fn expose_once(self) -> String {
        self.0
    }
}

impl fmt::Debug for ServerToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ServerToken([REDACTED])")
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct TokenDigest([u8; 32]);

impl TokenDigest {
    pub(crate) const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub(crate) fn from_secret(secret: &str) -> Self {
        Self(Sha256::digest(secret.as_bytes()).into())
    }

    pub(crate) const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub(crate) fn verifies(&self, candidate: &str) -> bool {
        let candidate = Self::from_secret(candidate);
        self.0
            .iter()
            .zip(candidate.0)
            .fold(0_u8, |difference, (expected, actual)| {
                difference | (expected ^ actual)
            })
            == 0
    }
}

/// Opaque, clonable authentication material containing only a token digest.
#[derive(Clone)]
pub struct ServerCredentials {
    pub(crate) token_digest: TokenDigest,
}

impl ServerCredentials {
    pub(crate) fn from_token(token: &ServerToken) -> Self {
        Self {
            token_digest: token.digest(),
        }
    }

    pub(crate) const fn from_digest(token_digest: TokenDigest) -> Self {
        Self { token_digest }
    }
}

impl fmt::Debug for ServerCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ServerCredentials([SHA-256])")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialKind {
    Server,
    Device,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PairedDeviceRecord {
    pub device_id: DeviceId,
    pub device_name: String,
    pub scopes: Vec<String>,
    pub created_at: String,
    pub preset: Option<DevicePermissionPreset>,
    #[serde(default)]
    pub client_kind: Option<String>,
    #[serde(default)]
    pub ip_address: Option<String>,
    #[serde(default)]
    pub last_connected_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key_ed25519: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TrustWebRtcDeviceRequest {
    pub device_id: DeviceId,
    pub device_name: String,
    pub public_key_ed25519: String,
    pub preset: DevicePermissionPreset,
}

/// Derives the 4-digit decimal Short Authentication String (SAS) from both
/// peers' Ed25519 public keys and the `session_nonce` via HKDF-SHA256.
pub fn compute_sas_code(
    host_pub_ed25519: &[u8; 32],
    device_pub_ed25519: &[u8; 32],
    session_nonce: &str,
) -> String {
    let mut ikm = [0u8; 64];
    ikm[..32].copy_from_slice(host_pub_ed25519);
    ikm[32..].copy_from_slice(device_pub_ed25519);
    let hk = Hkdf::<Sha256>::new(Some(session_nonce.as_bytes()), &ikm);
    let mut okm = [0u8; 2];
    hk.expand(b"dimo-webrtc-sas-v1", &mut okm)
        .expect("2-byte HKDF expansion never exceeds max length");
    let code = u16::from_be_bytes(okm) % 10_000;
    format!("{code:04}")
}

/// Verifies that the DTLS peer certificate SHA-256 fingerprint from the active
/// WebRTC transport matches the `<dtls_fingerprint>` signed in the signaling offer/answer.
pub fn verify_peer_dtls_fingerprint(
    expected_signed_fingerprint: &str,
    peer_cert_fingerprint: &str,
) -> bool {
    let expected = expected_signed_fingerprint.trim().to_ascii_uppercase();
    let actual = peer_cert_fingerprint.trim().to_ascii_uppercase();
    if expected.is_empty() || expected.len() != actual.len() {
        return false;
    }
    expected
        .bytes()
        .zip(actual.bytes())
        .fold(0_u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

fn parse_ed25519_public_key(raw: &str) -> Result<([u8; 32], String), AuthStoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AuthStoreError::InvalidPublicKey);
    }
    let decoded = BASE64
        .decode(trimmed)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(trimmed))
        .map_err(|_| AuthStoreError::InvalidPublicKey)?;
    let bytes: [u8; 32] = decoded
        .try_into()
        .map_err(|_| AuthStoreError::InvalidPublicKey)?;
    Ok((bytes, BASE64.encode(bytes)))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthenticatedCredential {
    pub credential_id: String,
    pub kind: CredentialKind,
    pub subject: String,
    pub device_id: Option<DeviceId>,
    pub scopes: BTreeSet<String>,
}

pub(crate) const HOST_CONSOLE_OWNER_CREDENTIAL_ID: &str = "local-host-owner";

impl AuthenticatedCredential {
    /// The Host console owner. It can issue any pairing preset; it is not a device.
    pub fn host_console_owner() -> Self {
        Self {
            credential_id: HOST_CONSOLE_OWNER_CREDENTIAL_ID.to_owned(),
            kind: CredentialKind::Server,
            subject: "server-owner".to_owned(),
            device_id: None,
            scopes: ADMIN_SCOPES
                .iter()
                .map(|scope| (*scope).to_owned())
                .collect(),
        }
    }

    pub fn is_host_console_owner(&self) -> bool {
        self.kind == CredentialKind::Server
            && self.credential_id == HOST_CONSOLE_OWNER_CREDENTIAL_ID
    }

    pub fn principal(&self) -> Principal {
        Principal::remote_credential(
            self.subject.clone(),
            self.credential_id.clone(),
            self.device_id.map(|device_id| device_id.to_string()),
            self.scopes.iter().cloned(),
        )
    }

    pub fn allows(&self, scope: &str) -> bool {
        self.scopes.contains(scope)
    }

    /// Resolve a public capability through the shared authorization policy.
    ///
    /// Capabilities normally use the same identifier as their required scope.
    /// `preview.proxy` is a transport description of `artifact.preview`, not a
    /// second privilege, so it deliberately shares that scope.
    pub fn grants_capability(&self, capability: &str) -> bool {
        let required_scope = match capability {
            "preview.proxy" => "artifact.preview",
            "file.read" | "file.write" | "git.read" | "git.write" | "terminal"
            | "workspace.read" | "workspace.write" | "project.write" | "session.write"
            | "agent.read" | "agent.write" => "application.call",
            scope => scope,
        };
        self.allows(required_scope)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AuthStoreError {
    #[error("authentication store failed")]
    Database(#[from] sqlx::Error),
    #[error("requested device scope is not allowed")]
    InvalidScope,
    #[error("pairing token is invalid")]
    InvalidPairing,
    #[error("pairing token has expired")]
    PairingExpired,
    #[error("pairing token was already redeemed")]
    PairingRedeemed,
    #[error("device name is invalid")]
    InvalidDeviceName,
    #[error("device Ed25519 public key is invalid")]
    InvalidPublicKey,
    #[error("channel binding signature is invalid")]
    InvalidChannelBindingSignature,
    #[error("channel binding recipient host_id does not match")]
    ChannelBindingRecipientMismatch,
    #[error("channel binding timestamp is outside the allowed 60s window")]
    ChannelBindingTimestampSkew,
    #[error("channel binding session_nonce was already used")]
    ChannelBindingReplay,
    #[error("device credential was not found")]
    DeviceNotFound,
    #[error("credential lacks the required scope")]
    Forbidden,
    #[error("device pairing is unavailable for this server composition")]
    PairingUnavailable,
    #[error("another mobile device ({existing_device_name}) is already connected to this computer")]
    MobileDeviceConflict {
        existing_device_id: DeviceId,
        existing_device_name: String,
    },
}

pub trait AuthClock: Send + Sync {
    fn unix_seconds(&self) -> i64;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemAuthClock;

impl AuthClock for SystemAuthClock {
    fn unix_seconds(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs() as i64)
    }
}

#[async_trait]
pub trait ServerAuth: Send + Sync {
    async fn authenticate(
        &self,
        candidate: &str,
    ) -> Result<Option<AuthenticatedCredential>, AuthStoreError>;

    async fn is_active(&self, credential: &AuthenticatedCredential)
    -> Result<bool, AuthStoreError>;

    async fn create_pairing(
        &self,
        creator: &AuthenticatedCredential,
        request: CreatePairingRequest,
    ) -> Result<PairingChallenge, AuthStoreError>;

    async fn redeem_pairing(
        &self,
        request: RedeemPairingRequest,
    ) -> Result<DeviceCredential, AuthStoreError>;

    async fn revoke_device(
        &self,
        actor: &AuthenticatedCredential,
        device_id: DeviceId,
    ) -> Result<RevokeDeviceResponse, AuthStoreError>;

    async fn list_devices(
        &self,
        actor: &AuthenticatedCredential,
    ) -> Result<Vec<PairedDeviceRecord>, AuthStoreError>;

    async fn record_device_connection(
        &self,
        _device_id: DeviceId,
        _client_kind: Option<&str>,
        _ip_address: Option<&str>,
    ) -> Result<(), AuthStoreError> {
        Ok(())
    }

    async fn create_connect_request(
        &self,
        _host_id: &str,
        _request: CreateDeviceConnectRequest,
        _ip_address: Option<&str>,
        _account_display_name: Option<&str>,
        _auto_approve: bool,
    ) -> Result<PollDeviceConnectResponse, AuthStoreError> {
        Err(AuthStoreError::PairingUnavailable)
    }

    async fn poll_connect_request(
        &self,
        _host_id: &str,
        _request_id: PairingId,
    ) -> Result<PollDeviceConnectResponse, AuthStoreError> {
        Err(AuthStoreError::PairingUnavailable)
    }

    async fn list_connect_requests(
        &self,
        _actor: &AuthenticatedCredential,
    ) -> Result<Vec<PendingDeviceConnectRequest>, AuthStoreError> {
        Err(AuthStoreError::PairingUnavailable)
    }

    async fn respond_connect_request(
        &self,
        _actor: &AuthenticatedCredential,
        _request_id: PairingId,
        _approve: bool,
    ) -> Result<(), AuthStoreError> {
        Err(AuthStoreError::PairingUnavailable)
    }

    fn sqlite_pool(&self) -> Option<&SqlitePool> {
        None
    }
}

pub(crate) struct StaticServerAuth {
    credentials: ServerCredentials,
    credential: AuthenticatedCredential,
}

impl StaticServerAuth {
    pub(crate) fn new(credentials: ServerCredentials) -> Self {
        Self {
            credentials,
            credential: AuthenticatedCredential {
                credential_id: "static-server-token".to_owned(),
                kind: CredentialKind::Server,
                subject: "server-token".to_owned(),
                device_id: None,
                scopes: ADMIN_SCOPES
                    .iter()
                    .map(|scope| (*scope).to_owned())
                    .collect(),
            },
        }
    }
}

#[async_trait]
impl ServerAuth for StaticServerAuth {
    async fn authenticate(
        &self,
        candidate: &str,
    ) -> Result<Option<AuthenticatedCredential>, AuthStoreError> {
        Ok(self
            .credentials
            .token_digest
            .verifies(candidate)
            .then(|| self.credential.clone()))
    }

    async fn is_active(
        &self,
        credential: &AuthenticatedCredential,
    ) -> Result<bool, AuthStoreError> {
        Ok(credential == &self.credential)
    }

    async fn create_pairing(
        &self,
        _creator: &AuthenticatedCredential,
        _request: CreatePairingRequest,
    ) -> Result<PairingChallenge, AuthStoreError> {
        Err(AuthStoreError::PairingUnavailable)
    }

    async fn redeem_pairing(
        &self,
        _request: RedeemPairingRequest,
    ) -> Result<DeviceCredential, AuthStoreError> {
        Err(AuthStoreError::PairingUnavailable)
    }

    async fn revoke_device(
        &self,
        _actor: &AuthenticatedCredential,
        _device_id: DeviceId,
    ) -> Result<RevokeDeviceResponse, AuthStoreError> {
        Err(AuthStoreError::PairingUnavailable)
    }

    async fn list_devices(
        &self,
        _actor: &AuthenticatedCredential,
    ) -> Result<Vec<PairedDeviceRecord>, AuthStoreError> {
        Err(AuthStoreError::PairingUnavailable)
    }
}

#[derive(Clone)]
pub struct SqliteServerAuth {
    pool: SqlitePool,
    read_pool: SqlitePool,
    clock: Arc<dyn AuthClock>,
    pairing_ttl_seconds: i64,
}

impl SqliteServerAuth {
    pub fn new(pool: SqlitePool) -> Self {
        Self::with_clock(pool, Arc::new(SystemAuthClock))
    }

    pub fn with_clock(pool: SqlitePool, clock: Arc<dyn AuthClock>) -> Self {
        let read_pool = pool.clone();
        Self {
            pool,
            read_pool,
            clock,
            pairing_ttl_seconds: PAIRING_TTL_DEFAULT_SECONDS,
        }
    }

    pub fn with_read_pool(mut self, read_pool: SqlitePool) -> Self {
        self.read_pool = read_pool;
        self
    }

    fn now(&self) -> i64 {
        self.clock.unix_seconds()
    }
}

fn decode_hex_blob(hex: &str) -> Option<Vec<u8>> {
    let bytes = hex.as_bytes();
    if !bytes.len().is_multiple_of(2) || bytes.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

mod sqlite_auth;

#[cfg(test)]
#[path = "tests.rs"]
mod host_console_pairing_tests;

#[allow(unused_imports)]
use sqlite_auth::*;

#[allow(unused_imports)]
pub(crate) use sqlite_auth::{infer_client_kind, infer_preset};
