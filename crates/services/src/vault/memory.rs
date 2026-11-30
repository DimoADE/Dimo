//! In-memory [`CredentialVault`] implementation for deterministic unit and integration tests.

use std::{collections::BTreeMap, fmt, sync::Arc};

use anyhow::Result;
use async_trait::async_trait;
use tokio::sync::RwLock;

use super::{CredentialVault, validate_vault_key};

/// Thread-safe in-memory credential vault backed by a `RwLock<BTreeMap<String, String>>`.
#[derive(Clone, Default)]
pub struct MemoryVault {
    entries: Arc<RwLock<BTreeMap<String, String>>>,
}

impl fmt::Debug for MemoryVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryVault").finish_non_exhaustive()
    }
}

impl MemoryVault {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_entries(entries: BTreeMap<String, String>) -> Result<Self> {
        for key in entries.keys() {
            validate_vault_key(key)?;
        }
        Ok(Self {
            entries: Arc::new(RwLock::new(entries)),
        })
    }
}

#[async_trait]
impl CredentialVault for MemoryVault {
    async fn get_secret(&self, vault_key: &str) -> Result<Option<String>> {
        let key = validate_vault_key(vault_key)?;
        let guard = self.entries.read().await;
        Ok(guard.get(key).cloned())
    }

    async fn set_secret(&self, vault_key: &str, secret: &str) -> Result<()> {
        let key = validate_vault_key(vault_key)?;
        let mut guard = self.entries.write().await;
        guard.insert(key.to_string(), secret.to_string());
        Ok(())
    }

    async fn delete_secret(&self, vault_key: &str) -> Result<()> {
        let key = validate_vault_key(vault_key)?;
        let mut guard = self.entries.write().await;
        guard.remove(key);
        Ok(())
    }

    async fn list_keys(&self) -> Result<Vec<String>> {
        let guard = self.entries.read().await;
        Ok(guard.keys().cloned().collect())
    }
}
