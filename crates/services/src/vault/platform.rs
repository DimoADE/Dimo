//! Platform-aware [`CredentialVault`] combining OS Keychain master-key custody with an
//! authenticated encrypted file store and a persistent machine-local fallback keyfile
//! for headless hosts.

use std::{
    fmt,
    fs::{self, OpenOptions},
    io::Write,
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
    /// requested; secrets remain authenticated-encrypted on disk using a persistent
    /// machine-local keyfile beside the vault.
    EncryptedFileFallback,
}

/// Default on-disk location of Dimo's encrypted credential vault.
pub fn default_vault_path() -> PathBuf {
    utils::assets::asset_dir()
        .join("vault")
        .join("credentials.vault")
}

/// Derives a deterministic 256-bit host-scoped key from stable machine identity
/// (never volatile session env vars like `USER` or `HOSTNAME`).
///
/// Used as a compatibility unlock fallback for vaults created prior to persistent
/// fallback keyfiles; new headless fallback vaults use [`PlatformCredentialVault::load_or_create_fallback_key`].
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

fn read_fallback_keyfile(key_path: &Path) -> Result<Option<[u8; 32]>> {
    if !key_path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(key_path).with_context(|| {
        format!(
            "failed to read vault fallback keyfile {}",
            key_path.display()
        )
    })?;
    let key = crypto::hex_decode_32(raw.trim()).with_context(|| {
        format!(
            "vault fallback keyfile {} does not contain a valid 32-byte hex key",
            key_path.display()
        )
    })?;
    Ok(Some(key))
}

fn write_fallback_keyfile_exclusive(key_path: &Path, key: &[u8; 32]) -> Result<bool> {
    if let Some(parent) = key_path.parent() {
        fs::create_dir_all(parent).with_context(|| {
            format!("failed to create vault key directory {}", parent.display())
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    match options.open(key_path) {
        Ok(mut file) => {
            let encoded = crypto::hex_encode(key);
            file.write_all(encoded.as_bytes()).with_context(|| {
                format!(
                    "failed to write vault fallback keyfile {}",
                    key_path.display()
                )
            })?;
            file.sync_all().with_context(|| {
                format!(
                    "failed to sync vault fallback keyfile {}",
                    key_path.display()
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(key_path, fs::Permissions::from_mode(0o600));
            }
            Ok(true)
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err).with_context(|| {
            format!(
                "failed to create vault fallback keyfile {}",
                key_path.display()
            )
        }),
    }
}

/// Production [`CredentialVault`] that protects vault entries with an OS Keychain-custodied
/// 256-bit master key when available, or cleanly delegates to [`EncryptedFileVault`] with a
/// persistent machine-local keyfile when running headless or without OS Keychain support.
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
    /// Returns the sibling machine-local fallback keyfile path for `vault_path`.
    pub fn fallback_key_path(vault_path: &Path) -> PathBuf {
        let file_name = vault_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("credentials.vault");
        let key_file_name = format!(".{file_name}.key");
        match vault_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join(key_file_name),
            _ => PathBuf::from(key_file_name),
        }
    }

    /// Loads an existing 256-bit fallback keyfile beside `vault_path`, or atomically
    /// creates one with `0600` permissions on Unix.
    pub fn load_or_create_fallback_key(vault_path: &Path) -> Result<[u8; 32]> {
        let key_path = Self::fallback_key_path(vault_path);
        if let Some(existing) = read_fallback_keyfile(&key_path)? {
            return Ok(existing);
        }

        let mut fresh_key = crypto::random_bytes_32();
        let created = write_fallback_keyfile_exclusive(&key_path, &fresh_key)?;
        if created {
            return Ok(fresh_key);
        }
        fresh_key.fill(0);

        read_fallback_keyfile(&key_path)?.ok_or_else(|| {
            anyhow::anyhow!(
                "vault fallback keyfile {} disappeared during concurrent creation",
                key_path.display()
            )
        })
    }

    /// Synchronously opens the encrypted file fallback vault at `vault_path` using the
    /// persistent sibling fallback keyfile (never splitting onto a different vault path).
    pub fn open_fallback_sync(vault_path: PathBuf) -> Result<Self> {
        let key_path = Self::fallback_key_path(&vault_path);
        let key = if vault_path.exists() {
            if let Some(file_key) = read_fallback_keyfile(&key_path)? {
                file_key
            } else {
                derive_host_key()
            }
        } else {
            Self::load_or_create_fallback_key(&vault_path)?
        };
        Ok(Self {
            inner: EncryptedFileVault::new(vault_path, key),
            backend_kind: VaultBackendKind::EncryptedFileFallback,
        })
    }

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
                // fallback mode (persistent keyfile or legacy host key) before trying to
                // mint a new keychain key or overwrite anything.
                if vault_path.exists() {
                    if let Some(unlocked) = Self::try_unlock_existing_fallback(&vault_path).await {
                        warn!(
                            key_id = %keychain_key_id,
                            error = %read_err,
                            "OS keychain master key unavailable; opened existing vault with local fallback key"
                        );
                        return Ok(unlocked);
                    }
                    return Err(anyhow::anyhow!(
                        "existing vault at {} could not be unlocked via OS keychain (`{read_err}`), local fallback keyfile, or host-derived fallback key",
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
                            "OS keychain unavailable; delegating credential vault to encrypted file fallback with persistent local keyfile"
                        );
                    }
                }
            }
        }

        Self::open_fallback(vault_path).await
    }

    async fn try_unlock_existing_fallback(vault_path: &Path) -> Option<Self> {
        let key_path = Self::fallback_key_path(vault_path);
        if let Ok(Some(file_key)) = read_fallback_keyfile(&key_path) {
            let candidate = EncryptedFileVault::new(vault_path.to_path_buf(), file_key);
            if candidate.verify_readable().await.is_ok() {
                return Some(Self {
                    inner: candidate,
                    backend_kind: VaultBackendKind::EncryptedFileFallback,
                });
            }
        }

        let legacy_candidate = EncryptedFileVault::new(vault_path.to_path_buf(), derive_host_key());
        if legacy_candidate.verify_readable().await.is_ok() {
            return Some(Self {
                inner: legacy_candidate,
                backend_kind: VaultBackendKind::EncryptedFileFallback,
            });
        }

        None
    }

    async fn open_fallback(vault_path: PathBuf) -> Result<Self> {
        if vault_path.exists() {
            if let Some(unlocked) = Self::try_unlock_existing_fallback(&vault_path).await {
                return Ok(unlocked);
            }
            return Err(anyhow::anyhow!(
                "existing vault at {} could not be unlocked with local fallback keyfile or legacy host key",
                vault_path.display()
            ));
        }

        let key = Self::load_or_create_fallback_key(&vault_path)?;
        let inner = EncryptedFileVault::new(vault_path, key);
        inner.verify_readable().await?;
        Ok(Self {
            inner,
            backend_kind: VaultBackendKind::EncryptedFileFallback,
        })
    }

    /// Returns whether this vault instance is backed by OS Keychain or local keyfile fallback.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fallback_keyfile_persists_beside_vault_and_survives_reopen() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault_path = dir.path().join("credentials.vault");
        let key_path = PlatformCredentialVault::fallback_key_path(&vault_path);

        let vault = PlatformCredentialVault::open_fallback(vault_path.clone())
            .await
            .expect("open fresh fallback vault");
        assert_eq!(
            vault.backend_kind(),
            VaultBackendKind::EncryptedFileFallback
        );
        assert!(
            key_path.exists(),
            "fallback keyfile must be persisted beside vault"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        vault
            .set_secret(
                "dimo:connector:github:acc1",
                "ghp_persistent_keyfile_secret",
            )
            .await
            .expect("store secret");

        let reopened = PlatformCredentialVault::open_fallback(vault_path.clone())
            .await
            .expect("reopen fallback vault");
        assert_eq!(
            reopened
                .get_secret("dimo:connector:github:acc1")
                .await
                .unwrap()
                .as_deref(),
            Some("ghp_persistent_keyfile_secret")
        );

        let sync_reopened =
            PlatformCredentialVault::open_fallback_sync(vault_path).expect("open_fallback_sync");
        assert_eq!(
            sync_reopened
                .get_secret("dimo:connector:github:acc1")
                .await
                .unwrap()
                .as_deref(),
            Some("ghp_persistent_keyfile_secret")
        );
    }

    #[test]
    fn derive_host_key_is_deterministic_without_volatile_env_dependency() {
        let k1 = derive_host_key();
        let k2 = derive_host_key();
        assert_eq!(k1, k2);
        assert_ne!(k1, [0u8; 32]);
    }
}
