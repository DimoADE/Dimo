//! Concrete SQLite + Host Vault implementation of [`BotConnectorService`] (ADR-0095).

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use api_types::bot_v2::{
    BotConnectorBindingRecord, BotHostEvent, BotStatus, ConnectorAccountRecord,
    ConnectorBindingKind, ConnectorOwnerKind,
};
use async_trait::async_trait;
use db::models::bot_v2::{
    BotConnectorBindingDb, BotDb, ConnectorAccountDb, GroupMembershipV2Db, GroupSpaceV2Db,
    UpsertBotConnectorBindingRow, UpsertConnectorAccountRow,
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
    read_pool: SqlitePool,
    vault: Arc<dyn CredentialVault>,
    event_tx: Option<broadcast::Sender<BotHostEvent>>,
}

impl DefaultBotConnectorService {
    /// Creates a new connector service backed by `pool` and `vault`.
    pub fn new(pool: SqlitePool, vault: Arc<dyn CredentialVault>) -> Self {
        Self {
            read_pool: pool.clone(),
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
            read_pool: pool.clone(),
            pool,
            vault,
            event_tx: Some(event_tx),
        }
    }

    /// Routes read-only queries (`get_account`, `list_accounts`, `list_bindings`) onto `read_pool`.
    pub fn with_read_pool(mut self, read_pool: SqlitePool) -> Self {
        self.read_pool = read_pool;
        self
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    pub fn read_pool(&self) -> &SqlitePool {
        &self.read_pool
    }

    pub fn vault(&self) -> &Arc<dyn CredentialVault> {
        &self.vault
    }

    /// Fetches secret-free account metadata by `account_id`.
    pub async fn get_account(&self, account_id: &str) -> BotResult<Option<ConnectorAccountRecord>> {
        ConnectorAccountDb::get_by_id(&self.read_pool, account_id)
            .await
            .map_err(BotError::from)
    }

    async fn active_group_ids_for_bot(&self, bot_id: &str) -> BotResult<Vec<String>> {
        let memberships = GroupMembershipV2Db::list_by_bot(&self.read_pool, bot_id).await?;
        let mut seen = HashSet::with_capacity(memberships.len());
        let mut active_groups = Vec::new();
        for membership in memberships {
            if !seen.insert(membership.group_id.clone()) {
                continue;
            }
            if let Some(group) =
                GroupSpaceV2Db::get_by_id(&self.read_pool, &membership.group_id).await?
                && group.status == BotStatus::Active
            {
                active_groups.push(group.id);
            }
        }
        Ok(active_groups)
    }

    fn is_mcp_binding_eligible(
        binding: &BotConnectorBindingRecord,
        is_worker: bool,
        worker_connector_grants: &[String],
    ) -> bool {
        binding.connector_kind == ConnectorBindingKind::McpServer
            && binding.enabled
            && (!is_worker
                || (binding.inheritable_by_workers
                    && worker_connector_grants
                        .iter()
                        .any(|grant| grant == &binding.binding_id)))
    }

    /// Returns all enabled MCP server bindings visible to `bot_id` (both Bot-owned bindings and
    /// bindings owned by active groups where `bot_id` is a member, applying Worker inheritance
    /// and explicit grant filtering when `is_worker == true`).
    ///
    /// Bot-owned MCP bindings always take precedence over group-owned bindings with the same
    /// `binding_id` (even when disabled or narrower) to prevent privilege escalation.
    pub async fn list_authorized_mcp_bindings(
        &self,
        bot_id: &str,
        is_worker: bool,
        worker_connector_grants: &[String],
    ) -> BotResult<Vec<BotConnectorBindingRecord>> {
        let bot_bindings =
            BotConnectorBindingDb::list_by_owner(&self.pool, ConnectorOwnerKind::Bot, bot_id)
                .await?;

        let mut claimed_binding_ids = HashSet::new();
        let mut authorized = Vec::new();

        for binding in bot_bindings {
            if binding.owner_kind != ConnectorOwnerKind::Bot
                || binding.owner_id != bot_id
                || binding.connector_kind != ConnectorBindingKind::McpServer
            {
                continue;
            }
            claimed_binding_ids.insert(binding.binding_id.clone());
            if Self::is_mcp_binding_eligible(&binding, is_worker, worker_connector_grants) {
                authorized.push(binding);
            }
        }

        for group_id in self.active_group_ids_for_bot(bot_id).await? {
            let group_bindings = BotConnectorBindingDb::list_by_owner(
                &self.pool,
                ConnectorOwnerKind::Group,
                &group_id,
            )
            .await?;
            for binding in group_bindings {
                if binding.owner_kind != ConnectorOwnerKind::Group
                    || binding.owner_id != group_id
                    || binding.connector_kind != ConnectorBindingKind::McpServer
                    || !binding.enabled
                {
                    continue;
                }
                if !claimed_binding_ids.insert(binding.binding_id.clone()) {
                    continue;
                }
                if Self::is_mcp_binding_eligible(&binding, is_worker, worker_connector_grants) {
                    authorized.push(binding);
                }
            }
        }

        Ok(authorized)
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
            ConnectorOwnerKind::Bot => Ok(BotDb::get_by_id(&self.read_pool, owner_id)
                .await?
                .map(|bot| PathBuf::from(bot.home_path))),
            ConnectorOwnerKind::Group => Ok(GroupSpaceV2Db::get_by_id(&self.read_pool, owner_id)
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
            BotConnectorBindingDb::list_by_owner(&self.read_pool, owner_kind, owner_id).await?;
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
        ConnectorAccountDb::list(&self.read_pool, provider)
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
        BotConnectorBindingDb::list_by_owner(&self.read_pool, owner_kind, owner_id)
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

        let bot_binding = BotConnectorBindingDb::get_by_owner_and_binding_id(
            &self.pool,
            ConnectorOwnerKind::Bot,
            &check.bot_id,
            &check.binding_id,
        )
        .await?;

        // Bot-level MCP bindings always take precedence (even if disabled or narrower) so a
        // group-level binding with the same binding_id can never escalate privileges.
        let binding = match bot_binding {
            Some(candidate)
                if candidate.owner_kind == ConnectorOwnerKind::Bot
                    && candidate.owner_id == check.bot_id
                    && candidate.connector_kind == ConnectorBindingKind::McpServer =>
            {
                candidate
            }
            _ => {
                let mut resolved_group_binding = None;
                for group_id in self.active_group_ids_for_bot(&check.bot_id).await? {
                    if let Some(candidate) = BotConnectorBindingDb::get_by_owner_and_binding_id(
                        &self.pool,
                        ConnectorOwnerKind::Group,
                        &group_id,
                        &check.binding_id,
                    )
                    .await?
                        && candidate.owner_kind == ConnectorOwnerKind::Group
                        && candidate.owner_id == group_id
                        && candidate.connector_kind == ConnectorBindingKind::McpServer
                        && candidate.enabled
                    {
                        resolved_group_binding = Some(candidate);
                        break;
                    }
                }
                let Some(group_binding) = resolved_group_binding else {
                    return Err(unauthorized());
                };
                group_binding
            }
        };

        if !Self::is_mcp_binding_eligible(&binding, check.is_worker, &check.worker_connector_grants)
        {
            return Err(unauthorized());
        }

        if !Self::is_tool_allowed(&binding, &check.tool_name) {
            return Err(unauthorized());
        }

        Ok(binding)
    }

    async fn list_authorized_mcp_bindings(
        &self,
        bot_id: &str,
        is_worker: bool,
        worker_connector_grants: &[String],
    ) -> BotResult<Vec<BotConnectorBindingRecord>> {
        DefaultBotConnectorService::list_authorized_mcp_bindings(
            self,
            bot_id,
            is_worker,
            worker_connector_grants,
        )
        .await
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

#[cfg(test)]
mod group_authorization_tests {
    use std::str::FromStr;

    use api_types::bot_v2::{GroupGovernanceMode, GroupMemberRole};
    use db::models::bot_v2::{
        NewBotRow, NewGroupSpaceV2Row, UpsertGroupMembershipV2Row, ensure_bot_v2_schema,
    };
    use services::vault::MemoryVault;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;

    async fn test_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory sqlite pool");
        ensure_bot_v2_schema(&pool)
            .await
            .expect("bot_v2 migration sql");
        pool
    }

    async fn insert_bot(pool: &SqlitePool, id: &str, slug: &str) {
        BotDb::insert(
            pool,
            NewBotRow {
                id: id.to_string(),
                slug: slug.to_string(),
                name: format!("Bot {slug}"),
                home_path: format!("/tmp/bots/{slug}"),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert bot");
    }

    async fn insert_group(pool: &SqlitePool, id: &str, slug: &str, status: BotStatus) {
        GroupSpaceV2Db::insert(
            pool,
            NewGroupSpaceV2Row {
                id: id.to_string(),
                slug: slug.to_string(),
                name: format!("Group {slug}"),
                home_path: format!("/tmp/groups/{slug}"),
                governance_mode: GroupGovernanceMode::LeadCoordinated,
                tag_hue: None,
                status,
            },
        )
        .await
        .expect("insert group");
    }

    async fn add_member(pool: &SqlitePool, group_id: &str, bot_id: &str) {
        GroupMembershipV2Db::upsert(
            pool,
            UpsertGroupMembershipV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: group_id.to_string(),
                bot_id: bot_id.to_string(),
                role: GroupMemberRole::Member,
            },
        )
        .await
        .expect("upsert group member");
    }

    #[tokio::test]
    async fn active_group_mcp_bindings_authorize_member_bots_and_deny_non_members_and_inactive_groups()
     {
        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let service = DefaultBotConnectorService::new(pool.clone(), vault);

        insert_bot(&pool, "bot-member", "member").await;
        insert_bot(&pool, "bot-outsider", "outsider").await;
        insert_group(&pool, "grp-active", "active", BotStatus::Active).await;
        insert_group(&pool, "grp-archived", "archived", BotStatus::Archived).await;
        add_member(&pool, "grp-active", "bot-member").await;
        add_member(&pool, "grp-archived", "bot-member").await;

        // Active group MCP binding (inheritable by workers, allowlisted tools).
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: Uuid::new_v4().to_string(),
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-active".into(),
                binding_id: "shared-linear".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": "http://127.0.0.1:9999/mcp" }),
                allowed_tools: vec!["list_issues".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert active group binding");

        // Active group non-inheritable MCP binding.
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: Uuid::new_v4().to_string(),
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-active".into(),
                binding_id: "coord-only-group-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": "http://127.0.0.1:9999/mcp" }),
                allowed_tools: vec!["admin_read".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert non-inheritable group binding");

        // Archived group MCP binding (must NOT be exposed even to members).
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: Uuid::new_v4().to_string(),
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-archived".into(),
                binding_id: "archived-mcp".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": "http://127.0.0.1:9999/mcp" }),
                allowed_tools: vec!["*".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert archived group binding");

        // Member coordinator sees both active group bindings, NOT the archived group binding.
        let member_list = service
            .list_authorized_mcp_bindings("bot-member", false, &[])
            .await
            .expect("list member bindings");
        let member_ids: Vec<&str> = member_list.iter().map(|b| b.binding_id.as_str()).collect();
        assert_eq!(member_ids, vec!["coord-only-group-mcp", "shared-linear"]);

        // Member coordinator can invoke allowlisted tool on active group binding.
        let authorized = service
            .authorize_tool_call(AuthorizedToolCallCheck {
                bot_id: "bot-member".into(),
                binding_id: "shared-linear".into(),
                tool_name: "list_issues".into(),
                is_worker: false,
                worker_connector_grants: vec![],
            })
            .await
            .expect("member coordinator should be authorized");
        assert_eq!(authorized.owner_kind, ConnectorOwnerKind::Group);
        assert_eq!(authorized.owner_id, "grp-active");

        // Disallowed tool on group binding is rejected.
        assert!(matches!(
            service
                .authorize_tool_call(AuthorizedToolCallCheck {
                    bot_id: "bot-member".into(),
                    binding_id: "shared-linear".into(),
                    tool_name: "delete_issue".into(),
                    is_worker: false,
                    worker_connector_grants: vec![],
                })
                .await,
            Err(BotError::UnauthorizedConnector { .. })
        ));

        // Archived group binding is denied even for member.
        assert!(matches!(
            service
                .authorize_tool_call(AuthorizedToolCallCheck {
                    bot_id: "bot-member".into(),
                    binding_id: "archived-mcp".into(),
                    tool_name: "anything".into(),
                    is_worker: false,
                    worker_connector_grants: vec![],
                })
                .await,
            Err(BotError::UnauthorizedConnector { .. })
        ));

        // Outsider bot sees nothing and is denied.
        let outsider_list = service
            .list_authorized_mcp_bindings("bot-outsider", false, &[])
            .await
            .expect("list outsider bindings");
        assert!(outsider_list.is_empty());
        assert!(matches!(
            service
                .authorize_tool_call(AuthorizedToolCallCheck {
                    bot_id: "bot-outsider".into(),
                    binding_id: "shared-linear".into(),
                    tool_name: "list_issues".into(),
                    is_worker: false,
                    worker_connector_grants: vec![],
                })
                .await,
            Err(BotError::UnauthorizedConnector { .. })
        ));

        // Worker scope requires both inheritable_by_workers and explicit grant.
        let worker_without_grant = service
            .list_authorized_mcp_bindings("bot-member", true, &[])
            .await
            .expect("worker without grant");
        assert!(worker_without_grant.is_empty());

        let worker_with_grants = service
            .list_authorized_mcp_bindings(
                "bot-member",
                true,
                &["shared-linear".into(), "coord-only-group-mcp".into()],
            )
            .await
            .expect("worker with grants");
        assert_eq!(worker_with_grants.len(), 1);
        assert_eq!(worker_with_grants[0].binding_id, "shared-linear");

        service
            .authorize_tool_call(AuthorizedToolCallCheck {
                bot_id: "bot-member".into(),
                binding_id: "shared-linear".into(),
                tool_name: "list_issues".into(),
                is_worker: true,
                worker_connector_grants: vec!["shared-linear".into()],
            })
            .await
            .expect("worker with explicit grant on inheritable group binding must pass");

        assert!(matches!(
            service
                .authorize_tool_call(AuthorizedToolCallCheck {
                    bot_id: "bot-member".into(),
                    binding_id: "coord-only-group-mcp".into(),
                    tool_name: "admin_read".into(),
                    is_worker: true,
                    worker_connector_grants: vec!["coord-only-group-mcp".into()],
                })
                .await,
            Err(BotError::UnauthorizedConnector { .. })
        ));
    }

    #[tokio::test]
    async fn bot_level_binding_shadows_group_binding_without_privilege_escalation() {
        let pool = test_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let service = DefaultBotConnectorService::new(pool.clone(), vault);

        insert_bot(&pool, "bot-a", "bot-a").await;
        insert_group(&pool, "grp-1", "grp-1", BotStatus::Active).await;
        add_member(&pool, "grp-1", "bot-a").await;

        // Group grants wildcard + inheritable_by_workers = true on `github`.
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: Uuid::new_v4().to_string(),
                owner_kind: ConnectorOwnerKind::Group,
                owner_id: "grp-1".into(),
                binding_id: "github".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": "http://127.0.0.1:9999/group" }),
                allowed_tools: vec!["*".into()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert group github");

        // Bot restricts `github` to ONLY `read_issue` and non-inheritable.
        BotConnectorBindingDb::upsert(
            &pool,
            UpsertBotConnectorBindingRow {
                id: Uuid::new_v4().to_string(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: "bot-a".into(),
                binding_id: "github".into(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: None,
                config_json: json!({ "endpoint": "http://127.0.0.1:9999/bot" }),
                allowed_tools: vec!["read_issue".into()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            },
        )
        .await
        .expect("upsert bot github");

        // Deduplicated list returns ONLY bot-a's own `github` binding.
        let listed = service
            .list_authorized_mcp_bindings("bot-a", false, &[])
            .await
            .expect("list bindings");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].owner_kind, ConnectorOwnerKind::Bot);

        // Allowed on bot-a's binding -> resolves to Bot-owned binding.
        let ok = service
            .authorize_tool_call(AuthorizedToolCallCheck {
                bot_id: "bot-a".into(),
                binding_id: "github".into(),
                tool_name: "read_issue".into(),
                is_worker: false,
                worker_connector_grants: vec![],
            })
            .await
            .expect("read_issue allowed");
        assert_eq!(ok.owner_kind, ConnectorOwnerKind::Bot);

        // Disallowed on bot-a's binding MUST NOT escalate to group's wildcard binding!
        assert!(matches!(
            service
                .authorize_tool_call(AuthorizedToolCallCheck {
                    bot_id: "bot-a".into(),
                    binding_id: "github".into(),
                    tool_name: "delete_repo".into(),
                    is_worker: false,
                    worker_connector_grants: vec![],
                })
                .await,
            Err(BotError::UnauthorizedConnector { .. })
        ));

        // Worker MUST NOT escalate to group's inheritable binding when bot's binding is non-inheritable!
        assert!(matches!(
            service
                .authorize_tool_call(AuthorizedToolCallCheck {
                    bot_id: "bot-a".into(),
                    binding_id: "github".into(),
                    tool_name: "read_issue".into(),
                    is_worker: true,
                    worker_connector_grants: vec!["github".into()],
                })
                .await,
            Err(BotError::UnauthorizedConnector { .. })
        ));
    }
}
