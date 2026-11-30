//! Idempotent migration contract from legacy workspace-scoped collaboration spaces /
//! bot seats into Bot v2 global `Bot Home` and `GroupSpace` entities (ADR-0093).

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::BotResult;

/// Summary produced by a dry-run or live Bot v2 migration pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotV2MigrationReport {
    pub dry_run: bool,
    pub migrated_bots: usize,
    pub skipped_bots: usize,
    pub migrated_groups: usize,
    pub skipped_groups: usize,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Migrates legacy `collaboration_spaces` / `~/.dimo/spaces/direct_<id>/` assets into
/// canonical Bot v2 `Bot Home` and `Group Home` layouts without data loss.
#[async_trait]
pub trait BotV2Migrator: Send + Sync {
    async fn dry_run(&self) -> BotResult<BotV2MigrationReport>;

    async fn migrate_legacy_bots_and_groups(&self) -> BotResult<BotV2MigrationReport>;
}
