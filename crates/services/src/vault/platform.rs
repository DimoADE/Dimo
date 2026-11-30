//! Platform-aware [`CredentialVault`] combining OS Keychain master-key custody with an
//! authenticated encrypted file store and deterministic host-key fallback for headless hosts.

use std::{
    fmt,
    path::{Path, PathBuf},
    sync::Arc,
};

use agents::secret_resolution::{OsSecretBackend, SecretBackend};
use anyhow::{Context, Result};
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use tracing::warn;

use super::{CredentialVault, EncryptedFileVault, crypto};

const DEFAULT_KEYCHAIN_MASTER_KEY_ID: &str = "dimo-bot-vault-master-key-v1";
const HOST_KEY_SALT: &[u8] = b"dimo-host-vault-fallback-salt-v1";
const HOST_KEY_INFO: &[u8] = b"dimo-host-vault-fallback-key-v1";

/// Active key-custody mode selected by [`PlatformCredentialVault`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultBackendKind {
    /// Vault master key is stored in the OS Keychain (macOS Keychain, Linux Secret Service,
    /// or Windows DPAPI) and never written in plaintext to disk.
    OsKeychain,
    /// OS Keychain was unavailable (e.g. headless server/CI) or fallback was explicitly
    /// requested; secrets remain authenticated-encrypted on disk using a host-derived key.
    EncryptedFileFallback,
}

/// Default on-disk location of Dimo's encrypted credential vault.
pub fn default_vault_path() -> PathBuf {
    utils::assets::asset_dir()
        .join("vault")
        .join("credentials.vault")
}

/// Derives a deterministic 256-bit host-scoped fallback key for headless environments where
/// an OS Keychain daemon is unavailable.
///
/// Never stores plaintext secrets on disk; combines host machine identity, user/home context,
/// and optional `DIMO_VAULT_KEY_SEED` via SHA-256 + HKDF-SHA256.
pub fn derive_host_key() -> [u8; 32] {
    let mut material = Sha256::new();
    material.update(b"dimo-host-identity-v1\0");

    if let Ok(seed) = std::env::var("DIMO_VAULT_KEY_SEED")
        && !seed.trim().is_empty()
    {
        material.update(b"seed:");
        material.update(seed.trim().as_bytes());
        material.update(b"\0");
    }

    if let Some(machine_id) = read_machine_identity() {
        material.update(b"machine:");
        material.update(machine_id.as_bytes());
        material.update(b"\0");
    }

    if let Some(home) = dirs::home_dir() {
        material.update(b"home:");
        material.update(home.to_string_lossy().as_bytes());
        material.update(b"\0");
    }

    for env_key in ["USER", "USERNAME", "HOSTNAME", "COMPUTERNAME"] {
        if let Ok(val) = std::env::var(env_key)
            && !val.trim().is_empty()
        {
            material.update(env_key.as_bytes());
            material.update(b":");
            material.update(val.trim().as_bytes());
            material.update(b"\0");
        }
    }

    material.update(b"asset_dir:");
    material.update(utils::assets::asset_dir().to_string_lossy().as_bytes());

    let ikm: [u8; 32] = material.finalize().into();
    let mut derived = [0u8; 32];
    crypto::hkdf_sha256(HOST_KEY_SALT, &ikm, HOST_KEY_INFO, &mut derived);
    derived
}

fn read_machine_identity() -> Option<String> {
    #[cfg(windows)]
    {
        if let Some(guid) = utils::windows_machine_guid() {
            return Some(guid);
        }
    }

    #[cfg(target_os = "linux")]
    {
        for candidate in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
            if let Ok(raw) = std::fs::read_to_string(candidate) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("ioreg")
            .args(["-rd1", "-c", "IOPlatformExpertDevice"])
            .output()
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                if line.contains("IOPlatformUUID")
                    && let Some(uuid) = line.split('"').nth(3)
                    && !uuid.trim().is_empty()
                {
                    return Some(uuid.trim().to_string());
                }
            }
        }
    }

    None
}

fn force_file_fallback_enabled() -> bool {
    std::env::var("DIMO_VAULT_FORCE_FILE_FALLBACK")
        .ok()
        .is_some_and(|val| {
            matches!(
                val.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        })
}

/// Production [`CredentialVault`] that protects vault entries with an OS Keychain-custodied
/// 256-bit master key when available, or cleanly delegates to [`EncryptedFileVault`] with a
/// host-derived key when running headless or without OS Keychain support.
pub struct PlatformCredentialVault {
    inner: EncryptedFileVault,
    backend_kind: VaultBackendKind,
}

impl fmt::Debug for PlatformCredentialVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlatformCredentialVault")
            .field("backend_kind", &self.backend_kind)
            .field("vault_path", &self.inner.path())
            .finish()
    }
}

impl PlatformCredentialVault {
    /// Opens the platform vault at [`default_vault_path`] using [`OsSecretBackend`].
    pub async fn open_default() -> Result<Self> {
        Self::open_with_path(default_vault_path()).await
    }

    /// Opens the platform vault at `vault_path` using [`OsSecretBackend`].
    pub async fn open_with_path(vault_path: PathBuf) -> Result<Self> {
        Self::open_with_keychain_backend(
            vault_path,
            Arc::new(OsSecretBackend::new()),
            DEFAULT_KEYCHAIN_MASTER_KEY_ID,
        )
        .await
    }

    /// Opens the platform vault with an explicit [`SecretBackend`] and keychain key ID.
    ///
    /// Primarily useful for dependency injection and deterministic testing of both
    /// OS Keychain and headless fallback flows.
    pub async fn open_with_keychain_backend(
        vault_path: PathBuf,
        keychain_backend: Arc<dyn SecretBackend>,
        keychain_key_id: impl Into<String>,
    ) -> Result<Self> {
        let keychain_key_id = keychain_key_id.into();

        if force_file_fallback_enabled() {
            return Self::open_fallback(vault_path).await;
        }

        // 1. Try loading an existing master key from OS Keychain.
        match keychain_backend.read_keychain(&keychain_key_id).await {
            Ok(encoded_key) => {
                let master_key = crypto::hex_decode_32(&encoded_key).with_context(|| {
                    format!(
                        "OS keychain entry `{keychain_key_id}` does not contain a valid 32-byte hex vault master key"
                    )
                })?;
                let inner = EncryptedFileVault::new(vault_path, master_key);
                inner.verify_readable().await?;
                return Ok(Self {
                    inner,
                    backend_kind: VaultBackendKind::OsKeychain,
                });
            }
            Err(read_err) => {
                // If a vault file already exists on disk, check whether it was created in
                // host-key fallback mode before trying to overwrite or mint a new keychain key.
                if vault_path.exists() {
                    let fallback = EncryptedFileVault::new(vault_path.clone(), derive_host_key());
                    if fallback.verify_readable().await.is_ok() {
                        warn!(
                            key_id = %keychain_key_id,
                            error = %read_err,
                            "OS keychain master key unavailable; opened existing vault with host-derived fallback key"
                        );
                        return Ok(Self {
                            inner: fallback,
                            backend_kind: VaultBackendKind::EncryptedFileFallback,
                        });
                    }
                    return Err(anyhow::anyhow!(
                        "existing vault at {} could not be unlocked via OS keychain (`{read_err}`) or host-derived fallback key",
                        vault_path.display()
                    ));
                }

                // Fresh vault: mint a new random 256-bit master key and persist it in OS Keychain.
                let mut master_key = crypto::random_bytes_32();
                let encoded = crypto::hex_encode(&master_key);
                match keychain_backend
                    .write_keychain(&keychain_key_id, &encoded)
                    .await
                {
                    Ok(()) => {
                        let inner = EncryptedFileVault::new(vault_path, master_key);
                        master_key.fill(0);
                        return Ok(Self {
                            inner,
                            backend_kind: VaultBackendKind::OsKeychain,
                        });
                    }
                    Err(write_err) => {
                        master_key.fill(0);
                        warn!(
                            key_id = %keychain_key_id,
                            read_error = %read_err,
                            write_error = %write_err,
                            "OS keychain unavailable; delegating credential vault to encrypted file fallback with host-derived key"
                        );
                    }
                }
            }
        }

        Self::open_fallback(vault_path).await
    }

    async fn open_fallback(vault_path: PathBuf) -> Result<Self> {
        let inner = EncryptedFileVault::new(vault_path, derive_host_key());
        inner.verify_readable().await?;
        Ok(Self {
            inner,
            backend_kind: VaultBackendKind::EncryptedFileFallback,
        })
    }

    /// Returns whether this vault instance is backed by OS Keychain or host-derived file fallback.
    pub fn backend_kind(&self) -> VaultBackendKind {
        self.backend_kind
    }

    /// Returns the encrypted vault file path on disk.
    pub fn vault_path(&self) -> &Path {
        self.inner.path()
    }
}

#[async_trait]
impl CredentialVault for PlatformCredentialVault {
    async fn get_secret(&self, vault_key: &str) -> Result<Option<String>> {
        self.inner.get_secret(vault_key).await
    }

    async fn set_secret(&self, vault_key: &str, secret: &str) -> Result<()> {
        self.inner.set_secret(vault_key, secret).await
    }

    async fn delete_secret(&self, vault_key: &str) -> Result<()> {
        self.inner.delete_secret(vault_key).await
    }

    async fn list_keys(&self) -> Result<Vec<String>> {
        self.inner.list_keys().await
    }
}
