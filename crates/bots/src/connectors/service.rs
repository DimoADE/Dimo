//! Concrete SQLite + Host Vault implementation of [`BotConnectorService`] (ADR-0095).

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use api_types::bot_v2::{
    BotConnectorBindingRecord, BotHostEvent, ConnectorAccountRecord, ConnectorBindingKind,
    ConnectorOwnerKind,
};
use async_trait::async_trait;
use db::models::bot_v2::{
    BotConnectorBindingDb, BotDb, ConnectorAccountDb, GroupSpaceV2Db, UpsertBotConnectorBindingRow,
    UpsertConnectorAccountRow,
};
use serde_json::{Value, json};
use services::vault::{CredentialVault, validate_vault_key};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use uuid::Uuid;

use super::{
    AcceptConnectorOfferInput, AuthorizedToolCallCheck, BotConnectorService,
    SaveConnectorAccountInput, UpsertConnectorBindingInput,
    sync::{read_connectors_file, validate_json_value_secret_free, write_connectors_file_atomic},
};
use crate::{
    error::{BotError, BotResult},
    home::CONNECTORS_FILE,
};

/// Default [`BotConnectorService`] backed by SQLite, Host [`CredentialVault`],
/// secret-free `connectors.json` bidirectional sync, and optional [`BotHostEvent`] broadcasting.
#[derive(Clone)]
pub struct DefaultBotConnectorService {
    pool: SqlitePool,
    vault: Arc<dyn CredentialVault>,
    event_tx: Option<broadcast::Sender<BotHostEvent>>,
}

impl DefaultBotConnectorService {
    /// Creates a new connector service backed by `pool` and `vault`.
    pub fn new(pool: SqlitePool, vault: Arc<dyn CredentialVault>) -> Self {
        Self {
            pool,
            vault,
            event_tx: None,
        }
    }

    /// Creates a new connector service that also broadcasts [`BotHostEvent`] notifications.
    pub fn with_event_sender(
        pool: SqlitePool,
        vault: Arc<dyn CredentialVault>,
        event_tx: broadcast::Sender<BotHostEvent>,
    ) -> Self {
        Self {
            pool,
            vault,
            event_tx: Some(event_tx),
        }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub fn vault(&self) -> &Arc<dyn CredentialVault> {
        &self.vault
    }

    /// Fetches secret-free account metadata by `account_id`.
    pub async fn get_account(&self, account_id: &str) -> BotResult<Option<ConnectorAccountRecord>> {
        ConnectorAccountDb::get_by_id(&self.pool, account_id)
            .await
            .map_err(BotError::from)
    }

    /// Returns all enabled MCP server bindings visible to `bot_id` (applying Worker
    /// inheritance and explicit grant filtering when `is_worker == true`).
    pub async fn list_authorized_mcp_bindings(
        &self,
        bot_id: &str,
        is_worker: bool,
        worker_connector_grants: &[String],
    ) -> BotResult<Vec<BotConnectorBindingRecord>> {
        let bindings =
            BotConnectorBindingDb::list_by_owner(&self.pool, ConnectorOwnerKind::Bot, bot_id)
                .await?;
        Ok(bindings
            .into_iter()
            .filter(|binding| {
                binding.owner_kind == ConnectorOwnerKind::Bot
                    && binding.owner_id == bot_id
                    && binding.connector_kind == ConnectorBindingKind::McpServer
                    && binding.enabled
                    && (!is_worker
                        || (binding.inheritable_by_workers
                            && worker_connector_grants
                                .iter()
                                .any(|grant| grant == &binding.binding_id)))
            })
            .collect())
    }

    /// Checks whether `tool_name` is permitted by `binding.allowed_tools`.
    ///
    /// - Non-empty `allowed_tools`: allows exact matches or wildcard `"*"`.
    /// - Empty `allowed_tools`: allows all tools of that explicitly bound connector unless
    ///   `config_json.allowAllTools` is explicitly set to `false`.
    pub fn is_tool_allowed(binding: &BotConnectorBindingRecord, tool_name: &str) -> bool {
        let trimmed = tool_name.trim();
        if trimmed.is_empty() {
            return false;
        }
        if binding.allowed_tools.is_empty() {
            return binding
                .config_json
                .get("allowAllTools")
                .and_then(Value::as_bool)
                .unwrap_or(true);
        }
        binding
            .allowed_tools
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .any(|allowed| allowed == "*" || allowed == trimmed)
    }

    fn emit_bindings_changed(&self, owner_kind: ConnectorOwnerKind, owner_id: &str) {
        if let Some(tx) = &self.event_tx {
            let _ = tx.send(BotHostEvent::BotConnectorBindingsChanged {
                owner_kind,
                owner_id: owner_id.to_string(),
            });
        }
    }

    async fn resolve_owner_home_path(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> BotResult<Option<PathBuf>> {
        match owner_kind {
            ConnectorOwnerKind::Bot => Ok(BotDb::get_by_id(&self.pool, owner_id)
                .await?
                .map(|bot| PathBuf::from(bot.home_path))),
            ConnectorOwnerKind::Group => Ok(GroupSpaceV2Db::get_by_id(&self.pool, owner_id)
                .await?
                .map(|group| PathBuf::from(group.home_path))),
        }
    }

    async fn sync_db_to_connectors_file_if_present(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> BotResult<()> {
        let Some(home_path) = self.resolve_owner_home_path(owner_kind, owner_id).await? else {
            tracing::debug!(
                owner_kind = owner_kind.as_str(),
                owner_id,
                "skipping connectors.json sync because owner has no registered home_path"
            );
            return Ok(());
        };
        let bindings =
            BotConnectorBindingDb::list_by_owner(&self.pool, owner_kind, owner_id).await?;
        let connectors_path = home_path.join(CONNECTORS_FILE);
        write_connectors_file_atomic(&connectors_path, &bindings)?;
        Ok(())
    }
}

#[async_trait]
impl BotConnectorService for DefaultBotConnectorService {
    async fn list_accounts(
        &self,
        provider: Option<&str>,
    ) -> BotResult<Vec<ConnectorAccountRecord>> {
        ConnectorAccountDb::list(&self.pool, provider)
            .await
            .map_err(BotError::from)
    }

    async fn save_account(
        &self,
        input: SaveConnectorAccountInput,
    ) -> BotResult<ConnectorAccountRecord> {
        let provider = input.provider.trim();
        if provider.is_empty() {
            return Err(BotError::InvalidInput(
                "connector account provider must not be empty".to_string(),
            ));
        }
        let label = input.label.trim();
        if label.is_empty() {
            return Err(BotError::InvalidInput(
                "connector account label must not be empty".to_string(),
            ));
        }

        let account_id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let existing = ConnectorAccountDb::get_by_id(&self.pool, &account_id).await?;
        let vault_key = match existing {
            Some(record) => record.vault_key,
            None => build_vault_key(provider, &account_id)?,
        };
        validate_vault_key(&vault_key).map_err(|err| BotError::InvalidInput(err.to_string()))?;

        // Store secret_payload strictly in Host Vault; never persist it into SQLite.
        if let Some(secret_payload) = input.secret_payload {
            let serialized_secret = match secret_payload {
                Value::String(raw) => raw,
                other => serde_json::to_string(&other)?,
            };
            self.vault
                .set_secret(&vault_key, &serialized_secret)
                .await
                .map_err(BotError::Internal)?;
        }

        let saved = ConnectorAccountDb::upsert(
            &self.pool,
            UpsertConnectorAccountRow {
                id: account_id,
                provider: provider.to_string(),
                label: label.to_string(),
                vault_key,
                auth_kind: input.auth_kind,
                status: input.status,
            },
        )
        .await?;

        Ok(saved)
    }

    async fn list_bindings(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> BotResult<Vec<BotConnectorBindingRecord>> {
        BotConnectorBindingDb::list_by_owner(&self.pool, owner_kind, owner_id)
            .await
            .map_err(BotError::from)
    }

    async fn upsert_binding(
        &self,
        input: UpsertConnectorBindingInput,
    ) -> BotResult<BotConnectorBindingRecord> {
        let owner_id = input.owner_id.trim();
        if owner_id.is_empty() {
            return Err(BotError::InvalidInput(
                "connector binding owner_id must not be empty".to_string(),
            ));
        }
        let binding_id = input.binding_id.trim();
        if binding_id.is_empty() {
            return Err(BotError::InvalidInput(
                "connector binding_id must not be empty".to_string(),
            ));
        }

        let config_json = if input.config_json.is_null() {
            json!({})
        } else {
            input.config_json
        };
        validate_json_value_secret_free(
            &format!(
                "binding:{}:{}:{binding_id}",
                input.owner_kind.as_str(),
                owner_id
            ),
            &config_json,
        )?;

        let account_id = input
            .account_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(ToOwned::to_owned);
        if let Some(ref aid) = account_id
            && ConnectorAccountDb::get_by_id(&self.pool, aid)
                .await?
                .is_none()
        {
            return Err(BotError::NotFound(format!("connector_account `{aid}`")));
        }

        let existing = BotConnectorBindingDb::get_by_owner_and_binding_id(
            &self.pool,
            input.owner_kind,
            owner_id,
            binding_id,
        )
        .await?;
        let row_id = existing
            .map(|record| record.id)
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let saved = BotConnectorBindingDb::upsert(
            &self.pool,
            UpsertBotConnectorBindingRow {
                id: row_id,
                owner_kind: input.owner_kind,
                owner_id: owner_id.to_string(),
                binding_id: binding_id.to_string(),
                connector_kind: input.connector_kind,
                account_id,
                config_json,
                allowed_tools: input.allowed_tools,
                inheritable_by_workers: input.inheritable_by_workers,
                who_can_ask: input.who_can_ask,
                enabled: input.enabled,
            },
        )
        .await?;

        self.sync_db_to_connectors_file_if_present(input.owner_kind, owner_id)
            .await?;
        self.emit_bindings_changed(input.owner_kind, owner_id);

        Ok(saved)
    }

    async fn delete_binding(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
        binding_id: &str,
    ) -> BotResult<bool> {
        let deleted = BotConnectorBindingDb::delete_by_owner_and_binding_id(
            &self.pool, owner_kind, owner_id, binding_id,
        )
        .await?;
        if deleted {
            self.sync_db_to_connectors_file_if_present(owner_kind, owner_id)
                .await?;
            self.emit_bindings_changed(owner_kind, owner_id);
        }
        Ok(deleted)
    }

    async fn accept_offer(
        &self,
        input: AcceptConnectorOfferInput,
    ) -> BotResult<BotConnectorBindingRecord> {
        let bot_id = input.bot_id.trim();
        if bot_id.is_empty() {
            return Err(BotError::InvalidInput(
                "accept_offer bot_id must not be empty".to_string(),
            ));
        }
        let offer_id = input.offer_id.trim();
        if offer_id.is_empty() {
            return Err(BotError::InvalidInput(
                "accept_offer offer_id must not be empty".to_string(),
            ));
        }
        let binding_id = input.binding_id.trim();
        if binding_id.is_empty() {
            return Err(BotError::InvalidInput(
                "accept_offer binding_id must not be empty".to_string(),
            ));
        }

        let existing = BotConnectorBindingDb::get_by_owner_and_binding_id(
            &self.pool,
            ConnectorOwnerKind::Bot,
            bot_id,
            binding_id,
        )
        .await?;

        let (mut config_json, existing_who_can_ask) = match existing {
            Some(record) => (record.config_json, record.who_can_ask),
            None => (json!({}), None),
        };
        if let Some(obj) = config_json.as_object_mut() {
            obj.insert(
                "acceptedOfferId".to_string(),
                Value::String(offer_id.to_string()),
            );
        } else {
            config_json = json!({ "acceptedOfferId": offer_id });
        }

        self.upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: bot_id.to_string(),
            binding_id: binding_id.to_string(),
            connector_kind: input.connector_kind,
            account_id: input.account_id,
            config_json,
            allowed_tools: input.allowed_tools,
            inheritable_by_workers: input.inheritable_by_workers,
            who_can_ask: existing_who_can_ask,
            enabled: true,
        })
        .await
    }

    async fn sync_connectors_file_to_db(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> BotResult<Vec<BotConnectorBindingRecord>> {
        let home_path = self
            .resolve_owner_home_path(owner_kind, owner_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("{}:`{owner_id}`", owner_kind.as_str())))?;

        let connectors_path = home_path.join(CONNECTORS_FILE);
        let Some(doc) = read_connectors_file(&connectors_path)? else {
            return BotConnectorBindingDb::list_by_owner(&self.pool, owner_kind, owner_id)
                .await
                .map_err(BotError::from);
        };

        // Pre-validate referenced connector_accounts before mutating SQLite.
        for binding in &doc.bindings {
            if let Some(ref aid) = binding.account_id {
                let trimmed = aid.trim();
                if !trimmed.is_empty()
                    && ConnectorAccountDb::get_by_id(&self.pool, trimmed)
                        .await?
                        .is_none()
                {
                    return Err(BotError::NotFound(format!("connector_account `{trimmed}`")));
                }
            }
        }

        let existing_rows =
            BotConnectorBindingDb::list_by_owner(&self.pool, owner_kind, owner_id).await?;
        let existing_ids: HashMap<String, String> = existing_rows
            .iter()
            .map(|row| (row.binding_id.clone(), row.id.clone()))
            .collect();

        let mut file_binding_ids = HashSet::with_capacity(doc.bindings.len());
        for entry in doc.bindings {
            let binding_id = entry.binding_id.trim().to_string();
            file_binding_ids.insert(binding_id.clone());
            let row_id = existing_ids
                .get(&binding_id)
                .cloned()
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let account_id = entry
                .account_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(ToOwned::to_owned);
            let config_json = if entry.config.is_null() {
                json!({})
            } else {
                entry.config
            };

            BotConnectorBindingDb::upsert(
                &self.pool,
                UpsertBotConnectorBindingRow {
                    id: row_id,
                    owner_kind,
                    owner_id: owner_id.to_string(),
                    binding_id,
                    connector_kind: entry.connector_kind,
                    account_id,
                    config_json,
                    allowed_tools: entry.allowed_tools,
                    inheritable_by_workers: entry.inheritable_by_workers,
                    who_can_ask: entry.who_can_ask,
                    enabled: entry.enabled,
                },
            )
            .await?;
        }

        // Remove stale bindings that were removed from connectors.json.
        for existing in existing_rows {
            if !file_binding_ids.contains(&existing.binding_id) {
                BotConnectorBindingDb::delete_by_owner_and_binding_id(
                    &self.pool,
                    owner_kind,
                    owner_id,
                    &existing.binding_id,
                )
                .await?;
            }
        }

        self.emit_bindings_changed(owner_kind, owner_id);
        BotConnectorBindingDb::list_by_owner(&self.pool, owner_kind, owner_id)
            .await
            .map_err(BotError::from)
    }

    async fn authorize_tool_call(
        &self,
        check: AuthorizedToolCallCheck,
    ) -> BotResult<BotConnectorBindingRecord> {
        let unauthorized = || BotError::UnauthorizedConnector {
            bot_id: check.bot_id.clone(),
            tool_name: check.tool_name.clone(),
        };

        if check.bot_id.trim().is_empty()
            || check.binding_id.trim().is_empty()
            || check.tool_name.trim().is_empty()
        {
            return Err(unauthorized());
        }

        let Some(binding) = BotConnectorBindingDb::get_by_owner_and_binding_id(
            &self.pool,
            ConnectorOwnerKind::Bot,
            &check.bot_id,
            &check.binding_id,
        )
        .await?
        else {
            return Err(unauthorized());
        };

        if binding.owner_kind != ConnectorOwnerKind::Bot
            || binding.owner_id != check.bot_id
            || binding.connector_kind != ConnectorBindingKind::McpServer
            || !binding.enabled
        {
            return Err(unauthorized());
        }

        if !Self::is_tool_allowed(&binding, &check.tool_name) {
            return Err(unauthorized());
        }

        if check.is_worker {
            let explicitly_granted = check
                .worker_connector_grants
                .iter()
                .any(|grant| grant == &binding.binding_id);
            if !binding.inheritable_by_workers || !explicitly_granted {
                return Err(unauthorized());
            }
        }

        Ok(binding)
    }
}

fn build_vault_key(provider: &str, account_id: &str) -> BotResult<String> {
    let sanitized_provider: String = provider
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let key = format!("dimo:connector:{sanitized_provider}:{account_id}");
    validate_vault_key(&key).map_err(|err| BotError::InvalidInput(err.to_string()))?;
    Ok(key)
}
