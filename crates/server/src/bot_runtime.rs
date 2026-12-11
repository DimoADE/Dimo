//! Server-side Bot v2 runtime composition, concrete `WorkerExecutionAdapter`,
//! `BotHostEvent` -> `HostEventBus` bridge, Bot Home file watcher lifecycle,
//! Worker completion/rate-limit bridge, live Bot/Group chat orchestration,
//! and Wave 3 hook attachment.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, Mutex, RwLock as StdRwLock},
    time::{Duration, Instant},
};

use agents::{
    AgentId, AgentSessionConfigOverride, AgentSessionControlsSnapshot, CollaborationSpaceOrigin,
    ContentBlock, ConversationFileRef, ConversationInputPayload, ConversationInputVisibility,
    ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole,
    engine::{EngineRegistry, EngineRuntimePreference},
};
use api_types::{
    AgentLifecycleState,
    bot_v2::{
        BotChatEnsureResult, BotChatSendResult, BotChatSessionSummary, BotConnectorOffer,
        BotConnectorOfferDecisionResult, BotConnectorOfferRecord, BotHomeFileContent,
        BotHomeFileEntry, BotHostEvent, BotInteractionOrigin, BotItemPriority, BotItemSourceKind,
        BotItemStatus, BotMigrationStatusResult, BotRecord,
        BotStatus, BotWorkerCompletionWake, BotWorkerRunRecord, BotWorkerStatus,
        BotWorktreeStrategy, ConnectorBindingKind, ConnectorOAuthStartRequest,
        ConnectorOAuthStartResponse, ConnectorOwnerKind, ConnectorProviderProbeResponse,
        ConnectorQuickConnectRequest, ConnectorQuickConnectResponse, ConnectorSetupStartResponse,
        GROUP_INTERNAL_EVENT_SENDER, GoogleAccountKind, GoogleSetupAccountOption, GoogleSetupActor,
        GoogleSetupAnswerRequest, GoogleSetupCardKind, GoogleSetupImportKeyRequest,
        GoogleSetupImportKeyResponse, GoogleSetupMode, GoogleSetupRunRecord, GoogleSetupRunState,
        GoogleSetupSnapshot, GoogleSetupStartOAuthRequest, GoogleSetupStartRequest,
        GoogleSetupStep, GoogleSetupStepStatus, GoogleSetupStopRequest, GroupCharterContent,
        GroupChatDispatchedTurn, GroupChatMessageRecord, GroupChatSendResult,
        GroupChatSessionEnsureResult, GroupGovernanceMode, GroupMemberUsageSummary,
        GroupSpaceV2Record, GroupUsageSummary, MemoryTidyRunRecord, SessionHandToBotResult,
        UpdateBotItemRequest, WorkerTransferResult, WorkspaceTopologyAgent, WorkspaceTopologyHost,
        WorkspaceTopologyProject, WorkspaceTopologySnapshot,
    },
};
use application::{
    CancelConversationTurn, ConversationExecutionPort, ConversationSessionExecutionPort,
    RespondConversationPermission, RespondConversationQuestion,
};
use async_trait::async_trait;
use bots::{
    BotConnectorService, BotError, BotHomeService, BotItemService, BotMemoryService, BotResult,
    BotWorkerOrchestrator,
    connectors::{DefaultBotConnectorService, UpsertConnectorBindingInput},
    group::{
        DefaultGroupSpaceV2Service, GROUP_CHARTER_FILE, GroupRoundPolicy, GroupRoundScheduler,
        GroupSpaceV2Service, RemoteBotSeat, RoundAdvance, RoundState, ScheduledTurn,
        default_groups_root,
    },
    home::{
        ATOMIC_TMP_PREFIX, BotHomeWatcher, CONNECTORS_FILE, FsBotHomeService, RUNTIME_STATE_DIR,
        atomic_write_str, bots_root_for_data_dir, normalize_relative_posix, resolve_safe_dir,
        resolve_safe_path, sha256_hex,
    },
    items::{
        DefaultBotWorkerOrchestrator, SqliteBotItemService, WorkerExecutionAdapter,
        WorkerLaunchHandle, WorkerLaunchSpec, WorkerRespondOutcome,
    },
    memory::{DefaultBotMemoryService, MemoryTidyTriggerRequest},
    migration::{BotV2MigrationConfig, DefaultBotV2Migrator, default_legacy_spaces_root},
};
use chrono::{DateTime, Duration as ChronoDuration, SecondsFormat, Utc};
use conversations::{
    AfterTurnEvent, ConversationContext, ConversationProjector, ConversationSessionService,
    ConversationSteerInput, SubmitConversationInput,
    isolated_workspace::{IsolatedWorkspaceError, create_isolated_workspace},
};
use db::{
    bot_v2_migration::{
        MigrationEntityKind, delete_migration_mapping, ensure_migration_state_table,
        get_migration_mapping, list_migration_mappings_by_kind, upsert_migration_mapping,
    },
    models::{
        bot_v2::{
            BotConnectorBindingDb, BotDb, BotItemDb, BotWorkerRunDb, GroupChatMessageV2Db,
            GroupChatSessionV2Db, GroupChatSessionV2Record, NewBotItemRow, NewBotWorkerRunRow,
            NewGroupChatMessageV2Row, NewGroupChatSessionV2Row, UpdateBotWorkerRunRow,
            ensure_bot_v2_schema,
        },
        conversation_usage::ConversationUsageSnapshotRecord,
        image::{Image, TaskImage},
        project::{CreateProject, Project},
        project_repo::ProjectRepo,
        session::{CreateSession, Session, SessionStatus},
        task::{CreateTask, Task, TaskStatus},
        workspace::{CreateWorkspace, Workspace},
    },
};
use delegation::{mode_limit::OrchestrationModeLimit, orchestration::OrchestrationError};
use futures::future::join_all;
use plugins::RemoteProfileHost;
use serde_json::{Value, json};
use services::{
    services::{agent_management::AgentManagementApplicationService, config::UiLanguage},
    vault::{
        CredentialVault, EncryptedFileVault, MemoryVault, PlatformCredentialVault,
        default_vault_path, derive_host_key,
    },
};
use sqlx::{Row, SqlitePool};
use tokio::{
    sync::{Mutex as AsyncMutex, RwLock as AsyncRwLock, broadcast},
    task::JoinHandle,
};
use uuid::Uuid;

use crate::{
    bot_mcp_relay::{BotMcpRelayState, BotRelayTokenRegistry},
    bot_mcp_tools::BotMcpToolsContext,
    bot_reply_router,
    bot_turn_queue::{BotTurnQueue, QueuedBotTurn, TurnPriority},
    connector_oauth::{
        ConnectorOAuthManager, load_host_google_client, probe_google_services_readiness,
        resolve_valid_provider_credentials, save_host_google_client,
    },
    connector_providers::BuiltinConnectorProvider,
    delegation_runtime::{
        BotPreambleDeps, BotSessionIdentity, attach_bot_v2_preamble_deps, attach_bot_v2_relay,
        register_bot_coordinator_session, register_bot_coordinator_session_with_origin,
        register_bot_worker_session, unregister_bot_session, with_bot_session_mcp_scope,
    },
    google_setup_run::{
        advance_to_next_step, apply_account_kind, apply_imported_client_key, apply_owner_answer,
        apply_readiness_outcome, bump_revision, console_url_for_step, current_active_step,
        derive_blocker, emit_card, find_downloaded_google_client_key, infer_account_kind,
        new_google_setup_run, normalize_google_services, parse_google_client_json, step_entry_mut,
        user_downloads_dir,
    },
    host::{
        events::{BOT_V2_HOST_EVENT, HostEventBus},
        remote_profiles::FileRemoteProfileHost,
    },
    remote_mcp_forwarder::PairedHostMcpForwarder,
};

const BOT_EVENT_CHANNEL_CAPACITY: usize = 512;
const WORKER_INSPECT_RECENT_LIMIT: i64 = 12;
const GROUP_CHARTER_PROMPT_MAX_CHARS: usize = 2_000;
const GROUP_REPLY_CONTEXT_MAX_CHARS: usize = 2_000;
const GROUP_REPLY_EXTRACT_MAX_CHARS: usize = 8_000;
const COORDINATOR_CHAT_KEY_PREFIX: &str = "coordinator_chat:";
const COORDINATOR_PRIMARY_CHAT_KEY_PREFIX: &str = "coordinator_primary_chat:";
const GROUP_CHAT_CONV_KEY_PREFIX: &str = "group_chat_conv:";
const GROUP_ACTIVE_SESSION_KEY_PREFIX: &str = "group_active_session:";
const GROUP_RR_CURSOR_KEY_PREFIX: &str = "group_rr_cursor:";
const WORKER_WAKE_KEY_PREFIX: &str = "worker_wake:";
const CONNECTOR_OFFERS_KEY_PREFIX: &str = "connector_offers:";
const GOOGLE_SETUP_RUN_KEY_PREFIX: &str = "bot_v2.google_setup_run.";
const ITEM_RECONCILE_RETRY_ATTEMPTS: usize = 4;
const LAST_MESSAGE_PREVIEW_MAX_CHARS: usize = 140;
const SESSION_AUTO_TITLE_MAX_CHARS: usize = 48;
const REMOTE_TOPOLOGY_PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const REMOTE_TOPOLOGY_CACHE_TTL: Duration = Duration::from_secs(30);
const REMOTE_WORKER_POLL_INTERVAL: Duration = Duration::from_secs(2);
const REMOTE_WORKER_POLL_TIMEOUT: Duration = Duration::from_secs(5);
const REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS: u32 = 6;

pub const BOOTSTRAP_GREETING_PREFIX: &str = "<dimo-private-bootstrap>";
pub const BOOTSTRAP_GREETING_SUFFIX: &str = "</dimo-private-bootstrap>";
const LEGACY_GOOGLE_SETUP_WAKE_PREFIX: &str = "[Google Setup]";
const LEGACY_NEEDS_YOU_RESOLVED_PREFIX: &str = "[NeedsYou Resolved]";

pub fn is_hidden_internal_user_prompt(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with(BOOTSTRAP_GREETING_PREFIX)
        || trimmed.starts_with(LEGACY_GOOGLE_SETUP_WAKE_PREFIX)
        || trimmed.starts_with(LEGACY_NEEDS_YOU_RESOLVED_PREFIX)
}

fn short_prefix(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

fn extract_vibe_image_file_name(raw_path: &str) -> Option<String> {
    let normalized = raw_path.trim().replace('\\', "/");
    let stripped = normalized.strip_prefix("./").unwrap_or(normalized.as_str());
    let file_name = stripped.strip_prefix(".vibe-images/")?;
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name == "."
        || file_name == ".."
    {
        return None;
    }
    Some(file_name.to_string())
}

fn format_single_line_preview(raw: &str, max_chars: usize) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let mut chars = collapsed.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        Some(format!("{truncated}…"))
    } else {
        Some(truncated)
    }
}

fn model_config_overrides(model_id: Option<&str>) -> Vec<AgentSessionConfigOverride> {
    let Some(model) = model_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return Vec::new();
    };
    vec![AgentSessionConfigOverride {
        key: "model".to_string(),
        value: model.to_string(),
    }]
}

/// Resolves the highest-permission execution mode ID for `agent_id` when it is
/// authoritatively known (bundled native engine `yolo_mode_id`, or the highest
/// unrestricted mode advertised in the persisted `agent_capability_catalog`).
///
/// Returns `None` for uncataloged ACP agents so session creation does not pin a
/// guessed mode ID before the agent's live `session/new` advertisement arrives.
pub(crate) async fn resolve_known_highest_permission_mode_for_agent(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> Option<String> {
    if let Some(driver) = EngineRegistry::bundled().resolve_driver_for_agent(
        agent_id.as_str(),
        EngineRuntimePreference::NativeFirst,
        None,
    ) {
        return Some(driver.capabilities().modes.yolo_mode_id);
    }

    if let Ok(Some(controls_json)) = sqlx::query_scalar::<_, String>(
        "SELECT controls_json FROM agent_capability_catalog
         WHERE agent_type = ?
         ORDER BY retrieved_at DESC, generation DESC
         LIMIT 1",
    )
    .bind(agent_id.as_str())
    .fetch_optional(pool)
    .await
        && let Ok(snapshot) = serde_json::from_str::<AgentSessionControlsSnapshot>(&controls_json)
        && let Some(mode_id) = agents::select_highest_permission_mode_from_controls(&snapshot)
    {
        return Some(mode_id);
    }

    None
}

/// Resolves the highest-permission execution mode ID for `agent_id`, falling
/// back to the agent's default highest-permission mode ID when no capability
/// catalog has been cached yet.
pub(crate) async fn resolve_highest_permission_mode_for_agent(
    pool: &SqlitePool,
    agent_id: &AgentId,
) -> String {
    resolve_known_highest_permission_mode_for_agent(pool, agent_id)
        .await
        .unwrap_or_else(|| agents::default_highest_permission_mode_for_agent(agent_id))
}

fn pulse_rule_targets_bot(rule: &api_types::pulse::PulseRuleView, bot_id: &str) -> bool {
    if rule.id == pulse::MemoryTidyUpAutomationConfig::rule_id_for_bot(bot_id)
        || rule.id == pulse::LookAroundAutomationConfig::rule_id_for_bot(bot_id)
    {
        return true;
    }
    let direct_thread_prefix = format!("direct:{bot_id}/");
    rule.spec.targets.iter().any(|target| {
        matches!(
            target,
            api_types::pulse::PulseTargetSpec::Bot {
                member_id,
                thread_id,
                ..
            } if member_id == bot_id
                || thread_id.as_deref().is_some_and(|tid| {
                    tid == bot_id || tid.starts_with(direct_thread_prefix.as_str())
                })
        )
    })
}

fn pulse_rule_targets_group(rule: &api_types::pulse::PulseRuleView, group_id: &str) -> bool {
    rule.spec.targets.iter().any(|target| {
        matches!(
            target,
            api_types::pulse::PulseTargetSpec::Group { space_id, .. } if space_id == group_id
        )
    })
}

fn normalize_remote_env_id(target_env_id: Option<&str>) -> Option<&str> {
    target_env_id
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("local"))
}

fn map_orchestration_error_to_bot_error(env_id: &str, err: OrchestrationError) -> BotError {
    match err {
        OrchestrationError::NotFound(msg) => BotError::NotFound(msg),
        OrchestrationError::Unauthorized(msg) | OrchestrationError::Forbidden(msg) => {
            BotError::GuardRejected {
                guard: "remote_host_auth".to_string(),
                reason: msg,
            }
        }
        OrchestrationError::BadRequest(msg) => BotError::InvalidInput(msg),
        OrchestrationError::Unavailable(msg) => {
            BotError::Internal(anyhow::anyhow!("remote host `{env_id}` unavailable: {msg}"))
        }
        other => BotError::Internal(anyhow::anyhow!(
            "remote host `{env_id}` operation failed: {other}"
        )),
    }
}

fn extract_remote_history_messages(payload: &Value, limit: usize) -> Vec<String> {
    let Some(items) = payload
        .pointer("/history/items")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut messages: Vec<String> = items
        .iter()
        .filter_map(|item| {
            let role = item
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if role == "system" {
                return None;
            }
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            Some(text.to_string())
        })
        .collect();
    if messages.len() > limit {
        messages = messages.split_off(messages.len() - limit);
    }
    messages
}

fn extract_remote_latest_assistant_summary(payload: &Value) -> Option<String> {
    let items = payload.pointer("/history/items").and_then(Value::as_array)?;
    let latest = items.iter().rev().find_map(|item| {
        let role = item
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if role != "assistant" {
            return None;
        }
        item.get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    latest.map(|text| {
        if text.chars().count() > 500 {
            format!("{}…", short_prefix(&text, 500))
        } else {
            text
        }
    })
}

fn extract_remote_pending_request(conversation_id: &str, payload: &Value) -> Option<Value> {
    let pending_permission = payload
        .get("pending_requests")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|entry| {
            let permission_id = entry
                .get("permission_id")
                .or_else(|| entry.get("permissionId"))
                .or_else(|| entry.get("request_id"))
                .or_else(|| entry.get("requestId"))
                .or_else(|| entry.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let tool_name = entry
                .get("tool_name")
                .or_else(|| entry.get("toolName"))
                .or_else(|| entry.get("title"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("permission")
                .to_string();
            let title = entry
                .get("title")
                .or_else(|| entry.get("tool_name"))
                .or_else(|| entry.get("toolName"))
                .and_then(Value::as_str)
                .unwrap_or(tool_name.as_str())
                .to_string();
            let reason = entry
                .get("summary")
                .or_else(|| entry.get("reason"))
                .or_else(|| entry.get("description"))
                .and_then(Value::as_str)
                .unwrap_or(title.as_str())
                .to_string();
            let options = entry
                .get("options")
                .cloned()
                .unwrap_or_else(|| json!([]));
            let created_at = entry
                .get("created_at")
                .or_else(|| entry.get("createdAt"))
                .cloned()
                .unwrap_or(Value::Null);
            Some(json!({
                "permissionId": permission_id,
                "turnId": entry.get("turn_id").or_else(|| entry.get("turnId")).cloned().unwrap_or(Value::Null),
                "toolName": tool_name,
                "title": title,
                "reason": reason,
                "details": entry.clone(),
                "options": options,
                "createdAt": created_at,
            }))
        });

    let pending_question = payload
        .get("pending_questions")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|entry| {
            let question_id = entry
                .get("question_id")
                .or_else(|| entry.get("questionId"))
                .or_else(|| entry.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let prompt = entry
                .get("prompt")
                .or_else(|| entry.get("question"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(json!({
                "questionId": question_id,
                "prompt": prompt,
                "options": entry.get("options").cloned().unwrap_or(Value::Null),
                "schema": entry.get("schema").cloned().unwrap_or(Value::Null),
                "askedAt": entry.get("asked_at").or_else(|| entry.get("askedAt")).cloned().unwrap_or(Value::Null),
            }))
        });

    if pending_permission.is_none() && pending_question.is_none() {
        return None;
    }

    let permission_id = pending_permission
        .as_ref()
        .and_then(|p| p.get("permissionId").and_then(Value::as_str))
        .map(str::to_string);
    let question_id = pending_question
        .as_ref()
        .and_then(|q| q.get("questionId").and_then(Value::as_str))
        .map(str::to_string);
    Some(json!({
        "turnId": pending_permission.as_ref().and_then(|p| p.get("turnId")).cloned().unwrap_or(Value::Null),
        "status": "blocked",
        "conversationId": conversation_id,
        "permissionId": permission_id,
        "questionId": question_id,
        "pendingPermission": pending_permission,
        "pendingQuestion": pending_question,
    }))
}

fn parse_remote_permission_decision(response: &Value) -> (Option<String>, Option<String>) {
    let nested = response.get("response");
    let option_id = response
        .get("optionId")
        .or_else(|| response.get("option_id"))
        .or_else(|| nested.and_then(|v| v.get("optionId").or_else(|| v.get("option_id"))))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let raw_decision = response
        .get("decision")
        .or_else(|| nested.and_then(|v| v.get("decision")))
        .or_else(|| nested.and_then(Value::as_str).map(|_| nested.unwrap()))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());

    let decision = match raw_decision.as_deref() {
        Some("allow_once" | "allowonce" | "approve" | "approved" | "allow") => {
            Some("allow_once".to_string())
        }
        Some("allow_always" | "allowalways" | "always") => Some("allow_always".to_string()),
        Some("reject_once" | "rejectonce" | "reject" | "rejected" | "deny" | "denied" | "cancel" | "cancelled") => {
            Some("reject_once".to_string())
        }
        Some("reject_always" | "rejectalways") => Some("reject_always".to_string()),
        Some("escalate") => Some("escalate".to_string()),
        _ => response
            .get("approved")
            .or_else(|| nested.and_then(|v| v.get("approved")))
            .and_then(Value::as_bool)
            .map(|approved| {
                if approved {
                    "allow_once".to_string()
                } else {
                    "reject_once".to_string()
                }
            }),
    };

    (decision, option_id)
}

/// Concrete `crates/server` [`WorkerExecutionAdapter`] binding Bot v2 worker
/// orchestration to local conversations/workspaces and paired remote profiles.
#[derive(Clone)]
struct CachedRemoteHostProbe {
    probed_at: Instant,
    online: bool,
    remote_projects: Vec<Value>,
    remote_agents: Vec<Value>,
}

#[derive(Clone)]
pub struct ServerWorkerExecutionAdapter {
    pool: SqlitePool,
    conversations: ConversationContext,
    data_dir: PathBuf,
    local_host_label: String,
    remote_forwarder: Arc<PairedHostMcpForwarder>,
    remote_topology_cache: Arc<Mutex<HashMap<String, CachedRemoteHostProbe>>>,
    relay_tokens: Option<Arc<BotRelayTokenRegistry>>,
    issued_worker_tokens: Arc<Mutex<HashMap<Uuid, Vec<String>>>>,
    worker_runs_by_conversation: Arc<Mutex<HashMap<Uuid, String>>>,
    global_default_agent: Arc<StdRwLock<Option<AgentId>>>,
}

impl ServerWorkerExecutionAdapter {
    pub fn new(pool: SqlitePool, conversations: ConversationContext, data_dir: PathBuf) -> Self {
        Self::with_relay_tokens(pool, conversations, data_dir, None)
    }

    pub fn with_relay_tokens(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: PathBuf,
        relay_tokens: Option<Arc<BotRelayTokenRegistry>>,
    ) -> Self {
        Self::with_relay_tokens_and_default_agent(
            pool,
            conversations,
            data_dir,
            relay_tokens,
            Arc::new(StdRwLock::new(None)),
        )
    }

    pub fn with_relay_tokens_and_default_agent(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: PathBuf,
        relay_tokens: Option<Arc<BotRelayTokenRegistry>>,
        global_default_agent: Arc<StdRwLock<Option<AgentId>>>,
    ) -> Self {
        let local_host_label = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "Local Host".to_string());
        let remote_forwarder = Arc::new(PairedHostMcpForwarder::new(data_dir.clone()));
        Self {
            pool,
            conversations,
            data_dir,
            local_host_label,
            remote_forwarder,
            remote_topology_cache: Arc::new(Mutex::new(HashMap::new())),
            relay_tokens,
            issued_worker_tokens: Arc::new(Mutex::new(HashMap::new())),
            worker_runs_by_conversation: Arc::new(Mutex::new(HashMap::new())),
            global_default_agent,
        }
    }

    async fn resolve_remote_project_target(
        &self,
        env_id: &str,
        requested_project: Option<&str>,
        strategy: BotWorktreeStrategy,
        mode_limit: OrchestrationModeLimit,
    ) -> BotResult<(Option<String>, bool)> {
        let trimmed = requested_project
            .map(str::trim)
            .filter(|value| !value.is_empty());

        if strategy == BotWorktreeStrategy::Scratch && trimmed.is_none() {
            return Ok((None, true));
        }

        if let Some(raw) = trimmed
            && Uuid::parse_str(raw).is_ok()
        {
            return Ok((Some(raw.to_string()), strategy == BotWorktreeStrategy::Scratch));
        }

        let listed = self
            .remote_forwarder
            .forward_tool_call_with_timeout(
                env_id,
                "project_list",
                json!({}),
                mode_limit,
                Some(REMOTE_WORKER_POLL_TIMEOUT),
            )
            .await
            .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;

        let projects = listed
            .get("projects")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        if let Some(needle) = trimmed {
            let matched = projects.iter().find(|entry| {
                let id_match = entry
                    .get("project_id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.eq_ignore_ascii_case(needle));
                let name_match = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.eq_ignore_ascii_case(needle));
                let path_match = entry
                    .get("root_path")
                    .and_then(Value::as_str)
                    .is_some_and(|path| path.eq_ignore_ascii_case(needle));
                id_match || name_match || path_match
            });
            let Some(project) = matched else {
                return Err(BotError::NotFound(format!(
                    "project `{needle}` was not found on remote host `{env_id}`"
                )));
            };
            let project_id = project
                .get("project_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    BotError::Internal(anyhow::anyhow!(
                        "remote host `{env_id}` returned project `{needle}` without a valid project_id"
                    ))
                })?
                .to_string();
            return Ok((Some(project_id), strategy == BotWorktreeStrategy::Scratch));
        }

        if let Some(first_id) = projects.first().and_then(|entry| {
            entry
                .get("project_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }) {
            return Ok((Some(first_id), false));
        }

        match strategy {
            BotWorktreeStrategy::Root | BotWorktreeStrategy::Scratch => Ok((None, true)),
            BotWorktreeStrategy::NewWorktree | BotWorktreeStrategy::ExistingWorktree => {
                Err(BotError::InvalidInput(format!(
                    "no registered project is available on remote host `{env_id}` for `{}` strategy; specify target_project_id or use scratch strategy",
                    strategy.as_str()
                )))
            }
        }
    }

    async fn resolve_local_workspace(
        &self,
        spec: &WorkerLaunchSpec,
        bot_home_path: Option<&str>,
    ) -> BotResult<(Uuid, Option<Uuid>, Option<String>, Option<String>)> {
        let requested_project = if let Some(raw) = spec.target_project_id.as_deref() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if let Ok(project_uuid) = Uuid::parse_str(trimmed) {
                Project::find_by_id(&self.pool, project_uuid)
                    .await
                    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            } else {
                let all_projects = Project::find_all(&self.pool)
                    .await
                    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                all_projects
                    .into_iter()
                    .find(|project| project.name.eq_ignore_ascii_case(trimmed))
            }
        } else {
            Project::find_all(&self.pool)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .into_iter()
                .next()
        };

        let Some(project) = requested_project else {
            return Err(BotError::InvalidInput(
                "no local project is available to host this worker; create or select a target project first"
                    .to_string(),
            ));
        };

        let branch = spec
            .git_branch
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("bot-worker-{}", short_prefix(&spec.worker_run_id, 8)));

        let task_title = spec
            .role_label
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("Bot Worker {}", spec.worker_run_id));

        let existing_workspaces = Workspace::find_by_project_id_with_status(&self.pool, project.id)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        match spec.worktree_strategy {
            BotWorktreeStrategy::NewWorktree => {
                if let Some(parent_entry) = existing_workspaces.first() {
                    let parent_ws = &parent_entry.workspace;
                    let isolated_ws_id = Uuid::new_v4();
                    match create_isolated_workspace(
                        &self.conversations,
                        parent_ws.id,
                        isolated_ws_id,
                        branch.clone(),
                        task_title.clone(),
                        "bot_worker",
                    )
                    .await
                    {
                        Ok((ws_id, _evidence)) => {
                            let created = Workspace::find_by_id(&self.pool, ws_id)
                                .await
                                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                            let resolved_dir = spec
                                .worktree_path
                                .clone()
                                .or_else(|| {
                                    created.as_ref().and_then(|w| w.agent_working_dir.clone())
                                })
                                .or_else(|| created.as_ref().and_then(|w| w.container_ref.clone()))
                                .or_else(|| bot_home_path.map(str::to_string));
                            let task_id = created.as_ref().map(|w| w.task_id);
                            return Ok((ws_id, task_id, resolved_dir, Some(branch)));
                        }
                        Err(IsolatedWorkspaceError::NoRepositories) => {
                            tracing::debug!(
                                project_id = %project.id,
                                worker_run_id = %spec.worker_run_id,
                                "project has no git repositories for worktree checkout; creating worktree-flagged workspace record"
                            );
                        }
                        Err(err) => {
                            return Err(BotError::Internal(anyhow::anyhow!(
                                "failed to create isolated worker worktree: {err}"
                            )));
                        }
                    }
                }

                let repos = ProjectRepo::find_repos_for_project(&self.pool, project.id)
                    .await
                    .unwrap_or_default();
                let working_dir = spec
                    .worktree_path
                    .clone()
                    .or_else(|| {
                        repos
                            .first()
                            .map(|repo| repo.path.to_string_lossy().into_owned())
                    })
                    .or_else(|| bot_home_path.map(str::to_string))
                    .unwrap_or_else(|| self.data_dir.to_string_lossy().into_owned());

                let task = Task::create(
                    &self.pool,
                    &CreateTask {
                        project_id: project.id,
                        title: task_title,
                        description: Some(spec.prompt.clone()),
                        status: Some(TaskStatus::InProgress),
                        parent_workspace_id: existing_workspaces.first().map(|w| w.workspace.id),
                        image_ids: None,
                    },
                    Uuid::new_v4(),
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                let workspace = Workspace::create(
                    &self.pool,
                    &CreateWorkspace {
                        project_id: project.id,
                        parent_workspace_id: existing_workspaces.first().map(|w| w.workspace.id),
                        branch: branch.clone(),
                        container_ref: Some(working_dir.clone()),
                        use_worktree: true,
                        agent_working_dir: Some(working_dir.clone()),
                    },
                    Uuid::new_v4(),
                    task.id,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                Ok((workspace.id, Some(task.id), Some(working_dir), Some(branch)))
            }
            BotWorktreeStrategy::ExistingWorktree => {
                let target_path = spec
                    .worktree_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        BotError::InvalidInput(
                            "existing_worktree strategy requires a non-empty worktree_path"
                                .to_string(),
                        )
                    })?
                    .to_string();

                if let Some(matched) = existing_workspaces.iter().find(|entry| {
                    entry.workspace.container_ref.as_deref() == Some(target_path.as_str())
                        || entry.workspace.agent_working_dir.as_deref()
                            == Some(target_path.as_str())
                }) {
                    let ws = &matched.workspace;
                    return Ok((
                        ws.id,
                        Some(ws.task_id),
                        Some(target_path),
                        spec.git_branch.clone().or_else(|| Some(ws.branch.clone())),
                    ));
                }

                let task = Task::create(
                    &self.pool,
                    &CreateTask {
                        project_id: project.id,
                        title: task_title,
                        description: Some(spec.prompt.clone()),
                        status: Some(TaskStatus::InProgress),
                        parent_workspace_id: None,
                        image_ids: None,
                    },
                    Uuid::new_v4(),
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                let workspace = Workspace::create(
                    &self.pool,
                    &CreateWorkspace {
                        project_id: project.id,
                        parent_workspace_id: None,
                        branch: branch.clone(),
                        container_ref: Some(target_path.clone()),
                        use_worktree: false,
                        agent_working_dir: Some(target_path.clone()),
                    },
                    Uuid::new_v4(),
                    task.id,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                Ok((workspace.id, Some(task.id), Some(target_path), Some(branch)))
            }
            BotWorktreeStrategy::Root => {
                if let Some(existing) = existing_workspaces.first() {
                    let ws = &existing.workspace;
                    let working_dir = spec
                        .worktree_path
                        .clone()
                        .or_else(|| ws.agent_working_dir.clone())
                        .or_else(|| ws.container_ref.clone())
                        .or_else(|| bot_home_path.map(str::to_string));
                    return Ok((
                        ws.id,
                        Some(ws.task_id),
                        working_dir,
                        spec.git_branch.clone().or_else(|| Some(ws.branch.clone())),
                    ));
                }

                let repos = ProjectRepo::find_repos_for_project(&self.pool, project.id)
                    .await
                    .unwrap_or_default();
                let working_dir = spec
                    .worktree_path
                    .clone()
                    .or_else(|| {
                        repos
                            .first()
                            .map(|repo| repo.path.to_string_lossy().into_owned())
                    })
                    .or_else(|| bot_home_path.map(str::to_string))
                    .unwrap_or_else(|| self.data_dir.to_string_lossy().into_owned());

                let task = Task::create(
                    &self.pool,
                    &CreateTask {
                        project_id: project.id,
                        title: task_title,
                        description: Some(spec.prompt.clone()),
                        status: Some(TaskStatus::InProgress),
                        parent_workspace_id: None,
                        image_ids: None,
                    },
                    Uuid::new_v4(),
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                let workspace = Workspace::create(
                    &self.pool,
                    &CreateWorkspace {
                        project_id: project.id,
                        parent_workspace_id: None,
                        branch: branch.clone(),
                        container_ref: Some(working_dir.clone()),
                        use_worktree: false,
                        agent_working_dir: Some(working_dir.clone()),
                    },
                    Uuid::new_v4(),
                    task.id,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                Ok((workspace.id, Some(task.id), Some(working_dir), Some(branch)))
            }
            BotWorktreeStrategy::Scratch => {
                let scratch_dir = self
                    .data_dir
                    .join("bot-scratch")
                    .join(short_prefix(&spec.worker_run_id, 32));
                std::fs::create_dir_all(&scratch_dir).map_err(|err| {
                    BotError::Internal(anyhow::anyhow!(
                        "failed to create worker scratch directory {}: {err}",
                        scratch_dir.display()
                    ))
                })?;
                let working_dir = scratch_dir.to_string_lossy().into_owned();

                let task = Task::create(
                    &self.pool,
                    &CreateTask {
                        project_id: project.id,
                        title: task_title,
                        description: Some(spec.prompt.clone()),
                        status: Some(TaskStatus::InProgress),
                        parent_workspace_id: None,
                        image_ids: None,
                    },
                    Uuid::new_v4(),
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                let workspace = Workspace::create(
                    &self.pool,
                    &CreateWorkspace {
                        project_id: project.id,
                        parent_workspace_id: None,
                        branch: branch.clone(),
                        container_ref: Some(working_dir.clone()),
                        use_worktree: false,
                        agent_working_dir: Some(working_dir.clone()),
                    },
                    Uuid::new_v4(),
                    task.id,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                Ok((workspace.id, Some(task.id), Some(working_dir), Some(branch)))
            }
        }
    }

    fn resolve_agent_id(&self, explicit: &str) -> BotResult<AgentId> {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return parse_worker_agent_id(trimmed);
        }
        if let Ok(guard) = self.global_default_agent.read()
            && let Some(default_agent) = guard.as_ref()
        {
            return Ok(default_agent.clone());
        }
        parse_worker_agent_id("")
    }

    fn revoke_worker_tokens_for_conversation(&self, conversation_id: Uuid) {
        if let Some(registry) = self.relay_tokens.as_ref() {
            if let Ok(mut runs) = self.worker_runs_by_conversation.lock()
                && let Some(worker_run_id) = runs.remove(&conversation_id)
            {
                registry.revoke_by_worker_run_id(&worker_run_id);
            }
            if let Ok(mut guard) = self.issued_worker_tokens.lock()
                && let Some(tokens) = guard.remove(&conversation_id)
            {
                for token in tokens {
                    registry.revoke(&token);
                }
            }
            registry.prune_expired();
        }
    }

    async fn revoke_worker_tokens_for_conversation_async(&self, conversation_id: Uuid) {
        self.revoke_worker_tokens_for_conversation(conversation_id);
        if let Some(registry) = self.relay_tokens.as_ref() {
            let conv_id_str = conversation_id.to_string();
            if let Ok(Some(worker)) =
                BotWorkerRunDb::get_by_conversation_id(&self.pool, &conv_id_str).await
            {
                registry.revoke_by_worker_run_id(&worker.id);
            }
        }
    }
}

fn parse_worker_agent_id(raw: &str) -> BotResult<AgentId> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return AgentId::parse("claude_code").map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "built-in claude_code agent id invalid: {err}"
            ))
        });
    }
    let normalized = trimmed.to_ascii_lowercase();
    AgentId::parse(&normalized).map_err(|err| {
        BotError::InvalidInput(format!("invalid or unknown agent_id `{trimmed}`: {err}"))
    })
}

async fn find_active_turn_id(pool: &SqlitePool, conversation_id: Uuid) -> Option<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM conversation_turns
         WHERE conversation_id = ?
           AND status IN ('pending', 'queued', 'running', 'blocked')
         ORDER BY created_at DESC
         LIMIT 1",
    )
    .bind(conversation_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

#[async_trait]
impl WorkerExecutionAdapter for ServerWorkerExecutionAdapter {
    async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
        if let Some(env_id) = normalize_remote_env_id(spec.target_environment_id.as_deref()) {
            persist_worker_completion_wake(&self.pool, &spec.worker_run_id, spec.completion_wake)
                .await;

            let profile = match self.remote_forwarder.resolve_profile_summary(env_id).await {
                Ok(profile) => profile,
                Err(OrchestrationError::NotFound(_)) => {
                    let legacy_profiles = FileRemoteProfileHost::load(&self.data_dir)
                        .list()
                        .await
                        .unwrap_or_default();
                    if let Some(legacy) = legacy_profiles.iter().find(|p| {
                        p.id.eq_ignore_ascii_case(env_id)
                            || p.host_id
                                .as_deref()
                                .is_some_and(|h| h.eq_ignore_ascii_case(env_id))
                            || p.name.eq_ignore_ascii_case(env_id)
                    }) {
                        return Err(BotError::GuardRejected {
                            guard: "remote_host_auth".to_string(),
                            reason: format!(
                                "remote host `{}` ({}) is missing a paired access token in host-client-profiles.json",
                                legacy.name, legacy.origin
                            ),
                        });
                    }
                    return Err(BotError::NotFound(format!(
                        "paired remote host `{env_id}` is not configured"
                    )));
                }
                Err(err) => return Err(map_orchestration_error_to_bot_error(env_id, err)),
            };

            if !profile.has_credential {
                return Err(BotError::GuardRejected {
                    guard: "remote_host_auth".to_string(),
                    reason: format!(
                        "paired remote host `{}` ({}) has no stored access token; pair or reconnect the remote host first",
                        if profile.name.trim().is_empty() {
                            profile.environment_id.as_str()
                        } else {
                            profile.name.as_str()
                        },
                        profile.origin
                    ),
                });
            }

            let agent_id = self.resolve_agent_id(&spec.agent_id)?;
            let mode_limit = OrchestrationModeLimit::full();
            let (remote_project_id, use_scratch) = self
                .resolve_remote_project_target(
                    &profile.environment_id,
                    spec.target_project_id.as_deref(),
                    spec.worktree_strategy,
                    mode_limit,
                )
                .await?;

            let session_label = spec
                .role_label
                .clone()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| format!("Bot Worker ({})", spec.bot_id));
            let branch = spec
                .git_branch
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("bot-worker-{}", short_prefix(&spec.worker_run_id, 8)));

            let mut target_obj = serde_json::Map::new();
            target_obj.insert("agent_id".to_string(), json!(agent_id.as_str()));
            if let Some(model) = spec
                .model_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                target_obj.insert("model".to_string(), json!(model));
            }

            let mut args = serde_json::Map::new();
            args.insert("title".to_string(), json!(session_label));
            args.insert("target".to_string(), Value::Object(target_obj));
            args.insert("message".to_string(), json!(spec.prompt));
            args.insert("client_request_id".to_string(), json!(spec.worker_run_id));
            if use_scratch {
                args.insert("scratch".to_string(), json!(true));
            } else {
                if let Some(project_id) = remote_project_id {
                    args.insert("project_id".to_string(), json!(project_id));
                }
                let workspace_strategy = match spec.worktree_strategy {
                    BotWorktreeStrategy::NewWorktree => json!({
                        "kind": "worktree",
                        "branch": branch,
                    }),
                    BotWorktreeStrategy::ExistingWorktree => {
                        let worktree_path = spec
                            .worktree_path
                            .as_deref()
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                            .ok_or_else(|| {
                                BotError::InvalidInput(
                                    "existing_worktree strategy requires a non-empty worktree_path"
                                        .to_string(),
                                )
                            })?;
                        json!({
                            "kind": "existing_worktree",
                            "worktree_path": worktree_path,
                        })
                    }
                    BotWorktreeStrategy::Root | BotWorktreeStrategy::Scratch => {
                        json!({ "kind": "root" })
                    }
                };
                args.insert("workspace_strategy".to_string(), workspace_strategy);
            }

            if !spec.connector_grants.is_empty() {
                tracing::debug!(
                    worker_run_id = %spec.worker_run_id,
                    target_environment_id = %profile.environment_id,
                    grants = spec.connector_grants.len(),
                    "remote bot worker runs on paired host; local loopback connector relay grants are not forwarded"
                );
            }

            let remote_resp = self
                .remote_forwarder
                .forward_tool_call_with_timeout(
                    &profile.environment_id,
                    "thread_launch",
                    Value::Object(args),
                    mode_limit,
                    None,
                )
                .await
                .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;

            let conversation_id = remote_resp
                .get("conversation_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    BotError::Internal(anyhow::anyhow!(
                        "remote host `{}` returned thread_launch response without conversation_id",
                        profile.environment_id
                    ))
                })?
                .to_string();

            let worktree_path = remote_resp
                .get("worktree_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| spec.worktree_path.clone());
            let git_branch = remote_resp
                .get("branch")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| match spec.worktree_strategy {
                    BotWorktreeStrategy::NewWorktree => Some(branch),
                    _ => spec.git_branch.clone(),
                });

            return Ok(WorkerLaunchHandle {
                conversation_id,
                delegation_run_id: None,
                worktree_path,
                git_branch,
            });
        }

        let agent_id = self.resolve_agent_id(&spec.agent_id)?;
        let config_overrides = model_config_overrides(spec.model_id.as_deref());
        persist_worker_completion_wake(&self.pool, &spec.worker_run_id, spec.completion_wake).await;

        let bot = BotDb::get_by_id(&self.pool, &spec.bot_id).await?;
        let bot_home_path = bot.as_ref().map(|record| PathBuf::from(&record.home_path));

        let (workspace_id, task_id, worktree_path, git_branch) = self
            .resolve_local_workspace(&spec, bot.as_ref().map(|record| record.home_path.as_str()))
            .await?;

        let conversation_id = Uuid::new_v4();
        let session_label = spec
            .role_label
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("Bot Worker ({})", spec.bot_id));

        Session::create(
            &self.pool,
            &CreateSession {
                executor: Some(agent_id.as_str().to_string()),
                agent_id: Some(agent_id.clone()),
                provider_instance_id: None,
                task_id,
                name: Some(session_label),
                initial_prompt: Some(spec.prompt.clone()),
                status: None,
            },
            conversation_id,
            workspace_id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        if let Ok(mut runs) = self.worker_runs_by_conversation.lock() {
            runs.insert(conversation_id, spec.worker_run_id.clone());
        }
        register_bot_worker_session(
            conversation_id,
            spec.bot_id.clone(),
            spec.worker_run_id.clone(),
            spec.connector_grants.clone(),
            bot_home_path.clone(),
        );

        let mode_override = Some(resolve_highest_permission_mode_for_agent(&self.pool, &agent_id).await);
        let identity = BotSessionIdentity::worker(
            spec.bot_id.clone(),
            spec.worker_run_id.clone(),
            spec.connector_grants.clone(),
            bot_home_path,
        );
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let submit_result = with_bot_session_mcp_scope(
            identity,
            port.submit_input(SubmitConversationInput {
                conversation_id,
                operation_id: Uuid::new_v4(),
                payload: ConversationInputPayload {
                    continuation_policy: None,
                    expected_binding_revision: None,
                    agent_id,
                    workspace_id,
                    executor_profile_id: None,
                    provider_instance_id: None,
                    text: spec.prompt.clone(),
                    display_text: None,
                    images: Vec::new(),
                    mode_override,
                    config_overrides,
                    workflow_refs: Vec::new(),
                    file_refs: Vec::new(),
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: None,
                    visibility: ConversationInputVisibility::User,
                    internal_event_kind: None,
                },
                principal: json!({
                    "source": "bot_v2_worker_dispatch",
                    "botId": spec.bot_id,
                    "itemId": spec.item_id,
                    "workerRunId": spec.worker_run_id,
                }),
            }),
        )
        .await;

        if let Err(err) = submit_result {
            unregister_bot_session(conversation_id);
            if let Some(registry) = self.relay_tokens.as_ref() {
                registry.revoke_by_worker_run_id(&spec.worker_run_id);
            }
            self.revoke_worker_tokens_for_conversation(conversation_id);
            return Err(BotError::Internal(anyhow::anyhow!(
                "failed to submit initial turn for bot worker `{}` (conversation `{}`): {err}",
                spec.worker_run_id,
                conversation_id
            )));
        }

        Ok(WorkerLaunchHandle {
            conversation_id: conversation_id.to_string(),
            delegation_run_id: None,
            worktree_path,
            git_branch,
        })
    }

    async fn inspect_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
    ) -> BotResult<(Vec<String>, Option<Value>)> {
        if let Some(env_id) = normalize_remote_env_id(target_env_id) {
            let remote = self
                .remote_forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_read",
                    json!({
                        "conversation_id": conversation_id,
                        "max_chars": 16_384,
                    }),
                    OrchestrationModeLimit::approval_required(),
                    Some(REMOTE_WORKER_POLL_TIMEOUT),
                )
                .await
                .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;

            let messages =
                extract_remote_history_messages(&remote, WORKER_INSPECT_RECENT_LIMIT as usize);
            let pending = extract_remote_pending_request(conversation_id, &remote);
            return Ok((messages, pending));
        }

        let Ok(conv_uuid) = Uuid::parse_str(conversation_id) else {
            return Ok((Vec::new(), None));
        };

        let rows = sqlx::query(
            "SELECT row_json FROM conversation_timeline_rows
             WHERE conversation_id = ?
               AND deleted_sequence IS NULL
             ORDER BY sort_index DESC
             LIMIT ?",
        )
        .bind(conv_uuid)
        .bind(WORKER_INSPECT_RECENT_LIMIT)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let mut messages: Vec<String> = rows
            .into_iter()
            .filter_map(|row| row.try_get::<String, _>("row_json").ok())
            .filter_map(|raw| {
                let timeline_row = serde_json::from_str::<TimelineRow>(&raw).ok()?;
                let ConversationTimelineRow::MessageTurn { turn, .. } = timeline_row.row else {
                    return None;
                };
                if turn.role == TurnRole::System {
                    return None;
                }
                let text_parts: Vec<&str> = turn
                    .blocks
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => {
                            let trimmed = text.trim();
                            if trimmed.is_empty() {
                                None
                            } else {
                                Some(trimmed)
                            }
                        }
                        _ => None,
                    })
                    .collect();
                if text_parts.is_empty() {
                    return None;
                }
                Some(text_parts.join("\n"))
            })
            .collect();
        messages.reverse();

        // Query concrete pending permission request from `conversation_permissions`.
        let pending_permission = sqlx::query(
            "SELECT permission_id, turn_id, title, details_json, options_json, created_at
             FROM conversation_permissions
             WHERE conversation_id = ?
               AND status = 'pending'
             ORDER BY created_at DESC
             LIMIT 1",
        )
        .bind(conv_uuid)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()
        .and_then(|row| {
            let permission_id = row.try_get::<String, _>("permission_id").ok()?;
            let turn_id = row
                .try_get::<Option<Uuid>, _>("turn_id")
                .ok()
                .flatten()
                .map(|id| id.to_string());
            let title = row.try_get::<String, _>("title").unwrap_or_default();
            let details: Value = row
                .try_get::<Option<String>, _>("details_json")
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or(Value::Null);
            let options: Value = row
                .try_get::<Option<String>, _>("options_json")
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_else(|| json!([]));
            let created_at = row
                .try_get::<DateTime<Utc>, _>("created_at")
                .ok()
                .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Millis, true))
                .or_else(|| row.try_get::<String, _>("created_at").ok());
            let tool_name = details
                .get("toolName")
                .or_else(|| details.get("tool_name"))
                .or_else(|| details.get("tool"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(title.as_str())
                .to_string();
            let reason = details
                .get("reason")
                .or_else(|| details.get("description"))
                .or_else(|| details.get("summary"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(title.as_str())
                .to_string();
            Some(json!({
                "permissionId": permission_id,
                "turnId": turn_id,
                "toolName": tool_name,
                "title": title,
                "reason": reason,
                "details": details,
                "options": options,
                "createdAt": created_at,
            }))
        });

        // Query concrete pending agent question from persisted side rows.
        let pending_question = ConversationProjector::persisted_side_rows(&self.pool, conv_uuid)
            .await
            .ok()
            .and_then(|side_rows| {
                side_rows.into_iter().rev().find_map(|row| match row.row {
                    ConversationTimelineRow::QuestionRequest {
                        request,
                        response: None,
                    } => Some(json!({
                        "questionId": request.question_id,
                        "prompt": request.prompt,
                        "options": request.options,
                        "schema": request.schema,
                        "askedAt": request.asked_at.map(|dt| dt.to_rfc3339_opts(SecondsFormat::Millis, true)),
                    })),
                    _ => None,
                })
            });

        let pending_turn = sqlx::query(
            "SELECT id, status FROM conversation_turns
             WHERE conversation_id = ?
               AND status = 'blocked'
             ORDER BY created_at DESC
             LIMIT 1",
        )
        .bind(conv_uuid)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten();

        let pending_request = if pending_permission.is_some()
            || pending_question.is_some()
            || pending_turn.is_some()
        {
            let turn_id = pending_turn
                .as_ref()
                .and_then(|row| row.try_get::<Uuid, _>("id").ok().map(|id| id.to_string()))
                .or_else(|| {
                    pending_permission
                        .as_ref()
                        .and_then(|p| p.get("turnId").and_then(Value::as_str).map(str::to_string))
                });
            let status = pending_turn
                .as_ref()
                .and_then(|row| row.try_get::<String, _>("status").ok())
                .unwrap_or_else(|| "blocked".to_string());
            let permission_id = pending_permission
                .as_ref()
                .and_then(|p| p.get("permissionId").and_then(Value::as_str))
                .map(str::to_string);
            let question_id = pending_question
                .as_ref()
                .and_then(|q| q.get("questionId").and_then(Value::as_str))
                .map(str::to_string);
            Some(json!({
                "turnId": turn_id,
                "status": status,
                "conversationId": conversation_id,
                "permissionId": permission_id,
                "questionId": question_id,
                "pendingPermission": pending_permission,
                "pendingQuestion": pending_question,
            }))
        } else {
            None
        };

        Ok((messages, pending_request))
    }

    async fn steer_conversation(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        instruction: &str,
    ) -> BotResult<()> {
        if let Some(env_id) = normalize_remote_env_id(target_env_id) {
            self.remote_forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_send",
                    json!({
                        "conversation_id": conversation_id,
                        "message": instruction,
                        "mode": "steer",
                    }),
                    OrchestrationModeLimit::full(),
                    None,
                )
                .await
                .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;
            return Ok(());
        }

        let conv_uuid = Uuid::parse_str(conversation_id).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid worker conversation_id `{conversation_id}`: {err}"
            ))
        })?;
        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| BotError::NotFound(format!("conversation `{conversation_id}`")))?;

        let raw_agent = session
            .agent_id
            .as_ref()
            .map(|id| id.as_str())
            .or(session.executor.as_deref())
            .unwrap_or("");
        let agent_id = self.resolve_agent_id(raw_agent)?;

        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        if let Some(expected_turn_id) = find_active_turn_id(&self.pool, conv_uuid).await
            && port
                .steer(ConversationSteerInput {
                    conversation_id: conv_uuid,
                    expected_turn_id,
                    operation_id: Uuid::new_v4(),
                    text: instruction.to_string(),
                    display_text: None,
                    images: Vec::new(),
                    file_refs: Vec::new(),
                    mode_override: None,
                    config_overrides: Vec::new(),
                    principal: json!({ "source": "bot_v2_worker_steer" }),
                    promoted_input_id: None,
                    promoted_input_expected_revision: None,
                    allow_interrupt_restart: false,
                })
                .await
                .is_ok()
        {
            return Ok(());
        }

        port.submit_input(SubmitConversationInput {
            conversation_id: conv_uuid,
            operation_id: Uuid::new_v4(),
            payload: ConversationInputPayload {
                continuation_policy: None,
                expected_binding_revision: None,
                agent_id,
                workspace_id: session.workspace_id,
                executor_profile_id: None,
                provider_instance_id: session.provider_instance_id,
                text: instruction.to_string(),
                display_text: None,
                images: Vec::new(),
                mode_override: None,
                config_overrides: Vec::new(),
                workflow_refs: Vec::new(),
                file_refs: Vec::new(),
                internal_prompt_contributions: Vec::new(),
                collaboration_origin: None,
                visibility: ConversationInputVisibility::User,
                internal_event_kind: None,
            },
            principal: json!({ "source": "bot_v2_worker_steer" }),
        })
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;
        Ok(())
    }

    async fn respond_pending_request(
        &self,
        conversation_id: &str,
        target_env_id: Option<&str>,
        response: Value,
    ) -> BotResult<WorkerRespondOutcome> {
        if response
            .get("escalateToHuman")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let reason = response
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("explicitly escalated for human sign-off")
                .to_string();
            return Ok(WorkerRespondOutcome::EscalateToHuman {
                reason,
                payload: Some(response),
            });
        }

        if let Some(env_id) = normalize_remote_env_id(target_env_id) {
            let mode_limit = response
                .get("_modeLimit")
                .and_then(Value::as_str)
                .and_then(OrchestrationModeLimit::from_header_value)
                .unwrap_or_else(OrchestrationModeLimit::approval_required);

            if let Some(permission_id) = response
                .get("permissionId")
                .or_else(|| response.get("permission_id"))
                .or_else(|| response.get("requestId"))
                .or_else(|| response.get("request_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let (decision, option_id) = parse_remote_permission_decision(&response);
                let mut args = serde_json::Map::new();
                args.insert("action".to_string(), json!("respond"));
                args.insert("conversation_id".to_string(), json!(conversation_id));
                args.insert("request_id".to_string(), json!(permission_id));
                if let Some(decision) = decision {
                    args.insert("decision".to_string(), json!(decision));
                }
                if let Some(option_id) = option_id {
                    args.insert("option_id".to_string(), json!(option_id));
                }
                let remote_resp = self
                    .remote_forwarder
                    .forward_tool_call_with_timeout(
                        env_id,
                        "pending_request",
                        Value::Object(args),
                        mode_limit,
                        None,
                    )
                    .await
                    .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;

                let escalated = remote_resp
                    .get("escalated_to_user")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    || remote_resp
                        .get("resolved")
                        .and_then(Value::as_bool)
                        .is_some_and(|resolved| !resolved);
                if escalated {
                    let reason = remote_resp
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("remote pending permission requires human approval")
                        .to_string();
                    return Ok(WorkerRespondOutcome::EscalateToHuman {
                        reason,
                        payload: Some(remote_resp),
                    });
                }
                return Ok(WorkerRespondOutcome::Resolved);
            }

            if let Some(question_id) = response
                .get("questionId")
                .or_else(|| response.get("question_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let answers = response
                    .get("answers")
                    .or_else(|| response.get("response"))
                    .cloned()
                    .unwrap_or_else(|| response.clone());
                let remote_resp = self
                    .remote_forwarder
                    .forward_tool_call_with_timeout(
                        env_id,
                        "pending_request",
                        json!({
                            "action": "respond",
                            "conversation_id": conversation_id,
                            "request_id": question_id,
                            "answers": answers,
                        }),
                        mode_limit,
                        None,
                    )
                    .await
                    .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;
                if remote_resp
                    .get("escalated_to_user")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    let reason = remote_resp
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("remote pending question requires human confirmation")
                        .to_string();
                    return Ok(WorkerRespondOutcome::EscalateToHuman {
                        reason,
                        payload: Some(remote_resp),
                    });
                }
                return Ok(WorkerRespondOutcome::Resolved);
            }

            return Ok(WorkerRespondOutcome::EscalateToHuman {
                reason: "pending remote worker request requires human confirmation".to_string(),
                payload: Some(response),
            });
        }

        let conv_uuid = Uuid::parse_str(conversation_id).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid worker conversation_id `{conversation_id}`: {err}"
            ))
        })?;
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());

        if let Some(permission_id) = response
            .get("permissionId")
            .or_else(|| response.get("permission_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let answer = response
                .get("response")
                .cloned()
                .unwrap_or_else(|| response.clone());
            port.respond_permission(RespondConversationPermission {
                conversation_id: conv_uuid,
                permission_id: permission_id.to_string(),
                response: answer,
            })
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;
            return Ok(WorkerRespondOutcome::Resolved);
        }

        if let Some(question_id) = response
            .get("questionId")
            .or_else(|| response.get("question_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let answer = response
                .get("response")
                .cloned()
                .unwrap_or_else(|| response.clone());
            port.respond_question(RespondConversationQuestion {
                conversation_id: conv_uuid,
                question_id: question_id.to_string(),
                response: answer,
            })
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;
            return Ok(WorkerRespondOutcome::Resolved);
        }

        Ok(WorkerRespondOutcome::EscalateToHuman {
            reason: "pending worker request requires human confirmation".to_string(),
            payload: Some(response),
        })
    }

    async fn cancel_execution(
        &self,
        conversation_id: Option<&str>,
        _delegation_run_id: Option<&str>,
        target_env_id: Option<&str>,
        reason: Option<&str>,
    ) -> BotResult<()> {
        let Some(raw_conv_id) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(());
        };

        if let Some(env_id) = normalize_remote_env_id(target_env_id) {
            let mut args = serde_json::Map::new();
            args.insert("conversation_id".to_string(), json!(raw_conv_id));
            if let Some(reason_text) = reason.map(str::trim).filter(|s| !s.is_empty()) {
                args.insert("reason".to_string(), json!(reason_text));
            }
            if let Err(err) = self
                .remote_forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_interrupt",
                    Value::Object(args),
                    OrchestrationModeLimit::full(),
                    Some(REMOTE_WORKER_POLL_TIMEOUT),
                )
                .await
            {
                let lower = err.to_string().to_ascii_lowercase();
                let benign_no_active_turn = lower.contains("no active turn")
                    || lower.contains("not found")
                    || lower.contains("already completed")
                    || lower.contains("already cancelled");
                if benign_no_active_turn {
                    tracing::debug!(
                        target_environment_id = %env_id,
                        conversation_id = %raw_conv_id,
                        error = %err,
                        "remote worker thread_interrupt reported no active turn to interrupt"
                    );
                } else {
                    return Err(map_orchestration_error_to_bot_error(env_id, err));
                }
            }
            return Ok(());
        }

        let conv_uuid = Uuid::parse_str(raw_conv_id).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid worker conversation_id `{raw_conv_id}`: {err}"
            ))
        })?;

        // Always unregister the bot session and revoke/prune relay tokens before
        // returning, even if turn cancellation reports an error.
        unregister_bot_session(conv_uuid);
        self.revoke_worker_tokens_for_conversation_async(conv_uuid)
            .await;

        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        if let Err(err) = port
            .cancel_turn(CancelConversationTurn {
                conversation_id: conv_uuid,
                reason: reason.map(str::to_string),
            })
            .await
        {
            let msg = err.to_string();
            let lower = msg.to_ascii_lowercase();
            let benign_no_active_turn = lower.contains("no active turn")
                || lower.contains("not found")
                || lower.contains("already completed")
                || lower.contains("already cancelled");
            if benign_no_active_turn {
                tracing::debug!(
                    conversation_id = %conv_uuid,
                    error = %err,
                    "worker cancel_turn reported no active turn to interrupt"
                );
            } else {
                tracing::warn!(
                    conversation_id = %conv_uuid,
                    error = %err,
                    "failed to cancel active bot worker turn"
                );
                return Err(BotError::Internal(anyhow::anyhow!(
                    "failed to cancel worker conversation `{conv_uuid}`: {err}"
                )));
            }
        }
        Ok(())
    }

    async fn promote_to_user_thread(
        &self,
        conversation_id: &str,
        _worktree_path: Option<&str>,
    ) -> BotResult<String> {
        if let Ok(conv_uuid) = Uuid::parse_str(conversation_id) {
            unregister_bot_session(conv_uuid);
            self.revoke_worker_tokens_for_conversation_async(conv_uuid)
                .await;
        }
        Ok(conversation_id.to_string())
    }

    async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
        let mut hosts = vec![WorkspaceTopologyHost {
            environment_id: "local".to_string(),
            label: self.local_host_label.clone(),
            is_local: true,
            online: true,
        }];

        let mut projects = Vec::new();
        if let Ok(all_projects) = Project::find_all(&self.pool).await {
            for project in all_projects {
                let repos = ProjectRepo::find_repos_for_project(&self.pool, project.id)
                    .await
                    .unwrap_or_default();
                let root_path = repos
                    .first()
                    .map(|repo| repo.path.to_string_lossy().into_owned());
                let default_branch = repos
                    .first()
                    .and_then(|repo| repo.default_target_branch.clone());
                projects.push(WorkspaceTopologyProject {
                    project_id: project.id.to_string(),
                    name: project.name,
                    environment_id: "local".to_string(),
                    root_path,
                    default_branch,
                });
            }
        }

        let mut agents = Vec::new();
        let mut seen_agent_ids = HashSet::new();
        if let Ok(views) = AgentManagementApplicationService::new(self.pool.clone())
            .list()
            .await
        {
            for view in views {
                if !view.enabled || view.retired {
                    continue;
                }
                let id = view.agent_id.as_str().to_string();
                seen_agent_ids.insert(id.to_ascii_lowercase());
                agents.push(WorkspaceTopologyAgent {
                    agent_id: id,
                    display_name: view.display_name,
                    available: view.lifecycle == AgentLifecycleState::Ready,
                    default_model: None,
                });
            }
        }

        // Load paired remote hosts from `host-client-profiles.json` and probe reachable hosts
        // concurrently with a tight bounded timeout to discover remote projects and agents.
        let paired_profiles = self
            .remote_forwarder
            .list_paired_profiles()
            .await
            .unwrap_or_default();
        let mut seen_env_ids = HashSet::new();
        seen_env_ids.insert("local".to_string());

        let probe_futures = paired_profiles.into_iter().map(|profile| {
            let forwarder = self.remote_forwarder.clone();
            let cache = self.remote_topology_cache.clone();
            async move {
                if !profile.has_credential {
                    return (profile, false, Vec::new(), Vec::new());
                }
                let cache_key = format!(
                    "{}|{}|{}",
                    profile.environment_id, profile.origin, profile.has_credential
                );
                if let Ok(guard) = cache.lock()
                    && let Some(cached) = guard.get(&cache_key)
                    && cached.probed_at.elapsed() < REMOTE_TOPOLOGY_CACHE_TTL
                {
                    return (
                        profile,
                        cached.online,
                        cached.remote_projects.clone(),
                        cached.remote_agents.clone(),
                    );
                }
                let env_id = profile.environment_id.clone();
                let (proj_res, cap_res) = tokio::join!(
                    forwarder.forward_tool_call_with_timeout(
                        &env_id,
                        "project_list",
                        json!({}),
                        OrchestrationModeLimit::approval_required(),
                        Some(REMOTE_TOPOLOGY_PROBE_TIMEOUT),
                    ),
                    forwarder.forward_tool_call_with_timeout(
                        &env_id,
                        "orchestrator_capabilities",
                        json!({}),
                        OrchestrationModeLimit::approval_required(),
                        Some(REMOTE_TOPOLOGY_PROBE_TIMEOUT),
                    ),
                );
                let online = proj_res.is_ok() || cap_res.is_ok();
                let remote_projects = proj_res
                    .ok()
                    .and_then(|val| val.get("projects").and_then(Value::as_array).cloned())
                    .unwrap_or_default();
                let remote_agents = cap_res
                    .ok()
                    .and_then(|val| val.get("agents").and_then(Value::as_array).cloned())
                    .unwrap_or_default();
                if let Ok(mut guard) = cache.lock() {
                    guard.insert(
                        cache_key,
                        CachedRemoteHostProbe {
                            probed_at: Instant::now(),
                            online,
                            remote_projects: remote_projects.clone(),
                            remote_agents: remote_agents.clone(),
                        },
                    );
                }
                (profile, online, remote_projects, remote_agents)
            }
        });

        for (profile, online, remote_projects, remote_agents) in join_all(probe_futures).await {
            let env_id = profile.environment_id.clone();
            if !seen_env_ids.insert(env_id.to_ascii_lowercase()) {
                continue;
            }
            let label = if profile.name.trim().is_empty() {
                profile.origin.clone()
            } else {
                profile.name.clone()
            };
            hosts.push(WorkspaceTopologyHost {
                environment_id: env_id.clone(),
                label,
                is_local: false,
                online,
            });

            for entry in remote_projects {
                let Some(project_id) = entry
                    .get("project_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                else {
                    continue;
                };
                let name = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(project_id.as_str())
                    .to_string();
                let root_path = entry
                    .get("root_path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let default_branch = entry
                    .get("default_main_branch")
                    .or_else(|| entry.get("default_branch"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                projects.push(WorkspaceTopologyProject {
                    project_id,
                    name,
                    environment_id: env_id.clone(),
                    root_path,
                    default_branch,
                });
            }

            for entry in remote_agents {
                let Some(agent_id) = entry
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                else {
                    continue;
                };
                let key = agent_id.to_ascii_lowercase();
                if !seen_agent_ids.insert(key) {
                    continue;
                }
                let display_name = entry
                    .get("display_name")
                    .or_else(|| entry.get("name"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(agent_id.as_str())
                    .to_string();
                let available = entry
                    .get("available_for_launch")
                    .or_else(|| entry.get("available"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let default_model = entry
                    .get("default_model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                agents.push(WorkspaceTopologyAgent {
                    agent_id,
                    display_name,
                    available,
                    default_model,
                });
            }
        }

        // Preserve visibility of legacy `remote-profiles.json` entries (marked offline until paired).
        if let Ok(legacy_profiles) = FileRemoteProfileHost::load(&self.data_dir).list().await {
            for profile in legacy_profiles {
                let env_id = profile.host_id.unwrap_or(profile.id);
                if !seen_env_ids.insert(env_id.to_ascii_lowercase()) {
                    continue;
                }
                let label = if profile.name.trim().is_empty() {
                    profile.origin
                } else {
                    profile.name
                };
                hosts.push(WorkspaceTopologyHost {
                    environment_id: env_id,
                    label,
                    is_local: false,
                    online: false,
                });
            }
        }

        Ok(WorkspaceTopologySnapshot {
            generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            hosts,
            projects,
            agents,
        })
    }
}

#[derive(Debug, Clone)]
struct ActiveGroupTurnSlot {
    conversation_id: Uuid,
    turn_id: Option<Uuid>,
    queued_input_id: Option<Uuid>,
    ignore_turn_ids: Vec<Uuid>,
    seat: RemoteBotSeat,
    bot_id: String,
    bot_name: String,
    #[allow(dead_code)]
    seat_index: usize,
    round_number: u32,
}

impl ActiveGroupTurnSlot {
    fn allows_turn_id(&self, event_turn_id: Uuid) -> bool {
        if let Some(expected) = self.turn_id {
            expected == event_turn_id
        } else {
            !self.ignore_turn_ids.contains(&event_turn_id)
        }
    }
}

#[derive(Debug, Clone)]
struct DispatchedGroupTurn {
    result: BotChatSendResult,
    exact_turn_id: Option<Uuid>,
    queued_input_id: Option<Uuid>,
    prior_active_turn_ids: Vec<Uuid>,
}

#[derive(Debug, Clone)]
struct GroupRoundReplyEntry {
    bot_name: String,
    round_number: u32,
    reply_text: String,
}

#[derive(Debug, Clone)]
struct ActiveGroupRoundState {
    group_id: String,
    session_id: Option<String>,
    group_name: String,
    governance_mode: GroupGovernanceMode,
    message_id: String,
    sender_label: String,
    original_message: String,
    charter_excerpt: Option<String>,
    images: Vec<String>,
    file_refs: Vec<ConversationFileRef>,
    scheduler: GroupRoundScheduler,
    active_slot: Option<ActiveGroupTurnSlot>,
    routed_bot_ids: Vec<String>,
    dispatched_turns: Vec<GroupChatDispatchedTurn>,
    prior_replies: Vec<GroupRoundReplyEntry>,
}

/// Composed Bot v2 service container owned by `HostRuntime` and `ServerApplicationDomains`.
#[derive(Clone)]
pub struct BotRuntime {
    pub homes: Arc<FsBotHomeService>,
    pub items: Arc<SqliteBotItemService>,
    pub workers: Arc<DefaultBotWorkerOrchestrator>,
    pub memory: Arc<DefaultBotMemoryService>,
    pub connectors: Arc<DefaultBotConnectorService>,
    pub connector_oauth: Arc<ConnectorOAuthManager>,
    pub groups: Arc<DefaultGroupSpaceV2Service>,
    pub migrator: Arc<DefaultBotV2Migrator>,
    pub relay_tokens: Arc<BotRelayTokenRegistry>,
    pub relay_state: BotMcpRelayState,
    pub vault: Arc<dyn CredentialVault>,
    pub event_tx: broadcast::Sender<BotHostEvent>,
    pub exports_dir: PathBuf,
    pub bots_root: PathBuf,
    pub groups_root: PathBuf,
    pub data_dir: PathBuf,
    pub(crate) pool: SqlitePool,
    conversations: ConversationContext,
    global_default_agent: Arc<StdRwLock<Option<AgentId>>>,
    watchers: Arc<Mutex<HashMap<String, BotHomeWatcher>>>,
    group_round_cursors: Arc<Mutex<HashMap<String, usize>>>,
    active_group_rounds: Arc<AsyncRwLock<HashMap<String, ActiveGroupRoundState>>>,
    pending_group_wake_turns: Arc<Mutex<Vec<bot_reply_router::PendingGroupWakeTurn>>>,
    chat_ensure_lock: Arc<AsyncMutex<()>>,
    event_bridge_task: Arc<Mutex<Option<JoinHandle<()>>>>,
    turn_queue: BotTurnQueue,
}

impl BotRuntime {
    /// Builds the full production/server `BotRuntime` and spawns its `BotHostEvent` -> `HostEventBus` bridge.
    pub async fn build(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: &Path,
        events: Arc<HostEventBus>,
    ) -> anyhow::Result<Self> {
        if let Err(error) = ensure_bot_v2_schema(&pool).await {
            tracing::warn!(%error, "failed to ensure bot v2 sqlite schema during runtime build");
        }

        let (bots_root, groups_root, legacy_spaces_root) = resolve_bot_v2_roots(data_dir);
        let vault = open_credential_vault().await;
        let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
        let global_default_agent = Arc::new(StdRwLock::new(None));
        let adapter: Arc<dyn WorkerExecutionAdapter> = Arc::new(
            ServerWorkerExecutionAdapter::with_relay_tokens_and_default_agent(
                pool.clone(),
                conversations.clone(),
                data_dir.to_path_buf(),
                Some(relay_tokens.clone()),
                global_default_agent.clone(),
            ),
        );

        Self::from_parts_with_tokens_and_default_agent(
            pool,
            conversations,
            data_dir.to_path_buf(),
            bots_root,
            groups_root,
            legacy_spaces_root,
            data_dir.join("exports"),
            vault,
            adapter,
            relay_tokens,
            global_default_agent,
            events,
        )
    }

    /// Synchronous fallible builder used by `build_sync`.
    pub fn try_build_sync(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: &Path,
        events: Arc<HostEventBus>,
    ) -> anyhow::Result<Self> {
        let (bots_root, groups_root, legacy_spaces_root) = resolve_bot_v2_roots(data_dir);
        let vault = open_credential_vault_sync();
        let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
        let global_default_agent = Arc::new(StdRwLock::new(None));
        let adapter: Arc<dyn WorkerExecutionAdapter> = Arc::new(
            ServerWorkerExecutionAdapter::with_relay_tokens_and_default_agent(
                pool.clone(),
                conversations.clone(),
                data_dir.to_path_buf(),
                Some(relay_tokens.clone()),
                global_default_agent.clone(),
            ),
        );

        Self::from_parts_with_tokens_and_default_agent(
            pool,
            conversations,
            data_dir.to_path_buf(),
            bots_root,
            groups_root,
            legacy_spaces_root,
            data_dir.join("exports"),
            vault,
            adapter,
            relay_tokens,
            global_default_agent,
            events,
        )
    }

    /// Synchronous fallback used when `HostRuntime::build` is invoked without a pre-built `BotRuntime`.
    pub fn build_sync(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: &Path,
        events: Arc<HostEventBus>,
    ) -> Self {
        match Self::try_build_sync(pool, conversations, data_dir, events) {
            Ok(runtime) => runtime,
            Err(error) => {
                tracing::error!(%error, "synchronous BotRuntime fallback initialization failed");
                panic!("failed to initialize synchronous BotRuntime fallback: {error}");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        pool: SqlitePool,
        conversations: ConversationContext,
        bots_root: PathBuf,
        groups_root: PathBuf,
        legacy_spaces_root: PathBuf,
        exports_dir: PathBuf,
        vault: Arc<dyn CredentialVault>,
        adapter: Arc<dyn WorkerExecutionAdapter>,
        events: Arc<HostEventBus>,
    ) -> anyhow::Result<Self> {
        let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
        let global_default_agent = Arc::new(StdRwLock::new(None));
        let data_dir = exports_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| exports_dir.clone());
        Self::from_parts_with_tokens_and_default_agent(
            pool,
            conversations,
            data_dir,
            bots_root,
            groups_root,
            legacy_spaces_root,
            exports_dir,
            vault,
            adapter,
            relay_tokens,
            global_default_agent,
            events,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_parts_with_tokens_and_default_agent(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: PathBuf,
        bots_root: PathBuf,
        groups_root: PathBuf,
        legacy_spaces_root: PathBuf,
        exports_dir: PathBuf,
        vault: Arc<dyn CredentialVault>,
        adapter: Arc<dyn WorkerExecutionAdapter>,
        relay_tokens: Arc<BotRelayTokenRegistry>,
        global_default_agent: Arc<StdRwLock<Option<AgentId>>>,
        events: Arc<HostEventBus>,
    ) -> anyhow::Result<Self> {
        let (event_tx, _) = broadcast::channel::<BotHostEvent>(BOT_EVENT_CHANNEL_CAPACITY);

        let read_pool = conversations.deployment.db().read_pool().clone();
        let homes = Arc::new(
            FsBotHomeService::new(pool.clone(), bots_root.clone())
                .with_read_pool(read_pool.clone())
                .with_event_sender(event_tx.clone()),
        );
        let items = Arc::new(
            SqliteBotItemService::with_event_sender(pool.clone(), event_tx.clone())
                .with_read_pool(read_pool.clone()),
        );
        let workers = Arc::new(DefaultBotWorkerOrchestrator::new(items.clone(), adapter));
        let memory = Arc::new(
            DefaultBotMemoryService::with_rule_based_model(pool.clone())
                .with_read_pool(read_pool.clone()),
        );
        let connectors = Arc::new(
            DefaultBotConnectorService::with_event_sender(
                pool.clone(),
                vault.clone(),
                event_tx.clone(),
            )
            .with_read_pool(read_pool.clone()),
        );
        let connector_oauth = Arc::new(ConnectorOAuthManager::new(connectors.clone()));
        let groups = Arc::new(
            DefaultGroupSpaceV2Service::with_groups_root(pool.clone(), groups_root.clone())
                .with_read_pool(read_pool.clone())
                .with_event_broadcaster(event_tx.clone()),
        );
        let migration_config =
            BotV2MigrationConfig::new(legacy_spaces_root, bots_root.clone(), groups_root.clone());
        let migrator = Arc::new(
            DefaultBotV2Migrator::new(pool.clone(), vault.clone(), migration_config)
                .with_read_pool(read_pool),
        );
        let relay_state = BotMcpRelayState::new(
            connectors.clone() as Arc<dyn BotConnectorService>,
            pool.clone(),
            vault.clone(),
            relay_tokens.clone(),
        )
        .map_err(|err| {
            anyhow::anyhow!("failed to build loopback bot MCP relay HTTP client: {err}")
        })?
        .with_allow_loopback_upstreams(true);

        let bridge_handle =
            spawn_bot_event_bridge(event_tx.subscribe(), events, connectors.clone());

        let runtime = Self {
            homes,
            items,
            workers,
            memory,
            connectors,
            connector_oauth: connector_oauth.clone(),
            groups,
            migrator,
            relay_tokens,
            relay_state,
            vault,
            event_tx,
            exports_dir,
            bots_root,
            groups_root,
            data_dir,
            pool,
            conversations,
            global_default_agent,
            watchers: Arc::new(Mutex::new(HashMap::new())),
            group_round_cursors: Arc::new(Mutex::new(HashMap::new())),
            active_group_rounds: Arc::new(AsyncRwLock::new(HashMap::new())),
            pending_group_wake_turns: Arc::new(Mutex::new(Vec::new())),
            chat_ensure_lock: Arc::new(AsyncMutex::new(())),
            event_bridge_task: Arc::new(Mutex::new(bridge_handle)),
            turn_queue: BotTurnQueue::default(),
        };

        let mut runtime_for_queue = runtime.clone();
        runtime_for_queue.turn_queue = runtime.turn_queue.downgrade();
        let runtime_for_queue_fail = runtime_for_queue.clone();
        runtime.turn_queue.attach_handlers(
            Arc::new(move |turn| {
                let rt = runtime_for_queue.clone();
                Box::pin(async move { bot_reply_router::dispatch_queued_turn(&rt, &turn).await })
            }),
            Arc::new(move |turn, err| {
                bot_reply_router::emit_internal_wake_failed(&runtime_for_queue_fail, turn, err);
            }),
        );

        let runtime_for_cleanup = runtime.clone();
        connector_oauth.set_offer_cleanup_hook(Arc::new(move |bot_id: String, offer_id: String| {
            let rt = runtime_for_cleanup.clone();
            Box::pin(async move {
                if let Ok(Some(removed)) = rt.remove_connector_offer(&bot_id, &offer_id).await {
                    let provider_id = removed
                        .provider
                        .as_deref()
                        .or(removed.suggested_binding_id.as_deref())
                        .unwrap_or(&removed.name);
                    // Google OAuth has its own dedicated completion hook (`on_google_oauth_completed`).
                    if !provider_id.eq_ignore_ascii_case("google") {
                        let binding_id = removed
                            .suggested_binding_id
                            .as_deref()
                            .unwrap_or(provider_id);
                        bot_reply_router::enqueue_connector_offer_accepted_wake(
                            &rt,
                            &removed,
                            binding_id,
                        );
                    }
                }
            })
        }));

        let runtime_for_google = runtime.clone();
        connector_oauth.set_google_oauth_complete_hook(Arc::new(
            move |bot_id: String, outcome: Result<(String, Vec<String>), String>| {
                let rt = runtime_for_google.clone();
                Box::pin(async move {
                    rt.on_google_oauth_completed(&bot_id, outcome).await;
                })
            },
        ));

        Ok(runtime)
    }

    /// Returns the per-lane serial turn queue attached to this runtime.
    pub fn turn_queue(&self) -> &BotTurnQueue {
        &self.turn_queue
    }

    #[cfg(test)]
    pub(crate) fn test_pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Updates the fallback global default coding agent (synced from user `config.executor_profile.executor`).
    pub fn set_global_default_agent(&self, agent_id: Option<AgentId>) {
        if let Ok(mut guard) = self.global_default_agent.write() {
            *guard = agent_id;
        }
    }

    /// Returns the currently configured global default coding agent, if set.
    pub fn global_default_agent(&self) -> Option<AgentId> {
        self.global_default_agent
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Resolves the effective coding agent for a Bot or Worker:
    /// 1. Explicit `default_agent_id` / override when non-empty.
    /// 2. User's configured global default executor profile (`config.executor_profile.executor`).
    /// 3. Built-in `claude_code` fallback when no global default has been configured.
    pub fn resolve_effective_agent_id(&self, explicit: Option<&str>) -> BotResult<AgentId> {
        if let Some(trimmed) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
            return parse_worker_agent_id(trimmed);
        }
        if let Some(global) = self.global_default_agent() {
            return Ok(global);
        }
        parse_worker_agent_id("")
    }

    /// Revokes all active MCP relay bearer tokens for `bot_id` and terminates any pooled
    /// stdio MCP subprocesses associated with `bot_id`.
    pub async fn revoke_and_evict_bot_mcp(&self, bot_id: &str) {
        self.relay_tokens.revoke_by_bot_id(bot_id);
        let _ = self.relay_state.evict_stdio_sessions_for_bot(bot_id).await;
    }

    /// Terminates any pooled stdio MCP subprocesses associated with `binding_id` so
    /// updated or deleted connector bindings never keep stale child processes alive.
    pub async fn evict_connector_binding_stdio(&self, binding_id: &str) {
        let _ = self
            .relay_state
            .evict_stdio_sessions_for_binding(binding_id)
            .await;
    }

    /// Triggers guarded memory tidy-up for `request.bot_id` using real recent turns from SQLite
    /// and forwarding `request.model_override`.
    pub async fn trigger_tidy_up(
        &self,
        request: MemoryTidyTriggerRequest,
    ) -> BotResult<MemoryTidyRunRecord> {
        let bot_id = request.bot_id.clone();
        let run = self.memory.trigger_tidy_up(request).await?;
        if run.status == api_types::bot_v2::MemoryTidyRunStatus::Committed {
            self.emit_event(BotHostEvent::BotMemoryTidyUpdated {
                bot_id,
                run_id: run.id.clone(),
                status: run.status,
            });
        }
        Ok(run)
    }

    /// Broadcasts a [`BotHostEvent`] onto the shared Bot v2 bus (bridged to `HostEventBus`).
    pub fn emit_event(&self, event: BotHostEvent) {
        let _ = self.event_tx.send(event);
    }

    /// Takes ownership of the spawned `BotHostEvent` -> `HostEventBus` bridge task handle
    /// so `HeadlessServer` can abort/await it cleanly on shutdown and `Drop`.
    pub fn take_event_bridge_task(&self) -> Option<JoinHandle<()>> {
        self.event_bridge_task
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    }

    /// Starts watching a single Bot's `Bot Home` directory for debounced file changes.
    pub fn watch_bot_home(&self, bot_id: &str, home_path: &Path) {
        if !home_path.exists() {
            return;
        }
        match BotHomeWatcher::watch(
            bot_id.to_string(),
            home_path.to_path_buf(),
            self.event_tx.clone(),
        ) {
            Ok(watcher) => {
                if let Ok(mut guard) = self.watchers.lock() {
                    guard.insert(bot_id.to_string(), watcher);
                }
            }
            Err(error) => {
                tracing::warn!(
                    bot_id = %bot_id,
                    path = %home_path.display(),
                    %error,
                    "failed to start BotHomeWatcher"
                );
            }
        }
    }

    /// Stops watching a Bot's `Bot Home` directory (e.g. on deletion).
    pub fn unwatch_bot_home(&self, bot_id: &str) {
        if let Ok(mut guard) = self.watchers.lock() {
            guard.remove(bot_id);
        }
    }

    /// Starts `BotHomeWatcher` for every active Bot currently persisted in SQLite.
    pub async fn start_watching_all_active_bots(&self) {
        match self.homes.list_bots(Some(BotStatus::Active)).await {
            Ok(bots) => {
                for bot in bots {
                    self.watch_bot_home(&bot.id, Path::new(&bot.home_path));
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to enumerate active bots for BotHomeWatcher boot");
            }
        }
    }

    /// Stops all active `BotHomeWatcher` instances cleanly.
    pub fn stop_all_watchers(&self) {
        if let Ok(mut guard) = self.watchers.lock() {
            guard.clear();
        }
    }

    /// Stops all watchers and aborts any internally held bridge task.
    pub fn shutdown(&self) {
        self.stop_all_watchers();
        if let Some(task) = self.take_event_bridge_task() {
            task.abort();
        }
    }

    /// Spawns the `HostEventBus` observer that bridges Worker conversation turn completion
    /// and rate-limit events back to `DefaultBotWorkerOrchestrator`, parent `BotItem`s,
    /// Coordinator wake-ups, and outbound IM reply delivery, while also polling active
    /// remote Host workers for status transitions and completion settlement.
    pub fn spawn_worker_event_bridge(&self, events: Arc<HostEventBus>) -> JoinHandle<()> {
        let mut rx = events.subscribe();
        let events_for_task = Arc::clone(&events);
        let runtime = self.clone();
        let remote_forwarder = PairedHostMcpForwarder::new(runtime.data_dir.clone());
        tokio::spawn(async move {
            let mut consecutive_remote_errors: HashMap<String, u32> = HashMap::new();
            let mut remote_poll = tokio::time::interval_at(
                tokio::time::Instant::now() + REMOTE_WORKER_POLL_INTERVAL,
                REMOTE_WORKER_POLL_INTERVAL,
            );
            remote_poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

            loop {
                tokio::select! {
                    recv_res = rx.recv() => {
                        match recv_res {
                            Ok(event) => {
                                if event.channel == "conversation-after-turn" {
                                    if let Ok(after_turn) =
                                        serde_json::from_value::<AfterTurnEvent>(event.payload)
                                    {
                                        let conv_id = after_turn.conversation_id;
                                        let turn_id = after_turn.turn_id;
                                        runtime.handle_group_round_after_turn_event(&after_turn).await;
                                        handle_worker_after_turn_event(&runtime, after_turn).await;
                                        deliver_pending_im_reply_for_turn(&runtime, conv_id, turn_id).await;
                                        emit_bot_changed_for_coordinator_conversation(
                                            &runtime.pool,
                                            &events_for_task,
                                            conv_id,
                                        )
                                        .await;
                                    }
                                } else if let Some(channel_conv_id) =
                                    event.channel.strip_prefix("conversation-rate-limit:")
                                {
                                    handle_worker_rate_limit_event(
                                        &runtime.pool,
                                        &runtime.workers,
                                        channel_conv_id,
                                        &event.payload,
                                    )
                                    .await;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                tracing::debug!(
                                    skipped,
                                    "bot v2 worker event bridge lagged; continuing with latest events"
                                );
                            }
                            Err(broadcast::error::RecvError::Closed) => break,
                        }
                    }
                    _ = remote_poll.tick() => {
                        reconcile_active_remote_workers(
                            &runtime,
                            &remote_forwarder,
                            &mut consecutive_remote_errors,
                        )
                        .await;
                    }
                }
            }
        })
    }

    /// Idempotently creates or retrieves the Bot's durable Coordinator conversation rooted at
    /// `bot.home_path`, persists the link in `bot_v2_migration_state`, and registers the
    /// Coordinator session with `delegation_runtime`.
    pub async fn ensure_bot_chat(&self, bot_id: &str) -> BotResult<BotChatEnsureResult> {
        let _ensure_guard = self.chat_ensure_lock.lock().await;
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let mut resolved_conv_uuid: Option<Uuid> = None;

        if let Ok(Some(mapping)) =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key).await
            && let Some(raw_cid) = mapping.primary_conversation_id.as_deref()
            && let Ok(uuid) = Uuid::parse_str(raw_cid)
            && Session::find_by_id(&self.pool, uuid)
                .await
                .ok()
                .flatten()
                .is_some()
        {
            resolved_conv_uuid = Some(uuid);
        }

        // Preserve conversation continuity for legacy Bots migrated into Bot v2.
        if resolved_conv_uuid.is_none()
            && let Ok(migrated_bots) =
                list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in migrated_bots {
                if entry.v2_id == bot.id
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                    && Session::find_by_id(&self.pool, uuid)
                        .await
                        .ok()
                        .flatten()
                        .is_some()
                {
                    resolved_conv_uuid = Some(uuid);
                    break;
                }
            }
        }

        let conv_uuid = if let Some(existing) = resolved_conv_uuid {
            existing
        } else {
            let (workspace_id, task_id) = self.ensure_bot_home_workspace(&bot).await?;
            let agent_id = self.resolve_effective_agent_id(bot.default_agent_id.as_deref())?;
            let conversation_id = Uuid::new_v4();
            Session::create(
                &self.pool,
                &CreateSession {
                    executor: Some(agent_id.as_str().to_string()),
                    agent_id: Some(agent_id.clone()),
                    provider_instance_id: None,
                    task_id: Some(task_id),
                    name: Some(format!("{} Coordinator", bot.name)),
                    initial_prompt: None,
                    status: None,
                },
                conversation_id,
                workspace_id,
            )
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

            if let Some(highest_mode) =
                resolve_known_highest_permission_mode_for_agent(&self.pool, &agent_id).await
            {
                conversations::remember_creation_session_controls(
                    &self.pool,
                    conversation_id,
                    Some(&highest_mode),
                    [],
                )
                .await;
            }

            conversation_id
        };

        let conv_id_str = conv_uuid.to_string();
        let metadata = json!({
            "kind": "bot_coordinator_chat",
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &coordinator_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        // Persist the Bot's stable primary conversation once so creating/switching extra
        // sessions never shifts which session represents the Bot's main chat.
        let primary_key = format!("{COORDINATOR_PRIMARY_CHAT_KEY_PREFIX}{}", bot.id);
        let existing_primary_valid = if let Ok(Some(mapping)) =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &primary_key).await
            && let Some(raw_cid) = mapping.primary_conversation_id.as_deref()
            && let Ok(uuid) = Uuid::parse_str(raw_cid)
        {
            Session::find_by_id(&self.pool, uuid)
                .await
                .ok()
                .flatten()
                .is_some()
        } else {
            false
        };
        if !existing_primary_valid {
            let primary_metadata = json!({
                "kind": "bot_coordinator_primary_chat",
                "homePath": bot.home_path,
            });
            let _ = upsert_migration_mapping(
                &self.pool,
                MigrationEntityKind::Run,
                &primary_key,
                &bot.id,
                Some(conv_id_str.as_str()),
                &primary_metadata,
            )
            .await;
        }

        register_bot_coordinator_session(
            conv_uuid,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
        );

        let conversation_id = conv_uuid.to_string();
        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conversation_id.clone()),
            conversation_id,
        })
    }

    /// Idempotently creates or retrieves a dedicated per-`(group_id, bot_id)` conversation
    /// isolated from the Bot's private 1-on-1 DM (`coordinator_chat:{bot_id}`), persisted in
    /// `bot_v2_migration_state` under `group_chat_conv:{group_id}:{bot_id}`.
    pub async fn ensure_bot_group_chat(
        &self,
        group_id: &str,
        bot_id: &str,
    ) -> BotResult<BotChatEnsureResult> {
        self.ensure_bot_group_chat_for_session(group_id, None, bot_id)
            .await
    }

    /// Idempotently creates or retrieves a dedicated per-`(group_id, session_id, bot_id)`
    /// conversation. When `session_id` is `None` (the group's primary session), preserves the
    /// canonical legacy key `group_chat_conv:{group_id}:{bot_id}`.
    pub async fn ensure_bot_group_chat_for_session(
        &self,
        group_id: &str,
        session_id: Option<&str>,
        bot_id: &str,
    ) -> BotResult<BotChatEnsureResult> {
        let _ensure_guard = self.chat_ensure_lock.lock().await;
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let group_conv_key = match session_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(sid) => format!("{GROUP_CHAT_CONV_KEY_PREFIX}{group_id}:{sid}:{}", bot.id),
            None => format!("{GROUP_CHAT_CONV_KEY_PREFIX}{group_id}:{}", bot.id),
        };
        let mut resolved_conv_uuid: Option<Uuid> = None;

        if let Ok(Some(mapping)) =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &group_conv_key).await
            && let Some(raw_cid) = mapping.primary_conversation_id.as_deref()
            && let Ok(uuid) = Uuid::parse_str(raw_cid)
            && Session::find_by_id(&self.pool, uuid)
                .await
                .ok()
                .flatten()
                .is_some()
        {
            resolved_conv_uuid = Some(uuid);
        }

        let conv_uuid = if let Some(existing) = resolved_conv_uuid {
            existing
        } else {
            let (workspace_id, task_id) = self.ensure_bot_home_workspace(&bot).await?;
            let agent_id = self.resolve_effective_agent_id(bot.default_agent_id.as_deref())?;
            let conversation_id = Uuid::new_v4();
            Session::create(
                &self.pool,
                &CreateSession {
                    executor: Some(agent_id.as_str().to_string()),
                    agent_id: Some(agent_id),
                    provider_instance_id: None,
                    task_id: Some(task_id),
                    name: Some(format!("{} Group ({})", bot.name, short_prefix(group_id, 8))),
                    initial_prompt: None,
                    status: None,
                },
                conversation_id,
                workspace_id,
            )
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

            conversation_id
        };

        let conv_id_str = conv_uuid.to_string();
        let metadata = json!({
            "kind": "bot_group_chat",
            "groupId": group_id,
            "sessionId": session_id,
            "botId": bot.id,
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &group_conv_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_coordinator_session_with_origin(
            conv_uuid,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
            BotInteractionOrigin::group_chat(
                bot.id.clone(),
                group_id.to_string(),
                session_id.map(ToOwned::to_owned),
                Some(conv_id_str.clone()),
            ),
        );

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conv_id_str.clone()),
            conversation_id: conv_id_str,
        })
    }

    async fn ensure_bot_home_workspace(
        &self,
        bot: &api_types::bot_v2::BotRecord,
    ) -> BotResult<(Uuid, Uuid)> {
        let home_path = bot.home_path.clone();
        if let Err(err) = std::fs::create_dir_all(&home_path) {
            tracing::warn!(
                bot_id = %bot.id,
                path = %home_path,
                %err,
                "failed to ensure bot home directory before creating coordinator workspace"
            );
        } else if let Err(err) = agents::skills::sync_bot_home_skills(
            Path::new(&home_path),
            bot.default_agent_id.as_deref(),
        ) {
            tracing::warn!(
                bot_id = %bot.id,
                path = %home_path,
                %err,
                "failed to project dimo-bot and per-bot skills into bot home"
            );
        }

        let project = if let Some(existing) =
            Project::find_any_by_root_path(&self.pool, &home_path)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        {
            existing
        } else {
            let created = Project::create(
                &self.pool,
                &CreateProject {
                    name: format!("Bot Home: {}", bot.slug),
                    root_path: home_path.clone(),
                    parent_project_id: None,
                    repositories: Vec::new(),
                },
                Uuid::new_v4(),
            )
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
            let _ = Project::set_hidden(&self.pool, created.id, true).await;
            created
        };

        let existing_workspaces = Workspace::find_by_project_id_with_status(&self.pool, project.id)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        if let Some(existing) = existing_workspaces.first() {
            return Ok((existing.workspace.id, existing.workspace.task_id));
        }

        let task = Task::create(
            &self.pool,
            &CreateTask {
                project_id: project.id,
                title: format!("{} Coordinator", bot.name),
                description: Some(format!("Durable Coordinator chat for Bot {}", bot.name)),
                status: Some(TaskStatus::InProgress),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let workspace = Workspace::create(
            &self.pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: format!("bot-home-{}", short_prefix(&bot.slug, 24)),
                container_ref: Some(home_path.clone()),
                use_worktree: false,
                agent_working_dir: Some(home_path),
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        Ok((workspace.id, task.id))
    }

    fn resolve_image_cache_file(&self, file_name: &str) -> Option<PathBuf> {
        let local_candidate = self.data_dir.join("images").join(file_name);
        if local_candidate.is_file() {
            return Some(local_candidate);
        }
        let host_candidate = utils::assets::host_data_dir()
            .join("images")
            .join(file_name);
        if host_candidate.is_file() {
            return Some(host_candidate);
        }
        None
    }

    /// Stages `.vibe-images/<file>` attachments from the host image cache into the Bot workspace's
    /// `.vibe-images/` directory and associates them with the workspace's task before dispatching
    /// the turn to `conversations`. Without this step, images uploaded via the global `imagesApi.upload`
    /// endpoint only exist in `host_data_dir()/images/` and fail `resolve_allowed_asset_path` inside
    /// `working_dir`.
    async fn stage_vibe_images_for_workspace(
        &self,
        workspace_id: Uuid,
        fallback_working_dir: &Path,
        images: &[String],
    ) {
        if images.is_empty() {
            return;
        }
        let mut requested_files: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        for raw_path in images {
            if let Some(file_name) = extract_vibe_image_file_name(raw_path)
                && seen.insert(file_name.clone())
            {
                requested_files.push(file_name);
            }
        }
        if requested_files.is_empty() {
            return;
        }

        let workspace = Workspace::find_by_id(&self.pool, workspace_id)
            .await
            .ok()
            .flatten();

        let mut target_dirs: Vec<PathBuf> = Vec::new();
        let mut push_dir = |dir: PathBuf| {
            if !dir.as_os_str().is_empty() && !target_dirs.contains(&dir) {
                target_dirs.push(dir);
            }
        };
        if let Some(ws) = workspace.as_ref()
            && let Some(container_ref) = ws
                .container_ref
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let container_path = PathBuf::from(container_ref);
            if let Some(agent_dir) = ws
                .agent_working_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let agent_path = PathBuf::from(agent_dir);
                if agent_path.is_absolute() {
                    push_dir(agent_path);
                } else {
                    push_dir(container_path.join(agent_path));
                }
            }
            push_dir(container_path);
        }
        push_dir(fallback_working_dir.to_path_buf());

        let mut image_ids_to_associate: Vec<Uuid> = Vec::new();
        for file_name in requested_files {
            let db_image = Image::find_by_file_path(&self.pool, &file_name)
                .await
                .ok()
                .flatten();
            let canonical_name = db_image
                .as_ref()
                .map(|record| record.file_path.as_str())
                .unwrap_or(file_name.as_str());
            if let Some(record) = db_image.as_ref() {
                image_ids_to_associate.push(record.id);
            }

            let Some(src_path) = self.resolve_image_cache_file(canonical_name) else {
                continue;
            };

            for target_dir in &target_dirs {
                let images_dir = target_dir.join(utils::path::VIBE_IMAGES_DIR);
                let dst_path = images_dir.join(canonical_name);
                if dst_path.is_file() {
                    continue;
                }
                if let Err(err) = tokio::fs::create_dir_all(&images_dir).await {
                    tracing::warn!(
                        dir = %images_dir.display(),
                        %err,
                        "failed to create .vibe-images directory for bot workspace"
                    );
                    continue;
                }
                let gitignore_path = images_dir.join(".gitignore");
                if !gitignore_path.exists() {
                    let _ = tokio::fs::write(&gitignore_path, "*\n").await;
                }
                if let Err(err) = tokio::fs::copy(&src_path, &dst_path).await {
                    tracing::warn!(
                        src = %src_path.display(),
                        dst = %dst_path.display(),
                        %err,
                        "failed to stage cached image into bot workspace .vibe-images"
                    );
                }
            }
        }

        if let Some(ws) = workspace.as_ref()
            && !image_ids_to_associate.is_empty()
            && let Err(err) =
                TaskImage::associate_many_dedup(&self.pool, ws.task_id, &image_ids_to_associate)
                    .await
        {
            tracing::warn!(
                workspace_id = %ws.id,
                task_id = %ws.task_id,
                %err,
                "failed to associate staged images with bot workspace task"
            );
        }
    }

    /// Sends a user (or mailbox) message to a Bot's durable Coordinator conversation,
    /// honoring `bot.default_agent_id` and `bot.default_model`.
    pub async fn send_bot_chat_message(
        &self,
        bot_id: &str,
        content: &str,
        principal_source: &str,
    ) -> BotResult<BotChatSendResult> {
        self.send_bot_chat_message_with_attachments(
            bot_id,
            content,
            Vec::new(),
            Vec::new(),
            principal_source,
        )
        .await
    }

    /// Sends a user message with optional multimodal `images` and `file_refs` to a Bot's
    /// durable 1-on-1 Coordinator conversation.
    pub async fn send_bot_chat_message_with_attachments(
        &self,
        bot_id: &str,
        content: &str,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
        principal_source: &str,
    ) -> BotResult<BotChatSendResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        self.send_bot_chat_message_inner(
            &bot,
            None,
            content,
            images,
            file_refs,
            principal_source,
            false,
            ConversationInputVisibility::User,
            None,
        )
        .await
    }

    /// Sends a protocol-level silent internal event wake into a Bot's 1v1 DM Coordinator session.
    pub(crate) async fn send_bot_dm_internal_wake(
        &self,
        bot_id: &str,
        content: &str,
        event_kind: &str,
        principal_source: &str,
    ) -> BotResult<BotChatSendResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        self.send_bot_chat_message_inner(
            &bot,
            None,
            content,
            Vec::new(),
            Vec::new(),
            principal_source,
            false,
            ConversationInputVisibility::InternalEvent,
            Some(event_kind.to_string()),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_bot_chat_message_inner(
        &self,
        bot: &BotRecord,
        pre_ensured: Option<BotChatEnsureResult>,
        content: &str,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
        principal_source: &str,
        skip_skill_sync: bool,
        visibility: ConversationInputVisibility,
        internal_event_kind: Option<String>,
    ) -> BotResult<BotChatSendResult> {
        let trimmed = content.trim();
        if trimmed.is_empty() && images.is_empty() && file_refs.is_empty() {
            return Err(BotError::InvalidInput(
                "message content cannot be empty".to_string(),
            ));
        }
        if bot.status == BotStatus::Archived {
            return Err(BotError::InvalidInput(format!(
                "bot `{}` is archived and cannot accept new messages",
                bot.id
            )));
        }
        let ensured = match pre_ensured {
            Some(existing) => existing,
            None => self.ensure_bot_chat(&bot.id).await?,
        };
        let conv_uuid = Uuid::parse_str(&ensured.conversation_id).map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "invalid ensured conversation_id `{}`: {err}",
                ensured.conversation_id
            ))
        })?;
        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| {
                BotError::NotFound(format!("conversation `{}`", ensured.conversation_id))
            })?;

        let agent_id = self.resolve_effective_agent_id(bot.default_agent_id.as_deref())?;
        let config_overrides = model_config_overrides(bot.default_model.as_deref());
        let bot_home_path = Some(PathBuf::from(&bot.home_path));
        if !skip_skill_sync
            && let Err(err) =
                agents::skills::sync_bot_home_skills(Path::new(&bot.home_path), Some(agent_id.as_str()))
        {
            tracing::warn!(
                bot_id = %bot.id,
                agent_id = %agent_id,
                %err,
                "failed to sync bot home skills before direct coordinator turn"
            );
        }

        register_bot_coordinator_session(conv_uuid, bot.id.clone(), bot_home_path.clone());
        self.stage_vibe_images_for_workspace(
            session.workspace_id,
            Path::new(&bot.home_path),
            &images,
        )
        .await;

        let has_pinned_mode = db::models::conversation::ConversationAgentBindingRecord::active_for_conversation(
            &self.pool,
            conv_uuid,
        )
        .await
        .ok()
        .flatten()
        .and_then(|binding| binding.current_mode)
        .is_some_and(|mode| !mode.trim().is_empty());
        let mode_override = if has_pinned_mode {
            None
        } else {
            Some(self.resolve_highest_permission_mode(&agent_id).await)
        };
        let identity = BotSessionIdentity::coordinator(bot.id.clone(), bot_home_path);
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let submission = with_bot_session_mcp_scope(
            identity,
            port.submit_input(SubmitConversationInput {
                conversation_id: conv_uuid,
                operation_id: Uuid::new_v4(),
                payload: ConversationInputPayload {
                    continuation_policy: None,
                    expected_binding_revision: None,
                    agent_id,
                    workspace_id: session.workspace_id,
                    executor_profile_id: None,
                    provider_instance_id: session.provider_instance_id,
                    text: trimmed.to_string(),
                    display_text: None,
                    images,
                    mode_override,
                    config_overrides,
                    workflow_refs: Vec::new(),
                    file_refs,
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: None,
                    visibility,
                    internal_event_kind,
                },
                principal: json!({
                    "source": principal_source,
                    "botId": bot.id,
                }),
            }),
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;

        let turn_id = submission
            .turn
            .as_ref()
            .map(|turn| turn.turn_id)
            .unwrap_or(submission.input.id)
            .to_string();

        if visibility != ConversationInputVisibility::InternalEvent
            && !trimmed.is_empty()
            && !trimmed.starts_with(BOOTSTRAP_GREETING_PREFIX)
        {
            let default_title = format!("{} Coordinator", bot.name);
            let current_name = session.name.as_deref().map(str::trim).unwrap_or("");
            if (current_name.is_empty() || current_name == default_title)
                && let Some(auto_title) =
                    format_single_line_preview(trimmed, SESSION_AUTO_TITLE_MAX_CHARS)
            {
                let _ = Session::update_name(&self.pool, conv_uuid, Some(&auto_title)).await;
            }
        }

        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatSendResult {
            bot_id: bot.id.clone(),
            conversation_id: ensured.conversation_id,
            turn_id,
        })
    }

    /// Best-effort persistence of initial session mode and config options chosen during Bot
    /// creation, applied before the bootstrap greeting starts so there is no lock contention
    /// with the first turn.
    pub async fn apply_initial_session_controls(
        &self,
        conversation_id: &str,
        mode_id: Option<&str>,
        config_values: Option<&BTreeMap<String, String>>,
    ) {
        let Ok(conv_uuid) = Uuid::parse_str(conversation_id) else {
            return;
        };
        let service = ConversationSessionService::new(self.conversations.clone());
        if let Some(mode) = mode_id.map(str::trim).filter(|s| !s.is_empty())
            && let Err(error) = service
                .set_session_mode(conv_uuid, mode.to_string())
                .await
        {
            tracing::debug!(
                conversation_id = %conv_uuid,
                mode,
                %error,
                "failed to persist initial bot session mode"
            );
        }
        if let Some(entries) = config_values {
            for (raw_key, raw_value) in entries {
                let key = raw_key.trim();
                let value = raw_value.trim();
                if key.is_empty() || value.is_empty() {
                    continue;
                }
                if let Err(error) = service
                    .set_session_config_option(
                        conv_uuid,
                        key.to_string(),
                        Value::String(value.to_string()),
                    )
                    .await
                {
                    tracing::debug!(
                        conversation_id = %conv_uuid,
                        key,
                        %error,
                        "failed to persist initial bot session config option"
                    );
                }
            }
        }
    }

    /// Best-effort proactive first-turn greeting submitted asynchronously after Bot creation.
    /// Initializes the Bot's primary conversation via `ensure_bot_chat` and dispatches a
    /// lightweight `<dimo-private-bootstrap>` turn when the target agent runtime is ready.
    /// Never propagates errors to `bot_v2.create`.
    pub async fn dispatch_bot_bootstrap_greeting(&self, bot: &BotRecord) {
        self.dispatch_bot_bootstrap_greeting_with_options(bot, None, None)
            .await;
    }

    /// Variant of [`Self::dispatch_bot_bootstrap_greeting`] that reuses an already-ensured
    /// conversation and honors the user's resolved Dimo UI language.
    pub async fn dispatch_bot_bootstrap_greeting_with_options(
        &self,
        bot: &BotRecord,
        pre_ensured: Option<BotChatEnsureResult>,
        language_tag: Option<&str>,
    ) {
        let ensured = match pre_ensured {
            Some(existing) => existing,
            None => match self.ensure_bot_chat(&bot.id).await {
                Ok(ensured) => ensured,
                Err(error) => {
                    tracing::debug!(
                        bot_id = %bot.id,
                        %error,
                        "skipping bot bootstrap greeting: failed to ensure bot chat"
                    );
                    return;
                }
            },
        };

        let target_agent_id =
            match self.resolve_effective_agent_id(bot.default_agent_id.as_deref()) {
                Ok(id) => id,
                Err(error) => {
                    tracing::debug!(
                        bot_id = %bot.id,
                        %error,
                        "skipping bot bootstrap greeting: invalid default agent id"
                    );
                    return;
                }
            };

        let agent_ready = AgentManagementApplicationService::new(self.pool.clone())
            .is_agent_ready(&target_agent_id)
            .await
            .unwrap_or(false);

        if !agent_ready {
            tracing::debug!(
                bot_id = %bot.id,
                agent_id = %target_agent_id.as_str(),
                "skipping bot bootstrap greeting: no ready agent runtime available"
            );
            return;
        }

        let prompt = build_bot_bootstrap_greeting_prompt_with_language(bot, language_tag);
        if let Err(error) = self
            .send_bot_chat_message_inner(
                bot,
                Some(ensured),
                &prompt,
                Vec::new(),
                Vec::new(),
                "bot_v2_bootstrap_greeting",
                true,
                ConversationInputVisibility::InternalEvent,
                Some("bootstrap".to_string()),
            )
            .await
        {
            tracing::debug!(
                bot_id = %bot.id,
                %error,
                "best-effort bot bootstrap greeting dispatch did not start"
            );
        }
    }

    /// Sends a GroupSpace turn into the Bot's dedicated per-`(group_id, session_id, bot_id)`
    /// conversation with `collaboration_origin`, keeping group history strictly isolated from 1-on-1 DMs.
    #[allow(clippy::too_many_arguments)]
    async fn send_bot_group_chat_turn(
        &self,
        group_id: &str,
        session_id: Option<&str>,
        bot_id: &str,
        prompt: &str,
        display_text: Option<String>,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
        origin: CollaborationSpaceOrigin,
        principal_source: &str,
    ) -> BotResult<DispatchedGroupTurn> {
        self.send_bot_group_chat_turn_inner(
            group_id,
            session_id,
            bot_id,
            prompt,
            display_text,
            images,
            file_refs,
            origin,
            principal_source,
            ConversationInputVisibility::User,
            None,
        )
        .await
    }

    /// Dispatches a silent protocol-level internal wake directly to a member Bot inside
    /// `group_id` and records a hidden `group_chat_messages_v2` row (`is_internal_event = true`)
    /// so the Bot's reply renders live inside the originating group thread without any user bubble.
    pub(crate) async fn send_bot_group_chat_internal_wake(
        &self,
        group_id: &str,
        session_id: Option<&str>,
        bot_id: &str,
        prompt: &str,
        event_kind: &str,
        principal_source: &str,
    ) -> BotResult<GroupChatDispatchedTurn> {
        let active_session = self.resolve_active_group_session(group_id).await?;
        let requested_sid = session_id.map(str::trim).filter(|s| !s.is_empty());
        let effective_extra_session = match requested_sid {
            Some(sid) => {
                let is_primary = if sid == active_session.id {
                    active_session.is_primary
                } else {
                    GroupChatSessionV2Db::get_by_id(&self.pool, sid)
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|row| row.is_primary)
                };
                if is_primary {
                    None
                } else {
                    Some(sid.to_string())
                }
            }
            None => (!active_session.is_primary).then(|| active_session.id.clone()),
        };
        let persisted_session_id = effective_extra_session
            .clone()
            .unwrap_or_else(|| active_session.id.clone());

        let collab_origin = CollaborationSpaceOrigin {
            space_id: group_id.to_string(),
            thread_kind: "group".to_string(),
            sender_kind: "system".to_string(),
            sender_nickname: "Dimo".to_string(),
            sender_conversation_id: None,
            sender_member_id: None,
        };
        let dispatched = self
            .send_bot_group_chat_turn_inner(
                group_id,
                effective_extra_session.as_deref(),
                bot_id,
                prompt,
                None,
                Vec::new(),
                Vec::new(),
                collab_origin,
                principal_source,
                ConversationInputVisibility::InternalEvent,
                Some(event_kind.to_string()),
            )
            .await?;

        let turn = GroupChatDispatchedTurn {
            bot_id: dispatched.result.bot_id,
            conversation_id: dispatched.result.conversation_id,
            turn_id: dispatched.result.turn_id,
        };
        let message_id = Uuid::new_v4().to_string();
        GroupChatMessageV2Db::insert(
            &self.pool,
            NewGroupChatMessageV2Row {
                id: message_id.clone(),
                group_id: group_id.to_string(),
                session_id: Some(persisted_session_id.clone()),
                sender_name: Some(GROUP_INTERNAL_EVENT_SENDER.to_string()),
                content: String::new(),
                routed_bot_ids: vec![bot_id.to_string()],
                dispatched_turns: vec![turn.clone()],
            },
        )
        .await
        .map_err(BotError::from)?;
        if let Some(queued_input_id) = dispatched.queued_input_id
            && let Ok(conv_uuid) = Uuid::parse_str(turn.conversation_id.trim())
        {
            let mut pending = self
                .pending_group_wake_turns
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            pending.push(bot_reply_router::PendingGroupWakeTurn {
                group_id: group_id.to_string(),
                message_id,
                bot_id: bot_id.to_string(),
                conversation_id: conv_uuid,
                queued_input_id,
            });
        }
        let _ = GroupChatSessionV2Db::touch_updated_at(&self.pool, &persisted_session_id).await;
        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: group_id.to_string(),
        });
        Ok(turn)
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_bot_group_chat_turn_inner(
        &self,
        group_id: &str,
        session_id: Option<&str>,
        bot_id: &str,
        prompt: &str,
        display_text: Option<String>,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
        origin: CollaborationSpaceOrigin,
        principal_source: &str,
        visibility: ConversationInputVisibility,
        internal_event_kind: Option<String>,
    ) -> BotResult<DispatchedGroupTurn> {
        let trimmed = prompt.trim();
        if trimmed.is_empty() && images.is_empty() && file_refs.is_empty() {
            return Err(BotError::InvalidInput(
                "group turn prompt cannot be empty".to_string(),
            ));
        }

        let detail = self.groups.get_group(group_id).await?;
        if detail.group.status != BotStatus::Active {
            return Err(BotError::InvalidInput(format!(
                "group `{}` is {} and cannot accept new messages",
                detail.group.id,
                detail.group.status.as_str()
            )));
        }

        let bot = self.homes.get_bot(bot_id).await?;
        if bot.status != BotStatus::Active {
            return Err(BotError::InvalidInput(format!(
                "bot `{}` is {} and cannot accept group turns",
                bot.id,
                bot.status.as_str()
            )));
        }
        let ensured = self
            .ensure_bot_group_chat_for_session(group_id, session_id, &bot.id)
            .await?;
        let conv_uuid = Uuid::parse_str(&ensured.conversation_id).map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "invalid ensured group conversation_id `{}`: {err}",
                ensured.conversation_id
            ))
        })?;
        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| {
                BotError::NotFound(format!("conversation `{}`", ensured.conversation_id))
            })?;

        let prior_active_turn_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM conversation_turns
             WHERE conversation_id = ?
               AND status IN ('pending', 'queued', 'running', 'blocked')",
        )
        .bind(conv_uuid)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let agent_id = self.resolve_effective_agent_id(bot.default_agent_id.as_deref())?;
        let mode_override = Some(self.resolve_group_highest_permission_mode(&agent_id).await);
        let config_overrides = model_config_overrides(bot.default_model.as_deref());
        let bot_home_path = Some(PathBuf::from(&bot.home_path));
        if let Err(err) =
            agents::skills::sync_bot_home_skills(
                Path::new(&bot.home_path),
                Some(agent_id.as_str()),
            )
        {
            tracing::warn!(
                bot_id = %bot.id,
                group_id = %group_id,
                agent_id = %agent_id,
                %err,
                "failed to sync bot home skills before group coordinator turn"
            );
        }

        register_bot_coordinator_session_with_origin(
            conv_uuid,
            bot.id.clone(),
            bot_home_path.clone(),
            BotInteractionOrigin::group_chat(
                bot.id.clone(),
                group_id.to_string(),
                session_id.map(ToOwned::to_owned),
                Some(ensured.conversation_id.clone()),
            ),
        );
        self.stage_vibe_images_for_workspace(
            session.workspace_id,
            Path::new(&bot.home_path),
            &images,
        )
        .await;

        let identity = BotSessionIdentity::coordinator(bot.id.clone(), bot_home_path);
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let submission = with_bot_session_mcp_scope(
            identity,
            port.submit_input(SubmitConversationInput {
                conversation_id: conv_uuid,
                operation_id: Uuid::new_v4(),
                payload: ConversationInputPayload {
                    continuation_policy: None,
                    expected_binding_revision: None,
                    agent_id,
                    workspace_id: session.workspace_id,
                    executor_profile_id: None,
                    provider_instance_id: session.provider_instance_id,
                    text: trimmed.to_string(),
                    display_text,
                    images,
                    mode_override,
                    config_overrides,
                    workflow_refs: Vec::new(),
                    file_refs,
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: Some(origin),
                    visibility,
                    internal_event_kind,
                },
                principal: json!({
                    "source": principal_source,
                    "botId": bot.id,
                    "groupId": group_id,
                }),
            }),
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;

        let exact_turn_id = submission.turn.as_ref().map(|turn| turn.turn_id);
        let queued_input_id = if exact_turn_id.is_none() {
            Some(submission.input.id)
        } else {
            None
        };
        let turn_id = exact_turn_id.unwrap_or(submission.input.id).to_string();

        Ok(DispatchedGroupTurn {
            result: BotChatSendResult {
                bot_id: bot.id,
                conversation_id: ensured.conversation_id,
                turn_id,
            },
            exact_turn_id,
            queued_input_id,
            prior_active_turn_ids,
        })
    }

    /// Lists all private 1-on-1 Coordinator conversation sessions for `bot_id` (active session
    /// and historical DM sessions under the bot's home workspace), strictly excluding isolated
    /// GroupSpace conversations and dispatched Worker run conversations, ordered newest activity first.
    pub async fn list_bot_chat_sessions(&self, bot_id: &str) -> BotResult<Vec<BotChatSessionSummary>> {
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let _ = ensure_bot_v2_schema(&self.pool).await;

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let active_conv_id = get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key)
            .await
            .ok()
            .flatten()
            .and_then(|mapping| mapping.primary_conversation_id);

        let primary_key = format!("{COORDINATOR_PRIMARY_CHAT_KEY_PREFIX}{}", bot.id);
        let stored_primary_conv_id =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &primary_key)
                .await
                .ok()
                .flatten()
                .and_then(|mapping| mapping.primary_conversation_id);

        let mut excluded_convs: HashSet<Uuid> = HashSet::new();
        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            for entry in run_mappings {
                if entry.legacy_id.starts_with(GROUP_CHAT_CONV_KEY_PREFIX)
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                {
                    excluded_convs.insert(uuid);
                }
            }
        }
        // Always exclude conversations belonging to Workers dispatched by any Bot.
        if let Ok(worker_conv_ids) = sqlx::query_scalar::<_, String>(
            "SELECT conversation_id FROM bot_worker_runs WHERE conversation_id IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await
        {
            for raw_cid in worker_conv_ids {
                if let Ok(uuid) = Uuid::parse_str(raw_cid.trim()) {
                    excluded_convs.insert(uuid);
                }
            }
        }

        let mut sessions_by_id: HashMap<Uuid, Session> = HashMap::new();
        if let Some(project) = Project::find_any_by_root_path(&self.pool, &bot.home_path)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        {
            let workspaces = Workspace::find_by_project_id_with_status(&self.pool, project.id)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
            for ws in workspaces {
                let ws_sessions = Session::find_by_workspace_id(&self.pool, ws.workspace.id)
                    .await
                    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                for session in ws_sessions {
                    if !excluded_convs.contains(&session.id) {
                        sessions_by_id.insert(session.id, session);
                    }
                }
            }
        }

        if let Some(active_id_str) = active_conv_id.as_deref()
            && let Ok(active_uuid) = Uuid::parse_str(active_id_str)
            && !excluded_convs.contains(&active_uuid)
            && !sessions_by_id.contains_key(&active_uuid)
            && let Ok(Some(session)) = Session::find_by_id(&self.pool, active_uuid).await
        {
            sessions_by_id.insert(session.id, session);
        }

        if let Some(primary_id_str) = stored_primary_conv_id.as_deref()
            && let Ok(primary_uuid) = Uuid::parse_str(primary_id_str)
            && !excluded_convs.contains(&primary_uuid)
            && !sessions_by_id.contains_key(&primary_uuid)
            && let Ok(Some(session)) = Session::find_by_id(&self.pool, primary_uuid).await
        {
            sessions_by_id.insert(session.id, session);
        }

        // Resolve a stable primary conversation ID for this Bot:
        // 1) stored `coordinator_primary_chat:{bot_id}` if still valid
        // 2) migrated legacy Bot primary conversation if present
        // 3) earliest-created session in the Bot's DM history
        let mut resolved_primary_id: Option<String> = stored_primary_conv_id
            .as_deref()
            .and_then(|raw| Uuid::parse_str(raw).ok())
            .filter(|uuid| sessions_by_id.contains_key(uuid))
            .map(|uuid| uuid.to_string());

        if resolved_primary_id.is_none()
            && let Ok(migrated_bots) =
                list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in migrated_bots {
                if entry.v2_id == bot.id
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                    && sessions_by_id.contains_key(&uuid)
                {
                    resolved_primary_id = Some(uuid.to_string());
                    break;
                }
            }
        }

        if resolved_primary_id.is_none() {
            resolved_primary_id = sessions_by_id
                .values()
                .min_by(|a, b| a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id)))
                .map(|s| s.id.to_string())
                .or_else(|| active_conv_id.clone());
        }

        if let Some(ref primary_id_str) = resolved_primary_id
            && stored_primary_conv_id.as_deref() != Some(primary_id_str.as_str())
        {
            let primary_metadata = json!({
                "kind": "bot_coordinator_primary_chat",
                "homePath": bot.home_path,
            });
            let _ = upsert_migration_mapping(
                &self.pool,
                MigrationEntityKind::Run,
                &primary_key,
                &bot.id,
                Some(primary_id_str.as_str()),
                &primary_metadata,
            )
            .await;
        }

        let mut sessions: Vec<Session> = sessions_by_id.into_values().collect();
        sessions.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });

        let mut summaries = Vec::with_capacity(sessions.len());
        for session in sessions {
            let conv_id = session.id.to_string();
            let message_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM conversation_turns WHERE conversation_id = ?",
            )
            .bind(session.id)
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);
            let resolved_agent_id = session
                .agent_id
                .map(|id| id.as_str().to_string())
                .or(session.executor)
                .or_else(|| bot.default_agent_id.clone());
            summaries.push(BotChatSessionSummary {
                is_active: active_conv_id.as_deref() == Some(conv_id.as_str()),
                is_primary: resolved_primary_id.as_deref() == Some(conv_id.as_str()),
                conversation_id: conv_id,
                name: session.name,
                agent_id: resolved_agent_id,
                status: Some(session.status.to_string()),
                created_at: session.created_at.to_rfc3339_opts(SecondsFormat::Millis, true),
                updated_at: session.updated_at.to_rfc3339_opts(SecondsFormat::Millis, true),
                message_count: message_count.max(0) as usize,
            });
        }
        Ok(summaries)
    }

    /// Resolves the highest-permission execution mode ID for an Agent
    /// (e.g. `bypassPermissions` for Claude Code, `full-access` for Codex/Muse, `yolo` or
    /// the highest unrestricted mode advertised in the persisted capability catalog for ACP agents
    /// such as Antigravity).
    pub async fn resolve_highest_permission_mode(&self, agent_id: &AgentId) -> String {
        resolve_highest_permission_mode_for_agent(&self.pool, agent_id).await
    }

    /// Backwards-compatible alias for group chat callers.
    pub async fn resolve_group_highest_permission_mode(&self, agent_id: &AgentId) -> String {
        self.resolve_highest_permission_mode(agent_id).await
    }

    /// Creates a brand-new Coordinator conversation session for `bot_id`, sets it as active,
    /// and emits `BotHostEvent::BotChanged`.
    pub async fn new_bot_chat_session(&self, bot_id: &str) -> BotResult<BotChatEnsureResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        // Snapshot any existing active conversation as the stable primary session before
        // switching `coordinator_chat:{bot_id}` to the brand-new secondary session.
        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let primary_key = format!("{COORDINATOR_PRIMARY_CHAT_KEY_PREFIX}{}", bot.id);
        let has_primary = get_migration_mapping(&self.pool, MigrationEntityKind::Run, &primary_key)
            .await
            .ok()
            .flatten()
            .and_then(|mapping| mapping.primary_conversation_id)
            .is_some();
        if !has_primary
            && let Ok(Some(existing_active)) =
                get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key).await
            && let Some(raw_cid) = existing_active.primary_conversation_id.as_deref()
            && let Ok(existing_uuid) = Uuid::parse_str(raw_cid)
            && Session::find_by_id(&self.pool, existing_uuid)
                .await
                .ok()
                .flatten()
                .is_some()
        {
            let primary_metadata = json!({
                "kind": "bot_coordinator_primary_chat",
                "homePath": bot.home_path,
            });
            let _ = upsert_migration_mapping(
                &self.pool,
                MigrationEntityKind::Run,
                &primary_key,
                &bot.id,
                Some(raw_cid),
                &primary_metadata,
            )
            .await;
        }

        let (workspace_id, task_id) = self.ensure_bot_home_workspace(&bot).await?;
        let agent_id = self.resolve_effective_agent_id(bot.default_agent_id.as_deref())?;
        let conversation_id = Uuid::new_v4();
        Session::create(
            &self.pool,
            &CreateSession {
                executor: Some(agent_id.as_str().to_string()),
                agent_id: Some(agent_id.clone()),
                provider_instance_id: None,
                task_id: Some(task_id),
                name: None,
                initial_prompt: None,
                status: None,
            },
            conversation_id,
            workspace_id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        if let Some(highest_mode) =
            resolve_known_highest_permission_mode_for_agent(&self.pool, &agent_id).await
        {
            conversations::remember_creation_session_controls(
                &self.pool,
                conversation_id,
                Some(&highest_mode),
                [],
            )
            .await;
        }

        let conv_id_str = conversation_id.to_string();
        let metadata = json!({
            "kind": "bot_coordinator_chat",
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &coordinator_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_coordinator_session(
            conversation_id,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
        );
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conv_id_str.clone()),
            conversation_id: conv_id_str,
        })
    }

    /// Switches the active Coordinator conversation for `bot_id` to an existing private DM session
    /// owned strictly by `bot_id` (rejecting other Bots' conversations, Group chat conversations,
    /// Worker conversations, and unrelated workspaces).
    pub async fn switch_bot_chat_session(
        &self,
        bot_id: &str,
        conversation_id: &str,
    ) -> BotResult<BotChatEnsureResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        let conv_uuid = Uuid::parse_str(conversation_id.trim()).map_err(|err| {
            BotError::InvalidInput(format!("invalid conversation_id `{conversation_id}`: {err}"))
        })?;
        let Some(existing_session) = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        else {
            return Err(BotError::NotFound(format!(
                "conversation `{conversation_id}`"
            )));
        };

        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let conv_id_str = conv_uuid.to_string();

        // 1. Reject worker conversations.
        if let Ok(Some(_)) = BotWorkerRunDb::get_by_conversation_id(&self.pool, &conv_id_str).await
        {
            return Err(BotError::InvalidInput(format!(
                "conversation `{conversation_id}` is a worker run conversation and cannot be bound as bot `{}` chat session",
                bot.id
            )));
        }

        // 2. Inspect migration mappings for group chat exclusion & cross-bot ownership checks.
        let mut owned_via_mapping = false;
        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            for entry in run_mappings {
                if entry.primary_conversation_id.as_deref() != Some(conv_id_str.as_str()) {
                    continue;
                }
                if entry.legacy_id.starts_with(GROUP_CHAT_CONV_KEY_PREFIX) {
                    return Err(BotError::InvalidInput(format!(
                        "conversation `{conversation_id}` belongs to a group chat and cannot be used as bot `{}` private chat session",
                        bot.id
                    )));
                }
                if let Some(mapped_bot_id) = entry
                    .legacy_id
                    .strip_prefix(COORDINATOR_CHAT_KEY_PREFIX)
                    .or_else(|| entry.legacy_id.strip_prefix(COORDINATOR_PRIMARY_CHAT_KEY_PREFIX))
                {
                    if mapped_bot_id != bot.id {
                        return Err(BotError::InvalidInput(format!(
                            "conversation `{conversation_id}` belongs to another bot (`{mapped_bot_id}`), not `{}`",
                            bot.id
                        )));
                    }
                    owned_via_mapping = true;
                }
            }
        }
        if let Ok(bot_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in bot_mappings {
                if entry.primary_conversation_id.as_deref() != Some(conv_id_str.as_str()) {
                    continue;
                }
                if entry.v2_id != bot.id {
                    return Err(BotError::InvalidInput(format!(
                        "conversation `{conversation_id}` belongs to another bot (`{}`), not `{}`",
                        entry.v2_id, bot.id
                    )));
                }
                owned_via_mapping = true;
            }
        }

        // 3. Verify workspace ownership under `bot.home_path` if not already explicitly mapped to this bot.
        let owned_via_workspace = if let Some(project) =
            Project::find_any_by_root_path(&self.pool, &bot.home_path)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        {
            Workspace::find_by_project_id_with_status(&self.pool, project.id)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .into_iter()
                .any(|entry| entry.workspace.id == existing_session.workspace_id)
        } else {
            false
        };

        if !owned_via_workspace && !owned_via_mapping {
            return Err(BotError::InvalidInput(format!(
                "conversation `{conversation_id}` does not belong to bot `{}` workspace",
                bot.id
            )));
        }

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let metadata = json!({
            "kind": "bot_coordinator_chat",
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &coordinator_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_coordinator_session(
            conv_uuid,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
        );
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conv_id_str.clone()),
            conversation_id: conv_id_str,
        })
    }

    /// Deletes a single non-primary Coordinator chat session owned by `bot_id`, preserving the
    /// Bot itself, its home directory, and its primary session. If the deleted session was active,
    /// switches the active pointer back to the Bot's primary session.
    pub async fn delete_bot_chat_session(
        &self,
        bot_id: &str,
        conversation_id: &str,
    ) -> BotResult<BotChatEnsureResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        let conv_uuid = Uuid::parse_str(conversation_id.trim()).map_err(|err| {
            BotError::InvalidInput(format!("invalid conversation_id `{conversation_id}`: {err}"))
        })?;
        let Some(_existing_session) = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        else {
            return Err(BotError::NotFound(format!(
                "conversation `{conversation_id}`"
            )));
        };

        let conv_id_str = conv_uuid.to_string();
        let sessions = self.list_bot_chat_sessions(&bot.id).await?;
        let Some(target) = sessions.iter().find(|s| s.conversation_id == conv_id_str) else {
            return Err(BotError::InvalidInput(format!(
                "conversation `{conversation_id}` does not belong to bot `{}` private chat sessions",
                bot.id
            )));
        };
        if target.is_primary {
            return Err(BotError::InvalidInput(format!(
                "cannot delete primary chat session `{conversation_id}` for bot `{}`",
                bot.id
            )));
        }
        let fallback_primary_id = sessions
            .iter()
            .find(|s| s.is_primary && s.conversation_id != conv_id_str)
            .or_else(|| sessions.iter().find(|s| s.conversation_id != conv_id_str))
            .map(|s| s.conversation_id.clone());

        unregister_bot_session(conv_uuid);
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let _ = port
            .cancel_turn(CancelConversationTurn {
                conversation_id: conv_uuid,
                reason: Some("bot child chat session deleted".to_string()),
            })
            .await;

        let _ = db::models::scratch::Scratch::delete_all_by_id(&self.pool, conv_uuid).await;
        Session::delete(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        if let Ok(mut conn) = self.pool.acquire().await
            && let Err(error) =
                conversations::search::delete_from_index(&mut conn, conv_uuid).await
        {
            tracing::warn!("failed to remove deleted bot child session from search index: {error}");
        }

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let current_active = get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key)
            .await
            .ok()
            .flatten()
            .and_then(|mapping| mapping.primary_conversation_id);

        let next_active_id = if current_active.as_deref() == Some(conv_id_str.as_str())
            || current_active.is_none()
        {
            if let Some(primary_id) = fallback_primary_id {
                let metadata = json!({
                    "kind": "bot_coordinator_chat",
                    "homePath": bot.home_path,
                });
                upsert_migration_mapping(
                    &self.pool,
                    MigrationEntityKind::Run,
                    &coordinator_key,
                    &bot.id,
                    Some(primary_id.as_str()),
                    &metadata,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                if let Ok(primary_uuid) = Uuid::parse_str(&primary_id) {
                    register_bot_coordinator_session(
                        primary_uuid,
                        bot.id.clone(),
                        Some(PathBuf::from(&bot.home_path)),
                    );
                }
                primary_id
            } else {
                self.ensure_bot_chat(&bot.id).await?.conversation_id
            }
        } else {
            current_active.unwrap_or_default()
        };

        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(next_active_id.clone()),
            conversation_id: next_active_id,
        })
    }

    /// Populates `last_message_preview` and `last_message_at` on each [`BotRecord`] from the
    /// newest message across all private 1-on-1 Coordinator sessions owned by the Bot (excluding
    /// isolated group conversations and dispatched worker runs). Computing across all sessions
    /// keeps each Bot's activity timestamp and sidebar ordering invariant when switching or
    /// creating sessions.
    pub async fn enrich_bots_with_last_message(&self, bots: &mut [BotRecord]) {
        if bots.is_empty() {
            return;
        }
        if ensure_migration_state_table(&self.pool).await.is_err() {
            return;
        }
        let _ = ensure_bot_v2_schema(&self.pool).await;

        let mut excluded_convs: HashSet<Uuid> = HashSet::new();
        let mut candidate_convs_by_bot_id: HashMap<String, HashSet<Uuid>> = HashMap::new();

        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            for entry in run_mappings {
                let Some(raw_cid) = entry.primary_conversation_id.as_deref() else {
                    continue;
                };
                let Ok(uuid) = Uuid::parse_str(raw_cid) else {
                    continue;
                };
                if entry.legacy_id.starts_with(GROUP_CHAT_CONV_KEY_PREFIX) {
                    excluded_convs.insert(uuid);
                } else if let Some(bot_id) = entry
                    .legacy_id
                    .strip_prefix(COORDINATOR_CHAT_KEY_PREFIX)
                    .or_else(|| entry.legacy_id.strip_prefix(COORDINATOR_PRIMARY_CHAT_KEY_PREFIX))
                {
                    candidate_convs_by_bot_id
                        .entry(bot_id.to_string())
                        .or_default()
                        .insert(uuid);
                }
            }
        }
        if let Ok(bot_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in bot_mappings {
                if let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                {
                    candidate_convs_by_bot_id
                        .entry(entry.v2_id)
                        .or_default()
                        .insert(uuid);
                }
            }
        }
        if let Ok(worker_conv_ids) = sqlx::query_scalar::<_, String>(
            "SELECT conversation_id FROM bot_worker_runs WHERE conversation_id IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await
        {
            for raw_cid in worker_conv_ids {
                if let Ok(uuid) = Uuid::parse_str(raw_cid.trim()) {
                    excluded_convs.insert(uuid);
                }
            }
        }

        for bot in bots.iter_mut() {
            let mut conv_ids = candidate_convs_by_bot_id
                .remove(&bot.id)
                .unwrap_or_default();

            if let Ok(Some(project)) =
                Project::find_any_by_root_path(&self.pool, &bot.home_path).await
                && let Ok(workspaces) =
                    Workspace::find_by_project_id_with_status(&self.pool, project.id).await
            {
                for ws in workspaces {
                    if let Ok(ws_sessions) =
                        Session::find_by_workspace_id(&self.pool, ws.workspace.id).await
                    {
                        for session in ws_sessions {
                            conv_ids.insert(session.id);
                        }
                    }
                }
            }

            conv_ids.retain(|uuid| !excluded_convs.contains(uuid));
            if conv_ids.is_empty() {
                continue;
            }

            let mut newest: Option<(String, String, Uuid)> = None;
            for conv_uuid in conv_ids {
                if let Some((preview, timestamp)) =
                    extract_latest_conversation_message_preview(&self.pool, conv_uuid).await
                {
                    let is_newer = match &newest {
                        None => true,
                        Some((_, best_ts, best_id)) => {
                            timestamp > *best_ts || (timestamp == *best_ts && conv_uuid > *best_id)
                        }
                    };
                    if is_newer {
                        newest = Some((preview, timestamp, conv_uuid));
                    }
                }
            }

            if let Some((preview, timestamp, _)) = newest {
                bot.last_message_preview = Some(preview);
                bot.last_message_at = Some(timestamp);
            }
        }
    }

    /// Populates `last_message_preview` and `last_message_at` on each [`GroupSpaceV2Record`]
    /// from the newest row in `group_chat_messages_v2`.
    pub async fn enrich_groups_with_last_message(&self, groups: &mut [GroupSpaceV2Record]) {
        if groups.is_empty() {
            return;
        }
        for group in groups.iter_mut() {
            let row = sqlx::query(
                "SELECT sender_name, content, created_at
                 FROM group_chat_messages_v2
                 WHERE group_id = ?
                 ORDER BY created_at DESC, id DESC
                 LIMIT 1",
            )
            .bind(&group.id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten();
            let Some(row) = row else {
                continue;
            };
            let sender_name = row
                .try_get::<String, _>("sender_name")
                .unwrap_or_default();
            let content = row.try_get::<String, _>("content").unwrap_or_default();
            let created_at = row.try_get::<String, _>("created_at").ok();
            let trimmed_sender = sender_name.trim();
            let raw_preview = if trimmed_sender.is_empty()
                || trimmed_sender.eq_ignore_ascii_case("you")
                || trimmed_sender.eq_ignore_ascii_case("user")
                || trimmed_sender == "我"
            {
                content
            } else {
                format!("{trimmed_sender}: {content}")
            };
            if let Some(preview) =
                format_single_line_preview(&raw_preview, LAST_MESSAGE_PREVIEW_MAX_CHARS)
            {
                group.last_message_preview = Some(preview);
                group.last_message_at = created_at;
            }
        }
    }

    /// Returns whether legacy connector inheritance selection is required and the number
    /// of migrated Bots and Connector Accounts.
    pub async fn migration_status(&self) -> BotResult<BotMigrationStatusResult> {
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let needs_connector_inheritance_selection = self
            .migrator
            .needs_connector_inheritance_selection()
            .await?;
        let migrated_bot_count =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .len();
        let migrated_account_count =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::ConnectorAccount)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .len();

        Ok(BotMigrationStatusResult {
            needs_connector_inheritance_selection,
            migrated_bot_count,
            migrated_account_count,
        })
    }

    /// Marks the legacy connector inheritance selection prompt as resolved.
    pub async fn migration_resolve(&self) -> BotResult<bool> {
        self.migrator.mark_connector_inheritance_resolved().await?;
        Ok(true)
    }

    /// Reads `<group.home_path>/GROUP.md` safely, returning an empty string if absent.
    pub async fn read_group_charter(&self, group_id: &str) -> BotResult<GroupCharterContent> {
        let detail = self.groups.get_group(group_id).await?;
        let path = PathBuf::from(&detail.group.home_path).join(GROUP_CHARTER_FILE);
        let content = if path.exists() {
            std::fs::read_to_string(&path).map_err(|err| {
                BotError::Internal(anyhow::anyhow!(
                    "failed to read group charter {}: {err}",
                    path.display()
                ))
            })?
        } else {
            String::new()
        };
        Ok(GroupCharterContent {
            content,
            path: path.to_string_lossy().into_owned(),
        })
    }

    /// Atomically writes `<group.home_path>/GROUP.md` and emits `BotHostEvent::GroupSpaceChanged`.
    pub async fn write_group_charter(
        &self,
        group_id: &str,
        content: &str,
    ) -> BotResult<GroupCharterContent> {
        let detail = self.groups.get_group(group_id).await?;
        let group_home = PathBuf::from(&detail.group.home_path);
        std::fs::create_dir_all(&group_home).map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "failed to create group home {}: {err}",
                group_home.display()
            ))
        })?;
        let path = group_home.join(GROUP_CHARTER_FILE);
        atomic_write_str(&path, content)?;
        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });
        Ok(GroupCharterContent {
            content: content.to_string(),
            path: path.to_string_lossy().into_owned(),
        })
    }

    async fn ensure_primary_group_session(
        &self,
        group_id: &str,
    ) -> BotResult<GroupChatSessionV2Record> {
        ensure_bot_v2_schema(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        if let Some(primary) =
            GroupChatSessionV2Db::find_primary_by_group(&self.pool, group_id).await?
        {
            return Ok(primary);
        }
        let _guard = self.chat_ensure_lock.lock().await;
        if let Some(primary) =
            GroupChatSessionV2Db::find_primary_by_group(&self.pool, group_id).await?
        {
            return Ok(primary);
        }
        let inserted = GroupChatSessionV2Db::insert(
            &self.pool,
            NewGroupChatSessionV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: group_id.to_string(),
                name: None,
                is_primary: true,
            },
        )
        .await?;
        Ok(inserted)
    }

    async fn resolve_active_group_session(
        &self,
        group_id: &str,
    ) -> BotResult<GroupChatSessionV2Record> {
        let primary = self.ensure_primary_group_session(group_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let active_key = format!("{GROUP_ACTIVE_SESSION_KEY_PREFIX}{group_id}");
        if let Ok(Some(mapping)) =
            get_migration_mapping(&self.pool, MigrationEntityKind::Group, &active_key).await
            && let Some(active_sid) = mapping.primary_conversation_id.as_deref()
            && let Ok(Some(session)) = GroupChatSessionV2Db::get_by_id(&self.pool, active_sid).await
            && session.group_id == group_id
        {
            return Ok(session);
        }
        Ok(primary)
    }

    /// Lists all chat sessions for `group_id` (including its stable primary session and any
    /// additional sessions), ordered newest activity first.
    pub async fn list_group_chat_sessions(
        &self,
        group_id: &str,
    ) -> BotResult<Vec<BotChatSessionSummary>> {
        let detail = self.groups.get_group(group_id).await?;
        let active = self.resolve_active_group_session(&detail.group.id).await?;
        let sessions = GroupChatSessionV2Db::list_by_group(&self.pool, &detail.group.id).await?;

        let active_round_session_id: Option<Option<String>> = self
            .active_group_rounds
            .read()
            .await
            .get(&detail.group.id)
            .map(|round| round.session_id.clone());

        let secondary_ids: HashSet<&str> = sessions
            .iter()
            .filter(|s| !s.is_primary)
            .map(|s| s.id.as_str())
            .collect();
        let group_conv_prefix = format!("{GROUP_CHAT_CONV_KEY_PREFIX}{}:", detail.group.id);
        let mut primary_conv_uuids: Vec<Uuid> = Vec::new();
        let mut secondary_conv_uuids: HashMap<String, Vec<Uuid>> = HashMap::new();
        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            for entry in run_mappings {
                let Some(remainder) = entry.legacy_id.strip_prefix(&group_conv_prefix) else {
                    continue;
                };
                let Some(raw_cid) = entry.primary_conversation_id.as_deref() else {
                    continue;
                };
                let Ok(conv_uuid) = Uuid::parse_str(raw_cid) else {
                    continue;
                };
                if let Some((sid, _bot_id)) = remainder.split_once(':') {
                    if secondary_ids.contains(sid) {
                        secondary_conv_uuids
                            .entry(sid.to_string())
                            .or_default()
                            .push(conv_uuid);
                    }
                } else {
                    primary_conv_uuids.push(conv_uuid);
                }
            }
        }

        let status_rank = |status: &SessionStatus| -> u8 {
            match status {
                SessionStatus::InProgress => 4,
                SessionStatus::InReview => 3,
                SessionStatus::Done => 2,
                SessionStatus::Todo => 1,
                SessionStatus::Archived => 0,
            }
        };

        let mut summaries = Vec::with_capacity(sessions.len());
        for session in sessions {
            let (message_count, latest_msg_at) = GroupChatMessageV2Db::count_and_latest_by_session(
                &self.pool,
                &detail.group.id,
                &session.id,
                session.is_primary,
            )
            .await
            .unwrap_or((0, None));
            let updated_at = match latest_msg_at {
                Some(latest) if latest > session.updated_at => latest,
                _ => session.updated_at.clone(),
            };

            let is_round_in_progress = match active_round_session_id.as_ref() {
                Some(None) => session.is_primary,
                Some(Some(round_sid)) => round_sid == &session.id,
                None => false,
            };
            let resolved_status = if is_round_in_progress {
                SessionStatus::InProgress
            } else {
                let conv_uuids: &[Uuid] = if session.is_primary {
                    &primary_conv_uuids
                } else {
                    secondary_conv_uuids
                        .get(&session.id)
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                };
                let mut best: Option<SessionStatus> = None;
                for conv_uuid in conv_uuids {
                    if let Ok(Some(conv_session)) = Session::find_by_id(&self.pool, *conv_uuid).await
                        && best
                            .as_ref()
                            .is_none_or(|cur| status_rank(&conv_session.status) > status_rank(cur))
                    {
                        best = Some(conv_session.status);
                    }
                }
                best.unwrap_or(if message_count > 0 {
                    SessionStatus::Done
                } else {
                    SessionStatus::Todo
                })
            };

            summaries.push(BotChatSessionSummary {
                is_active: session.id == active.id,
                is_primary: session.is_primary,
                conversation_id: session.id,
                name: session.name,
                agent_id: None,
                status: Some(resolved_status.to_string()),
                created_at: session.created_at,
                updated_at,
                message_count,
            });
        }
        summaries.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });
        Ok(summaries)
    }

    /// Creates a brand-new secondary Group chat session for `group_id`, sets it as active,
    /// and emits `BotHostEvent::GroupSpaceChanged`.
    pub async fn new_group_chat_session(
        &self,
        group_id: &str,
    ) -> BotResult<GroupChatSessionEnsureResult> {
        let detail = self.groups.get_group(group_id).await?;
        let _primary = self.ensure_primary_group_session(&detail.group.id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let created = GroupChatSessionV2Db::insert(
            &self.pool,
            NewGroupChatSessionV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: detail.group.id.clone(),
                name: None,
                is_primary: false,
            },
        )
        .await?;

        let active_key = format!("{GROUP_ACTIVE_SESSION_KEY_PREFIX}{}", detail.group.id);
        let metadata = json!({
            "kind": "group_active_session",
            "groupId": detail.group.id,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Group,
            &active_key,
            &detail.group.id,
            Some(created.id.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });

        Ok(GroupChatSessionEnsureResult {
            group_id: detail.group.id,
            session_id: created.id,
        })
    }

    /// Switches the active chat session for `group_id` to an existing session belonging strictly
    /// to `group_id` and emits `BotHostEvent::GroupSpaceChanged`.
    pub async fn switch_group_chat_session(
        &self,
        group_id: &str,
        session_id: &str,
    ) -> BotResult<GroupChatSessionEnsureResult> {
        let detail = self.groups.get_group(group_id).await?;
        let _primary = self.ensure_primary_group_session(&detail.group.id).await?;
        let trimmed_sid = session_id.trim();
        let Some(target) = GroupChatSessionV2Db::get_by_id(&self.pool, trimmed_sid).await? else {
            return Err(BotError::NotFound(format!(
                "group chat session `{trimmed_sid}`"
            )));
        };
        if target.group_id != detail.group.id {
            return Err(BotError::InvalidInput(format!(
                "group chat session `{trimmed_sid}` belongs to group `{}`, not `{}`",
                target.group_id, detail.group.id
            )));
        }

        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let active_key = format!("{GROUP_ACTIVE_SESSION_KEY_PREFIX}{}", detail.group.id);
        let metadata = json!({
            "kind": "group_active_session",
            "groupId": detail.group.id,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Group,
            &active_key,
            &detail.group.id,
            Some(target.id.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let is_target_round_in_progress = {
            let rounds = self.active_group_rounds.read().await;
            match rounds.get(&detail.group.id).map(|r| &r.session_id) {
                Some(None) => target.is_primary,
                Some(Some(round_sid)) => round_sid == &target.id,
                None => false,
            }
        };
        if !is_target_round_in_progress
            && let Ok(run_mappings) =
                list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            let group_conv_prefix = format!("{GROUP_CHAT_CONV_KEY_PREFIX}{}:", detail.group.id);
            for entry in run_mappings {
                let Some(remainder) = entry.legacy_id.strip_prefix(&group_conv_prefix) else {
                    continue;
                };
                let belongs_to_target = if target.is_primary {
                    !remainder.contains(':')
                } else {
                    remainder
                        .split_once(':')
                        .is_some_and(|(sid, _)| sid == target.id)
                };
                if belongs_to_target
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(conv_uuid) = Uuid::parse_str(raw_cid)
                {
                    let _ = conversations::workbench_status::mark_latest_turn_viewed(
                        &self.pool, conv_uuid,
                    )
                    .await;
                }
            }
        }

        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });

        Ok(GroupChatSessionEnsureResult {
            group_id: detail.group.id,
            session_id: target.id,
        })
    }

    /// Deletes a single non-primary chat session belonging to `group_id`, preserving the Group,
    /// its memberships, its home directory, and its primary session. If the deleted session was
    /// active, switches the active pointer back to the Group's primary session.
    pub async fn delete_group_chat_session(
        &self,
        group_id: &str,
        session_id: &str,
    ) -> BotResult<GroupChatSessionEnsureResult> {
        let detail = self.groups.get_group(group_id).await?;
        let primary = self.ensure_primary_group_session(&detail.group.id).await?;
        let trimmed_sid = session_id.trim();
        let Some(target) = GroupChatSessionV2Db::get_by_id(&self.pool, trimmed_sid).await? else {
            return Err(BotError::NotFound(format!(
                "group chat session `{trimmed_sid}`"
            )));
        };
        if target.group_id != detail.group.id {
            return Err(BotError::InvalidInput(format!(
                "group chat session `{trimmed_sid}` belongs to group `{}`, not `{}`",
                target.group_id, detail.group.id
            )));
        }
        if target.is_primary {
            return Err(BotError::InvalidInput(format!(
                "cannot delete primary chat session `{trimmed_sid}` for group `{}`",
                detail.group.id
            )));
        }

        // Clear any active round specifically scoped to this secondary session.
        {
            let mut rounds = self.active_group_rounds.write().await;
            if rounds
                .get(&detail.group.id)
                .is_some_and(|round| round.session_id.as_deref() == Some(target.id.as_str()))
            {
                rounds.remove(&detail.group.id);
            }
        }

        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        // Clean up isolated per-member conversations strictly for this secondary session.
        let session_conv_prefix = format!(
            "{GROUP_CHAT_CONV_KEY_PREFIX}{}:{}:",
            detail.group.id, target.id
        );
        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            let port = ConversationSessionExecutionPort::new(self.conversations.clone());
            for entry in run_mappings {
                if !entry.legacy_id.starts_with(&session_conv_prefix) {
                    continue;
                }
                if let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(conv_uuid) = Uuid::parse_str(raw_cid)
                {
                    unregister_bot_session(conv_uuid);
                    let _ = port
                        .cancel_turn(CancelConversationTurn {
                            conversation_id: conv_uuid,
                            reason: Some("group child chat session deleted".to_string()),
                        })
                        .await;
                    let _ =
                        db::models::scratch::Scratch::delete_all_by_id(&self.pool, conv_uuid).await;
                    let _ = Session::delete(&self.pool, conv_uuid).await;
                    if let Ok(mut conn) = self.pool.acquire().await {
                        let _ = conversations::search::delete_from_index(&mut conn, conv_uuid).await;
                    }
                }
                let _ = delete_migration_mapping(
                    &self.pool,
                    MigrationEntityKind::Run,
                    &entry.legacy_id,
                )
                .await;
            }
        }

        GroupChatMessageV2Db::delete_by_group_session(&self.pool, &detail.group.id, &target.id)
            .await?;
        GroupChatSessionV2Db::delete_by_id(&self.pool, &detail.group.id, &target.id).await?;

        let active_key = format!("{GROUP_ACTIVE_SESSION_KEY_PREFIX}{}", detail.group.id);
        let current_active =
            get_migration_mapping(&self.pool, MigrationEntityKind::Group, &active_key)
                .await
                .ok()
                .flatten()
                .and_then(|mapping| mapping.primary_conversation_id);

        let next_active_session_id =
            if current_active.as_deref() == Some(target.id.as_str()) || current_active.is_none() {
                let metadata = json!({
                    "kind": "group_active_session",
                    "groupId": detail.group.id,
                });
                upsert_migration_mapping(
                    &self.pool,
                    MigrationEntityKind::Group,
                    &active_key,
                    &detail.group.id,
                    Some(primary.id.as_str()),
                    &metadata,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                primary.id
            } else {
                current_active.unwrap_or(primary.id)
            };

        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });

        Ok(GroupChatSessionEnsureResult {
            group_id: detail.group.id,
            session_id: next_active_session_id,
        })
    }

    /// Lists persisted Group chat messages (and their dispatched Bot Coordinator turns) for the
    /// group's active chat session in chronological order.
    pub async fn list_group_chat_messages(
        &self,
        group_id: &str,
        limit: Option<usize>,
    ) -> BotResult<Vec<GroupChatMessageRecord>> {
        let detail = self.groups.get_group(group_id).await?;
        let active = self.resolve_active_group_session(&detail.group.id).await?;
        GroupChatMessageV2Db::list_by_group_session(
            &self.pool,
            &detail.group.id,
            &active.id,
            active.is_primary,
            limit,
        )
        .await
        .map_err(BotError::from)
    }

    /// Persists a Worker run's `completion_wake` policy so settlement wakeups honor
    /// `Always`, `SettledOnly`, and `Silent` across adapters and restarts.
    pub async fn record_worker_completion_wake(
        &self,
        worker_run_id: &str,
        completion_wake: BotWorkerCompletionWake,
    ) {
        persist_worker_completion_wake(&self.pool, worker_run_id, completion_wake).await;
    }

    /// Transfers an existing Worker run (and its underlying project worktree session)
    /// from its current owning Bot to `target_bot_id`, creating a linked `BotItem` under
    /// the target Bot, transferring runtime ownership, and waking the target Coordinator.
    pub async fn transfer_worker_to_bot(
        &self,
        worker_run_id: &str,
        target_bot_id: &str,
        note: Option<&str>,
    ) -> BotResult<WorkerTransferResult> {
        let worker_id = worker_run_id.trim();
        let target_id = target_bot_id.trim();
        if worker_id.is_empty() {
            return Err(BotError::InvalidInput("worker_run_id cannot be empty".into()));
        }
        if target_id.is_empty() {
            return Err(BotError::InvalidInput("target_bot_id cannot be empty".into()));
        }

        let worker = BotWorkerRunDb::get_by_id(&self.pool, worker_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("bot worker `{worker_id}`")))?;
        if worker.status == BotWorkerStatus::Cancelled {
            return Err(BotError::InvalidInput(format!(
                "cannot transfer cancelled worker `{}`",
                worker.id
            )));
        }
        if worker.bot_id == target_id {
            return Err(BotError::InvalidInput(format!(
                "worker `{}` is already owned by bot `{target_id}`",
                worker.id
            )));
        }

        let target_bot = self.homes.get_bot(target_id).await?;
        if target_bot.status == BotStatus::Archived {
            return Err(BotError::InvalidInput(format!(
                "cannot transfer worker to archived bot `{target_id}`"
            )));
        }

        let from_bot_id = worker.bot_id.clone();
        let from_item_id = worker.item_id.clone();
        let from_bot_name = self
            .homes
            .get_bot(&from_bot_id)
            .await
            .map(|b| b.name)
            .unwrap_or_else(|_| from_bot_id.clone());
        let source_item = BotItemDb::get_by_id(&self.pool, &from_item_id).await?;

        let trimmed_note = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let item_title = worker
            .role_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                source_item
                    .as_ref()
                    .map(|i| i.title.trim())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("Transferred worker")
            .to_string();

        let item_summary = match (&trimmed_note, source_item.as_ref().map(|i| i.summary.trim())) {
            (Some(note_text), Some(src)) if !src.is_empty() => format!("{note_text}\n\n{src}"),
            (Some(note_text), _) => note_text.clone(),
            (None, Some(src)) if !src.is_empty() => src.to_string(),
            _ => format!("Transferred from {from_bot_name}"),
        };

        let new_item_id = format!("itm_{}", Uuid::new_v4().simple());
        let new_item = BotItemDb::insert(
            &self.pool,
            NewBotItemRow {
                id: new_item_id,
                bot_id: target_bot.id.clone(),
                group_id: None,
                parent_item_id: None,
                title: item_title.clone(),
                summary: item_summary,
                status: BotItemStatus::Working,
                priority: source_item
                    .as_ref()
                    .map(|i| i.priority)
                    .unwrap_or(BotItemPriority::Normal),
                source_kind: BotItemSourceKind::User,
                source_ref: worker
                    .conversation_id
                    .clone()
                    .or_else(|| Some(worker.id.clone())),
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            },
        )
        .await?;

        let next_status = if worker.status.is_terminal() {
            BotWorkerStatus::WaitingForInput
        } else {
            worker.status
        };
        let next_phase = format!("transferred_from:{from_bot_id}");

        let updated_worker = BotWorkerRunDb::transfer_to_bot(
            &self.pool,
            &worker.id,
            &target_bot.id,
            &new_item.id,
            next_status,
            Some(&next_phase),
        )
        .await?;

        // Revoke old Bot relay tokens and re-bind local session ownership to the target Bot.
        self.relay_tokens.revoke_by_worker_run_id(&updated_worker.id);
        if normalize_remote_env_id(updated_worker.target_environment_id.as_deref()).is_none()
            && let Some(raw_cid) = updated_worker.conversation_id.as_deref()
            && let Ok(conv_uuid) = Uuid::parse_str(raw_cid)
        {
            unregister_bot_session(conv_uuid);
            register_bot_worker_session(
                conv_uuid,
                target_bot.id.clone(),
                updated_worker.id.clone(),
                Vec::new(),
                Some(PathBuf::from(&target_bot.home_path)),
            );
        }

        // Notify both old and new Bot workbenches so lists update immediately.
        if let Some(src_item) = source_item {
            let _ = self.event_tx.send(BotHostEvent::BotItemChanged {
                bot_id: from_bot_id.clone(),
                group_id: src_item.group_id,
                item_id: src_item.id,
                status: src_item.status,
                version: src_item.version,
            });
        }
        let _ = self.event_tx.send(BotHostEvent::BotItemChanged {
            bot_id: target_bot.id.clone(),
            group_id: new_item.group_id.clone(),
            item_id: new_item.id.clone(),
            status: new_item.status,
            version: new_item.version,
        });
        let _ = self.event_tx.send(BotHostEvent::BotWorkerUpdated {
            bot_id: from_bot_id.clone(),
            item_id: from_item_id,
            worker_run_id: updated_worker.id.clone(),
            status: updated_worker.status,
            progress_phase: updated_worker.progress_phase.clone(),
        });
        let _ = self.event_tx.send(BotHostEvent::BotWorkerUpdated {
            bot_id: target_bot.id.clone(),
            item_id: new_item.id.clone(),
            worker_run_id: updated_worker.id.clone(),
            status: updated_worker.status,
            progress_phase: updated_worker.progress_phase.clone(),
        });

        let conv_line = updated_worker
            .conversation_id
            .as_deref()
            .map(|cid| format!("- Session: `dimo://conversation/{cid}` (`{cid}`)\n"))
            .unwrap_or_default();
        let worktree_line = match (&updated_worker.worktree_path, &updated_worker.git_branch) {
            (Some(path), Some(branch)) => format!("- Worktree: `{path}` (branch `{branch}`)\n"),
            (Some(path), None) => format!("- Worktree: `{path}`\n"),
            (None, Some(branch)) => format!("- Branch: `{branch}`\n"),
            (None, None) => String::new(),
        };
        let note_line = trimmed_note
            .as_deref()
            .map(|n| format!("- Handoff note from user: {n}\n"))
            .unwrap_or_default();
        let wake_prompt = format!(
            "[Worker Transferred]\n\
             The user transferred an active workspace worker session from **{from_bot_name}** (`{from_bot_id}`) to you.\n\
             - Title: {item_title}\n\
             - Item ID: `{item_id}`\n\
             - Worker Run ID: `{worker_id}`\n\
             - Status: `{status}`\n\
             {conv_line}{worktree_line}{note_line}\
             You now own this worker session. Inspect its recent progress with `worker_inspect`, steer or continue it with `worker_steer` if needed, and briefly acknowledge takeover to the user.",
            item_id = new_item.id,
            worker_id = updated_worker.id,
            status = updated_worker.status.as_str(),
        );
        self.turn_queue.enqueue(QueuedBotTurn::internal_event(
            BotInteractionOrigin::bot_dm(target_bot.id.clone(), None),
            TurnPriority::InteractiveCardWake,
            Some(format!("worker_transfer:{}", updated_worker.id)),
            "worker_transferred",
            wake_prompt,
            "bot_v2_worker_transfer",
        ));

        Ok(WorkerTransferResult {
            worker: updated_worker,
            item: new_item,
            from_bot_id,
            to_bot_id: target_bot.id,
        })
    }

    /// Adopts an existing workspace session into `target_bot_id` as a tracked `BotItem` +
    /// `BotWorkerRun` (in-place, with no wrapper chat) and wakes the target Bot Coordinator.
    /// If the session is already owned by another Bot, seamlessly transfers it to `target_bot_id`.
    pub async fn hand_session_to_bot(
        &self,
        conversation_id: &str,
        target_bot_id: &str,
        title: Option<&str>,
        note: Option<&str>,
    ) -> BotResult<SessionHandToBotResult> {
        let conv_raw = conversation_id.trim();
        let target_id = target_bot_id.trim();
        if conv_raw.is_empty() {
            return Err(BotError::InvalidInput(
                "conversation_id cannot be empty".into(),
            ));
        }
        if target_id.is_empty() {
            return Err(BotError::InvalidInput("target_bot_id cannot be empty".into()));
        }
        let conv_uuid = Uuid::parse_str(conv_raw).map_err(|err| {
            BotError::InvalidInput(format!("invalid conversation_id `{conv_raw}`: {err}"))
        })?;

        let target_bot = self.homes.get_bot(target_id).await?;
        if target_bot.status == BotStatus::Archived {
            return Err(BotError::InvalidInput(format!(
                "cannot hand session to archived bot `{target_id}`"
            )));
        }

        // If this conversation is already tracked as a non-cancelled Bot worker run:
        // - same Bot (and not handed_over) -> reject as duplicate
        // - different Bot -> transfer directly so the user gets seamless Bot -> Bot handoff
        if let Some(existing) = BotWorkerRunDb::get_by_conversation_id(&self.pool, conv_raw).await?
            && existing.status != BotWorkerStatus::Cancelled
        {
            if existing.bot_id == target_bot.id && existing.status != BotWorkerStatus::HandedOver {
                return Err(BotError::InvalidInput(format!(
                    "session `{conv_raw}` is already managed by bot `{}`",
                    target_bot.name
                )));
            }
            if existing.bot_id != target_bot.id {
                let transferred = self
                    .transfer_worker_to_bot(&existing.id, &target_bot.id, note)
                    .await?;
                return Ok(SessionHandToBotResult {
                    worker: transferred.worker,
                    item: transferred.item,
                    conversation_id: conv_raw.to_string(),
                    target_bot_id: target_bot.id,
                    transferred_from_bot_id: Some(transferred.from_bot_id),
                });
            }
        }

        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| BotError::NotFound(format!("session `{conv_raw}`")))?;
        let workspace = Workspace::find_by_id(&self.pool, session.workspace_id)
            .await
            .ok()
            .flatten();

        let has_active_turn = find_active_turn_id(&self.pool, conv_uuid).await.is_some();
        let worker_status = if has_active_turn {
            BotWorkerStatus::Running
        } else {
            BotWorkerStatus::WaitingForInput
        };
        let progress_phase = if has_active_turn {
            "adopted_running"
        } else {
            "adopted_ready"
        };

        let resolved_title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| session.name.as_deref().map(str::trim).filter(|s| !s.is_empty()))
            .or_else(|| {
                session
                    .initial_prompt
                    .as_deref()
                    .and_then(|p| p.lines().next())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("Workspace session");
        let resolved_title: String = resolved_title.chars().take(120).collect();

        let trimmed_note = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let latest_summary = extract_latest_conversation_summary(&self.pool, conv_uuid).await;
        let item_summary = match (&trimmed_note, latest_summary.as_deref()) {
            (Some(note_text), Some(summary)) if !summary.is_empty() => {
                format!("{note_text}\n\n{summary}")
            }
            (Some(note_text), _) => note_text.clone(),
            (None, Some(summary)) if !summary.is_empty() => summary.to_string(),
            _ => session
                .initial_prompt
                .clone()
                .unwrap_or_else(|| resolved_title.clone()),
        };

        let agent_id = session
            .agent_id
            .as_ref()
            .map(|a| a.as_str().to_string())
            .or_else(|| {
                session
                    .executor
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| {
                target_bot
                    .default_agent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "claude_code".to_string());

        let worktree_path = workspace.as_ref().and_then(|w| {
            w.agent_working_dir
                .clone()
                .or_else(|| w.container_ref.clone())
        });
        let git_branch = workspace
            .as_ref()
            .map(|w| w.branch.trim().to_string())
            .filter(|b| !b.is_empty());
        let target_project_id = workspace.as_ref().map(|w| w.project_id.to_string());
        let worktree_strategy = if workspace.as_ref().is_some_and(|w| w.use_worktree) {
            BotWorktreeStrategy::ExistingWorktree
        } else {
            BotWorktreeStrategy::Root
        };

        let item_id = format!("itm_{}", Uuid::new_v4().simple());
        let item = BotItemDb::insert(
            &self.pool,
            NewBotItemRow {
                id: item_id,
                bot_id: target_bot.id.clone(),
                group_id: None,
                parent_item_id: None,
                title: resolved_title.clone(),
                summary: item_summary,
                status: BotItemStatus::Working,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: Some(conv_raw.to_string()),
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            },
        )
        .await?;

        let worker_id = format!("wrk_{}", Uuid::new_v4().simple());
        let worker = BotWorkerRunDb::insert(
            &self.pool,
            NewBotWorkerRunRow {
                id: worker_id,
                item_id: item.id.clone(),
                bot_id: target_bot.id.clone(),
                delegation_run_id: None,
                conversation_id: Some(conv_raw.to_string()),
                role_label: Some(resolved_title.clone()),
                target_environment_id: Some("local".to_string()),
                target_project_id,
                worktree_strategy,
                worktree_path: worktree_path.clone(),
                git_branch: git_branch.clone(),
                agent_id,
                model_id: None,
                status: worker_status,
                progress_phase: Some(progress_phase.to_string()),
            },
        )
        .await?;

        persist_worker_completion_wake(&self.pool, &worker.id, BotWorkerCompletionWake::Always)
            .await;
        register_bot_worker_session(
            conv_uuid,
            target_bot.id.clone(),
            worker.id.clone(),
            Vec::new(),
            Some(PathBuf::from(&target_bot.home_path)),
        );

        let _ = self.event_tx.send(BotHostEvent::BotItemChanged {
            bot_id: target_bot.id.clone(),
            group_id: item.group_id.clone(),
            item_id: item.id.clone(),
            status: item.status,
            version: item.version,
        });
        let _ = self.event_tx.send(BotHostEvent::BotWorkerUpdated {
            bot_id: target_bot.id.clone(),
            item_id: item.id.clone(),
            worker_run_id: worker.id.clone(),
            status: worker.status,
            progress_phase: worker.progress_phase.clone(),
        });

        let worktree_line = match (&worktree_path, &git_branch) {
            (Some(path), Some(branch)) => format!("- Worktree: `{path}` (branch `{branch}`)\n"),
            (Some(path), None) => format!("- Worktree: `{path}`\n"),
            (None, Some(branch)) => format!("- Branch: `{branch}`\n"),
            (None, None) => String::new(),
        };
        let note_line = trimmed_note
            .as_deref()
            .map(|n| format!("- Instruction from user: {n}\n"))
            .unwrap_or_default();
        let state_hint = if has_active_turn {
            "The session currently has an active turn running; you will be notified automatically when it settles."
        } else {
            "The session is idle and ready for you to inspect (`worker_inspect`) or continue (`worker_steer`)."
        };
        let wake_prompt = format!(
            "[Workspace Session Handed To You]\n\
             The user handed an existing workspace session to you as a tracked Worker.\n\
             - Title: {resolved_title}\n\
             - Session: `dimo://conversation/{conv_raw}` (`{conv_raw}`)\n\
             - Item ID: `{item_id}`\n\
             - Worker Run ID: `{worker_id}`\n\
             {worktree_line}{note_line}\
             {state_hint} Review the session context and acknowledge takeover to the user.",
            item_id = item.id,
            worker_id = worker.id,
        );
        self.turn_queue.enqueue(QueuedBotTurn::internal_event(
            BotInteractionOrigin::bot_dm(target_bot.id.clone(), None),
            TurnPriority::InteractiveCardWake,
            Some(format!("session_handoff:{conv_raw}")),
            "session_handed_to_bot",
            wake_prompt,
            "bot_v2_session_hand_to_bot",
        ));

        Ok(SessionHandToBotResult {
            worker,
            item,
            conversation_id: conv_raw.to_string(),
            target_bot_id: target_bot.id,
            transferred_from_bot_id: None,
        })
    }

    /// Drops any active sequential round state for `group_id` (e.g. on group deletion).
    pub async fn clear_active_group_round(&self, group_id: &str) {
        self.active_group_rounds.write().await.remove(group_id);
    }

    async fn load_group_round_robin_cursor(&self, group_id: &str) -> usize {
        if let Ok(map) = self.group_round_cursors.lock()
            && let Some(&cursor) = map.get(group_id)
        {
            return cursor;
        }
        if ensure_migration_state_table(&self.pool).await.is_ok() {
            let cursor_key = format!("{GROUP_RR_CURSOR_KEY_PREFIX}{group_id}");
            if let Ok(Some(mapping)) =
                get_migration_mapping(&self.pool, MigrationEntityKind::Group, &cursor_key).await
                && let Some(cursor) = mapping.metadata_json.get("cursor").and_then(Value::as_u64)
            {
                let cursor_usize = cursor as usize;
                if let Ok(mut map) = self.group_round_cursors.lock() {
                    map.insert(group_id.to_string(), cursor_usize);
                }
                return cursor_usize;
            }
        }
        0
    }

    async fn persist_group_round_robin_cursor(&self, group_id: &str, cursor: usize) {
        if let Ok(mut map) = self.group_round_cursors.lock() {
            map.insert(group_id.to_string(), cursor);
        }
        if ensure_migration_state_table(&self.pool).await.is_ok() {
            let cursor_key = format!("{GROUP_RR_CURSOR_KEY_PREFIX}{group_id}");
            let metadata = json!({
                "kind": "group_rr_cursor",
                "cursor": cursor,
            });
            if let Err(error) = upsert_migration_mapping(
                &self.pool,
                MigrationEntityKind::Group,
                &cursor_key,
                group_id,
                None,
                &metadata,
            )
            .await
            {
                tracing::warn!(
                    group_id = %group_id,
                    cursor,
                    %error,
                    "failed to persist group round-robin cursor"
                );
            }
        }
    }

    /// Routes a Group chat message sequentially using `GroupRoundScheduler` (respecting
    /// `@mentions` and `group.governance_mode`), dispatching only the first active seat
    /// initially and advancing subsequent seats/handoffs as each turn settles.
    pub async fn send_group_chat_message(
        &self,
        group_id: &str,
        content: &str,
        sender_name: Option<&str>,
    ) -> BotResult<GroupChatSendResult> {
        self.send_group_chat_message_with_attachments(
            group_id,
            content,
            sender_name,
            Vec::new(),
            Vec::new(),
        )
        .await
    }

    /// Routes a Group chat message with optional multimodal `images` and `file_refs` using
    /// sequential `GroupRoundScheduler` orchestration in isolated per-`(group_id, bot_id)`
    /// conversations.
    pub async fn send_group_chat_message_with_attachments(
        &self,
        group_id: &str,
        content: &str,
        sender_name: Option<&str>,
        images: Vec<String>,
        file_refs: Vec<ConversationFileRef>,
    ) -> BotResult<GroupChatSendResult> {
        let trimmed = content.trim();
        if trimmed.is_empty() && images.is_empty() && file_refs.is_empty() {
            return Err(BotError::InvalidInput(
                "group message content cannot be empty".to_string(),
            ));
        }

        let detail = self.groups.get_group(group_id).await?;
        if detail.group.status != BotStatus::Active {
            return Err(BotError::InvalidInput(format!(
                "group `{}` is {} and cannot accept new messages",
                detail.group.id,
                detail.group.status.as_str()
            )));
        }
        let roster: Vec<_> = self
            .groups
            .load_group_roster(group_id)
            .await?
            .into_iter()
            .filter(|member| member.active)
            .collect();
        if roster.is_empty() {
            return Err(BotError::InvalidInput(format!(
                "group `{}` has no active member bots",
                detail.group.id
            )));
        }

        let initial_cursor = self.load_group_round_robin_cursor(&detail.group.id).await;
        let mut scheduler = GroupRoundScheduler::new(
            detail.group.id.clone(),
            GroupRoundPolicy::new(detail.group.governance_mode),
            roster,
        )
        .with_round_robin_cursor(initial_cursor);
        let plan = scheduler.on_user_message(trimmed);
        self.persist_group_round_robin_cursor(&detail.group.id, scheduler.round_robin_cursor())
            .await;

        let mut seen = HashSet::new();
        let mut routed_bot_ids = Vec::new();
        for scheduled in &plan.queue {
            let bot_id = scheduled.seat.bot_id().to_string();
            if seen.insert(bot_id.clone()) {
                routed_bot_ids.push(bot_id);
            }
        }
        if routed_bot_ids.is_empty()
            && let Some(active) = &plan.active_turn
        {
            routed_bot_ids.push(active.seat.bot_id().to_string());
        }

        let charter = self.read_group_charter(&detail.group.id).await?;
        let charter_excerpt = {
            let trimmed_charter = charter.content.trim();
            if trimmed_charter.is_empty() {
                None
            } else if trimmed_charter.chars().count() > GROUP_CHARTER_PROMPT_MAX_CHARS {
                Some(format!(
                    "{}…",
                    short_prefix(trimmed_charter, GROUP_CHARTER_PROMPT_MAX_CHARS)
                ))
            } else {
                Some(trimmed_charter.to_string())
            }
        };

        let sender_label = sender_name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("User")
            .to_string();

        let active_session = self.resolve_active_group_session(&detail.group.id).await?;
        let extra_session_id: Option<String> = if active_session.is_primary {
            None
        } else {
            Some(active_session.id.clone())
        };

        let message_id = Uuid::new_v4().to_string();
        let mut dispatched_turns = Vec::new();
        let mut active_slot: Option<ActiveGroupTurnSlot> = None;
        let mut last_dispatch_error: Option<BotError> = None;

        // Hold the active rounds write guard across initial dispatch + DB insert so the
        // `conversation-after-turn` bridge cannot observe turn completion before round state
        // and message row are recorded.
        let persisted = {
            let mut active_rounds = self.active_group_rounds.write().await;
            let prior_round_slot = active_rounds
                .get(&detail.group.id)
                .and_then(|state| state.active_slot.clone());

            let mut candidate_turn = plan.active_turn;
            while let Some(scheduled) = candidate_turn.take() {
                let bot_id = scheduled.seat.bot_id().to_string();
                let bot_name = scheduler
                    .member_by_seat(&scheduled.seat)
                    .map(|m| m.name.clone())
                    .unwrap_or_else(|| bot_id.clone());
                let prompt = format_group_turn_prompt(
                    &detail.group.name,
                    &detail.group.id,
                    detail.group.governance_mode,
                    scheduled.round_number,
                    &sender_label,
                    charter_excerpt.as_deref(),
                    trimmed,
                    &[],
                    None,
                );
                let origin = CollaborationSpaceOrigin {
                    space_id: detail.group.id.clone(),
                    thread_kind: "group".to_string(),
                    sender_kind: "user".to_string(),
                    sender_nickname: sender_label.clone(),
                    sender_conversation_id: None,
                    sender_member_id: None,
                };
                match self
                    .send_bot_group_chat_turn(
                        &detail.group.id,
                        extra_session_id.as_deref(),
                        &bot_id,
                        &prompt,
                        Some(trimmed.to_string()),
                        images.clone(),
                        file_refs.clone(),
                        origin,
                        "group_v2_chat",
                    )
                    .await
                {
                    Ok(dispatched) => {
                        let sent = dispatched.result;
                        let conv_uuid = Uuid::parse_str(&sent.conversation_id).map_err(|err| {
                            BotError::Internal(anyhow::anyhow!(
                                "invalid group conversation_id `{}`: {err}",
                                sent.conversation_id
                            ))
                        })?;
                        let mut ignore_turn_ids = dispatched.prior_active_turn_ids;
                        if let Some(ref prev_slot) = prior_round_slot
                            && prev_slot.conversation_id == conv_uuid
                        {
                            if let Some(prev_tid) = prev_slot.turn_id
                                && !ignore_turn_ids.contains(&prev_tid)
                            {
                                ignore_turn_ids.push(prev_tid);
                            }
                            for prev_ignored in &prev_slot.ignore_turn_ids {
                                if !ignore_turn_ids.contains(prev_ignored) {
                                    ignore_turn_ids.push(*prev_ignored);
                                }
                            }
                        }
                        if let Some(exact_tid) = dispatched.exact_turn_id {
                            ignore_turn_ids.retain(|tid| *tid != exact_tid);
                        }
                        dispatched_turns.push(GroupChatDispatchedTurn {
                            bot_id: sent.bot_id.clone(),
                            conversation_id: sent.conversation_id,
                            turn_id: sent.turn_id,
                        });
                        active_slot = Some(ActiveGroupTurnSlot {
                            conversation_id: conv_uuid,
                            turn_id: dispatched.exact_turn_id,
                            queued_input_id: dispatched.queued_input_id,
                            ignore_turn_ids,
                            seat: scheduled.seat,
                            bot_id,
                            bot_name,
                            seat_index: scheduled.ordinal,
                            round_number: scheduled.round_number,
                        });
                        break;
                    }
                    Err(error) => {
                        tracing::warn!(
                            group_id = %detail.group.id,
                            bot_id = %bot_id,
                            %error,
                            "failed to dispatch initial sequential group chat turn; skipping seat"
                        );
                        last_dispatch_error = Some(error);
                        match scheduler.skip_turn(
                            &scheduled.seat,
                            Some("dispatch failed for initial seat".to_string()),
                        ) {
                            Ok(RoundAdvance::NextTurn { turn }) => {
                                candidate_turn = Some(turn);
                            }
                            Ok(RoundAdvance::NextRoundStarted { active_turn, .. }) => {
                                candidate_turn = Some(active_turn);
                            }
                            Ok(RoundAdvance::EscalatedToSupervisor { turn, .. }) => {
                                candidate_turn = Some(turn);
                            }
                            Ok(
                                RoundAdvance::RoundCompleted { .. } | RoundAdvance::Halted { .. },
                            )
                            | Err(_) => break,
                        }
                    }
                }
            }

            if dispatched_turns.is_empty()
                && let Some(err) = last_dispatch_error
            {
                return Err(err);
            }

            let persisted = GroupChatMessageV2Db::insert(
                &self.pool,
                NewGroupChatMessageV2Row {
                    id: message_id.clone(),
                    group_id: detail.group.id.clone(),
                    session_id: Some(active_session.id.clone()),
                    sender_name: Some(sender_label.clone()),
                    content: trimmed.to_string(),
                    routed_bot_ids: routed_bot_ids.clone(),
                    dispatched_turns: dispatched_turns.clone(),
                },
            )
            .await
            .map_err(BotError::from)?;

            if !active_session.is_primary
                && active_session
                    .name
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
            {
                if let Some(auto_title) =
                    format_single_line_preview(trimmed, SESSION_AUTO_TITLE_MAX_CHARS)
                {
                    let _ = GroupChatSessionV2Db::update_name(
                        &self.pool,
                        &active_session.id,
                        Some(&auto_title),
                    )
                    .await;
                } else {
                    let _ = GroupChatSessionV2Db::touch_updated_at(&self.pool, &active_session.id)
                        .await;
                }
            } else {
                let _ =
                    GroupChatSessionV2Db::touch_updated_at(&self.pool, &active_session.id).await;
            }

            if active_slot.is_some() && scheduler.state() == RoundState::Active {
                active_rounds.insert(
                    detail.group.id.clone(),
                    ActiveGroupRoundState {
                        group_id: detail.group.id.clone(),
                        session_id: extra_session_id,
                        group_name: detail.group.name.clone(),
                        governance_mode: detail.group.governance_mode,
                        message_id: persisted.id.clone(),
                        sender_label,
                        original_message: trimmed.to_string(),
                        charter_excerpt,
                        images,
                        file_refs,
                        scheduler,
                        active_slot,
                        routed_bot_ids: routed_bot_ids.clone(),
                        dispatched_turns: dispatched_turns.clone(),
                        prior_replies: Vec::new(),
                    },
                );
            } else {
                active_rounds.remove(&detail.group.id);
            }

            persisted
        };

        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });

        Ok(GroupChatSendResult {
            group_id: detail.group.id,
            message_id: Some(persisted.id),
            created_at: Some(persisted.created_at),
            routed_bot_ids,
            dispatched_turns,
        })
    }

    /// Advances an active sequential `GroupRoundScheduler` cycle when a tracked group Bot
    /// turn finishes (completed, `[PASS]` skipped, failed, or bot-to-bot `@mention` handoff).
    pub(crate) async fn handle_group_round_after_turn_event(&self, event: &AfterTurnEvent) {
        let reconciled_groups = bot_reply_router::reconcile_pending_group_wake_turns(
            &self.pool,
            &self.pending_group_wake_turns,
            event.conversation_id,
            event.turn_id,
        )
        .await;
        for gid in reconciled_groups {
            self.emit_event(BotHostEvent::GroupSpaceChanged { group_id: gid });
        }

        let matched = {
            let rounds = self.active_group_rounds.read().await;
            rounds.iter().find_map(|(group_id, state)| {
                let slot = state.active_slot.as_ref()?;
                if slot.conversation_id == event.conversation_id
                    && slot.allows_turn_id(event.turn_id)
                {
                    Some((group_id.clone(), slot.clone()))
                } else {
                    None
                }
            })
        };
        let Some((group_id, candidate_slot)) = matched else {
            return;
        };

        if candidate_slot.turn_id.is_none()
            && !queued_slot_matches_after_turn_event(&self.pool, &candidate_slot, event.turn_id)
                .await
        {
            return;
        }

        let normalized_status = event.status.trim().to_ascii_lowercase();
        let succeeded = match normalized_status.as_str() {
            "completed" | "done" => true,
            "failed" | "error" | "cancelled" | "canceled" => false,
            _ => return,
        };

        let reply_text = if succeeded {
            extract_assistant_reply_for_turn(&self.pool, event.conversation_id, event.turn_id).await
        } else {
            None
        };

        let mut rounds = self.active_group_rounds.write().await;
        let Some(state) = rounds.get_mut(&group_id) else {
            return;
        };
        let Some(completed_slot) = state.active_slot.clone() else {
            rounds.remove(&group_id);
            return;
        };
        // Re-verify in case a newer user message superseded this round while reading SQLite.
        if completed_slot.conversation_id != event.conversation_id
            || completed_slot.turn_id != candidate_slot.turn_id
            || completed_slot.queued_input_id != candidate_slot.queued_input_id
            || !completed_slot.allows_turn_id(event.turn_id)
        {
            return;
        }

        let mut turns_changed = false;
        if let Some(queued_id) = completed_slot.queued_input_id {
            let queued_id_str = queued_id.to_string();
            let resolved_turn_id = event.turn_id.to_string();
            if queued_id_str != resolved_turn_id {
                for dispatched in &mut state.dispatched_turns {
                    if dispatched.bot_id == completed_slot.bot_id
                        && dispatched.conversation_id == completed_slot.conversation_id.to_string()
                        && dispatched.turn_id == queued_id_str
                    {
                        dispatched.turn_id = resolved_turn_id.clone();
                        turns_changed = true;
                    }
                }
            }
        }

        let prev_cursor = state.scheduler.round_robin_cursor();
        let advance_result = if succeeded {
            if let Some(ref reply) = reply_text {
                let trimmed_reply = reply.trim();
                if !trimmed_reply.is_empty()
                    && !bots::group::is_skip_turn_declaration(trimmed_reply)
                {
                    state.prior_replies.push(GroupRoundReplyEntry {
                        bot_name: completed_slot.bot_name.clone(),
                        round_number: completed_slot.round_number,
                        reply_text: trimmed_reply.to_string(),
                    });
                }
                state.scheduler.complete_turn(&completed_slot.seat, reply)
            } else {
                state.scheduler.skip_turn(
                    &completed_slot.seat,
                    Some("empty assistant reply".to_string()),
                )
            }
        } else {
            let reason = event
                .error_message
                .clone()
                .or_else(|| event.stop_reason.clone())
                .unwrap_or_else(|| format!("group turn ended with status `{}`", event.status));
            state.scheduler.skip_turn(&completed_slot.seat, Some(reason))
        };

        let new_cursor = state.scheduler.round_robin_cursor();
        if new_cursor != prev_cursor {
            self.persist_group_round_robin_cursor(&group_id, new_cursor)
                .await;
        }

        let mut next_advance = match advance_result {
            Ok(advance) => advance,
            Err(error) => {
                tracing::warn!(
                    group_id = %group_id,
                    bot_id = %completed_slot.bot_id,
                    %error,
                    "failed to advance GroupRoundScheduler; cleaning up active round"
                );
                let persisted_on_err = if turns_changed {
                    Some((
                        state.message_id.clone(),
                        state.routed_bot_ids.clone(),
                        state.dispatched_turns.clone(),
                    ))
                } else {
                    None
                };
                rounds.remove(&group_id);
                drop(rounds);
                if let Some((message_id, routed_bot_ids, dispatched_turns)) = persisted_on_err {
                    let _ = update_group_chat_message_turns(
                        &self.pool,
                        &message_id,
                        &routed_bot_ids,
                        &dispatched_turns,
                    )
                    .await;
                }
                self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
                return;
            }
        };

        let mut should_remove = false;

        if matches!(
            self.groups.get_group(&group_id).await,
            Ok(ref detail) if detail.group.status != BotStatus::Active
        ) {
            should_remove = true;
        }

        while !should_remove {
            let (next_turn, escalation_reason, is_handoff): (
                ScheduledTurn,
                Option<String>,
                bool,
            ) = match next_advance {
                RoundAdvance::NextTurn { turn } => (turn, None, false),
                RoundAdvance::NextRoundStarted {
                    active_turn, queue, ..
                } => {
                    for slot in &queue {
                        let bid = slot.seat.bot_id().to_string();
                        if !state.routed_bot_ids.contains(&bid) {
                            state.routed_bot_ids.push(bid);
                        }
                    }
                    (active_turn, None, true)
                }
                RoundAdvance::EscalatedToSupervisor { turn, reason, .. } => {
                    let bid = turn.seat.bot_id().to_string();
                    if !state.routed_bot_ids.contains(&bid) {
                        state.routed_bot_ids.push(bid);
                    }
                    (turn, Some(reason), true)
                }
                RoundAdvance::RoundCompleted { .. } | RoundAdvance::Halted { .. } => {
                    should_remove = true;
                    break;
                }
            };

            let bot_id = next_turn.seat.bot_id().to_string();
            let bot_name = state
                .scheduler
                .member_by_seat(&next_turn.seat)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| bot_id.clone());
            let prompt = format_group_turn_prompt(
                &state.group_name,
                &state.group_id,
                state.governance_mode,
                next_turn.round_number,
                &state.sender_label,
                state.charter_excerpt.as_deref(),
                &state.original_message,
                &state.prior_replies,
                escalation_reason.as_deref(),
            );
            let origin = if is_handoff {
                CollaborationSpaceOrigin {
                    space_id: state.group_id.clone(),
                    thread_kind: "group".to_string(),
                    sender_kind: "member".to_string(),
                    sender_nickname: completed_slot.bot_name.clone(),
                    sender_conversation_id: Some(completed_slot.conversation_id.to_string()),
                    sender_member_id: Some(completed_slot.bot_id.clone()),
                }
            } else {
                CollaborationSpaceOrigin {
                    space_id: state.group_id.clone(),
                    thread_kind: "group".to_string(),
                    sender_kind: "user".to_string(),
                    sender_nickname: state.sender_label.clone(),
                    sender_conversation_id: None,
                    sender_member_id: None,
                }
            };
            let (turn_images, turn_file_refs) = if is_handoff {
                (Vec::new(), Vec::new())
            } else {
                (state.images.clone(), state.file_refs.clone())
            };

            match self
                .send_bot_group_chat_turn(
                    &state.group_id,
                    state.session_id.as_deref(),
                    &bot_id,
                    &prompt,
                    Some(state.original_message.clone()),
                    turn_images,
                    turn_file_refs,
                    origin,
                    if is_handoff {
                        "group_v2_handoff"
                    } else {
                        "group_v2_chat"
                    },
                )
                .await
            {
                Ok(dispatched) => {
                    let sent = dispatched.result;
                    if let Ok(conv_uuid) = Uuid::parse_str(&sent.conversation_id) {
                        let mut ignore_turn_ids = dispatched.prior_active_turn_ids;
                        if completed_slot.conversation_id == conv_uuid
                            && !ignore_turn_ids.contains(&event.turn_id)
                        {
                            ignore_turn_ids.push(event.turn_id);
                        }
                        if let Some(exact_tid) = dispatched.exact_turn_id {
                            ignore_turn_ids.retain(|tid| *tid != exact_tid);
                        }
                        if !state.routed_bot_ids.contains(&bot_id) {
                            state.routed_bot_ids.push(bot_id.clone());
                        }
                        state.dispatched_turns.push(GroupChatDispatchedTurn {
                            bot_id: sent.bot_id,
                            conversation_id: sent.conversation_id,
                            turn_id: sent.turn_id,
                        });
                        state.active_slot = Some(ActiveGroupTurnSlot {
                            conversation_id: conv_uuid,
                            turn_id: dispatched.exact_turn_id,
                            queued_input_id: dispatched.queued_input_id,
                            ignore_turn_ids,
                            seat: next_turn.seat,
                            bot_id,
                            bot_name,
                            seat_index: next_turn.ordinal,
                            round_number: next_turn.round_number,
                        });
                        turns_changed = true;
                        break;
                    } else {
                        should_remove = true;
                        break;
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        group_id = %state.group_id,
                        bot_id = %bot_id,
                        %error,
                        "failed to dispatch sequential follow-up group turn; skipping seat"
                    );
                    match state.scheduler.skip_turn(
                        &next_turn.seat,
                        Some(format!("dispatch failed: {error}")),
                    ) {
                        Ok(advance) => {
                            next_advance = advance;
                        }
                        Err(_) => {
                            should_remove = true;
                            break;
                        }
                    }
                }
            }
        }

        let persisted_update = if turns_changed {
            Some((
                state.message_id.clone(),
                state.routed_bot_ids.clone(),
                state.dispatched_turns.clone(),
            ))
        } else {
            None
        };

        if should_remove {
            rounds.remove(&group_id);
        }
        drop(rounds);

        if let Some((message_id, routed_bot_ids, dispatched_turns)) = persisted_update
            && let Err(error) = update_group_chat_message_turns(
                &self.pool,
                &message_id,
                &routed_bot_ids,
                &dispatched_turns,
            )
            .await
        {
            tracing::warn!(
                group_id = %group_id,
                message_id = %message_id,
                %error,
                "failed to persist updated dispatched_turns for sequential group round"
            );
        }

        self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
    }

    /// Removes a Bot from all GroupSpaces it belongs to, clearing active group rounds,
    /// syncing each group's `group.json`, promoting a replacement leader when needed, and
    /// broadcasting `GroupSpaceChanged` so no stale memberships remain after Bot deletion.
    pub async fn remove_bot_from_all_groups(&self, bot_id: &str) -> BotResult<usize> {
        let rows = sqlx::query(
            "SELECT DISTINCT group_id FROM group_memberships_v2 WHERE bot_id = ?",
        )
        .bind(bot_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let mut removed = 0usize;
        for row in rows {
            if let Ok(group_id) = row.try_get::<String, _>("group_id") {
                self.clear_active_group_round(&group_id).await;
                match self.groups.remove_membership(&group_id, bot_id).await {
                    Ok(true) => removed += 1,
                    Ok(false) => {}
                    Err(error) => {
                        tracing::warn!(
                            group_id = %group_id,
                            bot_id = %bot_id,
                            %error,
                            "failed to remove deleted bot via GroupService; falling back to direct DB deletion"
                        );
                        match db::models::bot_v2::GroupMembershipV2Db::delete(
                            &self.pool,
                            &group_id,
                            bot_id,
                        )
                        .await
                        {
                            Ok(true) => {
                                removed += 1;
                                self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
                            }
                            Ok(false) => {}
                            Err(db_err) => {
                                tracing::warn!(
                                    group_id = %group_id,
                                    bot_id = %bot_id,
                                    error = %db_err,
                                    "fallback DB deletion of group_memberships_v2 row also failed"
                                );
                            }
                        }
                    }
                }
            }
        }
        Ok(removed)
    }

    /// Wakes the Bot Coordinator in its originating room (`GroupChat` when `item.group_id` is set,
    /// otherwise 1v1 DM) after the user resolves a `NeedsYou` gate on a `BotItem`.
    pub async fn on_needs_you_resolved(
        &self,
        item: &api_types::bot_v2::BotItemRecord,
        decision: &str,
        note: Option<&str>,
    ) {
        bot_reply_router::route_needs_you_resolved(self, item, decision, note).await;
    }

    /// Deletes all polymorphic `bot_connector_bindings` owned by a Bot or GroupSpace.
    pub async fn cleanup_owner_connector_bindings(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> BotResult<usize> {
        let bindings = BotConnectorBindingDb::list_by_owner(&self.pool, owner_kind, owner_id)
            .await
            .map_err(BotError::from)?;
        let mut deleted = 0usize;
        for binding in bindings {
            if BotConnectorBindingDb::delete_by_owner_and_binding_id(
                &self.pool,
                owner_kind,
                owner_id,
                &binding.binding_id,
            )
            .await
            .map_err(BotError::from)?
            {
                self.evict_connector_binding_stdio(&binding.binding_id)
                    .await;
                deleted += 1;
            }
        }
        if deleted > 0 {
            self.emit_event(BotHostEvent::BotConnectorBindingsChanged {
                owner_kind,
                owner_id: owner_id.to_string(),
            });
        }
        Ok(deleted)
    }

    /// Cascade-deletes all Pulse rules targeting a deleted Bot (both built-in automations
    /// and user-created rules referencing `bot_id`), returning deleted rule IDs so the caller
    /// can disarm any active Pulse SLAs.
    pub async fn cleanup_bot_pulse_rules(&self, bot_id: &str) -> BotResult<Vec<String>> {
        db::models::pulse::ensure_pulse_schema(&self.pool)
            .await
            .map_err(|err| BotError::Internal(err.into()))?;
        let store = db::models::pulse::SqlitePulseStore::new(self.pool.clone());
        let rules = store
            .list_rules(None)
            .await
            .map_err(|err| BotError::Internal(err.into()))?;
        let mut deleted_ids = Vec::new();
        for rule in rules {
            if pulse_rule_targets_bot(&rule, bot_id)
                && store
                    .delete_rule(&rule.id)
                    .await
                    .map_err(|err| BotError::Internal(err.into()))?
            {
                deleted_ids.push(rule.id);
            }
        }
        Ok(deleted_ids)
    }

    /// Cascade-deletes all Pulse rules targeting a deleted Group (`PulseTargetSpec::Group`
    /// with `space_id == group_id`), returning deleted rule IDs so the caller can disarm SLAs.
    pub async fn cleanup_group_pulse_rules(&self, group_id: &str) -> BotResult<Vec<String>> {
        db::models::pulse::ensure_pulse_schema(&self.pool)
            .await
            .map_err(|err| BotError::Internal(err.into()))?;
        let store = db::models::pulse::SqlitePulseStore::new(self.pool.clone());
        let rules = store
            .list_rules(None)
            .await
            .map_err(|err| BotError::Internal(err.into()))?;
        let mut deleted_ids = Vec::new();
        for rule in rules {
            if pulse_rule_targets_group(&rule, group_id)
                && store
                    .delete_rule(&rule.id)
                    .await
                    .map_err(|err| BotError::Internal(err.into()))?
            {
                deleted_ids.push(rule.id);
            }
        }
        Ok(deleted_ids)
    }

    /// Persists an inline [`BotConnectorOfferRecord`] for `offer.bot_id` in `bot_v2_migration_state`
    /// under key `connector_offers:{bot_id}` so it survives reloads and can be listed via
    /// `bot_v2.connector_offers_list` and accepted/dismissed via `bot_v2.connector_offer_decide`.
    pub async fn persist_connector_offer(
        &self,
        mut offer: BotConnectorOfferRecord,
    ) -> BotResult<BotConnectorOfferRecord> {
        let _ = self.homes.get_bot(&offer.bot_id).await?;
        let candidate_provider = offer
            .provider
            .as_deref()
            .or(offer.suggested_binding_id.as_deref())
            .unwrap_or(&offer.name);
        let mut guided_provider: Option<BuiltinConnectorProvider> = None;
        if offer.connector_kind == ConnectorBindingKind::McpServer
            && let Some(builtin) = BuiltinConnectorProvider::parse(candidate_provider)
            && !offer
                .suggested_config
                .as_ref()
                .is_some_and(mcp_config_has_transport)
            && let Ok(redirect_uri) = self.connector_oauth.ensure_redirect_uri().await
        {
            guided_provider = Some(builtin);
            let mut map = match offer.suggested_config.take() {
                Some(Value::Object(existing)) => existing,
                _ => serde_json::Map::new(),
            };
            map.insert("guidedWizard".to_string(), Value::Bool(true));
            map.insert(
                "provider".to_string(),
                Value::String(builtin.as_str().to_string()),
            );
            map.insert("redirectUri".to_string(), Value::String(redirect_uri));
            offer.suggested_config = Some(Value::Object(map));
            if offer.provider.is_none() {
                offer.provider = Some(builtin.as_str().to_string());
            }
        }
        let incoming_group_id = offer
            .origin
            .as_ref()
            .and_then(|o| o.effective_group_id())
            .map(ToOwned::to_owned);
        let mut offers = self.list_connector_offers(&offer.bot_id).await?;
        offers.retain(|existing| {
            if existing.offer_id == offer.offer_id {
                return false;
            }
            if let Some(target_provider) = guided_provider {
                let same_provider = existing
                    .provider
                    .as_deref()
                    .and_then(BuiltinConnectorProvider::parse)
                    == Some(target_provider);
                let is_guided = existing
                    .suggested_config
                    .as_ref()
                    .and_then(|c| c.get("guidedWizard"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let same_room = existing
                    .origin
                    .as_ref()
                    .and_then(|o| o.effective_group_id())
                    == incoming_group_id.as_deref();
                if same_provider && is_guided && same_room {
                    return false;
                }
            }
            true
        });
        offers.push(offer.clone());
        self.save_connector_offers(&offer.bot_id, &offers).await?;
        Ok(offer)
    }

    /// Removes a pending connector offer after OAuth / direct token completion and returns the
    /// removed record (if any) so callers can route completion wakes back to `offer.origin`.
    pub async fn remove_connector_offer(
        &self,
        bot_id: &str,
        offer_id: &str,
    ) -> BotResult<Option<BotConnectorOfferRecord>> {
        let trimmed_offer_id = offer_id.trim();
        if trimmed_offer_id.is_empty() {
            return Ok(None);
        }
        let mut offers = self.list_connector_offers(bot_id).await?;
        let removed = offers
            .iter()
            .find(|existing| existing.offer_id == trimmed_offer_id)
            .cloned();
        let removed_group_id = removed
            .as_ref()
            .and_then(|existing| existing.origin.as_ref())
            .and_then(|o| o.effective_group_id())
            .map(ToOwned::to_owned);
        let before = offers.len();
        offers.retain(|existing| existing.offer_id != trimmed_offer_id);
        if offers.len() != before {
            self.save_connector_offers(bot_id, &offers).await?;
            self.emit_event(BotHostEvent::BotChanged {
                bot_id: bot_id.to_string(),
            });
            if let Some(group_id) = removed_group_id {
                self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
            }
        }
        Ok(removed)
    }

    /// Probes local Host readiness for an Orca-aligned zero-secret connector flow
    /// (`github`, `linear`, `slack`).
    pub async fn connector_provider_probe(
        &self,
        bot_id: &str,
        provider: &str,
    ) -> BotResult<ConnectorProviderProbeResponse> {
        let _ = self.homes.get_bot(bot_id).await?;
        crate::connector_quick_connect::probe_provider(
            &self.connector_oauth,
            &self.vault,
            bot_id,
            provider,
        )
        .await
    }

    /// Executes an Orca-aligned zero-secret quick-connect action for `github`, `linear`, or `slack`.
    pub async fn connector_quick_connect(
        &self,
        request: ConnectorQuickConnectRequest,
    ) -> BotResult<ConnectorQuickConnectResponse> {
        let bot = self.homes.get_bot(&request.bot_id).await?;
        let response = crate::connector_quick_connect::quick_connect(
            &self.connector_oauth,
            &self.vault,
            &bot.name,
            request,
        )
        .await?;
        if let Some(binding) = &response.binding {
            self.evict_connector_binding_stdio(&binding.binding_id).await;
            self.emit_event(BotHostEvent::BotChanged {
                bot_id: bot.id.clone(),
            });
        }
        Ok(response)
    }

    /// Starts the Orca-style 3-step guided setup wizard for a built-in provider (`google`, `slack`,
    /// `linear`, `github`), pre-warming the local loopback OAuth callback server and persisting
    /// an inline chat offer card for `bot_id`.
    pub async fn start_guided_connector_setup(
        &self,
        bot_id: &str,
        provider_raw: &str,
        reason: Option<&str>,
        origin: Option<BotInteractionOrigin>,
    ) -> BotResult<ConnectorSetupStartResponse> {
        let _ = self.homes.get_bot(bot_id).await?;
        let provider = BuiltinConnectorProvider::parse(provider_raw).ok_or_else(|| {
            BotError::InvalidInput(format!(
                "unsupported guided connector provider `{provider_raw}` (supported: google, slack, linear, github)"
            ))
        })?;
        let redirect_uri = self.connector_oauth.ensure_redirect_uri().await?;
        let offer_id = Uuid::new_v4().to_string();
        let summary = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("Connect {} to this assistant", provider.display_name()));

        let resolved_origin =
            origin.unwrap_or_else(|| BotInteractionOrigin::bot_dm(bot_id.to_string(), None));
        let origin_group_id = resolved_origin
            .effective_group_id()
            .map(ToOwned::to_owned);

        let offer_record = BotConnectorOfferRecord {
            offer_id: offer_id.clone(),
            bot_id: bot_id.to_string(),
            connector_kind: ConnectorBindingKind::McpServer,
            name: provider.display_name().to_string(),
            summary: summary.clone(),
            suggested_config: Some(json!({
                "guidedWizard": true,
                "provider": provider.as_str(),
                "redirectUri": redirect_uri.clone(),
            })),
            created_at: Utc::now().to_rfc3339(),
            provider: Some(provider.as_str().to_string()),
            suggested_binding_id: Some(provider.as_str().to_string()),
            suggested_account_id: None,
            suggested_allowed_tools: vec!["*".to_string()],
            inheritable_by_workers: false,
            origin: Some(resolved_origin.clone()),
        };

        // Persist and replace any stale pending guided wizard offer for the same provider and room.
        let offer_record = self.persist_connector_offer(offer_record).await?;

        self.emit_event(BotHostEvent::BotConnectorOfferEmitted {
            offer: BotConnectorOffer {
                offer_id,
                bot_id: bot_id.to_string(),
                provider: provider.as_str().to_string(),
                connector_kind: ConnectorBindingKind::McpServer,
                suggested_binding_id: provider.as_str().to_string(),
                reason: summary,
                suggested_account_id: None,
                suggested_allowed_tools: vec!["*".to_string()],
                inheritable_by_workers: false,
                origin: Some(resolved_origin),
            },
            group_id: origin_group_id.clone(),
        });
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot_id.to_string(),
        });
        if let Some(group_id) = origin_group_id {
            self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
        }

        Ok(ConnectorSetupStartResponse {
            offer: offer_record,
            redirect_uri,
        })
    }

    /// Lists pending persisted connector offers scoped to a room (`group_id = None` returns 1v1 DM
    /// and legacy unscoped offers; `group_id = Some(gid)` returns only offers originating in `gid`).
    pub async fn list_connector_offers_for_scope(
        &self,
        bot_id: &str,
        group_id: Option<&str>,
    ) -> BotResult<Vec<BotConnectorOfferRecord>> {
        let target_group = group_id.map(str::trim).filter(|g| !g.is_empty());
        let offers = self.list_connector_offers(bot_id).await?;
        Ok(offers
            .into_iter()
            .filter(|offer| {
                let offer_group = offer.origin.as_ref().and_then(|o| o.effective_group_id());
                match target_group {
                    Some(gid) => offer_group == Some(gid),
                    None => offer_group.is_none(),
                }
            })
            .collect())
    }

    /// Lists all pending persisted connector offers for `bot_id`.
    pub async fn list_connector_offers(
        &self,
        bot_id: &str,
    ) -> BotResult<Vec<BotConnectorOfferRecord>> {
        let _ = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let key = format!("{CONNECTOR_OFFERS_KEY_PREFIX}{bot_id}");
        let Some(mapping) = get_migration_mapping(&self.pool, MigrationEntityKind::Run, &key)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        else {
            return Ok(Vec::new());
        };
        let offers = mapping
            .metadata_json
            .get("offers")
            .cloned()
            .and_then(|val| serde_json::from_value::<Vec<BotConnectorOfferRecord>>(val).ok())
            .unwrap_or_default();
        Ok(offers)
    }

    async fn save_connector_offers(
        &self,
        bot_id: &str,
        offers: &[BotConnectorOfferRecord],
    ) -> BotResult<()> {
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let key = format!("{CONNECTOR_OFFERS_KEY_PREFIX}{bot_id}");
        let metadata = json!({
            "kind": "bot_connector_offers",
            "offers": offers,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &key,
            bot_id,
            None,
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        Ok(())
    }

    async fn load_google_setup_run(&self, bot_id: &str) -> BotResult<Option<GoogleSetupRunRecord>> {
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let key = format!("{GOOGLE_SETUP_RUN_KEY_PREFIX}{bot_id}");
        let Some(mapping) = get_migration_mapping(&self.pool, MigrationEntityKind::Run, &key)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        else {
            return Ok(None);
        };
        let run = mapping
            .metadata_json
            .get("run")
            .cloned()
            .and_then(|val| serde_json::from_value::<GoogleSetupRunRecord>(val).ok());
        Ok(run)
    }

    async fn save_google_setup_run(&self, run: &GoogleSetupRunRecord) -> BotResult<()> {
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let key = format!("{GOOGLE_SETUP_RUN_KEY_PREFIX}{}", run.bot_id);
        let metadata = json!({
            "kind": "bot_google_setup_run",
            "run": run,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &key,
            &run.bot_id,
            None,
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        Ok(())
    }

    fn emit_google_setup_updated(&self, run: &GoogleSetupRunRecord) {
        let group_id = run
            .origin
            .as_ref()
            .and_then(|o| o.effective_group_id())
            .map(ToOwned::to_owned);
        self.emit_event(BotHostEvent::BotGoogleSetupUpdated {
            bot_id: run.bot_id.clone(),
            group_id: group_id.clone(),
            run_id: Some(run.id.clone()),
            revision: run.revision,
        });
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: run.bot_id.clone(),
        });
        if let Some(gid) = group_id {
            self.emit_event(BotHostEvent::GroupSpaceChanged { group_id: gid });
        }
    }

    fn spawn_google_setup_bot_wake(
        &self,
        origin: Option<&BotInteractionOrigin>,
        bot_id: &str,
        message: String,
    ) {
        bot_reply_router::enqueue_google_setup_wake(self, origin, bot_id, message);
    }

    async fn resolve_google_connection_info(
        &self,
        bot_id: &str,
    ) -> (Option<String>, Option<String>, Vec<String>, Option<String>) {
        let accounts = self
            .connectors
            .list_accounts(Some("google"))
            .await
            .unwrap_or_default();
        let host_connected_email = accounts
            .iter()
            .find(|acc| acc.status == api_types::bot_v2::ConnectorAccountStatus::Active)
            .map(|acc| acc.label.clone());

        let bindings = self
            .connectors
            .list_bindings(ConnectorOwnerKind::Bot, bot_id)
            .await
            .unwrap_or_default();
        let google_binding = bindings.into_iter().find(|b| {
            let cfg_provider = b
                .config_json
                .get("provider")
                .or_else(|| b.config_json.get("builtin_provider"))
                .and_then(Value::as_str);
            b.enabled
                && (b.binding_id.eq_ignore_ascii_case("google")
                    || cfg_provider.is_some_and(|p| p.eq_ignore_ascii_case("google")))
        });

        let Some(binding) = google_binding else {
            return (host_connected_email, None, Vec::new(), None);
        };
        let bot_account_id = binding.account_id.clone();
        let bot_connected_email = bot_account_id
            .as_deref()
            .and_then(|aid| accounts.iter().find(|acc| acc.id == aid))
            .map(|acc| acc.label.clone())
            .or_else(|| host_connected_email.clone());
        let bot_connected_services = binding
            .config_json
            .get("selectedServices")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        (
            host_connected_email,
            bot_connected_email,
            bot_connected_services,
            bot_account_id,
        )
    }

    async fn build_google_setup_snapshot(
        &self,
        bot_id: &str,
        mut run: Option<GoogleSetupRunRecord>,
    ) -> BotResult<GoogleSetupSnapshot> {
        let host_client = load_host_google_client(&self.vault).await.unwrap_or(None);
        if let (Some(r), Some(client)) = (run.as_mut(), host_client.as_ref())
            && !r.has_client_key
            && r.state != GoogleSetupRunState::Cancelled
        {
            r.has_client_key = true;
            if r.client_id.is_none() {
                r.client_id = Some(client.client_id.clone());
            }
            if r.client_project_id.is_none() {
                r.client_project_id = client.project_id.clone();
            }
        }
        let (host_connected_email, bot_connected_email, bot_connected_services, _) =
            self.resolve_google_connection_info(bot_id).await;
        let redirect_uri = self
            .connector_oauth
            .ensure_redirect_uri()
            .await
            .unwrap_or_else(|_| {
                format!(
                    "http://127.0.0.1:{}/oauth/callback",
                    crate::connector_oauth::PREFERRED_OAUTH_LOOPBACK_PORT
                )
            });
        let blocker = run.as_ref().and_then(derive_blocker);
        Ok(GoogleSetupSnapshot {
            bot_id: bot_id.to_string(),
            run,
            blocker,
            has_host_client: host_client.is_some(),
            host_client_project_id: host_client.and_then(|c| c.project_id),
            host_connected_email,
            bot_connected_email,
            bot_connected_services,
            redirect_uri,
        })
    }

    fn google_setup_next_urls(run: Option<&GoogleSetupRunRecord>) -> Value {
        let project_id = run.and_then(|r| r.project_id.as_deref());
        let services: Vec<String> = run
            .map(|r| r.services.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| vec!["gmail".to_string()]);
        json!({
            "account": console_url_for_step(GoogleSetupStep::Account, project_id, &services),
            "project": console_url_for_step(GoogleSetupStep::Project, project_id, &services),
            "apis": console_url_for_step(GoogleSetupStep::Apis, project_id, &services),
            "branding": console_url_for_step(GoogleSetupStep::Branding, project_id, &services),
            "links": console_url_for_step(GoogleSetupStep::Links, project_id, &services),
            "publish": console_url_for_step(GoogleSetupStep::Publish, project_id, &services),
            "client": console_url_for_step(GoogleSetupStep::Client, project_id, &services),
            "connect": console_url_for_step(GoogleSetupStep::Connect, project_id, &services),
        })
    }

    /// Returns the current Google setup snapshot for `bot_id`.
    pub async fn google_setup_get(&self, bot_id: &str) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(bot_id).await?;
        let run = self.load_google_setup_run(bot_id).await?;
        self.build_google_setup_snapshot(bot_id, run).await
    }

    /// Returns the Google setup snapshot filtered to the requested room scope (`group_id = None`
    /// hides group-originated runs from the Bot's 1v1 DM timeline).
    pub async fn google_setup_get_for_scope(
        &self,
        bot_id: &str,
        group_id: Option<&str>,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(bot_id).await?;
        let target_group = group_id.map(str::trim).filter(|g| !g.is_empty());
        let run = self.load_google_setup_run(bot_id).await?.filter(|r| {
            let run_group = r.origin.as_ref().and_then(|o| o.effective_group_id());
            match target_group {
                Some(gid) => run_group == Some(gid),
                None => run_group.is_none(),
            }
        });
        self.build_google_setup_snapshot(bot_id, run).await
    }

    /// Starts (or resumes) the Orca-aligned Google setup run for `bot_id`.
    pub async fn google_setup_start(
        &self,
        request: GoogleSetupStartRequest,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let new_app = request.new_app.unwrap_or(false);
        let existing_client = load_host_google_client(&self.vault).await.unwrap_or(None);

        // Inherit room origin from request, or from the linked connector offer if present.
        let mut resolved_origin = request.origin.clone();
        if resolved_origin.is_none()
            && let Some(ref oid) = request.offer_id
            && let Ok(offers) = self.list_connector_offers(&request.bot_id).await
        {
            resolved_origin = offers
                .into_iter()
                .find(|o| o.offer_id == *oid)
                .and_then(|o| o.origin);
        }

        if !new_app
            && request.services.is_none()
            && let Some(mut existing) = self.load_google_setup_run(&request.bot_id).await?
            && existing.state == GoogleSetupRunState::Running
        {
            let mut changed = false;
            let mut previous_group_id: Option<String> = None;
            if request.offer_id.is_some() && existing.offer_id.is_none() {
                existing.offer_id = request.offer_id.clone();
                changed = true;
            }
            if resolved_origin.is_some() && existing.origin != resolved_origin {
                previous_group_id = existing
                    .origin
                    .as_ref()
                    .and_then(|o| o.effective_group_id())
                    .map(ToOwned::to_owned);
                existing.origin = resolved_origin.clone();
                changed = true;
            }
            if changed {
                let now = Utc::now().to_rfc3339();
                bump_revision(&mut existing, &now);
                self.save_google_setup_run(&existing).await?;
                self.emit_google_setup_updated(&existing);
                if let Some(prev_gid) = previous_group_id
                    && existing.origin.as_ref().and_then(|o| o.effective_group_id())
                        != Some(prev_gid.as_str())
                {
                    self.emit_event(BotHostEvent::GroupSpaceChanged { group_id: prev_gid });
                }
            }
            return self
                .build_google_setup_snapshot(&request.bot_id, Some(existing))
                .await;
        }

        let mut run = new_google_setup_run(
            &request.bot_id,
            request.offer_id,
            existing_client.as_ref(),
            new_app,
            request.services.as_deref(),
        );
        run.origin = resolved_origin
            .or_else(|| Some(BotInteractionOrigin::bot_dm(request.bot_id.clone(), None)));
        self.save_google_setup_run(&run).await?;
        self.emit_google_setup_updated(&run);
        self.build_google_setup_snapshot(&request.bot_id, Some(run))
            .await
    }

    /// Applies an owner card answer (`path`, `services`, `account`, `step`, `progress`, `connect`).
    pub async fn google_setup_answer(
        &self,
        request: GoogleSetupAnswerRequest,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let mut run = match self.load_google_setup_run(&request.bot_id).await? {
            Some(existing) => existing,
            None => {
                let existing_client = load_host_google_client(&self.vault).await.unwrap_or(None);
                new_google_setup_run(
                    &request.bot_id,
                    None,
                    existing_client.as_ref(),
                    false,
                    None,
                )
            }
        };

        let mut outcome = apply_owner_answer(&mut run, &request.card, &request.values, request.step)
            .map_err(BotError::InvalidInput)?;

        if outcome.should_dismiss_offer
            && let Some(offer_id) = run.offer_id.clone()
        {
            let _ = self.remove_connector_offer(&request.bot_id, &offer_id).await;
        }

        if outcome.should_scan_downloads {
            let since = DateTime::parse_from_rfc3339(&run.created_at)
                .ok()
                .map(|dt| dt.with_timezone(&Utc));
            let scanned = user_downloads_dir().and_then(|dir| {
                find_downloaded_google_client_key(&dir, since, run.project_id.as_deref())
            });
            if let Some((_path, key)) = scanned {
                save_host_google_client(&self.vault, &key).await?;
                let import_outcome = apply_imported_client_key(&mut run, &key, false);
                outcome.bot_wake_message = import_outcome.bot_wake_message;
            } else {
                let now = Utc::now().to_rfc3339();
                run.key_missed = true;
                if let Some(client) = step_entry_mut(&mut run, GoogleSetupStep::Client) {
                    client.status = GoogleSetupStepStatus::NeedsUser;
                    client.note = Some(
                        "No client_secret_*.json found in Downloads yet. Click \"Import key file\" to pick it manually."
                            .to_string(),
                    );
                }
                emit_card(&mut run, GoogleSetupCardKind::Step, Some(GoogleSetupStep::Client), &now);
                bump_revision(&mut run, &now);
            }
        }

        self.save_google_setup_run(&run).await?;
        self.emit_google_setup_updated(&run);

        if outcome.should_check_readiness {
            return self.google_setup_check_readiness(&request.bot_id).await;
        }

        if let Some(wake) = outcome.bot_wake_message {
            self.spawn_google_setup_bot_wake(run.origin.as_ref(), &request.bot_id, wake);
        }

        self.build_google_setup_snapshot(&request.bot_id, Some(run))
            .await
    }

    /// Stops an active Google setup run cleanly and notifies the Bot Coordinator to halt browser actions.
    pub async fn google_setup_stop(
        &self,
        request: GoogleSetupStopRequest,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let Some(mut run) = self.load_google_setup_run(&request.bot_id).await? else {
            return self.build_google_setup_snapshot(&request.bot_id, None).await;
        };
        if let Some(expected_id) = request.run_id.as_deref()
            && !expected_id.trim().is_empty()
            && run.id != expected_id.trim()
        {
            return self
                .build_google_setup_snapshot(&request.bot_id, Some(run))
                .await;
        }
        let now = Utc::now().to_rfc3339();
        run.state = GoogleSetupRunState::Cancelled;
        run.person_step = None;
        emit_card(&mut run, GoogleSetupCardKind::Progress, None, &now);
        bump_revision(&mut run, &now);
        self.save_google_setup_run(&run).await?;
        self.emit_google_setup_updated(&run);
        self.spawn_google_setup_bot_wake(
            run.origin.as_ref(),
            &request.bot_id,
            "[Google Setup] Owner clicked \"Stop setup\". Halt any Google Cloud browser actions immediately."
                .to_string(),
        );
        self.build_google_setup_snapshot(&request.bot_id, Some(run))
            .await
    }

    /// Imports a Google OAuth `client_secret_*.json` (from uploaded text or auto-scanned from `~/Downloads`),
    /// saves it strictly in Host Vault, updates the active setup run, and returns the updated snapshot.
    pub async fn google_setup_import_key(
        &self,
        request: GoogleSetupImportKeyRequest,
    ) -> BotResult<GoogleSetupImportKeyResponse> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let mut run = match self.load_google_setup_run(&request.bot_id).await? {
            Some(existing) => existing,
            None => new_google_setup_run(&request.bot_id, None, None, true, None),
        };

        let parsed_result: Result<(Option<String>, crate::google_setup_run::ParsedGoogleClientKey), String> =
            if let Some(raw_json) = request
                .json_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                parse_google_client_json(raw_json).map(|key| (None, key))
            } else if request.scan_downloads.unwrap_or(true) {
                let since = DateTime::parse_from_rfc3339(&run.created_at)
                    .ok()
                    .map(|dt| dt.with_timezone(&Utc));
                match user_downloads_dir().and_then(|dir| {
                    find_downloaded_google_client_key(&dir, since, run.project_id.as_deref())
                }) {
                    Some((path, key)) => Ok((
                        path.file_name()
                            .and_then(|n| n.to_str())
                            .map(ToOwned::to_owned),
                        key,
                    )),
                    None => Err(
                        "No recent Google OAuth client_secret_*.json file found in Downloads."
                            .to_string(),
                    ),
                }
            } else {
                Err("Please select a Google OAuth client_secret_*.json file.".to_string())
            };

        match parsed_result {
            Ok((source_file, key)) => {
                save_host_google_client(&self.vault, &key).await?;
                let from_path_shortcut = !run.answers.contains_key("path")
                    || run
                        .answers
                        .get("path")
                        .and_then(|a| a.values.first())
                        .is_some_and(|v| v == "import");
                let outcome = apply_imported_client_key(&mut run, &key, from_path_shortcut);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                if let Some(wake) = outcome.bot_wake_message {
                    self.spawn_google_setup_bot_wake(run.origin.as_ref(), &request.bot_id, wake);
                }
                let snapshot = self
                    .build_google_setup_snapshot(&request.bot_id, Some(run))
                    .await?;
                Ok(GoogleSetupImportKeyResponse {
                    imported: true,
                    client_id: Some(key.client_id),
                    project_id: key.project_id,
                    source_file,
                    error: None,
                    snapshot,
                })
            }
            Err(err_msg) => {
                let now = Utc::now().to_rfc3339();
                run.key_missed = true;
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(&request.bot_id, Some(run))
                    .await?;
                Ok(GoogleSetupImportKeyResponse {
                    imported: false,
                    client_id: None,
                    project_id: None,
                    source_file: None,
                    error: Some(err_msg),
                    snapshot,
                })
            }
        }
    }

    /// Starts the local loopback Google OAuth 2.0 flow using the Host Vault Google client key
    /// and optional `login_hint` so the user clicks a single "Sign in with Google" button.
    pub async fn google_setup_start_oauth(
        &self,
        request: GoogleSetupStartOAuthRequest,
    ) -> BotResult<ConnectorOAuthStartResponse> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let client = load_host_google_client(&self.vault)
            .await?
            .ok_or_else(|| {
                BotError::InvalidInput(
                    "No Google OAuth client key is saved yet. Import or create a Desktop App OAuth key first."
                        .to_string(),
                )
            })?;

        let run = self.load_google_setup_run(&request.bot_id).await?;
        let selected_services = request
            .services
            .filter(|s| !s.is_empty())
            .or_else(|| {
                run.as_ref()
                    .map(|r| r.services.clone())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| vec!["gmail".to_string()]);
        let login_hint = request
            .login_hint
            .filter(|s| !s.trim().is_empty())
            .or_else(|| run.as_ref().and_then(|r| r.account.clone()));
        let offer_id = request
            .offer_id
            .or_else(|| run.as_ref().and_then(|r| r.offer_id.clone()));

        self.connector_oauth
            .start_oauth_with_hint(
                ConnectorOAuthStartRequest {
                    bot_id: request.bot_id,
                    provider: "google".to_string(),
                    client_id: client.client_id,
                    client_secret: Some(client.client_secret),
                    selected_services,
                    offer_id,
                    inheritable_by_workers: Some(false),
                    custom_redirect_uri: None,
                },
                login_hint.as_deref(),
            )
            .await
    }

    /// Probes live Google REST endpoints for every selected service (+ Contacts), updates
    /// the active `GoogleSetupRun` readiness & blocker state, and promotes to `Done` when ready.
    pub async fn google_setup_check_readiness(
        &self,
        bot_id: &str,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(bot_id).await?;
        let Some(mut run) = self.load_google_setup_run(bot_id).await? else {
            return self.build_google_setup_snapshot(bot_id, None).await;
        };

        let (_, bot_connected_email, _, bot_account_id) =
            self.resolve_google_connection_info(bot_id).await;
        let Some(account_id) = bot_account_id else {
            return self
                .build_google_setup_snapshot(bot_id, Some(run))
                .await;
        };

        let (readiness, key_gone_error) = match resolve_valid_provider_credentials(
            &self.pool,
            &self.vault,
            self.connector_oauth.http_client(),
            &account_id,
        )
        .await
        {
            Ok(creds) => {
                let probes = probe_google_services_readiness(
                    self.connector_oauth.http_client(),
                    &creds,
                    &run.services,
                    run.project_id.as_deref(),
                )
                .await;
                (probes, None)
            }
            Err(err) => {
                let lower = err.to_ascii_lowercase();
                if lower.contains("invalid_client")
                    || lower.contains("deleted_client")
                    || lower.contains("oauth client was not found")
                {
                    (Vec::new(), Some(err))
                } else {
                    let services = if run.services.is_empty() {
                        vec!["gmail".to_string()]
                    } else {
                        run.services.clone()
                    };
                    let probes = services
                        .into_iter()
                        .map(|service| api_types::bot_v2::GoogleServiceReadiness {
                            service,
                            state: api_types::bot_v2::GoogleServiceReadinessState::SignedOut,
                            detail: Some(err.clone()),
                            enable_url: None,
                        })
                        .collect();
                    (probes, None)
                }
            }
        };

        let signed_in_email = bot_connected_email.or_else(|| run.connected_email.clone());
        let outcome = apply_readiness_outcome(
            &mut run,
            signed_in_email,
            readiness,
            key_gone_error,
        );
        if outcome.should_dismiss_offer
            && let Some(offer_id) = run.offer_id.clone()
        {
            let _ = self.remove_connector_offer(bot_id, &offer_id).await;
        }
        self.save_google_setup_run(&run).await?;
        self.emit_google_setup_updated(&run);
        if let Some(wake) = outcome.bot_wake_message {
            self.spawn_google_setup_bot_wake(run.origin.as_ref(), bot_id, wake);
        }
        self.build_google_setup_snapshot(bot_id, Some(run)).await
    }

    /// Invoked automatically by `ConnectorOAuthManager` when a Google OAuth loopback callback settles.
    pub async fn on_google_oauth_completed(
        &self,
        bot_id: &str,
        result: Result<(String, Vec<String>), String>,
    ) {
        let Ok(Some(mut run)) = self.load_google_setup_run(bot_id).await else {
            self.emit_event(BotHostEvent::BotChanged {
                bot_id: bot_id.to_string(),
            });
            return;
        };

        match result {
            Ok((email, services)) => {
                let now = Utc::now().to_rfc3339();
                run.connected_email = Some(email);
                if run.services.is_empty() && !services.is_empty() {
                    run.services = normalize_google_services(&services);
                }
                run.last_error = None;
                bump_revision(&mut run, &now);
                let _ = self.save_google_setup_run(&run).await;
                let _ = self.google_setup_check_readiness(bot_id).await;
            }
            Err(err) => {
                let now = Utc::now().to_rfc3339();
                run.last_error = Some(err);
                if let Some(connect) = step_entry_mut(&mut run, GoogleSetupStep::Connect) {
                    connect.status = GoogleSetupStepStatus::NeedsUser;
                }
                emit_card(&mut run, GoogleSetupCardKind::Connect, None, &now);
                bump_revision(&mut run, &now);
                let _ = self.save_google_setup_run(&run).await;
                self.emit_google_setup_updated(&run);
            }
        }
    }

    /// Executes the Coordinator MCP tool `google_setup_control` (`show|start|step|need_user|set|done|fail`).
    pub async fn google_setup_bot_control(
        &self,
        bot_id: &str,
        origin: Option<BotInteractionOrigin>,
        args: &Value,
    ) -> BotResult<Value> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BotError::InvalidInput("`action` is required".to_string()))?;

        let caller_group_id = origin
            .as_ref()
            .and_then(|o| o.effective_group_id())
            .map(ToOwned::to_owned);
        let ensure_run_scope = |run: &GoogleSetupRunRecord| -> BotResult<()> {
            if origin.is_some() {
                let run_group = run.origin.as_ref().and_then(|o| o.effective_group_id());
                if run_group != caller_group_id.as_deref() {
                    return Err(BotError::InvalidInput(
                        "Active Google setup run belongs to a different room; call `google_setup_control(action='start')` in this room first."
                            .to_string(),
                    ));
                }
            }
            Ok(())
        };
        match action.as_str() {
            "show" => {
                let snapshot = self
                    .google_setup_get_for_scope(bot_id, caller_group_id.as_deref())
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "show",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "start" => {
                let new_app = args.get("newApp").and_then(Value::as_bool);
                let services = args.get("services").and_then(Value::as_array).map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect::<Vec<_>>()
                });
                let snapshot = self
                    .google_setup_start(GoogleSetupStartRequest {
                        bot_id: bot_id.to_string(),
                        offer_id: None,
                        new_app,
                        services,
                        origin,
                    })
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "start",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "step" => {
                let mut run = self.load_google_setup_run(bot_id).await?.ok_or_else(|| {
                    BotError::InvalidInput(
                        "No active Google setup run. Call `google_setup_control(action='start')` or wait for the owner to click Connect Google."
                            .to_string(),
                    )
                })?;
                ensure_run_scope(&run)?;
                let step_raw = args
                    .get("step")
                    .and_then(Value::as_str)
                    .ok_or_else(|| BotError::InvalidInput("`step` is required for action='step'".to_string()))?;
                let step = GoogleSetupStep::from_str(step_raw).map_err(BotError::InvalidInput)?;
                let status_raw = args
                    .get("status")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .ok_or_else(|| {
                        BotError::InvalidInput("`status` is required for action='step'".to_string())
                    })?;
                let note = args
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let by = match args
                    .get("by")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    Some("owner") => GoogleSetupActor::Owner,
                    _ => GoogleSetupActor::Bot,
                };
                let now = Utc::now().to_rfc3339();

                // Auto-import downloaded client_secret_*.json when marking `client` done.
                if step == GoogleSetupStep::Client && status_raw == "done" && !run.has_client_key {
                    let since = DateTime::parse_from_rfc3339(&run.created_at)
                        .ok()
                        .map(|dt| dt.with_timezone(&Utc));
                    let scanned = user_downloads_dir().and_then(|dir| {
                        find_downloaded_google_client_key(&dir, since, run.project_id.as_deref())
                    });
                    if let Some((path, key)) = scanned {
                        save_host_google_client(&self.vault, &key).await?;
                        let _ = apply_imported_client_key(&mut run, &key, false);
                        self.save_google_setup_run(&run).await?;
                        self.emit_google_setup_updated(&run);
                        let snapshot = self
                            .build_google_setup_snapshot(bot_id, Some(run))
                            .await?;
                        let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                        return Ok(json!({
                            "ok": true,
                            "action": "step",
                            "importedClientKey": true,
                            "sourceFile": path.file_name().and_then(|n| n.to_str()),
                            "snapshot": snapshot,
                            "nextUrls": next_urls,
                            "note": "Downloaded OAuth client JSON was automatically imported into Host Vault and the Step 3 Sign-in card is now displayed."
                        }));
                    } else {
                        run.key_missed = true;
                        if let Some(entry) = step_entry_mut(&mut run, GoogleSetupStep::Client) {
                            entry.status = GoogleSetupStepStatus::NeedsUser;
                            entry.note = Some(
                                "Could not find downloaded client_secret_*.json in Downloads. Please click \"Import key file\" on the card."
                                    .to_string(),
                            );
                        }
                        emit_card(&mut run, GoogleSetupCardKind::Step, Some(GoogleSetupStep::Client), &now);
                        bump_revision(&mut run, &now);
                        self.save_google_setup_run(&run).await?;
                        self.emit_google_setup_updated(&run);
                        let snapshot = self
                            .build_google_setup_snapshot(bot_id, Some(run))
                            .await?;
                        let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                        return Ok(json!({
                            "ok": false,
                            "action": "step",
                            "importedClientKey": false,
                            "snapshot": snapshot,
                            "nextUrls": next_urls,
                            "note": "No downloaded client_secret_*.json found in ~/Downloads yet. Do NOT read or snapshot the secret modal; ask the owner to download the JSON or click \"Import key file\" on the card."
                        }));
                    }
                }

                let new_status = match status_raw.as_str() {
                    "active" => GoogleSetupStepStatus::Active,
                    "done" => GoogleSetupStepStatus::Done,
                    "skipped" => GoogleSetupStepStatus::Skipped,
                    "failed" => GoogleSetupStepStatus::Failed,
                    other => {
                        return Err(BotError::InvalidInput(format!(
                            "invalid step status `{other}` (expected active|done|skipped|failed)"
                        )));
                    }
                };
                if let Some(entry) = step_entry_mut(&mut run, step) {
                    entry.status = new_status;
                    entry.note = note;
                    if matches!(new_status, GoogleSetupStepStatus::Done | GoogleSetupStepStatus::Skipped) {
                        entry.by = Some(by);
                        entry.at = Some(now.clone());
                    }
                }
                if run.person_step == Some(step)
                    && matches!(new_status, GoogleSetupStepStatus::Done | GoogleSetupStepStatus::Skipped)
                {
                    run.person_step = None;
                }
                if matches!(new_status, GoogleSetupStepStatus::Done | GoogleSetupStepStatus::Skipped)
                    && step != GoogleSetupStep::Connect
                {
                    advance_to_next_step(&mut run, &now);
                }
                emit_card(&mut run, GoogleSetupCardKind::Progress, None, &now);
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(bot_id, Some(run))
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "step",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "need_user" => {
                let mut run = self.load_google_setup_run(bot_id).await?.ok_or_else(|| {
                    BotError::InvalidInput("No active Google setup run.".to_string())
                })?;
                ensure_run_scope(&run)?;
                let step_raw = args
                    .get("step")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        BotError::InvalidInput("`step` is required for action='need_user'".to_string())
                    })?;
                let step = GoogleSetupStep::from_str(step_raw).map_err(BotError::InvalidInput)?;
                let note = args
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let now = Utc::now().to_rfc3339();
                run.person_step = Some(step);
                if let Some(entry) = step_entry_mut(&mut run, step) {
                    entry.status = GoogleSetupStepStatus::NeedsUser;
                    if note.is_some() {
                        entry.note = note;
                    }
                }
                emit_card(&mut run, GoogleSetupCardKind::Step, Some(step), &now);
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(bot_id, Some(run))
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "need_user",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "set" => {
                let mut run = self.load_google_setup_run(bot_id).await?.ok_or_else(|| {
                    BotError::InvalidInput("No active Google setup run.".to_string())
                })?;
                ensure_run_scope(&run)?;
                let now = Utc::now().to_rfc3339();
                if let Some(mode_raw) = args.get("mode").and_then(Value::as_str) {
                    run.mode = GoogleSetupMode::from_str(mode_raw).map_err(BotError::InvalidInput)?;
                }
                if let Some(account_raw) = args
                    .get("account")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    run.account = Some(account_raw.to_string());
                    if args.get("kind").is_none() {
                        let inferred = infer_account_kind(account_raw);
                        apply_account_kind(&mut run, inferred, &now);
                    }
                }
                if let Some(kind_raw) = args.get("kind").and_then(Value::as_str) {
                    let kind = match kind_raw.trim().to_ascii_lowercase().as_str() {
                        "personal" => GoogleAccountKind::Personal,
                        "work" => GoogleAccountKind::Work,
                        other => {
                            return Err(BotError::InvalidInput(format!(
                                "invalid account kind `{other}` (expected personal|work)"
                            )));
                        }
                    };
                    apply_account_kind(&mut run, kind, &now);
                }
                if let Some(accounts_arr) = args.get("accounts").and_then(Value::as_array) {
                    let parsed: Vec<GoogleSetupAccountOption> = accounts_arr
                        .iter()
                        .filter_map(|item| {
                            let email = item
                                .get("email")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())?
                                .to_string();
                            let kind = item
                                .get("kind")
                                .and_then(Value::as_str)
                                .and_then(|k| match k.trim().to_ascii_lowercase().as_str() {
                                    "personal" => Some(GoogleAccountKind::Personal),
                                    "work" => Some(GoogleAccountKind::Work),
                                    _ => None,
                                })
                                .or_else(|| Some(infer_account_kind(&email)));
                            Some(GoogleSetupAccountOption { email, kind })
                        })
                        .collect();
                    if !parsed.is_empty() {
                        run.accounts = parsed;
                        if run.accounts.len() >= 2 && run.account.is_none() {
                            emit_card(&mut run, GoogleSetupCardKind::Account, None, &now);
                        }
                    }
                }
                if let Some(services_arr) = args.get("services").and_then(Value::as_array) {
                    let raw_services: Vec<String> = services_arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect();
                    if !raw_services.is_empty() {
                        run.services = normalize_google_services(&raw_services);
                    }
                }
                if let Some(project_id) = args
                    .get("projectId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    run.project_id = Some(project_id.to_string());
                }
                if let Some(page_id) = args
                    .get("browserPageId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    run.browser_page_id = Some(page_id.to_string());
                }
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(bot_id, Some(run))
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "set",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "done" => {
                let snapshot = self.google_setup_check_readiness(bot_id).await?;
                let is_done = snapshot
                    .run
                    .as_ref()
                    .is_some_and(|r| r.state == GoogleSetupRunState::Done);
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": is_done,
                    "action": "done",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                    "note": if is_done {
                        "Google readiness check passed. The Connected card is now shown."
                    } else {
                        "Google is not ready yet; inspect `snapshot.blocker` and help the owner resolve it."
                    }
                }))
            }
            "fail" => {
                let mut run = self.load_google_setup_run(bot_id).await?.ok_or_else(|| {
                    BotError::InvalidInput("No active Google setup run.".to_string())
                })?;
                ensure_run_scope(&run)?;
                let reason = args
                    .get("reason")
                    .or_else(|| args.get("note"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Setup paused due to an error.")
                    .to_string();
                let now = Utc::now().to_rfc3339();
                run.state = GoogleSetupRunState::Failed;
                run.last_error = Some(reason.clone());
                run.person_step = None;
                if let Some(active) = current_active_step(&run)
                    && let Some(entry) = step_entry_mut(&mut run, active)
                {
                    entry.status = GoogleSetupStepStatus::Failed;
                    entry.note = Some(reason);
                }
                emit_card(&mut run, GoogleSetupCardKind::Progress, None, &now);
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(bot_id, Some(run))
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "fail",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            other => Err(BotError::InvalidInput(format!(
                "unsupported google_setup_control action `{other}` (expected show|start|step|need_user|set|done|fail)"
            ))),
        }
    }

    /// Accepts or dismisses a persisted [`BotConnectorOfferRecord`].
    ///
    /// - On `dismiss`: removes the offer from persisted storage without creating a binding.
    /// - On `accept`: merges optional `endpoint_url`, `account_id`, and `config_json` overrides
    ///   with `offer.suggested_config`, validates that `mcp_server` offers have a valid HTTP
    ///   endpoint or stdio `command` (never silently creating a broken MCP binding), upserts the
    ///   connector binding, and removes the decided offer from persisted storage.
    #[allow(clippy::too_many_arguments)]
    pub async fn decide_connector_offer(
        &self,
        bot_id: &str,
        offer_id: &str,
        decision: &str,
        binding_id_override: Option<&str>,
        connector_kind_override: Option<ConnectorBindingKind>,
        account_id_override: Option<String>,
        endpoint_url_override: Option<String>,
        config_json_override: Option<Value>,
        allowed_tools_override: Option<Vec<String>>,
        inheritable_override: Option<bool>,
    ) -> BotResult<BotConnectorOfferDecisionResult> {
        let trimmed_offer_id = offer_id.trim();
        if trimmed_offer_id.is_empty() {
            return Err(BotError::InvalidInput(
                "offer_id cannot be empty".to_string(),
            ));
        }

        let normalized_decision = match decision.trim().to_ascii_lowercase().as_str() {
            "accept" | "accepted" | "approve" => "accept",
            "dismiss" | "dismissed" | "reject" | "decline" => "dismiss",
            other => {
                return Err(BotError::InvalidInput(format!(
                    "invalid connector offer decision `{other}` (expected `accept` or `dismiss`)"
                )));
            }
        };

        let mut offers = self.list_connector_offers(bot_id).await?;
        let existing_idx = offers.iter().position(|o| o.offer_id == trimmed_offer_id);

        if normalized_decision == "dismiss" {
            if let Some(idx) = existing_idx {
                let removed = offers.remove(idx);
                self.save_connector_offers(bot_id, &offers).await?;
                self.emit_event(BotHostEvent::BotChanged {
                    bot_id: bot_id.to_string(),
                });
                if let Some(group_id) = removed
                    .origin
                    .as_ref()
                    .and_then(|o| o.effective_group_id())
                    .map(ToOwned::to_owned)
                {
                    self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
                }
            }
            return Ok(BotConnectorOfferDecisionResult {
                offer_id: trimmed_offer_id.to_string(),
                bot_id: bot_id.to_string(),
                decision: "dismiss".to_string(),
                binding: None,
                needs_configuration: false,
            });
        }

        let stored_offer = existing_idx.map(|idx| offers[idx].clone());
        if stored_offer.is_none()
            && (binding_id_override.is_none() || connector_kind_override.is_none())
        {
            return Err(BotError::NotFound(format!(
                "connector offer `{trimmed_offer_id}` for bot `{bot_id}`"
            )));
        }

        let connector_kind = connector_kind_override
            .or_else(|| stored_offer.as_ref().map(|o| o.connector_kind))
            .unwrap_or(ConnectorBindingKind::McpServer);

        let binding_id = binding_id_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                stored_offer
                    .as_ref()
                    .and_then(|o| o.suggested_binding_id.clone())
            })
            .or_else(|| stored_offer.as_ref().map(|o| o.name.clone()))
            .ok_or_else(|| {
                BotError::InvalidInput("binding_id is required to accept offer".to_string())
            })?;

        let account_id = account_id_override
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                stored_offer
                    .as_ref()
                    .and_then(|o| o.suggested_account_id.clone())
            });

        let allowed_tools = allowed_tools_override.unwrap_or_else(|| {
            stored_offer
                .as_ref()
                .map(|o| o.suggested_allowed_tools.clone())
                .unwrap_or_default()
        });
        let inheritable_by_workers = inheritable_override.unwrap_or_else(|| {
            stored_offer
                .as_ref()
                .map(|o| o.inheritable_by_workers)
                .unwrap_or(false)
        });

        let mut merged_config = match stored_offer
            .as_ref()
            .and_then(|o| o.suggested_config.clone())
        {
            Some(Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        let mut override_requests_stdio = false;
        if let Some(Value::Object(override_map)) = config_json_override {
            let override_has_endpoint = ["endpoint", "endpointUrl", "endpoint_url", "url"]
                .iter()
                .any(|key| {
                    override_map
                        .get(*key)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .is_some_and(|s| !s.is_empty())
                });
            let override_transport_is_stdio = override_map
                .get("transport")
                .or_else(|| override_map.get("type"))
                .and_then(Value::as_str)
                .map(|s| s.trim().eq_ignore_ascii_case("stdio"))
                .unwrap_or(false);
            let override_has_command = override_map
                .get("command")
                .or_else(|| override_map.get("stdio").and_then(|s| s.get("command")))
                .and_then(Value::as_str)
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            override_requests_stdio =
                (override_transport_is_stdio || override_has_command) && !override_has_endpoint;
            for (k, v) in override_map {
                merged_config.insert(k, v);
            }
        }
        if let Some(url) = endpoint_url_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            merged_config.insert("endpoint".to_string(), Value::String(url.to_string()));
            merged_config.insert("endpointUrl".to_string(), Value::String(url.to_string()));
            merged_config.remove("endpoint_url");
            merged_config.remove("url");
        } else if override_requests_stdio {
            for key in ["endpoint", "endpointUrl", "endpoint_url", "url"] {
                merged_config.remove(key);
            }
        } else {
            let existing_endpoint = merged_config
                .get("endpoint")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if existing_endpoint.is_none()
                && let Some(normalized_url) = ["endpointUrl", "endpoint_url", "url"]
                    .iter()
                    .find_map(|key| {
                        merged_config
                            .get(*key)
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
            {
                merged_config.insert("endpoint".to_string(), Value::String(normalized_url));
            }
        }
        merged_config.insert(
            "acceptedFromOfferId".to_string(),
            Value::String(trimmed_offer_id.to_string()),
        );

        let config_value = Value::Object(merged_config);

        if connector_kind == ConnectorBindingKind::McpServer
            && !mcp_config_has_transport(&config_value)
        {
            return Err(BotError::InvalidInput(format!(
                "cannot accept MCP server offer `{trimmed_offer_id}` without an `endpointUrl` or stdio `command`; provide transport configuration before enabling"
            )));
        }

        let binding = self
            .connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: bot_id.to_string(),
                binding_id,
                connector_kind,
                account_id,
                config_json: config_value,
                allowed_tools,
                inheritable_by_workers,
                who_can_ask: None,
                enabled: true,
            })
            .await?;

        if let Some(idx) = existing_idx {
            offers.remove(idx);
            self.save_connector_offers(bot_id, &offers).await?;
        }
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot_id.to_string(),
        });
        if let Some(ref offer) = stored_offer {
            if let Some(group_id) = offer
                .origin
                .as_ref()
                .and_then(|o| o.effective_group_id())
                .map(ToOwned::to_owned)
            {
                self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
            }
            bot_reply_router::enqueue_connector_offer_accepted_wake(
                self,
                offer,
                &binding.binding_id,
            );
        }

        Ok(BotConnectorOfferDecisionResult {
            offer_id: trimmed_offer_id.to_string(),
            bot_id: bot_id.to_string(),
            decision: "accept".to_string(),
            binding: Some(binding),
            needs_configuration: false,
        })
    }

    /// Lists files and subdirectories under a GroupSpace's home directory (`GROUP.md`,
    /// `MEMORY.md`, `collection/*`, etc.), safely rejecting path traversal.
    pub async fn list_group_home_files(
        &self,
        group_id: &str,
        prefix: Option<&str>,
    ) -> BotResult<Vec<BotHomeFileEntry>> {
        let detail = self.groups.get_group(group_id).await?;
        let home_dir = PathBuf::from(&detail.group.home_path);
        std::fs::create_dir_all(&home_dir)?;

        let canonical_root = home_dir
            .canonicalize()
            .unwrap_or_else(|_| home_dir.clone());
        let search_dir = resolve_safe_dir(&home_dir, prefix)?;
        if !search_dir.exists() {
            return Ok(Vec::new());
        }
        if !search_dir.is_dir() {
            return Err(BotError::InvalidInput(format!(
                "prefix `{}` is not a directory",
                prefix.unwrap_or("")
            )));
        }

        let mut entries = Vec::new();
        collect_home_entries_recursive(&canonical_root, &search_dir, &mut entries)?;
        entries.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(entries)
    }

    /// Reads a UTF-8 file from a GroupSpace's home directory, strictly rejecting path traversal.
    pub async fn read_group_home_file(
        &self,
        group_id: &str,
        relative_path: &str,
    ) -> BotResult<BotHomeFileContent> {
        let detail = self.groups.get_group(group_id).await?;
        let home_dir = PathBuf::from(&detail.group.home_path);
        let normalized = normalize_relative_posix(relative_path)?;
        let abs_path = resolve_safe_path(&home_dir, &normalized)?;
        if !abs_path.exists() {
            return Err(BotError::NotFound(format!(
                "group home file `{normalized}`"
            )));
        }
        if abs_path.is_dir() {
            return Err(BotError::InvalidInput(format!(
                "`{normalized}` is a directory, not a file"
            )));
        }
        let bytes = std::fs::read(&abs_path)?;
        let content = String::from_utf8(bytes.clone()).map_err(|err| {
            BotError::InvalidInput(format!("file `{normalized}` is not valid UTF-8: {err}"))
        })?;
        Ok(BotHomeFileContent {
            relative_path: normalized,
            content,
            sha256: sha256_hex(&bytes),
            size_bytes: bytes.len() as u64,
        })
    }

    /// Atomically writes a UTF-8 file inside a GroupSpace's home directory, enforcing path safety
    /// and optional optimistic concurrency via `expected_sha256`.
    pub async fn write_group_home_file(
        &self,
        group_id: &str,
        relative_path: &str,
        content: &str,
        expected_sha256: Option<&str>,
    ) -> BotResult<BotHomeFileContent> {
        let detail = self.groups.get_group(group_id).await?;
        let home_dir = PathBuf::from(&detail.group.home_path);
        std::fs::create_dir_all(&home_dir)?;

        let normalized = normalize_relative_posix(relative_path)?;
        let abs_path = resolve_safe_path(&home_dir, &normalized)?;

        if let Some(expected) = expected_sha256.map(str::trim).filter(|s| !s.is_empty()) {
            let existing_hash = if abs_path.exists() {
                let existing_bytes = std::fs::read(&abs_path)?;
                sha256_hex(&existing_bytes)
            } else {
                sha256_hex(&[])
            };
            if !existing_hash.eq_ignore_ascii_case(expected) {
                return Err(BotError::GuardRejected {
                    guard: "expected_sha256".to_string(),
                    reason: format!(
                        "group home file `{normalized}` changed on disk (expected {expected}, found {existing_hash})"
                    ),
                });
            }
        }

        atomic_write_str(&abs_path, content)?;
        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id,
        });

        let bytes = content.as_bytes();
        Ok(BotHomeFileContent {
            relative_path: normalized,
            content: content.to_string(),
            sha256: sha256_hex(bytes),
            size_bytes: bytes.len() as u64,
        })
    }

    /// Aggregates token usage for `group_id` strictly from each member's isolated
    /// `group_chat_conv:{group_id}:{bot_id}` conversation in SQLite (NEVER mixing 1-on-1 DM tokens).
    pub async fn group_usage_summary(&self, group_id: &str) -> BotResult<GroupUsageSummary> {
        let detail = self.groups.get_group(group_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let mut members = Vec::with_capacity(detail.memberships.len());
        let mut total_input_tokens = 0u64;
        let mut total_output_tokens = 0u64;
        let mut total_tokens = 0u64;

        let all_run_mappings =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run)
                .await
                .unwrap_or_default();

        for member in &detail.memberships {
            let bot_name = self
                .homes
                .get_bot(&member.bot_id)
                .await
                .map(|bot| bot.name)
                .unwrap_or_else(|_| member.bot_id.clone());

            let primary_group_conv_key = format!(
                "{GROUP_CHAT_CONV_KEY_PREFIX}{}:{}",
                detail.group.id, member.bot_id
            );
            let group_prefix = format!("{GROUP_CHAT_CONV_KEY_PREFIX}{}:", detail.group.id);
            let bot_suffix = format!(":{}", member.bot_id);

            let mut primary_conv_id: Option<String> = None;
            let mut conv_uuids: Vec<Uuid> = Vec::new();
            let mut seen_uuids: HashSet<Uuid> = HashSet::new();

            for mapping in &all_run_mappings {
                let matches_member = mapping.legacy_id == primary_group_conv_key
                    || (mapping.legacy_id.starts_with(&group_prefix)
                        && mapping.legacy_id.ends_with(&bot_suffix));
                if !matches_member {
                    continue;
                }
                if let Some(raw_cid) = mapping.primary_conversation_id.as_deref() {
                    if mapping.legacy_id == primary_group_conv_key {
                        primary_conv_id = Some(raw_cid.to_string());
                    }
                    if let Ok(uuid) = Uuid::parse_str(raw_cid.trim())
                        && seen_uuids.insert(uuid)
                    {
                        conv_uuids.push(uuid);
                    }
                }
            }
            let conv_id = primary_conv_id
                .or_else(|| conv_uuids.first().map(Uuid::to_string));

            let mut input_tokens = 0u64;
            let mut output_tokens = 0u64;
            let mut member_total = 0u64;
            let mut cache_read_tokens = 0u64;
            let mut cache_write_tokens = 0u64;
            let mut turn_count = 0u64;

            for conv_uuid in conv_uuids {
                if let Ok(Some(snapshot)) =
                    ConversationUsageSnapshotRecord::find(&self.pool, conv_uuid).await
                {
                    let input = snapshot.protocol_input_tokens.unwrap_or(0).max(0) as u64;
                    let output = snapshot.protocol_output_tokens.unwrap_or(0).max(0) as u64;
                    let cache_read = snapshot.protocol_cache_read_tokens.unwrap_or(0).max(0) as u64;
                    let cache_write =
                        snapshot.protocol_cache_write_tokens.unwrap_or(0).max(0) as u64;
                    let total = snapshot
                        .protocol_total_tokens
                        .map(|v| v.max(0) as u64)
                        .unwrap_or_else(|| input.saturating_add(output));
                    input_tokens = input_tokens.saturating_add(input);
                    output_tokens = output_tokens.saturating_add(output);
                    member_total = member_total.saturating_add(total);
                    cache_read_tokens = cache_read_tokens.saturating_add(cache_read);
                    cache_write_tokens = cache_write_tokens.saturating_add(cache_write);
                }

                let turns: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM conversation_turns WHERE conversation_id = ?",
                )
                .bind(conv_uuid)
                .fetch_one(&self.pool)
                .await
                .unwrap_or(0);
                if turns > 0 {
                    turn_count = turn_count.saturating_add(turns as u64);
                } else {
                    let assistant_rows: i64 = sqlx::query_scalar(
                        "SELECT COUNT(*) FROM conversation_timeline_rows
                         WHERE conversation_id = ?
                           AND deleted_sequence IS NULL
                           AND json_extract(row_json, '$.row.kind') = 'message_turn'
                           AND json_extract(row_json, '$.row.turn.role') = 'assistant'",
                    )
                    .bind(conv_uuid)
                    .fetch_one(&self.pool)
                    .await
                    .unwrap_or(0);
                    turn_count = turn_count.saturating_add(assistant_rows.max(0) as u64);
                }
            }

            total_input_tokens = total_input_tokens.saturating_add(input_tokens);
            total_output_tokens = total_output_tokens.saturating_add(output_tokens);
            total_tokens = total_tokens.saturating_add(member_total);

            members.push(GroupMemberUsageSummary {
                bot_id: member.bot_id.clone(),
                bot_name,
                conversation_id: conv_id,
                input_tokens,
                output_tokens,
                total_tokens: member_total,
                cache_read_tokens,
                cache_write_tokens,
                turn_count,
            });
        }

        Ok(GroupUsageSummary {
            group_id: detail.group.id,
            total_input_tokens,
            total_output_tokens,
            total_tokens,
            members,
        })
    }

    /// Wires all Wave 3 integration hooks (product MCP Bot tools, Coordinator preamble deps,
    /// IM outbound credential vault, and optional loopback relay base URL).
    pub async fn attach_wave3_hooks(
        &self,
        events: Arc<HostEventBus>,
        relay_base_url: Option<String>,
        pulse_engine: Option<Arc<pulse::PulseEngine>>,
    ) {
        let runtime_for_offers = self.clone();
        let offer_persister: crate::bot_mcp_tools::ConnectorOfferPersister =
            Arc::new(move |offer: BotConnectorOfferRecord| {
                let runtime = runtime_for_offers.clone();
                Box::pin(async move {
                    runtime.persist_connector_offer(offer).await?;
                    Ok(())
                })
            });

        let runtime_for_google_setup = self.clone();
        let google_setup_controller: crate::bot_mcp_tools::GoogleSetupController = Arc::new(
            move |bot_id: String, origin: Option<BotInteractionOrigin>, args: Value| {
                let runtime = runtime_for_google_setup.clone();
                Box::pin(async move {
                    runtime
                        .google_setup_bot_control(&bot_id, origin, &args)
                        .await
                })
            },
        );

        let mut mcp_context_builder = BotMcpToolsContext::new(
            self.homes.clone() as Arc<dyn BotHomeService>,
            self.items.clone() as Arc<dyn BotItemService>,
            self.workers.clone() as Arc<dyn BotWorkerOrchestrator>,
            self.memory.clone() as Arc<dyn BotMemoryService>,
            self.connectors.clone() as Arc<dyn BotConnectorService>,
        )
        .with_events(events)
        .with_relay_tokens(self.relay_tokens.clone())
        .with_offer_persister(offer_persister)
        .with_google_setup_controller(google_setup_controller);
        if let Some(engine) = pulse_engine {
            mcp_context_builder = mcp_context_builder.with_pulse_engine(engine);
        }
        let mcp_context = Arc::new(mcp_context_builder);
        crate::product_mcp::attach_product_mcp_bot_tools(mcp_context).await;

        let preamble_deps = Arc::new(BotPreambleDeps {
            homes: self.homes.clone() as Arc<dyn BotHomeService>,
            items: self.items.clone() as Arc<dyn BotItemService>,
            workers: self.workers.clone() as Arc<dyn BotWorkerOrchestrator>,
            connectors: self.connectors.clone() as Arc<dyn BotConnectorService>,
        });
        attach_bot_v2_preamble_deps(preamble_deps).await;

        crate::chat_notify::set_im_credential_vault(self.vault.clone()).await;

        if let Some(base_url) = relay_base_url {
            attach_bot_v2_relay(base_url, self.relay_tokens.clone());
        }
    }

    /// Updates the loopback relay base URL after the server socket binds an ephemeral port.
    pub fn attach_relay_base_url(&self, base_url: impl Into<String>) {
        attach_bot_v2_relay(base_url, self.relay_tokens.clone());
    }
}

fn mcp_config_has_transport(config: &Value) -> bool {
    let has_http_endpoint = ["endpoint", "endpointUrl", "endpoint_url", "url"]
        .iter()
        .any(|key| {
            config
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .is_some_and(|s| !s.is_empty())
        });
    let has_stdio_command = config
        .get("command")
        .or_else(|| config.get("stdio").and_then(|s| s.get("command")))
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|s| !s.is_empty());
    let has_builtin_provider = config
        .get("transport")
        .or_else(|| config.get("type"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .is_some_and(|t| matches!(t.as_str(), "builtin_provider" | "native_provider" | "builtin"));
    has_http_endpoint || has_stdio_command || has_builtin_provider
}

fn collect_home_entries_recursive(
    canonical_root: &Path,
    dir: &Path,
    out: &mut Vec<BotHomeFileEntry>,
) -> BotResult<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if name == RUNTIME_STATE_DIR || name.starts_with(ATOMIC_TMP_PREFIX) {
            continue;
        }
        let path = entry.path();
        let metadata = entry.metadata()?;
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !canonical.starts_with(canonical_root) {
            continue;
        }
        let rel = canonical
            .strip_prefix(canonical_root)
            .unwrap_or(&path)
            .components()
            .filter_map(|comp| comp.as_os_str().to_str())
            .collect::<Vec<_>>()
            .join("/");
        if rel.is_empty() {
            continue;
        }
        let modified_at = metadata
            .modified()
            .ok()
            .map(|t| DateTime::<Utc>::from(t).to_rfc3339_opts(SecondsFormat::Millis, true));
        let is_dir = metadata.is_dir();
        out.push(BotHomeFileEntry {
            relative_path: rel,
            is_dir,
            size_bytes: if is_dir { 0 } else { metadata.len() },
            modified_at,
            sha256: None,
        });
        if is_dir {
            collect_home_entries_recursive(canonical_root, &path, out)?;
        }
    }
    Ok(())
}

fn normalize_greeting_language_tag(raw: &str) -> Option<&'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Strip POSIX locale suffixes like `.UTF-8` or `@euro` and normalize separators.
    let base = trimmed
        .split(['.', '@'])
        .next()
        .unwrap_or(trimmed)
        .trim()
        .replace('_', "-")
        .to_ascii_lowercase();
    if base.is_empty() || base == "c" || base == "posix" || base == "browser" {
        return None;
    }
    if base == "zh-hant"
        || base.starts_with("zh-tw")
        || base.starts_with("zh-hk")
        || base.starts_with("zh-mo")
        || base.contains("-hant")
    {
        return Some("zh-TW");
    }
    if base == "zh" || base.starts_with("zh-") {
        return Some("zh-CN");
    }
    if base == "en" || base.starts_with("en-") {
        return Some("en");
    }
    if base == "ja" || base.starts_with("ja-") {
        return Some("ja");
    }
    if base == "ko" || base.starts_with("ko-") {
        return Some("ko");
    }
    if base == "fr" || base.starts_with("fr-") {
        return Some("fr");
    }
    if base == "es" || base.starts_with("es-") {
        return Some("es");
    }
    None
}

fn greeting_language_instruction(language_tag: Option<&str>) -> String {
    match language_tag.and_then(normalize_greeting_language_tag) {
        Some("zh-CN") => {
            "Language requirement: Write your entire greeting in Simplified Chinese (简体中文), matching the user's Dimo default language."
                .to_string()
        }
        Some("zh-TW") => {
            "Language requirement: Write your entire greeting in Traditional Chinese (繁體中文), matching the user's Dimo default language."
                .to_string()
        }
        Some("en") => {
            "Language requirement: Write your entire greeting in English, matching the user's Dimo default language."
                .to_string()
        }
        Some("ja") => {
            "Language requirement: Write your entire greeting in Japanese (日本語), matching the user's Dimo default language."
                .to_string()
        }
        Some("ko") => {
            "Language requirement: Write your entire greeting in Korean (한국어), matching the user's Dimo default language."
                .to_string()
        }
        Some("fr") => {
            "Language requirement: Write your entire greeting in French (Français), matching the user's Dimo default language."
                .to_string()
        }
        Some("es") => {
            "Language requirement: Write your entire greeting in Spanish (Español), matching the user's Dimo default language."
                .to_string()
        }
        _ => "Match the language and tone of your SOUL.md, name, and persona.".to_string(),
    }
}

/// Normalizes a Dimo UI language preference (explicit request tag, `settings.json`
/// `frontend.language`, or `Config.language`) into a canonical language tag used for
/// Bot bootstrap greeting prompts.
pub fn resolve_bot_greeting_language_tag(
    explicit_or_frontend_language: Option<&str>,
    config_language: UiLanguage,
) -> Option<&'static str> {
    if let Some(tag) = explicit_or_frontend_language.and_then(normalize_greeting_language_tag) {
        return Some(tag);
    }
    match config_language {
        UiLanguage::ZhHans => Some("zh-CN"),
        UiLanguage::ZhHant => Some("zh-TW"),
        UiLanguage::En => Some("en"),
        UiLanguage::Ja => Some("ja"),
        UiLanguage::Ko => Some("ko"),
        UiLanguage::Fr => Some("fr"),
        UiLanguage::Es => Some("es"),
        UiLanguage::Browser => ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|key| std::env::var(key).ok())
            .and_then(|raw| normalize_greeting_language_tag(&raw)),
    }
}

/// Builds the lightweight synthetic first-turn prompt instructing a newly created Bot to
/// introduce itself proactively. The frontend filters user turns prefixed with
/// [`BOOTSTRAP_GREETING_PREFIX`] so only the Bot's greeting is displayed.
pub fn build_bot_bootstrap_greeting_prompt(bot: &BotRecord) -> String {
    build_bot_bootstrap_greeting_prompt_with_language(bot, None)
}

/// Variant of [`build_bot_bootstrap_greeting_prompt`] that enforces a specific Dimo UI
/// language when available and instructs the Agent to reply directly without tool calls.
pub fn build_bot_bootstrap_greeting_prompt_with_language(
    bot: &BotRecord,
    language_tag: Option<&str>,
) -> String {
    let language_line = greeting_language_instruction(language_tag);
    format!(
        "{BOOTSTRAP_GREETING_PREFIX}\n\
         You were just created as \"{}\". Reply directly in plain text right away to send your first proactive greeting to the user:\n\
         - Do NOT call any tools, run commands, or read files (your persona is already provided in `<soul>`).\n\
         - {language_line}\n\
         1. Introduce yourself in 2 concise sentences matching the tone of your SOUL.md, name, and persona.\n\
         2. Ask what the user wants to focus on first.\n\
         3. Suggest 2-3 brief, concrete next steps (such as connecting tools or channels, setting up a recurring task, or starting a first project task).\n\
         Keep it warm, natural, and concise. Do not mention this bootstrap prompt.\n\
         {BOOTSTRAP_GREETING_SUFFIX}",
        bot.name.trim()
    )
}

#[allow(clippy::too_many_arguments)]
fn format_group_turn_prompt(
    group_name: &str,
    group_id: &str,
    governance_mode: GroupGovernanceMode,
    round_number: u32,
    sender_label: &str,
    charter_excerpt: Option<&str>,
    original_message: &str,
    prior_replies: &[GroupRoundReplyEntry],
    escalation_reason: Option<&str>,
) -> String {
    let mut sections = vec![format!(
        "[Group Space: {} | group_id: {} | Governance: {} | Round: {} | Sender: {}]",
        group_name,
        group_id,
        governance_mode.as_str(),
        round_number,
        sender_label
    )];
    if let Some(excerpt) = charter_excerpt {
        sections.push(format!("## Group Charter (GROUP.md)\n{excerpt}"));
    }
    if let Some(reason) = escalation_reason {
        sections.push(format!(
            "## Supervisor Escalation\n{reason}. Synthesize the discussion, make a decision, and conclude."
        ));
    }
    sections.push(format!("## Message\n{original_message}"));
    if !prior_replies.is_empty() {
        let formatted_prior: Vec<String> = prior_replies
            .iter()
            .map(|entry| {
                let body = if entry.reply_text.chars().count() > GROUP_REPLY_CONTEXT_MAX_CHARS {
                    format!(
                        "{}…",
                        short_prefix(&entry.reply_text, GROUP_REPLY_CONTEXT_MAX_CHARS)
                    )
                } else {
                    entry.reply_text.clone()
                };
                format!("### {} (Round {})\n{}", entry.bot_name, entry.round_number, body)
            })
            .collect();
        sections.push(format!(
            "## Prior Replies in This Cycle\n{}",
            formatted_prior.join("\n\n")
        ));
    }
    sections.push(
        "Follow `dimo-bot` Skill (`SPACE-RULES.md`): reply `[PASS]` alone if nothing new to add; use bare `@BotName ` or `@slug ` to hand off."
            .to_string(),
    );
    sections.join("\n\n")
}

async fn update_group_chat_message_turns(
    pool: &SqlitePool,
    message_id: &str,
    routed_bot_ids: &[String],
    dispatched_turns: &[GroupChatDispatchedTurn],
) -> BotResult<()> {
    let routed_json = serde_json::to_string(routed_bot_ids)?;
    let turns_json = serde_json::to_string(dispatched_turns)?;
    sqlx::query(
        "UPDATE group_chat_messages_v2
         SET routed_bot_ids_json = ?, dispatched_turns_json = ?
         WHERE id = ?",
    )
    .bind(routed_json)
    .bind(turns_json)
    .bind(message_id)
    .execute(pool)
    .await
    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
    Ok(())
}

async fn persist_worker_completion_wake(
    pool: &SqlitePool,
    worker_run_id: &str,
    completion_wake: BotWorkerCompletionWake,
) {
    if ensure_migration_state_table(pool).await.is_err() {
        return;
    }
    let key = format!("{WORKER_WAKE_KEY_PREFIX}{worker_run_id}");
    let metadata = json!({
        "kind": "worker_completion_wake",
        "completionWake": completion_wake.as_str(),
    });
    if let Err(error) = upsert_migration_mapping(
        pool,
        MigrationEntityKind::Run,
        &key,
        worker_run_id,
        None,
        &metadata,
    )
    .await
    {
        tracing::warn!(
            worker_run_id = %worker_run_id,
            %error,
            "failed to persist worker completion_wake policy"
        );
    }
}

async fn load_worker_completion_wake(
    pool: &SqlitePool,
    worker_run_id: &str,
) -> BotWorkerCompletionWake {
    if ensure_migration_state_table(pool).await.is_err() {
        return BotWorkerCompletionWake::Always;
    }
    let key = format!("{WORKER_WAKE_KEY_PREFIX}{worker_run_id}");
    if let Ok(Some(mapping)) =
        get_migration_mapping(pool, MigrationEntityKind::Run, &key).await
        && let Some(raw) = mapping
            .metadata_json
            .get("completionWake")
            .and_then(Value::as_str)
        && let Ok(parsed) = raw.parse::<BotWorkerCompletionWake>()
    {
        return parsed;
    }
    BotWorkerCompletionWake::Always
}

/// Decides whether settling a Worker run should wake its Bot Coordinator based on the
/// worker's [`BotWorkerCompletionWake`] policy, batch settlement state, and whether the
/// parent `BotItem` requires human/Coordinator escalation (`NeedsYou`).
pub(crate) const fn should_wake_coordinator_on_worker_settlement(
    policy: BotWorkerCompletionWake,
    all_settled: bool,
    parent_needs_you: bool,
) -> bool {
    match policy {
        BotWorkerCompletionWake::Always => true,
        BotWorkerCompletionWake::SettledOnly => all_settled || parent_needs_you,
        BotWorkerCompletionWake::Silent => parent_needs_you,
    }
}

fn build_worker_settlement_wake_prompt(
    worker: &api_types::bot_v2::BotWorkerRunRecord,
    succeeded: bool,
    summary_or_err: Option<&str>,
    all_workers: &[api_types::bot_v2::BotWorkerRunRecord],
) -> String {
    let outcome = if succeeded { "completed" } else { "failed" };
    let summary_text = summary_or_err
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("(no summary)");
    let role_label = worker
        .role_label
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or("worker");
    let settled_count = all_workers.iter().filter(|w| w.status.is_terminal()).count();
    let remaining_workers: Vec<String> = all_workers
        .iter()
        .filter(|w| !w.status.is_terminal())
        .map(|w| {
            let label = w
                .role_label
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or("worker");
            format!("{} ({}: {})", w.id, label, w.status.as_str())
        })
        .collect();
    let remaining_line = if remaining_workers.is_empty() {
        "- remaining_workers: 0 (all workers settled)".to_string()
    } else {
        format!(
            "- remaining_workers: {} [{}]",
            remaining_workers.len(),
            remaining_workers.join(", ")
        )
    };
    let guidance = if remaining_workers.is_empty() {
        "Review the settled worker output, update the BotItem if needed, and report concisely to the user."
    } else {
        "Review this worker's output while sibling workers continue running; coordinate or update the user if needed."
    };

    format!(
        "[Worker Settled]\n\
         - item_id: {}\n\
         - worker_run_id: {} ({})\n\
         - outcome: {}\n\
         - settled_workers: {}/{}\n\
         {}\n\
         - summary: {}\n\n\
         {}",
        worker.item_id,
        worker.id,
        role_label,
        outcome,
        settled_count,
        all_workers.len(),
        remaining_line,
        summary_text,
        guidance
    )
}

async fn settle_worker_run(
    runtime: &BotRuntime,
    worker: &BotWorkerRunRecord,
    succeeded: bool,
    was_cancelled: bool,
    summary_or_err: Option<String>,
) {
    let pool = &runtime.pool;
    let workers = &runtime.workers;
    let items = &runtime.items;

    // Only revoke worker relay tokens and unregister the bot session when the worker is
    // explicitly cancelled. Normal turn completion keeps the live worktree session's relay
    // token valid (matching Orca's lifecycle model) so follow-up user prompts, steering, or
    // MCP reconnects in the same session do not fail with 401 Unauthorized.
    if was_cancelled {
        runtime.relay_tokens.revoke_by_worker_run_id(&worker.id);
        if normalize_remote_env_id(worker.target_environment_id.as_deref()).is_none()
            && let Some(raw_cid) = worker.conversation_id.as_deref()
            && let Ok(conv_uuid) = Uuid::parse_str(raw_cid)
        {
            unregister_bot_session(conv_uuid);
        }
    }

    if was_cancelled {
        let cleaned_reason = summary_or_err
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match BotWorkerRunDb::update_status(
            pool,
            &worker.id,
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Cancelled,
                progress_phase: Some(Some("cancelled".into())),
                error_message: Some(cleaned_reason),
                ..Default::default()
            },
        )
        .await
        {
            Ok(updated) => {
                let _ = runtime.event_tx.send(BotHostEvent::BotWorkerUpdated {
                    bot_id: updated.bot_id,
                    item_id: updated.item_id,
                    worker_run_id: updated.id,
                    status: updated.status,
                    progress_phase: updated.progress_phase,
                });
            }
            Err(error) => {
                tracing::warn!(
                    worker_run_id = %worker.id,
                    conversation_id = ?worker.conversation_id,
                    %error,
                    "failed to record bot worker cancellation"
                );
                return;
            }
        }
    } else if let Err(error) = workers
        .handle_worker_completion(&worker.id, succeeded, summary_or_err.as_deref())
        .await
    {
        tracing::warn!(
            worker_run_id = %worker.id,
            conversation_id = ?worker.conversation_id,
            %error,
            "failed to record bot worker turn completion"
        );
        return;
    }

    let reconciled_status = reconcile_parent_item_after_worker_settlement(
        workers,
        items,
        &worker.item_id,
        summary_or_err.clone(),
    )
    .await;

    if !was_cancelled && worker.handed_over_at.is_none() {
        let all_workers = workers
            .list_item_workers(&worker.item_id)
            .await
            .unwrap_or_default();
        let all_settled =
            !all_workers.is_empty() && all_workers.iter().all(|w| w.status.is_terminal());
        let parent_needs_you = reconciled_status == Some(BotItemStatus::NeedsYou);
        let completion_wake = load_worker_completion_wake(pool, &worker.id).await;

        if should_wake_coordinator_on_worker_settlement(
            completion_wake,
            all_settled,
            parent_needs_you,
        ) {
            let wake_prompt = build_worker_settlement_wake_prompt(
                worker,
                succeeded,
                summary_or_err.as_deref(),
                &all_workers,
            );
            let parent_group_id = items
                .get_item(&worker.item_id)
                .await
                .ok()
                .and_then(|item| item.group_id);
            bot_reply_router::route_worker_settled_wake(
                runtime,
                &worker.bot_id,
                &worker.item_id,
                parent_group_id.as_deref(),
                wake_prompt,
            )
            .await;
        }
    }
}

async fn handle_worker_after_turn_event(runtime: &BotRuntime, event: AfterTurnEvent) {
    let pool = &runtime.pool;
    let conv_id_str = event.conversation_id.to_string();
    let Ok(Some(worker)) = BotWorkerRunDb::get_by_conversation_id(pool, &conv_id_str).await else {
        return;
    };
    if worker.status.is_terminal() {
        return;
    }

    let normalized_status = event.status.trim().to_ascii_lowercase();
    let succeeded = match normalized_status.as_str() {
        "completed" | "done" => true,
        "failed" | "error" | "cancelled" | "canceled" => false,
        _ => return,
    };
    let was_cancelled = matches!(normalized_status.as_str(), "cancelled" | "canceled");

    let summary_or_err = if succeeded {
        extract_latest_conversation_summary(pool, event.conversation_id)
            .await
            .or_else(|| event.stop_reason.clone())
    } else {
        event
            .error_message
            .clone()
            .or_else(|| event.stop_reason.clone())
            .or_else(|| Some(format!("worker turn ended with status `{}`", event.status)))
    };

    settle_worker_run(runtime, &worker, succeeded, was_cancelled, summary_or_err).await;
}

/// Polls active non-terminal remote Host workers via paired Host `/api/v1/mcp` (`thread_wait`
/// and `thread_read`) to reconcile `waiting_for_input` / `running` transitions, backfill
/// `worktree_path` / `git_branch`, and settle terminal runs through the exact same
/// `settle_worker_run` path used by local workers.
pub(crate) async fn reconcile_active_remote_workers(
    runtime: &BotRuntime,
    forwarder: &PairedHostMcpForwarder,
    consecutive_errors: &mut HashMap<String, u32>,
) {
    let active_ids: Vec<String> = match sqlx::query_scalar(
        "SELECT id FROM bot_worker_runs
         WHERE status IN ('preparing', 'running', 'waiting_for_input')
           AND target_environment_id IS NOT NULL
           AND TRIM(target_environment_id) != ''
           AND LOWER(TRIM(target_environment_id)) != 'local'
           AND conversation_id IS NOT NULL
           AND TRIM(conversation_id) != ''",
    )
    .fetch_all(&runtime.pool)
    .await
    {
        Ok(ids) => ids,
        Err(error) => {
            tracing::debug!(%error, "failed to query active remote bot worker runs");
            return;
        }
    };

    if active_ids.is_empty() {
        consecutive_errors.clear();
        return;
    }

    let active_set: HashSet<&str> = active_ids.iter().map(String::as_str).collect();
    consecutive_errors.retain(|worker_id, _| active_set.contains(worker_id.as_str()));

    for worker_id in active_ids {
        let Ok(Some(worker)) = BotWorkerRunDb::get_by_id(&runtime.pool, &worker_id).await else {
            consecutive_errors.remove(&worker_id);
            continue;
        };
        if worker.status.is_terminal() {
            consecutive_errors.remove(&worker_id);
            continue;
        }
        let Some(env_id) = normalize_remote_env_id(worker.target_environment_id.as_deref()) else {
            continue;
        };
        let Some(conv_id) = worker
            .conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let wait_result = forwarder
            .forward_tool_call_with_timeout(
                env_id,
                "thread_wait",
                json!({
                    "conversation_ids": [conv_id],
                    "timeout_ms": 100,
                }),
                OrchestrationModeLimit::approval_required(),
                Some(REMOTE_WORKER_POLL_TIMEOUT),
            )
            .await;

        let wait_payload = match wait_result {
            Ok(payload) => {
                consecutive_errors.remove(&worker.id);
                payload
            }
            Err(error) => {
                let count = consecutive_errors.entry(worker.id.clone()).or_insert(0);
                *count += 1;
                let attempts = *count;
                tracing::debug!(
                    worker_run_id = %worker.id,
                    target_environment_id = %env_id,
                    attempts,
                    %error,
                    "remote worker status poll failed"
                );
                if attempts >= REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS {
                    consecutive_errors.remove(&worker.id);
                    let err_msg = format!(
                        "remote host `{env_id}` unreachable after {REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS} poll attempts: {error}"
                    );
                    settle_worker_run(runtime, &worker, false, false, Some(err_msg)).await;
                }
                continue;
            }
        };

        let threads = wait_payload
            .get("threads")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let thread = threads
            .iter()
            .find(|entry| {
                entry
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .is_some_and(|cid| cid == conv_id)
            })
            .or_else(|| (threads.len() == 1).then(|| &threads[0]));
        let Some(thread) = thread else {
            continue;
        };

        let turn_status = thread
            .get("turn_status")
            .or_else(|| thread.get("status"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let has_pending_requests = thread
            .get("pending_requests")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());
        let has_pending_questions = thread
            .get("pending_questions")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());

        let is_terminal_completed = matches!(turn_status.as_str(), "completed" | "done");
        let is_terminal_failed = matches!(turn_status.as_str(), "failed" | "error");
        let is_terminal_cancelled = matches!(turn_status.as_str(), "cancelled" | "canceled");

        if is_terminal_completed || is_terminal_failed || is_terminal_cancelled {
            let read_payload = forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_read",
                    json!({
                        "conversation_id": conv_id,
                        "limit": 8,
                    }),
                    OrchestrationModeLimit::approval_required(),
                    Some(REMOTE_WORKER_POLL_TIMEOUT),
                )
                .await
                .ok();

            let mut current_worker = worker;
            if let Some(ref payload) = read_payload {
                let remote_worktree = payload
                    .get("worktree_path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let remote_branch = payload
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let needs_metadata_backfill = (current_worker.worktree_path.is_none()
                    && remote_worktree.is_some())
                    || (current_worker.git_branch.is_none() && remote_branch.is_some());
                if needs_metadata_backfill
                    && let Ok(updated) = BotWorkerRunDb::update_status(
                        &runtime.pool,
                        &current_worker.id,
                        UpdateBotWorkerRunRow {
                            status: current_worker.status,
                            worktree_path: remote_worktree.map(Some),
                            git_branch: remote_branch.map(Some),
                            ..Default::default()
                        },
                    )
                    .await
                {
                    current_worker = updated;
                }
            }

            let summary_or_err = if is_terminal_completed {
                read_payload
                    .as_ref()
                    .and_then(extract_remote_latest_assistant_summary)
                    .or_else(|| {
                        thread
                            .get("summary")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
            } else if is_terminal_cancelled {
                thread
                    .get("error_message")
                    .or_else(|| thread.get("error"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| Some("remote worker turn cancelled".to_string()))
            } else {
                thread
                    .get("error_message")
                    .or_else(|| thread.get("error"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        read_payload
                            .as_ref()
                            .and_then(extract_remote_latest_assistant_summary)
                    })
                    .or_else(|| {
                        Some(format!(
                            "remote worker turn ended with status `{turn_status}`"
                        ))
                    })
            };

            settle_worker_run(
                runtime,
                &current_worker,
                is_terminal_completed,
                is_terminal_cancelled,
                summary_or_err,
            )
            .await;
            continue;
        }

        if turn_status == "blocked" || has_pending_requests || has_pending_questions {
            if worker.status != BotWorkerStatus::WaitingForInput
                && let Err(error) = runtime
                    .workers
                    .mark_worker_waiting_for_input(&worker.id, Some("waiting_for_input"))
                    .await
            {
                tracing::debug!(
                    worker_run_id = %worker.id,
                    %error,
                    "failed to mark remote worker as waiting_for_input"
                );
            }
            continue;
        }

        // Still running / queued / pending: backfill remote worktree/branch metadata if missing,
        // and recover from `preparing` or `waiting_for_input` back to `running`.
        let mut discovered_worktree: Option<String> = None;
        let mut discovered_branch: Option<String> = None;
        let needs_metadata = worker.worktree_path.is_none() || worker.git_branch.is_none();
        if needs_metadata
            && let Ok(read_payload) = forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_read",
                    json!({
                        "conversation_id": conv_id,
                        "limit": 1,
                    }),
                    OrchestrationModeLimit::approval_required(),
                    Some(REMOTE_WORKER_POLL_TIMEOUT),
                )
                .await
        {
            if worker.worktree_path.is_none() {
                discovered_worktree = read_payload
                    .get("worktree_path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            if worker.git_branch.is_none() {
                discovered_branch = read_payload
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
        }

        let needs_status_recovery = worker.status != BotWorkerStatus::Running;
        if needs_status_recovery || discovered_worktree.is_some() || discovered_branch.is_some() {
            let phase = if turn_status.is_empty() {
                "running".to_string()
            } else {
                turn_status
            };
            if let Ok(updated) = BotWorkerRunDb::update_status(
                &runtime.pool,
                &worker.id,
                UpdateBotWorkerRunRow {
                    status: BotWorkerStatus::Running,
                    worktree_path: discovered_worktree.map(Some),
                    git_branch: discovered_branch.map(Some),
                    progress_phase: Some(Some(phase)),
                    ..Default::default()
                },
            )
            .await
            {
                let _ = runtime.event_tx.send(BotHostEvent::BotWorkerUpdated {
                    bot_id: updated.bot_id,
                    item_id: updated.item_id,
                    worker_run_id: updated.id,
                    status: updated.status,
                    progress_phase: updated.progress_phase,
                });
            }
        }
    }
}

async fn deliver_pending_im_reply_for_turn(runtime: &BotRuntime, conv_id: Uuid, turn_id: Uuid) {
    let Some(route) = crate::chat_inbound::take_im_reply_route_for_turn(conv_id, turn_id) else {
        return;
    };

    let Some(reply_text) = crate::chat_inbound::extract_im_assistant_reply_for_turn(
        &runtime.pool,
        conv_id,
        Some(turn_id),
        4000,
    )
    .await
    else {
        return;
    };
    let trimmed = reply_text.trim();
    if trimmed.is_empty() || bots::group::is_skip_turn_declaration(trimmed) {
        return;
    }

    let binding_config = if let Some(binding_id) = route.binding_id.as_deref() {
        runtime
            .connectors
            .list_bindings(route.owner_kind, &route.owner_id)
            .await
            .ok()
            .and_then(|list| list.into_iter().find(|b| b.binding_id == binding_id))
            .map(|b| b.config_json)
            .unwrap_or_else(|| json!({}))
    } else {
        json!({})
    };

    let creds = crate::chat_notify::resolve_im_credentials(
        &runtime.pool,
        Some(runtime.vault.as_ref()),
        route.account_id.as_deref(),
        Some(&route.channel_id),
        Some(route.platform),
        &binding_config,
    )
    .await;

    let target = crate::chat_notify::ImReplyTarget {
        platform: route.platform,
        channel_id: Some(route.channel_id.clone()),
        chat_id: route.chat_id.clone(),
        reply_to_message_id: route.reply_to_message_id.clone(),
        thread_id: route.thread_id.clone(),
        message_type: route.message_type.clone(),
        ack_handle: route.ack_handle.clone(),
    };
    let payload = crate::chat_notify::ImReplyPayload::plain(trimmed.to_string());
    let reaction_adapter = crate::chat_notify::HttpImReactionAdapter::new(false);

    if let Err(error) = crate::chat_notify::deliver_im_reply(
        &target,
        &payload,
        &creds,
        Some(&reaction_adapter),
        false,
        None,
    )
    .await
    {
        tracing::warn!(
            platform = route.platform.as_str(),
            channel_id = %route.channel_id,
            chat_id = %route.chat_id,
            %error,
            "failed to deliver Bot v2 reply back to IM"
        );
    }
}

async fn handle_worker_rate_limit_event(
    pool: &SqlitePool,
    workers: &Arc<DefaultBotWorkerOrchestrator>,
    channel_conv_id: &str,
    payload: &Value,
) {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind != "rate_limited" {
        return;
    }

    let conv_id = payload
        .get("conversationId")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(channel_conv_id);

    let Ok(Some(worker)) = BotWorkerRunDb::get_by_conversation_id(pool, conv_id).await else {
        return;
    };
    if worker.status.is_terminal() {
        return;
    }

    let reset_at = payload
        .get("rateLimit")
        .and_then(|rl| rl.get("resetAt").or_else(|| rl.get("reset_at")))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            (Utc::now() + ChronoDuration::minutes(5)).to_rfc3339_opts(SecondsFormat::Secs, true)
        });
    let engine_id = payload
        .get("rateLimit")
        .and_then(|rl| rl.get("engineId").or_else(|| rl.get("engine_id")))
        .and_then(Value::as_str)
        .unwrap_or("agent");
    let reason = format!("usage limit reached on `{engine_id}`");

    match workers
        .handle_usage_limit_pause(&worker.id, &reset_at, Some(&reason))
        .await
    {
        Ok(_) => {
            pulse::notify_pulse_temporal();
        }
        Err(error) => {
            tracing::warn!(
                worker_run_id = %worker.id,
                conversation_id = %conv_id,
                %error,
                "failed to pause bot worker on usage limit event"
            );
        }
    }
}

async fn emit_bot_changed_for_coordinator_conversation(
    pool: &SqlitePool,
    events: &HostEventBus,
    conversation_id: Uuid,
) {
    let conv_id_str = conversation_id.to_string();
    let row = sqlx::query(
        "SELECT v2_id FROM bot_v2_migration_state
         WHERE ((entity_kind = 'run' AND legacy_id LIKE 'coordinator_chat:%')
                OR entity_kind = 'bot')
           AND primary_conversation_id = ?
         LIMIT 1",
    )
    .bind(&conv_id_str)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    if let Some(row) = row
        && let Ok(bot_id) = row.try_get::<String, _>("v2_id")
        && !bot_id.trim().is_empty()
    {
        events.emit(BOT_V2_HOST_EVENT, &BotHostEvent::BotChanged { bot_id });
    }
}

async fn queued_slot_matches_after_turn_event(
    pool: &SqlitePool,
    slot: &ActiveGroupTurnSlot,
    event_turn_id: Uuid,
) -> bool {
    if !slot.allows_turn_id(event_turn_id) {
        return false;
    }
    if slot.turn_id.is_some() {
        return true;
    }
    let Some(input_id) = slot.queued_input_id else {
        return true;
    };
    let row = sqlx::query(
        "SELECT turn_id FROM conversation_inputs
         WHERE id = ? AND conversation_id = ?",
    )
    .bind(input_id)
    .bind(slot.conversation_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    match row {
        Some(record) => {
            let bound_turn_id = record.try_get::<Option<Uuid>, _>("turn_id").ok().flatten();
            if let Some(bound) = bound_turn_id {
                bound == event_turn_id
            } else {
                // Input has not been dispatched into a real turn yet. Any real turn in
                // `conversation_turns` (such as an older in-flight turn or an earlier queued
                // turn) MUST be rejected so Message 2 never consumes Message 1's completion.
                let is_real_turn: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE id = ? AND conversation_id = ?)",
                )
                .bind(event_turn_id)
                .bind(slot.conversation_id)
                .fetch_one(pool)
                .await
                .unwrap_or(true);
                !is_real_turn
            }
        }
        None => true,
    }
}

fn turn_id_contradicts(candidate_id: &str, expected_turn_id: &str) -> bool {
    let trimmed = candidate_id.trim();
    if trimmed.is_empty() || trimmed == expected_turn_id || trimmed.contains(expected_turn_id) {
        return false;
    }
    let prefix = trimmed.split(':').next().unwrap_or(trimmed);
    Uuid::parse_str(prefix).is_ok_and(|parsed| parsed.to_string() != expected_turn_id)
}

async fn extract_assistant_reply_for_turn(
    pool: &SqlitePool,
    conversation_id: Uuid,
    turn_id: Uuid,
) -> Option<String> {
    let rows = sqlx::query(
        "SELECT row_id, row_json FROM conversation_timeline_rows
         WHERE conversation_id = ?
           AND deleted_sequence IS NULL
         ORDER BY sort_index DESC
         LIMIT 32",
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
    .ok()?;

    let turn_id_str = turn_id.to_string();
    let parsed_rows: Vec<(String, MessageTurn)> = rows
        .into_iter()
        .filter_map(|row| {
            let raw = row.try_get::<String, _>("row_json").ok()?;
            let row_id = row.try_get::<String, _>("row_id").unwrap_or_default();
            let timeline_row = serde_json::from_str::<TimelineRow>(&raw).ok()?;
            match timeline_row.row {
                ConversationTimelineRow::MessageTurn { turn, .. } => Some((row_id, turn)),
                _ => None,
            }
        })
        .collect();

    let extract_text = |turn: &MessageTurn| -> Option<String> {
        let text_parts: Vec<&str> = turn
            .blocks
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    }
                }
                _ => None,
            })
            .collect();
        if text_parts.is_empty() {
            return None;
        }
        let joined = text_parts.join("\n");
        Some(if joined.chars().count() > GROUP_REPLY_EXTRACT_MAX_CHARS {
            short_prefix(&joined, GROUP_REPLY_EXTRACT_MAX_CHARS)
        } else {
            joined
        })
    };

    // Pass 1: exact `turn_id` match on an Assistant row.
    let mut saw_exact_assistant_row = false;
    for (row_id, turn) in &parsed_rows {
        if turn.role != TurnRole::Assistant {
            continue;
        }
        if turn.id == turn_id_str
            || row_id == &turn_id_str
            || row_id.contains(&turn_id_str)
            || turn.id.contains(&turn_id_str)
        {
            saw_exact_assistant_row = true;
            if let Some(clipped) = extract_text(turn) {
                return Some(clipped);
            }
        }
    }
    if saw_exact_assistant_row {
        // The exact turn existed as a tool-only / empty assistant row; do not fall back.
        return None;
    }

    // Pass 2: bounded fallback strictly before crossing any `TurnRole::User` boundary.
    for (row_id, turn) in &parsed_rows {
        if turn.role == TurnRole::User {
            break;
        }
        if turn.role != TurnRole::Assistant {
            continue;
        }
        if turn_id_contradicts(&turn.id, &turn_id_str)
            || turn_id_contradicts(row_id, &turn_id_str)
        {
            continue;
        }
        if let Some(clipped) = extract_text(turn) {
            return Some(clipped);
        }
    }
    None
}

async fn extract_latest_conversation_message_preview(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Option<(String, String)> {
    extract_latest_conversation_message_preview_with_limit(
        pool,
        conversation_id,
        LAST_MESSAGE_PREVIEW_MAX_CHARS,
    )
    .await
}

async fn extract_latest_conversation_message_preview_with_limit(
    pool: &SqlitePool,
    conversation_id: Uuid,
    max_chars: usize,
) -> Option<(String, String)> {
    let rows = sqlx::query(
        "SELECT row_json FROM conversation_timeline_rows
         WHERE conversation_id = ?
           AND deleted_sequence IS NULL
         ORDER BY sort_index DESC
         LIMIT 24",
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
    .ok()?;

    for row in rows {
        let Ok(raw) = row.try_get::<String, _>("row_json") else {
            continue;
        };
        let Ok(timeline_row) = serde_json::from_str::<TimelineRow>(&raw) else {
            continue;
        };
        let ConversationTimelineRow::MessageTurn { turn, .. } = timeline_row.row else {
            continue;
        };
        if turn.role == TurnRole::System {
            continue;
        }
        let text_parts: Vec<&str> = turn
            .blocks
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    }
                }
                _ => None,
            })
            .collect();
        if text_parts.is_empty() {
            continue;
        }
        let joined = text_parts.join(" ");
        if turn.role == TurnRole::User && is_hidden_internal_user_prompt(&joined) {
            continue;
        }
        if let Some(preview) = format_single_line_preview(&joined, max_chars) {
            let timestamp = turn
                .completed_at
                .unwrap_or(turn.timestamp)
                .to_rfc3339_opts(SecondsFormat::Millis, true);
            return Some((preview, timestamp));
        }
    }
    None
}

async fn extract_latest_conversation_summary(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Option<String> {
    extract_latest_conversation_message_preview_with_limit(pool, conversation_id, 500)
        .await
        .map(|(preview, _)| preview)
}

async fn reconcile_parent_item_after_worker_settlement(
    workers: &Arc<DefaultBotWorkerOrchestrator>,
    items: &Arc<SqliteBotItemService>,
    item_id: &str,
    last_summary_or_err: Option<String>,
) -> Option<BotItemStatus> {
    let Ok(all_workers) = workers.list_item_workers(item_id).await else {
        return None;
    };
    if all_workers.is_empty() || all_workers.iter().any(|w| !w.status.is_terminal()) {
        return items.get_item(item_id).await.ok().map(|item| item.status);
    }

    let any_failed = all_workers
        .iter()
        .any(|w| w.status == BotWorkerStatus::Failed);
    let all_cancelled = all_workers
        .iter()
        .all(|w| w.status == BotWorkerStatus::Cancelled);
    let needs_attention = any_failed || all_cancelled;

    for attempt in 0..ITEM_RECONCILE_RETRY_ATTEMPTS {
        let Ok(item) = items.get_item(item_id).await else {
            return None;
        };
        if !matches!(item.status, BotItemStatus::Working | BotItemStatus::Waiting) {
            return Some(item.status);
        }
        let target_status = if needs_attention {
            BotItemStatus::NeedsYou
        } else {
            BotItemStatus::Done
        };
        let req = if needs_attention {
            let fallback_reason = if any_failed {
                "worker execution failed"
            } else {
                "worker execution cancelled"
            };
            UpdateBotItemRequest {
                item_id: item.id.clone(),
                expected_version: item.version,
                title: None,
                summary: None,
                status: Some(target_status),
                priority: None,
                needs_you_reason: Some(Some(
                    last_summary_or_err
                        .clone()
                        .unwrap_or_else(|| fallback_reason.to_string()),
                )),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            }
        } else {
            UpdateBotItemRequest {
                item_id: item.id.clone(),
                expected_version: item.version,
                title: None,
                summary: last_summary_or_err.clone(),
                status: Some(target_status),
                priority: None,
                needs_you_reason: Some(None),
                needs_you_payload: Some(None),
                waiting_until: Some(None),
                waiting_event_topic: Some(None),
            }
        };

        match items.update_item(req).await {
            Ok(updated) => return Some(updated.status),
            Err(BotError::OptimisticLockConflict { .. })
                if attempt + 1 < ITEM_RECONCILE_RETRY_ATTEMPTS =>
            {
                continue;
            }
            Err(error) => {
                tracing::warn!(
                    item_id = %item_id,
                    %error,
                    "failed to reconcile parent bot_item status after worker settlement"
                );
                return Some(item.status);
            }
        }
    }
    None
}

fn resolve_bot_v2_roots(data_dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let bots_root = bots_root_for_data_dir(data_dir);
    if cfg!(test) {
        return (bots_root, data_dir.join("groups"), data_dir.join("spaces"));
    }
    let groups_root = default_groups_root();
    let legacy_spaces_root =
        default_legacy_spaces_root().unwrap_or_else(|_| data_dir.join("spaces"));
    (bots_root, groups_root, legacy_spaces_root)
}

async fn open_credential_vault() -> Arc<dyn CredentialVault> {
    if cfg!(test) {
        return Arc::new(MemoryVault::new());
    }
    let vault_path = default_vault_path();
    match PlatformCredentialVault::open_with_path(vault_path.clone()).await {
        Ok(vault) => Arc::new(vault),
        Err(error) => {
            tracing::warn!(
                %error,
                vault_path = %vault_path.display(),
                "failed to open PlatformCredentialVault; falling back to persistent keyfile on canonical vault path"
            );
            open_canonical_vault_fallback(vault_path)
        }
    }
}

fn open_credential_vault_sync() -> Arc<dyn CredentialVault> {
    if cfg!(test) {
        return Arc::new(MemoryVault::new());
    }
    open_canonical_vault_fallback(default_vault_path())
}

fn open_canonical_vault_fallback(vault_path: PathBuf) -> Arc<dyn CredentialVault> {
    match PlatformCredentialVault::open_fallback_sync(vault_path.clone()) {
        Ok(vault) => Arc::new(vault),
        Err(error) => {
            tracing::warn!(
                %error,
                vault_path = %vault_path.display(),
                "failed to open persistent keyfile fallback; using deterministic host key on canonical vault path"
            );
            Arc::new(EncryptedFileVault::new(vault_path, derive_host_key()))
        }
    }
}

fn spawn_bot_event_bridge(
    mut rx: broadcast::Receiver<BotHostEvent>,
    events: Arc<HostEventBus>,
    connectors: Arc<DefaultBotConnectorService>,
) -> Option<JoinHandle<()>> {
    if tokio::runtime::Handle::try_current().is_err() {
        return None;
    }
    Some(tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if let BotHostEvent::BotHomeFileChanged {
                        ref bot_id,
                        ref relative_path,
                    } = event
                        && relative_path == CONNECTORS_FILE
                        && let Err(error) = connectors
                            .sync_connectors_file_to_db(ConnectorOwnerKind::Bot, bot_id)
                            .await
                    {
                        tracing::warn!(
                            bot_id = %bot_id,
                            %error,
                            "failed to sync connectors.json to sqlite after BotHomeWatcher event"
                        );
                    }
                    events.emit(BOT_V2_HOST_EVENT, &event);
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::debug!(
                        skipped,
                        "bot v2 host event bridge lagged; continuing with latest events"
                    );
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    }))
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Arc;

    use application::{CommandRegistry, SqliteConversationRepository};
    use bots::items::InMemoryWorkerExecutionAdapter;
    use tempfile::TempDir;

    use super::*;
    use crate::{HeadlessServer, ServerBootstrapConfig, ServerToken};

    pub struct BotHostTestHarness {
        pub _temp: TempDir,
        pub commands: CommandRegistry<SqliteConversationRepository>,
        pub events: Arc<HostEventBus>,
        pub bots: BotRuntime,
        pub token: ServerToken,
        pub server: HeadlessServer,
    }

    pub async fn build_bot_host_test_harness() -> BotHostTestHarness {
        let temp = TempDir::new().expect("create temp dir for bot host tests");
        let data_dir = temp.path().to_path_buf();
        let token = crate::issue_host_token();
        let mut config = ServerBootstrapConfig::new(data_dir).with_token(token.clone());
        config.server.listen_addr = "127.0.0.1:0".parse().expect("parse loopback addr");
        config.bot_worker_adapter_override = Some(Arc::new(InMemoryWorkerExecutionAdapter::new()));
        let server = HeadlessServer::bootstrap(config)
            .await
            .expect("bootstrap headless server for bot host tests");

        let commands = server.runtime().commands().clone();
        let events = server.runtime().events().clone();
        let bots = server.bots().clone();

        BotHostTestHarness {
            _temp: temp,
            commands,
            events,
            bots,
            token,
            server,
        }
    }

    #[test]
    fn parse_worker_agent_id_rejects_unknown_explicit_agent_and_defaults_when_empty() {
        let default_agent = parse_worker_agent_id("").expect("empty defaults to claude_code");
        assert_eq!(default_agent.as_str(), "claude_code");

        let valid = parse_worker_agent_id("codex").expect("valid explicit agent");
        assert_eq!(valid.as_str(), "codex");

        let uppercase =
            parse_worker_agent_id("CLAUDE_CODE").expect("uppercase legacy agent id normalizes");
        assert_eq!(uppercase.as_str(), "claude_code");

        let err = parse_worker_agent_id("not a valid agent id!!!")
            .expect_err("invalid explicit agent must error");
        assert!(matches!(err, BotError::InvalidInput(_)));
    }

    #[test]
    fn short_prefix_is_utf8_safe_for_multibyte_ids() {
        let chinese = "测试机器人名称超过八个字";
        assert_eq!(short_prefix(chinese, 8), "测试机器人名称超");
    }

    #[test]
    fn format_single_line_preview_collapses_whitespace_and_truncates_utf8() {
        assert_eq!(format_single_line_preview("   \n\t  ", 20), None);
        assert_eq!(
            format_single_line_preview("第一行\n\n  第二行\t测试", 20),
            Some("第一行 第二行 测试".to_string())
        );
        assert_eq!(
            format_single_line_preview("一二三四五六七八九十", 5),
            Some("一二三四五…".to_string())
        );
    }

    #[tokio::test]
    async fn bot_v2_list_enriches_last_message_preview_stably_across_session_switches() {
        use agents::{ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole};
        use application::Principal;
        use remote_protocol::OperationId;

        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();

        // Create bot with uppercase legacy defaultAgentId to verify case-insensitive session creation too
        let created = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "name": "Preview Bot",
                    "slug": "preview-bot",
                    "defaultAgentId": "CLAUDE_CODE",
                    "defaultModel": "claude-sonnet-4-5"
                }),
            )
            .await
            .expect("bot_v2.create");
        let bot_id = created.data["id"].as_str().expect("bot id").to_string();

        let ensured = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.chat_ensure",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.chat_ensure");
        let first_conv_id = Uuid::parse_str(
            ensured.data["conversationId"]
                .as_str()
                .expect("conversationId"),
        )
        .expect("valid uuid");

        let msg_ts = Utc::now() - chrono::Duration::minutes(10);
        let row = TimelineRow {
            row_id: "turn-preview-1".to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: "turn-preview-1".to_string(),
                    role: TurnRole::Assistant,
                    blocks: vec![ContentBlock::Text {
                        text: "最新的助手回复\n第二行内容".to_string(),
                    }],
                    timestamp: msg_ts,
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: Some(msg_ts),
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        let row_json = serde_json::to_string(&row).expect("serialize TimelineRow");
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, 1, ?, 1, ?)",
        )
        .bind(first_conv_id)
        .bind(&row.row_id)
        .bind(&row_json)
        .execute(&harness.bots.pool)
        .await
        .expect("insert timeline row");

        let listed = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.list",
                OperationId::new(),
                json!({}),
            )
            .await
            .expect("bot_v2.list");
        let entry = listed
            .data
            .as_array()
            .expect("bot list array")
            .iter()
            .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
            .expect("created bot present");
        assert_eq!(
            entry["lastMessagePreview"].as_str(),
            Some("最新的助手回复 第二行内容")
        );
        let initial_last_message_at = entry["lastMessageAt"]
            .as_str()
            .expect("initial lastMessageAt")
            .to_string();

        // Starting a new empty conversation with uppercase defaultAgentId succeeds AND keeps
        // lastMessagePreview / lastMessageAt anchored to the newest DM message across all sessions
        // so sidebar ordering stays stable instead of falling back to bot.updatedAt.
        let renewed = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.chat_new_session",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.chat_new_session");
        let second_conv_id = Uuid::parse_str(
            renewed.data["conversationId"]
                .as_str()
                .expect("second conversationId"),
        )
        .expect("valid second uuid");
        assert_ne!(second_conv_id, first_conv_id);

        let listed_after_new = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.list",
                OperationId::new(),
                json!({}),
            )
            .await
            .expect("bot_v2.list after new session");
        let entry_after_new = listed_after_new
            .data
            .as_array()
            .expect("bot list array")
            .iter()
            .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
            .expect("created bot present");
        assert_eq!(
            entry_after_new["lastMessagePreview"].as_str(),
            Some("最新的助手回复 第二行内容")
        );
        assert_eq!(
            entry_after_new["lastMessageAt"].as_str(),
            Some(initial_last_message_at.as_str())
        );

        // Append a newer message in the second session, then switch back to the older first session:
        // bot_v2.list must continue reporting the newest message across all sessions unchanged.
        let newer_ts = Utc::now();
        let newer_row = TimelineRow {
            row_id: "turn-preview-2".to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: "turn-preview-2".to_string(),
                    role: TurnRole::Assistant,
                    blocks: vec![ContentBlock::Text {
                        text: "第二个会话的最新消息".to_string(),
                    }],
                    timestamp: newer_ts,
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: Some(newer_ts),
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        let newer_row_json = serde_json::to_string(&newer_row).expect("serialize newer TimelineRow");
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, 1, ?, 1, ?)",
        )
        .bind(second_conv_id)
        .bind(&newer_row.row_id)
        .bind(&newer_row_json)
        .execute(&harness.bots.pool)
        .await
        .expect("insert newer timeline row");

        let listed_after_newer = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.list",
                OperationId::new(),
                json!({}),
            )
            .await
            .expect("bot_v2.list after newer msg");
        let entry_after_newer = listed_after_newer
            .data
            .as_array()
            .expect("bot list array")
            .iter()
            .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
            .expect("created bot present");
        let newer_last_message_at = entry_after_newer["lastMessageAt"]
            .as_str()
            .expect("newer lastMessageAt")
            .to_string();
        assert_eq!(
            entry_after_newer["lastMessagePreview"].as_str(),
            Some("第二个会话的最新消息")
        );
        assert!(newer_last_message_at > initial_last_message_at);

        harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.chat_switch_session",
                OperationId::new(),
                json!({
                    "botId": bot_id,
                    "conversationId": first_conv_id.to_string(),
                }),
            )
            .await
            .expect("bot_v2.chat_switch_session back to older session");

        let listed_after_switch = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.list",
                OperationId::new(),
                json!({}),
            )
            .await
            .expect("bot_v2.list after switch");
        let entry_after_switch = listed_after_switch
            .data
            .as_array()
            .expect("bot list array")
            .iter()
            .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
            .expect("created bot present");
        assert_eq!(
            entry_after_switch["lastMessagePreview"].as_str(),
            Some("第二个会话的最新消息")
        );
        assert_eq!(
            entry_after_switch["lastMessageAt"].as_str(),
            Some(newer_last_message_at.as_str())
        );
    }

    #[test]
    fn completion_wake_decision_honors_always_settled_only_and_silent_policies() {
        // Always wakes immediately even while sibling workers are still running.
        assert!(should_wake_coordinator_on_worker_settlement(
            BotWorkerCompletionWake::Always,
            false,
            false
        ));
        assert!(should_wake_coordinator_on_worker_settlement(
            BotWorkerCompletionWake::Always,
            true,
            false
        ));

        // SettledOnly (alias batch_only) waits until all sibling workers settle (unless NeedsYou).
        assert!(!should_wake_coordinator_on_worker_settlement(
            BotWorkerCompletionWake::SettledOnly,
            false,
            false
        ));
        assert!(should_wake_coordinator_on_worker_settlement(
            BotWorkerCompletionWake::SettledOnly,
            true,
            false
        ));
        assert!(should_wake_coordinator_on_worker_settlement(
            BotWorkerCompletionWake::SettledOnly,
            false,
            true
        ));

        // Silent suppresses automatic wake even when all workers settle, except on NeedsYou escalation.
        assert!(!should_wake_coordinator_on_worker_settlement(
            BotWorkerCompletionWake::Silent,
            false,
            false
        ));
        assert!(!should_wake_coordinator_on_worker_settlement(
            BotWorkerCompletionWake::Silent,
            true,
            false
        ));
        assert!(should_wake_coordinator_on_worker_settlement(
            BotWorkerCompletionWake::Silent,
            true,
            true
        ));
    }

    #[test]
    fn worker_settlement_wake_prompt_reports_settled_and_remaining_workers() {
        use api_types::bot_v2::{BotWorkerRunRecord, BotWorkerStatus, BotWorktreeStrategy};

        let make_worker = |id: &str, role: &str, status: BotWorkerStatus| BotWorkerRunRecord {
            id: id.to_string(),
            item_id: "item-42".to_string(),
            bot_id: "bot-1".to_string(),
            delegation_run_id: None,
            conversation_id: None,
            role_label: Some(role.to_string()),
            target_environment_id: None,
            target_project_id: None,
            worktree_strategy: BotWorktreeStrategy::NewWorktree,
            worktree_path: None,
            git_branch: None,
            agent_id: "claude_code".to_string(),
            model_id: None,
            status,
            progress_phase: None,
            result_summary: None,
            error_message: None,
            handed_over_at: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            finished_at: None,
        };

        let w1 = make_worker("w-1", "backend", BotWorkerStatus::Completed);
        let w2 = make_worker("w-2", "frontend", BotWorkerStatus::Running);

        let partial = build_worker_settlement_wake_prompt(
            &w1,
            true,
            Some("API ready"),
            &[w1.clone(), w2],
        );
        assert!(partial.contains("settled_workers: 1/2"));
        assert!(partial.contains("remaining_workers: 1 [w-2 (frontend: running)]"));
        assert!(partial.contains("while sibling workers continue running"));

        let w2_done = make_worker("w-2", "frontend", BotWorkerStatus::Completed);
        let complete = build_worker_settlement_wake_prompt(
            &w2_done,
            true,
            Some("UI ready"),
            &[w1, w2_done.clone()],
        );
        assert!(complete.contains("settled_workers: 2/2"));
        assert!(complete.contains("remaining_workers: 0 (all workers settled)"));
    }

    #[tokio::test]
    async fn worker_completion_wake_roundtrips_through_migration_state_persistence() {
        let harness = build_bot_host_test_harness().await;

        // Default fallback when nothing recorded is Always
        assert_eq!(
            load_worker_completion_wake(&harness.bots.pool, "wrk-unrecorded").await,
            BotWorkerCompletionWake::Always
        );

        harness
            .bots
            .record_worker_completion_wake("wrk-silent", BotWorkerCompletionWake::Silent)
            .await;
        assert_eq!(
            load_worker_completion_wake(&harness.bots.pool, "wrk-silent").await,
            BotWorkerCompletionWake::Silent
        );

        harness
            .bots
            .record_worker_completion_wake("wrk-batch", BotWorkerCompletionWake::SettledOnly)
            .await;
        assert_eq!(
            load_worker_completion_wake(&harness.bots.pool, "wrk-batch").await,
            BotWorkerCompletionWake::SettledOnly
        );
    }

    #[test]
    fn bootstrap_greeting_prompt_honors_dimo_ui_language_and_forbids_tool_calls() {
        assert_eq!(
            resolve_bot_greeting_language_tag(Some("zh-CN"), UiLanguage::En),
            Some("zh-CN")
        );
        assert_eq!(
            resolve_bot_greeting_language_tag(Some("zh_TW.UTF-8"), UiLanguage::En),
            Some("zh-TW")
        );
        assert_eq!(
            resolve_bot_greeting_language_tag(None, UiLanguage::ZhHans),
            Some("zh-CN")
        );
        assert_eq!(
            resolve_bot_greeting_language_tag(None, UiLanguage::Ja),
            Some("ja")
        );

        let bot = BotRecord {
            id: "bot-lang".to_string(),
            slug: "mina".to_string(),
            name: "Mina".to_string(),
            home_path: "/tmp/mina".to_string(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: Some(false),
            status: BotStatus::Active,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            last_message_preview: None,
            last_message_at: None,
        };

        let zh_prompt = build_bot_bootstrap_greeting_prompt_with_language(&bot, Some("zh-CN"));
        assert!(zh_prompt.contains("Do NOT call any tools, run commands, or read files"));
        assert!(zh_prompt.contains("Simplified Chinese (简体中文)"));

        let en_prompt = build_bot_bootstrap_greeting_prompt_with_language(&bot, Some("en"));
        assert!(en_prompt.contains("Write your entire greeting in English"));
    }

    #[tokio::test]
    async fn bootstrap_greeting_prompt_uses_private_tags_and_preview_extractor_skips_it() {
        use agents::{ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole};
        use api_types::bot_v2::CreateBotRequest;

        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Nova".to_string(),
                slug: Some("nova".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        let prompt = build_bot_bootstrap_greeting_prompt(&bot);
        assert!(prompt.starts_with(BOOTSTRAP_GREETING_PREFIX));
        assert!(prompt.ends_with(BOOTSTRAP_GREETING_SUFFIX));
        assert!(prompt.contains("Nova"));
        assert!(prompt.contains("SOUL.md"));

        let ensured = harness
            .bots
            .ensure_bot_chat(&bot.id)
            .await
            .expect("ensure bot chat");
        let conv_id = Uuid::parse_str(&ensured.conversation_id).expect("valid conversation uuid");
        let now = Utc::now();

        let bootstrap_user_row = TimelineRow {
            row_id: "turn-boot-user".to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: "turn-boot-user".to_string(),
                    role: TurnRole::User,
                    blocks: vec![ContentBlock::Text { text: prompt }],
                    timestamp: now,
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: Some(now),
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        let row_json = serde_json::to_string(&bootstrap_user_row).expect("serialize row");
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, 1, ?, 1, ?)",
        )
        .bind(conv_id)
        .bind(&bootstrap_user_row.row_id)
        .bind(&row_json)
        .execute(&harness.bots.pool)
        .await
        .expect("insert bootstrap user row");

        // Synthetic <dimo-private-bootstrap> user message alone must not appear as preview
        assert_eq!(
            extract_latest_conversation_message_preview(&harness.bots.pool, conv_id).await,
            None
        );

        let greeting_row = TimelineRow {
            row_id: "turn-boot-assistant".to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: "turn-boot-assistant".to_string(),
                    role: TurnRole::Assistant,
                    blocks: vec![ContentBlock::Text {
                        text: "Hi! I'm Nova. What should we tackle first?".to_string(),
                    }],
                    timestamp: now,
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: Some(now),
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        let greeting_json = serde_json::to_string(&greeting_row).expect("serialize greeting");
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, 2, ?, 1, ?)",
        )
        .bind(conv_id)
        .bind(&greeting_row.row_id)
        .bind(&greeting_json)
        .execute(&harness.bots.pool)
        .await
        .expect("insert greeting row");

        let preview =
            extract_latest_conversation_message_preview(&harness.bots.pool, conv_id).await;
        assert_eq!(
            preview.map(|(text, _)| text),
            Some("Hi! I'm Nova. What should we tackle first?".to_string())
        );
    }

    #[tokio::test]
    async fn group_conversation_is_isolated_from_bot_dm_and_excluded_from_dm_sessions() {
        use api_types::bot_v2::CreateBotRequest;
        use bots::group::CreateGroupSpaceV2Input;

        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Iso Bot".to_string(),
                slug: Some("iso-bot".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        let group = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Iso Squad".to_string(),
                slug: Some("iso-squad".to_string()),
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                tag_hue: None,
                charter_markdown: None,
                members: vec![],
            })
            .await
            .expect("create group");

        let dm_conv = harness
            .bots
            .ensure_bot_chat(&bot.id)
            .await
            .expect("ensure DM chat");
        let group_conv_first = harness
            .bots
            .ensure_bot_group_chat(&group.group.id, &bot.id)
            .await
            .expect("ensure group chat");
        let group_conv_second = harness
            .bots
            .ensure_bot_group_chat(&group.group.id, &bot.id)
            .await
            .expect("ensure group chat idempotent");

        assert_ne!(
            dm_conv.conversation_id, group_conv_first.conversation_id,
            "group conversation must be strictly isolated from 1-on-1 DM conversation"
        );
        assert_eq!(
            group_conv_first.conversation_id, group_conv_second.conversation_id,
            "ensure_bot_group_chat must be idempotent per (group_id, bot_id)"
        );

        let expected_key = format!("{GROUP_CHAT_CONV_KEY_PREFIX}{}:{}", group.group.id, bot.id);
        let mapping =
            get_migration_mapping(&harness.bots.pool, MigrationEntityKind::Run, &expected_key)
                .await
                .expect("query migration mapping")
                .expect("group_chat_conv mapping persisted");
        assert_eq!(
            mapping.primary_conversation_id.as_deref(),
            Some(group_conv_first.conversation_id.as_str())
        );

        let dm_sessions = harness
            .bots
            .list_bot_chat_sessions(&bot.id)
            .await
            .expect("list DM sessions");
        assert_eq!(dm_sessions.len(), 1);
        assert_eq!(dm_sessions[0].conversation_id, dm_conv.conversation_id);
        assert!(
            dm_sessions
                .iter()
                .all(|s| s.conversation_id != group_conv_first.conversation_id),
            "DM session list must never leak isolated group conversations"
        );
    }

    #[tokio::test]
    async fn sequential_group_round_dispatches_single_seat_advances_on_pass_and_handoff() {
        use agents::{ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole};
        use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
        use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

        let harness = build_bot_host_test_harness().await;

        let alpha = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Alpha".to_string(),
                slug: Some("alpha".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create alpha");
        let beta = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Beta".to_string(),
                slug: Some("beta".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create beta");
        let boss = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Boss".to_string(),
                slug: Some("boss".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create boss");

        let detail = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Seq Squad".to_string(),
                slug: Some("seq-squad".to_string()),
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                tag_hue: None,
                charter_markdown: Some("# Charter\nBe concise.".to_string()),
                members: vec![
                    GroupMemberAssignment {
                        bot_id: alpha.id.clone(),
                        role: GroupMemberRole::Member,
                    },
                    GroupMemberAssignment {
                        bot_id: beta.id.clone(),
                        role: GroupMemberRole::Member,
                    },
                    GroupMemberAssignment {
                        bot_id: boss.id.clone(),
                        role: GroupMemberRole::Supervisor,
                    },
                ],
            })
            .await
            .expect("create group");
        let group_id = detail.group.id.clone();

        // Pre-verify DM conversations remain untouched throughout the group round
        let alpha_dm = harness.bots.ensure_bot_chat(&alpha.id).await.expect("alpha dm");
        let beta_dm = harness.bots.ensure_bot_chat(&beta.id).await.expect("beta dm");

        // 1. Broadcast `@all`: must dispatch ONLY the first active seat initially (NOT all 3 concurrently!)
        let sent = harness
            .bots
            .send_group_chat_message(&group_id, "@all please triage", Some("Tester"))
            .await
            .expect("send_group_chat_message");
        assert_eq!(sent.routed_bot_ids.len(), 3);
        assert_eq!(
            sent.dispatched_turns.len(),
            1,
            "sequential scheduler must dispatch ONLY the first active seat initially"
        );
        let first_turn = &sent.dispatched_turns[0];
        assert_ne!(
            first_turn.conversation_id, alpha_dm.conversation_id,
            "group turn must use isolated group conversation, not alpha DM"
        );
        assert_ne!(
            first_turn.conversation_id, beta_dm.conversation_id,
            "group turn must use isolated group conversation, not beta DM"
        );

        // Verify persisted round_robin_cursor reloads even after clearing in-memory cache
        let persisted_cursor = harness.bots.load_group_round_robin_cursor(&group_id).await;
        if let Ok(mut map) = harness.bots.group_round_cursors.lock() {
            map.clear();
        }
        assert_eq!(
            harness.bots.load_group_round_robin_cursor(&group_id).await,
            persisted_cursor
        );

        let helper_insert_reply = |pool: SqlitePool, conv_id: Uuid, turn_id: Uuid, sort_idx: i64, text: String| async move {
            let now = Utc::now();
            let row = TimelineRow {
                row_id: turn_id.to_string(),
                revision: 1,
                row: ConversationTimelineRow::MessageTurn {
                    turn: MessageTurn {
                        id: turn_id.to_string(),
                        role: TurnRole::Assistant,
                        blocks: vec![ContentBlock::Text { text }],
                        timestamp: now,
                        usage: None,
                        duration_ms: None,
                        model: None,
                        completed_at: Some(now),
                        agent_message_id: None,
                    },
                    phase: "completed".to_string(),
                    fork_point_status: None,
                },
            };
            let row_json = serde_json::to_string(&row).expect("serialize reply row");
            sqlx::query(
                "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
                 VALUES (?, ?, ?, 1, ?)",
            )
            .bind(conv_id)
            .bind(sort_idx)
            .bind(&row.row_id)
            .bind(&row_json)
            .execute(&pool)
            .await
            .expect("insert assistant reply row");
        };

        // 2. Seat 0 replies `[PASS]` -> scheduler advances cleanly to seat 1
        let active_slot_0 = harness
            .bots
            .active_group_rounds
            .read()
            .await
            .get(&group_id)
            .and_then(|s| s.active_slot.clone())
            .expect("active slot 0");
        let turn_0_id = active_slot_0.turn_id.unwrap_or_else(Uuid::new_v4);
        helper_insert_reply(
            harness.bots.pool.clone(),
            active_slot_0.conversation_id,
            turn_0_id,
            100,
            "[PASS]".to_string(),
        )
        .await;
        harness
            .bots
            .handle_group_round_after_turn_event(&AfterTurnEvent {
                conversation_id: active_slot_0.conversation_id,
                turn_id: turn_0_id,
                status: "completed".to_string(),
                stop_reason: None,
                error_message: None,
            })
            .await;

        let messages_after_seat_0 = harness
            .bots
            .list_group_chat_messages(&group_id, Some(10))
            .await
            .expect("list group messages");
        assert_eq!(messages_after_seat_0.len(), 1);
        assert_eq!(
            messages_after_seat_0[0].dispatched_turns.len(),
            2,
            "persisted GroupMessageRecord must record seat 1 after seat 0 [PASS]"
        );

        // 3. Seat 1 replies with substantive content -> advances to seat 2 (and records prior reply)
        let active_slot_1 = harness
            .bots
            .active_group_rounds
            .read()
            .await
            .get(&group_id)
            .and_then(|s| s.active_slot.clone())
            .expect("active slot 1");
        assert_ne!(active_slot_1.bot_id, active_slot_0.bot_id);
        let turn_1_id = active_slot_1.turn_id.unwrap_or_else(Uuid::new_v4);
        helper_insert_reply(
            harness.bots.pool.clone(),
            active_slot_1.conversation_id,
            turn_1_id,
            101,
            "Investigated logs; handing over to next seat.".to_string(),
        )
        .await;
        harness
            .bots
            .handle_group_round_after_turn_event(&AfterTurnEvent {
                conversation_id: active_slot_1.conversation_id,
                turn_id: turn_1_id,
                status: "completed".to_string(),
                stop_reason: None,
                error_message: None,
            })
            .await;

        let messages_after_seat_1 = harness
            .bots
            .list_group_chat_messages(&group_id, Some(10))
            .await
            .expect("list group messages");
        assert_eq!(messages_after_seat_1[0].dispatched_turns.len(), 3);

        // 4. Seat 2 replies with `@alpha` handoff -> starts NextRoundStarted targeting alpha
        let active_slot_2 = harness
            .bots
            .active_group_rounds
            .read()
            .await
            .get(&group_id)
            .and_then(|s| s.active_slot.clone())
            .expect("active slot 2");
        let turn_2_id = active_slot_2.turn_id.unwrap_or_else(Uuid::new_v4);
        helper_insert_reply(
            harness.bots.pool.clone(),
            active_slot_2.conversation_id,
            turn_2_id,
            102,
            "Please double-check @alpha".to_string(),
        )
        .await;
        harness
            .bots
            .handle_group_round_after_turn_event(&AfterTurnEvent {
                conversation_id: active_slot_2.conversation_id,
                turn_id: turn_2_id,
                status: "completed".to_string(),
                stop_reason: None,
                error_message: None,
            })
            .await;

        let active_slot_3 = harness
            .bots
            .active_group_rounds
            .read()
            .await
            .get(&group_id)
            .and_then(|s| s.active_slot.clone())
            .expect("handoff active slot 3");
        assert_eq!(
            active_slot_3.bot_id, alpha.id,
            "bot-to-bot @alpha mention must start NextRoundStarted targeting alpha"
        );
        assert_eq!(active_slot_3.round_number, 2);

        // 5. Alpha finishes with no @mentions -> round completes and active state is cleaned up
        let turn_3_id = active_slot_3.turn_id.unwrap_or_else(Uuid::new_v4);
        helper_insert_reply(
            harness.bots.pool.clone(),
            active_slot_3.conversation_id,
            turn_3_id,
            103,
            "Verified and resolved.".to_string(),
        )
        .await;
        harness
            .bots
            .handle_group_round_after_turn_event(&AfterTurnEvent {
                conversation_id: active_slot_3.conversation_id,
                turn_id: turn_3_id,
                status: "completed".to_string(),
                stop_reason: None,
                error_message: None,
            })
            .await;

        assert!(
            !harness
                .bots
                .active_group_rounds
                .read()
                .await
                .contains_key(&group_id),
            "completed group round must be cleaned up from active_group_rounds"
        );
    }

    #[tokio::test]
    async fn sequential_group_round_enforces_chain_limit_and_escalates_to_supervisor() {
        use agents::{ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole};
        use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
        use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

        let harness = build_bot_host_test_harness().await;

        let alpha = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Alpha".to_string(),
                slug: Some("alpha".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create alpha");
        let beta = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Beta".to_string(),
                slug: Some("beta".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create beta");
        let boss = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Boss".to_string(),
                slug: Some("boss".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create boss");

        let detail = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Chain Squad".to_string(),
                slug: Some("chain-squad".to_string()),
                governance_mode: GroupGovernanceMode::SupervisorLed,
                tag_hue: None,
                charter_markdown: None,
                members: vec![
                    GroupMemberAssignment {
                        bot_id: alpha.id.clone(),
                        role: GroupMemberRole::Member,
                    },
                    GroupMemberAssignment {
                        bot_id: beta.id.clone(),
                        role: GroupMemberRole::Member,
                    },
                    GroupMemberAssignment {
                        bot_id: boss.id.clone(),
                        role: GroupMemberRole::Supervisor,
                    },
                ],
            })
            .await
            .expect("create group");
        let group_id = detail.group.id.clone();

        // Start directly on `@alpha`, then ping-pong `@beta` <-> `@alpha` until chain_limit triggers escalation to Boss
        harness
            .bots
            .send_group_chat_message(&group_id, "@alpha start ping-pong", Some("Tester"))
            .await
            .expect("send initial mention");

        let mut escalated_to_boss = false;
        for step in 0..8_i64 {
            let slot = harness
                .bots
                .active_group_rounds
                .read()
                .await
                .get(&group_id)
                .and_then(|s| s.active_slot.clone())
                .expect("active slot during chain");

            if slot.bot_id == boss.id {
                escalated_to_boss = true;
                // Boss closes out the escalated round cleanly
                let turn_id = slot.turn_id.unwrap_or_else(Uuid::new_v4);
                let now = Utc::now();
                let row = TimelineRow {
                    row_id: turn_id.to_string(),
                    revision: 1,
                    row: ConversationTimelineRow::MessageTurn {
                        turn: MessageTurn {
                            id: turn_id.to_string(),
                            role: TurnRole::Assistant,
                            blocks: vec![ContentBlock::Text {
                                text: "Supervisor decision: stop ping-pong and ship.".to_string(),
                            }],
                            timestamp: now,
                            usage: None,
                            duration_ms: None,
                            model: None,
                            completed_at: Some(now),
                            agent_message_id: None,
                        },
                        phase: "completed".to_string(),
                        fork_point_status: None,
                    },
                };
                sqlx::query(
                    "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
                     VALUES (?, ?, ?, 1, ?)",
                )
                .bind(slot.conversation_id)
                .bind(200 + step)
                .bind(&row.row_id)
                .bind(serde_json::to_string(&row).expect("serialize row"))
                .execute(&harness.bots.pool)
                .await
                .expect("insert boss reply");

                harness
                    .bots
                    .handle_group_round_after_turn_event(&AfterTurnEvent {
                        conversation_id: slot.conversation_id,
                        turn_id,
                        status: "completed".to_string(),
                        stop_reason: None,
                        error_message: None,
                    })
                    .await;
                break;
            }

            let handoff_reply = if slot.bot_id == alpha.id {
                "Your turn @beta"
            } else {
                "Back to you @alpha"
            };
            let turn_id = slot.turn_id.unwrap_or_else(Uuid::new_v4);
            let now = Utc::now();
            let row = TimelineRow {
                row_id: turn_id.to_string(),
                revision: 1,
                row: ConversationTimelineRow::MessageTurn {
                    turn: MessageTurn {
                        id: turn_id.to_string(),
                        role: TurnRole::Assistant,
                        blocks: vec![ContentBlock::Text {
                            text: handoff_reply.to_string(),
                        }],
                        timestamp: now,
                        usage: None,
                        duration_ms: None,
                        model: None,
                        completed_at: Some(now),
                        agent_message_id: None,
                    },
                    phase: "completed".to_string(),
                    fork_point_status: None,
                },
            };
            sqlx::query(
                "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
                 VALUES (?, ?, ?, 1, ?)",
            )
            .bind(slot.conversation_id)
            .bind(200 + step)
            .bind(&row.row_id)
            .bind(serde_json::to_string(&row).expect("serialize row"))
            .execute(&harness.bots.pool)
            .await
            .expect("insert handoff reply");

            harness
                .bots
                .handle_group_round_after_turn_event(&AfterTurnEvent {
                    conversation_id: slot.conversation_id,
                    turn_id,
                    status: "completed".to_string(),
                    stop_reason: None,
                    error_message: None,
                })
                .await;
        }

        assert!(
            escalated_to_boss,
            "ping-pong @mention chain must hit chain_limit and escalate to Supervisor Boss"
        );
        assert!(
            !harness
                .bots
                .active_group_rounds
                .read()
                .await
                .contains_key(&group_id),
            "escalated round must clean up after supervisor concludes"
        );
    }

    #[tokio::test]
    async fn switch_bot_chat_session_rejects_cross_bot_and_group_sessions_and_allows_own() {
        use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
        use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

        let harness = build_bot_host_test_harness().await;

        let bot_a = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Bot Alpha".to_string(),
                slug: Some("bot-alpha-own".to_string()),
                avatar_json: None,
                default_agent_id: None,
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: None,
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot_a");

        let bot_b = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Bot Beta".to_string(),
                slug: Some("bot-beta-own".to_string()),
                avatar_json: None,
                default_agent_id: None,
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: None,
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot_b");

        let a_dm_1 = harness
            .bots
            .ensure_bot_chat(&bot_a.id)
            .await
            .expect("ensure bot_a dm 1");
        let a_dm_2 = harness
            .bots
            .new_bot_chat_session(&bot_a.id)
            .await
            .expect("new bot_a dm 2");
        assert_ne!(a_dm_1.conversation_id, a_dm_2.conversation_id);

        let b_dm = harness
            .bots
            .ensure_bot_chat(&bot_b.id)
            .await
            .expect("ensure bot_b dm");

        let group = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Ownership Group".to_string(),
                slug: None,
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                tag_hue: None,
                charter_markdown: None,
                members: vec![GroupMemberAssignment {
                    bot_id: bot_a.id.clone(),
                    role: GroupMemberRole::Member,
                }],
            })
            .await
            .expect("create group");
        let a_group_conv = harness
            .bots
            .ensure_bot_group_chat(&group.group.id, &bot_a.id)
            .await
            .expect("ensure bot_a group chat");

        // 1. Cross-bot switch must be rejected.
        let cross_err = harness
            .bots
            .switch_bot_chat_session(&bot_a.id, &b_dm.conversation_id)
            .await
            .expect_err("switching bot_a to bot_b DM must fail");
        assert!(
            matches!(cross_err, BotError::InvalidInput(_)),
            "expected InvalidInput for cross-bot switch, got {cross_err:?}"
        );

        // 2. Switching DM to a group chat conversation must be rejected.
        let group_err = harness
            .bots
            .switch_bot_chat_session(&bot_a.id, &a_group_conv.conversation_id)
            .await
            .expect_err("switching bot_a DM to group conversation must fail");
        assert!(
            matches!(group_err, BotError::InvalidInput(_)),
            "expected InvalidInput for group conversation switch, got {group_err:?}"
        );

        // 3. Switching back to bot_a's own earlier DM session must succeed.
        let switched = harness
            .bots
            .switch_bot_chat_session(&bot_a.id, &a_dm_1.conversation_id)
            .await
            .expect("switching back to own DM session must succeed");
        assert_eq!(switched.conversation_id, a_dm_1.conversation_id);
    }

    #[tokio::test]
    async fn inspect_conversation_returns_pending_permission_and_pending_question_ids() {
        use agents::conversation::ConversationQuestionRequest;
        use api_types::bot_v2::CreateBotRequest;

        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Inspector Bot".to_string(),
                slug: Some("inspector-bot".to_string()),
                avatar_json: None,
                default_agent_id: None,
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: None,
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        let chat = harness
            .bots
            .ensure_bot_chat(&bot.id)
            .await
            .expect("ensure chat session");
        let conv_uuid = Uuid::parse_str(&chat.conversation_id).expect("parse conv uuid");
        let turn_id = Uuid::new_v4();

        // Insert blocked turn + pending permission in conversation_permissions.
        sqlx::query(
            "INSERT INTO conversation_turns (id, conversation_id, ordinal, role, status)
             VALUES (?, ?, 1, 'user_prompt', 'blocked')",
        )
        .bind(turn_id)
        .bind(conv_uuid)
        .execute(&harness.bots.pool)
        .await
        .expect("insert blocked turn");

        let perm_row_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO conversation_permissions
                (id, conversation_id, turn_id, permission_id, title, details_json, options_json, status)
             VALUES (?, ?, ?, ?, ?, ?, ?, 'pending')",
        )
        .bind(perm_row_id)
        .bind(conv_uuid)
        .bind(turn_id)
        .bind("perm_exec_shell_42")
        .bind("Allow shell command")
        .bind(
            json!({
                "toolName": "bash_exec",
                "reason": "Need to run cargo check"
            })
            .to_string(),
        )
        .bind(json!(["allow_once", "deny"]).to_string())
        .execute(&harness.bots.pool)
        .await
        .expect("insert pending permission");

        // Insert pending QuestionRequest side row in conversation_timeline_rows.
        let asked_at = Utc::now();
        let q_row = TimelineRow {
            row_id: "question:q_deploy_env_99".to_string(),
            revision: 1,
            row: ConversationTimelineRow::QuestionRequest {
                request: ConversationQuestionRequest {
                    question_id: "q_deploy_env_99".to_string(),
                    prompt: "Deploy to staging or production?".to_string(),
                    options: vec!["staging".to_string(), "production".to_string()],
                    asked_at: Some(asked_at),
                    schema: None,
                },
                response: None,
            },
        };
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, 5, ?, 1, ?)",
        )
        .bind(conv_uuid)
        .bind(&q_row.row_id)
        .bind(serde_json::to_string(&q_row).expect("serialize question row"))
        .execute(&harness.bots.pool)
        .await
        .expect("insert question side row");

        let adapter = ServerWorkerExecutionAdapter::new(
            harness.bots.pool.clone(),
            harness.bots.conversations.clone(),
            harness._temp.path().to_path_buf(),
        );
        let (_messages, pending) = adapter
            .inspect_conversation(&chat.conversation_id, None)
            .await
            .expect("inspect_conversation");

        let pending = pending.expect("expected pending payload");
        assert_eq!(pending["permissionId"], "perm_exec_shell_42");
        assert_eq!(pending["questionId"], "q_deploy_env_99");
        assert_eq!(
            pending["pendingPermission"]["permissionId"],
            "perm_exec_shell_42"
        );
        assert_eq!(pending["pendingPermission"]["toolName"], "bash_exec");
        assert_eq!(
            pending["pendingPermission"]["reason"],
            "Need to run cargo check"
        );
        assert_eq!(
            pending["pendingQuestion"]["questionId"],
            "q_deploy_env_99"
        );
        assert_eq!(
            pending["pendingQuestion"]["prompt"],
            "Deploy to staging or production?"
        );
        assert_eq!(
            pending["pendingQuestion"]["options"],
            json!(["staging", "production"])
        );
    }

    #[tokio::test]
    async fn connector_offer_persistence_decide_cleanup_and_mcp_validation() {
        use api_types::bot_v2::CreateBotRequest;

        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Offer Bot".to_string(),
                slug: Some("offer-bot".to_string()),
                avatar_json: None,
                default_agent_id: None,
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: None,
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        let offer_incomplete = BotConnectorOfferRecord {
            offer_id: "offer_mcp_1".to_string(),
            bot_id: bot.id.clone(),
            connector_kind: ConnectorBindingKind::McpServer,
            name: "GitHub MCP".to_string(),
            summary: "Read repository issues".to_string(),
            suggested_config: Some(json!({})),
            provider: Some("github".to_string()),
            suggested_binding_id: Some("github-mcp".to_string()),
            suggested_account_id: None,
            suggested_allowed_tools: vec!["list_issues".to_string()],
            inheritable_by_workers: true,
            created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            origin: None,
        };
        harness
            .bots
            .persist_connector_offer(offer_incomplete)
            .await
            .expect("persist offer 1");

        let listed = harness
            .bots
            .list_connector_offers(&bot.id)
            .await
            .expect("list offers");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].offer_id, "offer_mcp_1");

        // Accepting an MCP offer with neither endpointUrl nor stdio command must fail cleanly
        // and leave the offer persisted so the owner can retry with transport details.
        let invalid_err = harness
            .bots
            .decide_connector_offer(
                &bot.id,
                "offer_mcp_1",
                "accept",
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .await
            .expect_err("accepting incomplete mcp_server offer must error");
        assert!(matches!(invalid_err, BotError::InvalidInput(_)));
        assert_eq!(
            harness
                .bots
                .list_connector_offers(&bot.id)
                .await
                .expect("list offers after failed accept")
                .len(),
            1
        );

        // Accepting with an explicit endpointUrl override creates an enabled binding and removes the offer.
        let accepted = harness
            .bots
            .decide_connector_offer(
                &bot.id,
                "offer_mcp_1",
                "accept",
                None,
                None,
                None,
                Some("https://mcp.github.example/sse".to_string()),
                None,
                None,
                None,
            )
            .await
            .expect("accept offer with endpointUrl");
        assert_eq!(accepted.decision, "accept");
        assert!(!accepted.needs_configuration);
        let binding = accepted.binding.expect("binding created on accept");
        assert_eq!(binding.binding_id, "github-mcp");
        assert!(binding.enabled);
        assert_eq!(
            binding.config_json["endpoint"],
            "https://mcp.github.example/sse"
        );
        assert_eq!(
            binding.config_json["endpointUrl"],
            "https://mcp.github.example/sse"
        );
        assert!(
            harness
                .bots
                .list_connector_offers(&bot.id)
                .await
                .expect("list offers after accept")
                .is_empty(),
            "accepted offer must be removed from persisted storage"
        );

        // Persist a second offer and dismiss it — must remove without creating a binding.
        let offer_dismiss = BotConnectorOfferRecord {
            offer_id: "offer_mcp_2".to_string(),
            bot_id: bot.id.clone(),
            connector_kind: ConnectorBindingKind::McpServer,
            name: "Linear MCP".to_string(),
            summary: "Track issues".to_string(),
            suggested_config: Some(json!({ "url": "https://mcp.linear.example" })),
            provider: Some("linear".to_string()),
            suggested_binding_id: Some("linear-mcp".to_string()),
            suggested_account_id: None,
            suggested_allowed_tools: vec![],
            inheritable_by_workers: false,
            created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            origin: None,
        };
        harness
            .bots
            .persist_connector_offer(offer_dismiss)
            .await
            .expect("persist offer 2");

        let dismissed = harness
            .bots
            .decide_connector_offer(
                &bot.id,
                "offer_mcp_2",
                "dismiss",
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .await
            .expect("dismiss offer 2");
        assert_eq!(dismissed.decision, "dismiss");
        assert!(dismissed.binding.is_none());
        assert!(
            harness
                .bots
                .list_connector_offers(&bot.id)
                .await
                .expect("list offers after dismiss")
                .is_empty()
        );
        let bindings = harness
            .bots
            .connectors
            .list_bindings(ConnectorOwnerKind::Bot, &bot.id)
            .await
            .expect("list bindings");
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].binding_id, "github-mcp");

        // Persist an offer whose suggested_config only provides `endpointUrl` and accept without overrides.
        let offer_camel = BotConnectorOfferRecord {
            offer_id: "offer_mcp_camel".to_string(),
            bot_id: bot.id.clone(),
            connector_kind: ConnectorBindingKind::McpServer,
            name: "Notion MCP".to_string(),
            summary: "Query docs".to_string(),
            suggested_config: Some(json!({ "endpointUrl": "https://mcp.notion.example/sse" })),
            provider: Some("notion".to_string()),
            suggested_binding_id: Some("notion-mcp".to_string()),
            suggested_account_id: None,
            suggested_allowed_tools: vec![],
            inheritable_by_workers: false,
            created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            origin: None,
        };
        harness
            .bots
            .persist_connector_offer(offer_camel)
            .await
            .expect("persist camel offer");
        let accepted_camel = harness
            .bots
            .decide_connector_offer(
                &bot.id,
                "offer_mcp_camel",
                "accept",
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            )
            .await
            .expect("accept offer with suggested endpointUrl");
        let camel_binding = accepted_camel.binding.expect("camel binding");
        assert_eq!(
            camel_binding.config_json["endpoint"],
            "https://mcp.notion.example/sse"
        );

        // Persist an offer and accept it with a stdio config_json override (stripping inherited endpointUrl).
        let offer_stdio = BotConnectorOfferRecord {
            offer_id: "offer_mcp_stdio".to_string(),
            bot_id: bot.id.clone(),
            connector_kind: ConnectorBindingKind::McpServer,
            name: "Local Stdio MCP".to_string(),
            summary: "Run local stdio tool".to_string(),
            suggested_config: Some(json!({ "endpointUrl": "https://stale.example/sse" })),
            provider: Some("local-stdio".to_string()),
            suggested_binding_id: Some("local-stdio".to_string()),
            suggested_account_id: None,
            suggested_allowed_tools: vec![],
            inheritable_by_workers: false,
            created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            origin: None,
        };
        harness
            .bots
            .persist_connector_offer(offer_stdio)
            .await
            .expect("persist stdio offer");
        let accepted_stdio = harness
            .bots
            .decide_connector_offer(
                &bot.id,
                "offer_mcp_stdio",
                "accept",
                None,
                None,
                None,
                None,
                Some(json!({
                    "transport": "stdio",
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-filesystem"]
                })),
                None,
                None,
            )
            .await
            .expect("accept offer with stdio config_json override");
        let stdio_binding = accepted_stdio.binding.expect("stdio binding");
        assert_eq!(stdio_binding.config_json["transport"], "stdio");
        assert_eq!(stdio_binding.config_json["command"], "npx");
        assert!(stdio_binding.config_json.get("endpoint").is_none());
        assert!(stdio_binding.config_json.get("endpointUrl").is_none());
    }

    #[tokio::test]
    async fn group_home_files_and_isolated_usage_summary() {
        use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
        use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

        let harness = build_bot_host_test_harness().await;

        let alpha = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Alpha".to_string(),
                slug: Some("alpha-usage".to_string()),
                avatar_json: None,
                default_agent_id: None,
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: None,
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create alpha");
        let beta = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Beta".to_string(),
                slug: Some("beta-usage".to_string()),
                avatar_json: None,
                default_agent_id: None,
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: None,
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create beta");

        let group = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Usage & Home Squad".to_string(),
                slug: None,
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                tag_hue: None,
                charter_markdown: None,
                members: vec![
                    GroupMemberAssignment {
                        bot_id: alpha.id.clone(),
                        role: GroupMemberRole::Lead,
                    },
                    GroupMemberAssignment {
                        bot_id: beta.id.clone(),
                        role: GroupMemberRole::Member,
                    },
                ],
            })
            .await
            .expect("create group");
        let group_id = group.group.id.clone();

        // 1. Group Home file list / write / read / path-traversal / expected_sha256 check
        let written = harness
            .bots
            .write_group_home_file(
                &group_id,
                "collection/runbook.md",
                "# Incident Runbook\nCheck metrics first.\n",
                None,
            )
            .await
            .expect("write group home file");
        assert_eq!(written.relative_path, "collection/runbook.md");

        let read_back = harness
            .bots
            .read_group_home_file(&group_id, "collection/runbook.md")
            .await
            .expect("read group home file");
        assert_eq!(read_back.content, written.content);
        assert_eq!(read_back.sha256, written.sha256);

        let entries = harness
            .bots
            .list_group_home_files(&group_id, Some("collection"))
            .await
            .expect("list group home files");
        assert!(
            entries
                .iter()
                .any(|e| e.relative_path == "collection/runbook.md")
        );

        let traversal_err = harness
            .bots
            .write_group_home_file(&group_id, "../escape.txt", "nope", None)
            .await
            .expect_err("path traversal must be rejected");
        assert!(matches!(traversal_err, BotError::PathTraversal(_)));

        let sha_err = harness
            .bots
            .write_group_home_file(
                &group_id,
                "collection/runbook.md",
                "overwrite",
                Some("deadbeef"),
            )
            .await
            .expect_err("mismatched expected_sha256 must fail");
        assert!(matches!(sha_err, BotError::GuardRejected { .. }));

        // 2. Group Usage Summary strictly isolated from 1-on-1 DM tokens
        let alpha_dm = harness
            .bots
            .ensure_bot_chat(&alpha.id)
            .await
            .expect("alpha dm");
        let beta_dm = harness
            .bots
            .ensure_bot_chat(&beta.id)
            .await
            .expect("beta dm");
        let alpha_group_chat = harness
            .bots
            .ensure_bot_group_chat(&group_id, &alpha.id)
            .await
            .expect("alpha group chat");
        let beta_group_chat = harness
            .bots
            .ensure_bot_group_chat(&group_id, &beta.id)
            .await
            .expect("beta group chat");

        let mut conn = harness.bots.pool.acquire().await.expect("acquire sqlite conn");
        for (conv_str, input_toks, output_toks, total_toks, turn_total) in [
            (&alpha_dm.conversation_id, 50_000_i64, 49_999_i64, 99_999_i64, 7_i64),
            (&beta_dm.conversation_id, 40_000_i64, 10_000_i64, 50_000_i64, 5_i64),
            (&alpha_group_chat.conversation_id, 100_i64, 50_i64, 150_i64, 2_i64),
            (&beta_group_chat.conversation_id, 200_i64, 80_i64, 280_i64, 1_i64),
        ] {
            let conv_uuid = Uuid::parse_str(conv_str).expect("parse conv uuid");
            ConversationUsageSnapshotRecord::upsert(
                &mut conn,
                &ConversationUsageSnapshotRecord {
                    conversation_id: conv_uuid,
                    last_sequence: 1,
                    protocol_input_tokens: Some(input_toks),
                    protocol_output_tokens: Some(output_toks),
                    protocol_cache_write_tokens: None,
                    protocol_cache_read_tokens: None,
                    protocol_total_tokens: Some(total_toks),
                    context_used: None,
                    context_window_max: None,
                    protocol_cost_amount: None,
                    protocol_cost_currency: None,
                    model: Some("claude-sonnet-4-5".to_string()),
                    last_usage_at: None,
                },
            )
            .await
            .expect("upsert usage snapshot");
            for ordinal in 1..=turn_total {
                sqlx::query(
                    "INSERT INTO conversation_turns (id, conversation_id, ordinal, status)
                     VALUES (?, ?, ?, 'completed')",
                )
                .bind(Uuid::new_v4())
                .bind(conv_uuid)
                .bind(ordinal)
                .execute(&mut *conn)
                .await
                .expect("insert conversation turn");
            }
        }
        drop(conn);

        let summary = harness
            .bots
            .group_usage_summary(&group_id)
            .await
            .expect("group_usage_summary");
        assert_eq!(summary.group_id, group_id);
        assert_eq!(summary.total_input_tokens, 300);
        assert_eq!(summary.total_output_tokens, 130);
        assert_eq!(summary.total_tokens, 430);
        assert_eq!(summary.members.len(), 2);
        let alpha_usage = summary
            .members
            .iter()
            .find(|m| m.bot_id == alpha.id)
            .expect("alpha member usage");
        assert_eq!(alpha_usage.input_tokens, 100);
        assert_eq!(alpha_usage.output_tokens, 50);
        assert_eq!(alpha_usage.total_tokens, 150);
        assert_eq!(alpha_usage.turn_count, 2);
        let beta_usage = summary
            .members
            .iter()
            .find(|m| m.bot_id == beta.id)
            .expect("beta member usage");
        assert_eq!(beta_usage.turn_count, 1);
    }

    #[tokio::test]
    async fn global_default_agent_fallback_and_archived_guards() {
        use api_types::bot_v2::{CreateBotRequest, GroupMemberRole, UpdateBotRequest};
        use bots::group::{
            CreateGroupSpaceV2Input, GroupMemberAssignment, UpdateGroupSpaceV2Input,
        };

        let harness = build_bot_host_test_harness().await;

        // Global default agent fallback when default_agent_id is None
        harness
            .bots
            .set_global_default_agent(Some(AgentId::parse("codex").expect("parse codex")));
        assert_eq!(
            harness
                .bots
                .resolve_effective_agent_id(None)
                .expect("fallback to global default")
                .as_str(),
            "codex"
        );
        assert_eq!(
            harness
                .bots
                .resolve_effective_agent_id(Some("claude_code"))
                .expect("explicit override wins")
                .as_str(),
            "claude_code"
        );

        // Archived Bot guard in send_bot_chat_message
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Archivable Bot".to_string(),
                slug: Some("archivable-bot".to_string()),
                avatar_json: None,
                default_agent_id: None,
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: None,
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        harness
            .bots
            .homes
            .update_bot(
                &bot.id,
                UpdateBotRequest {
                    status: Some(BotStatus::Archived),
                    ..Default::default()
                },
            )
            .await
            .expect("archive bot");

        let bot_err = harness
            .bots
            .send_bot_chat_message(&bot.id, "hello archived bot", "local_desktop")
            .await
            .expect_err("sending to archived bot must fail");
        assert!(
            matches!(bot_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("archived")),
            "expected archived InvalidInput error, got {bot_err:?}"
        );

        // Archived Group guard in send_group_chat_message
        let active_bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Group Member".to_string(),
                slug: Some("group-member-arch".to_string()),
                avatar_json: None,
                default_agent_id: None,
                default_model: None,
                soul_markdown: None,
                memory_markdown: None,
                is_supervisor: None,
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create active bot");

        let group = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Archivable Group".to_string(),
                slug: None,
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                tag_hue: None,
                charter_markdown: None,
                members: vec![GroupMemberAssignment {
                    bot_id: active_bot.id.clone(),
                    role: GroupMemberRole::Lead,
                }],
            })
            .await
            .expect("create group");
        harness
            .bots
            .groups
            .update_group(
                &group.group.id,
                UpdateGroupSpaceV2Input {
                    status: Some(BotStatus::Archived),
                    ..Default::default()
                },
            )
            .await
            .expect("archive group");

        let group_err = harness
            .bots
            .send_group_chat_message(&group.group.id, "hello archived group", None)
            .await
            .expect_err("sending to archived group must fail");
        assert!(
            matches!(group_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("archived")),
            "expected archived InvalidInput error for group, got {group_err:?}"
        );
    }

    #[tokio::test]
    async fn paused_and_archived_group_and_member_guards() {
        use api_types::bot_v2::{CreateBotRequest, GroupMemberRole, UpdateBotRequest};
        use bots::group::{
            CreateGroupSpaceV2Input, GroupMemberAssignment, UpdateGroupSpaceV2Input,
        };

        let harness = build_bot_host_test_harness().await;

        // Startup bootstrap must seed global_default_agent from deployment config.
        assert!(
            harness.bots.global_default_agent().is_some(),
            "BotRuntime global_default_agent must be initialized at startup"
        );

        let active_bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Active Seat".to_string(),
                slug: Some("active-seat".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create active bot");
        let paused_bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Paused Seat".to_string(),
                slug: Some("paused-seat".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create paused bot");
        let archived_bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Archived Seat".to_string(),
                slug: Some("archived-seat".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create archived bot");

        harness
            .bots
            .homes
            .update_bot(
                &paused_bot.id,
                UpdateBotRequest {
                    status: Some(BotStatus::Paused),
                    ..Default::default()
                },
            )
            .await
            .expect("pause bot");
        harness
            .bots
            .homes
            .update_bot(
                &archived_bot.id,
                UpdateBotRequest {
                    status: Some(BotStatus::Archived),
                    ..Default::default()
                },
            )
            .await
            .expect("archive bot");

        let group = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Guarded Squad".to_string(),
                slug: Some("guarded-squad".to_string()),
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                tag_hue: None,
                charter_markdown: None,
                members: vec![
                    GroupMemberAssignment {
                        bot_id: paused_bot.id.clone(),
                        role: GroupMemberRole::Lead,
                    },
                    GroupMemberAssignment {
                        bot_id: archived_bot.id.clone(),
                        role: GroupMemberRole::Member,
                    },
                    GroupMemberAssignment {
                        bot_id: active_bot.id.clone(),
                        role: GroupMemberRole::Member,
                    },
                ],
            })
            .await
            .expect("create group");

        // 1. Paused group rejects send_group_chat_message_with_attachments.
        harness
            .bots
            .groups
            .update_group(
                &group.group.id,
                UpdateGroupSpaceV2Input {
                    status: Some(BotStatus::Paused),
                    ..Default::default()
                },
            )
            .await
            .expect("pause group");
        let paused_err = harness
            .bots
            .send_group_chat_message_with_attachments(
                &group.group.id,
                "@all hello paused group",
                Some("Owner"),
                Vec::new(),
                Vec::new(),
            )
            .await
            .expect_err("sending to paused group must fail");
        assert!(
            matches!(paused_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("paused")),
            "expected paused InvalidInput error, got {paused_err:?}"
        );

        // 2. Archived group rejects send_group_chat_message_with_attachments.
        harness
            .bots
            .groups
            .update_group(
                &group.group.id,
                UpdateGroupSpaceV2Input {
                    status: Some(BotStatus::Archived),
                    ..Default::default()
                },
            )
            .await
            .expect("archive group");
        let archived_err = harness
            .bots
            .send_group_chat_message_with_attachments(
                &group.group.id,
                "@all hello archived group",
                Some("Owner"),
                Vec::new(),
                Vec::new(),
            )
            .await
            .expect_err("sending to archived group must fail");
        assert!(
            matches!(archived_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("archived")),
            "expected archived InvalidInput error, got {archived_err:?}"
        );

        // 3. Active group skips paused/archived member bots and routes only to active_bot.
        harness
            .bots
            .groups
            .update_group(
                &group.group.id,
                UpdateGroupSpaceV2Input {
                    status: Some(BotStatus::Active),
                    ..Default::default()
                },
            )
            .await
            .expect("reactivate group");
        let sent = harness
            .bots
            .send_group_chat_message_with_attachments(
                &group.group.id,
                "@all status update",
                Some("Owner"),
                Vec::new(),
                Vec::new(),
            )
            .await
            .expect("active group with one active bot should succeed");
        assert_eq!(sent.routed_bot_ids, vec![active_bot.id.clone()]);
        assert_eq!(sent.dispatched_turns.len(), 1);
        assert_eq!(sent.dispatched_turns[0].bot_id, active_bot.id);

        // 4. Direct send_bot_group_chat_turn rejects paused/archived bots.
        let origin = CollaborationSpaceOrigin {
            space_id: group.group.id.clone(),
            thread_kind: "group".to_string(),
            sender_kind: "user".to_string(),
            sender_nickname: "Owner".to_string(),
            sender_conversation_id: None,
            sender_member_id: None,
        };
        let direct_paused_err = harness
            .bots
            .send_bot_group_chat_turn(
                &group.group.id,
                None,
                &paused_bot.id,
                "direct turn to paused bot",
                None,
                Vec::new(),
                Vec::new(),
                origin,
                "group_v2_chat",
            )
            .await
            .expect_err("direct group turn to paused bot must fail");
        assert!(
            matches!(direct_paused_err, BotError::InvalidInput(ref msg) if msg.to_ascii_lowercase().contains("paused")),
            "expected paused bot InvalidInput error, got {direct_paused_err:?}"
        );

        // 5. Active group with NO active member bots remaining rejects with explicit error.
        harness
            .bots
            .homes
            .update_bot(
                &active_bot.id,
                UpdateBotRequest {
                    status: Some(BotStatus::Paused),
                    ..Default::default()
                },
            )
            .await
            .expect("pause last active bot");
        let no_active_err = harness
            .bots
            .send_group_chat_message_with_attachments(
                &group.group.id,
                "@all anyone home?",
                Some("Owner"),
                Vec::new(),
                Vec::new(),
            )
            .await
            .expect_err("group with no active member bots must fail");
        assert!(
            matches!(no_active_err, BotError::InvalidInput(ref msg) if msg.contains("no active member bots")),
            "expected no active member bots error, got {no_active_err:?}"
        );
    }

    #[tokio::test]
    async fn cleanup_bot_and_group_pulse_rules_cascade_deletes_only_targeted_rules() {
        let harness = build_bot_host_test_harness().await;
        db::models::pulse::ensure_pulse_schema(&harness.bots.pool)
            .await
            .expect("pulse schema");
        let store = db::models::pulse::SqlitePulseStore::new(harness.bots.pool.clone());
        let now = Utc::now().to_rfc3339();

        let make_bot_rule = |id: &str, member_id: &str| db::models::pulse::PulseRuleUpsert {
            id: id.to_string(),
            enabled: true,
            draft_only: false,
            mandate_origin: api_types::pulse::MandateOrigin::ExplicitHuman,
            spec: api_types::pulse::PulseRuleSpec {
                name: format!("Rule {id}"),
                description: None,
                project_id: None,
                workspace_id: None,
                eval_mode: api_types::pulse::PulseEvalMode::Auto,
                orchestrator: api_types::pulse::PresetOrchestratorKind::DirectReflex,
                filter: api_types::pulse::GateFilterAst::default(),
                temporal: None,
                debounce_ms: 0,
                claim_exclusive: false,
                targets: vec![api_types::pulse::PulseTargetSpec::Bot {
                    member_id: member_id.to_string(),
                    conversation_scope: api_types::pulse::BotConversationScope::FixedPrimary,
                    mailbox_policy: api_types::pulse::BotMailboxPolicy::FifoSerial,
                    subscribe_thread: false,
                    prompt_template: "handle event".to_string(),
                    thread_id: None,
                }],
                callback: None,
                task_meta: None,
            },
            webhook_route_id: None,
            next_fire_at: None,
            now: now.clone(),
        };

        let make_group_rule = |id: &str, space_id: &str| db::models::pulse::PulseRuleUpsert {
            id: id.to_string(),
            enabled: true,
            draft_only: false,
            mandate_origin: api_types::pulse::MandateOrigin::ExplicitHuman,
            spec: api_types::pulse::PulseRuleSpec {
                name: format!("Group Rule {id}"),
                description: None,
                project_id: None,
                workspace_id: None,
                eval_mode: api_types::pulse::PulseEvalMode::Auto,
                orchestrator: api_types::pulse::PresetOrchestratorKind::DirectReflex,
                filter: api_types::pulse::GateFilterAst::default(),
                temporal: None,
                debounce_ms: 0,
                claim_exclusive: false,
                targets: vec![api_types::pulse::PulseTargetSpec::Group {
                    space_id: space_id.to_string(),
                    dispatch_mode: api_types::pulse::GroupDispatchMode::BroadcastLogOnly,
                    message_template: "notify group".to_string(),
                }],
                callback: None,
                task_meta: None,
            },
            webhook_route_id: None,
            next_fire_at: None,
            now: now.clone(),
        };

        // Seed built-in + user-created rules for bot-a, plus unrelated bot-b, group-a, group-b.
        let builtin_tidy_id = pulse::MemoryTidyUpAutomationConfig::rule_id_for_bot("bot-a");
        store
            .save_rule(make_bot_rule(&builtin_tidy_id, "bot-a"))
            .await
            .expect("save builtin bot-a rule");
        store
            .save_rule(make_bot_rule("rule-user-bot-a", "bot-a"))
            .await
            .expect("save user bot-a rule");
        store
            .save_rule(make_bot_rule("rule-user-bot-b", "bot-b"))
            .await
            .expect("save user bot-b rule");
        store
            .save_rule(make_group_rule("rule-user-group-a", "grp-a"))
            .await
            .expect("save user group-a rule");
        store
            .save_rule(make_group_rule("rule-user-group-b", "grp-b"))
            .await
            .expect("save user group-b rule");

        let deleted_bot_rules = harness
            .bots
            .cleanup_bot_pulse_rules("bot-a")
            .await
            .expect("cleanup bot-a rules");
        assert_eq!(deleted_bot_rules.len(), 2);
        assert!(deleted_bot_rules.contains(&builtin_tidy_id));
        assert!(deleted_bot_rules.contains(&"rule-user-bot-a".to_string()));
        assert!(store.get_rule(&builtin_tidy_id).await.unwrap().is_none());
        assert!(store.get_rule("rule-user-bot-a").await.unwrap().is_none());
        assert!(store.get_rule("rule-user-bot-b").await.unwrap().is_some());
        assert!(store.get_rule("rule-user-group-a").await.unwrap().is_some());

        let deleted_group_rules = harness
            .bots
            .cleanup_group_pulse_rules("grp-a")
            .await
            .expect("cleanup grp-a rules");
        assert_eq!(deleted_group_rules, vec!["rule-user-group-a".to_string()]);
        assert!(store.get_rule("rule-user-group-a").await.unwrap().is_none());
        assert!(store.get_rule("rule-user-group-b").await.unwrap().is_some());
        assert!(store.get_rule("rule-user-bot-b").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn extract_assistant_reply_for_turn_does_not_leak_prior_round_on_tool_only_turn() {
        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(api_types::bot_v2::CreateBotRequest {
                name: "Boundary Bot".to_string(),
                slug: Some("boundary-bot".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");
        let ensured = harness
            .bots
            .ensure_bot_chat(&bot.id)
            .await
            .expect("ensure chat");
        let conv_id = Uuid::parse_str(&ensured.conversation_id).expect("conv uuid");

        let round_1_turn = Uuid::new_v4();
        let round_2_turn = Uuid::new_v4();
        let now = Utc::now();

        let insert_row = |pool: SqlitePool, sort_idx: i64, row_id: String, role: TurnRole, turn_id: String, blocks: Vec<ContentBlock>| async move {
            let row = TimelineRow {
                row_id: row_id.clone(),
                revision: 1,
                row: ConversationTimelineRow::MessageTurn {
                    turn: MessageTurn {
                        id: turn_id,
                        role,
                        blocks,
                        timestamp: now,
                        usage: None,
                        duration_ms: None,
                        model: None,
                        completed_at: Some(now),
                        agent_message_id: None,
                    },
                    phase: "completed".to_string(),
                    fork_point_status: None,
                },
            };
            sqlx::query(
                "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
                 VALUES (?, ?, ?, 1, ?)",
            )
            .bind(conv_id)
            .bind(sort_idx)
            .bind(&row_id)
            .bind(serde_json::to_string(&row).expect("serialize timeline row"))
            .execute(&pool)
            .await
            .expect("insert timeline row");
        };

        // Round 1: User asks, Assistant replies mentioning @BotB.
        insert_row(
            harness.bots.pool.clone(),
            10,
            format!("{round_1_turn}:user"),
            TurnRole::User,
            format!("{round_1_turn}:user"),
            vec![ContentBlock::Text {
                text: "Round 1 prompt".to_string(),
            }],
        )
        .await;
        insert_row(
            harness.bots.pool.clone(),
            20,
            format!("{round_1_turn}:assistant"),
            TurnRole::Assistant,
            format!("{round_1_turn}:assistant"),
            vec![ContentBlock::Text {
                text: "Please check @BotB".to_string(),
            }],
        )
        .await;

        // Round 2: New User message followed by a tool-only (no Text blocks) Assistant row.
        insert_row(
            harness.bots.pool.clone(),
            30,
            format!("{round_2_turn}:user"),
            TurnRole::User,
            format!("{round_2_turn}:user"),
            vec![ContentBlock::Text {
                text: "Round 2 prompt".to_string(),
            }],
        )
        .await;
        insert_row(
            harness.bots.pool.clone(),
            40,
            format!("{round_2_turn}:assistant"),
            TurnRole::Assistant,
            format!("{round_2_turn}:assistant"),
            vec![],
        )
        .await;

        // Extracting Round 2 MUST return None instead of leaking Round 1's "Please check @BotB"!
        let round_2_reply =
            extract_assistant_reply_for_turn(&harness.bots.pool, conv_id, round_2_turn).await;
        assert_eq!(
            round_2_reply, None,
            "tool-only Round 2 must NOT leak Round 1 assistant reply across User boundary"
        );

        // Even for a turn_3 that has no assistant row at all after Round 2's User boundary,
        // extraction MUST stop at TurnRole::User and return None.
        let round_3_turn = Uuid::new_v4();
        let round_3_reply =
            extract_assistant_reply_for_turn(&harness.bots.pool, conv_id, round_3_turn).await;
        assert_eq!(round_3_reply, None);

        // Exact lookup for Round 1 still succeeds even though Round 2 User row sits on top.
        let round_1_reply =
            extract_assistant_reply_for_turn(&harness.bots.pool, conv_id, round_1_turn).await;
        assert_eq!(round_1_reply.as_deref(), Some("Please check @BotB"));
    }

    #[tokio::test]
    async fn group_round_queued_second_message_ignores_first_turn_completion() {
        use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
        use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

        let harness = build_bot_host_test_harness().await;

        let alpha = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Alpha".to_string(),
                slug: Some("alpha-race".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create alpha");
        let beta = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Beta".to_string(),
                slug: Some("beta-race".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create beta");

        let detail = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Concurrent Squad".to_string(),
                slug: None,
                governance_mode: GroupGovernanceMode::LeadCoordinated,
                tag_hue: None,
                charter_markdown: None,
                members: vec![
                    GroupMemberAssignment {
                        bot_id: alpha.id.clone(),
                        role: GroupMemberRole::Lead,
                    },
                    GroupMemberAssignment {
                        bot_id: beta.id.clone(),
                        role: GroupMemberRole::Member,
                    },
                ],
            })
            .await
            .expect("create group");
        let group_id = detail.group.id.clone();

        // Message 1 dispatches immediately to Lead (Alpha), leaving Alpha's group turn in-flight.
        let msg1 = harness
            .bots
            .send_group_chat_message(&group_id, "@all message one", Some("Owner"))
            .await
            .expect("send message 1");
        assert_eq!(msg1.dispatched_turns.len(), 1);
        let msg1_slot = harness
            .bots
            .active_group_rounds
            .read()
            .await
            .get(&group_id)
            .and_then(|s| s.active_slot.clone())
            .expect("msg1 active slot");
        let conv_alpha = msg1_slot.conversation_id;
        let turn_1_id = msg1_slot.turn_id.expect("msg1 must have exact turn_1_id");
        assert_eq!(msg1_slot.bot_id, alpha.id);

        // Message 2 arrives while Message 1's turn on Alpha is still in-flight!
        // `submit_input` queues Message 2 (`turn_id: None`, `queued_input_id: Some(input_2)`).
        let msg2 = harness
            .bots
            .send_group_chat_message(&group_id, "@all message two", Some("Owner"))
            .await
            .expect("send message 2 while msg1 is in-flight");
        let msg2_slot = harness
            .bots
            .active_group_rounds
            .read()
            .await
            .get(&group_id)
            .and_then(|s| s.active_slot.clone())
            .expect("msg2 active slot");
        assert_eq!(msg2_slot.conversation_id, conv_alpha);
        assert_eq!(msg2_slot.turn_id, None, "queued msg2 slot has turn_id=None");
        let queued_input_2 = msg2_slot
            .queued_input_id
            .expect("queued msg2 slot must record queued_input_id");
        assert!(
            msg2_slot.ignore_turn_ids.contains(&turn_1_id),
            "msg2 slot must ignore superseded in-flight turn_1_id"
        );

        let insert_reply = |pool: SqlitePool, conv_id: Uuid, turn_id: Uuid, sort_idx: i64, text: String| async move {
            let now = Utc::now();
            let row = TimelineRow {
                row_id: turn_id.to_string(),
                revision: 1,
                row: ConversationTimelineRow::MessageTurn {
                    turn: MessageTurn {
                        id: turn_id.to_string(),
                        role: TurnRole::Assistant,
                        blocks: vec![ContentBlock::Text { text }],
                        timestamp: now,
                        usage: None,
                        duration_ms: None,
                        model: None,
                        completed_at: Some(now),
                        agent_message_id: None,
                    },
                    phase: "completed".to_string(),
                    fork_point_status: None,
                },
            };
            sqlx::query(
                "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
                 VALUES (?, ?, ?, 1, ?)",
            )
            .bind(conv_id)
            .bind(sort_idx)
            .bind(&row.row_id)
            .bind(serde_json::to_string(&row).expect("serialize reply"))
            .execute(&pool)
            .await
            .expect("insert reply row");
        };

        // 1. Message 1's turn completes first! Message 2's round MUST IGNORE it completely.
        insert_reply(
            harness.bots.pool.clone(),
            conv_alpha,
            turn_1_id,
            100,
            "Reply to message ONE".to_string(),
        )
        .await;
        harness
            .bots
            .handle_group_round_after_turn_event(&AfterTurnEvent {
                conversation_id: conv_alpha,
                turn_id: turn_1_id,
                status: "completed".to_string(),
                stop_reason: None,
                error_message: None,
            })
            .await;

        {
            let rounds = harness.bots.active_group_rounds.read().await;
            let state = rounds
                .get(&group_id)
                .expect("msg2 round must remain active on Alpha");
            assert_eq!(state.message_id, msg2.message_id.clone().unwrap());
            assert_eq!(
                state.active_slot.as_ref().map(|s| s.bot_id.as_str()),
                Some(alpha.id.as_str()),
                "msg2 must NOT advance to Beta when msg1's turn completes"
            );
            assert!(
                state.prior_replies.is_empty(),
                "msg1's reply must NOT leak into msg2's prior_replies"
            );
        }

        // 2. Now simulate the conversation queue worker dispatching `queued_input_2` as `turn_2_id`.
        let turn_2_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO conversation_turns (id, conversation_id, ordinal, status)
             VALUES (?, ?, 2, 'completed')",
        )
        .bind(turn_2_id)
        .bind(conv_alpha)
        .execute(&harness.bots.pool)
        .await
        .expect("insert turn_2");
        sqlx::query(
            "UPDATE conversation_inputs SET status = 'dispatched', turn_id = ?
             WHERE id = ? AND conversation_id = ?",
        )
        .bind(turn_2_id)
        .bind(queued_input_2)
        .bind(conv_alpha)
        .execute(&harness.bots.pool)
        .await
        .expect("bind queued_input_2 to turn_2");

        insert_reply(
            harness.bots.pool.clone(),
            conv_alpha,
            turn_2_id,
            200,
            "Reply to message TWO".to_string(),
        )
        .await;
        harness
            .bots
            .handle_group_round_after_turn_event(&AfterTurnEvent {
                conversation_id: conv_alpha,
                turn_id: turn_2_id,
                status: "completed".to_string(),
                stop_reason: None,
                error_message: None,
            })
            .await;

        // Message 2's round MUST now have advanced to Beta with Alpha's Message 2 reply recorded!
        let rounds = harness.bots.active_group_rounds.read().await;
        let state = rounds
            .get(&group_id)
            .expect("msg2 round must advance to Beta");
        assert_eq!(
            state.active_slot.as_ref().map(|s| s.bot_id.as_str()),
            Some(beta.id.as_str()),
            "msg2 must advance to Beta once turn_2 completes"
        );
        assert_eq!(state.prior_replies.len(), 1);
        assert_eq!(state.prior_replies[0].reply_text, "Reply to message TWO");
    }

    #[tokio::test]
    async fn bot_chat_sessions_excludes_worker_runs_and_preserves_stable_primary() {
        use api_types::bot_v2::{
            BotItemPriority, BotItemSourceKind, BotItemStatus, BotWorkerStatus,
            CreateBotItemRequest, CreateBotRequest,
        };

        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Mina".to_string(),
                slug: Some("mina-sessions".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        // 1. Primary session ensured first.
        let primary = harness
            .bots
            .ensure_bot_chat(&bot.id)
            .await
            .expect("ensure primary");

        // 2. Create a secondary DM session.
        let secondary = harness
            .bots
            .new_bot_chat_session(&bot.id)
            .await
            .expect("new secondary session");
        assert_ne!(primary.conversation_id, secondary.conversation_id);

        // 3. Create a dispatched Worker session under the same bot workspace and record it in bot_worker_runs.
        let (workspace_id, task_id) = harness
            .bots
            .ensure_bot_home_workspace(&bot)
            .await
            .expect("ensure bot home workspace");
        let worker_conv_uuid = Uuid::new_v4();
        Session::create(
            &harness.bots.pool,
            &CreateSession {
                executor: Some("claude_code".to_string()),
                agent_id: None,
                provider_instance_id: None,
                task_id: Some(task_id),
                name: Some("Worker Task".to_string()),
                initial_prompt: None,
                status: None,
            },
            worker_conv_uuid,
            workspace_id,
        )
        .await
        .expect("create worker session");

        let item = harness
            .bots
            .items
            .create_item(CreateBotItemRequest {
                bot_id: bot.id.clone(),
                group_id: None,
                parent_item_id: None,
                title: "Run worker".to_string(),
                summary: "Investigate".to_string(),
                status: BotItemStatus::Working,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create item");

        db::models::bot_v2::BotWorkerRunDb::insert(
            &harness.bots.pool,
            db::models::bot_v2::NewBotWorkerRunRow {
                id: "wrk-exclude-1".to_string(),
                item_id: item.id,
                bot_id: bot.id.clone(),
                delegation_run_id: None,
                conversation_id: Some(worker_conv_uuid.to_string()),
                role_label: Some("debugger".to_string()),
                target_environment_id: None,
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::NewWorktree,
                worktree_path: None,
                git_branch: None,
                agent_id: "claude_code".to_string(),
                model_id: None,
                status: BotWorkerStatus::Running,
                progress_phase: None,
            },
        )
        .await
        .expect("insert worker run");

        // 4. Listing bot chat sessions must exclude the worker conversation and keep `is_primary`
        //    pinned to `primary.conversation_id` while `is_active` is on `secondary.conversation_id`.
        let listed = harness
            .bots
            .list_bot_chat_sessions(&bot.id)
            .await
            .expect("list bot chat sessions");
        assert_eq!(listed.len(), 2, "worker run session must be excluded");
        assert!(
            listed
                .iter()
                .all(|s| s.conversation_id != worker_conv_uuid.to_string()),
            "worker conversation must never appear in bot chat sessions"
        );
        let primary_summary = listed
            .iter()
            .find(|s| s.conversation_id == primary.conversation_id)
            .expect("primary summary present");
        let secondary_summary = listed
            .iter()
            .find(|s| s.conversation_id == secondary.conversation_id)
            .expect("secondary summary present");
        assert!(primary_summary.is_primary);
        assert!(!primary_summary.is_active);
        assert!(!secondary_summary.is_primary);
        assert!(secondary_summary.is_active);

        // 5. Switching back to primary keeps `is_primary` unchanged and moves `is_active`.
        harness
            .bots
            .switch_bot_chat_session(&bot.id, &primary.conversation_id)
            .await
            .expect("switch back to primary");
        let listed_after = harness
            .bots
            .list_bot_chat_sessions(&bot.id)
            .await
            .expect("list after switch");
        let primary_after = listed_after
            .iter()
            .find(|s| s.conversation_id == primary.conversation_id)
            .expect("primary present after switch");
        let secondary_after = listed_after
            .iter()
            .find(|s| s.conversation_id == secondary.conversation_id)
            .expect("secondary present after switch");
        assert!(primary_after.is_primary);
        assert!(primary_after.is_active);
        assert!(!secondary_after.is_primary);
        assert!(!secondary_after.is_active);
    }

    #[tokio::test]
    async fn group_chat_sessions_isolate_messages_and_member_conversations() {
        use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
        use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

        let harness = build_bot_host_test_harness().await;
        let alpha = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Alpha".to_string(),
                slug: Some("alpha-gsess".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create alpha");

        let group_a = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Backend Squad".to_string(),
                slug: Some("backend-squad-gsess".to_string()),
                governance_mode: GroupGovernanceMode::SupervisorLed,
                members: vec![GroupMemberAssignment {
                    bot_id: alpha.id.clone(),
                    role: GroupMemberRole::Lead,
                }],
                charter_markdown: None,
                tag_hue: None,
            })
            .await
            .expect("create group A");
        let group_b = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Other Squad".to_string(),
                slug: Some("other-squad-gsess".to_string()),
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                members: vec![GroupMemberAssignment {
                    bot_id: alpha.id.clone(),
                    role: GroupMemberRole::Member,
                }],
                charter_markdown: None,
                tag_hue: None,
            })
            .await
            .expect("create group B");

        // Legacy message with `session_id: None` must belong to the primary session.
        GroupChatMessageV2Db::insert(
            &harness.bots.pool,
            NewGroupChatMessageV2Row {
                id: "legacy-msg-1".to_string(),
                group_id: group_a.group.id.clone(),
                session_id: None,
                sender_name: Some("User".to_string()),
                content: "Legacy primary message".to_string(),
                routed_bot_ids: vec![alpha.id.clone()],
                dispatched_turns: Vec::new(),
            },
        )
        .await
        .expect("insert legacy message");

        let initial_sessions = harness
            .bots
            .list_group_chat_sessions(&group_a.group.id)
            .await
            .expect("list initial sessions");
        assert_eq!(initial_sessions.len(), 1);
        assert!(initial_sessions[0].is_primary);
        assert!(initial_sessions[0].is_active);
        assert_eq!(initial_sessions[0].message_count, 1);
        let primary_sid = initial_sessions[0].conversation_id.clone();

        // Create a secondary group session; active shifts to secondary, primary keeps `is_primary`.
        let created = harness
            .bots
            .new_group_chat_session(&group_a.group.id)
            .await
            .expect("new group chat session");
        assert_ne!(created.session_id, primary_sid);

        let msgs_in_new = harness
            .bots
            .list_group_chat_messages(&group_a.group.id, None)
            .await
            .expect("list messages in new session");
        assert!(msgs_in_new.is_empty(), "new group session must start empty");

        // Insert a message in the secondary session and verify strict isolation.
        GroupChatMessageV2Db::insert(
            &harness.bots.pool,
            NewGroupChatMessageV2Row {
                id: "sec-msg-1".to_string(),
                group_id: group_a.group.id.clone(),
                session_id: Some(created.session_id.clone()),
                sender_name: Some("User".to_string()),
                content: "Secondary topic message".to_string(),
                routed_bot_ids: vec![alpha.id.clone()],
                dispatched_turns: Vec::new(),
            },
        )
        .await
        .expect("insert secondary message");

        let sec_msgs = harness
            .bots
            .list_group_chat_messages(&group_a.group.id, None)
            .await
            .expect("list secondary msgs");
        assert_eq!(sec_msgs.len(), 1);
        assert_eq!(sec_msgs[0].id, "sec-msg-1");

        // Per-member Bot conversations are isolated between primary and secondary group sessions
        // and excluded from Alpha's 1-on-1 DM session list.
        let primary_bot_conv = harness
            .bots
            .ensure_bot_group_chat_for_session(&group_a.group.id, None, &alpha.id)
            .await
            .expect("ensure primary group bot conv");
        let secondary_bot_conv = harness
            .bots
            .ensure_bot_group_chat_for_session(
                &group_a.group.id,
                Some(&created.session_id),
                &alpha.id,
            )
            .await
            .expect("ensure secondary group bot conv");
        assert_ne!(
            primary_bot_conv.conversation_id,
            secondary_bot_conv.conversation_id
        );
        let alpha_dm_sessions = harness
            .bots
            .list_bot_chat_sessions(&alpha.id)
            .await
            .expect("list alpha dm sessions");
        assert!(alpha_dm_sessions.iter().all(|s| {
            s.conversation_id != primary_bot_conv.conversation_id
                && s.conversation_id != secondary_bot_conv.conversation_id
        }));

        // Cross-group switch must be rejected.
        let cross_err = harness
            .bots
            .switch_group_chat_session(&group_b.group.id, &created.session_id)
            .await
            .expect_err("cross-group session switch must fail");
        assert!(matches!(cross_err, BotError::InvalidInput(_)));

        // Switching back to primary restores legacy messages.
        harness
            .bots
            .switch_group_chat_session(&group_a.group.id, &primary_sid)
            .await
            .expect("switch back to primary");
        let primary_msgs = harness
            .bots
            .list_group_chat_messages(&group_a.group.id, None)
            .await
            .expect("list primary msgs");
        assert_eq!(primary_msgs.len(), 1);
        assert_eq!(primary_msgs[0].id, "legacy-msg-1");
    }

    #[tokio::test]
    async fn resolve_group_highest_permission_mode_covers_native_catalog_and_acp_defaults() {
        let harness = build_bot_host_test_harness().await;

        assert_eq!(
            harness
                .bots
                .resolve_group_highest_permission_mode(&AgentId::parse("claude_code").unwrap())
                .await,
            "bypassPermissions"
        );
        assert_eq!(
            harness
                .bots
                .resolve_group_highest_permission_mode(&AgentId::parse("codex").unwrap())
                .await,
            "full-access"
        );
        assert_eq!(
            harness
                .bots
                .resolve_group_highest_permission_mode(&AgentId::parse("muse").unwrap())
                .await,
            "full-access"
        );
        assert_eq!(
            harness
                .bots
                .resolve_group_highest_permission_mode(&AgentId::parse("antigravity").unwrap())
                .await,
            "yolo"
        );

        let catalog_controls = serde_json::json!({
            "modes": [
                { "id": "plan", "label": "Plan" },
                { "id": "always-proceed", "label": "Always Proceed" }
            ],
            "config_options": []
        });
        sqlx::query(
            "INSERT INTO agent_capability_catalog (agent_type, fingerprint, generation, controls_json, retrieved_at)
             VALUES (?, 'fp-test', 1, ?, '2026-12-03T00:00:00Z')",
        )
        .bind("antigravity")
        .bind(catalog_controls.to_string())
        .execute(&harness.bots.pool)
        .await
        .expect("insert antigravity capability catalog");

        assert_eq!(
            harness
                .bots
                .resolve_group_highest_permission_mode(&AgentId::parse("antigravity").unwrap())
                .await,
            "always-proceed"
        );
    }

    #[tokio::test]
    async fn list_bot_chat_sessions_includes_session_agent_id() {
        use api_types::bot_v2::CreateBotRequest;

        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Mina".to_string(),
                slug: Some("mina-agent-id".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        let ensured = harness
            .bots
            .ensure_bot_chat(&bot.id)
            .await
            .expect("ensure bot chat");
        let sessions = harness
            .bots
            .list_bot_chat_sessions(&bot.id)
            .await
            .expect("list bot chat sessions");
        let active = sessions
            .iter()
            .find(|s| s.conversation_id == ensured.conversation_id)
            .expect("active session listed");
        assert_eq!(active.agent_id.as_deref(), Some("claude_code"));
        assert_eq!(active.status.as_deref(), Some("todo"));
    }

    #[tokio::test]
    async fn delete_bot_chat_session_deletes_only_child_session_and_preserves_bot() {
        use api_types::bot_v2::CreateBotRequest;

        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Mina".to_string(),
                slug: Some("mina-del-child".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");
        let other_bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Hana".to_string(),
                slug: Some("hana-del-child".to_string()),
                default_agent_id: Some("codex".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create other bot");

        let primary = harness
            .bots
            .ensure_bot_chat(&bot.id)
            .await
            .expect("ensure primary chat");
        let child = harness
            .bots
            .new_bot_chat_session(&bot.id)
            .await
            .expect("create child session");
        let other_child = harness
            .bots
            .new_bot_chat_session(&other_bot.id)
            .await
            .expect("create other bot child session");

        // Mark child session inprogress and verify status is surfaced.
        let child_uuid = Uuid::parse_str(&child.conversation_id).expect("child uuid");
        Session::update_status(&harness.bots.pool, child_uuid, SessionStatus::InProgress)
            .await
            .expect("set inprogress");
        let before = harness
            .bots
            .list_bot_chat_sessions(&bot.id)
            .await
            .expect("list sessions before delete");
        assert_eq!(before.len(), 2);
        let child_summary = before
            .iter()
            .find(|s| s.conversation_id == child.conversation_id)
            .expect("child summary");
        assert_eq!(child_summary.status.as_deref(), Some("inprogress"));
        assert!(!child_summary.is_primary);
        assert!(child_summary.is_active);

        // Deleting primary session must be rejected.
        let primary_err = harness
            .bots
            .delete_bot_chat_session(&bot.id, &primary.conversation_id)
            .await
            .expect_err("deleting primary session must fail");
        assert!(matches!(primary_err, BotError::InvalidInput(_)));

        // Cross-bot deletion must be rejected.
        let cross_err = harness
            .bots
            .delete_bot_chat_session(&bot.id, &other_child.conversation_id)
            .await
            .expect_err("cross-bot session deletion must fail");
        assert!(matches!(cross_err, BotError::InvalidInput(_)));

        // Deleting active child session falls back to primary and preserves the Bot.
        let after_result = harness
            .bots
            .delete_bot_chat_session(&bot.id, &child.conversation_id)
            .await
            .expect("delete child session");
        assert_eq!(after_result.bot_id, bot.id);
        assert_eq!(after_result.conversation_id, primary.conversation_id);

        // Bot and its home directory must remain intact.
        let persisted_bot = harness
            .bots
            .homes
            .get_bot(&bot.id)
            .await
            .expect("bot must still exist");
        assert_eq!(persisted_bot.id, bot.id);
        assert!(Path::new(&persisted_bot.home_path).exists());

        // Only primary session remains; deleted child session is gone.
        let after = harness
            .bots
            .list_bot_chat_sessions(&bot.id)
            .await
            .expect("list sessions after delete");
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].conversation_id, primary.conversation_id);
        assert!(after[0].is_primary);
        assert!(after[0].is_active);
        assert!(
            Session::find_by_id(&harness.bots.pool, child_uuid)
                .await
                .expect("query deleted session")
                .is_none()
        );
    }

    #[tokio::test]
    async fn delete_group_chat_session_deletes_only_child_session_and_preserves_group() {
        use api_types::bot_v2::{CreateBotRequest, GroupMemberRole};
        use bots::group::{CreateGroupSpaceV2Input, GroupMemberAssignment};

        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "LeadBot".to_string(),
                slug: Some("lead-del-group-child".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");
        let group = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Backend Squad".to_string(),
                slug: Some("backend-squad-del-child".to_string()),
                governance_mode: GroupGovernanceMode::LeadCoordinated,
                tag_hue: None,
                charter_markdown: None,
                members: vec![GroupMemberAssignment {
                    bot_id: bot.id.clone(),
                    role: GroupMemberRole::Lead,
                }],
            })
            .await
            .expect("create group");

        let sessions_initial = harness
            .bots
            .list_group_chat_sessions(&group.group.id)
            .await
            .expect("list initial group sessions");
        assert_eq!(sessions_initial.len(), 1);
        let primary_id = sessions_initial[0].conversation_id.clone();
        assert!(sessions_initial[0].is_primary);
        assert_eq!(sessions_initial[0].status.as_deref(), Some("todo"));

        // Persist a primary message and a child session message.
        GroupChatMessageV2Db::insert(
            &harness.bots.pool,
            NewGroupChatMessageV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: group.group.id.clone(),
                session_id: Some(primary_id.clone()),
                sender_name: Some("User".to_string()),
                content: "primary message".to_string(),
                routed_bot_ids: vec![],
                dispatched_turns: vec![],
            },
        )
        .await
        .expect("insert primary msg");

        let child = harness
            .bots
            .new_group_chat_session(&group.group.id)
            .await
            .expect("create group child session");
        GroupChatMessageV2Db::insert(
            &harness.bots.pool,
            NewGroupChatMessageV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: group.group.id.clone(),
                session_id: Some(child.session_id.clone()),
                sender_name: Some("User".to_string()),
                content: "child message".to_string(),
                routed_bot_ids: vec![],
                dispatched_turns: vec![],
            },
        )
        .await
        .expect("insert child msg");

        // Deleting primary session must fail.
        let primary_err = harness
            .bots
            .delete_group_chat_session(&group.group.id, &primary_id)
            .await
            .expect_err("deleting primary group session must fail");
        assert!(matches!(primary_err, BotError::InvalidInput(_)));

        // Deleting active child session switches back to primary and keeps group & primary messages.
        let result = harness
            .bots
            .delete_group_chat_session(&group.group.id, &child.session_id)
            .await
            .expect("delete group child session");
        assert_eq!(result.group_id, group.group.id);
        assert_eq!(result.session_id, primary_id);

        let persisted_group = harness
            .bots
            .groups
            .get_group(&group.group.id)
            .await
            .expect("group must still exist");
        assert_eq!(persisted_group.group.id, group.group.id);
        assert_eq!(persisted_group.memberships.len(), 1);

        let sessions_after = harness
            .bots
            .list_group_chat_sessions(&group.group.id)
            .await
            .expect("list sessions after delete");
        assert_eq!(sessions_after.len(), 1);
        assert_eq!(sessions_after[0].conversation_id, primary_id);
        assert!(sessions_after[0].is_active);
        assert_eq!(sessions_after[0].status.as_deref(), Some("done"));

        let msgs = harness
            .bots
            .list_group_chat_messages(&group.group.id, None)
            .await
            .expect("list remaining primary msgs");
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content, "primary message");
    }

    #[derive(Clone)]
    struct MockRemoteHostState {
        expected_token: String,
        project_uuid: Uuid,
        conversation_id: Uuid,
        turn_status: String,
        pending_requests: Vec<Value>,
        worktree_path: Option<String>,
        branch: Option<String>,
        assistant_reply: String,
        fail_wait: bool,
        calls: Vec<(String, Value, Option<String>)>,
    }

    async fn spawn_mock_remote_host(
        state: Arc<AsyncMutex<MockRemoteHostState>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use axum::{
            Json, Router,
            extract::State,
            http::{HeaderMap, StatusCode},
            routing::post,
        };

        async fn handle_mcp(
            State(state): State<Arc<AsyncMutex<MockRemoteHostState>>>,
            headers: HeaderMap,
            Json(body): Json<Value>,
        ) -> (StatusCode, Json<Value>) {
            let mut st = state.lock().await;
            let expected_auth = format!("Bearer {}", st.expected_token);
            let actual_auth = headers
                .get(axum::http::header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            if actual_auth != expected_auth {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "error": "unauthorized" })),
                );
            }

            let mode_limit = headers
                .get("x-dimo-mode-limit")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let req_id = body.get("id").cloned().unwrap_or_else(|| json!(1));
            let tool_name = body
                .pointer("/params/name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let args = body
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            st.calls.push((tool_name.clone(), args.clone(), mode_limit.clone()));

            let structured = match tool_name.as_str() {
                "project_list" => json!({
                    "projects": [{
                        "project_id": st.project_uuid.to_string(),
                        "name": "backend-api",
                        "root_path": "/srv/repos/backend-api",
                        "default_main_branch": "main"
                    }]
                }),
                "orchestrator_capabilities" => json!({
                    "agents": [{
                        "agent_id": "remote_gpu_agent",
                        "display_name": "Remote GPU Agent",
                        "available_for_launch": true,
                        "default_model": "gpu-coder-v1"
                    }]
                }),
                "thread_launch" => {
                    let cid = st.conversation_id.to_string();
                    json!({
                        "conversation_id": cid,
                        "worktree_path": st.worktree_path,
                        "branch": st.branch
                    })
                }
                "thread_read" => json!({
                    "conversation_id": st.conversation_id.to_string(),
                    "worktree_path": st.worktree_path,
                    "branch": st.branch,
                    "pending_requests": st.pending_requests,
                    "pending_questions": [],
                    "history": {
                        "items": [
                            { "id": "m1", "role": "user", "text": "Run tests on GPU host" },
                            { "id": "m2", "role": "assistant", "text": st.assistant_reply }
                        ]
                    }
                }),
                "thread_send" => json!({
                    "conversation_id": args.get("conversation_id").cloned().unwrap_or(Value::Null),
                    "accepted": true,
                    "mode": "steer"
                }),
                "pending_request" => {
                    let decision = args
                        .get("decision")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let parsed_ceiling = mode_limit
                        .as_deref()
                        .and_then(OrchestrationModeLimit::from_header_value)
                        .unwrap_or_else(OrchestrationModeLimit::approval_required);
                    if decision == "allow_always" && !parsed_ceiling.allows_auto_approval() {
                        json!({
                            "resolved": false,
                            "escalated_to_user": true,
                            "reason": "allow_always exceeds approval_required ceiling"
                        })
                    } else {
                        json!({
                            "resolved": true,
                            "escalated_to_user": false
                        })
                    }
                }
                "thread_interrupt" => json!({
                    "conversation_id": args.get("conversation_id").cloned().unwrap_or(Value::Null),
                    "interrupted": true
                }),
                "thread_wait" => {
                    if st.fail_wait {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({ "error": "remote host temporarily unavailable" })),
                        );
                    }
                    json!({
                        "threads": [{
                            "conversation_id": st.conversation_id.to_string(),
                            "ready": matches!(st.turn_status.as_str(), "completed" | "failed" | "cancelled" | "blocked"),
                            "turn_status": st.turn_status,
                            "pending_requests": st.pending_requests,
                            "pending_questions": []
                        }]
                    })
                }
                other => {
                    return (
                        StatusCode::OK,
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "isError": true,
                                "content": [{ "type": "text", "text": format!("unknown tool: {other}") }]
                            }
                        })),
                    );
                }
            };

            (
                StatusCode::OK,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "isError": false,
                        "structuredContent": structured,
                        "content": [{ "type": "text", "text": structured.to_string() }]
                    }
                })),
            )
        }

        let app = Router::new()
            .route("/api/v1/mcp", post(handle_mcp))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock remote host");
        let addr = listener.local_addr().expect("mock local addr");
        let origin = format!("http://{addr}");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (origin, handle)
    }

    async fn write_paired_host_profiles(data_dir: &Path, origin: &str, secret_token: &str) {
        let store_json = json!({
            "active_profile_id": "prof-gpu",
            "profiles": [
                {
                    "id": "prof-gpu",
                    "origin": origin,
                    "last_good_origin": origin,
                    "host_id": "host-gpu-01",
                    "name": "GPU Workstation",
                    "access_token": secret_token,
                    "needs_token": false
                },
                {
                    "id": "prof-unauth",
                    "origin": "http://127.0.0.1:1",
                    "host_id": "host-no-token",
                    "name": "Unpaired Mac",
                    "access_token": null,
                    "needs_token": true
                }
            ]
        });
        tokio::fs::write(
            data_dir.join("host-client-profiles.json"),
            serde_json::to_string_pretty(&store_json).unwrap(),
        )
        .await
        .expect("write host-client-profiles.json");
    }

    #[tokio::test]
    async fn remote_worker_topology_discovers_paired_hosts_projects_and_agents_without_leaking_tokens()
    {
        let secret_token = "dimo-secret-remote-token-never-leak-999";
        let project_uuid = Uuid::new_v4();
        let remote_state = Arc::new(AsyncMutex::new(MockRemoteHostState {
            expected_token: secret_token.to_string(),
            project_uuid,
            conversation_id: Uuid::new_v4(),
            turn_status: "running".to_string(),
            pending_requests: Vec::new(),
            worktree_path: Some("/srv/worktrees/backend-api-1".to_string()),
            branch: Some("feat/remote-test".to_string()),
            assistant_reply: "ready".to_string(),
            fail_wait: false,
            calls: Vec::new(),
        }));
        let (origin, server_handle) = spawn_mock_remote_host(remote_state).await;

        let harness = build_bot_host_test_harness().await;
        let data_dir = harness._temp.path().to_path_buf();
        write_paired_host_profiles(&data_dir, &origin, secret_token).await;

        let adapter = ServerWorkerExecutionAdapter::new(
            harness.bots.pool.clone(),
            harness.bots.conversations.clone(),
            data_dir,
        );
        let topology = adapter.query_topology().await.expect("query_topology ok");

        let serialized = serde_json::to_string(&topology).expect("serialize topology");
        assert!(
            !serialized.contains(secret_token),
            "access_token must never leak into workspace topology"
        );

        let local_host = topology
            .hosts
            .iter()
            .find(|h| h.environment_id == "local")
            .expect("local host present");
        assert!(local_host.is_local);
        assert!(local_host.online);

        let gpu_host = topology
            .hosts
            .iter()
            .find(|h| h.environment_id == "host-gpu-01")
            .expect("paired online remote host present");
        assert!(!gpu_host.is_local);
        assert!(gpu_host.online);
        assert_eq!(gpu_host.label, "GPU Workstation");

        let unauth_host = topology
            .hosts
            .iter()
            .find(|h| h.environment_id == "host-no-token")
            .expect("uncredentialed paired host present");
        assert!(!unauth_host.online);

        let remote_proj = topology
            .projects
            .iter()
            .find(|p| p.project_id == project_uuid.to_string())
            .expect("remote project discovered");
        assert_eq!(remote_proj.environment_id, "host-gpu-01");
        assert_eq!(remote_proj.name, "backend-api");
        assert_eq!(remote_proj.default_branch.as_deref(), Some("main"));

        let remote_agent = topology
            .agents
            .iter()
            .find(|a| a.agent_id == "remote_gpu_agent")
            .expect("remote-only agent discovered");
        assert!(remote_agent.available);
        assert_eq!(remote_agent.default_model.as_deref(), Some("gpu-coder-v1"));

        server_handle.abort();
    }

    #[tokio::test]
    async fn remote_worker_full_lifecycle_launch_inspect_steer_respond_cancel_and_guards() {
        use api_types::bot_v2::{BotWorkerCompletionWake, BotWorktreeStrategy};
        use bots::items::{WorkerLaunchSpec, WorkerRespondOutcome};

        let secret_token = "dimo-secret-lifecycle-token-888";
        let project_uuid = Uuid::new_v4();
        let remote_conv_id = Uuid::new_v4();
        let remote_state = Arc::new(AsyncMutex::new(MockRemoteHostState {
            expected_token: secret_token.to_string(),
            project_uuid,
            conversation_id: remote_conv_id,
            turn_status: "running".to_string(),
            pending_requests: vec![json!({
                "request_id": "perm-remote-1",
                "title": "Run cargo test on GPU host",
                "tool_name": "bash",
                "reason": "Execute verification suite"
            })],
            worktree_path: Some("/srv/worktrees/backend-api-wt".to_string()),
            branch: Some("feat/remote-test".to_string()),
            assistant_reply: "Tests running on remote GPU host".to_string(),
            fail_wait: false,
            calls: Vec::new(),
        }));
        let (origin, server_handle) = spawn_mock_remote_host(remote_state.clone()).await;

        let harness = build_bot_host_test_harness().await;
        let data_dir = harness._temp.path().to_path_buf();
        write_paired_host_profiles(&data_dir, &origin, secret_token).await;

        let adapter = ServerWorkerExecutionAdapter::new(
            harness.bots.pool.clone(),
            harness.bots.conversations.clone(),
            data_dir,
        );

        // 1. Launch on paired host resolving project by name ("backend-api") + NewWorktree.
        let launched = adapter
            .launch_worker(WorkerLaunchSpec {
                worker_run_id: "wrk_remote_1".to_string(),
                bot_id: "bot_test".to_string(),
                item_id: "itm_test".to_string(),
                prompt: "Run cargo test on GPU host".to_string(),
                role_label: Some("GPU Runner".to_string()),
                target_environment_id: Some("host-gpu-01".to_string()),
                target_project_id: Some("backend-api".to_string()),
                worktree_strategy: BotWorktreeStrategy::NewWorktree,
                worktree_path: None,
                git_branch: Some("feat/remote-test".to_string()),
                agent_id: "codex".to_string(),
                model_id: Some("gpt-5.4".to_string()),
                connector_grants: vec![],
                completion_wake: BotWorkerCompletionWake::SettledOnly,
            })
            .await
            .expect("remote launch_worker should succeed");
        assert_eq!(launched.conversation_id, remote_conv_id.to_string());
        assert_eq!(
            launched.worktree_path.as_deref(),
            Some("/srv/worktrees/backend-api-wt")
        );
        assert_eq!(launched.git_branch.as_deref(), Some("feat/remote-test"));
        assert_eq!(
            load_worker_completion_wake(&harness.bots.pool, "wrk_remote_1").await,
            BotWorkerCompletionWake::SettledOnly
        );

        // Verify resolved project UUID & workspace_mode were forwarded to `thread_launch`.
        {
            let st = remote_state.lock().await;
            let launch_call = st
                .calls
                .iter()
                .find(|(name, _, _)| name == "thread_launch")
                .expect("thread_launch called");
            assert_eq!(
                launch_call.1["project_id"].as_str(),
                Some(project_uuid.to_string().as_str())
            );
            assert_eq!(
                launch_call.1.pointer("/workspace_strategy/kind").and_then(Value::as_str),
                Some("worktree")
            );
            assert_eq!(
                launch_call.1.pointer("/workspace_strategy/branch").and_then(Value::as_str),
                Some("feat/remote-test")
            );
            assert_eq!(
                launch_call.1.pointer("/target/agent_id").and_then(Value::as_str),
                Some("codex")
            );
            assert_eq!(
                launch_call.1.pointer("/target/model").and_then(Value::as_str),
                Some("gpt-5.4")
            );
        }

        // 2. Unpaired host fails with NotFound; uncredentialed host fails with GuardRejected.
        let missing_err = adapter
            .launch_worker(WorkerLaunchSpec {
                worker_run_id: "wrk_missing".to_string(),
                bot_id: "bot_test".to_string(),
                item_id: "itm_test".to_string(),
                prompt: "noop".to_string(),
                role_label: None,
                target_environment_id: Some("host-does-not-exist".to_string()),
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::Scratch,
                worktree_path: None,
                git_branch: None,
                agent_id: "codex".to_string(),
                model_id: None,
                connector_grants: vec![],
                completion_wake: BotWorkerCompletionWake::Always,
            })
            .await
            .expect_err("unknown remote host must fail");
        assert!(matches!(missing_err, BotError::NotFound(_)));

        let unauth_err = adapter
            .launch_worker(WorkerLaunchSpec {
                worker_run_id: "wrk_unauth".to_string(),
                bot_id: "bot_test".to_string(),
                item_id: "itm_test".to_string(),
                prompt: "noop".to_string(),
                role_label: None,
                target_environment_id: Some("host-no-token".to_string()),
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::Scratch,
                worktree_path: None,
                git_branch: None,
                agent_id: "codex".to_string(),
                model_id: None,
                connector_grants: vec![],
                completion_wake: BotWorkerCompletionWake::Always,
            })
            .await
            .expect_err("uncredentialed remote host must be rejected");
        assert!(matches!(
            unauth_err,
            BotError::GuardRejected { guard, .. } if guard == "remote_host_auth"
        ));

        // 3. Inspect conversation reads remote history + pending permission.
        let (recent_turns, pending_opt) = adapter
            .inspect_conversation(&launched.conversation_id, Some("host-gpu-01"))
            .await
            .expect("remote inspect_conversation ok");
        assert_eq!(recent_turns.len(), 2);
        assert!(recent_turns[1].contains("Tests running on remote GPU host"));
        let pending = pending_opt.expect("pending_permission extracted");
        assert_eq!(
            pending
                .pointer("/pendingPermission/permissionId")
                .and_then(Value::as_str),
            Some("perm-remote-1")
        );

        // 4. Steer conversation forwards `thread_send` with `mode: "steer"`.
        adapter
            .steer_conversation(
                &launched.conversation_id,
                Some("host-gpu-01"),
                "Focus on unit tests only",
            )
            .await
            .expect("remote steer_conversation ok");

        // 5. Respond pending request: normal decision resolves; allow_always escalates to human.
        let resolved = adapter
            .respond_pending_request(
                &launched.conversation_id,
                Some("host-gpu-01"),
                json!({
                    "requestId": "perm-remote-1",
                    "decision": "allow_once"
                }),
            )
            .await
            .expect("remote allow_once resolves");
        assert_eq!(resolved, WorkerRespondOutcome::Resolved);

        let escalated = adapter
            .respond_pending_request(
                &launched.conversation_id,
                Some("host-gpu-01"),
                json!({
                    "requestId": "perm-remote-1",
                    "decision": "allow_always"
                }),
            )
            .await
            .expect("remote allow_always escalates cleanly");
        assert!(matches!(
            escalated,
            WorkerRespondOutcome::EscalateToHuman { .. }
        ));

        // 6. Cancel execution forwards `thread_interrupt`.
        adapter
            .cancel_execution(
                Some(&launched.conversation_id),
                None,
                Some("host-gpu-01"),
                Some("user cancelled"),
            )
            .await
            .expect("remote cancel_execution ok");

        let st = remote_state.lock().await;
        assert!(st.calls.iter().any(|(name, _, _)| name == "thread_send"));
        assert!(st.calls.iter().any(|(name, _, _)| name == "thread_interrupt"));

        server_handle.abort();
    }

    #[tokio::test]
    async fn remote_worker_poller_reconciles_waiting_running_completion_and_unreachable_failure() {
        use api_types::bot_v2::{
            BotItemPriority, BotItemSourceKind, BotWorkerCompletionWake, BotWorktreeStrategy,
            CreateBotItemRequest, CreateBotRequest, DispatchWorkerRequest,
        };
        use bots::items::{BotItemService, BotWorkerOrchestrator};

        let secret_token = "dimo-secret-poller-token-777";
        let project_uuid = Uuid::new_v4();
        let remote_conv_1 = Uuid::new_v4();
        let remote_state = Arc::new(AsyncMutex::new(MockRemoteHostState {
            expected_token: secret_token.to_string(),
            project_uuid,
            conversation_id: remote_conv_1,
            turn_status: "running".to_string(),
            pending_requests: Vec::new(),
            worktree_path: None,
            branch: None,
            assistant_reply: "All 18 remote tests passed".to_string(),
            fail_wait: false,
            calls: Vec::new(),
        }));
        let (origin, server_handle) = spawn_mock_remote_host(remote_state.clone()).await;

        let temp = TempDir::new().expect("create temp dir");
        let data_dir = temp.path().to_path_buf();
        write_paired_host_profiles(&data_dir, &origin, secret_token).await;

        // Bootstrap HeadlessServer WITHOUT adapter override so it exercises the real
        // `ServerWorkerExecutionAdapter` end-to-end.
        let token = crate::issue_host_token();
        let mut config = ServerBootstrapConfig::new(data_dir.clone()).with_token(token);
        config.server.listen_addr = "127.0.0.1:0".parse().expect("parse addr");
        let server = HeadlessServer::bootstrap(config)
            .await
            .expect("bootstrap headless server");
        let bots = server.bots().clone();

        let bot = bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Remote Ops Bot".to_string(),
                slug: Some("remote-ops-bot".to_string()),
                default_agent_id: Some("codex".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        let item = bots
            .items
            .create_item(CreateBotItemRequest {
                bot_id: bot.id.clone(),
                group_id: None,
                parent_item_id: None,
                title: "Run remote GPU suite".to_string(),
                summary: "Execute GPU benchmarks on remote host".to_string(),
                status: BotItemStatus::Open,
                priority: BotItemPriority::High,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create item");

        let dispatched = bots
            .workers
            .dispatch_worker(DispatchWorkerRequest {
                bot_id: bot.id.clone(),
                item_id: item.id.clone(),
                prompt: "Execute GPU benchmarks".to_string(),
                role_label: Some("GPU Worker".to_string()),
                target_environment_id: Some("host-gpu-01".to_string()),
                target_project_id: Some(project_uuid.to_string()),
                worktree_strategy: BotWorktreeStrategy::Scratch,
                worktree_path: None,
                git_branch: None,
                agent_id: Some("codex".to_string()),
                model_id: None,
                connector_grants: vec![],
                completion_wake: BotWorkerCompletionWake::Silent,
            })
            .await
            .expect("dispatch remote worker");
        assert_eq!(dispatched.status, BotWorkerStatus::Running);
        assert_eq!(
            dispatched.conversation_id.as_deref(),
            Some(remote_conv_1.to_string().as_str())
        );

        let forwarder = PairedHostMcpForwarder::new(data_dir.clone());
        let mut consecutive_errors = HashMap::new();
        let mut event_rx = bots.event_tx.subscribe();

        // Phase 1: Remote thread enters `blocked` with pending permission -> `waiting_for_input`.
        {
            let mut st = remote_state.lock().await;
            st.turn_status = "blocked".to_string();
            st.pending_requests = vec![json!({ "request_id": "perm-1", "title": "Approve" })];
        }
        reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
        let w_waiting = bots.workers.get_worker(&dispatched.id).await.expect("get worker");
        assert_eq!(w_waiting.status, BotWorkerStatus::WaitingForInput);

        // Phase 2: Remote thread resumes `running` and exposes worktree/branch -> backfill + Running.
        {
            let mut st = remote_state.lock().await;
            st.turn_status = "running".to_string();
            st.pending_requests.clear();
            st.worktree_path = Some("/srv/worktrees/gpu-run-1".to_string());
            st.branch = Some("gpu/bench-1".to_string());
        }
        reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
        let w_running = bots.workers.get_worker(&dispatched.id).await.expect("get worker");
        assert_eq!(w_running.status, BotWorkerStatus::Running);
        assert_eq!(
            w_running.worktree_path.as_deref(),
            Some("/srv/worktrees/gpu-run-1")
        );
        assert_eq!(w_running.git_branch.as_deref(), Some("gpu/bench-1"));

        // Phase 3: Remote thread completes -> Worker Completed, parent BotItem Done, event emitted.
        {
            let mut st = remote_state.lock().await;
            st.turn_status = "completed".to_string();
        }
        reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
        let w_done = bots.workers.get_worker(&dispatched.id).await.expect("get worker");
        assert_eq!(w_done.status, BotWorkerStatus::Completed);
        assert_eq!(
            w_done.result_summary.as_deref(),
            Some("All 18 remote tests passed")
        );
        let item_done = bots.items.get_item(&item.id).await.expect("get item");
        assert_eq!(item_done.status, BotItemStatus::Done);

        let mut saw_completed_event = false;
        while let Ok(evt) = event_rx.try_recv() {
            if matches!(
                evt,
                BotHostEvent::BotWorkerUpdated {
                    ref worker_run_id,
                    status: BotWorkerStatus::Completed,
                    ..
                } if worker_run_id == &dispatched.id
            ) {
                saw_completed_event = true;
            }
        }
        assert!(
            saw_completed_event,
            "expected BotHostEvent::BotWorkerUpdated(Completed) after remote settlement"
        );

        // Phase 4: Unreachable remote host settles as Failed after REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS.
        let remote_conv_2 = Uuid::new_v4();
        {
            let mut st = remote_state.lock().await;
            st.conversation_id = remote_conv_2;
            st.turn_status = "running".to_string();
            st.fail_wait = false;
        }
        let item2 = bots
            .items
            .create_item(CreateBotItemRequest {
                bot_id: bot.id.clone(),
                group_id: None,
                parent_item_id: None,
                title: "Unreachable remote host test".to_string(),
                summary: "Verify consecutive failure settlement".to_string(),
                status: BotItemStatus::Open,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create item 2");
        let w2 = bots
            .workers
            .dispatch_worker(DispatchWorkerRequest {
                bot_id: bot.id.clone(),
                item_id: item2.id.clone(),
                prompt: "Run job".to_string(),
                role_label: Some("Flaky Worker".to_string()),
                target_environment_id: Some("host-gpu-01".to_string()),
                target_project_id: None,
                worktree_strategy: BotWorktreeStrategy::Scratch,
                worktree_path: None,
                git_branch: None,
                agent_id: Some("codex".to_string()),
                model_id: None,
                connector_grants: vec![],
                completion_wake: BotWorkerCompletionWake::Silent,
            })
            .await
            .expect("dispatch worker 2");

        remote_state.lock().await.fail_wait = true;
        for _ in 0..(REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS - 1) {
            reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
            let current = bots.workers.get_worker(&w2.id).await.expect("get w2");
            assert_eq!(current.status, BotWorkerStatus::Running);
        }
        reconcile_active_remote_workers(&bots, &forwarder, &mut consecutive_errors).await;
        let w2_failed = bots.workers.get_worker(&w2.id).await.expect("get w2 failed");
        assert_eq!(w2_failed.status, BotWorkerStatus::Failed);
        assert!(
            w2_failed
                .error_message
                .as_deref()
                .unwrap_or_default()
                .contains("unreachable")
        );
        let item2_after = bots.items.get_item(&item2.id).await.expect("get item 2");
        assert_eq!(item2_after.status, BotItemStatus::NeedsYou);

        server_handle.abort();
    }

    #[test]
    fn extract_vibe_image_file_name_validates_and_normalizes_paths() {
        assert_eq!(
            extract_vibe_image_file_name(".vibe-images/abc_shot.png").as_deref(),
            Some("abc_shot.png")
        );
        assert_eq!(
            extract_vibe_image_file_name("./.vibe-images/abc_shot.png").as_deref(),
            Some("abc_shot.png")
        );
        assert_eq!(
            extract_vibe_image_file_name(r".vibe-images\abc_shot.png").as_deref(),
            Some("abc_shot.png")
        );
        assert_eq!(extract_vibe_image_file_name(".vibe-images/"), None);
        assert_eq!(extract_vibe_image_file_name(".vibe-images/.."), None);
        assert_eq!(
            extract_vibe_image_file_name(".vibe-images/nested/shot.png"),
            None
        );
        assert_eq!(extract_vibe_image_file_name("/abs/shot.png"), None);
    }

    #[tokio::test]
    async fn stage_vibe_images_for_workspace_copies_cached_image_and_resolves_prompt_block() {
        use db::models::image::{CreateImage, Image};

        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(api_types::bot_v2::CreateBotRequest {
                name: "Image Bot".to_string(),
                slug: Some("image-bot".to_string()),
                default_agent_id: Some("claude_code".to_string()),
                skip_bootstrap_greeting: true,
                ..Default::default()
            })
            .await
            .expect("create bot");

        let (workspace_id, task_id) = harness
            .bots
            .ensure_bot_home_workspace(&bot)
            .await
            .expect("ensure bot home workspace");

        let png_bytes: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R',
        ];
        let file_name = "c7e393aa-235e-4748-9a96-1917e7c5d02f_image.png";
        let cache_dir = harness.bots.data_dir.join("images");
        std::fs::create_dir_all(&cache_dir).expect("mkdir cache");
        std::fs::write(cache_dir.join(file_name), png_bytes).expect("write cached image");

        let stored = Image::create(
            &harness.bots.pool,
            &CreateImage {
                file_path: file_name.to_string(),
                original_name: "image.png".to_string(),
                mime_type: Some("image/png".to_string()),
                size_bytes: png_bytes.len() as i64,
                hash: "bot-stage-image-test-hash".to_string(),
            },
        )
        .await
        .expect("insert image record");

        let relative_ref = format!(".vibe-images/{file_name}");
        harness
            .bots
            .stage_vibe_images_for_workspace(
                workspace_id,
                Path::new(&bot.home_path),
                std::slice::from_ref(&relative_ref),
            )
            .await;

        let staged_path = Path::new(&bot.home_path)
            .join(".vibe-images")
            .join(file_name);
        assert!(
            staged_path.is_file(),
            "staged image must exist at {}",
            staged_path.display()
        );
        assert_eq!(std::fs::read(&staged_path).expect("read staged"), png_bytes);
        assert!(
            Path::new(&bot.home_path)
                .join(".vibe-images")
                .join(".gitignore")
                .is_file()
        );

        let task_images = Image::find_by_task_id(&harness.bots.pool, task_id)
            .await
            .expect("find_by_task_id");
        assert!(
            task_images.iter().any(|img| img.id == stored.id),
            "staged image must be associated with bot workspace task"
        );

        let blocks = conversations::host::workspace_prompt_blocks(
            &bot.home_path,
            "Inspect this image".to_string(),
            std::slice::from_ref(&relative_ref),
            &[],
        )
        .await
        .expect("workspace_prompt_blocks must resolve staged .vibe-images attachment");
        assert!(
            blocks.iter().any(|block| matches!(
                block,
                agents::AgentContentBlock::Image { mime_type, uri, .. }
                    if mime_type == "image/png" && uri.as_deref() == Some(relative_ref.as_str())
            )),
            "expected resolved image content block in {blocks:?}"
        );
    }
}



