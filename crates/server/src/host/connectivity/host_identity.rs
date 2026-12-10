//! Persistent long-term Ed25519 Host identity for authenticated E2EE v2 handshakes.
//!
//! Each Host generates and persists an Ed25519 PKCS#8 keypair in
//! `<host_data_dir>/host-e2ee-identity.json` (with one-time read/migration from
//! sibling legacy `host-identity.json` and legacy `<asset_dir>` if it holds
//! `pkcs8B64`). Clients obtain the Host's raw 32-byte public key (base64url
//! no-pad) via pairing invitations, capabilities, `/health`, or account
//! presence, and verify the server's Ed25519 signature over each ephemeral ECDH
//! P-256 handshake transcript to defeat MITM relays.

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
    utils::assets::host_e2ee_identity_path(&utils::assets::host_data_dir())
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

enum ReadIdentityResult {
    Found(HostIdentity, StoredHostIdentity),
    NotFound,
    InvalidContent,
    IoError(std::io::Error),
}

fn read_identity_file(path: &Path) -> ReadIdentityResult {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return ReadIdentityResult::NotFound;
        }
        Err(error) => return ReadIdentityResult::IoError(error),
    };
    let Ok(stored) = serde_json::from_str::<StoredHostIdentity>(&raw) else {
        return ReadIdentityResult::InvalidContent;
    };
    let Some(pkcs8) = decode_b64_flexible(&stored.pkcs8_b64) else {
        return ReadIdentityResult::InvalidContent;
    };
    let Ok(keypair) = Ed25519KeyPair::from_pkcs8(&pkcs8) else {
        return ReadIdentityResult::InvalidContent;
    };
    let public_key_b64url = BASE64_URL.encode(keypair.public_key().as_ref());
    let normalized = StoredHostIdentity {
        pkcs8_b64: BASE64_URL.encode(&pkcs8),
        public_key_ed25519: public_key_b64url.clone(),
    };
    ReadIdentityResult::Found(
        HostIdentity {
            keypair,
            public_key_b64url,
        },
        normalized,
    )
}

/// Atomically persists `json` to `path` without clobbering an existing file.
///
/// Returns `Ok(true)` when this call created `path`, `Ok(false)` when `path`
/// already existed (e.g. won by a concurrent process/thread), or `Err` on
/// write failure.
fn write_identity_file_create_new(path: &Path, json: &str) -> std::io::Result<bool> {
    if path.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "cannot create identity file because a directory exists at {}",
                path.display()
            ),
        ));
    }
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

    match std::fs::hard_link(&tmp_path, path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp_path);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            }
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&tmp_path);
            if path.is_dir() {
                return Err(error);
            }
            Ok(false)
        }
        Err(link_err) => {
            let _ = std::fs::remove_file(&tmp_path);
            if path.is_dir() {
                return Err(link_err);
            }
            if path.exists() {
                return Ok(false);
            }
            // Fallback for filesystems without hard-link support (e.g. FAT32/FUSE).
            let mut open_opts = std::fs::OpenOptions::new();
            open_opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                open_opts.mode(0o600);
            }
            match open_opts.open(path) {
                Ok(mut file) => {
                    if let Err(write_err) =
                        file.write_all(json.as_bytes()).and_then(|()| file.sync_all())
                    {
                        let _ = std::fs::remove_file(path);
                        return Err(write_err);
                    }
                    Ok(true)
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if path.is_dir() {
                        Err(error)
                    } else {
                        Ok(false)
                    }
                }
                Err(_) => Err(link_err),
            }
        }
    }
}

fn persist_or_load_existing(
    path: &Path,
    candidate: HostIdentity,
    stored: &StoredHostIdentity,
) -> Result<HostIdentity, String> {
    let json = serde_json::to_string_pretty(stored)
        .map_err(|error| format!("failed to serialize Host Ed25519 identity: {error}"))?;
    match write_identity_file_create_new(path, &json) {
        Ok(true) => Ok(candidate),
        Ok(false) => match read_identity_file(path) {
            ReadIdentityResult::Found(existing, _) => Ok(existing),
            ReadIdentityResult::IoError(error) => Err(format!(
                "Host Ed25519 identity already exists at {} but could not be read: {error}",
                path.display()
            )),
            ReadIdentityResult::InvalidContent => Err(format!(
                "Host Ed25519 identity already exists at {} with invalid content",
                path.display()
            )),
            ReadIdentityResult::NotFound => match write_identity_file_create_new(path, &json) {
                Ok(true) => Ok(candidate),
                Ok(false) => match read_identity_file(path) {
                    ReadIdentityResult::Found(existing, _) => Ok(existing),
                    _ => Err(format!(
                        "failed to converge on persisted Host Ed25519 identity at {}",
                        path.display()
                    )),
                },
                Err(error) => {
                    tracing::warn!(
                        path = %path.display(),
                        %error,
                        "Failed to persist Host Ed25519 identity"
                    );
                    Ok(candidate)
                }
            },
        },
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "Failed to persist Host Ed25519 identity"
            );
            Ok(candidate)
        }
    }
}

impl HostIdentity {
    /// Loads the persisted Ed25519 Host identity from `path`, migrating once from
    /// sibling legacy `host-identity.json` if `path` is `host-e2ee-identity.json`
    /// and does not exist yet, or generates and persists a new keypair otherwise.
    pub fn load_or_create_at(path: &Path) -> Result<Self, String> {
        Self::load_or_create_at_with_fallbacks(path, &[])
    }

    fn load_or_create_at_with_fallbacks(
        path: &Path,
        fallback_dirs: &[&Path],
    ) -> Result<Self, String> {
        match read_identity_file(path) {
            ReadIdentityResult::Found(identity, _) => return Ok(identity),
            ReadIdentityResult::IoError(error) => {
                return Err(format!(
                    "failed to read Host Ed25519 identity at {}: {error}",
                    path.display()
                ));
            }
            ReadIdentityResult::InvalidContent => {
                return Err(format!(
                    "existing Host Ed25519 identity at {} has invalid content; refusing to overwrite",
                    path.display()
                ));
            }
            ReadIdentityResult::NotFound => {}
        }

        if path.file_name().and_then(|name| name.to_str()) == Some(IDENTITY_FILE_NAME) {
            let legacy_path = path.with_file_name(LEGACY_IDENTITY_FILE_NAME);
            match read_identity_file(&legacy_path) {
                ReadIdentityResult::Found(identity, stored) => {
                    return persist_or_load_existing(path, identity, &stored);
                }
                ReadIdentityResult::IoError(error) => {
                    // Re-read `path` in case `assets.rs` just finished migrating and
                    // atomically replaced `host-identity.json`.
                    if let ReadIdentityResult::Found(identity, _) = read_identity_file(path) {
                        return Ok(identity);
                    }
                    return Err(format!(
                        "failed to read legacy Host identity at {}: {error}",
                        legacy_path.display()
                    ));
                }
                ReadIdentityResult::NotFound | ReadIdentityResult::InvalidContent => {
                    // Legacy did not contain an E2EE keypair (for example because `assets.rs`
                    // just migrated it into `path` and rewrote `host-identity.json` with
                    // `{"host_id": "..."}`). Re-read `path` before generating a new keypair.
                    match read_identity_file(path) {
                        ReadIdentityResult::Found(identity, _) => return Ok(identity),
                        ReadIdentityResult::IoError(error) => {
                            return Err(format!(
                                "failed to re-read Host Ed25519 identity at {}: {error}",
                                path.display()
                            ));
                        }
                        ReadIdentityResult::InvalidContent => {
                            return Err(format!(
                                "existing Host Ed25519 identity at {} has invalid content; refusing to overwrite",
                                path.display()
                            ));
                        }
                        ReadIdentityResult::NotFound => {}
                    }
                }
            }
        }

        for fallback_dir in fallback_dirs {
            let fallback_e2ee = utils::assets::host_e2ee_identity_path(fallback_dir);
            match read_identity_file(&fallback_e2ee) {
                ReadIdentityResult::Found(identity, stored) => {
                    return persist_or_load_existing(path, identity, &stored);
                }
                ReadIdentityResult::IoError(error) => {
                    return Err(format!(
                        "failed to read fallback Host Ed25519 identity at {}: {error}",
                        fallback_e2ee.display()
                    ));
                }
                ReadIdentityResult::NotFound | ReadIdentityResult::InvalidContent => {}
            }

            let fallback_legacy = utils::assets::host_identity_path(fallback_dir);
            match read_identity_file(&fallback_legacy) {
                ReadIdentityResult::Found(identity, stored) => {
                    return persist_or_load_existing(path, identity, &stored);
                }
                ReadIdentityResult::IoError(error) => {
                    if let ReadIdentityResult::Found(identity, stored) =
                        read_identity_file(&fallback_e2ee)
                    {
                        return persist_or_load_existing(path, identity, &stored);
                    }
                    return Err(format!(
                        "failed to read fallback legacy Host identity at {}: {error}",
                        fallback_legacy.display()
                    ));
                }
                ReadIdentityResult::NotFound | ReadIdentityResult::InvalidContent => {
                    if let ReadIdentityResult::Found(identity, stored) =
                        read_identity_file(&fallback_e2ee)
                    {
                        return persist_or_load_existing(path, identity, &stored);
                    }
                }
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
        persist_or_load_existing(
            path,
            Self {
                keypair,
                public_key_b64url,
            },
            &stored,
        )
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
/// `<host_data_dir>/host-e2ee-identity.json` (migrating from sibling legacy
/// `host-identity.json` or legacy `<asset_dir>` if `host_data_dir() != asset_dir()`).
pub fn global_host_identity() -> &'static HostIdentity {
    GLOBAL_HOST_IDENTITY.get_or_init(|| {
        let path = identity_file_path();
        let primary_dir = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(utils::assets::host_data_dir);
        let asset_dir = utils::assets::asset_dir();
        let fallbacks: Vec<&Path> = (!utils::assets::same_data_dir(&primary_dir, &asset_dir))
            .then_some(asset_dir.as_path())
            .into_iter()
            .collect();
        match HostIdentity::load_or_create_at_with_fallbacks(&path, &fallbacks) {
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

    #[test]
    fn concurrent_load_or_create_at_converges_on_single_persisted_keypair() {
        use std::sync::{Arc, Barrier};

        let dir = tempfile::tempdir().expect("temp dir");
        let path = utils::assets::host_e2ee_identity_path(dir.path());
        let threads = 8usize;
        let barrier = Arc::new(Barrier::new(threads));

        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            let path = path.clone();
            let barrier = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                barrier.wait();
                HostIdentity::load_or_create_at(&path)
                    .expect("concurrent load_or_create_at must succeed")
                    .public_key_b64url()
            }));
        }

        let results: Vec<String> = handles
            .into_iter()
            .map(|h| h.join().expect("thread join"))
            .collect();
        let persisted = HostIdentity::load_or_create_at(&path)
            .expect("reload persisted")
            .public_key_b64url();

        for pubkey in results {
            assert_eq!(
                pubkey, persisted,
                "every concurrent caller must converge on the exact persisted keypair"
            );
        }
    }

    #[test]
    fn concurrent_migration_race_with_assets_host_id_preserves_legacy_keypair() {
        use std::sync::{Arc, Barrier};

        for _ in 0..8 {
            let dir = tempfile::tempdir().expect("temp dir");
            let legacy_path = utils::assets::host_identity_path(dir.path());
            let e2ee_path = utils::assets::host_e2ee_identity_path(dir.path());

            let original =
                HostIdentity::load_or_create_at(&legacy_path).expect("seed legacy keypair");
            let expected_pub = original.public_key_b64url();
            assert!(!e2ee_path.exists());

            let barrier = Arc::new(Barrier::new(4));
            let mut e2ee_handles = Vec::new();
            for _ in 0..3 {
                let e2ee_path = e2ee_path.clone();
                let barrier = Arc::clone(&barrier);
                e2ee_handles.push(std::thread::spawn(move || {
                    barrier.wait();
                    HostIdentity::load_or_create_at(&e2ee_path)
                        .expect("e2ee load during migration race")
                        .public_key_b64url()
                }));
            }

            let data_root = dir.path().to_path_buf();
            let assets_barrier = Arc::clone(&barrier);
            let assets_handle = std::thread::spawn(move || {
                assets_barrier.wait();
                utils::assets::load_or_create_host_id(&data_root)
                    .expect("assets load_or_create_host_id during migration race")
            });

            let host_id = assets_handle.join().expect("assets thread");
            assert!(!host_id.is_empty());
            for handle in e2ee_handles {
                let observed = handle.join().expect("e2ee thread");
                assert_eq!(
                    observed, expected_pub,
                    "migration race must preserve the legacy Ed25519 keypair"
                );
            }
            assert_eq!(
                HostIdentity::load_or_create_at(&e2ee_path)
                    .expect("final reload")
                    .public_key_b64url(),
                expected_pub
            );
        }
    }

    #[test]
    fn existing_valid_identity_is_never_overwritten_and_io_errors_do_not_clobber() {
        let dir = tempfile::tempdir().expect("temp dir");
        let e2ee_path = utils::assets::host_e2ee_identity_path(dir.path());

        let original = HostIdentity::load_or_create_at(&e2ee_path).expect("create original");
        let original_raw = std::fs::read_to_string(&e2ee_path).expect("read original");

        // Attempting to persist a different candidate via `persist_or_load_existing`
        // must converge on the existing persisted keypair without modifying the file.
        let rival = HostIdentity::generate_ephemeral();
        let rival_stored = StoredHostIdentity {
            pkcs8_b64: "ignored".to_string(),
            public_key_ed25519: rival.public_key_b64url(),
        };
        let converged = persist_or_load_existing(&e2ee_path, rival, &rival_stored)
            .expect("converge on existing");
        assert_eq!(converged.public_key_b64url(), original.public_key_b64url());
        assert_eq!(
            std::fs::read_to_string(&e2ee_path).expect("read after rival"),
            original_raw
        );

        // If `path` is unreadable due to an OS IO error (e.g. a directory occupies `path`),
        // `load_or_create_at` must return `Err` instead of generating/overwriting.
        let blocked_dir = dir.path().join("blocked-dir-identity");
        std::fs::create_dir(&blocked_dir).expect("create blocking dir");
        let err = HostIdentity::load_or_create_at(&blocked_dir)
            .expect_err("non-NotFound IO error must not fall through");
        assert!(err.contains("failed to read Host Ed25519 identity"));
        assert!(blocked_dir.is_dir());
    }

    #[test]
    fn host_data_dir_migrates_from_legacy_asset_dir_fallback() {
        // Case 1: legacy asset_dir holds `host-e2ee-identity.json`.
        let primary_1 = tempfile::tempdir().expect("primary 1");
        let fallback_1 = tempfile::tempdir().expect("fallback 1");
        let fallback_e2ee = utils::assets::host_e2ee_identity_path(fallback_1.path());
        let seeded_1 = HostIdentity::load_or_create_at(&fallback_e2ee).expect("seed fallback e2ee");

        let primary_e2ee_1 = utils::assets::host_e2ee_identity_path(primary_1.path());
        let loaded_1 =
            HostIdentity::load_or_create_at_with_fallbacks(&primary_e2ee_1, &[fallback_1.path()])
                .expect("migrate from fallback e2ee");
        assert_eq!(loaded_1.public_key_b64url(), seeded_1.public_key_b64url());
        assert!(primary_e2ee_1.exists());

        // Case 2: legacy asset_dir holds legacy `host-identity.json` with Ed25519 keypair.
        let primary_2 = tempfile::tempdir().expect("primary 2");
        let fallback_2 = tempfile::tempdir().expect("fallback 2");
        let fallback_legacy = utils::assets::host_identity_path(fallback_2.path());
        let seeded_2 =
            HostIdentity::load_or_create_at(&fallback_legacy).expect("seed fallback legacy");

        let primary_e2ee_2 = utils::assets::host_e2ee_identity_path(primary_2.path());
        let loaded_2 =
            HostIdentity::load_or_create_at_with_fallbacks(&primary_e2ee_2, &[fallback_2.path()])
                .expect("migrate from fallback legacy");
        assert_eq!(loaded_2.public_key_b64url(), seeded_2.public_key_b64url());
        assert!(primary_e2ee_2.exists());
    }
}
