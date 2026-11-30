//! Host Credential Vault for Dimo Bot v2 connector accounts and secrets.
//!
//! Secrets are stored exclusively in Host Vault implementations ([`PlatformCredentialVault`],
//! [`EncryptedFileVault`], or [`MemoryVault`] for tests) and never written in plaintext to
//! SQLite, `Bot Home` files, or agent process environments.

mod crypto;
mod encrypted_file;
mod memory;
mod platform;

use anyhow::{Result, bail};
use async_trait::async_trait;
pub use encrypted_file::EncryptedFileVault;
pub use memory::MemoryVault;
pub use platform::{
    PlatformCredentialVault, VaultBackendKind, default_vault_path, derive_host_key,
};

const MAX_VAULT_KEY_BYTES: usize = 256;

/// Asynchronous key-value credential vault contract implemented by Host Vault backends.
#[async_trait]
pub trait CredentialVault: Send + Sync {
    async fn get_secret(&self, vault_key: &str) -> Result<Option<String>>;
    async fn set_secret(&self, vault_key: &str, secret: &str) -> Result<()>;
    async fn delete_secret(&self, vault_key: &str) -> Result<()>;
    async fn list_keys(&self) -> Result<Vec<String>>;
}

/// Validates a `vault_key` across all [`CredentialVault`] implementations.
///
/// Rejects empty keys, leading/trailing whitespace, leading `-` (prevents CLI flag
/// injection on keychain tools), control characters, and keys longer than 256 bytes.
pub fn validate_vault_key(vault_key: &str) -> Result<&str> {
    if vault_key.is_empty() {
        bail!("vault key must not be empty");
    }
    if vault_key.trim() != vault_key {
        bail!("vault key must not contain leading or trailing whitespace");
    }
    if vault_key.len() > MAX_VAULT_KEY_BYTES {
        bail!("vault key exceeds maximum length of {MAX_VAULT_KEY_BYTES} bytes");
    }
    if vault_key.starts_with('-') {
        bail!("vault key must not start with '-'");
    }
    if vault_key.chars().any(char::is_control) {
        bail!("vault key must not contain control characters");
    }
    Ok(vault_key)
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, fs, sync::Arc};

    use agents::secret_resolution::{SecretBackend, SecretError};
    use tokio::sync::Mutex;

    use super::*;

    struct MockKeychainBackend {
        entries: Mutex<HashMap<String, String>>,
        fail_reads: bool,
        fail_writes: bool,
    }

    impl MockKeychainBackend {
        fn working() -> Self {
            Self {
                entries: Mutex::new(HashMap::new()),
                fail_reads: false,
                fail_writes: false,
            }
        }

        fn headless_unavailable() -> Self {
            Self {
                entries: Mutex::new(HashMap::new()),
                fail_reads: true,
                fail_writes: true,
            }
        }
    }

    #[async_trait]
    impl SecretBackend for MockKeychainBackend {
        async fn read_keychain(&self, key_id: &str) -> std::result::Result<String, SecretError> {
            if self.fail_reads {
                return Err(SecretError::KeychainReadFailed {
                    key_id: key_id.to_string(),
                    reason: "headless environment: keychain unavailable".to_string(),
                });
            }
            self.entries
                .lock()
                .await
                .get(key_id)
                .cloned()
                .ok_or_else(|| SecretError::KeychainReadFailed {
                    key_id: key_id.to_string(),
                    reason: "entry not found".to_string(),
                })
        }

        async fn write_keychain(
            &self,
            key_id: &str,
            secret: &str,
        ) -> std::result::Result<(), SecretError> {
            if self.fail_writes {
                return Err(SecretError::KeychainWriteFailed {
                    key_id: key_id.to_string(),
                    reason: "headless environment: keychain unavailable".to_string(),
                });
            }
            self.entries
                .lock()
                .await
                .insert(key_id.to_string(), secret.to_string());
            Ok(())
        }

        fn read_env(&self, name: &str) -> std::result::Result<String, SecretError> {
            Err(SecretError::EnvVarNotSet(name.to_string()))
        }

        async fn read_one_password(
            &self,
            _op_ref: &str,
        ) -> std::result::Result<String, SecretError> {
            Err(SecretError::OnePasswordCliFailed("unsupported".to_string()))
        }
    }

    #[tokio::test]
    async fn memory_vault_supports_crud_and_rejects_invalid_keys() {
        let vault = MemoryVault::new();
        assert_eq!(vault.list_keys().await.unwrap(), Vec::<String>::new());
        assert_eq!(vault.get_secret("github/prod").await.unwrap(), None);

        vault
            .set_secret("github/prod", "ghp_1234567890abcdefghijklmnop")
            .await
            .unwrap();
        vault
            .set_secret("slack/bot", "xoxb-secret-token")
            .await
            .unwrap();

        assert_eq!(
            vault.get_secret("github/prod").await.unwrap().as_deref(),
            Some("ghp_1234567890abcdefghijklmnop")
        );
        assert_eq!(
            vault.list_keys().await.unwrap(),
            vec!["github/prod".to_string(), "slack/bot".to_string()]
        );

        // Overwrite existing key.
        vault
            .set_secret("github/prod", "ghp_rotated")
            .await
            .unwrap();
        assert_eq!(
            vault.get_secret("github/prod").await.unwrap().as_deref(),
            Some("ghp_rotated")
        );

        // Delete existing and nonexistent keys idempotently.
        vault.delete_secret("github/prod").await.unwrap();
        vault.delete_secret("nonexistent").await.unwrap();
        assert_eq!(vault.get_secret("github/prod").await.unwrap(), None);
        assert_eq!(
            vault.list_keys().await.unwrap(),
            vec!["slack/bot".to_string()]
        );

        // Invalid keys must be rejected across all operations.
        let long_key = "a".repeat(MAX_VAULT_KEY_BYTES + 1);
        for invalid in [
            "", "   ", " padded", "-flag", "bad\nkey", "bad\0key", &long_key,
        ] {
            assert!(vault.get_secret(invalid).await.is_err());
            assert!(vault.set_secret(invalid, "secret").await.is_err());
            assert!(vault.delete_secret(invalid).await.is_err());
        }
    }

    #[tokio::test]
    async fn encrypted_file_vault_persists_across_reload_without_plaintext_on_disk() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault_path = dir.path().join("nested/credentials.vault");
        let master_key = [0x42u8; 32];

        let vault = EncryptedFileVault::new(vault_path.clone(), master_key);
        assert_eq!(vault.list_keys().await.unwrap(), Vec::<String>::new());
        assert_eq!(vault.get_secret("missing").await.unwrap(), None);

        let secret_val = "sk-ant-api03-SuperSecretVaultToken987654321";
        vault
            .set_secret("anthropic/main", secret_val)
            .await
            .unwrap();
        vault
            .set_secret("feishu/bot-1", "cli_a1b2c3d4e5f6")
            .await
            .unwrap();

        // Raw file on disk must never contain plaintext secrets or key names.
        let raw_bytes = fs::read(&vault_path).expect("vault file must exist");
        assert!(raw_bytes.starts_with(crypto::VAULT_MAGIC));
        assert!(
            !raw_bytes
                .windows(secret_val.len())
                .any(|w| w == secret_val.as_bytes())
        );
        assert!(!raw_bytes.windows(14).any(|w| w == b"anthropic/main"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&vault_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "vault file must be 0600 on Unix");
        }

        // Reload with a fresh EncryptedFileVault instance and verify persistence.
        let reloaded = EncryptedFileVault::new(vault_path.clone(), master_key);
        assert_eq!(
            reloaded
                .get_secret("anthropic/main")
                .await
                .unwrap()
                .as_deref(),
            Some(secret_val)
        );
        assert_eq!(
            reloaded.list_keys().await.unwrap(),
            vec!["anthropic/main".to_string(), "feishu/bot-1".to_string()]
        );

        reloaded.delete_secret("anthropic/main").await.unwrap();
        let reloaded_again = EncryptedFileVault::new(vault_path, master_key);
        assert_eq!(
            reloaded_again.get_secret("anthropic/main").await.unwrap(),
            None
        );
        assert_eq!(
            reloaded_again.list_keys().await.unwrap(),
            vec!["feishu/bot-1".to_string()]
        );
    }

    #[tokio::test]
    async fn encrypted_file_vault_rejects_wrong_key_and_corrupt_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault_path = dir.path().join("credentials.vault");

        let vault = EncryptedFileVault::from_passphrase(vault_path.clone(), b"correct-passphrase");
        vault.set_secret("k1", "top-secret-value").await.unwrap();

        // Wrong key must fail cleanly on read, list, set, and delete (never overwrite silently).
        let wrong_vault =
            EncryptedFileVault::from_passphrase(vault_path.clone(), b"wrong-passphrase");
        assert!(wrong_vault.get_secret("k1").await.is_err());
        assert!(wrong_vault.list_keys().await.is_err());
        assert!(wrong_vault.set_secret("k2", "v2").await.is_err());
        assert!(wrong_vault.delete_secret("k1").await.is_err());

        // Original vault must still be intact after rejected wrong-key operations.
        assert_eq!(
            vault.get_secret("k1").await.unwrap().as_deref(),
            Some("top-secret-value")
        );

        // Corrupt the ciphertext on disk and verify detection.
        let mut bytes = fs::read(&vault_path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        fs::write(&vault_path, &bytes).unwrap();
        assert!(vault.get_secret("k1").await.is_err());
        assert!(vault.list_keys().await.is_err());

        // Completely invalid file contents must also be rejected.
        fs::write(&vault_path, b"not-a-vault").unwrap();
        assert!(vault.get_secret("k1").await.is_err());
    }

    #[tokio::test]
    async fn platform_vault_uses_os_keychain_when_available_and_persists_across_reload() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault_path = dir.path().join("platform.vault");
        let keychain = Arc::new(MockKeychainBackend::working());

        let vault = PlatformCredentialVault::open_with_keychain_backend(
            vault_path.clone(),
            keychain.clone(),
            "test-vault-master",
        )
        .await
        .expect("open platform vault");
        assert_eq!(vault.backend_kind(), VaultBackendKind::OsKeychain);

        vault
            .set_secret("mcp/github", "github_pat_secret_token_12345")
            .await
            .unwrap();

        // Master key must be persisted in the keychain backend.
        let stored_master = keychain.read_keychain("test-vault-master").await.unwrap();
        assert_eq!(stored_master.len(), 64);

        // Zero plaintext secret on disk.
        let raw = fs::read(&vault_path).unwrap();
        assert!(!raw.windows(10).any(|w| w == b"github_pat"));

        // Reloading reuses the keychain master key and decrypts existing secrets.
        let reloaded = PlatformCredentialVault::open_with_keychain_backend(
            vault_path,
            keychain,
            "test-vault-master",
        )
        .await
        .expect("reload platform vault");
        assert_eq!(reloaded.backend_kind(), VaultBackendKind::OsKeychain);
        assert_eq!(
            reloaded.get_secret("mcp/github").await.unwrap().as_deref(),
            Some("github_pat_secret_token_12345")
        );
    }

    #[tokio::test]
    async fn platform_vault_falls_back_to_host_encrypted_file_when_keychain_unavailable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault_path = dir.path().join("headless.vault");
        let headless_keychain = Arc::new(MockKeychainBackend::headless_unavailable());

        let vault = PlatformCredentialVault::open_with_keychain_backend(
            vault_path.clone(),
            headless_keychain.clone(),
            "test-vault-master",
        )
        .await
        .expect("open headless fallback vault");
        assert_eq!(
            vault.backend_kind(),
            VaultBackendKind::EncryptedFileFallback
        );

        vault
            .set_secret("im/slack", "xoxb-headless-secret-999")
            .await
            .unwrap();

        // Zero plaintext secret on disk even in fallback mode.
        let raw = fs::read(&vault_path).unwrap();
        assert!(!raw.windows(12).any(|w| w == b"xoxb-headless"));

        // Reloading in headless mode opens the existing fallback vault seamlessly.
        let reloaded = PlatformCredentialVault::open_with_keychain_backend(
            vault_path,
            headless_keychain,
            "test-vault-master",
        )
        .await
        .expect("reload headless fallback vault");
        assert_eq!(
            reloaded.backend_kind(),
            VaultBackendKind::EncryptedFileFallback
        );
        assert_eq!(
            reloaded.get_secret("im/slack").await.unwrap().as_deref(),
            Some("xoxb-headless-secret-999")
        );
        assert_eq!(
            reloaded.list_keys().await.unwrap(),
            vec!["im/slack".to_string()]
        );
    }

    #[tokio::test]
    async fn platform_vault_refuses_to_overwrite_unreadable_existing_vault() {
        let dir = tempfile::tempdir().expect("tempdir");
        let vault_path = dir.path().join("locked.vault");

        // Create a vault encrypted with a different keychain master key.
        let keychain_a = Arc::new(MockKeychainBackend::working());
        let vault_a = PlatformCredentialVault::open_with_keychain_backend(
            vault_path.clone(),
            keychain_a,
            "test-vault-master",
        )
        .await
        .unwrap();
        vault_a.set_secret("k", "important-secret").await.unwrap();

        // Now try opening the same file with a keychain that lost the entry (or is unavailable).
        let keychain_b = Arc::new(MockKeychainBackend::headless_unavailable());
        let open_err = PlatformCredentialVault::open_with_keychain_backend(
            vault_path,
            keychain_b,
            "test-vault-master",
        )
        .await
        .expect_err("must fail instead of overwriting unreadable existing vault");
        assert!(open_err.to_string().contains("could not be unlocked"));
    }
}
