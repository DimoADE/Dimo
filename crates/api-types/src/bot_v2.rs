//! Shared Dimo Bot v2 DTOs and Host Event payloads (ADR-0093..ADR-0096).

use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

/// Serde helper for patch structs distinguishing omitted fields (`None`),
/// explicit JSON `null` (`Some(None)`), and explicit values (`Some(Some(v))`).
pub fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

/// Lifecycle status shared by global Bots and GroupSpaces.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BotStatus {
    #[default]
    Active,
    Paused,
    Archived,
}

impl BotStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Archived => "archived",
        }
    }
}

impl FromStr for BotStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "active" => Ok(Self::Active),
            "paused" => Ok(Self::Paused),
            "archived" => Ok(Self::Archived),
            other => Err(format!("invalid bot status: {other}")),
        }
    }
}

/// Global Bot registry entry (SQLite `bots` + `<data_dir>/bots/<bot_id>/bot.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotRecord {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub home_path: String,
    #[serde(default)]
    pub default_agent_id: Option<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub avatar_json: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub is_supervisor: Option<bool>,
    pub status: BotStatus,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub last_message_preview: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub last_message_at: Option<String>,
}

/// Request to create a new global Bot and scaffold its `Bot Home`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct CreateBotRequest {
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub default_agent_id: Option<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub avatar_json: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub is_supervisor: Option<bool>,
    #[serde(default)]
    pub soul_markdown: Option<String>,
    #[serde(default)]
    pub memory_markdown: Option<String>,
    #[serde(default)]
    #[ts(as = "Option<bool>", optional)]
    pub skip_bootstrap_greeting: bool,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub initial_session_mode: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub initial_session_config: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub preferred_language: Option<String>,
}

/// Request to update mutable Bot metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct UpdateBotRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    #[ts(optional = nullable)]
    pub default_agent_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    #[ts(optional = nullable)]
    pub default_model: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    #[ts(optional = nullable)]
    pub avatar_json: Option<Option<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub is_supervisor: Option<bool>,
    #[serde(default)]
    pub status: Option<BotStatus>,
}

/// File entry inside a Bot Home or Group Home directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotHomeFileEntry {
    pub relative_path: String,
    pub is_dir: bool,
    #[ts(type = "number")]
    pub size_bytes: u64,
    #[serde(default)]
    pub modified_at: Option<String>,
    #[serde(default)]
    pub sha256: Option<String>,
}

/// UTF-8 file payload read from or written to Bot Home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotHomeFileContent {
    pub relative_path: String,
    pub content: String,
    pub sha256: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
}

/// Lifecycle state of a persistent `BotItem` (ADR-0094).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BotItemStatus {
    #[default]
    Open,
    Working,
    NeedsYou,
    Waiting,
    Done,
    Dismissed,
}

impl BotItemStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Working => "working",
            Self::NeedsYou => "needs_you",
            Self::Waiting => "waiting",
            Self::Done => "done",
            Self::Dismissed => "dismissed",
        }
    }
}

impl FromStr for BotItemStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "open" => Ok(Self::Open),
            "working" => Ok(Self::Working),
            "needs_you" => Ok(Self::NeedsYou),
            "waiting" => Ok(Self::Waiting),
            "done" => Ok(Self::Done),
            "dismissed" => Ok(Self::Dismissed),
            other => Err(format!("invalid bot item status: {other}")),
        }
    }
}

/// Priority level of a `BotItem`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BotItemPriority {
    Low,
    #[default]
    Normal,
    High,
    Urgent,
}

impl BotItemPriority {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Urgent => "urgent",
        }
    }
}

impl FromStr for BotItemPriority {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "low" => Ok(Self::Low),
            "normal" => Ok(Self::Normal),
            "high" => Ok(Self::High),
            "urgent" => Ok(Self::Urgent),
            other => Err(format!("invalid bot item priority: {other}")),
        }
    }
}

/// Origin of a `BotItem`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BotItemSourceKind {
    #[default]
    User,
    Im,
    Pulse,
    LookAround,
    Group,
    System,
}

impl BotItemSourceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Im => "im",
            Self::Pulse => "pulse",
            Self::LookAround => "look_around",
            Self::Group => "group",
            Self::System => "system",
        }
    }
}

impl FromStr for BotItemSourceKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "user" => Ok(Self::User),
            "im" => Ok(Self::Im),
            "pulse" => Ok(Self::Pulse),
            "look_around" => Ok(Self::LookAround),
            "group" => Ok(Self::Group),
            "system" => Ok(Self::System),
            other => Err(format!("invalid bot item source_kind: {other}")),
        }
    }
}

/// Persistent work item owned by a Bot (optionally projected into a `GroupSpace`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotItemRecord {
    pub id: String,
    pub bot_id: String,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub parent_item_id: Option<String>,
    pub title: String,
    pub summary: String,
    pub status: BotItemStatus,
    pub priority: BotItemPriority,
    pub source_kind: BotItemSourceKind,
    #[serde(default)]
    pub source_ref: Option<String>,
    #[serde(default)]
    pub needs_you_reason: Option<String>,
    #[serde(default)]
    pub needs_you_payload: Option<serde_json::Value>,
    #[serde(default)]
    pub waiting_until: Option<String>,
    #[serde(default)]
    pub waiting_event_topic: Option<String>,
    #[ts(type = "number")]
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Request to create a new `BotItem`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct CreateBotItemRequest {
    pub bot_id: String,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub parent_item_id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub status: BotItemStatus,
    #[serde(default)]
    pub priority: BotItemPriority,
    #[serde(default)]
    pub source_kind: BotItemSourceKind,
    #[serde(default)]
    pub source_ref: Option<String>,
    #[serde(default)]
    pub needs_you_reason: Option<String>,
    #[serde(default)]
    pub needs_you_payload: Option<serde_json::Value>,
    #[serde(default)]
    pub waiting_until: Option<String>,
    #[serde(default)]
    pub waiting_event_topic: Option<String>,
}

/// Optimistically-locked patch request for a `BotItem`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct UpdateBotItemRequest {
    pub item_id: String,
    #[ts(type = "number")]
    pub expected_version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub status: Option<BotItemStatus>,
    #[serde(default)]
    pub priority: Option<BotItemPriority>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub needs_you_reason: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub needs_you_payload: Option<Option<serde_json::Value>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub waiting_until: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub waiting_event_topic: Option<Option<String>>,
}

/// User resolution payload for a `BotItem` in `needs_you` state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ResolveNeedsYouRequest {
    pub item_id: String,
    #[ts(type = "number")]
    pub expected_version: i64,
    pub decision: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub response_payload: Option<serde_json::Value>,
}

/// Observable execution status of a `BotWorkerRun` (ADR-0094).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BotWorkerStatus {
    #[default]
    Preparing,
    Running,
    WaitingForInput,
    UsageLimitPaused,
    Completed,
    Failed,
    Cancelled,
    HandedOver,
}

impl BotWorkerStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Running => "running",
            Self::WaitingForInput => "waiting_for_input",
            Self::UsageLimitPaused => "usage_limit_paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::HandedOver => "handed_over",
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::HandedOver
        )
    }
}

impl FromStr for BotWorkerStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "preparing" => Ok(Self::Preparing),
            "running" => Ok(Self::Running),
            "waiting_for_input" => Ok(Self::WaitingForInput),
            "usage_limit_paused" => Ok(Self::UsageLimitPaused),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            "handed_over" => Ok(Self::HandedOver),
            other => Err(format!("invalid bot worker status: {other}")),
        }
    }
}

/// Git worktree / working directory strategy for a Bot Worker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BotWorktreeStrategy {
    #[default]
    NewWorktree,
    ExistingWorktree,
    Root,
    Scratch,
}

impl BotWorktreeStrategy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NewWorktree => "new_worktree",
            Self::ExistingWorktree => "existing_worktree",
            Self::Root => "root",
            Self::Scratch => "scratch",
        }
    }
}

impl FromStr for BotWorktreeStrategy {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "new_worktree" => Ok(Self::NewWorktree),
            "existing_worktree" => Ok(Self::ExistingWorktree),
            "root" => Ok(Self::Root),
            "scratch" => Ok(Self::Scratch),
            other => Err(format!("invalid bot worktree strategy: {other}")),
        }
    }
}

/// Wakeup policy when a Worker finishes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BotWorkerCompletionWake {
    #[default]
    Always,
    #[serde(alias = "batch_only")]
    SettledOnly,
    Silent,
}

impl BotWorkerCompletionWake {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::SettledOnly => "settled_only",
            Self::Silent => "silent",
        }
    }
}

impl FromStr for BotWorkerCompletionWake {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "always" => Ok(Self::Always),
            "settled_only" | "batch_only" => Ok(Self::SettledOnly),
            "silent" => Ok(Self::Silent),
            other => Err(format!("invalid bot worker completion_wake: {other}")),
        }
    }
}

/// Observable 1:N worker execution record for a `BotItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotWorkerRunRecord {
    pub id: String,
    pub item_id: String,
    pub bot_id: String,
    #[serde(default)]
    pub delegation_run_id: Option<String>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub role_label: Option<String>,
    #[serde(default)]
    pub target_environment_id: Option<String>,
    #[serde(default)]
    pub target_project_id: Option<String>,
    pub worktree_strategy: BotWorktreeStrategy,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub git_branch: Option<String>,
    pub agent_id: String,
    #[serde(default)]
    pub model_id: Option<String>,
    pub status: BotWorkerStatus,
    #[serde(default)]
    pub progress_phase: Option<String>,
    #[serde(default)]
    pub result_summary: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub handed_over_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
}

/// Request to dispatch an observable Bot Worker for a `BotItem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct DispatchWorkerRequest {
    pub bot_id: String,
    pub item_id: String,
    pub prompt: String,
    #[serde(default)]
    pub role_label: Option<String>,
    #[serde(default)]
    pub target_environment_id: Option<String>,
    #[serde(default)]
    pub target_project_id: Option<String>,
    #[serde(default)]
    pub worktree_strategy: BotWorktreeStrategy,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub git_branch: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub completion_wake: BotWorkerCompletionWake,
    #[serde(default)]
    pub connector_grants: Vec<String>,
}

/// Receipt returned when transferring a Bot Worker from one Bot to another (`bot_v2.worker_transfer`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct WorkerTransferResult {
    pub worker: BotWorkerRunRecord,
    pub item: BotItemRecord,
    pub from_bot_id: String,
    pub to_bot_id: String,
}

/// Receipt returned when handing an existing workspace session over to a Bot (`bot_v2.session_hand_to_bot`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct SessionHandToBotResult {
    pub worker: BotWorkerRunRecord,
    pub item: BotItemRecord,
    pub conversation_id: String,
    pub target_bot_id: String,
    #[serde(default)]
    pub transferred_from_bot_id: Option<String>,
}

/// Authentication kind stored in Host Vault for a `ConnectorAccount`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ConnectorAuthKind {
    Oauth,
    #[default]
    ApiKey,
    BotToken,
    AppSecret,
    None,
}

impl ConnectorAuthKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Oauth => "oauth",
            Self::ApiKey => "api_key",
            Self::BotToken => "bot_token",
            Self::AppSecret => "app_secret",
            Self::None => "none",
        }
    }
}

impl FromStr for ConnectorAuthKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "oauth" => Ok(Self::Oauth),
            "api_key" => Ok(Self::ApiKey),
            "bot_token" => Ok(Self::BotToken),
            "app_secret" => Ok(Self::AppSecret),
            "none" => Ok(Self::None),
            other => Err(format!("invalid connector auth_kind: {other}")),
        }
    }
}

/// Health status of a Vault-backed `ConnectorAccount`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ConnectorAccountStatus {
    #[default]
    Active,
    Expired,
    Revoked,
    Error,
}

impl ConnectorAccountStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Expired => "expired",
            Self::Revoked => "revoked",
            Self::Error => "error",
        }
    }
}

impl FromStr for ConnectorAccountStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "active" => Ok(Self::Active),
            "expired" => Ok(Self::Expired),
            "revoked" => Ok(Self::Revoked),
            "error" => Ok(Self::Error),
            other => Err(format!("invalid connector account status: {other}")),
        }
    }
}

/// Secret-free metadata for a Host Vault credential entry (ADR-0095).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorAccountRecord {
    pub id: String,
    pub provider: String,
    pub label: String,
    pub vault_key: String,
    pub auth_kind: ConnectorAuthKind,
    pub status: ConnectorAccountStatus,
    pub created_at: String,
    pub updated_at: String,
}

/// Owner scope of a connector binding (`bot` or `group`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ConnectorOwnerKind {
    Bot,
    Group,
}

impl ConnectorOwnerKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bot => "bot",
            Self::Group => "group",
        }
    }
}

impl FromStr for ConnectorOwnerKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "bot" => Ok(Self::Bot),
            "group" => Ok(Self::Group),
            other => Err(format!("invalid connector owner_kind: {other}")),
        }
    }
}

/// Connector binding category (`mcp_server`, `im_channel`, `pulse_source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ConnectorBindingKind {
    McpServer,
    ImChannel,
    PulseSource,
}

impl ConnectorBindingKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::McpServer => "mcp_server",
            Self::ImChannel => "im_channel",
            Self::PulseSource => "pulse_source",
        }
    }
}

impl FromStr for ConnectorBindingKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "mcp_server" => Ok(Self::McpServer),
            "im_channel" => Ok(Self::ImChannel),
            "pulse_source" => Ok(Self::PulseSource),
            other => Err(format!("invalid connector_kind: {other}")),
        }
    }
}

/// Inbound IM access control policy (ADR-0095).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum WhoCanAskPolicy {
    #[default]
    OwnerOnly,
    Allowlist,
    AllowlistWithApproval,
    Open,
}

/// Declarative `who_can_ask` policy attached to an IM connector binding.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct WhoCanAskConfig {
    pub policy: WhoCanAskPolicy,
    #[serde(default)]
    pub allowlist: Vec<String>,
}

/// Declarative per-Bot or per-Group connector binding (secret-free).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotConnectorBindingRecord {
    pub id: String,
    pub owner_kind: ConnectorOwnerKind,
    pub owner_id: String,
    pub binding_id: String,
    pub connector_kind: ConnectorBindingKind,
    #[serde(default)]
    pub account_id: Option<String>,
    pub config_json: serde_json::Value,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub inheritable_by_workers: bool,
    #[serde(default)]
    pub who_can_ask: Option<WhoCanAskConfig>,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Room/surface origin where a Bot interaction (card, setup wizard, NeedsYou gate, or wake) began.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum BotInteractionOriginKind {
    BotDm,
    GroupChat,
}

/// Explicit origin context binding a Bot tool action, inline card, or wake back to the
/// exact 1v1 DM or GroupSpace room where it originated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotInteractionOrigin {
    pub kind: BotInteractionOriginKind,
    pub bot_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub group_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub group_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub conversation_id: Option<String>,
}

impl BotInteractionOrigin {
    pub fn bot_dm(bot_id: impl Into<String>, conversation_id: Option<String>) -> Self {
        Self {
            kind: BotInteractionOriginKind::BotDm,
            bot_id: bot_id.into(),
            group_id: None,
            group_session_id: None,
            conversation_id,
        }
    }

    pub fn group_chat(
        bot_id: impl Into<String>,
        group_id: impl Into<String>,
        group_session_id: Option<String>,
        conversation_id: Option<String>,
    ) -> Self {
        Self {
            kind: BotInteractionOriginKind::GroupChat,
            bot_id: bot_id.into(),
            group_id: Some(group_id.into()),
            group_session_id,
            conversation_id,
        }
    }

    pub fn effective_group_id(&self) -> Option<&str> {
        if self.kind != BotInteractionOriginKind::GroupChat {
            return None;
        }
        self.group_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
    }
}

/// Inline UI offer emitted by `connector_offer` proposing to bind a connector to a Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotConnectorOffer {
    pub offer_id: String,
    pub bot_id: String,
    pub provider: String,
    pub connector_kind: ConnectorBindingKind,
    pub suggested_binding_id: String,
    pub reason: String,
    #[serde(default)]
    pub suggested_account_id: Option<String>,
    #[serde(default)]
    pub suggested_allowed_tools: Vec<String>,
    #[serde(default)]
    pub inheritable_by_workers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub origin: Option<BotInteractionOrigin>,
}

/// Outcome status of a `builtin:memory-tidy-up` run (ADR-0096).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum MemoryTidyRunStatus {
    #[default]
    Running,
    Committed,
    Rejected,
    Undone,
    Failed,
}

impl MemoryTidyRunStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Committed => "committed",
            Self::Rejected => "rejected",
            Self::Undone => "undone",
            Self::Failed => "failed",
        }
    }
}

impl FromStr for MemoryTidyRunStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "running" => Ok(Self::Running),
            "committed" => Ok(Self::Committed),
            "rejected" => Ok(Self::Rejected),
            "undone" => Ok(Self::Undone),
            "failed" => Ok(Self::Failed),
            other => Err(format!("invalid memory_tidy_run status: {other}")),
        }
    }
}

/// Structured diff summary produced by `builtin:memory-tidy-up`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct MemoryTidyDiffSummary {
    pub added_count: u32,
    pub updated_count: u32,
    pub archived_count: u32,
    pub blocked_by_readd_guard_count: u32,
    pub salvaged_decisions_count: u32,
    pub line_count_before: u32,
    pub line_count_after: u32,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Persistent audit and undo record for `builtin:memory-tidy-up`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct MemoryTidyRunRecord {
    pub id: String,
    pub bot_id: String,
    pub status: MemoryTidyRunStatus,
    pub pre_hash: String,
    #[serde(default)]
    pub post_hash: Option<String>,
    #[serde(default)]
    pub loss_ratio: Option<f64>,
    #[serde(default)]
    pub diff_summary: Option<MemoryTidyDiffSummary>,
    #[serde(default)]
    pub undo_snapshot_path: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
}

/// 14-day fingerprint entry stored in `memory/readd-guard.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct MemoryReaddGuardEntry {
    pub fingerprint: String,
    pub excerpt: String,
    pub reason: String,
    pub archived_at: String,
    pub expires_at: String,
}

/// Bot memory overview returned by `bot_v2.memory_get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotMemorySnapshot {
    pub bot_id: String,
    pub soul_markdown: String,
    pub memory_markdown: String,
    pub memory_sha256: String,
    pub memory_line_count: u32,
    #[serde(default)]
    pub topic_files: Vec<BotHomeFileEntry>,
    #[serde(default)]
    pub journal_files: Vec<BotHomeFileEntry>,
}

/// Declarative automation entry stored in `<data_dir>/bots/<bot_id>/automations/*.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotAutomationRecord {
    pub id: String,
    pub bot_id: String,
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub schedule: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub consecutive_failures: u32,
    pub config_json: serde_json::Value,
    #[serde(default)]
    pub last_run_at: Option<String>,
    #[serde(default)]
    pub next_run_at: Option<String>,
}

/// Governance strategy of a global multi-Bot `GroupSpace`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum GroupGovernanceMode {
    SupervisorLed,
    #[default]
    LeadCoordinated,
    PeerRoundRobin,
}

impl GroupGovernanceMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SupervisorLed => "supervisor_led",
            Self::LeadCoordinated => "lead_coordinated",
            Self::PeerRoundRobin => "peer_round_robin",
        }
    }
}

impl FromStr for GroupGovernanceMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "supervisor_led" => Ok(Self::SupervisorLed),
            "lead_coordinated" => Ok(Self::LeadCoordinated),
            "peer_round_robin" => Ok(Self::PeerRoundRobin),
            other => Err(format!("invalid group governance_mode: {other}")),
        }
    }
}

/// Three-tier role of a Bot within a global `GroupSpace`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum GroupMemberRole {
    Supervisor,
    Lead,
    #[default]
    Member,
}

impl GroupMemberRole {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Supervisor => "supervisor",
            Self::Lead => "lead",
            Self::Member => "member",
        }
    }
}

impl FromStr for GroupMemberRole {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "supervisor" => Ok(Self::Supervisor),
            "lead" => Ok(Self::Lead),
            "member" => Ok(Self::Member),
            other => Err(format!("invalid group member role: {other}")),
        }
    }
}

/// Global multi-Bot `GroupSpace` record (`group_spaces_v2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupSpaceV2Record {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub home_path: String,
    pub governance_mode: GroupGovernanceMode,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub tag_hue: Option<String>,
    pub status: BotStatus,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub last_message_preview: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub last_message_at: Option<String>,
}

/// Bot membership record within a global `GroupSpace` (`group_memberships_v2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupMembershipV2Record {
    pub id: String,
    pub group_id: String,
    pub bot_id: String,
    pub role: GroupMemberRole,
    pub created_at: String,
    pub updated_at: String,
}

/// Host entry included in `WorkspaceTopologySnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct WorkspaceTopologyHost {
    pub environment_id: String,
    pub label: String,
    pub is_local: bool,
    pub online: bool,
}

/// Project entry included in `WorkspaceTopologySnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct WorkspaceTopologyProject {
    pub project_id: String,
    pub name: String,
    pub environment_id: String,
    #[serde(default)]
    pub root_path: Option<String>,
    #[serde(default)]
    pub default_branch: Option<String>,
}

/// Ready agent entry included in `WorkspaceTopologySnapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct WorkspaceTopologyAgent {
    pub agent_id: String,
    pub display_name: String,
    pub available: bool,
    #[serde(default)]
    pub default_model: Option<String>,
}

/// Compact multi-host, multi-project, and ready-agent snapshot for Bot Coordinators.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct WorkspaceTopologySnapshot {
    pub generated_at: String,
    #[serde(default)]
    pub hosts: Vec<WorkspaceTopologyHost>,
    #[serde(default)]
    pub projects: Vec<WorkspaceTopologyProject>,
    #[serde(default)]
    pub agents: Vec<WorkspaceTopologyAgent>,
}

/// Push event payloads emitted on `HostEventBus` for Bot v2 & Group v2 updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum BotHostEvent {
    #[serde(rename_all = "camelCase")]
    BotChanged { bot_id: String },
    #[serde(rename_all = "camelCase")]
    BotDeleted { bot_id: String },
    #[serde(rename_all = "camelCase")]
    BotHomeFileChanged {
        bot_id: String,
        relative_path: String,
    },
    #[serde(rename_all = "camelCase")]
    BotItemChanged {
        bot_id: String,
        group_id: Option<String>,
        item_id: String,
        status: BotItemStatus,
        #[ts(type = "number")]
        version: i64,
    },
    #[serde(rename_all = "camelCase")]
    BotWorkerUpdated {
        bot_id: String,
        item_id: String,
        worker_run_id: String,
        status: BotWorkerStatus,
        progress_phase: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    BotConnectorOfferEmitted {
        offer: BotConnectorOffer,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional = nullable)]
        group_id: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    BotConnectorBindingsChanged {
        owner_kind: ConnectorOwnerKind,
        owner_id: String,
    },
    #[serde(rename_all = "camelCase")]
    BotGoogleSetupUpdated {
        bot_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional = nullable)]
        group_id: Option<String>,
        run_id: Option<String>,
        #[ts(type = "number")]
        revision: u64,
    },
    #[serde(rename_all = "camelCase")]
    BotMemoryTidyUpdated {
        bot_id: String,
        run_id: String,
        status: MemoryTidyRunStatus,
    },
    #[serde(rename_all = "camelCase")]
    GroupSpaceChanged { group_id: String },
    #[serde(rename_all = "camelCase")]
    InternalWakeFailed {
        bot_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional = nullable)]
        group_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional = nullable)]
        conversation_id: Option<String>,
        event_kind: String,
        reason: String,
        retryable: bool,
    },
}

/// Result returned by `bot_v2.chat_ensure`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotChatEnsureResult {
    pub bot_id: String,
    pub conversation_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
}

/// Result returned by `bot_v2.chat_send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotChatSendResult {
    pub bot_id: String,
    pub conversation_id: String,
    pub turn_id: String,
}

/// Summary of a historical or active Coordinator conversation for a Bot (`bot_v2.chat_list_sessions`)
/// or a GroupSpace chat session (`group_v2.chat_list_sessions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotChatSessionSummary {
    pub conversation_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub status: Option<String>,
    pub is_active: bool,
    #[serde(default)]
    pub is_primary: bool,
    pub created_at: String,
    pub updated_at: String,
    #[ts(type = "number")]
    pub message_count: usize,
}

/// Result returned by `bot_v2.migration_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotMigrationStatusResult {
    pub needs_connector_inheritance_selection: bool,
    #[ts(type = "number")]
    pub migrated_bot_count: usize,
    #[ts(type = "number")]
    pub migrated_account_count: usize,
}

/// Single Bot Coordinator turn dispatched by `group_v2.chat_send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupChatDispatchedTurn {
    pub bot_id: String,
    pub conversation_id: String,
    pub turn_id: String,
}

/// Result returned by `group_v2.chat_send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupChatSendResult {
    pub group_id: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub message_id: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub routed_bot_ids: Vec<String>,
    #[serde(default)]
    pub dispatched_turns: Vec<GroupChatDispatchedTurn>,
}

/// Result returned by `group_v2.chat_new_session`, `group_v2.chat_switch_session`,
/// and `group_v2.chat_delete_session`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupChatSessionEnsureResult {
    pub group_id: String,
    pub session_id: String,
}

/// Persisted message record for a global `GroupSpace` (`group_chat_messages_v2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupChatMessageRecord {
    pub id: String,
    pub group_id: String,
    #[serde(default)]
    pub sender_name: Option<String>,
    pub content: String,
    #[serde(default)]
    pub routed_bot_ids: Vec<String>,
    #[serde(default)]
    pub dispatched_turns: Vec<GroupChatDispatchedTurn>,
    pub created_at: String,
    /// `true` when this group row represents a silent internal event wake (e.g. Google Setup,
    /// NeedsYou resolution, or Worker settlement) whose dispatched Bot reply renders directly
    /// in the group thread without showing a synthetic user bubble.
    #[serde(default)]
    pub is_internal_event: bool,
}

/// Sentinel `sender_name` persisted on `group_chat_messages_v2` rows created by silent
/// group-scoped internal event wakes.
pub const GROUP_INTERNAL_EVENT_SENDER: &str = "__dimo_internal_event__";

/// Result returned by `group_v2.charter_read` and `group_v2.charter_write`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupCharterContent {
    pub content: String,
    pub path: String,
}

/// Persisted inline connector offer surfaced by a Bot's `connector_offer` tool (`bot_v2.connector_offers_list`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotConnectorOfferRecord {
    pub offer_id: String,
    pub bot_id: String,
    pub connector_kind: ConnectorBindingKind,
    pub name: String,
    pub summary: String,
    #[serde(default)]
    #[ts(type = "Record<string, unknown> | null")]
    pub suggested_config: Option<serde_json::Value>,
    pub created_at: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub suggested_binding_id: Option<String>,
    #[serde(default)]
    pub suggested_account_id: Option<String>,
    #[serde(default)]
    pub suggested_allowed_tools: Vec<String>,
    #[serde(default)]
    pub inheritable_by_workers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub origin: Option<BotInteractionOrigin>,
}

/// Result returned by `bot_v2.connector_offer_decide`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct BotConnectorOfferDecisionResult {
    pub offer_id: String,
    pub bot_id: String,
    pub decision: String,
    #[serde(default)]
    pub binding: Option<BotConnectorBindingRecord>,
    #[serde(default)]
    pub needs_configuration: bool,
}

/// Per-member token usage summary strictly scoped to that member's isolated Group chat conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupMemberUsageSummary {
    pub bot_id: String,
    pub bot_name: String,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[ts(type = "number")]
    pub input_tokens: u64,
    #[ts(type = "number")]
    pub output_tokens: u64,
    #[ts(type = "number")]
    pub total_tokens: u64,
    #[serde(default)]
    #[ts(type = "number")]
    pub cache_read_tokens: u64,
    #[serde(default)]
    #[ts(type = "number")]
    pub cache_write_tokens: u64,
    #[serde(default)]
    #[ts(type = "number")]
    pub turn_count: u64,
}

/// Aggregated token usage summary for a `GroupSpace` (`group_v2.usage_summary`), strictly isolated
/// from each member Bot's 1-on-1 DM Coordinator conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupUsageSummary {
    pub group_id: String,
    #[ts(type = "number")]
    pub total_input_tokens: u64,
    #[ts(type = "number")]
    pub total_output_tokens: u64,
    #[ts(type = "number")]
    pub total_tokens: u64,
    #[serde(default)]
    pub members: Vec<GroupMemberUsageSummary>,
}

/// Lifecycle state of a local loopback OAuth flow for a Bot connector (`google`, `slack`, `linear`, `github`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, rename_all = "snake_case")]
pub enum ConnectorOAuthSessionStatus {
    Pending,
    Completed,
    Failed,
    Expired,
}

/// Request payload for `bot_v2.connector_setup_start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorSetupStartRequest {
    pub bot_id: String,
    pub provider: String,
    #[serde(default)]
    #[ts(optional)]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub origin: Option<BotInteractionOrigin>,
}

/// Response returned by `bot_v2.connector_setup_start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorSetupStartResponse {
    pub offer: BotConnectorOfferRecord,
    pub redirect_uri: String,
}

/// Request payload for `bot_v2.connector_oauth_start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorOAuthStartRequest {
    pub bot_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub offer_id: Option<String>,
    pub provider: String,
    pub client_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub selected_services: Vec<String>,
    #[serde(default)]
    #[ts(optional)]
    pub inheritable_by_workers: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub custom_redirect_uri: Option<String>,
}

/// Response returned by `bot_v2.connector_oauth_start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorOAuthStartResponse {
    pub session_id: String,
    pub provider: String,
    pub authorize_url: String,
    pub redirect_uri: String,
    pub expires_at: String,
}

/// Response returned by `bot_v2.connector_oauth_status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorOAuthStatusResponse {
    pub session_id: String,
    pub provider: String,
    pub status: ConnectorOAuthSessionStatus,
    #[serde(default)]
    pub account_label: Option<String>,
    #[serde(default)]
    pub binding: Option<BotConnectorBindingRecord>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Request payload for `bot_v2.connector_token_connect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorTokenConnectRequest {
    pub bot_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub offer_id: Option<String>,
    pub provider: String,
    pub token: String,
    #[serde(default)]
    pub selected_services: Vec<String>,
    #[serde(default)]
    #[ts(optional)]
    pub inheritable_by_workers: Option<bool>,
}

/// Response returned by `bot_v2.connector_token_connect`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorTokenConnectResponse {
    pub provider: String,
    pub account_label: String,
    pub binding: BotConnectorBindingRecord,
}

/// Request payload for `bot_v2.connector_provider_probe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorProviderProbeRequest {
    pub bot_id: String,
    pub provider: String,
}

/// Host readiness probe for Orca-aligned zero-secret connector flows (`github`, `linear`, `slack`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorProviderProbeResponse {
    pub provider: String,
    /// True when the local `gh` CLI binary is available (GitHub).
    pub gh_cli_installed: bool,
    /// Detected local CLI/env authenticated account label (e.g. `@octocat` from `gh auth token`).
    #[serde(default)]
    pub detected_account_label: Option<String>,
    /// True when an existing active Host Vault connector account for this provider can be reused in 1 click.
    #[serde(default)]
    pub reusable_account_id: Option<String>,
    #[serde(default)]
    pub reusable_account_label: Option<String>,
    /// True when Host Vault already holds a rotated Slack App Configuration refresh token (`xoxe-1-...`).
    pub has_saved_slack_config_token: bool,
    /// True when the provider supports zero-config 1-click OAuth 2.1 DCR + PKCE (Linear).
    pub supports_auto_oauth: bool,
    /// Current bot's connected account label for this provider, if already bound.
    #[serde(default)]
    pub bot_connected_label: Option<String>,
}

/// Request payload for `bot_v2.connector_quick_connect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorQuickConnectRequest {
    pub bot_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub offer_id: Option<String>,
    pub provider: String,
    /// Action: `"reuse_account"` | `"github_gh_cli"` | `"github_device_login"` | `"linear_auto_oauth"` | `"slack_manifest_oauth"`.
    pub action: String,
    #[serde(default)]
    #[ts(optional)]
    pub config_token: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub selected_services: Vec<String>,
    #[serde(default)]
    #[ts(optional)]
    pub inheritable_by_workers: Option<bool>,
}

/// Response returned by `bot_v2.connector_quick_connect`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct ConnectorQuickConnectResponse {
    pub provider: String,
    /// `"completed"` | `"pending_browser"` | `"pending_device"` | `"error"`.
    pub status: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub authorize_url: Option<String>,
    #[serde(default)]
    pub user_code: Option<String>,
    #[serde(default)]
    pub account_label: Option<String>,
    #[serde(default)]
    pub binding: Option<BotConnectorBindingRecord>,
    #[serde(default)]
    pub error_code: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// Setup mode chosen by the owner for Orca-aligned Google connector setup.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleSetupMode {
    #[default]
    Unchosen,
    DoItForMe,
    GuideHere,
    GuideBrowser,
}

impl GoogleSetupMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unchosen => "unchosen",
            Self::DoItForMe => "do-it-for-me",
            Self::GuideHere => "guide-here",
            Self::GuideBrowser => "guide-browser",
        }
    }
}

impl FromStr for GoogleSetupMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "unchosen" => Ok(Self::Unchosen),
            "do-it-for-me" | "do_it_for_me" | "assist" => Ok(Self::DoItForMe),
            "guide-here" | "guide_here" | "guide_in_app" => Ok(Self::GuideHere),
            "guide-browser" | "guide_browser" | "guide_external" => Ok(Self::GuideBrowser),
            other => Err(format!("invalid google setup mode: {other}")),
        }
    }
}

/// Overall run lifecycle state for a persisted `GoogleSetupRun`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleSetupRunState {
    #[default]
    Running,
    Done,
    Failed,
    Cancelled,
}

/// Ordered 8 steps of the Orca-aligned Google Cloud + OAuth setup workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleSetupStep {
    Account,
    Project,
    Apis,
    Branding,
    Links,
    Publish,
    Client,
    Connect,
}

impl GoogleSetupStep {
    pub const ALL: [Self; 8] = [
        Self::Account,
        Self::Project,
        Self::Apis,
        Self::Branding,
        Self::Links,
        Self::Publish,
        Self::Client,
        Self::Connect,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Project => "project",
            Self::Apis => "apis",
            Self::Branding => "branding",
            Self::Links => "links",
            Self::Publish => "publish",
            Self::Client => "client",
            Self::Connect => "connect",
        }
    }
}

impl FromStr for GoogleSetupStep {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "account" => Ok(Self::Account),
            "project" => Ok(Self::Project),
            "apis" => Ok(Self::Apis),
            "branding" => Ok(Self::Branding),
            "links" => Ok(Self::Links),
            "publish" => Ok(Self::Publish),
            "client" => Ok(Self::Client),
            "connect" => Ok(Self::Connect),
            other => Err(format!("invalid google setup step: {other}")),
        }
    }
}

/// Status of an individual step within a `GoogleSetupRun`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleSetupStepStatus {
    #[default]
    Pending,
    Active,
    NeedsUser,
    Done,
    Skipped,
    Failed,
}

impl FromStr for GoogleSetupStepStatus {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pending" => Ok(Self::Pending),
            "active" => Ok(Self::Active),
            "needs-user" | "needs_user" => Ok(Self::NeedsUser),
            "done" => Ok(Self::Done),
            "skipped" => Ok(Self::Skipped),
            "failed" => Ok(Self::Failed),
            other => Err(format!("invalid google setup step status: {other}")),
        }
    }
}

/// Actor who completed or owns a Google setup step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleSetupActor {
    Bot,
    Owner,
}

/// Personal (`@gmail.com`/`@googlemail.com`) vs Workspace (`work`) Google account classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleAccountKind {
    Personal,
    Work,
}

impl FromStr for GoogleAccountKind {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "personal" => Ok(Self::Personal),
            "work" | "workspace" | "internal" => Ok(Self::Work),
            other => Err(format!("invalid google account kind: {other}")),
        }
    }
}

/// Canonical 7 card kinds emitted chronologically into the Bot chat timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleSetupCardKind {
    Path,
    Account,
    Services,
    Progress,
    Step,
    Connect,
    Connected,
}

/// Step state entry inside `GoogleSetupRunRecord`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupStepEntry {
    pub step: GoogleSetupStep,
    pub status: GoogleSetupStepStatus,
    #[serde(default)]
    pub by: Option<GoogleSetupActor>,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// Signed-in Google account option detected during step 1 (`account`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupAccountOption {
    pub email: String,
    #[serde(default)]
    pub kind: Option<GoogleAccountKind>,
}

/// Owner answer recorded for a setup card (`path`, `account`, `services`, `step:<name>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupAnswerRecord {
    #[serde(default)]
    pub values: Vec<String>,
    pub at: String,
}

/// Ordered timeline card emitted as part of a `GoogleSetupRun`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupCardEntry {
    pub card_id: String,
    pub run_id: String,
    pub kind: GoogleSetupCardKind,
    #[serde(default)]
    pub step: Option<GoogleSetupStep>,
    pub copy: u32,
    pub created_at: String,
}

/// Live readiness probe state for a single Google API service (`gmail`, `calendar`, `drive`, `docs`, `sheets`, `contacts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleServiceReadinessState {
    Ready,
    NotEnabled,
    NeedsPermission,
    AdminBlocked,
    SignedOut,
    CheckFailed,
}

/// Readiness probe outcome for an individual Google service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleServiceReadiness {
    pub service: String,
    pub state: GoogleServiceReadinessState,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub enable_url: Option<String>,
}

/// All 12 Orca-aligned Google setup blocker classifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleSetupBlockerKind {
    Stopped,
    Paused,
    NeedsUser,
    NoKey,
    KeyGone,
    KeyOtherProject,
    OtherAccount,
    SignedOut,
    NeedsPermission,
    ApiOff,
    AdminBlocked,
    CheckFailed,
}

/// Owner recovery actions surfaced inside Blocker panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export, rename_all = "kebab-case")]
pub enum GoogleSetupBlockerActionKind {
    Resume,
    StartOver,
    RedoClient,
    ImportKey,
    KeepAccount,
    SignInWanted,
    SignInAgain,
    AllowServices,
    ContinueWithout,
    OpenApi,
    Recheck,
    CopyAdmin,
}

/// Derived blocker state with actionable recovery metadata for the UI & Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupBlocker {
    pub kind: GoogleSetupBlockerKind,
    #[serde(default)]
    pub step: Option<GoogleSetupStep>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub signed_in_email: Option<String>,
    #[serde(default)]
    pub wanted_email: Option<String>,
    #[serde(default)]
    pub missing_services: Vec<String>,
    #[serde(default)]
    pub disabled_apis: Vec<String>,
    #[serde(default)]
    pub enable_url: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub actions: Vec<GoogleSetupBlockerActionKind>,
}

/// Host-authoritative persisted state for a Bot's Google guided setup run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupRunRecord {
    pub id: String,
    pub bot_id: String,
    #[serde(default)]
    pub offer_id: Option<String>,
    pub state: GoogleSetupRunState,
    pub mode: GoogleSetupMode,
    #[serde(default)]
    pub person_step: Option<GoogleSetupStep>,
    pub steps: Vec<GoogleSetupStepEntry>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub accounts: Vec<GoogleSetupAccountOption>,
    #[serde(default)]
    pub kind: Option<GoogleAccountKind>,
    #[serde(default)]
    pub services: Vec<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub browser_page_id: Option<String>,
    pub has_client_key: bool,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_project_id: Option<String>,
    pub key_missed: bool,
    #[serde(default)]
    pub connected_email: Option<String>,
    #[serde(default)]
    pub readiness: Vec<GoogleServiceReadiness>,
    #[serde(default)]
    pub answers: std::collections::BTreeMap<String, GoogleSetupAnswerRecord>,
    #[serde(default)]
    pub cards: Vec<GoogleSetupCardEntry>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[ts(type = "number")]
    pub revision: u64,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub origin: Option<BotInteractionOrigin>,
}

/// Aggregated active inline interactive cards belonging to a `GroupSpace`
/// (`group_v2.interactive_cards_list`), avoiding N+1 per-member polling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GroupInteractiveCardsSnapshot {
    pub group_id: String,
    #[serde(default)]
    pub offers: Vec<BotConnectorOfferRecord>,
    #[serde(default)]
    pub google_setup_snapshots: Vec<GoogleSetupSnapshot>,
    #[serde(default)]
    pub needs_you_items: Vec<BotItemRecord>,
}

/// Aggregate Google setup snapshot returned to the UI and Bot MCP tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupSnapshot {
    pub bot_id: String,
    #[serde(default)]
    pub run: Option<GoogleSetupRunRecord>,
    #[serde(default)]
    pub blocker: Option<GoogleSetupBlocker>,
    pub has_host_client: bool,
    #[serde(default)]
    pub host_client_project_id: Option<String>,
    #[serde(default)]
    pub host_connected_email: Option<String>,
    #[serde(default)]
    pub bot_connected_email: Option<String>,
    #[serde(default)]
    pub bot_connected_services: Vec<String>,
    pub redirect_uri: String,
}

/// Request payload for `bot_v2.google_setup_start`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupStartRequest {
    pub bot_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub offer_id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub new_app: Option<bool>,
    #[serde(default)]
    #[ts(optional)]
    pub services: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub origin: Option<BotInteractionOrigin>,
}

/// Request payload for `bot_v2.google_setup_answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupAnswerRequest {
    pub bot_id: String,
    pub card: String,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    #[ts(optional)]
    pub step: Option<GoogleSetupStep>,
}

/// Request payload for `bot_v2.google_setup_stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupStopRequest {
    pub bot_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub run_id: Option<String>,
}

/// Request payload for `bot_v2.google_setup_import_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupImportKeyRequest {
    pub bot_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub json_text: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub scan_downloads: Option<bool>,
}

/// Response returned by `bot_v2.google_setup_import_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupImportKeyResponse {
    pub imported: bool,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    pub snapshot: GoogleSetupSnapshot,
}

/// Request payload for `bot_v2.google_setup_start_oauth`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, rename_all = "camelCase")]
pub struct GoogleSetupStartOAuthRequest {
    pub bot_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub services: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub login_hint: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub offer_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_bot_item_request_distinguishes_absent_null_and_value() {
        let req: UpdateBotItemRequest = serde_json::from_str(
            r#"{
                "itemId": "item_1",
                "expectedVersion": 2,
                "needsYouReason": null,
                "waitingUntil": "2026-12-01T00:00:00Z"
            }"#,
        )
        .expect("deserialize UpdateBotItemRequest");

        assert_eq!(req.needs_you_reason, Some(None));
        assert_eq!(req.needs_you_payload, None);
        assert_eq!(
            req.waiting_until,
            Some(Some("2026-12-01T00:00:00Z".to_string()))
        );
        assert_eq!(req.waiting_event_topic, None);
    }

    #[test]
    fn create_bot_request_defaults_skip_bootstrap_greeting_and_supports_opt_out() {
        let default_req: CreateBotRequest =
            serde_json::from_str(r#"{"name": "Greeting Bot"}"#).expect("deserialize default");
        assert!(!default_req.skip_bootstrap_greeting);

        let opt_out: CreateBotRequest = serde_json::from_str(
            r#"{"name": "Quiet Bot", "skipBootstrapGreeting": true}"#,
        )
        .expect("deserialize opt-out");
        assert!(opt_out.skip_bootstrap_greeting);
    }

    #[test]
    fn bot_worker_completion_wake_roundtrips_all_variants_and_aliases() {
        assert_eq!(
            serde_json::from_str::<BotWorkerCompletionWake>(r#""always""#).unwrap(),
            BotWorkerCompletionWake::Always
        );
        assert_eq!(
            serde_json::from_str::<BotWorkerCompletionWake>(r#""settled_only""#).unwrap(),
            BotWorkerCompletionWake::SettledOnly
        );
        assert_eq!(
            serde_json::from_str::<BotWorkerCompletionWake>(r#""batch_only""#).unwrap(),
            BotWorkerCompletionWake::SettledOnly
        );
        assert_eq!(
            serde_json::from_str::<BotWorkerCompletionWake>(r#""silent""#).unwrap(),
            BotWorkerCompletionWake::Silent
        );
        assert_eq!(
            BotWorkerCompletionWake::from_str("batch_only").unwrap(),
            BotWorkerCompletionWake::SettledOnly
        );
        assert_eq!(BotWorkerCompletionWake::Silent.as_str(), "silent");
    }

    #[test]
    fn bot_interaction_origin_roundtrips_and_defaults_for_legacy_records() {
        let group_origin = BotInteractionOrigin::group_chat(
            "bot_1",
            "grp_1",
            Some("sess_1".to_string()),
            Some("conv_1".to_string()),
        );
        assert_eq!(group_origin.effective_group_id(), Some("grp_1"));
        let json = serde_json::to_value(&group_origin).expect("serialize origin");
        assert_eq!(json["kind"], "group_chat");
        assert_eq!(json["botId"], "bot_1");
        assert_eq!(json["groupId"], "grp_1");
        assert_eq!(json["groupSessionId"], "sess_1");
        assert_eq!(json["conversationId"], "conv_1");
        let parsed: BotInteractionOrigin = serde_json::from_value(json).expect("deserialize");
        assert_eq!(parsed, group_origin);

        let dm_origin = BotInteractionOrigin::bot_dm("bot_1", None);
        assert_eq!(dm_origin.effective_group_id(), None);

        let legacy_offer: BotConnectorOfferRecord = serde_json::from_value(serde_json::json!({
            "offerId": "off_1",
            "botId": "bot_1",
            "connectorKind": "mcp_server",
            "name": "Google",
            "summary": "Connect Google",
            "createdAt": "2026-12-08T00:00:00Z"
        }))
        .expect("legacy offer without origin must deserialize");
        assert_eq!(legacy_offer.origin, None);
    }
}
