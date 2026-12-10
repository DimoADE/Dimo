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

pub(crate) use protocol::controls_snapshot_from_acp_handshake;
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

    pub async fn resume_session(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        external_session_id: impl Into<String>,
        preferences: crate::SessionControlPreferences,
    ) -> AgentResult<(
        String,
        AgentSessionControlsSnapshot,
        Option<crate::conversation::SessionRecoveryStrategy>,
    )> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::ResumeSession {
                session_id,
                external_session_id: external_session_id.into(),
                preferences,
                result_tx,
            },
        )
        .await?;
        let timeout = self
            .session_prep_timeout_for_connection(connection_id)
            .await;
        await_command_result(
            result_rx,
            timeout,
            "agent connection closed before session resume completed",
            format_session_prep_timeout_error(timeout),
        )
        .await
    }

    pub async fn prepare_session(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        preferences: crate::SessionControlPreferences,
    ) -> AgentResult<(String, AgentSessionControlsSnapshot)> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::PrepareSession {
                session_id,
                preferences,
                result_tx,
            },
        )
        .await?;
        let timeout = self
            .session_prep_timeout_for_connection(connection_id)
            .await;
        await_command_result(
            result_rx,
            timeout,
            "agent connection closed before ACP session preparation completed",
            format_session_prep_timeout_error(timeout),
        )
        .await
    }

    pub async fn discard_session(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
    ) -> AgentResult<()> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::DiscardSession {
                session_id,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime(
                "agent connection closed before prepared session cleanup completed".into(),
            )
        })?
    }

    /// Fork the live ACP session, returning the new (forked) external session id.
    /// Errors if the agent did not advertise `session/fork` support at handshake.
    pub async fn fork_session(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        fork_point: Option<crate::ForkPoint>,
    ) -> AgentResult<String> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::ForkSession {
                session_id,
                fork_point,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before session fork completed".into())
        })?
    }

    pub async fn list_sessions(
        &self,
        connection_id: AgentConnectionId,
        cwd: Option<PathBuf>,
        cursor: Option<String>,
    ) -> AgentResult<AgentSessionListPage> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::ListSessions {
                cwd,
                cursor,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before session list completed".into())
        })?
    }

    pub async fn delete_session(
        &self,
        connection_id: AgentConnectionId,
        external_session_id: impl Into<String>,
    ) -> AgentResult<()> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::DeleteSession {
                external_session_id: external_session_id.into(),
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before session delete completed".into())
        })?
    }

    /// Immediately switch the session's mode via ACP `session/set_mode`
    /// (matched against the modes the agent advertised). Errors while a turn is
    /// in flight — callers keep the choice as a next-turn override instead.
    pub async fn set_session_mode(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        mode_id: impl Into<String>,
    ) -> AgentResult<AgentSessionControlsSnapshot> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::SetSessionMode {
                session_id,
                mode_id: mode_id.into(),
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime(
                "agent connection closed before session mode change completed".into(),
            )
        })?
    }

    /// Immediately change one agent-advertised config option (model, permission
    /// mode, …) via ACP `session/set_config_option`. Same in-flight-turn caveat
    /// as [`Self::set_session_mode`].
    pub async fn set_session_config_option(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        key: impl Into<String>,
        value: serde_json::Value,
    ) -> AgentResult<AgentSessionControlsSnapshot> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::SetSessionConfigOption {
                session_id,
                key: key.into(),
                value,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime(
                "agent connection closed before session config change completed".into(),
            )
        })?
    }

    pub async fn goal_control(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        action: impl Into<String>,
    ) -> AgentResult<crate::GoalControlReceipt> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::GoalControl {
                session_id,
                action: action.into(),
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before goal control completed".into())
        })?
    }

    pub async fn stop_async_task(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        task_id: impl Into<String>,
    ) -> AgentResult<bool> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::StopAsyncTask {
                session_id,
                task_id: task_id.into(),
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before async task stop completed".into())
        })?
    }

    pub async fn disconnect(&self, connection_id: AgentConnectionId) -> AgentResult<()> {
        let connection = self.connections.lock().await.remove(&connection_id);
        let Some(connection) = connection else {
            return Err(AgentError::ConnectionNotFound(connection_id.to_string()));
        };
        self.disconnect_removed_connection(connection_id, connection)
            .await
    }

    async fn disconnect_removed_connection(
        &self,
        connection_id: AgentConnectionId,
        connection: ManagedAgentConnection,
    ) -> AgentResult<()> {
        self.workspace_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&connection_id);
        let is_connecting = *connection.status.lock().unwrap_or_else(|e| e.into_inner())
            == AgentConnectionStatus::Connecting;
        // A closed command channel means the process task is already exiting;
        // it is still safe and necessary to join it. When still in startup
        // handshake (`Connecting`), `cmd_rx` is not polled yet, so skip the
        // join timeout and abort immediately so `ready_rx` wakes without delay.
        if !is_connecting {
            let _ = connection
                .cmd_tx
                .send(AgentConnectionCommand::Disconnect)
                .await;
        }
        let mut task = connection.task;
        let join_result = if is_connecting {
            None
        } else {
            tokio::time::timeout(DISCONNECT_JOIN_TIMEOUT, &mut task)
                .await
                .ok()
        };
        match join_result {
            Some(result) => result.map_err(|error| {
                AgentError::Runtime(format!("agent connection task failed: {error}"))
            }),
            None => {
                task.abort();
                let _ = task.await;
                let _ = connection.child_pid.lock().unwrap().take();
                if let Some(job) = connection.process_job.lock().unwrap().take() {
                    let _ = job.terminate();
                }
                let mut session_ids: std::collections::HashSet<AgentSessionId> = connection
                    .session_map
                    .read()
                    .await
                    .keys()
                    .copied()
                    .collect();
                let pending_permissions = {
                    let mut guard = connection.pending_permissions.lock().await;
                    guard.drain().map(|(_, p)| p).collect::<Vec<_>>()
                };
                for pending in pending_permissions {
                    session_ids.insert(pending.session_id);
                    let response = AgentPermissionResponse::Cancelled;
                    let _ = pending.tx.send(response.clone());
                    send_manager_event(
                        &self.event_tx,
                        AgentConnectionManagerEvent {
                            connection_id,
                            session_id: Some(pending.session_id),
                            prompt_id: None,
                            event: AgentEvent::PermissionResponded {
                                permission_id: pending.permission_id,
                                response,
                                auto: false,
                            },
                        },
                    );
                }
                let pending_elicitations = {
                    let mut guard = connection.pending_elicitations.lock().await;
                    guard.drain().map(|(_, p)| p).collect::<Vec<_>>()
                };
                for pending in pending_elicitations {
                    session_ids.insert(pending.session_id);
                    let response = AgentElicitationResponse::Cancel;
                    let _ = pending.tx.send(response.clone());
                    send_manager_event(
                        &self.event_tx,
                        AgentConnectionManagerEvent {
                            connection_id,
                            session_id: Some(pending.session_id),
                            prompt_id: None,
                            event: AgentEvent::ElicitationResponded {
                                elicitation_id: pending.elicitation_id,
                                response,
                            },
                        },
                    );
                }
                if let Some((session_id, prompt_id)) = connection.active_prompt.lock().await.take()
                {
                    session_ids.insert(session_id);
                    send_manager_event(
                        &self.event_tx,
                        AgentConnectionManagerEvent {
                            connection_id,
                            session_id: Some(session_id),
                            prompt_id: Some(prompt_id),
                            event: AgentEvent::Error {
                                error: AgentErrorEvent {
                                    message: CONNECTION_CLOSED_TURN_MESSAGE.to_string(),
                                    code: Some("connection_closed".to_string()),
                                    raw: None,
                                },
                            },
                        },
                    );
                }
                for session_id in session_ids {
                    agent_terminal_registry()
                        .release_all_for_session(session_id)
                        .await;
                }
                Ok(())
            }
        }
    }

    /// Synchronously abort all active connection tasks and force-kill their OS
    /// process trees on application exit.
    pub fn kill_all_processes_on_exit(&self) {
        let mut jobs = Vec::new();
        self.workspace_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        if let Ok(mut connections) = self.connections.try_lock() {
            for (_, connection) in connections.drain() {
                let _ = connection
                    .cmd_tx
                    .try_send(AgentConnectionCommand::Disconnect);
                connection.task.abort();
                if let Ok(mut pid_guard) = connection.child_pid.lock() {
                    let _ = pid_guard.take();
                }
                if let Ok(mut job_guard) = connection.process_job.lock()
                    && let Some(job) = job_guard.take()
                {
                    jobs.push(job);
                }
            }
        }
        for job in jobs {
            let _ = job.terminate();
        }
    }

    pub async fn list_connections(&self) -> Vec<ManagedAgentConnectionSnapshot> {
        self.connections
            .lock()
            .await
            .values()
            .map(|connection| connection.snapshot.clone())
            .collect()
    }

    pub async fn has_connection(&self, connection_id: AgentConnectionId) -> bool {
        self.connections
            .lock()
            .await
            .get(&connection_id)
            .is_some_and(|connection| !connection.task.is_finished())
    }

    /// The ACP session id currently bound to this host conversation, if the
    /// connection is still live and `session/new` / `session/resume` has completed.
    /// An unbound mapping means the next turn must resume the stored external id
    /// on a fresh process — not call `session/new` on a wedged connection.
    pub async fn bound_acp_session_id(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
    ) -> Option<String> {
        let session_map = {
            let connections = self.connections.lock().await;
            let connection = connections.get(&connection_id)?;
            if connection.task.is_finished() {
                return None;
            }
            Arc::clone(&connection.session_map)
        };
        session_map.read().await.get(&session_id).cloned()
    }

    pub async fn touch(&self, connection_id: AgentConnectionId) -> AgentResult<()> {
        let connections = self.connections.lock().await;
        let connection = connections
            .get(&connection_id)
            .ok_or_else(|| AgentError::ConnectionNotFound(connection_id.to_string()))?;
        if connection.task.is_finished() {
            return Err(AgentError::ConnectionNotFound(connection_id.to_string()));
        }
        *connection
            .last_activity
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Instant::now();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) async fn last_activity_elapsed(
        &self,
        connection_id: AgentConnectionId,
    ) -> Option<Duration> {
        let connections = self.connections.lock().await;
        let connection = connections.get(&connection_id)?;
        Some(
            connection
                .last_activity
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .elapsed(),
        )
    }

    #[cfg(test)]
    pub(crate) async fn set_last_activity_elapsed(
        &self,
        connection_id: AgentConnectionId,
        elapsed: Duration,
    ) {
        let connections = self.connections.lock().await;
        if let Some(connection) = connections.get(&connection_id) {
            *connection
                .last_activity
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Instant::now() - elapsed;
        }
    }

    /// Disconnect Ready connections that have been idle past `idle_timeout`.
    /// Skips in-flight turns (including the ADR-0071 cancel window), pending
    /// permission prompts, and connections that are not Ready.
    pub async fn sweep_idle(&self, idle_timeout: Duration) -> usize {
        self.sweep_idle_with_extended(idle_timeout, None).await
    }

    /// Collect `(connection_id, session_id)` pairs whose Anthropic Prompt Cache
    /// is ready for `/compact` warm-preservation while the connection is idle.
    pub async fn collect_idle_compaction_targets(
        &self,
    ) -> Vec<(AgentConnectionId, AgentSessionId)> {
        let candidates = {
            let connections = self.connections.lock().await;
            connections
                .iter()
                .map(|(id, connection)| {
                    (
                        *id,
                        Arc::clone(&connection.status),
                        Arc::clone(&connection.active_prompt),
                        Arc::clone(&connection.pending_permissions),
                        Arc::clone(&connection.pending_elicitations),
                        Arc::clone(&connection.session_map),
                    )
                })
                .collect::<Vec<_>>()
        };

        let now = Utc::now();
        let mut targets = Vec::new();
        for (id, status, active_prompt, pending_permissions, pending_elicitations, session_map) in
            candidates
        {
            if *status.lock().unwrap_or_else(|e| e.into_inner()) != AgentConnectionStatus::Ready {
                continue;
            }
            if active_prompt.lock().await.is_some() {
                continue;
            }
            if !pending_permissions.lock().await.is_empty() {
                continue;
            }
            if !pending_elicitations.lock().await.is_empty() {
                continue;
            }
            let bound_sessions: Vec<AgentSessionId> =
                session_map.read().await.keys().copied().collect();
            for session_id in bound_sessions {
                if let Some(snap) = self.idle_compaction.session_snapshot(session_id.0)
                    && let Some(expires_at) = snap.cache_expires_at
                    && matches!(
                        self.idle_compaction.evaluate_at(
                            session_id.0,
                            snap.estimated_tokens,
                            expires_at,
                            now,
                        ),
                        crate::idle_compaction::CompactionDecision::Compact
                    )
                {
                    targets.push((id, session_id));
                    break;
                }
            }
        }
        targets
    }

    pub async fn touch_connection_activity(&self, connection_id: AgentConnectionId) {
        let connections = self.connections.lock().await;
        if let Some(connection) = connections.get(&connection_id) {
            *connection
                .last_activity
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Instant::now();
        }
    }

    /// Updates `workspace_id` on a live connection (and its runner task) when
    /// a prewarmed standby connection is handed off to a concrete workspace session.
    pub async fn rebind_workspace_id(
        &self,
        connection_id: AgentConnectionId,
        workspace_id: uuid::Uuid,
    ) {
        let mut connections = self.connections.lock().await;
        if let Some(connection) = connections.get_mut(&connection_id) {
            connection.snapshot.workspace_id = workspace_id;
        }
        if let Some(shared_ws) = self
            .workspace_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&connection_id)
            .cloned()
        {
            *shared_ws.lock().unwrap_or_else(|e| e.into_inner()) = workspace_id;
        }
    }

    /// Samples current slot and memory pressure signals without blocking on any
    /// per-connection async locks.
    pub async fn pressure_snapshot(
        &self,
        standby_slots: usize,
    ) -> crate::idle_sweep::IdlePressureSnapshot {
        let (live_connections, busy_connections) = {
            let connections = self.connections.lock().await;
            let mut live = 0usize;
            let mut busy = 0usize;
            for connection in connections.values() {
                if connection.task.is_finished() {
                    continue;
                }
                live += 1;
                let is_busy = *connection.status.lock().unwrap_or_else(|e| e.into_inner())
                    != AgentConnectionStatus::Ready
                    || !connection
                        .active_prompt
                        .try_lock()
                        .is_ok_and(|guard| guard.is_none())
                    || !connection
                        .pending_session_id
                        .try_lock()
                        .is_ok_and(|guard| guard.is_none())
                    || !connection
                        .pending_permissions
                        .try_lock()
                        .is_ok_and(|guard| guard.is_empty())
                    || !connection
                        .pending_elicitations
                        .try_lock()
                        .is_ok_and(|guard| guard.is_empty());
                if is_busy {
                    busy += 1;
                }
            }
            (live, busy)
        };
        let idle_connections = live_connections
            .saturating_sub(busy_connections)
            .saturating_sub(standby_slots);
        crate::idle_sweep::IdlePressureSnapshot {
            live_connections,
            busy_connections,
            idle_connections,
            standby_slots,
            memory_used_percent: crate::idle_sweep::sample_host_memory_used_percent(),
        }
    }

    /// Same as [`Self::sweep_idle`], but sessions in `extended` use the longer
    /// timeout until the next sweep sees them drop out of that set.
    pub async fn sweep_idle_with_extended(
        &self,
        idle_timeout: Duration,
        extended: Option<(HashSet<AgentSessionId>, Duration)>,
    ) -> usize {
        self.sweep_idle_with_options(IdleSweepOptions {
            idle_timeout,
            extended,
            exclude_connection_ids: HashSet::new(),
            lru_live_connection_cap: None,
        })
        .await
    }

    /// Pressure-aware idle sweeper supporting standby exclusions and LRU shedding
    /// under high slot/memory pressure while never evicting busy connections.
    pub async fn sweep_idle_with_options(&self, options: IdleSweepOptions) -> usize {
        struct SweepCandidate {
            id: AgentConnectionId,
            status: Arc<std::sync::Mutex<AgentConnectionStatus>>,
            active_prompt: Arc<Mutex<Option<(AgentSessionId, AgentPromptId)>>>,
            pending_session_id: Arc<Mutex<Option<AgentSessionId>>>,
            pending_permissions: Arc<Mutex<HashMap<String, PendingPermission>>>,
            pending_elicitations: Arc<Mutex<HashMap<String, PendingElicitation>>>,
            session_map: Arc<RwLock<HashMap<AgentSessionId, String>>>,
            session_controls: Arc<RwLock<HashMap<AgentSessionId, SessionControlState>>>,
            last_activity: Arc<std::sync::Mutex<Instant>>,
        }

        enum EvictionReason {
            TtlExpired(Duration),
            LruPressure { sampled_activity: Instant },
        }

        let mut finished: Vec<(AgentConnectionId, ManagedAgentConnection)> = Vec::new();

        // Phase 1: snapshot candidate Arc handles under the connections lock with
        // ZERO nested `.await` calls so no lock ordering inversion is possible.
        let (total_live_connections, candidates): (usize, Vec<SweepCandidate>) = {
            let mut connections = self.connections.lock().await;
            let finished_ids: Vec<AgentConnectionId> = connections
                .iter()
                .filter_map(|(id, connection)| connection.task.is_finished().then_some(*id))
                .collect();
            for id in finished_ids {
                if let Some(connection) = connections.remove(&id) {
                    finished.push((id, connection));
                }
            }

            let total_live = connections.len();
            let candidates = connections
                .iter()
                .filter(|(id, connection)| {
                    !options.exclude_connection_ids.contains(id)
                        && *connection.status.lock().unwrap_or_else(|e| e.into_inner())
                            == AgentConnectionStatus::Ready
                })
                .map(|(id, connection)| SweepCandidate {
                    id: *id,
                    status: Arc::clone(&connection.status),
                    active_prompt: Arc::clone(&connection.active_prompt),
                    pending_session_id: Arc::clone(&connection.pending_session_id),
                    pending_permissions: Arc::clone(&connection.pending_permissions),
                    pending_elicitations: Arc::clone(&connection.pending_elicitations),
                    session_map: Arc::clone(&connection.session_map),
                    session_controls: Arc::clone(&connection.session_controls),
                    last_activity: Arc::clone(&connection.last_activity),
                })
                .collect();
            (total_live, candidates)
        };

        // Phase 2: evaluate all async predicates (including the global terminal
        // registry) completely unlocked. Active turns, pending approvals, running
        // terminals, and running async tasks are strictly skipped.
        let mut ttl_expired: Vec<(AgentConnectionId, Duration, Duration)> = Vec::new();
        let mut lru_pool: Vec<(AgentConnectionId, bool, Instant, Duration)> = Vec::new();
        for candidate in candidates {
            if *candidate.status.lock().unwrap_or_else(|e| e.into_inner())
                != AgentConnectionStatus::Ready
            {
                continue;
            }
            if candidate.active_prompt.lock().await.is_some() {
                continue;
            }
            if candidate.pending_session_id.lock().await.is_some() {
                continue;
            }
            if !candidate.pending_permissions.lock().await.is_empty() {
                continue;
            }
            if !candidate.pending_elicitations.lock().await.is_empty() {
                continue;
            }

            let bound_sessions: Vec<AgentSessionId> =
                candidate.session_map.read().await.keys().copied().collect();

            let mut has_background_work = false;
            for session_id in &bound_sessions {
                if agent_terminal_registry()
                    .has_running_for_session(*session_id)
                    .await
                {
                    has_background_work = true;
                    break;
                }
            }
            if has_background_work {
                continue;
            }
            {
                let controls = candidate.session_controls.read().await;
                if bound_sessions.iter().any(|session_id| {
                    controls.get(session_id).is_some_and(|state| {
                        state.async_tasks.iter().any(|task| task.state == "running")
                    })
                }) {
                    continue;
                }
            }

            let (is_hot, timeout) = match &options.extended {
                Some((ids, extended_timeout)) if !ids.is_empty() => {
                    let is_hot = bound_sessions
                        .iter()
                        .any(|session_id| ids.contains(session_id));
                    if is_hot {
                        (true, (*extended_timeout).max(options.idle_timeout))
                    } else {
                        (false, options.idle_timeout)
                    }
                }
                _ => (false, options.idle_timeout),
            };
            let sampled_activity = *candidate
                .last_activity
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let elapsed = sampled_activity.elapsed();
            if elapsed >= timeout {
                ttl_expired.push((candidate.id, timeout, elapsed));
            } else {
                lru_pool.push((candidate.id, is_hot, sampled_activity, elapsed));
            }
        }

        // Order TTL-expired connections LRU-first (oldest activity first).
        ttl_expired.sort_by(|a, b| b.2.cmp(&a.2));
        let mut stale_candidates: Vec<(AgentConnectionId, EvictionReason)> = ttl_expired
            .into_iter()
            .map(|(id, timeout, _)| (id, EvictionReason::TtlExpired(timeout)))
            .collect();

        // Under High pressure, if live connections still exceed the soft cap,
        // shed least-recently-used idle connections (non-hot first, oldest first).
        if let Some(cap) = options.lru_live_connection_cap {
            let remaining_after_ttl = total_live_connections.saturating_sub(stale_candidates.len());
            if remaining_after_ttl > cap {
                let excess = remaining_after_ttl - cap;
                lru_pool.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| b.3.cmp(&a.3)));
                for (id, _, sampled_activity, _) in lru_pool.into_iter().take(excess) {
                    stale_candidates.push((id, EvictionReason::LruPressure { sampled_activity }));
                }
            }
        }

        // Phase 3: re-verify synchronously (using non-blocking `try_lock` /
        // `try_read` so we still never `.await` under `self.connections`) before
        // removing each stale connection.
        let mut stale: Vec<(
            AgentConnectionId,
            ManagedAgentConnectionSnapshot,
            ManagedAgentConnection,
        )> = Vec::new();
        if !stale_candidates.is_empty() {
            let mut connections = self.connections.lock().await;
            for (id, reason) in stale_candidates {
                let Some(connection) = connections.get(&id) else {
                    continue;
                };
                if connection.task.is_finished() {
                    if let Some(dead) = connections.remove(&id) {
                        finished.push((id, dead));
                    }
                    continue;
                }
                if *connection.status.lock().unwrap_or_else(|e| e.into_inner())
                    != AgentConnectionStatus::Ready
                {
                    continue;
                }
                let current_activity = *connection
                    .last_activity
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let activity_still_evictable = match reason {
                    EvictionReason::TtlExpired(timeout) => current_activity.elapsed() >= timeout,
                    EvictionReason::LruPressure { sampled_activity } => {
                        current_activity == sampled_activity
                    }
                };
                let still_idle = activity_still_evictable
                    && connection
                        .active_prompt
                        .try_lock()
                        .is_ok_and(|guard| guard.is_none())
                    && connection
                        .pending_session_id
                        .try_lock()
                        .is_ok_and(|guard| guard.is_none())
                    && connection
                        .pending_permissions
                        .try_lock()
                        .is_ok_and(|guard| guard.is_empty())
                    && connection
                        .pending_elicitations
                        .try_lock()
                        .is_ok_and(|guard| guard.is_empty())
                    && connection
                        .session_controls
                        .try_read()
                        .is_ok_and(|controls| {
                            !controls.values().any(|state| {
                                state.async_tasks.iter().any(|task| task.state == "running")
                            })
                        });
                if !still_idle {
                    continue;
                }
                if let Some(connection) = connections.remove(&id) {
                    let snapshot = connection.snapshot.clone();
                    stale.push((id, snapshot, connection));
                }
            }
        }

        for (connection_id, connection) in finished {
            self.cleanup_dead_connection(connection_id, connection)
                .await;
        }

        let mut disconnected = 0;
        for (connection_id, snapshot, connection) in stale {
            if self
                .disconnect_removed_connection(connection_id, connection)
                .await
                .is_ok()
            {
                disconnected += 1;
                let event_now = Utc::now();
                send_manager_event(
                    &self.event_tx,
                    AgentConnectionManagerEvent {
                        connection_id,
                        session_id: None,
                        prompt_id: None,
                        event: AgentEvent::ConnectionStatusChanged {
                            snapshot: crate::state::AgentConnectionSnapshot {
                                id: snapshot.connection_id,
                                agent_id: snapshot.agent_id,
                                workspace_id: snapshot.workspace_id,
                                status: AgentConnectionStatus::Disconnected,
                                working_dir: snapshot.working_dir.display().to_string(),
                                status_message: None,
                                created_at: event_now,
                                updated_at: event_now,
                            },
                        },
                    },
                );
            }
        }
        disconnected
    }

    async fn cleanup_dead_connection(
        &self,
        connection_id: AgentConnectionId,
        connection: ManagedAgentConnection,
    ) {
        if !connection.task.is_finished() {
            connection.task.abort();
        }
        let _ = connection.task.await;
        let _ = connection
            .child_pid
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(job) = connection
            .process_job
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = job.terminate();
        }
        let mut session_ids: HashSet<AgentSessionId> = connection
            .session_map
            .read()
            .await
            .keys()
            .copied()
            .collect();
        let pending_permissions = {
            let mut guard = connection.pending_permissions.lock().await;
            guard.drain().map(|(_, p)| p).collect::<Vec<_>>()
        };
        for pending in pending_permissions {
            session_ids.insert(pending.session_id);
            let response = AgentPermissionResponse::Cancelled;
            let _ = pending.tx.send(response.clone());
            send_manager_event(
                &self.event_tx,
                AgentConnectionManagerEvent {
                    connection_id,
                    session_id: Some(pending.session_id),
                    prompt_id: None,
                    event: AgentEvent::PermissionResponded {
                        permission_id: pending.permission_id,
                        response,
                        auto: false,
                    },
                },
            );
        }
        let pending_elicitations = {
            let mut guard = connection.pending_elicitations.lock().await;
            guard.drain().map(|(_, p)| p).collect::<Vec<_>>()
        };
        for pending in pending_elicitations {
            session_ids.insert(pending.session_id);
            let response = AgentElicitationResponse::Cancel;
            let _ = pending.tx.send(response.clone());
            send_manager_event(
                &self.event_tx,
                AgentConnectionManagerEvent {
                    connection_id,
                    session_id: Some(pending.session_id),
                    prompt_id: None,
                    event: AgentEvent::ElicitationResponded {
                        elicitation_id: pending.elicitation_id,
                        response,
                    },
                },
            );
        }
        if let Some((session_id, prompt_id)) = connection.active_prompt.lock().await.take() {
            session_ids.insert(session_id);
            send_manager_event(
                &self.event_tx,
                AgentConnectionManagerEvent {
                    connection_id,
                    session_id: Some(session_id),
                    prompt_id: Some(prompt_id),
                    event: AgentEvent::Error {
                        error: AgentErrorEvent {
                            message: CONNECTION_CLOSED_TURN_MESSAGE.to_string(),
                            code: Some("connection_closed".to_string()),
                            raw: None,
                        },
                    },
                },
            );
        }
        for session_id in session_ids {
            agent_terminal_registry()
                .release_all_for_session(session_id)
                .await;
        }
        let status_needs_notify = {
            let mut status = connection.status.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(
                *status,
                AgentConnectionStatus::Disconnected | AgentConnectionStatus::Failed
            ) {
                false
            } else {
                *status = AgentConnectionStatus::Disconnected;
                true
            }
        };
        if status_needs_notify {
            let snapshot = connection.snapshot;
            let event_now = Utc::now();
            send_manager_event(
                &self.event_tx,
                AgentConnectionManagerEvent {
                    connection_id,
                    session_id: None,
                    prompt_id: None,
                    event: AgentEvent::ConnectionStatusChanged {
                        snapshot: crate::state::AgentConnectionSnapshot {
                            id: snapshot.connection_id,
                            agent_id: snapshot.agent_id,
                            workspace_id: snapshot.workspace_id,
                            status: AgentConnectionStatus::Disconnected,
                            working_dir: snapshot.working_dir.display().to_string(),
                            status_message: None,
                            created_at: event_now,
                            updated_at: event_now,
                        },
                    },
                },
            );
        }
    }

    /// Atomically rewind `num_turns` on a flagship native engine connection
    /// (`thread/rollback` on Codex or `session/revert` on Claude).
    pub async fn rollback_turns(
        &self,
        connection_id: AgentConnectionId,
        session_id: AgentSessionId,
        num_turns: u32,
        checkpoint_point: Option<String>,
        git_ref: Option<String>,
        commit_oid: Option<String>,
    ) -> AgentResult<()> {
        let (result_tx, result_rx) = oneshot::channel();
        self.send_command(
            connection_id,
            AgentConnectionCommand::RollbackTurns {
                session_id,
                num_turns,
                checkpoint_point,
                git_ref,
                commit_oid,
                result_tx,
            },
        )
        .await?;
        result_rx.await.map_err(|_| {
            AgentError::Runtime("agent connection closed before rollback completed".into())
        })?
    }

    #[cfg(test)]
    pub(crate) async fn set_connection_status(
        &self,
        connection_id: AgentConnectionId,
        status: AgentConnectionStatus,
    ) {
        let connections = self.connections.lock().await;
        if let Some(connection) = connections.get(&connection_id) {
            *connection.status.lock().unwrap_or_else(|e| e.into_inner()) = status;
        }
    }

    #[cfg(test)]
    pub(crate) async fn set_active_prompt_for_test(
        &self,
        connection_id: AgentConnectionId,
        active: Option<(AgentSessionId, AgentPromptId)>,
    ) {
        let prompt = {
            let connections = self.connections.lock().await;
            connections
                .get(&connection_id)
                .map(|connection| Arc::clone(&connection.active_prompt))
        };
        if let Some(prompt) = prompt {
            *prompt.lock().await = active;
        }
    }

    #[cfg(test)]
    pub(crate) async fn replace_command_sender(
        &self,
        connection_id: AgentConnectionId,
        cmd_tx: mpsc::Sender<AgentConnectionCommand>,
    ) -> mpsc::Sender<AgentConnectionCommand> {
        let mut connections = self.connections.lock().await;
        let connection = connections
            .get_mut(&connection_id)
            .expect("test connection must be registered");
        // Keep the previous sender alive so the connection task stays wedged
        // on its original receiver instead of exiting when this is dropped.
        std::mem::replace(&mut connection.cmd_tx, cmd_tx)
    }

    async fn send_command(
        &self,
        connection_id: AgentConnectionId,
        command: AgentConnectionCommand,
    ) -> AgentResult<()> {
        let cmd_tx = {
            let mut connections = self.connections.lock().await;
            match connections.get(&connection_id) {
                None => {
                    return Err(AgentError::ConnectionNotFound(connection_id.to_string()));
                }
                Some(connection) if connection.task.is_finished() => {
                    let dead = connections.remove(&connection_id);
                    drop(connections);
                    if let Some(connection) = dead {
                        self.cleanup_dead_connection(connection_id, connection)
                            .await;
                    }
                    return Err(AgentError::Runtime(
                        "agent connection command channel closed".into(),
                    ));
                }
                Some(connection) => {
                    *connection
                        .last_activity
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Instant::now();
                    connection.cmd_tx.clone()
                }
            }
        };

        if cmd_tx.send(command).await.is_ok() {
            return Ok(());
        }

        let dead = self.connections.lock().await.remove(&connection_id);
        if let Some(connection) = dead {
            self.cleanup_dead_connection(connection_id, connection)
                .await;
        }
        Err(AgentError::Runtime(
            "agent connection command channel closed".into(),
        ))
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod p0_stability_tests {
    use super::*;

    #[tokio::test]
    async fn manager_event_sender_never_drops_terminal_or_control_events_when_bounded_channel_full()
    {
        let (event_tx, mut event_rx) = manager_event_channel();
        let connection_id = AgentConnectionId::new();
        let session_id = AgentSessionId::new();
        let prompt_id = AgentPromptId::new();

        // Completely saturate the bounded channel (MANAGER_EVENT_BUFFER = 8192) with
        // non-sheddable events.
        for idx in 0..MANAGER_EVENT_BUFFER {
            event_tx.emit(AgentConnectionManagerEvent {
                connection_id,
                session_id: Some(session_id),
                prompt_id: Some(prompt_id),
                event: AgentEvent::Error {
                    error: AgentErrorEvent {
                        message: format!("fill-{idx}"),
                        code: None,
                        raw: None,
                    },
                },
            });
        }

        // High-frequency deltas must still be shed while the channel is saturated.
        for idx in 0..16 {
            event_tx.emit(AgentConnectionManagerEvent {
                connection_id,
                session_id: Some(session_id),
                prompt_id: Some(prompt_id),
                event: AgentEvent::MessageChunk {
                    content: AgentContentBlock::Text {
                        text: format!("shed-{idx}"),
                    },
                },
            });
        }
        assert_eq!(event_tx.dropped.load(Ordering::Relaxed), 16);

        // Now emit terminal and control events on top of the completely full channel.
        event_tx.emit(AgentConnectionManagerEvent {
            connection_id,
            session_id: Some(session_id),
            prompt_id: Some(prompt_id),
            event: AgentEvent::Error {
                error: AgentErrorEvent {
                    message: "critical-error-after-full".to_string(),
                    code: Some("overflow_test".to_string()),
                    raw: None,
                },
            },
        });
        event_tx.emit(AgentConnectionManagerEvent {
            connection_id,
            session_id: Some(session_id),
            prompt_id: Some(prompt_id),
            event: AgentEvent::PromptFinished {
                finished: AgentPromptFinished {
                    prompt_id,
                    stop_reason: Some("end_turn".to_string()),
                    usage: None,
                },
            },
        });
        event_tx.emit(AgentConnectionManagerEvent {
            connection_id,
            session_id: None,
            prompt_id: None,
            event: AgentEvent::ConnectionStatusChanged {
                snapshot: crate::state::AgentConnectionSnapshot {
                    id: connection_id,
                    agent_id: AgentId::parse("codex").expect("agent id"),
                    workspace_id: uuid::Uuid::new_v4(),
                    status: AgentConnectionStatus::Disconnected,
                    working_dir: ".".to_string(),
                    status_message: None,
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                },
            },
        });

        // Drain all 8192 fill events first, then verify all 3 overflowed control/terminal
        // events arrive intact and in exact FIFO order.
        for idx in 0..MANAGER_EVENT_BUFFER {
            let ev = event_rx.recv().await.expect("fill event");
            match ev.event {
                AgentEvent::Error { error } => assert_eq!(error.message, format!("fill-{idx}")),
                other => panic!("expected fill Error at {idx}, got {other:?}"),
            }
        }

        let overflow_err = event_rx
            .recv()
            .await
            .expect("overflow Error must never be dropped");
        assert!(matches!(
            overflow_err.event,
            AgentEvent::Error { error } if error.message == "critical-error-after-full"
        ));

        let finished = event_rx
            .recv()
            .await
            .expect("PromptFinished must never be dropped");
        assert!(matches!(
            finished.event,
            AgentEvent::PromptFinished { finished } if finished.prompt_id == prompt_id
        ));

        let disconnected = event_rx
            .recv()
            .await
            .expect("ConnectionStatusChanged must never be dropped");
        assert!(matches!(
            disconnected.event,
            AgentEvent::ConnectionStatusChanged { snapshot }
                if snapshot.status == AgentConnectionStatus::Disconnected
        ));

        assert_eq!(event_tx.overflow_len.load(Ordering::Acquire), 0);
        assert!(matches!(
            event_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    }

    #[tokio::test]
    async fn manager_event_sender_never_sheds_terminal_tool_call_updates_under_full_channel() {
        let (event_tx, mut event_rx) = manager_event_channel();
        let connection_id = AgentConnectionId::new();
        let session_id = AgentSessionId::new();
        let prompt_id = AgentPromptId::new();

        for idx in 0..MANAGER_EVENT_BUFFER {
            event_tx.emit(AgentConnectionManagerEvent {
                connection_id,
                session_id: Some(session_id),
                prompt_id: Some(prompt_id),
                event: AgentEvent::Error {
                    error: AgentErrorEvent {
                        message: format!("fill-{idx}"),
                        code: None,
                        raw: None,
                    },
                },
            });
        }

        // Non-terminal ToolCallUpdate frames are still shed under backpressure.
        for status in [None, Some("in_progress"), Some("running")] {
            event_tx.emit(AgentConnectionManagerEvent {
                connection_id,
                session_id: Some(session_id),
                prompt_id: Some(prompt_id),
                event: AgentEvent::ToolCallUpdate {
                    update: AgentToolCallUpdate {
                        id: "tool-streaming".to_string(),
                        title: None,
                        status: status.map(str::to_string),
                        content: Some("chunk".to_string()),
                        input_preview: None,
                        meta: None,
                        images: Vec::new(),
                    },
                },
            });
        }
        assert_eq!(event_tx.dropped.load(Ordering::Relaxed), 3);

        // Terminal ToolCallUpdate frames MUST spill to overflow and never be dropped.
        for (idx, status) in ["completed", "failed", "cancelled"].into_iter().enumerate() {
            event_tx.emit(AgentConnectionManagerEvent {
                connection_id,
                session_id: Some(session_id),
                prompt_id: Some(prompt_id),
                event: AgentEvent::ToolCallUpdate {
                    update: AgentToolCallUpdate {
                        id: format!("tool-terminal-{idx}"),
                        title: None,
                        status: Some(status.to_string()),
                        content: None,
                        input_preview: None,
                        meta: None,
                        images: Vec::new(),
                    },
                },
            });
        }
        assert_eq!(event_tx.dropped.load(Ordering::Relaxed), 3);

        for _ in 0..MANAGER_EVENT_BUFFER {
            let _ = event_rx.recv().await.expect("fill event");
        }
        for (idx, expected_status) in ["completed", "failed", "cancelled"].into_iter().enumerate() {
            let ev = event_rx
                .recv()
                .await
                .expect("terminal ToolCallUpdate must arrive from overflow");
            match ev.event {
                AgentEvent::ToolCallUpdate { update } => {
                    assert_eq!(update.id, format!("tool-terminal-{idx}"));
                    assert_eq!(update.status.as_deref(), Some(expected_status));
                }
                other => panic!("expected terminal ToolCallUpdate, got {other:?}"),
            }
        }
        assert_eq!(event_tx.overflow_len.load(Ordering::Acquire), 0);
    }

    fn p0_test_launch(connection_id: AgentConnectionId) -> AgentConnectionLaunch {
        let agent_id = AgentId::parse("codex").expect("agent id");
        AgentConnectionLaunch {
            connection_id,
            agent_id: agent_id.clone(),
            launch_lock: crate::SessionLaunchLock {
                agent_id,
                absolute_acp_program: PathBuf::from("/managed/acp"),
                args: vec!["serve".into()],
                env: BTreeMap::new(),
                runtime_version: "2.0.0".into(),
                acp_version: "1.1.0".into(),
            },
            workspace_id: uuid::Uuid::new_v4(),
            working_dir: std::env::temp_dir(),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::default(),
            env: HashMap::new(),
        }
    }

    #[tokio::test]
    async fn sweep_idle_with_extended_does_not_hold_connections_lock_during_disconnect() {
        let (event_tx, _event_rx) = manager_event_channel();
        let manager = Arc::new(AgentConnectionManager::new_with_driver(event_tx, false));
        let connection_id = AgentConnectionId::new();
        let launch = p0_test_launch(connection_id);
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<AgentConnectionCommand>(4);
        let disconnect_entered = Arc::new(tokio::sync::Notify::new());
        let allow_disconnect_finish = Arc::new(tokio::sync::Notify::new());
        let entered_clone = Arc::clone(&disconnect_entered);
        let allow_clone = Arc::clone(&allow_disconnect_finish);

        let task = tokio::spawn(async move {
            while let Some(cmd) = cmd_rx.recv().await {
                if matches!(cmd, AgentConnectionCommand::Disconnect) {
                    entered_clone.notify_one();
                    allow_clone.notified().await;
                    break;
                }
            }
        });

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
        manager.connections.lock().await.insert(
            connection_id,
            ManagedAgentConnection {
                snapshot,
                cmd_tx,
                capabilities: Arc::new(RwLock::new(AcpCapabilitySnapshot::default())),
                session_map: Arc::new(RwLock::new(HashMap::new())),
                session_controls: Arc::new(RwLock::new(HashMap::new())),
                last_activity: Arc::new(std::sync::Mutex::new(
                    Instant::now() - Duration::from_secs(600),
                )),
                active_prompt: Arc::new(Mutex::new(None)),
                pending_session_id: Arc::new(Mutex::new(None)),
                pending_permissions: Arc::new(Mutex::new(HashMap::new())),
                pending_elicitations: Arc::new(Mutex::new(HashMap::new())),
                child_pid: Arc::new(std::sync::Mutex::new(None)),
                process_job: Arc::new(std::sync::Mutex::new(None)),
                status: Arc::new(std::sync::Mutex::new(AgentConnectionStatus::Ready)),
                additional_directories: Arc::new(RwLock::new(Vec::new())),
                bound_additional_directories: Arc::new(RwLock::new(HashMap::new())),
                task,
            },
        );

        let sweep_manager = Arc::clone(&manager);
        let sweep_handle = tokio::spawn(async move {
            sweep_manager
                .sweep_idle_with_extended(Duration::from_secs(60), None)
                .await
        });

        // Wait until `sweep_idle_with_extended` is actively parked inside disconnect.
        tokio::time::timeout(Duration::from_secs(2), disconnect_entered.notified())
            .await
            .expect("sweep should enter disconnect for stale connection");

        // While disconnect is awaiting the connection task, `self.connections` MUST
        // NOT be locked — concurrent callers must complete immediately.
        let list = tokio::time::timeout(Duration::from_millis(200), manager.list_connections())
            .await
            .expect("list_connections must not block while sweep disconnects");
        assert!(list.is_empty());
        let still_present = tokio::time::timeout(
            Duration::from_millis(200),
            manager.has_connection(connection_id),
        )
        .await
        .expect("has_connection must not block while sweep disconnects");
        assert!(!still_present);

        allow_disconnect_finish.notify_one();
        let swept = tokio::time::timeout(Duration::from_secs(2), sweep_handle)
            .await
            .expect("sweep should finish")
            .expect("sweep task join");
        assert_eq!(swept, 1);
    }

    #[tokio::test]
    async fn send_command_updates_last_activity_atomically_preventing_sweep_toctou_eviction() {
        let (event_tx, _event_rx) = manager_event_channel();
        let manager = Arc::new(AgentConnectionManager::new_with_driver(event_tx, false));
        let connection_id = AgentConnectionId::new();
        let (_snapshot, ready_rx) = manager
            .register_connection(p0_test_launch(connection_id))
            .await;
        ready_rx.await.expect("ready channel").expect("ready ok");

        // Case A: sweep is paused in Phase 2 (unlocked) while `send_command` fires.
        // Because `send_command` refreshes `last_activity` synchronously inside
        // `self.connections.lock().await`, Phase 3 sees the fresh timestamp and does
        // not evict the connection.
        manager
            .set_last_activity_elapsed(connection_id, Duration::from_secs(600))
            .await;
        let session_map = {
            let guard = manager.connections.lock().await;
            Arc::clone(&guard.get(&connection_id).expect("registered").session_map)
        };
        let session_map_write = session_map.write().await;

        let sweep_manager = Arc::clone(&manager);
        let sweep_handle = tokio::spawn(async move {
            sweep_manager
                .sweep_idle_with_extended(Duration::from_secs(60), None)
                .await
        });
        tokio::time::sleep(Duration::from_millis(25)).await;

        manager
            .send_command(
                connection_id,
                AgentConnectionCommand::SetAutoApproveMode {
                    mode: AgentAutoApproveMode::default(),
                },
            )
            .await
            .expect("send_command succeeds while sweep is in Phase 2");
        drop(session_map_write);

        let swept = sweep_handle.await.expect("sweep task join");
        assert_eq!(swept, 0, "freshly active connection must not be evicted");
        assert!(manager.has_connection(connection_id).await);

        // Case B: `cmd_tx` is completely full so `send_command` suspends at
        // `cmd_tx.send(command).await`. `last_activity` MUST already be refreshed
        // before `self.connections` was released so a racing sweep cannot evict it.
        let (full_tx, mut full_rx) = mpsc::channel::<AgentConnectionCommand>(1);
        full_tx
            .try_send(AgentConnectionCommand::SetAutoApproveMode {
                mode: AgentAutoApproveMode::default(),
            })
            .expect("fill capacity-1 channel");
        let _old_tx = manager.replace_command_sender(connection_id, full_tx).await;
        manager
            .set_last_activity_elapsed(connection_id, Duration::from_secs(600))
            .await;

        let send_manager = Arc::clone(&manager);
        let send_handle = tokio::spawn(async move {
            send_manager
                .send_command(
                    connection_id,
                    AgentConnectionCommand::SetAutoApproveMode {
                        mode: AgentAutoApproveMode::default(),
                    },
                )
                .await
        });

        // Wait until `send_command` has acquired `self.connections` and updated
        // `last_activity`, while still blocked on `cmd_tx.send().await`.
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if manager
                    .last_activity_elapsed(connection_id)
                    .await
                    .is_some_and(|elapsed| elapsed < Duration::from_secs(1))
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("send_command must update last_activity atomically before cmd_tx.send().await");

        assert!(
            !send_handle.is_finished(),
            "send_command should still be waiting on full cmd_tx"
        );

        let swept_during_send = manager
            .sweep_idle_with_extended(Duration::from_secs(60), None)
            .await;
        assert_eq!(
            swept_during_send, 0,
            "racing sweep must not evict connection while send_command is awaiting cmd_tx"
        );
        assert!(manager.has_connection(connection_id).await);

        // Drain the channel so `send_command` finishes cleanly.
        let _ = full_rx.recv().await;
        send_handle
            .await
            .expect("send task join")
            .expect("send_command ok");
        let _ = full_rx.recv().await;
    }
}
