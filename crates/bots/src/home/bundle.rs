//! Secret-scanned `.dimo-bot.zip` bundle export and Zip-Slip-safe import (ADR-0093).

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use api_types::bot_v2::{
    BotAutomationRecord, BotHostEvent, BotRecord, BotStatus, ConnectorBindingKind,
    ConnectorOwnerKind, WhoCanAskConfig,
};
use db::models::bot_v2::{
    BotConnectorBindingDb, BotDb, ConnectorAccountDb, NewBotRow, UpsertBotConnectorBindingRow,
    bot_home_dir_name,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use super::{
    AUTOMATIONS_DIR, BOT_MANIFEST_FILE, BOT_MANIFEST_SCHEMA_VERSION, BotBundleExportResult,
    BotBundleImportRequest, BotManifest, CONNECTORS_FILE, RUNTIME_STATE_DIR,
    bootstrap::{ConnectorSummary, render_bootstrap_files},
    fs::{ensure_canonical_scaffold, resolve_unique_slug},
    path_safety::{
        ATOMIC_TMP_PREFIX, atomic_write_str, is_temp_file_name, normalize_relative_path,
        path_to_posix, resolve_safe_path, sha256_hex, to_posix_relative,
    },
};
use crate::error::{BotError, BotResult};

const CONNECTORS_SCHEMA_VERSION: u32 = 1;
const MAX_BUNDLE_ENTRIES: usize = 5_000;
const MAX_BUNDLE_UNPACKED_BYTES: u64 = 128 * 1024 * 1024;
const UNIX_FILE_TYPE_MASK: u32 = 0o170000;
const UNIX_SYMLINK_MODE: u32 = 0o120000;

/// Secret-free declarative `connectors.json` document stored in `Bot Home`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotConnectorsManifest {
    #[serde(default = "default_connectors_schema_version")]
    pub schema_version: u32,
    #[serde(default, alias = "connectors")]
    pub bindings: Vec<DeclarativeConnectorBinding>,
}

impl Default for BotConnectorsManifest {
    fn default() -> Self {
        Self {
            schema_version: CONNECTORS_SCHEMA_VERSION,
            bindings: Vec::new(),
        }
    }
}

/// Declarative, secret-free connector entry inside `connectors.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclarativeConnectorBinding {
    pub binding_id: String,
    pub connector_kind: ConnectorBindingKind,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub account_placeholder: Option<String>,
    #[serde(default = "default_empty_object")]
    pub config_json: serde_json::Value,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub inheritable_by_workers: bool,
    #[serde(default)]
    pub who_can_ask: Option<WhoCanAskConfig>,
    #[serde(default = "default_enabled_true")]
    pub enabled: bool,
    #[serde(default)]
    pub requires_rebind: bool,
}

const fn default_connectors_schema_version() -> u32 {
    CONNECTORS_SCHEMA_VERSION
}

fn default_empty_object() -> serde_json::Value {
    serde_json::json!({})
}

const fn default_enabled_true() -> bool {
    true
}

/// Parses `connectors.json`, supporting both [`BotConnectorsManifest`] object format
/// and a bare JSON array of [`DeclarativeConnectorBinding`].
pub fn parse_connectors_manifest(raw: &str) -> BotResult<BotConnectorsManifest> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(BotConnectorsManifest::default());
    }
    if trimmed.starts_with('[') {
        let bindings: Vec<DeclarativeConnectorBinding> = serde_json::from_str(trimmed)?;
        return Ok(BotConnectorsManifest {
            schema_version: CONNECTORS_SCHEMA_VERSION,
            bindings,
        });
    }
    let manifest: BotConnectorsManifest = serde_json::from_str(trimmed)?;
    Ok(manifest)
}

/// Loads `connectors.json` from `bot_home` if present, returning an empty manifest when absent.
pub fn load_connectors_manifest(bot_home: &Path) -> BotResult<BotConnectorsManifest> {
    let path = resolve_safe_path(bot_home, CONNECTORS_FILE)?;
    if !path.exists() {
        return Ok(BotConnectorsManifest::default());
    }
    let raw = fs::read_to_string(&path)?;
    parse_connectors_manifest(&raw)
}

/// Converts declarative bindings into [`ConnectorSummary`] items for bootstrap rendering.
pub fn connector_summaries_from_manifest(
    manifest: &BotConnectorsManifest,
) -> Vec<ConnectorSummary> {
    manifest
        .bindings
        .iter()
        .map(|binding| ConnectorSummary {
            binding_id: binding.binding_id.clone(),
            connector_kind: binding.connector_kind,
            provider: binding.provider.clone(),
            allowed_tools: binding.allowed_tools.clone(),
            inheritable_by_workers: binding.inheritable_by_workers,
            enabled: binding.enabled,
            requires_rebind: binding.requires_rebind
                || (binding.account_id.is_none() && binding.account_placeholder.is_some()),
        })
        .collect()
}

/// Secret-scans `bot_home_dir` and packages all canonical files (excluding `.dimo/`, `.git/`,
/// symlinks, and `.tmp.*`) into an atomically written `.dimo-bot.zip` archive.
pub fn export_bot_bundle(
    bot_id: &str,
    bot_home_dir: &Path,
    dest_zip_path: &Path,
) -> BotResult<BotBundleExportResult> {
    let canonical_home = fs::canonicalize(bot_home_dir).map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            BotError::NotFound(format!(
                "bot home directory `{}` does not exist",
                bot_home_dir.display()
            ))
        } else {
            BotError::Io(err)
        }
    })?;

    let findings = SecretScanner::scan_directory(&canonical_home)?;
    if let Some(first) = findings.first() {
        let rel_path = first
            .file_path
            .as_deref()
            .and_then(|p| to_posix_relative(&canonical_home, p))
            .unwrap_or_else(|| {
                first
                    .file_path
                    .as_deref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "<unknown>".to_string())
            });
        let detail = if findings.len() == 1 {
            format!(
                "line {} matched rule `{}` ({})",
                first.line, first.rule_id, first.preview
            )
        } else {
            format!(
                "line {} matched rule `{}` ({}) [+{} more finding(s)]",
                first.line,
                first.rule_id,
                first.preview,
                findings.len() - 1
            )
        };
        return Err(BotError::SecretDetected {
            path: rel_path,
            finding: detail,
        });
    }

    let mut files = Vec::new();
    let mut dirs = Vec::new();
    collect_export_entries(&canonical_home, &canonical_home, &mut dirs, &mut files)?;
    dirs.sort();
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let parent = dest_zip_path.parent().ok_or_else(|| {
        BotError::InvalidInput(format!(
            "cannot determine parent directory for bundle destination `{}`",
            dest_zip_path.display()
        ))
    })?;
    if !parent.as_os_str().is_empty() {
        fs::create_dir_all(parent)?;
    }

    let tmp_path = parent.join(format!("{ATOMIC_TMP_PREFIX}bundle-{}.zip", Uuid::new_v4()));
    let write_outcome = (|| -> BotResult<usize> {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        for rel_dir in &dirs {
            let dir_entry = format!("{rel_dir}/");
            zip.add_directory(dir_entry, options).map_err(map_zip_err)?;
        }

        let mut file_count = 0usize;
        for (rel_posix, abs_path) in &files {
            zip.start_file(rel_posix, options).map_err(map_zip_err)?;
            let mut src = File::open(abs_path)?;
            io::copy(&mut src, &mut zip)?;
            file_count += 1;
        }

        let finished_file = zip.finish().map_err(map_zip_err)?;
        finished_file.sync_all()?;
        Ok(file_count)
    })();

    let file_count = match write_outcome {
        Ok(count) => count,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    let archive_bytes = match fs::read(&tmp_path) {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(BotError::Io(err));
        }
    };
    let sha256 = sha256_hex(&archive_bytes);

    if let Err(err) = fs::rename(&tmp_path, dest_zip_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(BotError::Io(err));
    }

    Ok(BotBundleExportResult {
        bot_id: bot_id.to_string(),
        archive_path: dest_zip_path.to_path_buf(),
        file_count,
        sha256,
    })
}

/// Safely extracts a `.dimo-bot.zip` bundle (defending against Zip Slip and symlinks),
/// creates a new global Bot record + `Bot Home`, normalizes connector placeholders,
/// and regenerates Host-managed `AGENTS.md` & `CLAUDE.md`.
pub async fn import_bot_bundle(
    pool: &SqlitePool,
    bots_root: &Path,
    request: BotBundleImportRequest,
    event_tx: Option<&broadcast::Sender<BotHostEvent>>,
) -> BotResult<BotRecord> {
    if !request.archive_path.exists() {
        return Err(BotError::NotFound(format!(
            "bot bundle archive `{}` does not exist",
            request.archive_path.display()
        )));
    }

    fs::create_dir_all(bots_root)?;
    let staging_dir = bots_root.join(format!("{ATOMIC_TMP_PREFIX}import-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging_dir)?;

    let extract_res = {
        let archive_path = request.archive_path.clone();
        let staging = staging_dir.clone();
        tokio::task::spawn_blocking(move || extract_zip_safely(&archive_path, &staging))
            .await
            .map_err(|err| {
                BotError::Internal(anyhow::anyhow!("bundle extract join error: {err}"))
            })?
    };

    if let Err(err) = extract_res {
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    let import_result = finalize_imported_bot(pool, bots_root, &staging_dir, &request).await;
    match import_result {
        Ok(record) => {
            if let Some(tx) = event_tx {
                let _ = tx.send(BotHostEvent::BotChanged {
                    bot_id: record.id.clone(),
                });
            }
            Ok(record)
        }
        Err(err) => {
            let _ = fs::remove_dir_all(&staging_dir);
            Err(err)
        }
    }
}

async fn finalize_imported_bot(
    pool: &SqlitePool,
    bots_root: &Path,
    staging_dir: &Path,
    request: &BotBundleImportRequest,
) -> BotResult<BotRecord> {
    // Support bundles with an optional single top-level wrapper directory containing `bot.json`.
    let content_root = locate_bundle_content_root(staging_dir)?;

    let existing_manifest: Option<BotManifest> = {
        let manifest_path = content_root.join(BOT_MANIFEST_FILE);
        if manifest_path.exists() {
            let raw = fs::read_to_string(&manifest_path)?;
            let parsed: BotManifest = serde_json::from_str(&raw).map_err(|err| {
                BotError::InvalidInput(format!("invalid `{BOT_MANIFEST_FILE}` in bundle: {err}"))
            })?;
            Some(parsed)
        } else {
            None
        }
    };

    let fallback_name = request
        .archive_path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(|s| s.trim_end_matches(".dimo-bot"))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Imported Bot")
        .to_string();

    let name = request
        .override_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            existing_manifest
                .as_ref()
                .map(|m| m.name.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(fallback_name);

    let preferred_slug = existing_manifest
        .as_ref()
        .map(|m| m.slug.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(name.as_str());

    let slug = resolve_unique_slug(pool, request.override_slug.as_deref(), preferred_slug).await?;

    let new_bot_id = Uuid::new_v4().to_string();
    let final_home_dir = bots_root.join(bot_home_dir_name(&new_bot_id));
    if final_home_dir.exists() {
        return Err(BotError::InvalidInput(format!(
            "target bot home directory `{}` already exists",
            final_home_dir.display()
        )));
    }

    // Parse and normalize connectors.json placeholders before finalizing.
    let mut connectors_manifest = {
        let connectors_path = content_root.join(CONNECTORS_FILE);
        if connectors_path.exists() {
            let raw = fs::read_to_string(&connectors_path)?;
            parse_connectors_manifest(&raw).map_err(|err| {
                BotError::InvalidInput(format!("invalid `{CONNECTORS_FILE}` in bundle: {err}"))
            })?
        } else {
            BotConnectorsManifest::default()
        }
    };

    normalize_imported_connectors(pool, &mut connectors_manifest).await?;
    let connector_summaries = connector_summaries_from_manifest(&connectors_manifest);

    let new_manifest = BotManifest {
        id: new_bot_id.clone(),
        slug: slug.clone(),
        name: name.clone(),
        default_agent_id: existing_manifest
            .as_ref()
            .and_then(|m| m.default_agent_id.clone()),
        default_model: existing_manifest
            .as_ref()
            .and_then(|m| m.default_model.clone()),
        schema_version: BOT_MANIFEST_SCHEMA_VERSION,
    };

    // Write normalized connectors.json and update automation bot_id references in staging.
    atomic_write_str(
        &content_root.join(CONNECTORS_FILE),
        &serde_json::to_string_pretty(&connectors_manifest)?,
    )?;
    rewrite_imported_automation_bot_ids(&content_root, &new_bot_id)?;

    // Ensure all canonical directories and missing scaffold files exist.
    ensure_canonical_scaffold(
        &content_root,
        &new_manifest,
        None,
        None,
        &connector_summaries,
    )?;

    // Move content_root into final_home_dir.
    fs::rename(&content_root, &final_home_dir)?;
    if staging_dir != content_root {
        let _ = fs::remove_dir_all(staging_dir);
    }

    // Regenerate Host-managed AGENTS.md & CLAUDE.md inside the final home directory.
    if let Err(err) = render_bootstrap_files(&final_home_dir, &new_manifest, &connector_summaries) {
        let _ = fs::remove_dir_all(&final_home_dir);
        return Err(err);
    }

    let home_path_str = final_home_dir.to_string_lossy().to_string();
    let record = match BotDb::insert(
        pool,
        NewBotRow {
            id: new_bot_id.clone(),
            slug,
            name,
            home_path: home_path_str,
            default_agent_id: new_manifest.default_agent_id.clone(),
            default_model: new_manifest.default_model.clone(),
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    {
        Ok(record) => record,
        Err(err) => {
            let _ = fs::remove_dir_all(&final_home_dir);
            return Err(err.into());
        }
    };

    // Persist declarative bindings / placeholders into SQLite `bot_connector_bindings`.
    for binding in &connectors_manifest.bindings {
        if let Err(err) = BotConnectorBindingDb::upsert(
            pool,
            UpsertBotConnectorBindingRow {
                id: Uuid::new_v4().to_string(),
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: record.id.clone(),
                binding_id: binding.binding_id.clone(),
                connector_kind: binding.connector_kind,
                account_id: binding.account_id.clone(),
                config_json: binding.config_json.clone(),
                allowed_tools: binding.allowed_tools.clone(),
                inheritable_by_workers: binding.inheritable_by_workers,
                who_can_ask: binding.who_can_ask.clone(),
                enabled: binding.enabled,
            },
        )
        .await
        {
            let _ = BotDb::delete(pool, &record.id).await;
            let _ = fs::remove_dir_all(&final_home_dir);
            return Err(err.into());
        }
    }

    Ok(record)
}

async fn normalize_imported_connectors(
    pool: &SqlitePool,
    manifest: &mut BotConnectorsManifest,
) -> BotResult<()> {
    for binding in &mut manifest.bindings {
        binding.binding_id = binding.binding_id.trim().to_string();
        if binding.binding_id.is_empty() {
            return Err(BotError::InvalidInput(
                "connector binding in `connectors.json` has an empty `bindingId`".to_string(),
            ));
        }

        let mut needs_rebind = binding.requires_rebind;
        if let Some(account_id) = binding.account_id.clone() {
            let trimmed = account_id.trim();
            if trimmed.is_empty() || is_placeholder_value(trimmed) {
                if binding.account_placeholder.is_none() && !trimmed.is_empty() {
                    binding.account_placeholder = Some(trimmed.to_string());
                }
                binding.account_id = None;
                needs_rebind = true;
            } else {
                let exists = ConnectorAccountDb::get_by_id(pool, trimmed)
                    .await?
                    .is_some();
                if !exists {
                    if binding.account_placeholder.is_none() {
                        binding.account_placeholder = Some(
                            binding
                                .provider
                                .as_deref()
                                .map(|p| format!("<bind:{p}>"))
                                .unwrap_or_else(|| format!("<bind:{}>", binding.binding_id)),
                        );
                    }
                    binding.account_id = None;
                    needs_rebind = true;
                }
            }
        } else if binding.account_placeholder.is_some() {
            needs_rebind = true;
        }

        binding.requires_rebind = needs_rebind;
        if needs_rebind {
            binding.enabled = false;
        }
    }
    Ok(())
}

fn is_placeholder_value(value: &str) -> bool {
    let upper = value.to_ascii_uppercase();
    value.starts_with('<')
        || value.starts_with('$')
        || value.starts_with('{')
        || upper.contains("PLACEHOLDER")
        || upper.contains("YOUR_")
        || upper.contains("REPLACE")
        || upper.contains("UNBOUND")
}

fn rewrite_imported_automation_bot_ids(home_dir: &Path, new_bot_id: &str) -> BotResult<()> {
    let automations_dir = home_dir.join(AUTOMATIONS_DIR);
    if !automations_dir.is_dir() {
        return Ok(());
    }

    for entry in fs::read_dir(&automations_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_file() {
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(mut record) = serde_json::from_str::<BotAutomationRecord>(&raw) {
            record.bot_id = new_bot_id.to_string();
            atomic_write_str(&path, &serde_json::to_string_pretty(&record)?)?;
        }
    }

    Ok(())
}

fn locate_bundle_content_root(staging_dir: &Path) -> BotResult<PathBuf> {
    if staging_dir.join(BOT_MANIFEST_FILE).is_file() {
        return Ok(staging_dir.to_path_buf());
    }

    let mut entries = Vec::new();
    for entry in fs::read_dir(staging_dir)? {
        entries.push(entry?);
    }

    if entries.len() == 1 && entries[0].file_type()?.is_dir() {
        let nested = entries[0].path();
        if nested.join(BOT_MANIFEST_FILE).is_file() {
            return Ok(nested);
        }
    }

    Ok(staging_dir.to_path_buf())
}

fn extract_zip_safely(archive_path: &Path, staging_dir: &Path) -> BotResult<()> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file).map_err(map_zip_err)?;

    if archive.len() > MAX_BUNDLE_ENTRIES {
        return Err(BotError::InvalidInput(format!(
            "bot bundle archive exceeds maximum entry count ({MAX_BUNDLE_ENTRIES})"
        )));
    }

    let mut total_unpacked: u64 = 0;

    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).map_err(map_zip_err)?;
        let raw_name = entry.name().to_string();
        let is_dir = entry.is_dir() || raw_name.ends_with('/') || raw_name.ends_with('\\');

        if entry.is_symlink()
            || entry
                .unix_mode()
                .is_some_and(|mode| (mode & UNIX_FILE_TYPE_MASK) == UNIX_SYMLINK_MODE)
        {
            return Err(BotError::PathTraversal(format!(
                "symlink entry `{raw_name}` is not permitted in bot bundle"
            )));
        }

        let Some(rel_path) = validate_zip_entry_path(&raw_name, entry.enclosed_name().as_deref())?
        else {
            continue;
        };

        if should_skip_bundle_entry(&rel_path) {
            continue;
        }

        let rel_posix = path_to_posix(&rel_path).ok_or_else(|| {
            BotError::InvalidInput(format!("bundle entry `{raw_name}` contains invalid UTF-8"))
        })?;
        let dest_path = resolve_safe_path(staging_dir, &rel_posix)?;

        if is_dir {
            fs::create_dir_all(&dest_path)?;
            continue;
        }

        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut out_file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&dest_path)?;

        let mut buf = [0u8; 16 * 1024];
        loop {
            let read_bytes = entry.read(&mut buf)?;
            if read_bytes == 0 {
                break;
            }
            total_unpacked = total_unpacked.saturating_add(read_bytes as u64);
            if total_unpacked > MAX_BUNDLE_UNPACKED_BYTES {
                return Err(BotError::InvalidInput(format!(
                    "bot bundle archive exceeds maximum unpacked size ({MAX_BUNDLE_UNPACKED_BYTES} bytes)"
                )));
            }
            out_file.write_all(&buf[..read_bytes])?;
        }
        out_file.sync_all()?;
    }

    Ok(())
}

fn validate_zip_entry_path(raw_name: &str, enclosed: Option<&Path>) -> BotResult<Option<PathBuf>> {
    if raw_name.contains('\0') {
        return Err(BotError::PathTraversal(
            "bundle entry contains NUL byte".to_string(),
        ));
    }

    let trimmed = raw_name.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed == "." {
        return Ok(None);
    }

    // Explicitly reject Zip Slip regardless of OS separator conventions before consulting `enclosed_name`.
    let normalized = normalize_relative_path(trimmed)?;

    if enclosed.is_none() {
        return Err(BotError::PathTraversal(format!(
            "zip entry `{raw_name}` rejected by Zip Slip validation"
        )));
    }

    Ok(Some(normalized))
}

fn should_skip_bundle_entry(rel_path: &Path) -> bool {
    for component in rel_path.components() {
        if let std::path::Component::Normal(seg) = component
            && let Some(name) = seg.to_str()
            && (name == RUNTIME_STATE_DIR
                || name == ".git"
                || is_temp_file_name(name)
                || super::skills::is_bot_skill_projection_segment(name))
        {
            return true;
        }
    }
    false
}

fn collect_export_entries(
    root: &Path,
    dir: &Path,
    dirs: &mut Vec<String>,
    files: &mut Vec<(String, PathBuf)>,
) -> BotResult<()> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir)? {
        entries.push(entry?);
    }
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }

        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == RUNTIME_STATE_DIR || name_str == ".git" || is_temp_file_name(&name_str) {
            continue;
        }

        let path = entry.path();
        if file_type.is_dir() && super::skills::is_bot_skill_projection_dir(&path) {
            continue;
        }
        let Some(rel_posix) = to_posix_relative(root, &path) else {
            continue;
        };

        if file_type.is_dir() {
            dirs.push(rel_posix);
            collect_export_entries(root, &path, dirs, files)?;
        } else if file_type.is_file() {
            files.push((rel_posix, path));
        }
    }

    Ok(())
}

fn map_zip_err(err: zip::result::ZipError) -> BotError {
    match err {
        zip::result::ZipError::Io(io_err) => BotError::Io(io_err),
        other => BotError::InvalidInput(format!("zip archive error: {other}")),
    }
}
