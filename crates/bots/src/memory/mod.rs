//! Guarded four-tier memory, `builtin:memory-tidy-up`, built-in automations,
//! and live turn-context diff injection contracts (ADR-0096).

use api_types::bot_v2::{
    BotAutomationRecord, BotMemorySnapshot, MemoryReaddGuardEntry, MemoryTidyRunRecord,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::BotResult;

pub const MEMORY_SOFT_LINE_CAP: usize = 80;
pub const MEMORY_HARD_LINE_CAP: usize = 120;
pub const MEMORY_TIDY_MAX_LOSS_RATIO: f64 = 0.25;
pub const READD_GUARD_TTL_DAYS: i64 = 14;
pub const UNDO_SNAPSHOT_RETENTION: usize = 30;
pub const LOOK_AROUND_MAX_CONSECUTIVE_FAILURES: u32 = 3;

pub const UNTRUSTED_MEMORY_OPEN_TAG: &str = "<untrusted_memory_data>";
pub const UNTRUSTED_MEMORY_CLOSE_TAG: &str = "</untrusted_memory_data>";

/// Manual or scheduled trigger for `builtin:memory-tidy-up`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryTidyTriggerRequest {
    pub bot_id: String,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub model_override: Option<String>,
}

/// Patch payload for `bot_v2.automation_update`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateBotAutomationPatch {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub schedule: Option<Option<String>>,
    #[serde(default)]
    pub model_id: Option<Option<String>>,
    #[serde(default)]
    pub config_json: Option<serde_json::Value>,
}

/// Compact `<bot_context_delta>` payload injected on turn 2+ when Bot Home files change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnContextDelta {
    pub bot_id: String,
    pub changed_sections: Vec<String>,
    pub rendered_xml: String,
    pub state_hash: String,
}

/// Manages Bot four-tier memory inspection, guarded tidy-up runs, undo snapshots,
/// 14-day Re-add Guard, built-in automations, and live turn-context deltas.
#[async_trait]
pub trait BotMemoryService: Send + Sync {
    async fn get_memory_snapshot(&self, bot_id: &str) -> BotResult<BotMemorySnapshot>;

    async fn trigger_tidy_up(
        &self,
        request: MemoryTidyTriggerRequest,
    ) -> BotResult<MemoryTidyRunRecord>;

    async fn list_tidy_history(
        &self,
        bot_id: &str,
        limit: usize,
    ) -> BotResult<Vec<MemoryTidyRunRecord>>;

    async fn undo_tidy_run(&self, bot_id: &str, run_id: &str) -> BotResult<MemoryTidyRunRecord>;

    async fn list_readd_guard_entries(&self, bot_id: &str) -> BotResult<Vec<MemoryReaddGuardEntry>>;

    async fn list_automations(&self, bot_id: &str) -> BotResult<Vec<BotAutomationRecord>>;

    async fn update_automation(
        &self,
        bot_id: &str,
        automation_id: &str,
        patch: UpdateBotAutomationPatch,
    ) -> BotResult<BotAutomationRecord>;

    async fn compute_turn_context_delta(
        &self,
        bot_id: &str,
    ) -> BotResult<Option<TurnContextDelta>>;
}
