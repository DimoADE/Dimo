//! Persistent long-term Ed25519 Host identity for authenticated E2EE v2 handshakes.
//!
//! Each Host generates and persists an Ed25519 PKCS#8 keypair in
//! `<asset_dir>/host-e2ee-identity.json` (with one-time read/migration from
//! legacy `<asset_dir>/host-identity.json` if it holds `pkcs8B64`). Clients
//! obtain the Host's raw 32-byte public key (base64url no-pad) via pairing
//! invitations, capabilities, `/health`, or account presence, and verify the
//! server's Ed25519 signature over each ephemeral ECDH P-256 handshake
//! transcript to defeat MITM relays.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD as BASE64_URL},
};
use ring::{
    rand::SystemRandom,
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize};

const IDENTITY_FILE_NAME: &str = "host-e2ee-identity.json";
const LEGACY_IDENTITY_FILE_NAME: &str = "host-identity.json";
const E2EE_V2_DOMAIN_PREFIX: &str = "dimo-e2ee-v2";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredHostIdentity {
    pkcs8_b64: String,
    public_key_ed25519: String,
}

pub struct HostIdentity {
    keypair: Ed25519KeyPair,
    public_key_b64url: String,
}

impl std::fmt::Debug for HostIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostIdentity")
            .field("public_key_b64url", &self.public_key_b64url)
            .finish_non_exhaustive()
    }
}

static GLOBAL_HOST_IDENTITY: OnceLock<HostIdentity> = OnceLock::new();

fn identity_file_path() -> PathBuf {
    utils::assets::host_e2ee_identity_path(&utils::assets::asset_dir())
}

fn decode_b64_flexible(input: &str) -> Option<Vec<u8>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    BASE64_URL
        .decode(trimmed)
        .or_else(|_| URL_SAFE.decode(trimmed))
        .or_else(|_| STANDARD_NO_PAD.decode(trimmed))
        .or_else(|_| STANDARD.decode(trimmed))
        .ok()
}

fn try_read_identity_file(path: &Path) -> Option<(HostIdentity, StoredHostIdentity)> {
    let raw = std::fs::read_to_string(path).ok()?;
    let stored = serde_json::from_str::<StoredHostIdentity>(&raw).ok()?;
    let pkcs8 = decode_b64_flexible(&stored.pkcs8_b64)?;
    let keypair = Ed25519KeyPair::from_pkcs8(&pkcs8).ok()?;
    let public_key_b64url = BASE64_URL.encode(keypair.public_key().as_ref());
    let normalized = StoredHostIdentity {
        pkcs8_b64: BASE64_URL.encode(&pkcs8),
        public_key_ed25519: public_key_b64url.clone(),
    };
    Some((
        HostIdentity {
            keypair,
            public_key_b64url,
        },
        normalized,
    ))
}

fn write_identity_file(path: &Path, json: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let tmp_name = format!(
        "{}.{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(IDENTITY_FILE_NAME),
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    );
    let tmp_path = path.with_file_name(tmp_name);

    let write_result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp_path)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }

    if let Err(error) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(error);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

impl HostIdentity {
    /// Loads the persisted Ed25519 Host identity from `path`, migrating once from
    /// sibling legacy `host-identity.json` if `path` is `host-e2ee-identity.json`
    /// and does not exist yet, or generates and persists a new keypair otherwise.
    pub fn load_or_create_at(path: &Path) -> Result<Self, String> {
        if let Some((identity, _)) = try_read_identity_file(path) {
            return Ok(identity);
        }

        if path.file_name().and_then(|name| name.to_str()) == Some(IDENTITY_FILE_NAME) {
            let legacy_path = path.with_file_name(LEGACY_IDENTITY_FILE_NAME);
            if let Some((identity, stored)) = try_read_identity_file(&legacy_path) {
                if let Ok(json) = serde_json::to_string_pretty(&stored)
                    && let Err(error) = write_identity_file(path, &json)
                {
                    tracing::warn!(
                        path = %path.display(),
                        legacy_path = %legacy_path.display(),
                        %error,
                        "Failed to persist migrated Host Ed25519 identity"
                    );
                }
                return Ok(identity);
            }
        }

        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| "failed to generate Host Ed25519 keypair".to_string())?;
        let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| "failed to parse generated Host Ed25519 keypair".to_string())?;
        let public_key_b64url = BASE64_URL.encode(keypair.public_key().as_ref());

        let stored = StoredHostIdentity {
            pkcs8_b64: BASE64_URL.encode(pkcs8.as_ref()),
            public_key_ed25519: public_key_b64url.clone(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&stored)
            && let Err(error) = write_identity_file(path, &json)
        {
            tracing::warn!(
                path = %path.display(),
                %error,
                "Failed to persist Host Ed25519 identity"
            );
        }

        Ok(Self {
            keypair,
            public_key_b64url,
        })
    }

    /// Generates an ephemeral in-memory keypair (fallback only if disk-backed load fails).
    fn generate_ephemeral() -> Self {
        let rng = SystemRandom::new();
        let pkcs8 =
            Ed25519KeyPair::generate_pkcs8(&rng).expect("CSPRNG must generate Ed25519 keypair");
        let keypair =
            Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("generated Ed25519 PKCS#8 is valid");
        let public_key_b64url = BASE64_URL.encode(keypair.public_key().as_ref());
        Self {
            keypair,
            public_key_b64url,
        }
    }

    /// Base64url no-pad encoding of the 32-byte raw Ed25519 public key.
    pub fn public_key_b64url(&self) -> String {
        self.public_key_b64url.clone()
    }

    /// Signs the E2EE v2 handshake transcript with this Host's long-term Ed25519 key,
    /// returning the base64url no-pad 64-byte signature.
    pub fn sign_e2ee_v2_handshake(
        &self,
        host_id: &str,
        session_id: &str,
        client_pub_b64: &str,
        server_pub_b64: &str,
        unix_ts: u64,
    ) -> String {
        let transcript = build_e2ee_v2_transcript(
            host_id,
            session_id,
            client_pub_b64,
            server_pub_b64,
            unix_ts,
        );
        let sig = self.keypair.sign(transcript.as_bytes());
        BASE64_URL.encode(sig.as_ref())
    }
}

/// Returns the process-wide persistent Host Ed25519 identity loaded from
/// `<asset_dir>/host-e2ee-identity.json` (migrating from legacy
/// `<asset_dir>/host-identity.json` if present).
pub fn global_host_identity() -> &'static HostIdentity {
    GLOBAL_HOST_IDENTITY.get_or_init(|| {
        let path = identity_file_path();
        match HostIdentity::load_or_create_at(&path) {
            Ok(identity) => identity,
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "Failed to load or create persistent Host Ed25519 identity; falling back to ephemeral identity"
                );
                HostIdentity::generate_ephemeral()
            }
        }
    })
}

/// Builds the exact UTF-8 transcript signed by the Host in E2EE v2 handshakes:
/// `dimo-e2ee-v2.<host_id>.<session_id>.<client_pub_b64>.<server_pub_b64>.<unix_ts>`
pub fn build_e2ee_v2_transcript(
    host_id: &str,
    session_id: &str,
    client_pub_b64: &str,
    server_pub_b64: &str,
    unix_ts: u64,
) -> String {
    format!("{E2EE_V2_DOMAIN_PREFIX}.{host_id}.{session_id}.{client_pub_b64}.{server_pub_b64}.{unix_ts}")
}

/// Verifies an E2EE v2 Ed25519 handshake signature against a raw 32-byte public key.
/// Accepts both standard and URL-safe base64 (with or without padding).
pub fn verify_e2ee_v2_signature(
    pubkey_b64: &str,
    transcript: &str,
    sig_b64: &str,
) -> Result<(), String> {
    let pubkey_bytes =
        decode_b64_flexible(pubkey_b64).ok_or_else(|| "invalid Host public key encoding".to_string())?;
    if pubkey_bytes.len() != 32 {
        return Err(format!(
            "invalid Host Ed25519 public key length: expected 32 bytes, got {}",
            pubkey_bytes.len()
        ));
    }

    let sig_bytes =
        decode_b64_flexible(sig_b64).ok_or_else(|| "invalid E2EE v2 signature encoding".to_string())?;
    if sig_bytes.len() != 64 {
        return Err(format!(
            "invalid Ed25519 signature length: expected 64 bytes, got {}",
            sig_bytes.len()
        ));
    }

    UnparsedPublicKey::new(&ED25519, &pubkey_bytes)
        .verify(transcript.as_bytes(), &sig_bytes)
        .map_err(|_| "E2EE v2 Host handshake signature verification failed".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keypair_persists_across_loads_in_temp_dir() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("host-identity.json");

        let first = HostIdentity::load_or_create_at(&path).expect("create host identity");
        assert!(path.exists());
        let pub1 = first.public_key_b64url();
        assert_eq!(BASE64_URL.decode(&pub1).expect("decode pub").len(), 32);

        let second = HostIdentity::load_or_create_at(&path).expect("reload host identity");
        assert_eq!(second.public_key_b64url(), pub1);
    }

    #[test]
    fn sign_and_verify_e2ee_v2_handshake_and_reject_tampering() {
        let dir = tempfile::tempdir().expect("temp dir");
        let identity =
            HostIdentity::load_or_create_at(&dir.path().join("host-identity.json")).expect("id");

        let host_id = "host_test_123";
        let session_id = "0123456789abcdef0123456789abcdef";
        let client_pub = "BClientPubKeyBase64Example==";
        let server_pub = "BServerPubKeyBase64Example==";
        let unix_ts = 1_730_000_000u64;

        let sig = identity.sign_e2ee_v2_handshake(
            host_id,
            session_id,
            client_pub,
            server_pub,
            unix_ts,
        );
        let pub_b64 = identity.public_key_b64url();
        let transcript =
            build_e2ee_v2_transcript(host_id, session_id, client_pub, server_pub, unix_ts);

        assert_eq!(
            transcript,
            "dimo-e2ee-v2.host_test_123.0123456789abcdef0123456789abcdef.BClientPubKeyBase64Example==.BServerPubKeyBase64Example==.1730000000"
        );
        verify_e2ee_v2_signature(&pub_b64, &transcript, &sig).expect("valid signature must verify");

        // Standard base64 encoding of the same pubkey/sig must also verify.
        let pub_std = STANDARD.encode(BASE64_URL.decode(&pub_b64).unwrap());
        let sig_std = STANDARD.encode(BASE64_URL.decode(&sig).unwrap());
        verify_e2ee_v2_signature(&pub_std, &transcript, &sig_std)
            .expect("standard base64 encoding must also verify");

        // Tampered server_pub_b64 must fail.
        let bad_server_pub = build_e2ee_v2_transcript(
            host_id,
            session_id,
            client_pub,
            "BMitmServerPubKeyBase64==",
            unix_ts,
        );
        assert!(verify_e2ee_v2_signature(&pub_b64, &bad_server_pub, &sig).is_err());

        // Tampered host_id must fail.
        let bad_host_id = build_e2ee_v2_transcript(
            "host_other_999",
            session_id,
            client_pub,
            server_pub,
            unix_ts,
        );
        assert!(verify_e2ee_v2_signature(&pub_b64, &bad_host_id, &sig).is_err());

        // Tampered unix_ts must fail.
        let bad_ts = build_e2ee_v2_transcript(
            host_id,
            session_id,
            client_pub,
            server_pub,
            unix_ts + 1,
        );
        assert!(verify_e2ee_v2_signature(&pub_b64, &bad_ts, &sig).is_err());

        // Wrong Host identity key must fail.
        let other = HostIdentity::load_or_create_at(&dir.path().join("other-identity.json"))
            .expect("other id");
        assert!(verify_e2ee_v2_signature(&other.public_key_b64url(), &transcript, &sig).is_err());
    }

    #[test]
    fn e2ee_identity_and_host_id_coexist_without_collision() {
        let dir = tempfile::tempdir().expect("temp dir");
        let host_id_path = utils::assets::host_identity_path(dir.path());
        let e2ee_path = utils::assets::host_e2ee_identity_path(dir.path());
        assert_ne!(host_id_path, e2ee_path);

        let host_id_1 = utils::assets::load_or_create_host_id(dir.path()).expect("host_id");
        let e2ee_1 = HostIdentity::load_or_create_at(&e2ee_path).expect("e2ee identity");

        // Reloading both in reverse order must yield identical values with zero overwrite.
        let e2ee_2 = HostIdentity::load_or_create_at(&e2ee_path).expect("reload e2ee identity");
        let host_id_2 = utils::assets::load_or_create_host_id(dir.path()).expect("reload host_id");

        assert_eq!(host_id_1, host_id_2);
        assert_eq!(e2ee_1.public_key_b64url(), e2ee_2.public_key_b64url());

        let host_id_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&host_id_path).unwrap()).unwrap();
        assert_eq!(host_id_json["host_id"], host_id_1);
        assert!(host_id_json.get("pkcs8B64").is_none());

        let e2ee_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&e2ee_path).unwrap()).unwrap();
        assert_eq!(e2ee_json["publicKeyEd25519"], e2ee_1.public_key_b64url());
        assert!(e2ee_json.get("host_id").is_none());
    }

    #[test]
    fn e2ee_identity_migrates_legacy_host_identity_file_in_both_startup_orders() {
        // Order 1: HostIdentity loads before utils::assets::load_or_create_host_id.
        let dir1 = tempfile::tempdir().expect("temp dir 1");
        let legacy_path_1 = utils::assets::host_identity_path(dir1.path());
        let e2ee_path_1 = utils::assets::host_e2ee_identity_path(dir1.path());
        let original_1 =
            HostIdentity::load_or_create_at(&legacy_path_1).expect("seed legacy keypair 1");
        assert!(!e2ee_path_1.exists());

        let migrated_1 =
            HostIdentity::load_or_create_at(&e2ee_path_1).expect("migrate legacy keypair 1");
        assert_eq!(migrated_1.public_key_b64url(), original_1.public_key_b64url());
        assert!(e2ee_path_1.exists());

        let host_id_1 = utils::assets::load_or_create_host_id(dir1.path()).expect("mint host_id 1");
        let reloaded_1 =
            HostIdentity::load_or_create_at(&e2ee_path_1).expect("reload migrated keypair 1");
        assert_eq!(reloaded_1.public_key_b64url(), original_1.public_key_b64url());
        assert_eq!(
            utils::assets::load_or_create_host_id(dir1.path()).expect("reload host_id 1"),
            host_id_1
        );

        // Order 2: utils::assets::load_or_create_host_id runs BEFORE HostIdentity loads.
        let dir2 = tempfile::tempdir().expect("temp dir 2");
        let legacy_path_2 = utils::assets::host_identity_path(dir2.path());
        let e2ee_path_2 = utils::assets::host_e2ee_identity_path(dir2.path());
        let original_2 =
            HostIdentity::load_or_create_at(&legacy_path_2).expect("seed legacy keypair 2");
        assert!(!e2ee_path_2.exists());

        let host_id_2 = utils::assets::load_or_create_host_id(dir2.path()).expect("mint host_id 2");
        assert!(e2ee_path_2.exists());
        let migrated_2 =
            HostIdentity::load_or_create_at(&e2ee_path_2).expect("load preserved keypair 2");
        assert_eq!(migrated_2.public_key_b64url(), original_2.public_key_b64url());
        assert_eq!(
            utils::assets::load_or_create_host_id(dir2.path()).expect("reload host_id 2"),
            host_id_2
        );
    }
}
