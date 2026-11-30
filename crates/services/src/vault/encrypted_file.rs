//! Authenticated encrypted file-backed [`CredentialVault`].
//!
//! Enforces `0o600` file permissions (`0o700` parent directory) on Unix and performs
//! atomic temp-file + fsync + rename writes so partial writes can never corrupt the vault.

use std::{
    collections::BTreeMap,
    fmt, fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use async_trait::async_trait;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{CredentialVault, crypto, validate_vault_key};

const PASSPHRASE_SALT: &[u8] = b"dimo-encrypted-file-vault-passphrase-v1";
const PASSPHRASE_INFO: &[u8] = b"dimo-vault-master-key";

/// File-backed credential vault using Encrypt-then-MAC (`ChaCha20 + HMAC-SHA256`) with
/// per-write random 256-bit salts and atomic filesystem replacement.
pub struct EncryptedFileVault {
    path: PathBuf,
    master_key: [u8; 32],
    io_lock: Mutex<()>,
}

impl fmt::Debug for EncryptedFileVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptedFileVault")
            .field("path", &self.path)
            .field("master_key", &"[REDACTED]")
            .finish()
    }
}

impl Drop for EncryptedFileVault {
    fn drop(&mut self) {
        self.master_key.fill(0);
    }
}

impl EncryptedFileVault {
    /// Creates an [`EncryptedFileVault`] bound to `path` using a 32-byte `master_key`.
    pub fn new(path: PathBuf, master_key: [u8; 32]) -> Self {
        Self {
            path,
            master_key,
            io_lock: Mutex::new(()),
        }
    }

    /// Creates an [`EncryptedFileVault`] whose 32-byte master key is derived from `passphrase`
    /// via HKDF-SHA256.
    pub fn from_passphrase(path: PathBuf, passphrase: &[u8]) -> Self {
        let mut master_key = [0u8; 32];
        crypto::hkdf_sha256(
            PASSPHRASE_SALT,
            passphrase,
            PASSPHRASE_INFO,
            &mut master_key,
        );
        Self::new(path, master_key)
    }

    /// Returns the filesystem path of the encrypted vault file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Verifies that if the vault file already exists on disk, it can be authenticated and
    /// decoded with this instance's master key.
    pub(crate) async fn verify_readable(&self) -> Result<()> {
        let _guard = self.io_lock.lock().await;
        let _ = self.load_map_locked()?;
        Ok(())
    }

    fn load_map_locked(&self) -> Result<BTreeMap<String, String>> {
        if !self.path.exists() {
            return Ok(BTreeMap::new());
        }
        let sealed = fs::read(&self.path).with_context(|| {
            format!("failed to read encrypted vault at {}", self.path.display())
        })?;
        let plaintext = crypto::open(&self.master_key, &sealed)
            .with_context(|| format!("failed to decrypt vault at {}", self.path.display()))?;
        let entries: BTreeMap<String, String> =
            serde_json::from_slice(&plaintext).with_context(|| {
                format!("vault payload at {} is not valid JSON", self.path.display())
            })?;
        Ok(entries)
    }

    fn save_map_locked(&self, entries: &BTreeMap<String, String>) -> Result<()> {
        let plaintext =
            serde_json::to_vec(entries).context("failed to serialize vault secret map")?;
        let sealed = crypto::seal(&self.master_key, &plaintext);
        atomic_write_private_file(&self.path, &sealed)
    }
}

#[async_trait]
impl CredentialVault for EncryptedFileVault {
    async fn get_secret(&self, vault_key: &str) -> Result<Option<String>> {
        let key = validate_vault_key(vault_key)?;
        let _guard = self.io_lock.lock().await;
        let entries = self.load_map_locked()?;
        Ok(entries.get(key).cloned())
    }

    async fn set_secret(&self, vault_key: &str, secret: &str) -> Result<()> {
        let key = validate_vault_key(vault_key)?;
        let _guard = self.io_lock.lock().await;
        let mut entries = self.load_map_locked()?;
        entries.insert(key.to_string(), secret.to_string());
        self.save_map_locked(&entries)
    }

    async fn delete_secret(&self, vault_key: &str) -> Result<()> {
        let key = validate_vault_key(vault_key)?;
        let _guard = self.io_lock.lock().await;
        if !self.path.exists() {
            return Ok(());
        }
        let mut entries = self.load_map_locked()?;
        if entries.remove(key).is_some() {
            self.save_map_locked(&entries)?;
        }
        Ok(())
    }

    async fn list_keys(&self) -> Result<Vec<String>> {
        let _guard = self.io_lock.lock().await;
        let entries = self.load_map_locked()?;
        Ok(entries.keys().cloned().collect())
    }
}

fn atomic_write_private_file(target: &Path, contents: &[u8]) -> Result<()> {
    let parent = target
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ensure_private_dir(parent)?;

    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("vault");
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", Uuid::new_v4()));

    let write_result = (|| -> Result<()> {
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let mut file = options
            .open(&tmp_path)
            .with_context(|| format!("failed to create temp vault file {}", tmp_path.display()))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .with_context(|| {
                    format!(
                        "failed to enforce 0600 permissions on {}",
                        tmp_path.display()
                    )
                })?;
        }

        file.write_all(contents)
            .with_context(|| format!("failed to write temp vault file {}", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("failed to fsync temp vault file {}", tmp_path.display()))?;
        drop(file);

        fs::rename(&tmp_path, target).with_context(|| {
            format!(
                "failed to atomically replace vault file {} with {}",
                target.display(),
                tmp_path.display()
            )
        })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(target, fs::Permissions::from_mode(0o600)).with_context(|| {
                format!("failed to verify 0600 permissions on {}", target.display())
            })?;
        }

        Ok(())
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    write_result
}

fn ensure_private_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)
        .with_context(|| format!("failed to create vault directory {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("failed to enforce 0700 permissions on {}", dir.display()))?;
    }
    Ok(())
}
