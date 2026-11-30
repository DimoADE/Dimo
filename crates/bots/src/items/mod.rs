//! Persistent `BotItem` lifecycle and observable multi-Worker orchestration traits (ADR-0094).

pub mod item_service;
pub mod orchestrator;
pub mod runtime_adapter;
#[cfg(test)]
mod tests;

use api_types::bot_v2::{
    BotItemRecord, BotItemStatus, BotWorkerRunRecord, CreateBotItemRequest, DispatchWorkerRequest,
    ResolveNeedsYouRequest, UpdateBotItemRequest, WorkspaceTopologySnapshot,
};
use async_trait::async_trait;
pub use item_service::{SqliteBotItemService, validate_item_status_transition};
pub use orchestrator::{
    DefaultBotWorkerOrchestrator, WorkerBatchDispatchOutcome, load_worker_connector_grants,
    persist_worker_connector_grants,
};
pub use runtime_adapter::{
    InMemoryWorkerExecutionAdapter, RecordedCancelCall, RecordedPromoteCall, RecordedSteerCall,
    WorkerExecutionAdapter, WorkerLaunchHandle, WorkerLaunchSpec, WorkerRespondOutcome,
};
use serde::{Deserialize, Serialize};

use crate::error::BotResult;

/// Query filter for listing `BotItem` records.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotItemListQuery {
    pub bot_id: String,
    #[serde(default)]
    pub status: Option<BotItemStatus>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Live inspection view returned by `worker_inspect` / `bot_v2.worker_inspect`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerInspectionSnapshot {
    pub worker: BotWorkerRunRecord,
    #[serde(default)]
    pub recent_turn_summaries: Vec<String>,
    #[serde(default)]
    pub pending_question: Option<serde_json::Value>,
}

/// Receipt returned when promoting a Worker's worktree & conversation into a user workspace thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerHandOverResult {
    pub worker: BotWorkerRunRecord,
    pub promoted_conversation_id: String,
    #[serde(default)]
    pub worktree_path: Option<String>,
}

/// Manages persistent `BotItem` state with optimistic locking (`expected_version`).
#[async_trait]
pub trait BotItemService: Send + Sync {
    async fn list_items(&self, query: BotItemListQuery) -> BotResult<Vec<BotItemRecord>>;

    async fn get_item(&self, item_id: &str) -> BotResult<BotItemRecord>;

    async fn create_item(&self, request: CreateBotItemRequest) -> BotResult<BotItemRecord>;

    async fn update_item(&self, request: UpdateBotItemRequest) -> BotResult<BotItemRecord>;

    async fn resolve_needs_you(&self, request: ResolveNeedsYouRequest) -> BotResult<BotItemRecord>;
}

/// Coordinates observable 1:N Worker execution across local worktrees and paired remote hosts.
#[async_trait]
pub trait BotWorkerOrchestrator: Send + Sync {
    async fn dispatch_worker(
        &self,
        request: DispatchWorkerRequest,
    ) -> BotResult<BotWorkerRunRecord>;

    async fn dispatch_worker_batch(
        &self,
        requests: Vec<DispatchWorkerRequest>,
    ) -> BotResult<Vec<BotWorkerRunRecord>>;

    async fn inspect_worker(&self, worker_run_id: &str) -> BotResult<WorkerInspectionSnapshot>;

    async fn list_item_workers(&self, item_id: &str) -> BotResult<Vec<BotWorkerRunRecord>>;

    async fn steer_worker(
        &self,
        worker_run_id: &str,
        instruction: &str,
    ) -> BotResult<BotWorkerRunRecord>;

    async fn respond_worker(
        &self,
        worker_run_id: &str,
        response: serde_json::Value,
    ) -> BotResult<BotWorkerRunRecord>;

    async fn cancel_worker(
        &self,
        worker_run_id: &str,
        reason: Option<&str>,
    ) -> BotResult<BotWorkerRunRecord>;

    async fn hand_over_worker(&self, worker_run_id: &str) -> BotResult<WorkerHandOverResult>;

    async fn workspace_topology(&self) -> BotResult<WorkspaceTopologySnapshot>;
}
