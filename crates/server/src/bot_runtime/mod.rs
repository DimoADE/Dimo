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
        BotItemStatus, BotMigrationStatusResult, BotRecord, BotStatus, BotWorkerCompletionWake,
        BotWorkerRunRecord, BotWorkerStatus, BotWorktreeStrategy, ConnectorBindingKind,
        ConnectorOAuthStartRequest, ConnectorOAuthStartResponse, ConnectorOwnerKind,
        ConnectorProviderProbeResponse, ConnectorQuickConnectRequest,
        ConnectorQuickConnectResponse, ConnectorSetupStartResponse, GROUP_INTERNAL_EVENT_SENDER,
        GoogleAccountKind, GoogleSetupAccountOption, GoogleSetupActor, GoogleSetupAnswerRequest,
        GoogleSetupCardKind, GoogleSetupImportKeyRequest, GoogleSetupImportKeyResponse,
        GoogleSetupMode, GoogleSetupRunRecord, GoogleSetupRunState, GoogleSetupSnapshot,
        GoogleSetupStartOAuthRequest, GoogleSetupStartRequest, GoogleSetupStep,
        GoogleSetupStepStatus, GoogleSetupStopRequest, GroupCharterContent,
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

mod chat_dm;
mod connectors;
mod google_setup;
mod group_chat;
mod group_sessions;
mod handoff;
mod helpers;
mod notify;
mod settlement;
mod space_collab;
mod worker_adapter;
mod worker_adapter_impl;

#[cfg(test)]
pub(crate) mod test_support;

#[allow(unused_imports)]
use helpers::*;
pub use helpers::{
    build_bot_bootstrap_greeting_prompt, build_bot_bootstrap_greeting_prompt_with_language,
    is_hidden_internal_user_prompt, resolve_bot_greeting_language_tag,
};
pub(crate) use helpers::{
    resolve_dimo_ui_language_from_settings, resolve_highest_permission_mode_for_agent,
    resolve_known_highest_permission_mode_for_agent, turn_language_preference_instruction,
};
pub use notify::{BotNotificationRequest, BotNotificationResult};
#[cfg(test)]
pub(crate) use settlement::reconcile_active_remote_workers;
#[allow(unused_imports)]
use settlement::*;
pub use worker_adapter::ServerWorkerExecutionAdapter;
#[allow(unused_imports)]
use worker_adapter::{CachedRemoteHostProbe, find_active_turn_id, parse_worker_agent_id};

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
const REMOTE_WORKER_IDLE_POLL_INTERVAL: Duration = Duration::from_secs(30);
const REMOTE_WORKER_POLL_TIMEOUT: Duration = Duration::from_secs(5);
const REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS: u32 = 6;

pub const BOOTSTRAP_GREETING_PREFIX: &str = "<dimo-private-bootstrap>";
pub const BOOTSTRAP_GREETING_SUFFIX: &str = "</dimo-private-bootstrap>";
const LEGACY_GOOGLE_SETUP_WAKE_PREFIX: &str = "[Google Setup]";
const LEGACY_NEEDS_YOU_RESOLVED_PREFIX: &str = "[NeedsYou Resolved]";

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
    pub(crate) read_pool: SqlitePool,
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
                .with_read_pool(read_pool.clone()),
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
            read_pool,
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
        connector_oauth.set_offer_cleanup_hook(Arc::new(
            move |bot_id: String, offer_id: String| {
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
                                &rt, &removed, binding_id,
                            );
                        }
                    }
                })
            },
        ));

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
        let mut after_turn_sub = events.subscribe_topic("conversation-after-turn");
        let mut rate_limit_sub = events.subscribe_topic("conversation-rate-limit");
        let mut bot_event_rx = self.event_tx.subscribe();
        let events_for_task = Arc::clone(&events);
        let runtime = self.clone();
        let remote_forwarder = PairedHostMcpForwarder::new(runtime.data_dir.clone());
        tokio::spawn(async move {
            let mut consecutive_remote_errors: HashMap<String, u32> = HashMap::new();
            let mut after_turn_closed = false;
            let mut rate_limit_closed = false;
            let mut bot_events_closed = false;
            let next_poll = tokio::time::sleep(REMOTE_WORKER_POLL_INTERVAL);
            tokio::pin!(next_poll);

            loop {
                if after_turn_closed && rate_limit_closed {
                    break;
                }
                tokio::select! {
                    recv_res = after_turn_sub.recv(), if !after_turn_closed => {
                        match recv_res {
                            Ok(event) => {
                                if event.channel.as_ref() == "conversation-after-turn"
                                    && let Ok(after_turn) =
                                        serde_json::from_str::<AfterTurnEvent>(&event.payload_json)
                                {
                                    let conv_id = after_turn.conversation_id;
                                    let turn_id = after_turn.turn_id;
                                    runtime.handle_group_round_after_turn_event(&after_turn).await;
                                    handle_worker_after_turn_event(&runtime, after_turn).await;
                                    deliver_pending_im_reply_for_turn(&runtime, conv_id, turn_id).await;
                                    emit_bot_changed_for_coordinator_conversation(
                                        &runtime.read_pool,
                                        &events_for_task,
                                        conv_id,
                                    )
                                    .await;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                tracing::debug!(
                                    skipped,
                                    "bot v2 after-turn topic bridge lagged; continuing with latest events"
                                );
                            }
                            Err(broadcast::error::RecvError::Closed) => {
                                after_turn_closed = true;
                            }
                        }
                    }
                    recv_res = rate_limit_sub.recv(), if !rate_limit_closed => {
                        match recv_res {
                            Ok(event) => {
                                if let Some(channel_conv_id) =
                                    event.channel.strip_prefix("conversation-rate-limit:")
                                    && let Ok(payload) =
                                        serde_json::from_str::<Value>(&event.payload_json)
                                {
                                    handle_worker_rate_limit_event(
                                        &runtime.read_pool,
                                        &runtime.workers,
                                        channel_conv_id,
                                        &payload,
                                    )
                                    .await;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                tracing::debug!(
                                    skipped,
                                    "bot v2 rate-limit topic bridge lagged; continuing with latest events"
                                );
                            }
                            Err(broadcast::error::RecvError::Closed) => {
                                rate_limit_closed = true;
                            }
                        }
                    }
                    bot_res = bot_event_rx.recv(), if !bot_events_closed => {
                        match bot_res {
                            Ok(BotHostEvent::BotWorkerUpdated { status, .. })
                                if !status.is_terminal() =>
                            {
                                let fast_deadline =
                                    tokio::time::Instant::now() + REMOTE_WORKER_POLL_INTERVAL;
                                if next_poll.as_ref().deadline() > fast_deadline {
                                    next_poll.as_mut().reset(fast_deadline);
                                }
                            }
                            Ok(_) => {}
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                let fast_deadline =
                                    tokio::time::Instant::now() + REMOTE_WORKER_POLL_INTERVAL;
                                if next_poll.as_ref().deadline() > fast_deadline {
                                    next_poll.as_mut().reset(fast_deadline);
                                }
                            }
                            Err(broadcast::error::RecvError::Closed) => {
                                bot_events_closed = true;
                            }
                        }
                    }
                    () = &mut next_poll => {
                        let remaining_active = reconcile_active_remote_workers_count(
                            &runtime,
                            &remote_forwarder,
                            &mut consecutive_remote_errors,
                        )
                        .await;
                        let delay = if remaining_active > 0 {
                            REMOTE_WORKER_POLL_INTERVAL
                        } else {
                            REMOTE_WORKER_IDLE_POLL_INTERVAL
                        };
                        next_poll.as_mut().reset(tokio::time::Instant::now() + delay);
                    }
                }
            }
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

        let runtime_for_space_collab = self.clone();
        let space_collaboration_handler: crate::bot_mcp_tools::SpaceCollaborationHandler = Arc::new(
            move |claims: Option<crate::bot_mcp_tools::BotMcpCallerClaims>,
                  tool_name: String,
                  args: Value| {
                let runtime = runtime_for_space_collab.clone();
                Box::pin(async move {
                    runtime
                        .handle_space_collaboration(claims, &tool_name, args)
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
        .with_google_setup_controller(google_setup_controller)
        .with_space_collaboration_handler(space_collaboration_handler);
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

pub(super) fn map_application_error_to_bot_error(err: application::ApplicationError) -> BotError {
    let envelope = err.into_envelope();
    match envelope.code {
        remote_protocol::ErrorCode::BadRequest => BotError::InvalidInput(envelope.message),
        remote_protocol::ErrorCode::NotFound => BotError::NotFound(envelope.message),
        _ => BotError::Internal(anyhow::anyhow!(envelope.message)),
    }
}
