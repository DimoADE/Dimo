//! Per-Bot & per-Group connector bindings, Host Vault accounts, and loopback MCP relay
//! authorization contracts (ADR-0095).

mod service;
pub mod sync;
pub mod who_can_ask;

use api_types::bot_v2::{
    BotConnectorBindingRecord, ConnectorAccountRecord, ConnectorAccountStatus, ConnectorAuthKind,
    ConnectorBindingKind, ConnectorOwnerKind, WhoCanAskConfig,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
pub use service::DefaultBotConnectorService;
pub use sync::{
    CONNECTORS_FILE_SCHEMA_VERSION, ConnectorsFileBinding, ConnectorsFileDocument,
    read_connectors_file, validate_connectors_raw_secret_free, validate_json_value_secret_free,
    write_connectors_file_atomic,
};
pub use who_can_ask::{WhoCanAskDecision, evaluate_who_can_ask};

use crate::error::BotResult;

/// Request to create or update a Host Vault-backed connector account.
///
/// `secret_payload` is stored exclusively in Host Vault (OS Keychain / encrypted fallback)
/// and never persisted into SQLite or `Bot Home`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveConnectorAccountInput {
    #[serde(default)]
    pub id: Option<String>,
    pub provider: String,
    pub label: String,
    pub auth_kind: ConnectorAuthKind,
    #[serde(default)]
    pub status: ConnectorAccountStatus,
    #[serde(default)]
    pub secret_payload: Option<serde_json::Value>,
}

/// Request to upsert a declarative connector binding for a Bot or GroupSpace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertConnectorBindingInput {
    pub owner_kind: ConnectorOwnerKind,
    pub owner_id: String,
    pub binding_id: String,
    pub connector_kind: ConnectorBindingKind,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub config_json: serde_json::Value,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub inheritable_by_workers: bool,
    #[serde(default)]
    pub who_can_ask: Option<WhoCanAskConfig>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

const fn default_enabled() -> bool {
    true
}

/// Request to accept an inline `BotConnectorOffer` card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptConnectorOfferInput {
    pub bot_id: String,
    pub offer_id: String,
    pub binding_id: String,
    pub connector_kind: ConnectorBindingKind,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub inheritable_by_workers: bool,
}

/// Protocol-level authorization check performed by the loopback relay (`POST /mcp/bot/:bot_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizedToolCallCheck {
    pub bot_id: String,
    pub binding_id: String,
    pub tool_name: String,
    pub is_worker: bool,
    pub worker_connector_grants: Vec<String>,
}

/// Manages Host Vault connector accounts, per-Bot / per-Group bindings (`connectors.json` <-> SQLite),
/// inline `connector_offer` acceptance, and loopback MCP tool authorization.
#[async_trait]
pub trait BotConnectorService: Send + Sync {
    async fn list_accounts(&self, provider: Option<&str>)
    -> BotResult<Vec<ConnectorAccountRecord>>;

    async fn save_account(
        &self,
        input: SaveConnectorAccountInput,
    ) -> BotResult<ConnectorAccountRecord>;

    async fn list_bindings(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> BotResult<Vec<BotConnectorBindingRecord>>;

    async fn upsert_binding(
        &self,
        input: UpsertConnectorBindingInput,
    ) -> BotResult<BotConnectorBindingRecord>;

    async fn delete_binding(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
        binding_id: &str,
    ) -> BotResult<bool>;

    async fn accept_offer(
        &self,
        input: AcceptConnectorOfferInput,
    ) -> BotResult<BotConnectorBindingRecord>;

    async fn sync_connectors_file_to_db(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> BotResult<Vec<BotConnectorBindingRecord>>;

    async fn authorize_tool_call(
        &self,
        check: AuthorizedToolCallCheck,
    ) -> BotResult<BotConnectorBindingRecord>;

    async fn list_authorized_mcp_bindings(
        &self,
        bot_id: &str,
        is_worker: bool,
        worker_connector_grants: &[String],
    ) -> BotResult<Vec<BotConnectorBindingRecord>>;
}

#[cfg(test)]
mod tests;
