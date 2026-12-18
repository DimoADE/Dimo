use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use agents::{
    AgentAuthenticationStatus, AgentAutoApproveMode, AgentId, AgentKind, AgentRuntime,
    AgentSessionControlsSnapshot, AgentSessionId, CatalogRefreshPolicy, EnsureAgentSessionInput,
    SessionAuthenticationEvidence, bundled_controls_snapshot, catalog_refresh_policy_for_agent,
    resolve_session_authentication_evidence,
};
use chrono::{Duration, Utc};
use db::models::agent_capability_catalog::AgentCapabilityCatalogRecord;
use serde::Serialize;
use services::services::agent_management::AgentManagementApplicationService;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqlitePool};
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

use crate::{
    AgentRuntimeLaunchSettings, ConversationServiceError, host::parse_management_authentication,
    resolve_agent_runtime_launch_settings_for_provider_instance,
};

pub const CAPABILITY_CATALOG_TTL: Duration = Duration::minutes(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogResolutionSource {
    /// Exact fingerprint match in SQLite `agent_capability_catalog` (fresh or TTL-expired).
    Cached,
    /// Most recent persisted catalog row for the same `agent_type` (local default instance only).
    FallbackCached,
    /// Static bundled baseline for native engines when no persisted catalog exists yet.
    Bundled,
}

#[derive(Debug, Clone)]
pub struct InstantCapabilityCatalog {
    pub snapshot: Option<AgentSessionControlsSnapshot>,
    pub needs_background_refresh: bool,
    pub refresh_policy: CatalogRefreshPolicy,
    pub source: Option<CatalogResolutionSource>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityCatalogEventKind {
    Updated,
    Invalidated,
    Refreshing,
    RefreshFailed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityCatalogUpdatedEvent {
    pub agent_id: String,
    pub provider_instance_id: Option<String>,
    pub kind: CapabilityCatalogEventKind,
    pub refreshing: bool,
    pub controls: Option<AgentSessionControlsSnapshot>,
}

static CAPABILITY_CATALOG_UPDATED_TX: OnceLock<broadcast::Sender<CapabilityCatalogUpdatedEvent>> =
    OnceLock::new();

fn capability_catalog_updated_tx() -> &'static broadcast::Sender<CapabilityCatalogUpdatedEvent> {
    CAPABILITY_CATALOG_UPDATED_TX.get_or_init(|| {
        let (tx, _rx) = broadcast::channel(64);
        tx
    })
}

pub fn subscribe_capability_catalog_updates() -> broadcast::Receiver<CapabilityCatalogUpdatedEvent>
{
    capability_catalog_updated_tx().subscribe()
}

fn emit_capability_catalog_updated(
    agent_id: &AgentId,
    launch: &AgentRuntimeLaunchSettings,
    controls: &AgentSessionControlsSnapshot,
) {
    let provider_instance_id = db::models::session::normalize_provider_instance_id(
        launch
            .env
            .get("DIMO_PROVIDER_INSTANCE_ID")
            .map(String::as_str),
    );
    let _ = capability_catalog_updated_tx().send(CapabilityCatalogUpdatedEvent {
        agent_id: agent_id.as_str().to_string(),
        provider_instance_id,
        kind: CapabilityCatalogEventKind::Updated,
        refreshing: false,
        controls: Some(controls.clone()),
    });
}

pub fn emit_capability_catalog_invalidated(
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
    refreshing: bool,
) {
    let provider_instance_id =
        db::models::session::normalize_provider_instance_id(provider_instance_id);
    let _ = capability_catalog_updated_tx().send(CapabilityCatalogUpdatedEvent {
        agent_id: agent_id.as_str().to_string(),
        provider_instance_id,
        kind: CapabilityCatalogEventKind::Invalidated,
        refreshing,
        controls: None,
    });
}

pub fn emit_capability_catalog_refreshing(agent_id: &AgentId, provider_instance_id: Option<&str>) {
    let provider_instance_id =
        db::models::session::normalize_provider_instance_id(provider_instance_id);
    let _ = capability_catalog_updated_tx().send(CapabilityCatalogUpdatedEvent {
        agent_id: agent_id.as_str().to_string(),
        provider_instance_id,
        kind: CapabilityCatalogEventKind::Refreshing,
        refreshing: true,
        controls: None,
    });
}

pub fn emit_capability_catalog_refresh_failed(
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
) {
    let provider_instance_id =
        db::models::session::normalize_provider_instance_id(provider_instance_id);
    let _ = capability_catalog_updated_tx().send(CapabilityCatalogUpdatedEvent {
        agent_id: agent_id.as_str().to_string(),
        provider_instance_id,
        kind: CapabilityCatalogEventKind::RefreshFailed,
        refreshing: false,
        controls: None,
    });
}

pub async fn open_capability_catalog_fingerprint(
    pool: &SqlitePool,
    launch: &AgentRuntimeLaunchSettings,
) -> Result<String, ConversationServiceError> {
    let launch_lock = &launch.launch_lock;
    let instance_id = db::models::session::normalize_provider_instance_id(
        launch
            .env
            .get("DIMO_PROVIDER_INSTANCE_ID")
            .map(String::as_str),
    );
    let mut digest = Sha256::new();
    // v7 includes normalized provider instance identity and instance-scoped files.
    digest.update(b"open-agent-capability-catalog-v7:");
    digest.update(launch_lock.agent_id.as_str().as_bytes());
    digest.update(b"\0instance:");
    digest.update(instance_id.as_deref().unwrap_or("local").as_bytes());
    digest.update(b"\0");
    digest.update(
        launch_lock
            .absolute_acp_program
            .to_string_lossy()
            .as_bytes(),
    );
    for argument in &launch_lock.args {
        digest.update(b"\0arg:");
        digest.update(argument.as_bytes());
    }
    for (key, value) in &launch_lock.env {
        digest.update(b"\0env:");
        digest.update(key.as_bytes());
        digest.update(b"=");
        digest.update(value.as_bytes());
    }
    digest.update(b"\0runtime:");
    digest.update(launch_lock.runtime_version.as_bytes());
    digest.update(b"\0acp:");
    digest.update(launch_lock.acp_version.as_bytes());
    if let Some(row) = sqlx::query(
        r#"SELECT updated_at, COALESCE(config_json, ''), COALESCE(env_json, '')
           FROM agent_setting WHERE agent_type = ?"#,
    )
    .bind(launch_lock.agent_id.as_str())
    .fetch_optional(pool)
    .await
    .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
    {
        digest.update(b"\0setting:");
        digest.update(
            row.try_get::<String, _>(0)
                .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
                .as_bytes(),
        );
        digest.update(
            row.try_get::<String, _>(1)
                .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
                .as_bytes(),
        );
        digest.update(
            row.try_get::<String, _>(2)
                .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
                .as_bytes(),
        );
    }
    for row in sqlx::query(
        r#"SELECT provider_id, revision, fingerprint, updated_at
           FROM agent_config_binding
           WHERE agent_id = ?
           ORDER BY provider_id"#,
    )
    .bind(launch_lock.agent_id.as_str())
    .fetch_all(pool)
    .await
    .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
    {
        digest.update(b"\0config:");
        for index in 0..4 {
            digest.update(
                row.try_get::<String, _>(index)
                    .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
                    .as_bytes(),
            );
            digest.update(b"\0");
        }
    }
    if let Some(ref custom_instance_id) = instance_id {
        let candidates = db::models::provider_instance::candidate_provider_agent_ids(
            launch_lock.agent_id.as_str(),
        );
        for candidate in candidates {
            if let Ok(Some(row)) = sqlx::query(
                r#"SELECT auth_mode, COALESCE(secret_bindings_json, ''), updated_at
                   FROM provider_instances
                   WHERE agent_id = ? AND instance_id = ?"#,
            )
            .bind(&candidate)
            .bind(custom_instance_id)
            .fetch_optional(pool)
            .await
            {
                digest.update(b"\0provider_instance:");
                for index in 0..3 {
                    digest.update(
                        row.try_get::<String, _>(index)
                            .unwrap_or_default()
                            .as_bytes(),
                    );
                    digest.update(b"\0");
                }
                break;
            }
        }
        let instances_root = launch
            .env
            .get("DIMO_PROVIDER_INSTANCES_ROOT")
            .map(String::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        if let Some(instance_dir) = crate::host_isolation::isolated_instance_root(
            &launch_lock.agent_id,
            custom_instance_id,
            instances_root.as_deref(),
        ) {
            for file in ["instance-env.json", "agent-model-providers.json"] {
                digest.update(b"\0instfile:");
                digest.update(file.as_bytes());
                if let Ok(bytes) = std::fs::read(instance_dir.join(file)) {
                    digest.update(&bytes);
                }
            }
        }
    } else if let Some(row) = sqlx::query(
        r#"SELECT authentication, observation_generation,
                  acp_handshake, authentication_required
           FROM agent_probe WHERE agent_id = ?"#,
    )
    .bind(launch_lock.agent_id.as_str())
    .fetch_optional(pool)
    .await
    .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
    {
        digest.update(b"\0auth:");
        digest.update(
            row.try_get::<String, _>(0)
                .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
                .as_bytes(),
        );
        digest.update(b"\0");
        digest.update(
            row.try_get::<i64, _>(1)
                .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
                .to_le_bytes(),
        );
        digest.update(b"\0");
        for index in 2..4 {
            digest.update(
                if row
                    .try_get::<bool, _>(index)
                    .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
                {
                    b"1"
                } else {
                    b"0"
                },
            );
            digest.update(b"\0");
        }
    }
    hash_native_model_sources(&mut digest, launch);
    Ok(format!("{:x}", digest.finalize()))
}

/// The environment the Agent process actually starts with: it inherits the
/// Host process, then the Agent settings env (after launch policy), then the
/// install lock env. Native config homes must be resolved from this, not from
/// the lock env alone, which normally carries only `PATH`.
fn effective_launch_environment(launch: &AgentRuntimeLaunchSettings) -> BTreeMap<String, String> {
    let mut environment: BTreeMap<String, String> = std::env::vars().collect();
    environment.extend(launch.env.clone());
    environment.extend(launch.launch_lock.env.clone());
    environment
}

fn hash_native_model_sources(digest: &mut Sha256, launch: &AgentRuntimeLaunchSettings) {
    let agent_id = launch.launch_lock.agent_id.as_str();
    digest.update(b"\0native:");
    digest.update(agent_id.as_bytes());
    let environment = effective_launch_environment(launch);
    let Some(home) = environment
        .get("HOME")
        .or_else(|| environment.get("USERPROFILE"))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
    else {
        return;
    };
    let Some(source) = native_model_source(agent_id, &environment, &home) else {
        return;
    };
    for file in source.files {
        digest.update(b"\0file:");
        digest.update(file.as_bytes());
        if let Ok(bytes) = std::fs::read(source.dir.join(file)) {
            digest.update(&bytes);
        }
    }
    if agent_id == "omp" {
        for credential in agents::omp_credential_fingerprint(&source.dir) {
            digest.update(b"\0credential:");
            digest.update(credential.as_bytes());
        }
    }
    if AgentKind::Antigravity.matches_id(agent_id) {
        hash_antigravity_account_identity(digest, &source.dir);
    }
}

/// Hash only stable Antigravity account identity fields (`email` and `project_id`)
/// from the active agy file slot. Volatile OAuth tokens (`access_token`, `refresh_token`,
/// expiry) are excluded so routine token refreshes never invalidate the catalog,
/// while switching accounts or signing out immediately produces a new fingerprint.
fn hash_antigravity_account_identity(digest: &mut Sha256, gemini_home: &Path) {
    let token_path = agents::antigravity_cli_token_path(gemini_home);
    let Some(doc) = std::fs::read_to_string(&token_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .filter(|value| value.as_object().is_some_and(|map| !map.is_empty()))
    else {
        digest.update(b"\0antigravity-account:signed-out");
        return;
    };
    digest.update(b"\0antigravity-account:signed-in");
    if let Some(label) = agents::account_label_from_antigravity_token(&doc) {
        digest.update(b"\0email:");
        digest.update(label.trim().to_ascii_lowercase().as_bytes());
    }
    if let Some(project) = doc
        .get("project_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        digest.update(b"\0project:");
        digest.update(project.as_bytes());
    }
}

/// Native config files that decide which models and providers an Agent
/// advertises. Volatile state stores (auth tokens, usage databases) are left
/// out so the catalog is not invalidated on every turn.
struct NativeModelSource {
    dir: PathBuf,
    files: &'static [&'static str],
}

fn native_model_source(
    agent_id: &str,
    environment: &BTreeMap<String, String>,
    home: &Path,
) -> Option<NativeModelSource> {
    let configured = |keys: &[&str], fallback: &str| {
        keys.iter()
            .find_map(|key| {
                environment
                    .get(*key)
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty())
            })
            .map(|value| agents::pi_trust::expand_pi_home(value, home))
            .unwrap_or_else(|| home.join(fallback))
    };
    let (dir, files): (PathBuf, &'static [&'static str]) = match agent_id {
        "codex" => (
            configured(&["CODEX_HOME"], ".codex"),
            &[
                "config.toml",
                "dimo-model-catalog.json",
                "dimo-model-catalog.source.json",
            ],
        ),
        "claude_code" => (
            configured(&["CLAUDE_CONFIG_DIR"], ".claude"),
            &["settings.json"],
        ),
        "muse_code" => (
            configured(&["XDG_CONFIG_HOME"], ".config").join("muse"),
            &["settings.json", "auth.json"],
        ),
        // Pi reads `PI_CODING_AGENT_DIR`; `PI_HOME` is not a variable pi knows.
        // Kept as a fallback only so a lock written before this keeps hashing the
        // directory it always did.
        "pi" => (
            configured(&["PI_CODING_AGENT_DIR", "PI_HOME"], ".pi/agent"),
            &["settings.json", "models.json"],
        ),
        "omp" => (
            agents::omp_agent_dir(home, environment),
            &["models.yml", "config.yml"],
        ),
        "grok" => (configured(&["GROK_HOME"], ".grok"), &["config.toml"]),
        "openclaw" => (
            configured(&["OPENCLAW_HOME"], ".openclaw"),
            &["openclaw.json"],
        ),
        "kimi_code" => (
            configured(&["KIMI_CODE_HOME"], ".kimi-code"),
            &["config.toml"],
        ),
        "hermes" => (configured(&["HERMES_HOME"], ".hermes"), &["config.yaml"]),
        "codebuddy" => (
            configured(&["CODEBUDDY_CONFIG_DIR"], ".codebuddy"),
            &[".env"],
        ),
        "qoder" => (
            configured(&["QODER_CONFIG_DIR"], ".qoder"),
            &["settings.json"],
        ),
        "auggie" => (
            configured(&["AUGMENT_CACHE_DIR"], ".augment"),
            &["settings.json"],
        ),
        "trae" => (configured(&["TRAE_HOME"], ".trae"), &["traecli.toml"]),
        "command_code" => (
            configured(&["COMMAND_CODE_HOME"], ".commandcode"),
            &["providers.json"],
        ),
        "zcode" => (configured(&["ZCODE_HOME"], ".zcode"), &["settings.json"]),
        "opencode" => (
            configured(&["XDG_CONFIG_HOME"], ".config").join("opencode"),
            &["opencode.json", "opencode.jsonc"],
        ),
        id if AgentKind::Antigravity.matches_id(id) => (
            configured(&["GEMINI_HOME"], ".gemini"),
            &[
                "settings.json",
                "antigravity-acp/settings.json",
                "antigravity-cli/settings.json",
                "config/config.json",
                agents::ANTIGRAVITY_PROVIDER_CONFIG,
                agents::ANTIGRAVITY_PROVIDER_SETTINGS,
            ],
        ),
        _ => return None,
    };
    Some(NativeModelSource { dir, files })
}

pub async fn invalidate_open_capability_catalog(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> Result<(), ConversationServiceError> {
    AgentCapabilityCatalogRecord::delete_for_agent(pool, agent_id.as_str())
        .await
        .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
    Ok(())
}

pub async fn invalidate_open_capability_catalog_for_provider_instance(
    pool: &SqlitePool,
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
) -> Result<(), ConversationServiceError> {
    let normalized = db::models::session::normalize_provider_instance_id(provider_instance_id);
    if let Some(custom_instance_id) = normalized.as_deref() {
        let launch = match resolve_agent_runtime_launch_settings_for_provider_instance(
            pool,
            agent_id,
            Some(custom_instance_id),
        )
        .await
        {
            Ok(launch) => launch,
            Err(_) => return Ok(()),
        };
        let fingerprint = open_capability_catalog_fingerprint(pool, &launch).await?;
        AgentCapabilityCatalogRecord::delete_for_fingerprint(pool, agent_id.as_str(), &fingerprint)
            .await
            .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
        return Ok(());
    }

    // Mutations (auth mode switch, model provider switch, config/env writes)
    // have already altered the local fingerprint before invalidation runs.
    // Removing only the *new* fingerprint would leave the previous local row
    // behind for `latest_persisted_catalog_for_agent` to resurrect. Preserve
    // active custom provider instances' current fingerprints and wipe every
    // other row for this agent.
    let mut preserved = Vec::new();
    if let Ok(instances) = db::models::provider_instance::ProviderInstanceRecord::list_by_agent(
        pool,
        agent_id.as_str(),
    )
    .await
    {
        for instance in instances {
            if let Ok(launch) = resolve_agent_runtime_launch_settings_for_provider_instance(
                pool,
                agent_id,
                Some(&instance.instance_id),
            )
            .await
                && let Ok(fp) = open_capability_catalog_fingerprint(pool, &launch).await
            {
                preserved.push(fp);
            }
        }
    }
    AgentCapabilityCatalogRecord::delete_for_agent_except_fingerprints(
        pool,
        agent_id.as_str(),
        &preserved,
    )
    .await
    .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
    Ok(())
}

fn catalog_controls_if_fresh(
    record: AgentCapabilityCatalogRecord,
    now: chrono::DateTime<Utc>,
) -> Option<AgentSessionControlsSnapshot> {
    if record.is_stale_at(now, CAPABILITY_CATALOG_TTL) {
        return None;
    }
    catalog_controls_for_defaults(record)
}

fn catalog_controls_for_defaults(
    record: AgentCapabilityCatalogRecord,
) -> Option<AgentSessionControlsSnapshot> {
    let mut snapshot: AgentSessionControlsSnapshot =
        serde_json::from_str(&record.controls_json).ok()?;
    agents::normalize_agent_controls_snapshot(&record.agent_type, &mut snapshot);
    Some(snapshot)
}

async fn read_matching_capability_catalog_record(
    pool: &SqlitePool,
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
) -> Result<Option<AgentCapabilityCatalogRecord>, ConversationServiceError> {
    let launch = match resolve_agent_runtime_launch_settings_for_provider_instance(
        pool,
        agent_id,
        provider_instance_id,
    )
    .await
    {
        Ok(launch) => launch,
        Err(_) => return Ok(None),
    };
    let fingerprint = open_capability_catalog_fingerprint(pool, &launch).await?;
    AgentCapabilityCatalogRecord::find_matching(pool, agent_id.as_str(), &fingerprint)
        .await
        .map_err(|error| ConversationServiceError::Internal(error.to_string()))
}

pub async fn read_matching_open_capability_catalog(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> Result<Option<AgentSessionControlsSnapshot>, ConversationServiceError> {
    read_matching_open_capability_catalog_for_provider_instance(pool, agent_id, None).await
}

pub async fn read_matching_open_capability_catalog_for_provider_instance(
    pool: &SqlitePool,
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
) -> Result<Option<AgentSessionControlsSnapshot>, ConversationServiceError> {
    let Some(record) =
        read_matching_capability_catalog_record(pool, agent_id, provider_instance_id).await?
    else {
        return Ok(None);
    };
    Ok(catalog_controls_if_fresh(record, Utc::now()))
}

/// Last matching catalog for this Agent fingerprint, including TTL-expired
/// rows. Session-control surfaces (create session, create assistant, session
/// defaults) show this immediately; `capability_catalog_is_fresh` says whether
/// a background probe is due. Saving defaults must not fail only because the
/// probe cache aged out while a live session is still advertising the same
/// options.
pub async fn read_matching_capability_catalog_for_defaults(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> Result<Option<AgentSessionControlsSnapshot>, ConversationServiceError> {
    read_matching_capability_catalog_for_defaults_for_provider_instance(pool, agent_id, None).await
}

pub async fn read_matching_capability_catalog_for_defaults_for_provider_instance(
    pool: &SqlitePool,
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
) -> Result<Option<AgentSessionControlsSnapshot>, ConversationServiceError> {
    let Some(record) =
        read_matching_capability_catalog_record(pool, agent_id, provider_instance_id).await?
    else {
        return Ok(None);
    };
    Ok(catalog_controls_for_defaults(record))
}

async fn agent_is_explicitly_signed_out(pool: &SqlitePool, agent_id: &AgentId) -> bool {
    let Ok(Some(row)) = sqlx::query(
        r#"SELECT authentication, authentication_required
           FROM agent_probe
           WHERE agent_id = ?"#,
    )
    .bind(agent_id.as_str())
    .fetch_optional(pool)
    .await
    else {
        return false;
    };
    let auth = row
        .try_get::<String, _>(0)
        .ok()
        .map(|value| parse_management_authentication(&value))
        .unwrap_or(AgentAuthenticationStatus::NotLoggedIn);
    let auth_required = row.try_get::<bool, _>(1).unwrap_or(false);
    auth == AgentAuthenticationStatus::NotLoggedIn && auth_required
}

async fn latest_persisted_catalog_for_agent(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> Option<AgentSessionControlsSnapshot> {
    let fallback_json: Option<String> = sqlx::query_scalar(
        r#"SELECT controls_json
           FROM agent_capability_catalog
           WHERE agent_type = ?
           ORDER BY retrieved_at DESC, generation DESC
           LIMIT 1"#,
    )
    .bind(agent_id.as_str())
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    fallback_json.and_then(|raw| {
        let mut snapshot = serde_json::from_str::<AgentSessionControlsSnapshot>(&raw).ok()?;
        agents::normalize_agent_controls_snapshot(agent_id.as_str(), &mut snapshot);
        Some(snapshot)
    })
}

/// Non-blocking 0ms capability catalog resolution for UI and offline session-control
/// synthesis. Never spawns an agent process.
///
/// Resolution order:
/// 1. Exact fingerprint match in `agent_capability_catalog` (even when TTL-expired).
/// 2. Latest persisted row for the same `agent_type` (local default instance only,
///    and skipped if `agent_probe` explicitly reports signed-out).
/// 3. Built-in static baseline (`bundled_controls_snapshot`) for native engines
///    (ClaudeCode, Codex) when no persisted catalog exists yet.
pub async fn resolve_instant_capability_catalog_for_provider_instance(
    pool: &SqlitePool,
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
) -> Result<InstantCapabilityCatalog, ConversationServiceError> {
    let refresh_policy = catalog_refresh_policy_for_agent(agent_id.as_str());
    let target_instance = db::models::session::normalize_provider_instance_id(provider_instance_id);
    let launch_result = resolve_agent_runtime_launch_settings_for_provider_instance(
        pool,
        agent_id,
        provider_instance_id,
    )
    .await;

    let (launch_available, baseline_env, yolo, effective_target_instance) = match &launch_result {
        Ok(launch) => {
            let fingerprint = open_capability_catalog_fingerprint(pool, launch).await?;
            if let Some(record) =
                AgentCapabilityCatalogRecord::find_matching(pool, agent_id.as_str(), &fingerprint)
                    .await
                    .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
            {
                let is_stale = record.is_stale_at(Utc::now(), CAPABILITY_CATALOG_TTL);
                if let Some(snapshot) = catalog_controls_for_defaults(record) {
                    let needs_background_refresh =
                        is_stale && refresh_policy == CatalogRefreshPolicy::BackgroundNativeProbe;
                    return Ok(InstantCapabilityCatalog {
                        snapshot: Some(snapshot),
                        needs_background_refresh,
                        refresh_policy,
                        source: Some(CatalogResolutionSource::Cached),
                    });
                }
            }
            let effective_env: HashMap<String, String> =
                effective_launch_environment(launch).into_iter().collect();
            let resolved_instance = db::models::session::normalize_provider_instance_id(
                effective_env
                    .get("DIMO_PROVIDER_INSTANCE_ID")
                    .map(String::as_str),
            )
            .or_else(|| target_instance.clone());
            (
                true,
                effective_env,
                launch.auto_approve_mode == AgentAutoApproveMode::Yolo,
                resolved_instance,
            )
        }
        Err(_) => (false, HashMap::new(), false, target_instance.clone()),
    };

    let can_background_refresh =
        launch_available && refresh_policy == CatalogRefreshPolicy::BackgroundNativeProbe;

    if effective_target_instance.is_none()
        && !agent_is_explicitly_signed_out(pool, agent_id).await
        && let Some(snapshot) = latest_persisted_catalog_for_agent(pool, agent_id).await
    {
        return Ok(InstantCapabilityCatalog {
            snapshot: Some(snapshot),
            needs_background_refresh: can_background_refresh,
            refresh_policy,
            source: Some(CatalogResolutionSource::FallbackCached),
        });
    }

    if let Some(snapshot) = bundled_controls_snapshot(agent_id.as_str(), &baseline_env, yolo) {
        return Ok(InstantCapabilityCatalog {
            snapshot: Some(snapshot),
            needs_background_refresh: can_background_refresh,
            refresh_policy,
            source: Some(CatalogResolutionSource::Bundled),
        });
    }

    Ok(InstantCapabilityCatalog {
        snapshot: None,
        needs_background_refresh: can_background_refresh,
        refresh_policy,
        source: None,
    })
}

pub async fn load_capability_catalog_for_session_defaults(
    pool: &SqlitePool,
    agent_runtime: &AgentRuntime,
    agent_id: &AgentId,
) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
    load_capability_catalog_for_session_defaults_for_provider_instance(
        pool,
        agent_runtime,
        agent_id,
        None,
    )
    .await
}

pub async fn load_capability_catalog_for_session_defaults_for_provider_instance(
    pool: &SqlitePool,
    agent_runtime: &AgentRuntime,
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
    if let Some(snapshot) = read_matching_capability_catalog_for_defaults_for_provider_instance(
        pool,
        agent_id,
        provider_instance_id,
    )
    .await?
    {
        return Ok(snapshot);
    }
    refresh_open_capability_catalog_for_provider_instance(
        pool,
        agent_runtime,
        agent_id,
        provider_instance_id,
    )
    .await?;
    read_matching_capability_catalog_for_defaults_for_provider_instance(
        pool,
        agent_id,
        provider_instance_id,
    )
    .await?
    .ok_or_else(|| {
        ConversationServiceError::Conflict(
            "Agent capability catalog is unavailable; refresh it before saving defaults".into(),
        )
    })
}

pub async fn capability_catalog_is_fresh(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> Result<bool, ConversationServiceError> {
    capability_catalog_is_fresh_for_provider_instance(pool, agent_id, None).await
}

pub async fn capability_catalog_is_fresh_for_provider_instance(
    pool: &SqlitePool,
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
) -> Result<bool, ConversationServiceError> {
    let launch = match resolve_agent_runtime_launch_settings_for_provider_instance(
        pool,
        agent_id,
        provider_instance_id,
    )
    .await
    {
        Ok(launch) => launch,
        Err(_) => return Ok(false),
    };
    let fingerprint = open_capability_catalog_fingerprint(pool, &launch).await?;
    let refresh_policy = catalog_refresh_policy_for_agent(agent_id.as_str());
    Ok(
        match AgentCapabilityCatalogRecord::find_matching(pool, agent_id.as_str(), &fingerprint)
            .await
            .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
        {
            Some(record) => {
                refresh_policy == CatalogRefreshPolicy::PassiveOnly
                    || !record.is_stale_at(Utc::now(), CAPABILITY_CATALOG_TTL)
            }
            None => false,
        },
    )
}

pub async fn refresh_open_capability_catalog(
    pool: &SqlitePool,
    agent_runtime: &AgentRuntime,
    agent_id: &AgentId,
) -> Result<bool, ConversationServiceError> {
    refresh_open_capability_catalog_for_provider_instance(pool, agent_runtime, agent_id, None).await
}

type CatalogRefreshResult = Result<bool, ConversationServiceError>;
type CatalogRefreshSender = watch::Sender<Option<CatalogRefreshResult>>;
type CatalogRefreshReceiver = watch::Receiver<Option<CatalogRefreshResult>>;

static IN_FLIGHT_CATALOG_REFRESHES: OnceLock<
    Mutex<HashMap<(String, String), CatalogRefreshReceiver>>,
> = OnceLock::new();

fn in_flight_catalog_refreshes() -> &'static Mutex<HashMap<(String, String), CatalogRefreshReceiver>>
{
    IN_FLIGHT_CATALOG_REFRESHES.get_or_init(|| Mutex::new(HashMap::new()))
}

struct CatalogRefreshLeaderGuard {
    key: (String, String),
    sender: Option<CatalogRefreshSender>,
}

impl CatalogRefreshLeaderGuard {
    fn finish(mut self, result: CatalogRefreshResult) -> CatalogRefreshResult {
        {
            let mut map = in_flight_catalog_refreshes()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.remove(&self.key);
        }
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Some(result.clone()));
        }
        result
    }
}

impl Drop for CatalogRefreshLeaderGuard {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            {
                let mut map = in_flight_catalog_refreshes()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                map.remove(&self.key);
            }
            let _ = sender.send(Some(Err(ConversationServiceError::Internal(
                "capability catalog refresh cancelled".to_string(),
            ))));
        }
    }
}

enum CatalogRefreshRegistration {
    Leader(CatalogRefreshLeaderGuard),
    Follower(CatalogRefreshReceiver),
}

fn register_or_join_catalog_refresh(
    agent_id: &AgentId,
    fingerprint: &str,
) -> CatalogRefreshRegistration {
    let key = (agent_id.as_str().to_string(), fingerprint.to_string());
    let mut map = in_flight_catalog_refreshes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(rx) = map.get(&key) {
        return CatalogRefreshRegistration::Follower(rx.clone());
    }
    let (tx, rx) = watch::channel(None);
    map.insert(key.clone(), rx);
    CatalogRefreshRegistration::Leader(CatalogRefreshLeaderGuard {
        key,
        sender: Some(tx),
    })
}

pub async fn refresh_open_capability_catalog_for_provider_instance(
    pool: &SqlitePool,
    agent_runtime: &AgentRuntime,
    agent_id: &AgentId,
    provider_instance_id: Option<&str>,
) -> Result<bool, ConversationServiceError> {
    let launch = resolve_agent_runtime_launch_settings_for_provider_instance(
        pool,
        agent_id,
        provider_instance_id,
    )
    .await?;
    let is_custom_instance = db::models::session::normalize_provider_instance_id(
        launch
            .env
            .get("DIMO_PROVIDER_INSTANCE_ID")
            .map(String::as_str),
    )
    .is_some();
    let fingerprint = open_capability_catalog_fingerprint(pool, &launch).await?;

    let leader_guard = match register_or_join_catalog_refresh(agent_id, &fingerprint) {
        CatalogRefreshRegistration::Leader(guard) => guard,
        CatalogRefreshRegistration::Follower(mut rx) => {
            let result = match rx.wait_for(|value| value.is_some()).await {
                Ok(value) => value.as_ref().expect("wait_for guarantees Some").clone(),
                Err(_) => Err(ConversationServiceError::Internal(
                    "capability catalog refresh channel closed".to_string(),
                )),
            };
            if let Ok(ok) = result {
                if AgentCapabilityCatalogRecord::find_matching(
                    pool,
                    agent_id.as_str(),
                    &fingerprint,
                )
                .await
                .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
                .is_some()
                {
                    return Ok(ok);
                }
                // Different backing database (e.g. parallel in-memory tests): run locally.
                return refresh_open_capability_catalog_uncached(
                    pool,
                    agent_runtime,
                    agent_id,
                    &launch,
                    is_custom_instance,
                    &fingerprint,
                )
                .await;
            }
            return result;
        }
    };

    let result = refresh_open_capability_catalog_uncached(
        pool,
        agent_runtime,
        agent_id,
        &launch,
        is_custom_instance,
        &fingerprint,
    )
    .await;
    leader_guard.finish(result)
}

async fn refresh_open_capability_catalog_uncached(
    pool: &SqlitePool,
    agent_runtime: &AgentRuntime,
    agent_id: &AgentId,
    launch: &AgentRuntimeLaunchSettings,
    is_custom_instance: bool,
    fingerprint: &str,
) -> Result<bool, ConversationServiceError> {
    let expected_generation =
        AgentCapabilityCatalogRecord::find_matching(pool, agent_id.as_str(), fingerprint)
            .await
            .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
            .map(|record| record.generation);

    match agent_runtime
        .probe_native_provider_controls(agents::ProbeNativeProviderControlsInput {
            agent_id: agent_id.clone(),
            launch_lock: launch.launch_lock.clone(),
            auto_approve_mode: launch.auto_approve_mode,
            env: launch.env.clone(),
        })
        .await
    {
        Ok(Some(controls)) => {
            let controls =
                settle_session_authentication(pool, agent_id, is_custom_instance, Ok(controls))
                    .await?;
            persist_capability_catalog(pool, agent_id, launch, &controls).await?;
            return Ok(true);
        }
        Ok(None) => {}
        Err(error) => {
            let settled =
                settle_session_authentication::<()>(pool, agent_id, is_custom_instance, Err(error))
                    .await
                    .expect_err("Err input stays Err after settling auth");
            if let Some(expected_generation) = expected_generation {
                let _ = AgentCapabilityCatalogRecord::record_refresh_error_if_generation(
                    pool,
                    agent_id.as_str(),
                    fingerprint,
                    expected_generation,
                    "probe_failed",
                )
                .await;
            }
            return Err(settled);
        }
    }

    let session_id = AgentSessionId(Uuid::new_v4());
    let working_dir = capability_probe_working_dir(agent_id, session_id);
    std::fs::create_dir_all(&working_dir).map_err(|error| {
        ConversationServiceError::Internal(format!(
            "failed to create capability probe directory: {error}"
        ))
    })?;

    let discovery = settle_session_authentication(
        pool,
        agent_id,
        is_custom_instance,
        agent_runtime
            .prepare_session(EnsureAgentSessionInput {
                agent_id: agent_id.clone(),
                launch_lock: launch.launch_lock.clone(),
                workspace_id: Uuid::new_v4(),
                working_dir: working_dir.clone(),
                additional_directories: Vec::new(),
                session_id,
                acp_session_id: String::new(),
                auto_approve_mode: launch.auto_approve_mode,
                env: launch.env.clone(),
                preferences: Default::default(),
            })
            .await,
    )
    .await;
    let persist_result = match discovery {
        Ok(prepared) => {
            persist_capability_catalog(pool, agent_id, launch, &prepared.controls).await
        }
        Err(error) => {
            if let Some(expected_generation) = expected_generation {
                let _ = AgentCapabilityCatalogRecord::record_refresh_error_if_generation(
                    pool,
                    agent_id.as_str(),
                    fingerprint,
                    expected_generation,
                    "probe_failed",
                )
                .await;
            }
            Err(error)
        }
    };
    let discard_result = agent_runtime
        .discard_prepared_session(session_id)
        .await
        .map_err(ConversationServiceError::from);
    let directory_result = utils::path::remove_dir_all_retrying(&working_dir)
        .await
        .map_err(|error| {
            ConversationServiceError::Internal(format!(
                "failed to remove capability probe directory: {error}"
            ))
        });
    capability_probe_result(persist_result, discard_result, directory_result)?;
    Ok(true)
}

/// Persist live session controls as the matching capability catalog so
/// "save as defaults" can validate against what the Agent is advertising
/// after an ACP update, without waiting for a separate probe.
pub async fn record_open_capability_catalog(
    pool: &SqlitePool,
    agent_id: &AgentId,
    launch: &AgentRuntimeLaunchSettings,
    controls: &AgentSessionControlsSnapshot,
) -> Result<(), ConversationServiceError> {
    let fingerprint = open_capability_catalog_fingerprint(pool, launch).await?;
    let controls_json = serde_json::to_string(controls)
        .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
    AgentCapabilityCatalogRecord::replace(pool, agent_id.as_str(), &fingerprint, &controls_json)
        .await
        .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
    emit_capability_catalog_updated(agent_id, launch, controls);
    Ok(())
}

async fn persist_capability_catalog(
    pool: &SqlitePool,
    agent_id: &AgentId,
    launch: &AgentRuntimeLaunchSettings,
    controls: &AgentSessionControlsSnapshot,
) -> Result<(), ConversationServiceError> {
    let persist_fingerprint = open_capability_catalog_fingerprint(pool, launch).await?;
    let persist_expected_generation =
        AgentCapabilityCatalogRecord::find_matching(pool, agent_id.as_str(), &persist_fingerprint)
            .await
            .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
            .map(|record| record.generation);
    let controls_json = serde_json::to_string(controls)
        .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
    let replaced = AgentCapabilityCatalogRecord::replace_if_generation(
        pool,
        agent_id.as_str(),
        &persist_fingerprint,
        &controls_json,
        persist_expected_generation,
    )
    .await
    .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
    if replaced.is_some() {
        emit_capability_catalog_updated(agent_id, launch, controls);
    }
    Ok(())
}

async fn settle_session_authentication<T>(
    pool: &SqlitePool,
    agent_id: &AgentId,
    is_custom_instance: bool,
    result: Result<T, agents::AgentError>,
) -> Result<T, ConversationServiceError> {
    if is_custom_instance {
        return result.map_err(Into::into);
    }
    let (readiness, output) = match result {
        Ok(value) => (SessionAuthenticationEvidence::SessionReady, Ok(value)),
        Err(error @ agents::AgentError::AuthenticationRequired(_)) => (
            SessionAuthenticationEvidence::AuthenticationRequired,
            Err(error),
        ),
        Err(error) => return Err(error.into()),
    };
    let authentication = sqlx::query_scalar::<_, String>(
        "SELECT authentication FROM agent_probe WHERE agent_id = ?",
    )
    .bind(agent_id.as_str())
    .fetch_optional(pool)
    .await
    .map_err(|error| ConversationServiceError::Internal(error.to_string()))?
    .map(|value| parse_management_authentication(&value))
    .unwrap_or(AgentAuthenticationStatus::NotLoggedIn);
    let resolved = resolve_session_authentication_evidence(authentication, readiness);
    AgentManagementApplicationService::new(pool.clone())
        .sync_authentication(
            agent_id,
            resolved.authentication,
            Some(resolved.authentication_required),
        )
        .await
        .map_err(|error| ConversationServiceError::Internal(error.to_string()))?;
    output.map_err(Into::into)
}

fn capability_probe_working_dir(agent_id: &AgentId, session_id: AgentSessionId) -> PathBuf {
    // Process TEMP is often ACCESS_DENIED (os error 5) or C:\Windows on this
    // host. `get_dimo_temp_dir` already probes writability and falls back to
    // LocalAppData / home / the exe directory.
    utils::path::get_dimo_temp_dir()
        .join("agent-capability-probe")
        .join(agent_id.as_str())
        .join(session_id.to_string())
}

fn capability_probe_result(
    persist: Result<(), ConversationServiceError>,
    discard: Result<(), ConversationServiceError>,
    directory: Result<(), ConversationServiceError>,
) -> Result<(), ConversationServiceError> {
    if let Err(error) = &directory {
        tracing::warn!("{error}");
    }
    if persist.is_ok() {
        if let Err(error) = &discard {
            tracing::warn!("{error}");
        }
        return Ok(());
    }
    persist
}

#[cfg(test)]
#[path = "capability_catalog_tests.rs"]
mod tests;
