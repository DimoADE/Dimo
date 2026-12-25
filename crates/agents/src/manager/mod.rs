use std::{
    collections::{BTreeMap, HashMap, HashSet},
    future::Future,
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use agent_client_protocol as acp;
use agent_client_protocol::{
    Agent, ConnectionTo, JsonRpcRequest, JsonRpcResponse,
    schema::{
        ProtocolVersion,
        v1::{
            AgentNotification, AgentRequest, AvailableCommand as AcpAvailableCommand,
            CancelNotification, ClientResponse, CloseSessionRequest, ContentBlock,
            CreateElicitationRequest, CreateElicitationResponse, CreateTerminalResponse,
            DeleteSessionRequest, ElicitationAcceptAction, ElicitationAction,
            ElicitationContentValue, ElicitationMode, ElicitationScope, ExtRequest, ExtResponse,
            ImageContent, Implementation, InitializeRequest, KillTerminalRequest,
            KillTerminalResponse, ListSessionsRequest, LoadSessionRequest, LoadSessionResponse,
            NewSessionRequest, NewSessionResponse, PermissionOptionKind, PromptRequest,
            ReleaseTerminalResponse, RequestPermissionOutcome, RequestPermissionRequest,
            RequestPermissionResponse, ResourceLink, ResumeSessionRequest, ResumeSessionResponse,
            SelectedPermissionOutcome, SessionConfigKind,
            SessionConfigOption as AcpSessionConfigOption, SessionConfigOptionCategory,
            SessionConfigOptionValue, SessionConfigSelectOption, SessionConfigSelectOptions,
            SessionConfigValueId, SessionId, SessionModeState, SessionNotification, SessionUpdate,
            SetSessionConfigOptionRequest, SetSessionModeRequest, TerminalId,
            TerminalOutputResponse, TextContent, ToolCallContent, ToolCallLocation,
            WaitForTerminalExitResponse,
        },
    },
};
use chrono::Utc;
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::{
    io::AsyncWriteExt,
    sync::{Mutex, RwLock, mpsc, oneshot},
    time::Instant,
};
use tokio_util::{
    compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt},
    io::ReaderStream,
};
use workspace_utils::{
    process::{
        ProcessTreeJob, group_spawn_no_window_with_job, kill_process_group,
        new_hidden_tokio_command,
    },
    proxy::{DetectedProxy, detect_proxy},
};

use crate::{
    AcpAuthStatusAdapter, AcpCapabilityNormalizer, AcpCapabilitySnapshot, AgentAutoApproveMode,
    AgentAvailableCommand, AgentConnectionId, AgentContentBlock, AgentElicitationId,
    AgentElicitationRequest, AgentElicitationResponse, AgentError, AgentErrorEvent, AgentEvent,
    AgentId, AgentKind, AgentListedSession, AgentPermissionId, AgentPermissionOption,
    AgentPermissionOptionKind, AgentPermissionRequest, AgentPermissionResponse, AgentPlan,
    AgentPromptFinished, AgentPromptId, AgentResult, AgentSessionConfigChoice,
    AgentSessionConfigOption, AgentSessionConfigOverride, AgentSessionControlsSnapshot,
    AgentSessionId, AgentSessionListPage, AgentSessionMode, AgentSteerOutcome, AgentSteerReceipt,
    AgentTerminalCreateRequest, AgentTerminalEnvVar, AgentTerminalExit, AgentToolCall,
    AgentToolCallUpdate, AgentUsage, SessionLaunchLock,
    conversation::SessionLoadFailureReason,
    decide_auto_permission_response,
    delegation_inject::{
        CompanionCapabilities, CompanionInjectionContext, CompanionInjectionList,
        DelegationInjector, InjectedRemoteMcpTransport,
    },
    grok_mcp::{self, GrokMcpTracker},
    grok_subagent::GrokSubagentTracker,
    grok_usage,
    pi_commands::{enrich_pi_available_commands, merge_available_command_lists},
    pi_trust::{PI_COMMAND_ENV, PI_CONFIG_DIR_ENV, PI_SESSION_DIR_ENV, PI_TRUST_WORKSPACE_ENV},
    session_config_guard::{
        self, GROK_MODELS_UPDATE_METHOD, GrokModelCatalog, asserted_from_preferred,
        check_asserted_config_drift, config_option_rejection, fold_grok_catalog_model_choices,
        parse_grok_model_catalog, preferred_controls_map,
    },
    session_notice,
    state::{AgentConnectionSnapshot, AgentConnectionStatus},
    terminal::agent_terminal_registry,
    usage_from_session_notification_params,
};

mod protocol;
mod requests;
mod runner;
mod terminal;
mod usage;

pub use protocol::normalize_agent_controls_snapshot;
pub(crate) use protocol::{ANTIGRAVITY_NO_MODELS_ERROR, controls_snapshot_from_acp_handshake};
use protocol::*;
use requests::*;
pub use runner::LeadingEdgeThrottle;
#[cfg(test)]
pub(crate) use runner::native_event_helpers::build_permission_details;
pub(crate) use runner::prepare_native_engine_launch_env;
use runner::*;
use terminal::*;
use usage::*;

#[derive(Debug, Clone)]
pub struct AgentConnectionLaunch {
    pub connection_id: AgentConnectionId,
    pub agent_id: AgentId,
    pub launch_lock: SessionLaunchLock,
    pub workspace_id: uuid::Uuid,
    pub working_dir: PathBuf,
    /// Workspace/project roots explicitly associated with this session. The
    /// runner forwards them only after ACP advertises additionalDirectories.
    pub additional_directories: Vec<PathBuf>,
    pub auto_approve_mode: AgentAutoApproveMode,
    pub env: HashMap<String, String>,
}

#[derive(Debug)]
pub enum AgentConnectionCommand {
    /// Create (or reuse) the concrete ACP session and return its authoritative
    /// controls. This is used by conversation-creation surfaces; it is not a
    /// throwaway capability probe.
    PrepareSession {
        session_id: AgentSessionId,
        preferences: crate::SessionControlPreferences,
        result_tx: oneshot::Sender<AgentResult<(String, AgentSessionControlsSnapshot)>>,
    },
    DiscardSession {
        session_id: AgentSessionId,
        result_tx: oneshot::Sender<AgentResult<()>>,
    },
    ResumeSession {
        session_id: AgentSessionId,
        external_session_id: String,
        preferences: crate::SessionControlPreferences,
        result_tx: oneshot::Sender<
            AgentResult<(
                String,
                AgentSessionControlsSnapshot,
                Option<crate::conversation::SessionRecoveryStrategy>,
            )>,
        >,
    },
    /// Fork the live ACP session (P1-4): the agent branches its context into a
    /// new server-side session; the returned id is the new (forked) session.
    ForkSession {
        session_id: AgentSessionId,
        fork_point: Option<crate::ForkPoint>,
        result_tx: oneshot::Sender<AgentResult<String>>,
    },
    ListSessions {
        cwd: Option<PathBuf>,
        cursor: Option<String>,
        result_tx: oneshot::Sender<AgentResult<AgentSessionListPage>>,
    },
    DeleteSession {
        external_session_id: String,
        result_tx: oneshot::Sender<AgentResult<()>>,
    },
    Prompt {
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        blocks: Vec<AgentContentBlock>,
        display_blocks: Option<Vec<AgentContentBlock>>,
        mode_override: Option<String>,
        config_overrides: Vec<AgentSessionConfigOverride>,
    },
    Cancel {
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        result_tx: oneshot::Sender<bool>,
    },
    Steer {
        session_id: AgentSessionId,
        expected_prompt_id: AgentPromptId,
        blocks: Vec<AgentContentBlock>,
        display_blocks: Option<Vec<AgentContentBlock>>,
        result_tx: oneshot::Sender<AgentResult<AgentSteerReceipt>>,
    },
    RespondPermission {
        permission_id: String,
        response: AgentPermissionResponse,
    },
    SetAutoApproveMode {
        mode: AgentAutoApproveMode,
    },
    RespondElicitation {
        elicitation_id: String,
        response: AgentElicitationResponse,
    },
    /// Switch the live ACP session's mode immediately (`session/set_mode`),
    /// outside the prompt lifecycle. Mid-turn requests are rejected so the
    /// command loop never blocks on an agent that answers slowly while
    /// streaming; callers fall back to a next-turn override.
    SetSessionMode {
        session_id: AgentSessionId,
        mode_id: String,
        result_tx: oneshot::Sender<AgentResult<AgentSessionControlsSnapshot>>,
    },
    /// Change one agent-advertised config option immediately
    /// (`session/set_config_option`, e.g. model / permission mode).
    SetSessionConfigOption {
        session_id: AgentSessionId,
        key: String,
        value: serde_json::Value,
        result_tx: oneshot::Sender<AgentResult<AgentSessionControlsSnapshot>>,
    },
    /// Send a session goal control action (`pause`, `clear`, `set`, `resume`)
    /// over `_session/goal` or legacy `_codex/session/goal_control`.
    GoalControl {
        session_id: AgentSessionId,
        action: String,
        result_tx: oneshot::Sender<AgentResult<crate::GoalControlReceipt>>,
    },
    /// Stop a background async task over `_session/async_task/stop`.
    StopAsyncTask {
        session_id: AgentSessionId,
        task_id: String,
        result_tx: oneshot::Sender<AgentResult<bool>>,
    },
    /// Atomically rewind turns on a flagship native engine session (`thread/rollback`
    /// on Codex or `session/revert` on Claude).
    RollbackTurns {
        session_id: AgentSessionId,
        num_turns: u32,
        checkpoint_point: Option<String>,
        git_ref: Option<String>,
        commit_oid: Option<String>,
        result_tx: oneshot::Sender<AgentResult<()>>,
    },
    Disconnect,
}

#[derive(Debug, Clone, Default)]
pub struct IdleSweepOptions {
    pub idle_timeout: Duration,
    pub extended: Option<(HashSet<AgentSessionId>, Duration)>,
    /// Standby prewarm connection IDs managed by `AgentPrewarmPool` (excluded
    /// from session idle sweeps so standby slots follow their own tighter TTL).
    pub exclude_connection_ids: HashSet<AgentConnectionId>,
    /// Optional soft cap on total live connections under High pressure. When the
    /// remaining live connection count still exceeds this cap after TTL expiry,
    /// evict the least-recently-used (oldest `last_activity`) idle connections
    /// first until at or below the cap. Active/busy connections are NEVER evicted.
    pub lru_live_connection_cap: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedAgentConnectionSnapshot {
    pub connection_id: AgentConnectionId,
    pub agent_id: AgentId,
    pub launch_lock: SessionLaunchLock,
    pub workspace_id: uuid::Uuid,
    pub working_dir: PathBuf,
    pub additional_directories: Vec<PathBuf>,
    pub auto_approve_mode: AgentAutoApproveMode,
    pub env: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct AgentConnectionManagerEvent {
    pub connection_id: AgentConnectionId,
    pub session_id: Option<AgentSessionId>,
    pub prompt_id: Option<AgentPromptId>,
    pub event: AgentEvent,
}

/// Hard cap for the ACP → runtime event pump. Senders use `try_send` and never
/// block the ACP read loop: a blocking send stalled every concurrent session
/// at "生成中" when persist was slow.
pub const MANAGER_EVENT_BUFFER: usize = 8192;

/// High-volume deltas are dropped once this many events are already queued, so
/// a terminal event can still enter the channel before the hard cap.
pub const MANAGER_EVENT_SOFT_CAP: usize = 1024;

#[derive(Debug, Clone)]
pub struct ManagerEventSender {
    tx: mpsc::Sender<AgentConnectionManagerEvent>,
    /// Unbounded overflow strictly for non-sheddable control/terminal events
    /// (`PromptFinished`, `Error`, `PermissionRequested`, `ConnectionStatusChanged`,
    /// `ElicitationRequested`, etc.) when the bounded `tx` channel reaches
    /// `MANAGER_EVENT_BUFFER`, ensuring a turn can never wedge permanently in
    /// `running` under extreme backpressure.
    overflow_tx: mpsc::UnboundedSender<AgentConnectionManagerEvent>,
    overflow_len: Arc<AtomicUsize>,
    overflowed: Arc<AtomicUsize>,
    dropped: Arc<AtomicUsize>,
}

pub struct ManagerEventReceiver {
    rx: mpsc::Receiver<AgentConnectionManagerEvent>,
    overflow_rx: mpsc::UnboundedReceiver<AgentConnectionManagerEvent>,
    overflow_len: Arc<AtomicUsize>,
    rx_closed: bool,
    overflow_rx_closed: bool,
}

impl ManagerEventReceiver {
    pub async fn recv(&mut self) -> Option<AgentConnectionManagerEvent> {
        if let Ok(event) = self.rx.try_recv() {
            return Some(event);
        }
        if let Ok(event) = self.overflow_rx.try_recv() {
            self.overflow_len.fetch_sub(1, Ordering::AcqRel);
            return Some(event);
        }
        loop {
            tokio::select! {
                biased;
                maybe_event = self.rx.recv(), if !self.rx_closed => {
                    match maybe_event {
                        Some(event) => return Some(event),
                        None => self.rx_closed = true,
                    }
                }
                maybe_event = self.overflow_rx.recv(), if !self.overflow_rx_closed => {
                    match maybe_event {
                        Some(event) => {
                            self.overflow_len.fetch_sub(1, Ordering::AcqRel);
                            return Some(event);
                        }
                        None => self.overflow_rx_closed = true,
                    }
                }
                else => return None,
            }
        }
    }

    pub fn try_recv(&mut self) -> Result<AgentConnectionManagerEvent, mpsc::error::TryRecvError> {
        match self.rx.try_recv() {
            Ok(event) => Ok(event),
            Err(rx_err) => match self.overflow_rx.try_recv() {
                Ok(event) => {
                    self.overflow_len.fetch_sub(1, Ordering::AcqRel);
                    Ok(event)
                }
                Err(overflow_err) => {
                    if matches!(rx_err, mpsc::error::TryRecvError::Disconnected)
                        && matches!(overflow_err, mpsc::error::TryRecvError::Disconnected)
                    {
                        Err(mpsc::error::TryRecvError::Disconnected)
                    } else {
                        Err(mpsc::error::TryRecvError::Empty)
                    }
                }
            },
        }
    }
}

fn tool_call_status_is_terminal(status: Option<&str>) -> bool {
    matches!(
        status.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("completed" | "failed" | "cancelled" | "canceled" | "denied" | "error")
    )
}

fn manager_event_is_sheddable(event: &AgentEvent) -> bool {
    match event {
        AgentEvent::ToolCallUpdate { update } => {
            !tool_call_status_is_terminal(update.status.as_deref())
        }
        AgentEvent::MessageChunk { .. }
        | AgentEvent::ThoughtChunk { .. }
        | AgentEvent::Usage { .. }
        | AgentEvent::RawAcpDiagnostic { .. }
        | AgentEvent::RequestActivity { .. }
        | AgentEvent::TerminalOutput { .. } => true,
        _ => false,
    }
}

impl ManagerEventSender {
    fn emit(&self, event: AgentConnectionManagerEvent) {
        if manager_event_is_sheddable(&event.event) {
            if self.overflow_len.load(Ordering::Acquire) > 0
                || self.tx.max_capacity().saturating_sub(self.tx.capacity())
                    >= MANAGER_EVENT_SOFT_CAP
            {
                self.note_drop();
                return;
            }
            match self.tx.try_send(event) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => self.note_drop(),
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    tracing::debug!("ACP manager event outlet closed");
                }
            }
            return;
        }

        // Non-sheddable control/terminal event: preserve FIFO behind any already
        // overflowed events, otherwise try the bounded channel first and spill to
        // `overflow_tx` rather than ever dropping the event.
        if self.overflow_len.load(Ordering::Acquire) > 0 {
            self.send_overflow(event);
            return;
        }
        match self.tx.try_send(event) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(event)) => self.send_overflow(event),
            Err(mpsc::error::TrySendError::Closed(_)) => {
                tracing::debug!("ACP manager event outlet closed");
            }
        }
    }

    fn send_overflow(&self, event: AgentConnectionManagerEvent) {
        self.overflow_len.fetch_add(1, Ordering::AcqRel);
        if self.overflow_tx.send(event).is_err() {
            self.overflow_len.fetch_sub(1, Ordering::AcqRel);
            tracing::debug!("ACP manager overflow event outlet closed");
            return;
        }
        let overflowed = self
            .overflowed
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        if overflowed == 1 || overflowed.is_power_of_two() {
            tracing::warn!(
                overflowed,
                "ACP manager bounded event channel saturated; preserved non-sheddable control/terminal event via overflow queue"
            );
        }
    }

    fn note_drop(&self) {
        let dropped = self
            .dropped
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        if dropped == 1 || dropped.is_power_of_two() {
            tracing::debug!(
                dropped,
                "shedding high-volume ACP manager event so the pump cannot retain the stream"
            );
        }
    }
}

pub fn manager_event_channel() -> (ManagerEventSender, ManagerEventReceiver) {
    let (tx, rx) = mpsc::channel(MANAGER_EVENT_BUFFER);
    let (overflow_tx, overflow_rx) = mpsc::unbounded_channel();
    let overflow_len = Arc::new(AtomicUsize::new(0));
    (
        ManagerEventSender {
            tx,
            overflow_tx,
            overflow_len: Arc::clone(&overflow_len),
            overflowed: Arc::new(AtomicUsize::new(0)),
            dropped: Arc::new(AtomicUsize::new(0)),
        },
        ManagerEventReceiver {
            rx,
            overflow_rx,
            overflow_len,
            rx_closed: false,
            overflow_rx_closed: false,
        },
    )
}

fn send_manager_event(tx: &ManagerEventSender, event: AgentConnectionManagerEvent) {
    if let AgentEvent::RawAcpDiagnostic { raw } = &event.event
        && let Some(notice) = session_notice::notice_from_diagnostic_payload(raw)
    {
        tracing::warn!(
            connection_id = %event.connection_id,
            session_id = ?event.session_id,
            title = %notice.title,
            message = notice.message.as_deref().unwrap_or(""),
            severity = %notice.severity,
            "ACP session notice"
        );
    }
    tx.emit(event);
}

#[derive(Debug)]
struct ManagedAgentConnection {
    snapshot: ManagedAgentConnectionSnapshot,
    cmd_tx: mpsc::Sender<AgentConnectionCommand>,
    capabilities: Arc<RwLock<AcpCapabilitySnapshot>>,
    session_map: Arc<RwLock<HashMap<AgentSessionId, String>>>,
    session_controls: Arc<RwLock<HashMap<AgentSessionId, SessionControlState>>>,
    last_activity: Arc<std::sync::Mutex<Instant>>,
    active_prompt: Arc<Mutex<Option<(AgentSessionId, AgentPromptId)>>>,
    pending_session_id: Arc<Mutex<Option<AgentSessionId>>>,
    pending_permissions: Arc<Mutex<HashMap<String, PendingPermission>>>,
    pending_elicitations: Arc<Mutex<HashMap<String, PendingElicitation>>>,
    child_pid: Arc<std::sync::Mutex<Option<u32>>>,
    process_job: Arc<std::sync::Mutex<Option<ProcessTreeJob>>>,
    status: Arc<std::sync::Mutex<AgentConnectionStatus>>,
    additional_directories: Arc<RwLock<Vec<PathBuf>>>,
    bound_additional_directories: Arc<RwLock<HashMap<AgentSessionId, Vec<PathBuf>>>>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Debug)]
pub struct AgentConnectionManager {
    connections: Mutex<HashMap<AgentConnectionId, ManagedAgentConnection>>,
    /// Shared live `workspace_id` slot per connection, shared with each
    /// `AgentConnectionRunner` so `rebind_workspace_id` updates both atomically.
    workspace_ids: std::sync::Mutex<HashMap<AgentConnectionId, Arc<std::sync::Mutex<uuid::Uuid>>>>,
    event_tx: ManagerEventSender,
    driver_enabled: bool,
    /// Installed once at startup. Lets the app splice a companion MCP server
    /// (the delegation companion) into each connection's `session/new`.
    delegation_injector: OnceLock<Arc<dyn DelegationInjector>>,
    /// Coordinator for official Claude Prompt Cache warm-preservation (`/compact`
    /// 2 minutes prior to cache TTL expiry when context >= 100k tokens).
    idle_compaction: Arc<crate::idle_compaction::IdleCompaction>,
}

impl Default for AgentConnectionManager {
    fn default() -> Self {
        let (event_tx, _event_rx) = manager_event_channel();
        Self::new(event_tx)
    }
}

impl AgentConnectionManager {
    pub fn new(event_tx: ManagerEventSender) -> Self {
        Self::new_with_driver(event_tx, true)
    }

    pub fn new_with_driver(event_tx: ManagerEventSender, driver_enabled: bool) -> Self {
        Self {
            connections: Mutex::new(HashMap::new()),
            workspace_ids: std::sync::Mutex::new(HashMap::new()),
            event_tx,
            driver_enabled,
            delegation_injector: OnceLock::new(),
            idle_compaction: Arc::new(crate::idle_compaction::IdleCompaction::default()),
        }
    }

    pub fn idle_compaction(&self) -> &Arc<crate::idle_compaction::IdleCompaction> {
        &self.idle_compaction
    }

    /// Install the companion injector (called once at startup, before any
    /// connection is registered).
    pub fn install_delegation_injector(&self, injector: Arc<dyn DelegationInjector>) {
        let _ = self.delegation_injector.set(injector);
    }

    /// Spawn the connection task and return a readiness receiver. The receiver
    /// resolves `Ok(())` once the ACP handshake (InitializeRequest) succeeds, and
    /// resolves with an error (or a dropped-sender `RecvError`) on any spawn /
    /// handshake failure. `connect` awaits it so a connection is only ever marked
    /// Ready after the agent is actually reachable — no more "false Ready" that
    /// silently swallows the first prompt.
    pub async fn register_connection(
        &self,
        launch: AgentConnectionLaunch,
    ) -> (
        ManagedAgentConnectionSnapshot,
        oneshot::Receiver<AgentResult<()>>,
    ) {
        let (cmd_tx, cmd_rx) = mpsc::channel::<AgentConnectionCommand>(32);
        let (ready_tx, ready_rx) = oneshot::channel::<AgentResult<()>>();
        let snapshot = ManagedAgentConnectionSnapshot {
            connection_id: launch.connection_id,
            agent_id: launch.agent_id,
            launch_lock: launch.launch_lock,
            workspace_id: launch.workspace_id,
            working_dir: launch.working_dir,
            additional_directories: launch.additional_directories,
            auto_approve_mode: launch.auto_approve_mode,
            env: launch.env,
        };
        let runner = AgentConnectionRunner::new(
            snapshot.clone(),
            self.event_tx.clone(),
            self.delegation_injector.get().cloned(),
        )
        .with_idle_compaction(Arc::clone(&self.idle_compaction));
        let workspace_id = Arc::clone(&runner.workspace_id);
        let capabilities = Arc::clone(&runner.capabilities);
        let session_map = Arc::clone(&runner.session_map);
        let session_controls = Arc::clone(&runner.session_controls);
        let last_activity = Arc::clone(&runner.last_activity);
        let active_prompt = Arc::clone(&runner.active_prompt);
        let pending_session_id = Arc::clone(&runner.pending_session_id);
        let pending_permissions = Arc::clone(&runner.pending_permissions);
        let pending_elicitations = Arc::clone(&runner.pending_elicitations);
        let child_pid = Arc::clone(&runner.child_pid);
        let process_job = Arc::clone(&runner.process_job);
        let status = Arc::clone(&runner.status);
        let additional_directories = Arc::clone(&runner.additional_directories);
        let bound_additional_directories = Arc::clone(&runner.bound_additional_directories);

        let task = if self.driver_enabled {
            tokio::spawn(async move {
                runner.run(cmd_rx, ready_tx).await;
            })
        } else {
            // The in-memory driver has no process to spawn / handshake — it's
            // ready the moment it's registered.
            *status.lock().unwrap_or_else(|e| e.into_inner()) = AgentConnectionStatus::Ready;
            let _ = ready_tx.send(Ok(()));
            tokio::spawn(async move {
                runner.run_in_memory(cmd_rx).await;
            })
        };

        self.workspace_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(snapshot.connection_id, workspace_id);

        self.connections.lock().await.insert(
            snapshot.connection_id,
            ManagedAgentConnection {
                snapshot: snapshot.clone(),
                cmd_tx,
                capabilities,
                session_map,
                session_controls,
                last_activity,
                active_prompt,
                pending_session_id,
                pending_permissions,
                pending_elicitations,
                child_pid,
                process_job,
                status,
                additional_directories,
                bound_additional_directories,
                task,
            },
        );

        (snapshot, ready_rx)
    }

    pub async fn connection_capabilities(
        &self,
        connection_id: AgentConnectionId,
    ) -> AgentResult<AcpCapabilitySnapshot> {
        let capabilities = self
            .connections
            .lock()
            .await
            .get(&connection_id)
            .map(|connection| Arc::clone(&connection.capabilities))
            .ok_or_else(|| AgentError::ConnectionNotFound(connection_id.to_string()))?;
        Ok(capabilities.read().await.clone())
    }

    pub async fn send_prompt(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        blocks: Vec<AgentContentBlock>,
        mode_override: Option<String>,
        config_overrides: Vec<AgentSessionConfigOverride>,
    ) -> AgentResult<()> {
        self.send_prompt_with_display_blocks(
            connection_id,
            session_id,
            prompt_id,
            blocks,
            None,
            mode_override,
            config_overrides,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_prompt_with_display_blocks(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        blocks: Vec<AgentContentBlock>,
        display_blocks: Option<Vec<AgentContentBlock>>,
        mode_override: Option<String>,
        config_overrides: Vec<AgentSessionConfigOverride>,
    ) -> AgentResult<()> {
        if !self.has_connection(connection_id).await {
            return Err(AgentError::ConnectionNotFound(connection_id.to_string()));
        }
        let bound = self
            .bound_acp_session_id(connection_id, session_id)
            .await
            .filter(|id| crate::runtime::is_live_bound_session_id(id));
        if bound.is_none() {
            crate::session_bind_metrics::record_prompt_unbound(session_id.0);
            return Err(AgentError::AcpSessionNotBound);
        }
        self.send_command(
            connection_id,
            AgentConnectionCommand::Prompt {
                session_id,
                prompt_id,
                blocks,
                display_blocks,
                mode_override,
                config_overrides,
            },
        )
        .await
    }

    /// Dynamically updates the live `additional_directories` list for an active
    /// connection without interrupting any in-flight turn. Subsequent turns on
    /// native engines receive the updated list directly, and ACP connections
    /// rebind via `session/resume` / `session/load` when the server advertises
    /// `additionalDirectories`.
    pub async fn set_additional_directories(
        &self,
        connection_id: AgentConnectionId,
        additional_directories: Vec<PathBuf>,
    ) -> AgentResult<()> {
        let normalized = runner::normalize_additional_directories(&additional_directories);
        let dirs_lock = {
            let mut connections = self.connections.lock().await;
            let connection = connections
                .get_mut(&connection_id)
                .ok_or_else(|| AgentError::ConnectionNotFound(connection_id.to_string()))?;
            connection.snapshot.additional_directories = normalized.clone();
            Arc::clone(&connection.additional_directories)
        };
        *dirs_lock.write().await = normalized;
        Ok(())
    }

    /// Returns the live `additional_directories` list currently configured for
    /// `connection_id`.
    pub async fn additional_directories(
        &self,
        connection_id: AgentConnectionId,
    ) -> AgentResult<Vec<PathBuf>> {
        let dirs_lock = {
            let connections = self.connections.lock().await;
            let connection = connections
                .get(&connection_id)
                .ok_or_else(|| AgentError::ConnectionNotFound(connection_id.to_string()))?;
            Arc::clone(&connection.additional_directories)
        };
        Ok(dirs_lock.read().await.clone())
    }

    pub async fn bind_known_acp_session(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        acp_session_id: String,
    ) {
        if !crate::is_restorable_acp_session_id(&acp_session_id) {
            return;
        }
        let (session_map, dirs_lock, bound_dirs_lock) = {
            let connections = self.connections.lock().await;
            let Some(connection) = connections.get(&connection_id) else {
                return;
            };
            if connection.task.is_finished() {
                return;
            }
            (
                Arc::clone(&connection.session_map),
                Arc::clone(&connection.additional_directories),
                Arc::clone(&connection.bound_additional_directories),
            )
        };
        session_map.write().await.insert(session_id, acp_session_id);
        let current_dirs = dirs_lock.read().await.clone();
        bound_dirs_lock
            .write()
            .await
            .entry(session_id)
            .or_insert(current_dirs);
    }

    pub async fn cancel_prompt(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
    ) -> AgentResult<()> {
        let (result_tx, result_rx) = oneshot::channel();
        let acknowledged = match self
            .send_command(
                connection_id,
                AgentConnectionCommand::Cancel {
                    session_id,
                    prompt_id,
                    result_tx,
                },
            )
            .await
        {
            Ok(()) => result_rx.await.unwrap_or(false),
            Err(AgentError::ConnectionNotFound(id)) => {
                return Err(AgentError::ConnectionNotFound(id));
            }
            Err(_) => false,
        };
        if !acknowledged {
            let _ = self.disconnect(connection_id).await;
        }
        Ok(())
    }

    pub async fn steer_prompt(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        expected_prompt_id: AgentPromptId,
        blocks: Vec<AgentContentBlock>,
    ) -> AgentResult<AgentSteerReceipt> {
        self.steer_prompt_with_display_blocks(
            connection_id,
            session_id,
            expected_prompt_id,
            blocks,
            None,
        )
        .await
    }

    pub async fn steer_prompt_with_display_blocks(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        expected_prompt_id: AgentPromptId,
        blocks: Vec<AgentContentBlock>,
        display_blocks: Option<Vec<AgentContentBlock>>,
    ) -> AgentResult<AgentSteerReceipt> {
        if !self.connection_capabilities(connection_id).await?.steering {
            return Err(AgentError::SteeringUnsupported);
        }
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::Steer {
                session_id,
                expected_prompt_id,
                blocks,
                display_blocks,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before steering was acknowledged".into())
        })?
    }

    pub async fn respond_permission(
        &self,
        connection_id: AgentConnectionId,
        permission_id: AgentPermissionId,
        response: AgentPermissionResponse,
    ) -> AgentResult<()> {
        self.send_command(
            connection_id,
            AgentConnectionCommand::RespondPermission {
                permission_id: permission_id.to_string(),
                response,
            },
        )
        .await
    }

    pub async fn set_auto_approve_mode(
        &self,
        connection_id: AgentConnectionId,
        mode: AgentAutoApproveMode,
    ) -> AgentResult<()> {
        if let Some(connection) = self.connections.lock().await.get_mut(&connection_id) {
            connection.snapshot.auto_approve_mode = mode;
        }
        self.send_command(
            connection_id,
            AgentConnectionCommand::SetAutoApproveMode { mode },
        )
        .await
    }

    pub async fn permission_allows_auto_approve_persistence(
        &self,
        connection_id: AgentConnectionId,
        permission_id: AgentPermissionId,
    ) -> bool {
        let handles = {
            let guard = self.connections.lock().await;
            guard.get(&connection_id).map(|connection| {
                (
                    Arc::clone(&connection.pending_permissions),
                    Arc::clone(&connection.session_controls),
                )
            })
        };
        let Some((pending_permissions, session_controls)) = handles else {
            return true;
        };
        let perm_key = permission_id.to_string();
        let entry = {
            let guard = pending_permissions.lock().await;
            guard
                .get(&perm_key)
                .map(|pending| (pending.title.clone(), pending.session_id))
        };
        let Some((title, session_id)) = entry else {
            return true;
        };
        !(AgentConnectionRunner::is_plan_approval_tool(&title)
            || AgentConnectionRunner::session_controls_in_plan_mode(&session_controls, session_id)
                .await)
    }

    pub async fn respond_elicitation(
        &self,
        connection_id: AgentConnectionId,
        elicitation_id: AgentElicitationId,
        response: AgentElicitationResponse,
    ) -> AgentResult<()> {
        self.send_command(
            connection_id,
            AgentConnectionCommand::RespondElicitation {
                elicitation_id: elicitation_id.to_string(),
                response,
            },
        )
        .await
    }

    async fn session_prep_timeout_for_connection(
        &self,
        connection_id: AgentConnectionId,
    ) -> Duration {
        let connections = self.connections.lock().await;
        match connections.get(&connection_id) {
            Some(connection) => session_prep_timeout_for_agent(
                &connection.snapshot.agent_id,
                &connection.snapshot.env,
            ),
            None => session_prep_timeout(),
        }
    }

}

mod sessions;
pub use sessions::ActiveWorkSummary;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod p0_stability_tests;
