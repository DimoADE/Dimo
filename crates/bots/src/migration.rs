//! Idempotent migration from legacy workspace-scoped collaboration spaces / bot seats
//! and global MCP/IM connector credentials into Bot v2 global `Bot Home`, `Group Home`,
//! and Host Vault `connector_accounts` (ADR-0093, ADR-0095).

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use api_types::bot_v2::{ConnectorAccountStatus, ConnectorAuthKind, ConnectorOwnerKind};
use async_trait::async_trait;
use db::{
    bot_v2_migration::{
        MigrationEntityKind, get_migration_mapping, is_connector_inheritance_resolved,
        list_migration_mappings_by_kind, mark_connector_inheritance_resolved,
        mark_migration_run_completed, migrate_legacy_db_with_options, upsert_migration_mapping,
    },
    models::bot_v2::{BotConnectorBindingDb, BotDb, ConnectorAccountDb},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use services::vault::CredentialVault;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::{
    connectors::{BotConnectorService, DefaultBotConnectorService, SaveConnectorAccountInput},
    error::{BotError, BotResult},
    group::{
        GROUP_COLLECTION_DIR, GROUP_MANIFEST_FILE, GROUP_MANIFEST_SCHEMA_VERSION,
        GROUP_MEMORY_FILE, GROUP_MEMORY_TOPICS_DIR, GroupManifest, GroupMemberAssignment,
        default_groups_root,
        fs::{atomic_write_file, scaffold_group_home, sync_group_manifest},
    },
    home::{
        BOT_MANIFEST_SCHEMA_VERSION, BotManifest, COLLECTION_DIR, MEMORY_FILE, MEMORY_TOPICS_DIR,
        atomic_write_bytes, connector_summaries_from_manifest, default_bots_root,
        fs::ensure_canonical_scaffold, load_connectors_manifest, render_bootstrap_files,
        resolve_safe_path,
    },
};

/// Summary produced by a dry-run or live Bot v2 migration pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotV2MigrationReport {
    pub dry_run: bool,
    #[serde(default)]
    pub already_migrated: bool,
    pub migrated_bots: usize,
    pub skipped_bots: usize,
    pub migrated_groups: usize,
    pub skipped_groups: usize,
    #[serde(default)]
    pub migrated_connector_accounts: usize,
    #[serde(default)]
    pub skipped_connector_accounts: usize,
    #[serde(default)]
    pub copied_files: usize,
    #[serde(default)]
    pub needs_connector_inheritance_selection: bool,
    #[serde(default)]
    pub migrated_bot_ids: Vec<String>,
    #[serde(default)]
    pub migrated_group_ids: Vec<String>,
    #[serde(default)]
    pub migrated_connector_account_ids: Vec<String>,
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

/// Legacy global MCP/IM connector credential to migrate into Host Vault + `connector_accounts`.
///
/// `secret_payload` is stored exclusively inside [`CredentialVault`] and never persisted to
/// SQLite or `connectors.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyConnectorCredential {
    #[serde(default)]
    pub legacy_id: Option<String>,
    pub provider: String,
    pub label: String,
    #[serde(default)]
    pub auth_kind: ConnectorAuthKind,
    pub secret_payload: Value,
}

/// Configuration for [`DefaultBotV2Migrator`].
#[derive(Debug, Clone)]
pub struct BotV2MigrationConfig {
    pub legacy_spaces_root: PathBuf,
    pub bots_root: PathBuf,
    pub groups_root: PathBuf,
    pub legacy_connectors_config_path: Option<PathBuf>,
    pub legacy_connectors: Vec<LegacyConnectorCredential>,
}

impl BotV2MigrationConfig {
    pub fn new(
        legacy_spaces_root: impl Into<PathBuf>,
        bots_root: impl Into<PathBuf>,
        groups_root: impl Into<PathBuf>,
    ) -> Self {
        Self {
            legacy_spaces_root: legacy_spaces_root.into(),
            bots_root: bots_root.into(),
            groups_root: groups_root.into(),
            legacy_connectors_config_path: None,
            legacy_connectors: Vec::new(),
        }
    }

    pub fn default_paths() -> BotResult<Self> {
        Ok(Self::new(
            default_legacy_spaces_root()?,
            default_bots_root()?,
            default_groups_root(),
        ))
    }

    pub fn with_legacy_connectors(mut self, connectors: Vec<LegacyConnectorCredential>) -> Self {
        self.legacy_connectors = connectors;
        self
    }

    pub fn with_legacy_connectors_config_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.legacy_connectors_config_path = Some(path.into());
        self
    }
}

/// Returns the default legacy spaces root (`~/.dimo/spaces`).
pub fn default_legacy_spaces_root() -> BotResult<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| {
        BotError::Internal(anyhow::anyhow!(
            "unable to determine user home directory for `~/.dimo/spaces`"
        ))
    })?;
    Ok(home.join(".dimo").join("spaces"))
}

/// Concrete idempotent [`BotV2Migrator`] orchestrating SQLite migration
/// (`db::bot_v2_migration`), canonical Bot/Group Home filesystem scaffolding & asset copying,
/// Host-managed `AGENTS.md`/`CLAUDE.md` bootstrap regeneration, and Host Vault credential migration.
#[derive(Clone)]
pub struct DefaultBotV2Migrator {
    pool: SqlitePool,
    read_pool: SqlitePool,
    vault: Arc<dyn CredentialVault>,
    config: BotV2MigrationConfig,
}

impl DefaultBotV2Migrator {
    pub fn new(
        pool: SqlitePool,
        vault: Arc<dyn CredentialVault>,
        config: BotV2MigrationConfig,
    ) -> Self {
        Self {
            read_pool: pool.clone(),
            pool,
            vault,
            config,
        }
    }

    pub fn with_read_pool(mut self, read_pool: SqlitePool) -> Self {
        self.read_pool = read_pool;
        self
    }

    pub fn with_default_paths(
        pool: SqlitePool,
        vault: Arc<dyn CredentialVault>,
    ) -> BotResult<Self> {
        Ok(Self::new(
            pool,
            vault,
            BotV2MigrationConfig::default_paths()?,
        ))
    }

    pub fn with_legacy_connectors(mut self, connectors: Vec<LegacyConnectorCredential>) -> Self {
        self.config.legacy_connectors = connectors;
        self
    }

    pub fn with_legacy_connectors_config_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.config.legacy_connectors_config_path = Some(path.into());
        self
    }

    pub fn config(&self) -> &BotV2MigrationConfig {
        &self.config
    }

    /// Marks the one-time connector inheritance selection modal as completed or skipped.
    pub async fn mark_connector_inheritance_resolved(&self) -> BotResult<()> {
        mark_connector_inheritance_resolved(&self.pool)
            .await
            .map_err(BotError::from)
    }

    /// Returns `true` when migrated global connector accounts exist alongside Bots and the
    /// user has not yet assigned or dismissed connector inheritance.
    pub async fn needs_connector_inheritance_selection(&self) -> BotResult<bool> {
        compute_needs_connector_inheritance(&self.read_pool, 0, &[]).await
    }

    async fn collect_legacy_connectors(
        &self,
        warnings: &mut Vec<String>,
    ) -> BotResult<Vec<LegacyConnectorCredential>> {
        let mut combined = self.config.legacy_connectors.clone();
        if let Some(config_path) = &self.config.legacy_connectors_config_path
            && config_path.is_file()
        {
            match load_legacy_connectors_config_file(config_path) {
                Ok(parsed) => combined.extend(parsed),
                Err(err) => warnings.push(format!(
                    "failed to parse legacy connector config `{}`: {err}",
                    config_path.display()
                )),
            }
        }
        Ok(combined)
    }

    async fn run_pass(&self, dry_run: bool) -> BotResult<BotV2MigrationReport> {
        if !dry_run {
            fs::create_dir_all(&self.config.bots_root)?;
            fs::create_dir_all(&self.config.groups_root)?;
        }

        let db_report = migrate_legacy_db_with_options(
            &self.pool,
            &self.config.bots_root,
            &self.config.groups_root,
            dry_run,
            false,
        )
        .await?;

        let mut report = BotV2MigrationReport {
            dry_run,
            already_migrated: db_report.already_migrated,
            migrated_bots: db_report.migrated_bots,
            skipped_bots: db_report.skipped_bots,
            migrated_groups: db_report.migrated_groups,
            skipped_groups: db_report.skipped_groups,
            warnings: db_report.warnings,
            ..Default::default()
        };

        // 1. Filesystem migration for each Bot Home.
        for bot_entry in &db_report.bot_mappings {
            if bot_entry.newly_migrated {
                report.migrated_bot_ids.push(bot_entry.bot.id.clone());
            }
            if dry_run {
                continue;
            }
            let copied = migrate_bot_home_assets(
                &self.config.legacy_spaces_root,
                bot_entry,
                &mut report.warnings,
            )?;
            report.copied_files += copied;
        }

        // 1b. Merge and clean up orphaned home directories left by previously duplicated legacy Bots.
        if !dry_run {
            for (dup_home, canonical_home) in &db_report.merged_bot_homes {
                let copied = merge_and_prune_duplicate_bot_home(
                    &self.config.bots_root,
                    Path::new(dup_home),
                    Path::new(canonical_home),
                    &mut report.warnings,
                );
                report.copied_files += copied;
            }
        }

        // 2. Filesystem migration for each Group Home.
        for group_entry in &db_report.group_mappings {
            if group_entry.newly_migrated {
                report.migrated_group_ids.push(group_entry.group.id.clone());
            }
            if dry_run {
                continue;
            }
            let copied = migrate_group_home_assets(
                &self.config.legacy_spaces_root,
                &self.config.groups_root,
                group_entry,
                &mut report.warnings,
            )?;
            report.copied_files += copied;
        }

        // 3. Migrate legacy global MCP/IM connector credentials into Vault + connector_accounts.
        let legacy_connectors = self.collect_legacy_connectors(&mut report.warnings).await?;
        let connector_service =
            DefaultBotConnectorService::new(self.pool.clone(), self.vault.clone());
        let has_connector_accounts_table =
            sqlite_table_exists(&self.pool, "connector_accounts").await?;
        let mut seen_legacy_keys = HashSet::new();

        for cred in legacy_connectors {
            let provider = cred.provider.trim();
            let label = cred.label.trim();
            if provider.is_empty() || label.is_empty() {
                report.warnings.push(
                    "skipped legacy connector credential with empty provider or label".to_string(),
                );
                continue;
            }

            let legacy_key = cred
                .legacy_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "{}:{}",
                        provider.to_ascii_lowercase(),
                        label.to_ascii_lowercase()
                    )
                });
            if !seen_legacy_keys.insert(legacy_key.clone()) {
                continue;
            }

            let account_id = deterministic_connector_account_id(&legacy_key);
            let existing_mapping = get_migration_mapping(
                &self.pool,
                MigrationEntityKind::ConnectorAccount,
                &legacy_key,
            )
            .await?;
            let existing_account = if has_connector_accounts_table {
                match &existing_mapping {
                    Some(mapping) => {
                        ConnectorAccountDb::get_by_id(&self.pool, &mapping.v2_id).await?
                    }
                    None => ConnectorAccountDb::get_by_id(&self.pool, &account_id).await?,
                }
            } else {
                None
            };

            if let Some(existing) = existing_account {
                if !dry_run && existing_mapping.is_none() {
                    upsert_migration_mapping(
                        &self.pool,
                        MigrationEntityKind::ConnectorAccount,
                        &legacy_key,
                        &existing.id,
                        None,
                        &json!({
                            "provider": existing.provider,
                            "label": existing.label,
                        }),
                    )
                    .await?;
                }
                report.skipped_connector_accounts += 1;
                continue;
            }

            if !dry_run {
                let saved = connector_service
                    .save_account(SaveConnectorAccountInput {
                        id: Some(account_id.clone()),
                        provider: provider.to_string(),
                        label: label.to_string(),
                        auth_kind: cred.auth_kind,
                        status: ConnectorAccountStatus::Active,
                        secret_payload: Some(cred.secret_payload),
                    })
                    .await?;
                upsert_migration_mapping(
                    &self.pool,
                    MigrationEntityKind::ConnectorAccount,
                    &legacy_key,
                    &saved.id,
                    None,
                    &json!({
                        "provider": saved.provider,
                        "label": saved.label,
                    }),
                )
                .await?;
                report.migrated_connector_account_ids.push(saved.id);
            } else {
                report.migrated_connector_account_ids.push(account_id);
            }
            report.migrated_connector_accounts += 1;
        }

        if report.migrated_connector_accounts > 0 {
            report.already_migrated = false;
        }

        let projected_new_bots = if dry_run { report.migrated_bots } else { 0 };
        let projected_new_account_ids: &[String] = if dry_run {
            &report.migrated_connector_account_ids
        } else {
            &[]
        };
        report.needs_connector_inheritance_selection = compute_needs_connector_inheritance(
            &self.pool,
            projected_new_bots,
            projected_new_account_ids,
        )
        .await?;

        if !dry_run {
            // Only mark the migration run completed after DB, filesystem, and Vault steps all succeed.
            mark_migration_run_completed(
                &self.pool,
                &json!({
                    "totalBots": db_report.bot_mappings.len(),
                    "totalGroups": db_report.group_mappings.len(),
                    "lastRunMigratedBots": report.migrated_bots,
                    "lastRunMigratedGroups": report.migrated_groups,
                    "lastRunMigratedConnectorAccounts": report.migrated_connector_accounts,
                    "preservedConversationLinks": db_report.preserved_conversation_links,
                }),
            )
            .await?;
        }

        Ok(report)
    }
}

#[async_trait]
impl BotV2Migrator for DefaultBotV2Migrator {
    async fn dry_run(&self) -> BotResult<BotV2MigrationReport> {
        self.run_pass(true).await
    }

    async fn migrate_legacy_bots_and_groups(&self) -> BotResult<BotV2MigrationReport> {
        self.run_pass(false).await
    }
}

/// Parses a legacy global MCP/IM connector configuration JSON document into secret-bearing
/// [`LegacyConnectorCredential`] entries ready for Vault migration.
pub fn parse_legacy_connectors_config(raw_json: &str) -> BotResult<Vec<LegacyConnectorCredential>> {
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let root: Value = serde_json::from_str(trimmed)?;

    if root.is_array() {
        let items: Vec<LegacyConnectorCredential> = serde_json::from_value(root)?;
        return Ok(items);
    }

    let Some(obj) = root.as_object() else {
        return Ok(Vec::new());
    };

    let mut out = Vec::new();

    // Shape 1: `{ "connectors": [...] }`
    if let Some(connectors) = obj.get("connectors").and_then(Value::as_array) {
        for item in connectors {
            if let Ok(parsed) = serde_json::from_value::<LegacyConnectorCredential>(item.clone()) {
                out.push(parsed);
                continue;
            }
            if let Some(cred) = parse_loose_connector_entry(item) {
                out.push(cred);
            }
        }
    }

    // Shape 2: `{ "mcpServers": { "<serverName>": { ... } } }`
    if let Some(mcp_servers) = obj.get("mcpServers").and_then(Value::as_object) {
        let mut names: Vec<&String> = mcp_servers.keys().collect();
        names.sort();
        for name in names {
            let Some(server_cfg) = mcp_servers.get(name).and_then(Value::as_object) else {
                continue;
            };
            if let Some((auth_kind, secret_payload)) = extract_mcp_secret_payload(server_cfg) {
                let provider = server_cfg
                    .get("provider")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(name.as_str())
                    .to_string();
                let label = server_cfg
                    .get("label")
                    .or_else(|| server_cfg.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(name.as_str())
                    .to_string();
                out.push(LegacyConnectorCredential {
                    legacy_id: Some(format!("mcp:{name}")),
                    provider,
                    label,
                    auth_kind,
                    secret_payload,
                });
            }
        }
    }

    // Shape 3: `{ "imChannels": [...] }` or `{ "channels": [...] }`
    for key in ["imChannels", "channels"] {
        if let Some(channels) = obj.get(key).and_then(Value::as_array) {
            for (idx, channel) in channels.iter().enumerate() {
                let Some(map) = channel.as_object() else {
                    continue;
                };
                if let Some((auth_kind, secret_payload)) = extract_im_secret_payload(map) {
                    let provider = map
                        .get("platform")
                        .or_else(|| map.get("provider"))
                        .or_else(|| map.get("channelType"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("im")
                        .to_string();
                    let label = map
                        .get("label")
                        .or_else(|| map.get("name"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| format!("{provider} channel {}", idx + 1));
                    let legacy_id = map
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|id| format!("im:{id}"))
                        .unwrap_or_else(|| format!("im:{provider}:{label}"));
                    out.push(LegacyConnectorCredential {
                        legacy_id: Some(legacy_id),
                        provider,
                        label,
                        auth_kind,
                        secret_payload,
                    });
                }
            }
        }
    }

    Ok(out)
}

/// Reads and parses a legacy global connector config JSON file from disk.
pub fn load_legacy_connectors_config_file(
    path: &Path,
) -> BotResult<Vec<LegacyConnectorCredential>> {
    let raw = fs::read_to_string(path)?;
    parse_legacy_connectors_config(&raw)
}

fn parse_loose_connector_entry(item: &Value) -> Option<LegacyConnectorCredential> {
    let map = item.as_object()?;
    let provider = map.get("provider")?.as_str()?.trim();
    let label = map
        .get("label")
        .or_else(|| map.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(provider);
    let secret_payload = map
        .get("secretPayload")
        .or_else(|| map.get("secret"))
        .cloned()?;
    let auth_kind = map
        .get("authKind")
        .and_then(Value::as_str)
        .and_then(|raw| raw.parse::<ConnectorAuthKind>().ok())
        .unwrap_or(ConnectorAuthKind::ApiKey);
    let legacy_id = map
        .get("legacyId")
        .or_else(|| map.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Some(LegacyConnectorCredential {
        legacy_id,
        provider: provider.to_string(),
        label: label.to_string(),
        auth_kind,
        secret_payload,
    })
}

fn extract_mcp_secret_payload(cfg: &Map<String, Value>) -> Option<(ConnectorAuthKind, Value)> {
    let mut secret_map = Map::new();
    let mut auth_kind = ConnectorAuthKind::ApiKey;

    for key in [
        "apiKey",
        "api_key",
        "token",
        "bearerToken",
        "accessToken",
        "access_token",
    ] {
        if let Some(val) = cfg
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if key.contains("access") || key.contains("bearer") {
                auth_kind = ConnectorAuthKind::Oauth;
            }
            secret_map.insert(key.to_string(), Value::String(val.to_string()));
        }
    }

    if let Some(headers) = cfg.get("headers").and_then(Value::as_object) {
        let mut sensitive_headers = Map::new();
        for (k, v) in headers {
            let lower = k.to_ascii_lowercase();
            if lower == "authorization"
                || lower.contains("token")
                || lower.contains("key")
                || lower.contains("secret")
            {
                if lower == "authorization"
                    && v.as_str()
                        .is_some_and(|raw| raw.to_ascii_lowercase().starts_with("bearer "))
                {
                    auth_kind = ConnectorAuthKind::Oauth;
                }
                sensitive_headers.insert(k.clone(), v.clone());
            }
        }
        if !sensitive_headers.is_empty() {
            secret_map.insert("headers".to_string(), Value::Object(sensitive_headers));
        }
    }

    if let Some(env) = cfg.get("env").and_then(Value::as_object) {
        let mut sensitive_env = Map::new();
        for (k, v) in env {
            let upper = k.to_ascii_uppercase();
            if upper.contains("TOKEN")
                || upper.contains("SECRET")
                || upper.contains("KEY")
                || upper.contains("PASSWORD")
                || upper.contains("AUTH")
            {
                sensitive_env.insert(k.clone(), v.clone());
            }
        }
        if !sensitive_env.is_empty() {
            secret_map.insert("env".to_string(), Value::Object(sensitive_env));
        }
    }

    if secret_map.is_empty() {
        None
    } else {
        Some((auth_kind, Value::Object(secret_map)))
    }
}

fn extract_im_secret_payload(cfg: &Map<String, Value>) -> Option<(ConnectorAuthKind, Value)> {
    let mut secret_map = Map::new();
    let mut auth_kind = ConnectorAuthKind::AppSecret;

    for key in [
        "appId",
        "app_id",
        "appSecret",
        "app_secret",
        "botToken",
        "bot_token",
        "signingSecret",
        "signing_secret",
        "verificationToken",
        "webhookSecret",
        "token",
        "secret",
    ] {
        if let Some(val) = cfg
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if key == "botToken" || key == "bot_token" {
                auth_kind = ConnectorAuthKind::BotToken;
            }
            secret_map.insert(key.to_string(), Value::String(val.to_string()));
        }
    }

    let has_secret_field = secret_map.keys().any(|k| {
        let lower = k.to_ascii_lowercase();
        lower.contains("secret") || lower.contains("token")
    });
    if has_secret_field {
        Some((auth_kind, Value::Object(secret_map)))
    } else {
        None
    }
}

fn deterministic_connector_account_id(legacy_key: &str) -> String {
    Uuid::new_v5(
        &Uuid::NAMESPACE_OID,
        format!("bot-v2-legacy-connector:{legacy_key}").as_bytes(),
    )
    .to_string()
}

async fn sqlite_table_exists(pool: &SqlitePool, table_name: &str) -> BotResult<bool> {
    let exists: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1 LIMIT 1",
    )
    .bind(table_name)
    .fetch_optional(pool)
    .await
    .map_err(|err| BotError::Database(db::models::bot_v2::BotV2DbError::Sqlx(err)))?;
    Ok(exists.is_some())
}

async fn compute_needs_connector_inheritance(
    pool: &SqlitePool,
    projected_new_bots: usize,
    projected_new_account_ids: &[String],
) -> BotResult<bool> {
    if is_connector_inheritance_resolved(pool).await? {
        return Ok(false);
    }

    let existing_bots = BotDb::list(pool, None).await.unwrap_or_default();
    let total_bots = existing_bots.len() + projected_new_bots;
    if total_bots == 0 {
        return Ok(false);
    }

    let migrated_account_mappings =
        list_migration_mappings_by_kind(pool, MigrationEntityKind::ConnectorAccount).await?;
    let mut migrated_account_ids: HashSet<String> = migrated_account_mappings
        .into_iter()
        .map(|row| row.v2_id)
        .collect();
    for id in projected_new_account_ids {
        migrated_account_ids.insert(id.clone());
    }
    if migrated_account_ids.is_empty() {
        return Ok(false);
    }

    // If any Bot has already bound one of the migrated connector accounts, selection was acted on.
    if sqlite_table_exists(pool, "bot_connector_bindings").await? {
        for bot in &existing_bots {
            let bindings =
                BotConnectorBindingDb::list_by_owner(pool, ConnectorOwnerKind::Bot, &bot.id)
                    .await?;
            if bindings.iter().any(|binding| {
                binding
                    .account_id
                    .as_ref()
                    .is_some_and(|acc_id| migrated_account_ids.contains(acc_id))
            }) {
                return Ok(false);
            }
        }
    }

    Ok(true)
}

fn migrate_bot_home_assets(
    legacy_spaces_root: &Path,
    entry: &db::bot_v2_migration::MigratedBotRecord,
    warnings: &mut Vec<String>,
) -> BotResult<usize> {
    let home_dir = PathBuf::from(&entry.bot.home_path);
    let legacy_dir =
        find_legacy_direct_space_dir(legacy_spaces_root, &entry.legacy_direct_space_ids);

    let legacy_memory = legacy_dir
        .as_ref()
        .and_then(|dir| read_optional_utf8(&dir.join(MEMORY_FILE), warnings));

    let soul_markdown = entry
        .persona_prompt
        .as_deref()
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .map(|prompt| render_migrated_soul_markdown(&entry.bot.name, prompt));

    let manifest = BotManifest {
        id: entry.bot.id.clone(),
        slug: entry.bot.slug.clone(),
        name: entry.bot.name.clone(),
        default_agent_id: entry.bot.default_agent_id.clone(),
        default_model: entry.bot.default_model.clone(),
        schema_version: BOT_MANIFEST_SCHEMA_VERSION,
    };

    let existing_connector_summaries = load_connectors_manifest(&home_dir)
        .map(|m| connector_summaries_from_manifest(&m))
        .unwrap_or_default();

    // Preserves existing SOUL.md & MEMORY.md if already present; writes bot.json + scaffold.
    ensure_canonical_scaffold(
        &home_dir,
        &manifest,
        soul_markdown.as_deref(),
        legacy_memory.as_deref(),
        &existing_connector_summaries,
    )?;

    let mut copied_files = 0usize;
    if let Some(dir) = legacy_dir {
        if entry.newly_migrated && legacy_memory.is_some() {
            copied_files += 1;
        }
        copied_files +=
            copy_dir_tree_atomic_if_missing(&dir.join("topics"), &home_dir, MEMORY_TOPICS_DIR)?;
        copied_files += copy_dir_tree_atomic_if_missing(
            &dir.join(MEMORY_TOPICS_DIR),
            &home_dir,
            MEMORY_TOPICS_DIR,
        )?;
        copied_files +=
            copy_dir_tree_atomic_if_missing(&dir.join(COLLECTION_DIR), &home_dir, COLLECTION_DIR)?;
    }

    // Explicitly regenerate Host-managed AGENTS.md and CLAUDE.md idempotently.
    let refreshed_summaries = load_connectors_manifest(&home_dir)
        .map(|m| connector_summaries_from_manifest(&m))
        .unwrap_or_default();
    render_bootstrap_files(&home_dir, &manifest, &refreshed_summaries)?;

    Ok(copied_files)
}

fn merge_and_prune_duplicate_bot_home(
    bots_root: &Path,
    dup_home: &Path,
    canonical_home: &Path,
    warnings: &mut Vec<String>,
) -> usize {
    if dup_home == canonical_home || !dup_home.is_dir() {
        return 0;
    }
    let Ok(canon_root) = fs::canonicalize(bots_root) else {
        return 0;
    };
    let Ok(canon_dup) = fs::canonicalize(dup_home) else {
        return 0;
    };
    // Safety guard: never remove directories outside `bots_root`.
    if !canon_dup.starts_with(&canon_root) || canon_dup == canon_root {
        return 0;
    }

    let mut copied = 0usize;
    if canonical_home.is_dir() {
        for rel_dir in [
            MEMORY_TOPICS_DIR,
            COLLECTION_DIR,
            "artifacts",
            "automations",
            "skills",
        ] {
            match copy_dir_tree_atomic_if_missing(&dup_home.join(rel_dir), canonical_home, rel_dir)
            {
                Ok(n) => copied += n,
                Err(err) => warnings.push(format!(
                    "failed to merge `{}` from duplicate bot home `{}`: {err}",
                    rel_dir,
                    dup_home.display()
                )),
            }
        }
    }

    if let Err(err) = fs::remove_dir_all(&canon_dup) {
        warnings.push(format!(
            "failed to remove orphaned duplicate bot home `{}`: {err}",
            canon_dup.display()
        ));
    }

    copied
}

fn migrate_group_home_assets(
    legacy_spaces_root: &Path,
    groups_root: &Path,
    entry: &db::bot_v2_migration::MigratedGroupRecord,
    warnings: &mut Vec<String>,
) -> BotResult<usize> {
    let group_home = PathBuf::from(&entry.group.home_path);
    let mut members: Vec<GroupMemberAssignment> = entry
        .memberships
        .iter()
        .map(|m| GroupMemberAssignment {
            bot_id: m.bot_id.clone(),
            role: m.role,
        })
        .collect();
    members.sort_by(|a, b| a.bot_id.cmp(&b.bot_id));

    let manifest = GroupManifest {
        id: entry.group.id.clone(),
        slug: entry.group.slug.clone(),
        name: entry.group.name.clone(),
        governance_mode: entry.group.governance_mode,
        status: entry.group.status,
        members,
        schema_version: GROUP_MANIFEST_SCHEMA_VERSION,
    };

    let manifest_existed = group_home.join(GROUP_MANIFEST_FILE).exists();
    if manifest_existed {
        sync_group_manifest(groups_root, &group_home, &manifest)?;
    } else {
        scaffold_group_home(groups_root, &manifest, None)?;
    }

    let mut copied_files = 0usize;
    if let Some(legacy_dir) =
        find_legacy_group_space_dir(legacy_spaces_root, &entry.legacy_space_id)
    {
        if !manifest_existed
            && let Some(legacy_memory) =
                read_optional_utf8(&legacy_dir.join(GROUP_MEMORY_FILE), warnings)
        {
            atomic_write_file(&group_home, GROUP_MEMORY_FILE, legacy_memory.as_bytes())?;
            copied_files += 1;
        }
        copied_files += copy_dir_tree_atomic_if_missing(
            &legacy_dir.join("topics"),
            &group_home,
            GROUP_MEMORY_TOPICS_DIR,
        )?;
        copied_files += copy_dir_tree_atomic_if_missing(
            &legacy_dir.join(GROUP_MEMORY_TOPICS_DIR),
            &group_home,
            GROUP_MEMORY_TOPICS_DIR,
        )?;
        copied_files += copy_dir_tree_atomic_if_missing(
            &legacy_dir.join(GROUP_COLLECTION_DIR),
            &group_home,
            GROUP_COLLECTION_DIR,
        )?;
    }

    Ok(copied_files)
}

fn is_safe_single_segment(raw: &str) -> bool {
    !raw.is_empty()
        && !raw.contains('/')
        && !raw.contains('\\')
        && !raw.contains("..")
        && !raw.contains('\0')
}

fn find_legacy_direct_space_dir(
    legacy_spaces_root: &Path,
    candidate_ids: &[String],
) -> Option<PathBuf> {
    if !legacy_spaces_root.is_dir() {
        return None;
    }
    for id in candidate_ids {
        if !is_safe_single_segment(id) {
            continue;
        }
        let prefixed = legacy_spaces_root.join(format!("direct_{id}"));
        if prefixed.is_dir() {
            return Some(prefixed);
        }
    }
    for id in candidate_ids {
        if !is_safe_single_segment(id) {
            continue;
        }
        let raw = legacy_spaces_root.join(id);
        if raw.is_dir() {
            return Some(raw);
        }
    }
    None
}

fn find_legacy_group_space_dir(legacy_spaces_root: &Path, space_id: &str) -> Option<PathBuf> {
    if !legacy_spaces_root.is_dir() || !is_safe_single_segment(space_id) {
        return None;
    }
    let dir = legacy_spaces_root.join(space_id);
    dir.is_dir().then_some(dir)
}

fn read_optional_utf8(path: &Path, warnings: &mut Vec<String>) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    match fs::read_to_string(path) {
        Ok(content) if !content.trim().is_empty() => Some(content),
        Ok(_) => None,
        Err(err) => {
            warnings.push(format!(
                "unable to read legacy file `{}`: {err}",
                path.display()
            ));
            None
        }
    }
}

fn render_migrated_soul_markdown(bot_name: &str, persona_prompt: &str) -> String {
    format!(
        "# {bot_name}\n\n\
         ## Persona\n\
         {persona_prompt}\n\n\
         ## Never\n\
         - Never store raw credentials, tokens, or private keys in Bot Home files.\n\
         - Never bypass user approval ceilings for destructive or external side effects.\n"
    )
}

fn copy_dir_tree_atomic_if_missing(
    src_dir: &Path,
    dest_home: &Path,
    dest_rel_subdir: &str,
) -> BotResult<usize> {
    if !src_dir.is_dir() {
        return Ok(0);
    }

    let mut copied = 0usize;
    let mut stack: Vec<(PathBuf, String)> = vec![(src_dir.to_path_buf(), String::new())];

    while let Some((current_dir, rel_prefix)) = stack.pop() {
        let mut entries: Vec<fs::DirEntry> =
            fs::read_dir(&current_dir)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|entry| entry.file_name());

        for entry in entries {
            let file_type = entry.file_type()?;
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let child_rel = if rel_prefix.is_empty() {
                name
            } else {
                format!("{rel_prefix}/{name}")
            };
            let entry_path = entry.path();
            if file_type.is_dir() {
                stack.push((entry_path, child_rel));
            } else if file_type.is_file() {
                let target_rel = format!("{dest_rel_subdir}/{child_rel}");
                let dest_path = resolve_safe_path(dest_home, &target_rel)?;
                if dest_path.exists() {
                    continue;
                }
                let bytes = fs::read(&entry_path)?;
                atomic_write_bytes(&dest_path, &bytes)?;
                copied += 1;
            }
        }
    }

    Ok(copied)
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use api_types::bot_v2::ConnectorBindingKind;
    use db::models::bot_v2::{BotDb, ConnectorAccountDb, GroupSpaceV2Db, ensure_bot_v2_schema};
    use services::vault::MemoryVault;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;
    use crate::{
        connectors::UpsertConnectorBindingInput,
        home::{
            AGENTS_BOOTSTRAP_FILE, CLAUDE_BOOTSTRAP_FILE, CONNECTORS_FILE,
            HOST_MANAGED_BOOTSTRAP_MARKER, SOUL_FILE,
        },
    };

    async fn setup_legacy_fixture_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory sqlite pool");
        ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");

        sqlx::query(
            "CREATE TABLE collaboration_members (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL,
                avatar TEXT,
                role_id TEXT,
                agent TEXT,
                model TEXT,
                persona_prompt TEXT,
                is_supervisor INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            CREATE TABLE collaboration_threads (
                id TEXT PRIMARY KEY NOT NULL,
                kind TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                workspace_id TEXT,
                created_at TEXT NOT NULL
            );
            CREATE TABLE collaboration_thread_members (
                thread_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                conversation_id TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active',
                joined_at TEXT NOT NULL
            );
            CREATE TABLE collaboration_spaces (
                id TEXT PRIMARY KEY NOT NULL,
                workspace_id TEXT NOT NULL,
                name TEXT NOT NULL,
                created_by_conversation_id TEXT,
                lead_member_id TEXT,
                created_at TEXT NOT NULL
            );
            CREATE TABLE collaboration_space_members (
                space_id TEXT NOT NULL,
                member_id TEXT NOT NULL,
                conversation_id TEXT,
                nickname TEXT NOT NULL,
                kind TEXT NOT NULL,
                visible_to_agents INTEGER NOT NULL
            );",
        )
        .execute(&pool)
        .await
        .expect("create legacy tables");

        sqlx::query(
            "INSERT INTO collaboration_members
                (id, name, role_id, agent, model, persona_prompt, is_supervisor, created_at)
             VALUES
                ('bot-ops', 'Ops Captain', NULL, 'claude_code', 'claude-sonnet-4-5', 'Guard production deploys and triage alerts.', 1, '2026-10-01T00:00:00Z'),
                ('bot-qa', 'QA Analyst', NULL, 'codex', 'gpt-5', 'Verify edge cases before release.', 0, '2026-10-02T00:00:00Z');
             INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at)
             VALUES
                ('direct:bot-ops', 'direct', 'Ops Captain', 'ws-1', '2026-10-01T00:00:00Z'),
                ('direct:bot-qa', 'direct', 'QA Analyst', 'ws-1', '2026-10-02T00:00:00Z'),
                ('grp-launch', 'group', 'Launch Council', 'ws-1', '2026-10-03T00:00:00Z');
             INSERT INTO collaboration_thread_members (thread_id, member_id, conversation_id, status, joined_at)
             VALUES
                ('direct:bot-ops', 'bot-ops', 'conv-ops-direct', 'active', '2026-10-01T00:00:00Z'),
                ('direct:bot-qa', 'bot-qa', 'conv-qa-direct', 'active', '2026-10-02T00:00:00Z'),
                ('grp-launch', 'bot-ops', 'conv-launch-ops', 'active', '2026-10-03T00:00:00Z'),
                ('grp-launch', 'bot-qa', 'conv-launch-qa', 'active', '2026-10-03T00:00:00Z');
             INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
             VALUES
                ('grp-launch', 'ws-1', 'Launch Council', 'conv-launch-ops', 'bot-qa', '2026-10-03T00:00:00Z');
             INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
             VALUES
                ('grp-launch', 'bot-ops', 'conv-launch-ops', 'Ops Captain', 'agent', 1),
                ('grp-launch', 'bot-qa', 'conv-launch-qa', 'QA Analyst', 'agent', 1);",
        )
        .execute(&pool)
        .await
        .expect("seed legacy fixture rows");

        pool
    }

    #[tokio::test]
    async fn full_filesystem_sqlite_vault_migration_and_idempotent_reruns() {
        let pool = setup_legacy_fixture_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let tmp = tempfile::tempdir().expect("tempdir");

        let legacy_spaces = tmp.path().join("spaces");
        let bots_root = tmp.path().join("bots");
        let groups_root = tmp.path().join("groups");

        // Seed legacy Bot Home files under ~/.dimo/spaces/direct_bot-ops/
        let legacy_ops_dir = legacy_spaces.join("direct_bot-ops");
        fs::create_dir_all(legacy_ops_dir.join("topics")).expect("legacy topics");
        fs::create_dir_all(legacy_ops_dir.join("collection/runbooks")).expect("legacy collection");
        fs::write(
            legacy_ops_dir.join("MEMORY.md"),
            "# Ops Memory\n\n- Always verify staging health before prod cutover.\n",
        )
        .expect("write legacy memory");
        fs::write(
            legacy_ops_dir.join("topics/deploys.md"),
            "# Deploy Notes\n- Rollback within 5 minutes.\n",
        )
        .expect("write legacy topic");
        fs::write(
            legacy_ops_dir.join("collection/runbooks/p0.md"),
            "# P0 Runbook\nPage on-call immediately.\n",
        )
        .expect("write legacy collection");

        // Seed legacy Group space files under ~/.dimo/spaces/grp-launch/
        let legacy_grp_dir = legacy_spaces.join("grp-launch");
        fs::create_dir_all(legacy_grp_dir.join("topics")).expect("legacy group topics");
        fs::write(
            legacy_grp_dir.join("MEMORY.md"),
            "# Launch Council Memory\n- Freeze window starts Friday 18:00 UTC.\n",
        )
        .expect("write legacy group memory");
        fs::write(
            legacy_grp_dir.join("topics/checklist.md"),
            "# Release Checklist\n- Verify migrations.\n",
        )
        .expect("write legacy group topic");

        // Seed legacy global MCP/IM config JSON containing plaintext secrets.
        let gh_secret = "ghp_legacy_super_secret_token_987654321";
        let feishu_secret = "feishu_app_secret_xyz_123456";
        let legacy_config_path = tmp.path().join("legacy-connectors.json");
        fs::write(
            &legacy_config_path,
            serde_json::to_string_pretty(&json!({
                "mcpServers": {
                    "github": {
                        "url": "https://api.github.com/mcp",
                        "headers": {
                            "Authorization": format!("Bearer {gh_secret}")
                        }
                    }
                },
                "imChannels": [
                    {
                        "id": "feishu-oncall",
                        "platform": "feishu",
                        "name": "On-Call Feishu",
                        "appId": "cli_12345",
                        "appSecret": feishu_secret
                    }
                ]
            }))
            .expect("serialize config"),
        )
        .expect("write legacy config");

        let config = BotV2MigrationConfig::new(&legacy_spaces, &bots_root, &groups_root)
            .with_legacy_connectors_config_path(&legacy_config_path);
        let migrator = DefaultBotV2Migrator::new(pool.clone(), vault.clone(), config);

        // 1. Dry-run leaves filesystem, SQLite, and Vault completely untouched.
        let dry = migrator.dry_run().await.expect("dry run");
        assert!(dry.dry_run);
        assert_eq!(dry.migrated_bots, 2);
        assert_eq!(dry.migrated_groups, 1);
        assert_eq!(dry.migrated_connector_accounts, 2);
        assert!(dry.needs_connector_inheritance_selection);
        assert!(!bots_root.exists());
        assert!(vault.list_keys().await.expect("vault keys").is_empty());

        // 2. Live migration pass.
        let report = migrator
            .migrate_legacy_bots_and_groups()
            .await
            .expect("live migration");
        assert!(!report.dry_run);
        assert!(!report.already_migrated);
        assert_eq!(report.migrated_bots, 2);
        assert_eq!(report.migrated_groups, 1);
        assert_eq!(report.migrated_connector_accounts, 2);
        assert!(report.needs_connector_inheritance_selection);
        assert!(report.copied_files >= 4);

        // Verify Bot Home canonical structure & copied assets.
        let ops_bot = BotDb::get_by_id(&pool, "bot-ops")
            .await
            .expect("get ops bot")
            .expect("ops bot exists");
        let ops_home = PathBuf::from(&ops_bot.home_path);
        assert_eq!(ops_home, bots_root.join("bot-ops"));

        let soul = fs::read_to_string(ops_home.join(SOUL_FILE)).expect("read SOUL.md");
        assert!(soul.contains("Guard production deploys and triage alerts."));
        assert!(soul.contains("## Never"));

        let memory = fs::read_to_string(ops_home.join(MEMORY_FILE)).expect("read MEMORY.md");
        assert!(memory.contains("Always verify staging health before prod cutover."));

        let topic = fs::read_to_string(ops_home.join("memory/topics/deploys.md"))
            .expect("read migrated topic");
        assert!(topic.contains("Rollback within 5 minutes."));

        let runbook = fs::read_to_string(ops_home.join("collection/runbooks/p0.md"))
            .expect("read migrated collection");
        assert!(runbook.contains("Page on-call immediately."));

        let agents_md =
            fs::read_to_string(ops_home.join(AGENTS_BOOTSTRAP_FILE)).expect("read AGENTS.md");
        let claude_md =
            fs::read_to_string(ops_home.join(CLAUDE_BOOTSTRAP_FILE)).expect("read CLAUDE.md");
        assert!(agents_md.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
        assert!(claude_md.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
        assert!(agents_md.contains("Ops Captain"));

        // Verify Group Home assets.
        let group = GroupSpaceV2Db::get_by_id(&pool, "grp-launch")
            .await
            .expect("get group")
            .expect("group exists");
        let group_home = PathBuf::from(&group.home_path);
        assert!(group_home.join(GROUP_MANIFEST_FILE).is_file());
        let group_memory =
            fs::read_to_string(group_home.join(GROUP_MEMORY_FILE)).expect("read group memory");
        assert!(group_memory.contains("Freeze window starts Friday 18:00 UTC."));
        assert!(group_home.join("memory/topics/checklist.md").is_file());

        // Verify Vault secrets & ZERO plaintext leakage in SQLite or connectors.json.
        let accounts = ConnectorAccountDb::list(&pool, None)
            .await
            .expect("list connector accounts");
        assert_eq!(accounts.len(), 2);

        let gh_account = accounts
            .iter()
            .find(|a| a.provider == "github")
            .expect("github account");
        let feishu_account = accounts
            .iter()
            .find(|a| a.provider == "feishu")
            .expect("feishu account");

        let vault_gh = vault
            .get_secret(&gh_account.vault_key)
            .await
            .expect("read gh secret")
            .expect("gh secret stored in vault");
        assert!(vault_gh.contains(gh_secret));
        let vault_feishu = vault
            .get_secret(&feishu_account.vault_key)
            .await
            .expect("read feishu secret")
            .expect("feishu secret stored in vault");
        assert!(vault_feishu.contains(feishu_secret));

        let sqlite_dump: Vec<String> = sqlx::query_scalar(
            "SELECT id || '|' || provider || '|' || label || '|' || vault_key FROM connector_accounts",
        )
        .fetch_all(&pool)
        .await
        .expect("dump connector accounts");
        for row in &sqlite_dump {
            assert!(
                !row.contains(gh_secret),
                "SQLite must not contain GitHub secret"
            );
            assert!(
                !row.contains(feishu_secret),
                "SQLite must not contain Feishu secret"
            );
        }
        let connectors_json =
            fs::read_to_string(ops_home.join(CONNECTORS_FILE)).expect("read connectors.json");
        assert!(!connectors_json.contains(gh_secret));
        assert!(!connectors_json.contains(feishu_secret));

        // 3. Customize SOUL.md and re-run migration -> must be strictly idempotent & preserve SOUL.md edits.
        let custom_soul = "# Ops Captain\n\nCustom post-migration soul edits.\n";
        fs::write(ops_home.join(SOUL_FILE), custom_soul).expect("edit SOUL.md");

        let rerun = migrator
            .migrate_legacy_bots_and_groups()
            .await
            .expect("idempotent rerun");
        assert!(rerun.already_migrated);
        assert_eq!(rerun.migrated_bots, 0);
        assert_eq!(rerun.skipped_bots, 2);
        assert_eq!(rerun.migrated_groups, 0);
        assert_eq!(rerun.skipped_groups, 1);
        assert_eq!(rerun.migrated_connector_accounts, 0);
        assert_eq!(rerun.skipped_connector_accounts, 2);
        assert_eq!(rerun.copied_files, 0);
        assert!(rerun.needs_connector_inheritance_selection);

        let soul_after =
            fs::read_to_string(ops_home.join(SOUL_FILE)).expect("read SOUL.md after rerun");
        assert_eq!(
            soul_after, custom_soul,
            "custom SOUL.md edits must be preserved"
        );

        // 4. Binding a migrated account clears needs_connector_inheritance_selection.
        let connector_svc = DefaultBotConnectorService::new(pool.clone(), vault.clone());
        connector_svc
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: ops_bot.id.clone(),
                binding_id: "github-mcp".to_string(),
                connector_kind: ConnectorBindingKind::McpServer,
                account_id: Some(gh_account.id.clone()),
                config_json: json!({ "provider": "github" }),
                allowed_tools: vec![],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
            })
            .await
            .expect("bind migrated connector");

        assert!(
            !migrator
                .needs_connector_inheritance_selection()
                .await
                .expect("check inheritance needed")
        );
    }

    #[tokio::test]
    async fn mark_connector_inheritance_resolved_clears_prompt_even_when_skipped() {
        let pool = setup_legacy_fixture_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let tmp = tempfile::tempdir().expect("tempdir");

        let config = BotV2MigrationConfig::new(
            tmp.path().join("spaces"),
            tmp.path().join("bots"),
            tmp.path().join("groups"),
        )
        .with_legacy_connectors(vec![LegacyConnectorCredential {
            legacy_id: Some("mcp:linear".into()),
            provider: "linear".into(),
            label: "Team Linear".into(),
            auth_kind: ConnectorAuthKind::ApiKey,
            secret_payload: json!({ "apiKey": "lin_api_secret_123" }),
        }]);
        let migrator = DefaultBotV2Migrator::new(pool, vault, config);

        let report = migrator
            .migrate_legacy_bots_and_groups()
            .await
            .expect("migrate");
        assert!(report.needs_connector_inheritance_selection);

        migrator
            .mark_connector_inheritance_resolved()
            .await
            .expect("mark resolved");

        let after = migrator
            .migrate_legacy_bots_and_groups()
            .await
            .expect("rerun after skip");
        assert!(!after.needs_connector_inheritance_selection);
    }

    #[tokio::test]
    async fn dry_run_on_fresh_legacy_db_without_bot_v2_tables_succeeds() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("connect sqlite");

        // Fresh legacy DB with ONLY legacy collaboration tables (no `bots`, no `connector_accounts`,
        // no `bot_connector_bindings`, no `bot_v2_migration_state`).
        sqlx::query(
            "CREATE TABLE collaboration_members (
                id TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL
            );
            INSERT INTO collaboration_members (id, name) VALUES ('legacy-m1', 'Legacy Bot');",
        )
        .execute(&pool)
        .await
        .expect("seed legacy table");

        let vault = Arc::new(MemoryVault::new());
        let tmp = tempfile::tempdir().expect("tempdir");
        let config = BotV2MigrationConfig::new(
            tmp.path().join("spaces"),
            tmp.path().join("bots"),
            tmp.path().join("groups"),
        )
        .with_legacy_connectors(vec![LegacyConnectorCredential {
            legacy_id: Some("mcp:github".into()),
            provider: "github".into(),
            label: "GitHub".into(),
            auth_kind: ConnectorAuthKind::ApiKey,
            secret_payload: json!({ "token": "ghp_dryrun_test" }),
        }]);
        let migrator = DefaultBotV2Migrator::new(pool.clone(), vault, config);

        let report = migrator
            .dry_run()
            .await
            .expect("dry_run must not crash when connector_accounts table does not exist");
        assert!(report.dry_run);
        assert_eq!(report.migrated_bots, 1);
        assert_eq!(report.migrated_connector_accounts, 1);
        assert!(report.needs_connector_inheritance_selection);
    }

    #[tokio::test]
    async fn failed_vault_or_fs_phase_does_not_write_completed_marker() {
        let pool = setup_legacy_fixture_pool().await;
        let vault = Arc::new(MemoryVault::new());
        let tmp = tempfile::tempdir().expect("tempdir");

        // Place a regular file where `bots` root directory must be created so FS phase fails.
        let blocking_bots_root = tmp.path().join("bots-file-blocker");
        fs::write(&blocking_bots_root, "not-a-dir").unwrap();

        let config = BotV2MigrationConfig::new(
            tmp.path().join("spaces"),
            blocking_bots_root,
            tmp.path().join("groups"),
        );
        let migrator = DefaultBotV2Migrator::new(pool.clone(), vault, config);

        let err = migrator
            .migrate_legacy_bots_and_groups()
            .await
            .expect_err("migration must fail when bots_root is a file");
        assert!(matches!(err, BotError::Io(_)));

        let marker = get_migration_mapping(
            &pool,
            MigrationEntityKind::Run,
            db::bot_v2_migration::MIGRATION_RUN_MARKER_KEY,
        )
        .await
        .expect("query marker");
        assert!(
            marker.is_none(),
            "failed migration must not prematurely mark MIGRATION_RUN_MARKER_KEY completed"
        );
    }
}
