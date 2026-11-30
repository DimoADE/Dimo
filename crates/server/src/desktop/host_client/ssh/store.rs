use std::{collections::HashMap, path::Path};

use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use super::{
    HISTORY_KEY, HISTORY_LIMIT, SshHistoryRecord, SshSavedSettings, profile_name, transport,
    upsert_history,
};
use crate::desktop::error::DesktopError;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SshCacheStore {
    #[serde(default)]
    pub(super) migrated_legacy: bool,
    #[serde(default)]
    pub(super) settings: SshSavedSettings,
    #[serde(default)]
    pub(super) history: Vec<SshHistoryRecord>,
    #[serde(default)]
    pub(super) secrets: HashMap<String, String>,
}

pub(super) async fn load_store_unlocked(
    store_path: &Path,
    pool: Option<&SqlitePool>,
) -> Result<SshCacheStore, DesktopError> {
    let mut store = if tokio::fs::try_exists(store_path).await.unwrap_or(false) {
        match tokio::fs::read(store_path).await {
            Ok(raw) => serde_json::from_slice::<SshCacheStore>(&raw).unwrap_or_default(),
            Err(_) => SshCacheStore::default(),
        }
    } else {
        SshCacheStore::default()
    };

    if !store.migrated_legacy {
        import_legacy_cache(store_path, &mut store, pool).await;
        store.migrated_legacy = true;
        let _ = save_store_unlocked(store_path, &store).await;
    }
    Ok(store)
}

pub(super) async fn save_store_unlocked(
    store_path: &Path,
    store: &SshCacheStore,
) -> Result<(), DesktopError> {
    if let Some(parent) = store_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|error| DesktopError::Internal(error.to_string()))?;
    }
    let body = serde_json::to_vec_pretty(store)
        .map_err(|error| DesktopError::Internal(error.to_string()))?;
    let temp = store_path.with_extension("json.tmp");
    tokio::fs::write(&temp, body)
        .await
        .map_err(|error| DesktopError::Internal(error.to_string()))?;
    restrict_cache_file(&temp);
    tokio::fs::rename(&temp, store_path)
        .await
        .map_err(|error| DesktopError::Internal(error.to_string()))?;
    restrict_cache_file(store_path);
    Ok(())
}

pub(super) fn hydrate_history(store: &SshCacheStore) -> Vec<SshHistoryRecord> {
    store
        .history
        .iter()
        .map(|entry| {
            let mut cloned = entry.clone();
            if cloned.password.is_empty()
                && let Some(secret) =
                    store
                        .secrets
                        .get(&transport::secret_key(&entry.user, &entry.host, entry.port))
            {
                cloned.password = secret.clone();
            }
            cloned
        })
        .collect()
}

async fn import_legacy_cache(
    store_path: &Path,
    store: &mut SshCacheStore,
    pool: Option<&SqlitePool>,
) {
    // 1. Read legacy plugin_kv_storage rows from SQLite (dimo.remote-ssh / vibex.remote-ssh).
    if let Some(pool) = pool {
        for plugin_id in ["vibex.remote-ssh", "dimo.remote-ssh"] {
            let rows: Result<Vec<(String, String)>, _> = sqlx::query_as(
                "SELECT key, value_json FROM plugin_kv_storage WHERE plugin_id = ?",
            )
            .bind(plugin_id)
            .fetch_all(pool)
            .await;
            let Ok(rows) = rows else {
                continue;
            };
            for (key, value_json) in rows {
                if key == HISTORY_KEY {
                    if let Ok(entries) =
                        serde_json::from_str::<Vec<SshHistoryRecord>>(&value_json)
                    {
                        for entry in entries.into_iter().rev() {
                            if !entry.host.trim().is_empty() && !entry.user.trim().is_empty() {
                                let normalized = SshHistoryRecord {
                                    name: profile_name(&entry.name, &entry.user, &entry.host),
                                    host: entry.host.trim().to_string(),
                                    port: if entry.port == 0 { 22 } else { entry.port },
                                    user: entry.user.trim().to_string(),
                                    password: entry.password,
                                    jump: entry.jump.trim().to_string(),
                                    profile_id: entry.profile_id.trim().to_string(),
                                    origin: entry.origin.trim().to_string(),
                                    status: entry.status,
                                    at: entry.at,
                                };
                                store.history =
                                    upsert_history(&store.history, normalized, HISTORY_LIMIT);
                            }
                        }
                    }
                } else if key.starts_with("ssh:")
                    && let Ok(secret) = serde_json::from_str::<String>(&value_json)
                    && !secret.is_empty()
                {
                    store.secrets.insert(key, secret);
                }
            }
        }
    }

    // 2. Read legacy plugin config.json if present in standard plugin directories.
    if store.settings.host.is_empty()
        && let Some(legacy_settings) = read_legacy_config_files(store_path).await
    {
        store.settings = legacy_settings;
    }

    // 3. Fallback: seed last-used settings from the newest migrated history record.
    if store.settings.host.is_empty()
        && let Some(first) = store.history.first()
    {
        store.settings = SshSavedSettings {
            name: first.name.clone(),
            host: first.host.clone(),
            port: if first.port == 0 { 22 } else { first.port },
            user: first.user.clone(),
            jump: first.jump.clone(),
            data_dir: String::new(),
            remember_password: !first.password.is_empty()
                || store
                    .secrets
                    .get(&transport::secret_key(&first.user, &first.host, first.port))
                    .is_some_and(|v| !v.is_empty()),
        };
    }
}

async fn read_legacy_config_files(store_path: &Path) -> Option<SshSavedSettings> {
    let base_dir = store_path.parent()?;
    let candidates = [
        base_dir
            .join("plugins")
            .join("dimo.remote-ssh")
            .join("config.json"),
        base_dir
            .join("plugins")
            .join("installed")
            .join("dimo.remote-ssh")
            .join("config.json"),
        base_dir
            .join("plugins")
            .join("remote-ssh")
            .join("config.json"),
        base_dir
            .join("plugins")
            .join("vibex.remote-ssh")
            .join("config.json"),
    ];
    for path in candidates {
        if let Ok(raw) = tokio::fs::read(&path).await
            && let Ok(parsed) = serde_json::from_slice::<SshSavedSettings>(&raw)
            && (!parsed.host.trim().is_empty() || !parsed.user.trim().is_empty())
        {
            return Some(SshSavedSettings {
                name: parsed.name.trim().to_string(),
                host: parsed.host.trim().to_string(),
                port: if parsed.port == 0 { 22 } else { parsed.port },
                user: parsed.user.trim().to_string(),
                jump: parsed.jump.trim().to_string(),
                data_dir: parsed.data_dir.trim().to_string(),
                remember_password: parsed.remember_password,
            });
        }
    }
    None
}

#[cfg(unix)]
fn restrict_cache_file(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_cache_file(_path: &Path) {}
