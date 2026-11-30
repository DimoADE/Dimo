//! SQLite CRUD operations for `connector_accounts` and `bot_connector_bindings`.

use std::str::FromStr;

use api_types::bot_v2::{
    BotConnectorBindingRecord, ConnectorAccountRecord, ConnectorAccountStatus, ConnectorAuthKind,
    ConnectorBindingKind, ConnectorOwnerKind, WhoCanAskConfig,
};
use sqlx::{FromRow, SqlitePool};

use super::{BotV2DbError, now_rfc3339};

#[derive(Debug, Clone)]
pub struct UpsertConnectorAccountRow {
    pub id: String,
    pub provider: String,
    pub label: String,
    pub vault_key: String,
    pub auth_kind: ConnectorAuthKind,
    pub status: ConnectorAccountStatus,
}

#[derive(Debug, FromRow)]
struct ConnectorAccountSqlRow {
    id: String,
    provider: String,
    label: String,
    vault_key: String,
    auth_kind: String,
    status: String,
    created_at: String,
    updated_at: String,
}

impl TryFrom<ConnectorAccountSqlRow> for ConnectorAccountRecord {
    type Error = BotV2DbError;

    fn try_from(row: ConnectorAccountSqlRow) -> Result<Self, Self::Error> {
        let auth_kind = ConnectorAuthKind::from_str(&row.auth_kind).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "connector_accounts.auth_kind",
                reason,
            }
        })?;
        let status = ConnectorAccountStatus::from_str(&row.status).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "connector_accounts.status",
                reason,
            }
        })?;
        Ok(Self {
            id: row.id,
            provider: row.provider,
            label: row.label,
            vault_key: row.vault_key,
            auth_kind,
            status,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

pub struct ConnectorAccountDb;

impl ConnectorAccountDb {
    pub async fn upsert(
        pool: &SqlitePool,
        input: UpsertConnectorAccountRow,
    ) -> Result<ConnectorAccountRecord, BotV2DbError> {
        let now = now_rfc3339();
        sqlx::query(
            "INSERT INTO connector_accounts (id, provider, label, vault_key, auth_kind, status, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                 provider = excluded.provider,
                 label = excluded.label,
                 vault_key = excluded.vault_key,
                 auth_kind = excluded.auth_kind,
                 status = excluded.status,
                 updated_at = excluded.updated_at",
        )
        .bind(&input.id)
        .bind(&input.provider)
        .bind(&input.label)
        .bind(&input.vault_key)
        .bind(input.auth_kind.as_str())
        .bind(input.status.as_str())
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        Self::get_by_id(pool, &input.id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("connector_account `{}`", input.id)))
    }

    pub async fn get_by_id(
        pool: &SqlitePool,
        id: &str,
    ) -> Result<Option<ConnectorAccountRecord>, BotV2DbError> {
        let row = sqlx::query_as::<_, ConnectorAccountSqlRow>(
            "SELECT id, provider, label, vault_key, auth_kind, status, created_at, updated_at
             FROM connector_accounts WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        row.map(ConnectorAccountRecord::try_from).transpose()
    }

    pub async fn get_by_vault_key(
        pool: &SqlitePool,
        vault_key: &str,
    ) -> Result<Option<ConnectorAccountRecord>, BotV2DbError> {
        let row = sqlx::query_as::<_, ConnectorAccountSqlRow>(
            "SELECT id, provider, label, vault_key, auth_kind, status, created_at, updated_at
             FROM connector_accounts WHERE vault_key = ?",
        )
        .bind(vault_key)
        .fetch_optional(pool)
        .await?;
        row.map(ConnectorAccountRecord::try_from).transpose()
    }

    pub async fn list(
        pool: &SqlitePool,
        provider: Option<&str>,
    ) -> Result<Vec<ConnectorAccountRecord>, BotV2DbError> {
        let rows = match provider {
            Some(provider) => {
                sqlx::query_as::<_, ConnectorAccountSqlRow>(
                    "SELECT id, provider, label, vault_key, auth_kind, status, created_at, updated_at
                     FROM connector_accounts WHERE provider = ? ORDER BY updated_at DESC, id ASC",
                )
                .bind(provider)
                .fetch_all(pool)
                .await?
            }
            None => {
                sqlx::query_as::<_, ConnectorAccountSqlRow>(
                    "SELECT id, provider, label, vault_key, auth_kind, status, created_at, updated_at
                     FROM connector_accounts ORDER BY updated_at DESC, id ASC",
                )
                .fetch_all(pool)
                .await?
            }
        };
        rows.into_iter()
            .map(ConnectorAccountRecord::try_from)
            .collect()
    }

    pub async fn update_status(
        pool: &SqlitePool,
        id: &str,
        status: ConnectorAccountStatus,
    ) -> Result<ConnectorAccountRecord, BotV2DbError> {
        let now = now_rfc3339();
        let result = sqlx::query(
            "UPDATE connector_accounts SET status = ?, updated_at = ? WHERE id = ?",
        )
        .bind(status.as_str())
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;
        if result.rows_affected() == 0 {
            return Err(BotV2DbError::NotFound(format!("connector_account `{id}`")));
        }
        Self::get_by_id(pool, id)
            .await?
            .ok_or_else(|| BotV2DbError::NotFound(format!("connector_account `{id}`")))
    }

    pub async fn delete(pool: &SqlitePool, id: &str) -> Result<bool, BotV2DbError> {
        let result = sqlx::query("DELETE FROM connector_accounts WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }
}

#[derive(Debug, Clone)]
pub struct UpsertBotConnectorBindingRow {
    pub id: String,
    pub owner_kind: ConnectorOwnerKind,
    pub owner_id: String,
    pub binding_id: String,
    pub connector_kind: ConnectorBindingKind,
    pub account_id: Option<String>,
    pub config_json: serde_json::Value,
    pub allowed_tools: Vec<String>,
    pub inheritable_by_workers: bool,
    pub who_can_ask: Option<WhoCanAskConfig>,
    pub enabled: bool,
}

#[derive(Debug, FromRow)]
struct BotConnectorBindingSqlRow {
    id: String,
    owner_kind: String,
    owner_id: String,
    binding_id: String,
    connector_kind: String,
    account_id: Option<String>,
    config_json: String,
    allowed_tools_json: String,
    inheritable_by_workers: i64,
    who_can_ask_json: Option<String>,
    enabled: i64,
    created_at: String,
    updated_at: String,
}

impl TryFrom<BotConnectorBindingSqlRow> for BotConnectorBindingRecord {
    type Error = BotV2DbError;

    fn try_from(row: BotConnectorBindingSqlRow) -> Result<Self, Self::Error> {
        let owner_kind = ConnectorOwnerKind::from_str(&row.owner_kind).map_err(|reason| {
            BotV2DbError::InvalidRow {
                column: "bot_connector_bindings.owner_kind",
                reason,
            }
        })?;
        let connector_kind =
            ConnectorBindingKind::from_str(&row.connector_kind).map_err(|reason| {
                BotV2DbError::InvalidRow {
                    column: "bot_connector_bindings.connector_kind",
                    reason,
                }
            })?;
        let config_json =
            serde_json::from_str(&row.config_json).map_err(|error| BotV2DbError::InvalidRow {
                column: "bot_connector_bindings.config_json",
                reason: error.to_string(),
            })?;
        let allowed_tools = serde_json::from_str(&row.allowed_tools_json).map_err(|error| {
            BotV2DbError::InvalidRow {
                column: "bot_connector_bindings.allowed_tools_json",
                reason: error.to_string(),
            }
        })?;
        let who_can_ask = row
            .who_can_ask_json
            .map(|raw| {
                serde_json::from_str(&raw).map_err(|error| BotV2DbError::InvalidRow {
                    column: "bot_connector_bindings.who_can_ask_json",
                    reason: error.to_string(),
                })
            })
            .transpose()?;

        Ok(Self {
            id: row.id,
            owner_kind,
            owner_id: row.owner_id,
            binding_id: row.binding_id,
            connector_kind,
            account_id: row.account_id,
            config_json,
            allowed_tools,
            inheritable_by_workers: row.inheritable_by_workers != 0,
            who_can_ask,
            enabled: row.enabled != 0,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }
}

const SELECT_BINDING_COLS: &str = "id, owner_kind, owner_id, binding_id, connector_kind, \
    account_id, config_json, allowed_tools_json, inheritable_by_workers, who_can_ask_json, \
    enabled, created_at, updated_at";

pub struct BotConnectorBindingDb;

impl BotConnectorBindingDb {
    pub async fn upsert(
        pool: &SqlitePool,
        input: UpsertBotConnectorBindingRow,
    ) -> Result<BotConnectorBindingRecord, BotV2DbError> {
        let now = now_rfc3339();
        let config_json = serde_json::to_string(&input.config_json).map_err(|error| {
            BotV2DbError::InvalidRow {
                column: "bot_connector_bindings.config_json",
                reason: error.to_string(),
            }
        })?;
        let allowed_tools_json = serde_json::to_string(&input.allowed_tools).map_err(|error| {
            BotV2DbError::InvalidRow {
                column: "bot_connector_bindings.allowed_tools_json",
                reason: error.to_string(),
            }
        })?;
        let who_can_ask_json = input
            .who_can_ask
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| BotV2DbError::InvalidRow {
                column: "bot_connector_bindings.who_can_ask_json",
                reason: error.to_string(),
            })?;

        sqlx::query(
            "INSERT INTO bot_connector_bindings (
                id, owner_kind, owner_id, binding_id, connector_kind, account_id,
                config_json, allowed_tools_json, inheritable_by_workers, who_can_ask_json,
                enabled, created_at, updated_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(owner_kind, owner_id, binding_id) DO UPDATE SET
                 connector_kind = excluded.connector_kind,
                 account_id = excluded.account_id,
                 config_json = excluded.config_json,
                 allowed_tools_json = excluded.allowed_tools_json,
                 inheritable_by_workers = excluded.inheritable_by_workers,
                 who_can_ask_json = excluded.who_can_ask_json,
                 enabled = excluded.enabled,
                 updated_at = excluded.updated_at",
        )
        .bind(&input.id)
        .bind(input.owner_kind.as_str())
        .bind(&input.owner_id)
        .bind(&input.binding_id)
        .bind(input.connector_kind.as_str())
        .bind(&input.account_id)
        .bind(&config_json)
        .bind(&allowed_tools_json)
        .bind(i64::from(input.inheritable_by_workers))
        .bind(&who_can_ask_json)
        .bind(i64::from(input.enabled))
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        Self::get_by_owner_and_binding_id(pool, input.owner_kind, &input.owner_id, &input.binding_id)
            .await?
            .ok_or_else(|| {
                BotV2DbError::NotFound(format!(
                    "bot_connector_binding `{}:{}:{}`",
                    input.owner_kind.as_str(),
                    input.owner_id,
                    input.binding_id
                ))
            })
    }

    pub async fn get_by_id(
        pool: &SqlitePool,
        id: &str,
    ) -> Result<Option<BotConnectorBindingRecord>, BotV2DbError> {
        let sql = format!("SELECT {SELECT_BINDING_COLS} FROM bot_connector_bindings WHERE id = ?");
        let row = sqlx::query_as::<_, BotConnectorBindingSqlRow>(&sql)
            .bind(id)
            .fetch_optional(pool)
            .await?;
        row.map(BotConnectorBindingRecord::try_from).transpose()
    }

    pub async fn get_by_owner_and_binding_id(
        pool: &SqlitePool,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
        binding_id: &str,
    ) -> Result<Option<BotConnectorBindingRecord>, BotV2DbError> {
        let sql = format!(
            "SELECT {SELECT_BINDING_COLS} FROM bot_connector_bindings
             WHERE owner_kind = ? AND owner_id = ? AND binding_id = ?"
        );
        let row = sqlx::query_as::<_, BotConnectorBindingSqlRow>(&sql)
            .bind(owner_kind.as_str())
            .bind(owner_id)
            .bind(binding_id)
            .fetch_optional(pool)
            .await?;
        row.map(BotConnectorBindingRecord::try_from).transpose()
    }

    pub async fn list_by_owner(
        pool: &SqlitePool,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> Result<Vec<BotConnectorBindingRecord>, BotV2DbError> {
        let sql = format!(
            "SELECT {SELECT_BINDING_COLS} FROM bot_connector_bindings
             WHERE owner_kind = ? AND owner_id = ? ORDER BY binding_id ASC"
        );
        let rows = sqlx::query_as::<_, BotConnectorBindingSqlRow>(&sql)
            .bind(owner_kind.as_str())
            .bind(owner_id)
            .fetch_all(pool)
            .await?;
        rows.into_iter()
            .map(BotConnectorBindingRecord::try_from)
            .collect()
    }

    pub async fn list_enabled_by_kind(
        pool: &SqlitePool,
        connector_kind: ConnectorBindingKind,
    ) -> Result<Vec<BotConnectorBindingRecord>, BotV2DbError> {
        let sql = format!(
            "SELECT {SELECT_BINDING_COLS} FROM bot_connector_bindings
             WHERE connector_kind = ? AND enabled = 1 ORDER BY updated_at DESC, id ASC"
        );
        let rows = sqlx::query_as::<_, BotConnectorBindingSqlRow>(&sql)
            .bind(connector_kind.as_str())
            .fetch_all(pool)
            .await?;
        rows.into_iter()
            .map(BotConnectorBindingRecord::try_from)
            .collect()
    }

    pub async fn delete(pool: &SqlitePool, id: &str) -> Result<bool, BotV2DbError> {
        let result = sqlx::query("DELETE FROM bot_connector_bindings WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn delete_by_owner_and_binding_id(
        pool: &SqlitePool,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
        binding_id: &str,
    ) -> Result<bool, BotV2DbError> {
        let result = sqlx::query(
            "DELETE FROM bot_connector_bindings
             WHERE owner_kind = ? AND owner_id = ? AND binding_id = ?",
        )
        .bind(owner_kind.as_str())
        .bind(owner_id)
        .bind(binding_id)
        .execute(pool)
        .await?;
        Ok(result.rows_affected() > 0)
    }
}
