//! File-first `Bot Home` (`~/.dimo/bots/<slug>/`) directory contract and service trait (ADR-0093).

use std::path::{Path, PathBuf};

use api_types::bot_v2::{
    BotHomeFileContent, BotHomeFileEntry, BotRecord, BotStatus, CreateBotRequest, UpdateBotRequest,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::BotResult;

pub const BOT_MANIFEST_FILE: &str = "bot.json";
pub const AGENTS_BOOTSTRAP_FILE: &str = "AGENTS.md";
pub const CLAUDE_BOOTSTRAP_FILE: &str = "CLAUDE.md";
pub const SOUL_FILE: &str = "SOUL.md";
pub const MEMORY_FILE: &str = "MEMORY.md";
pub const CONNECTORS_FILE: &str = "connectors.json";
pub const MEMORY_TOPICS_DIR: &str = "memory/topics";
pub const MEMORY_JOURNAL_DIR: &str = "memory/journal";
pub const MEMORY_ARCHIVE_FILE: &str = "memory/archive.md";
pub const MEMORY_READD_GUARD_FILE: &str = "memory/readd-guard.json";
pub const MEMORY_UNDO_DIR: &str = "memory/undo";
pub const SKILLS_DIR: &str = "skills";
pub const AUTOMATIONS_DIR: &str = "automations";
pub const ARTIFACTS_DIR: &str = "artifacts";
pub const COLLECTION_DIR: &str = "collection";
pub const RUNTIME_STATE_DIR: &str = ".dimo";
pub const HOST_MANAGED_BOOTSTRAP_MARKER: &str = "<!-- Managed by Dimo Host -->";
pub const BOT_MANIFEST_SCHEMA_VERSION: u32 = 2;

/// Declarative `bot.json` manifest synced between `Bot Home` and SQLite `bots`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotManifest {
    pub id: String,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub default_agent_id: Option<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    pub schema_version: u32,
}

/// Summary returned after exporting a secret-scanned `.dimo-bot.zip` bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotBundleExportResult {
    pub bot_id: String,
    pub archive_path: PathBuf,
    pub file_count: usize,
    pub sha256: String,
}

/// Request to import a `.dimo-bot.zip` archive as a global Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotBundleImportRequest {
    pub archive_path: PathBuf,
    #[serde(default)]
    pub override_slug: Option<String>,
    #[serde(default)]
    pub override_name: Option<String>,
}

/// Manages global Bot identity, canonical `Bot Home` directories, atomic path-safe I/O,
/// and secret-scanned `.dimo-bot.zip` bundle export/import.
#[async_trait]
pub trait BotHomeService: Send + Sync {
    async fn list_bots(&self, status: Option<BotStatus>) -> BotResult<Vec<BotRecord>>;

    async fn get_bot(&self, bot_id: &str) -> BotResult<BotRecord>;

    async fn get_bot_by_slug(&self, slug: &str) -> BotResult<BotRecord>;

    async fn create_bot(&self, request: CreateBotRequest) -> BotResult<BotRecord>;

    async fn update_bot(&self, bot_id: &str, request: UpdateBotRequest) -> BotResult<BotRecord>;

    async fn delete_bot(&self, bot_id: &str, delete_home_dir: bool) -> BotResult<bool>;

    async fn list_home_files(
        &self,
        bot_id: &str,
        subdir: Option<&str>,
    ) -> BotResult<Vec<BotHomeFileEntry>>;

    async fn read_home_file(
        &self,
        bot_id: &str,
        relative_path: &str,
    ) -> BotResult<BotHomeFileContent>;

    async fn write_home_file(
        &self,
        bot_id: &str,
        relative_path: &str,
        content: &str,
    ) -> BotResult<BotHomeFileContent>;

    async fn export_bundle(
        &self,
        bot_id: &str,
        dest_zip_path: &Path,
    ) -> BotResult<BotBundleExportResult>;

    async fn import_bundle(&self, request: BotBundleImportRequest) -> BotResult<BotRecord>;
}
