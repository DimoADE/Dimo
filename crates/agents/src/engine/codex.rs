//! Native Rust JSON-RPC 2.0 client (`CodexAppServer`) and `CodexNativeDriver` for `codex app-server`.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use command_group::AsyncGroupChild;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{Mutex as AsyncMutex, Notify, broadcast, mpsc, oneshot},
    time::timeout,
};
use uuid::Uuid;
use workspace_utils::process::{
    ProcessTreeJob, group_spawn_no_window_with_job, new_hidden_tokio_command,
};

pub use crate::engine::codex_protocol::{
    PendingCodexServerRequest, build_codex_question_result, build_codex_server_request_result,
    codex_approval_options, default_codex_models, parse_codex_rate_limits_payload,
    parse_codex_server_request,
};
use crate::{
    conversation::ContentBlock,
    engine::{
        EngineAuth, EngineCacheStatus, EngineCapabilities, EngineCheckpoint, EngineError,
        EngineEvent, EngineEventStream, EngineForkReceipt, EngineForkRequest, EngineHandle,
        EngineModelInfo, EnginePermissionDecision, EnginePromptRequest, EngineRateLimits,
        EngineStartSpec, EngineSteerReceipt, EngineSteerRequest, NativeEngineDriver,
        NativeEngineKind, PromptMode, TurnEventRouter, TurnRouteFilter,
        codex_protocol::{
            build_codex_turn_policy, build_codex_turn_policy_with_options, codex_accepts_model_id,
            codex_capabilities, codex_normalize_mode, nested_or_str, normalize_codex_notification,
            parse_codex_models_response, prepare_codex_launch_env, resolve_codex_auth,
            resolve_codex_default_mode, resolve_codex_default_model, serialize_codex_input_items,
            str_any,
        },
        descriptor::normalize_agent_token,
        format_bounded_diagnostic, is_placeholder_engine_session_id,
        prepare_instance_isolation_env_for_keys,
        server_pool::{PooledWorkspaceServer, ServerHandleLease, WorkspaceServerPool},
        stream_router::spawn_stderr_tail_reader,
    },
    stderr_tail::StderrTail,
};

const CODEX_RPC_TIMEOUT_MS: u64 = 30_000;
const EVENT_CHANNEL_CAPACITY: usize = 512;
const STDIN_WRITER_QUEUE_CAPACITY: usize = 256;
const MAX_STDOUT_LINE_BYTES: usize = 16 * 1024 * 1024;

/// Multi-instance cache key isolating `CodexAppServer` instances across workspace,
/// `ProviderInstanceConfig`, credential/base_url fingerprint, and native `CODEX_HOME`
/// configuration/catalog files (§5.1).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CodexServerCacheKey {
    pub workspace_id: Uuid,
    pub provider_instance_id: Option<String>,
    pub auth_fingerprint: String,
    pub native_config_fingerprint: String,
}

impl CodexServerCacheKey {
    pub fn from_spec(spec: &EngineStartSpec) -> Self {
        Self {
            workspace_id: spec.workspace_id,
            provider_instance_id: spec
                .provider_instance_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            auth_fingerprint: spec.auth_fingerprint(),
            native_config_fingerprint: spec.native_codex_config_fingerprint(),
        }
    }
}

/// Evicts all pooled `CodexAppServer` instances from the global cache so subsequent
/// session starts/reloads pick up modified `config.toml`, `auth.json`, or model catalogs,
/// shutting down any idle instances that no active driver handle references.
pub async fn invalidate_codex_servers() -> usize {
    global_codex_servers().invalidate_all().await
}

/// Tracks auto-compaction progress per Codex thread so turn dispatchers and UI
/// indicators know whether context compaction is currently running.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexAutoCompactionThreadState {
    pub thread_id: String,
    pub in_progress: bool,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexTurnRecord {
    pub turn_id: String,
    pub status: Option<String>,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexTurnsPage {
    pub turns: Vec<CodexTurnRecord>,
    pub next_before_turn_id: Option<String>,
    pub has_more: bool,
}

type PendingRpcEntry = (oneshot::Sender<Result<Value, EngineError>>, u64);
type PendingRpcMap = HashMap<u64, PendingRpcEntry>;
type PendingServerRequestMap = HashMap<String, PendingCodexServerRequest>;

const MAX_LOADED_THREADS: usize = 512;

#[derive(Default)]
struct LoadedThreadCache {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl LoadedThreadCache {
    fn insert(&mut self, thread_id: &str) {
        if self.set.insert(thread_id.to_string()) {
            self.order.push_back(thread_id.to_string());
            while self.order.len() > MAX_LOADED_THREADS {
                if let Some(oldest) = self.order.pop_front() {
                    self.set.remove(&oldest);
                }
            }
        }
    }

    fn contains(&self, thread_id: &str) -> bool {
        self.set.contains(thread_id)
    }
}

struct OutboundFrame {
    bytes: Vec<u8>,
    ack: Option<oneshot::Sender<Result<(), std::io::Error>>>,
}

/// Long-lived per-`(workspace_id, provider_instance_id, auth_fingerprint)` JSON-RPC 2.0
/// client connected to `codex app-server`.
pub struct CodexAppServer {
    workspace_id: Uuid,
    writer_tx: mpsc::Sender<OutboundFrame>,
    writer_shutdown: Arc<Notify>,
    child: Arc<AsyncMutex<Option<AsyncGroupChild>>>,
    process_job: Arc<Mutex<Option<ProcessTreeJob>>>,
    stderr_tail: Arc<StderrTail>,
    next_request_id: AtomicU64,
    pending: Arc<Mutex<PendingRpcMap>>,
    server_requests: Arc<Mutex<PendingServerRequestMap>>,
    loaded_threads: Mutex<LoadedThreadCache>,
    turn_router: TurnEventRouter,
    event_tx: broadcast::Sender<EngineEvent>,
    latest_rate_limits: Arc<RwLock<Option<EngineRateLimits>>>,
    models_cache: Arc<RwLock<Option<Vec<EngineModelInfo>>>>,
    compaction_states: Arc<RwLock<HashMap<String, CodexAutoCompactionThreadState>>>,
    alive: Arc<AtomicBool>,
    active_handles: AtomicUsize,
}

impl std::fmt::Debug for CodexAppServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodexAppServer")
            .field("workspace_id", &self.workspace_id)
            .field("alive", &self.is_alive())
            .finish()
    }
}

impl Drop for CodexAppServer {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        self.writer_shutdown.notify_one();
        if let Ok(mut guard) = self.process_job.lock()
            && let Some(job) = guard.take()
        {
            let _ = job.terminate();
        }
    }
}

#[async_trait]
impl PooledWorkspaceServer for CodexAppServer {
    fn is_alive(&self) -> bool {
        CodexAppServer::is_alive(self)
    }

    fn acquire_handle(&self) -> usize {
        self.active_handles.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn release_handle(&self) -> usize {
        self.active_handles
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                Some(n.saturating_sub(1))
            })
            .map(|prev| prev.saturating_sub(1))
            .unwrap_or(0)
    }

    fn active_handles(&self) -> usize {
        self.active_handles.load(Ordering::Acquire)
    }

    async fn shutdown_server(&self) {
        let _ = self.shutdown().await;
    }
}

fn global_codex_servers() -> &'static WorkspaceServerPool<CodexServerCacheKey, CodexAppServer> {
    static SERVERS: OnceLock<WorkspaceServerPool<CodexServerCacheKey, CodexAppServer>> =
        OnceLock::new();
    SERVERS.get_or_init(WorkspaceServerPool::new)
}

impl CodexAppServer {
    pub async fn spawn_for_workspace(spec: &EngineStartSpec) -> Result<Arc<Self>, EngineError> {
        let codex_path = resolve_codex_binary(spec).await?;
        let isolation_env =
            prepare_instance_isolation_env_for_keys(spec, Some(("CODEX_HOME", "codex-home")))?;

        let mut cmd = new_hidden_tokio_command(&codex_path, ["app-server"]);
        cmd.current_dir(&spec.working_dir);
        crate::codex_shadow_home::apply_codex_instance_isolation_env(
            &mut cmd,
            spec.provider_instance_id.as_deref(),
            spec.isolate_profile,
            &isolation_env,
            &spec.env,
            &spec.scrubbed_env_keys,
        );

        match &spec.auth {
            EngineAuth::ApiKey { api_key, base_url } => {
                cmd.env("OPENAI_API_KEY", api_key);
                if let Some(url) = base_url {
                    cmd.env("OPENAI_BASE_URL", url);
                }
            }
            EngineAuth::OAuth {
                oauth_token: Some(token),
                ..
            } => {
                cmd.env("CODEX_ACCESS_TOKEN", token);
            }
            _ => {}
        }

        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let (mut child, job) = group_spawn_no_window_with_job(&mut cmd).map_err(|e| {
            EngineError::Transport(format_bounded_diagnostic(
                &format!("spawn {}: {e}", codex_path.display()),
                None,
                None,
            ))
        })?;

        let stdin = child
            .inner()
            .stdin
            .take()
            .ok_or_else(|| EngineError::Transport("codex stdin unavailable".into()))?;
        let stdout = child
            .inner()
            .stdout
            .take()
            .ok_or_else(|| EngineError::Transport("codex stdout unavailable".into()))?;

        let stderr_tail = Arc::new(StderrTail::new());
        if let Some(stderr) = child.inner().stderr.take() {
            spawn_stderr_tail_reader(stderr, Arc::clone(&stderr_tail), "codex");
        }

        let server = Self::connect_over_io_with_stderr(
            spec.workspace_id,
            stdout,
            stdin,
            Some(child),
            Some(job),
            stderr_tail,
        );
        if let Err(err) = server.handshake().await {
            let _ = server.shutdown().await;
            let roots = crate::skills::codex_extra_skill_roots(
                &spec.working_dir,
                Some(&isolation_env),
                &spec.env,
            );
            return Err(enrich_codex_engine_error(err, &roots));
        }
        let bg_server = Arc::downgrade(&server);
        tokio::spawn(async move {
            if let Some(bg_server) = bg_server.upgrade() {
                let _ = timeout(Duration::from_secs(3), bg_server.read_rate_limits()).await;
            }
        });
        Ok(server)
    }

    pub fn connect_over_io<R, W>(
        workspace_id: Uuid,
        reader: R,
        writer: W,
        child: Option<AsyncGroupChild>,
    ) -> Arc<Self>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::connect_over_io_with_stderr(
            workspace_id,
            reader,
            writer,
            child,
            None,
            Arc::new(StderrTail::new()),
        )
    }

    pub fn connect_over_io_with_stderr<R, W>(
        workspace_id: Uuid,
        reader: R,
        writer: W,
        child: Option<AsyncGroupChild>,
        process_job: Option<ProcessTreeJob>,
        stderr_tail: Arc<StderrTail>,
    ) -> Arc<Self>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (event_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let (writer_tx, writer_rx) = mpsc::channel(STDIN_WRITER_QUEUE_CAPACITY);
        let writer_shutdown = Arc::new(Notify::new());
        let turn_router = TurnEventRouter::new();
        let server = Arc::new(Self {
            workspace_id,
            writer_tx: writer_tx.clone(),
            writer_shutdown: Arc::clone(&writer_shutdown),
            child: Arc::new(AsyncMutex::new(child)),
            process_job: Arc::new(Mutex::new(process_job)),
            stderr_tail: Arc::clone(&stderr_tail),
            next_request_id: AtomicU64::new(1),
            pending: Arc::new(Mutex::new(HashMap::new())),
            server_requests: Arc::new(Mutex::new(HashMap::new())),
            loaded_threads: Mutex::new(LoadedThreadCache::default()),
            turn_router: turn_router.clone(),
            event_tx: event_tx.clone(),
            latest_rate_limits: Arc::new(RwLock::new(None)),
            models_cache: Arc::new(RwLock::new(None)),
            compaction_states: Arc::new(RwLock::new(HashMap::new())),
            alive: Arc::new(AtomicBool::new(true)),
            active_handles: AtomicUsize::new(0),
        });

        tokio::spawn(run_writer_loop(
            writer,
            writer_rx,
            Arc::clone(&writer_shutdown),
            Arc::clone(&server.alive),
            Arc::clone(&server.child),
            Arc::clone(&server.process_job),
            Arc::clone(&server.pending),
            Arc::clone(&stderr_tail),
            turn_router.clone(),
        ));

        tokio::spawn(run_reader_loop(
            reader,
            writer_tx,
            writer_shutdown,
            Arc::clone(&server.child),
            Arc::clone(&server.process_job),
            Arc::clone(&server.pending),
            Arc::clone(&server.server_requests),
            turn_router,
            event_tx,
            stderr_tail,
            Arc::clone(&server.latest_rate_limits),
            Arc::clone(&server.compaction_states),
            Arc::clone(&server.alive),
        ));
        server
    }

    pub async fn handshake(&self) -> Result<Value, EngineError> {
        let info = json!({ "name": "dimo", "title": "Dimo", "version": env!("CARGO_PKG_VERSION") });
        let init_params =
            json!({ "clientInfo": info, "capabilities": { "experimentalApi": true } });
        let init_result = self.request("initialize", init_params).await?;
        self.notify("initialized", Value::Null).await?;
        Ok(init_result)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn stderr_tail(&self) -> &Arc<StderrTail> {
        &self.stderr_tail
    }

    pub fn turn_router(&self) -> &TurnEventRouter {
        &self.turn_router
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<EngineEvent> {
        self.event_tx.subscribe()
    }

    pub fn latest_rate_limits(&self) -> Option<EngineRateLimits> {
        self.latest_rate_limits.read().ok().and_then(|g| g.clone())
    }

    pub fn mark_thread_loaded(&self, thread_id: &str) {
        if !is_placeholder_engine_session_id(thread_id)
            && let Ok(mut guard) = self.loaded_threads.lock()
        {
            guard.insert(thread_id);
        }
    }

    pub fn is_thread_loaded(&self, thread_id: &str) -> bool {
        self.loaded_threads
            .lock()
            .ok()
            .is_some_and(|guard| guard.contains(thread_id))
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        self.request_with_timeout(method, params, CODEX_RPC_TIMEOUT_MS)
            .await
    }

    async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout_ms: u64,
    ) -> Result<Value, EngineError> {
        struct PendingCleanup<'a> {
            pending: &'a Mutex<PendingRpcMap>,
            id: u64,
            armed: bool,
        }
        impl Drop for PendingCleanup<'_> {
            fn drop(&mut self) {
                if self.armed
                    && let Ok(mut map) = self.pending.lock()
                {
                    map.remove(&self.id);
                }
            }
        }

        let mark = self.stderr_tail.mark();
        if !self.is_alive() {
            return Err(EngineError::Transport(format_bounded_diagnostic(
                "codex app-server closed",
                Some(&self.stderr_tail),
                Some(mark),
            )));
        }
        let id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(id, (tx, mark));
        }
        let mut cleanup = PendingCleanup {
            pending: &self.pending,
            id,
            armed: true,
        };

        let payload = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let rpc_fut = async {
            self.write_line_raw(&payload).await?;
            match rx.await {
                Ok(result) => result,
                Err(_) => Err(EngineError::Transport(format_bounded_diagnostic(
                    &format!("codex app-server closed before replying to `{method}`"),
                    Some(&self.stderr_tail),
                    Some(mark),
                ))),
            }
        };

        match timeout(Duration::from_millis(timeout_ms), rpc_fut).await {
            Ok(Ok(result)) => {
                cleanup.armed = false;
                Ok(result)
            }
            Ok(Err(err)) => Err(err),
            Err(_) => Err(EngineError::Timeout {
                method: method.to_string(),
                timeout_ms,
            }),
        }
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), EngineError> {
        let payload = if params.is_null() {
            json!({ "jsonrpc": "2.0", "method": method })
        } else {
            json!({ "jsonrpc": "2.0", "method": method, "params": params })
        };
        self.write_line(&payload, method).await
    }

    fn take_server_request(
        &self,
        id: &str,
        kind: &str,
    ) -> Result<PendingCodexServerRequest, EngineError> {
        self.server_requests
            .lock()
            .ok()
            .and_then(|mut map| map.remove(id))
            .ok_or_else(|| {
                EngineError::InvalidRequest(format!(
                    "unknown or already-resolved Codex {kind} request `{id}`"
                ))
            })
    }

    pub async fn respond_server_request(
        &self,
        decision: &EnginePermissionDecision,
    ) -> Result<(), EngineError> {
        let pending_req = self.take_server_request(&decision.permission_id, "server")?;
        let (result_obj, behavior) = build_codex_server_request_result(&pending_req, decision);
        self.write_line(
            &json!({ "jsonrpc": "2.0", "id": pending_req.raw_rpc_id, "result": result_obj }),
            "respond_server_request",
        )
        .await?;
        self.publish_event(EngineEvent::PermissionResolved {
            permission_id: decision.permission_id.clone(),
            prompt_id: pending_req.prompt_id,
            session_id: (!pending_req.thread_id.is_empty()).then_some(pending_req.thread_id),
            behavior,
        });
        Ok(())
    }

    pub async fn respond_question_request(
        &self,
        request_id: &str,
        answers: &Value,
        cancelled: bool,
    ) -> Result<(), EngineError> {
        let pending_req = self.take_server_request(request_id, "question")?;
        let result_obj = build_codex_question_result(&pending_req, answers, cancelled);
        self.write_line(
            &json!({ "jsonrpc": "2.0", "id": pending_req.raw_rpc_id, "result": result_obj }),
            "respond_question_request",
        )
        .await
    }

    pub(crate) fn publish_event(&self, event: EngineEvent) {
        self.turn_router.publish(&event);
        let _ = self.event_tx.send(event);
    }

    async fn write_line(&self, message: &Value, method: &str) -> Result<(), EngineError> {
        match timeout(
            Duration::from_millis(CODEX_RPC_TIMEOUT_MS),
            self.write_line_raw(message),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => Err(EngineError::Timeout {
                method: method.to_string(),
                timeout_ms: CODEX_RPC_TIMEOUT_MS,
            }),
        }
    }

    async fn write_line_raw(&self, message: &Value) -> Result<(), EngineError> {
        let mut bytes = serde_json::to_vec(message)?;
        bytes.push(b'\n');
        let (ack_tx, ack_rx) = oneshot::channel();
        self.writer_tx
            .send(OutboundFrame {
                bytes,
                ack: Some(ack_tx),
            })
            .await
            .map_err(|_| {
                EngineError::Transport("codex app-server stdin writer closed".to_string())
            })?;
        match ack_rx.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(EngineError::Io(err)),
            Err(_) => Err(EngineError::Transport(
                "codex app-server stdin writer closed".to_string(),
            )),
        }
    }

    fn finish_thread_init(
        &self,
        thread_id: String,
        model: Option<String>,
    ) -> (String, Option<EngineEvent>) {
        self.mark_thread_loaded(&thread_id);
        let init_ev = EngineEvent::SessionInitialized {
            session_id: Some(thread_id.clone()),
            model,
            slash_commands: vec!["compact".into(), "review".into(), "init".into()],
        };
        (thread_id, Some(init_ev))
    }

    pub async fn ensure_thread(
        &self,
        existing_thread_id: Option<&str>,
        model: Option<&str>,
        working_dir: &Path,
        mcp_servers: Option<&Value>,
        permission_mode: Option<&str>,
    ) -> Result<(String, Option<EngineEvent>), EngineError> {
        let (approval_policy, _) = build_codex_turn_policy(permission_mode, working_dir, &[]);
        let config_obj = mcp_servers
            .and_then(serialize_codex_session_mcp)
            .map(|mcp| json!({ "mcp_servers": mcp }));
        let extra_roots = working_dir_skill_roots(working_dir);
        let build_params = |thread_id: Option<&str>| {
            let mut p = json!({ "cwd": working_dir.to_string_lossy(), "model": model });
            if let Some(id) = thread_id {
                p["threadId"] = json!(id);
            }
            if let Some(ap) = approval_policy {
                p["approvalPolicy"] = json!(ap);
            }
            if let Some(cfg) = config_obj.clone() {
                p["config"] = cfg;
            }
            p
        };

        if let Some(id) = existing_thread_id
            .map(str::trim)
            .filter(|s| !is_placeholder_engine_session_id(s))
        {
            if self.is_thread_loaded(id) {
                return Ok((id.to_string(), None));
            }
            match self.request("thread/resume", build_params(Some(id))).await {
                Ok(res) => {
                    let resumed_model = nested_or_str(&res, "thread", "model", "model")
                        .or_else(|| model.map(str::to_string));
                    return Ok(self.finish_thread_init(id.to_string(), resumed_model));
                }
                Err(EngineError::Rpc { code: -32601, .. }) => {
                    return Ok(self.finish_thread_init(id.to_string(), model.map(str::to_string)));
                }
                Err(EngineError::Rpc {
                    code: -32603,
                    ref message,
                }) if is_unrecoverable_codex_rollout_error(message) => {
                    tracing::warn!(
                        workspace_id = %self.workspace_id,
                        stale_thread_id = %id,
                        error = %message,
                        "codex thread/resume hit unrecoverable rollout error; falling back to thread/start"
                    );
                }
                Err(err) => return Err(enrich_codex_engine_error(err, &extra_roots)),
            }
        }

        let result = self
            .request("thread/start", build_params(None))
            .await
            .map_err(|err| enrich_codex_engine_error(err, &extra_roots))?;
        let thread_id = nested_or_str(&result, "thread", "id", "threadId").ok_or_else(|| {
            EngineError::Transport(format_bounded_diagnostic(
                "thread/start response did not include threadId",
                Some(&self.stderr_tail),
                None,
            ))
        })?;
        let started_model = nested_or_str(&result, "thread", "model", "model")
            .or_else(|| model.map(str::to_string));
        Ok(self.finish_thread_init(thread_id, started_model))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn start_turn(
        &self,
        thread_id: &str,
        prompt_id: Uuid,
        blocks: &[ContentBlock],
        model: Option<&str>,
        effort: Option<&str>,
        permission_mode: Option<&str>,
        working_dir: &Path,
        additional_directories: &[PathBuf],
        mode: PromptMode,
    ) -> Result<Value, EngineError> {
        self.start_turn_inner(
            thread_id,
            prompt_id,
            blocks,
            model,
            effort,
            permission_mode,
            working_dir,
            additional_directories,
            mode,
            false,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn start_turn_inner(
        &self,
        thread_id: &str,
        prompt_id: Uuid,
        blocks: &[ContentBlock],
        model: Option<&str>,
        effort: Option<&str>,
        permission_mode: Option<&str>,
        working_dir: &Path,
        additional_directories: &[PathBuf],
        mode: PromptMode,
        force_workspace_policy: bool,
        allow_local_network: bool,
    ) -> Result<Value, EngineError> {
        let input = serialize_codex_input_items(blocks, mode);
        let (approval_policy, mut sandbox_policy) = build_codex_turn_policy_with_options(
            permission_mode,
            working_dir,
            additional_directories,
            allow_local_network,
        );
        if sandbox_policy.is_none() && force_workspace_policy {
            let mut policy = json!({
                "type": "workspaceWrite",
                "writableRoots": [working_dir.to_string_lossy().into_owned()],
            });
            if allow_local_network {
                policy["networkAccess"] = json!(true);
            }
            sandbox_policy = Some(policy);
        }
        let mut params = json!({
            "threadId": thread_id, "promptId": prompt_id.to_string(), "input": input, "model": model,
        });
        if let Some(eff) = effort.map(str::trim).filter(|s| !s.is_empty()) {
            params["effort"] = json!(eff);
        }
        if let Some(ap) = approval_policy {
            params["approvalPolicy"] = json!(ap);
        }
        if let Some(sp) = sandbox_policy {
            params["sandboxPolicy"] = sp;
        }
        self.request("turn/start", params)
            .await
            .map_err(|err| enrich_codex_engine_error(err, &working_dir_skill_roots(working_dir)))
    }

    pub async fn steer_turn(
        &self,
        thread_id: &str,
        expected_turn_id: Option<&str>,
        blocks: &[ContentBlock],
    ) -> Result<EngineSteerReceipt, EngineError> {
        let input = serialize_codex_input_items(blocks, PromptMode::Steer);
        let params =
            json!({ "threadId": thread_id, "expectedTurnId": expected_turn_id, "input": input });
        match self.request("turn/steer", params).await {
            Ok(result) => Ok(EngineSteerReceipt::Accepted {
                prompt_id: str_any(&result, &["turnId"])
                    .or_else(|| expected_turn_id.map(str::to_string)),
                session_id: Some(thread_id.to_string()),
                delivery_mode: "native".to_string(),
            }),
            Err(EngineError::Rpc { code, message }) => Ok(EngineSteerReceipt::Rejected {
                code: format!("rpc_{code}"),
                message,
            }),
            Err(other) => Err(other),
        }
    }

    pub async fn interrupt_turn(
        &self,
        thread_id: &str,
        turn_id: Option<&str>,
    ) -> Result<(), EngineError> {
        let params = json!({ "threadId": thread_id, "turnId": turn_id });
        let _ = self.request("turn/interrupt", params).await?;
        Ok(())
    }

    pub async fn fork_thread(
        &self,
        source_thread_id: &str,
        new_thread_id: Option<&str>,
        before_turn_id: Option<&str>,
    ) -> Result<EngineForkReceipt, EngineError> {
        ensure_non_empty_checkpoint(
            before_turn_id,
            "fork_session checkpoint_point (`beforeTurnId`) cannot be empty",
        )?;

        let result = self
            .request(
                "thread/fork",
                json!({ "threadId": source_thread_id, "newThreadId": new_thread_id, "beforeTurnId": before_turn_id }),
            )
            .await?;
        let forked_id = nested_or_str(&result, "thread", "id", "threadId")
            .or_else(|| new_thread_id.map(str::to_string))
            .ok_or_else(|| EngineError::Transport("thread/fork missing threadId".into()))?;
        self.mark_thread_loaded(&forked_id);
        let checkpoint_point = before_turn_id.map(str::to_string);
        self.publish_event(EngineEvent::SessionForked {
            source_session_id: source_thread_id.to_string(),
            session_id: forked_id.clone(),
            checkpoint_point: checkpoint_point.clone(),
        });
        Ok(EngineForkReceipt {
            source_session_id: source_thread_id.to_string(),
            forked_session_id: forked_id,
            checkpoint_point,
        })
    }

    pub async fn revert_thread(
        &self,
        thread_id: &str,
        before_turn_id: Option<&str>,
        turn_ordinal: i32,
    ) -> Result<(), EngineError> {
        ensure_non_empty_checkpoint(before_turn_id, "revert_to `beforeTurnId` cannot be empty")?;
        if before_turn_id.is_none() && turn_ordinal <= 0 {
            return Err(EngineError::InvalidRequest(
                "revert_to requires a non-empty `beforeTurnId` or positive `turn_ordinal`"
                    .to_string(),
            ));
        }
        let _ = self
            .request(
                "thread/rollback",
                json!({ "threadId": thread_id, "beforeTurnId": before_turn_id, "turnOrdinal": turn_ordinal }),
            )
            .await?;
        self.publish_event(EngineEvent::SessionReverted {
            session_id: thread_id.to_string(),
            checkpoint_point: before_turn_id.map(str::to_string),
        });
        Ok(())
    }

    pub async fn list_turns(
        &self,
        thread_id: &str,
        paginated: bool,
        before_turn_id: Option<&str>,
        limit: Option<usize>,
    ) -> Result<CodexTurnsPage, EngineError> {
        let result = self
            .request(
                "thread/turns/list",
                json!({ "threadId": thread_id, "paginated": paginated, "beforeTurnId": before_turn_id, "limit": limit }),
            )
            .await?;
        let turns = result
            .get("turns")
            .or_else(|| result.get("data"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| {
                Some(CodexTurnRecord {
                    turn_id: str_any(item, &["id", "turnId"])?,
                    status: str_any(item, &["status"]),
                    created_at: str_any(item, &["createdAt"]),
                })
            })
            .collect();

        let next_before_turn_id = str_any(&result, &["nextBeforeTurnId", "nextCursor"]);
        let has_more = result
            .get("hasMore")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| next_before_turn_id.is_some());
        Ok(CodexTurnsPage {
            turns,
            next_before_turn_id,
            has_more,
        })
    }

    pub async fn list_models(&self) -> Vec<EngineModelInfo> {
        if let Ok(guard) = self.models_cache.read()
            && let Some(cached) = guard.as_ref()
            && !cached.is_empty()
        {
            return cached.clone();
        }
        self.list_models_fresh().await
    }

    pub async fn list_models_fresh(&self) -> Vec<EngineModelInfo> {
        if let Ok(Ok(result)) = timeout(
            Duration::from_secs(3),
            self.request("model/list", json!({})),
        )
        .await
        {
            let parsed = parse_codex_models_response(&result);
            if !parsed.is_empty() {
                if let Ok(mut guard) = self.models_cache.write() {
                    *guard = Some(parsed.clone());
                }
                return parsed;
            }
        }
        if let Ok(guard) = self.models_cache.read()
            && let Some(cached) = guard.as_ref()
            && !cached.is_empty()
        {
            return cached.clone();
        }
        default_codex_models()
    }

    pub async fn probe_models_fresh(&self) -> Result<Vec<EngineModelInfo>, EngineError> {
        match timeout(
            Duration::from_secs(5),
            self.request("model/list", json!({})),
        )
        .await
        {
            Ok(Ok(result)) => {
                let parsed = parse_codex_models_response(&result);
                if !parsed.is_empty() {
                    if let Ok(mut guard) = self.models_cache.write() {
                        *guard = Some(parsed.clone());
                    }
                    Ok(parsed)
                } else {
                    Ok(default_codex_models())
                }
            }
            Ok(Err(EngineError::Rpc { code: -32601, .. })) => Ok(default_codex_models()),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(EngineError::Timeout {
                method: "model/list".to_string(),
                timeout_ms: 5_000,
            }),
        }
    }

    pub async fn read_rate_limits(&self) -> Result<Option<EngineRateLimits>, EngineError> {
        let result = self.request("account/rateLimits/read", Value::Null).await?;
        let parsed = parse_codex_rate_limits_payload(&result);
        if let Some(ref limits) = parsed
            && let Ok(mut guard) = self.latest_rate_limits.write()
        {
            *guard = Some(limits.clone());
        }
        Ok(parsed)
    }

    pub async fn shutdown(&self) -> Result<(), EngineError> {
        teardown_codex_process(
            &self.alive,
            &self.writer_shutdown,
            &self.process_job,
            &self.child,
        )
        .await;
        Ok(())
    }
}

async fn teardown_codex_process(
    alive: &AtomicBool,
    writer_shutdown: &Notify,
    process_job: &Mutex<Option<ProcessTreeJob>>,
    child: &AsyncMutex<Option<AsyncGroupChild>>,
) {
    alive.store(false, Ordering::Release);
    writer_shutdown.notify_one();
    if let Ok(mut guard) = process_job.lock()
        && let Some(job) = guard.take()
    {
        let _ = job.terminate();
    }
    if let Some(mut c) = child.lock().await.take() {
        let _ = c.kill().await;
    }
}

#[derive(Debug, PartialEq)]
enum BoundedLineRead {
    Eof,
    Line(String),
    Oversized,
}

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<BoundedLineRead> {
    let mut buf = Vec::new();
    let mut oversized = false;
    loop {
        let (consume, saw_newline, eof) = {
            let available = reader.fill_buf().await?;
            if available.is_empty() {
                (0, false, true)
            } else if let Some(newline_at) = available.iter().position(|&b| b == b'\n') {
                if !oversized {
                    if buf.len().saturating_add(newline_at) > max_bytes {
                        buf.clear();
                        oversized = true;
                    } else {
                        buf.extend_from_slice(&available[..newline_at]);
                    }
                }
                (newline_at + 1, true, false)
            } else {
                let n = available.len();
                if !oversized {
                    if buf.len().saturating_add(n) > max_bytes {
                        buf.clear();
                        oversized = true;
                    } else {
                        buf.extend_from_slice(available);
                    }
                }
                (n, false, false)
            }
        };
        if eof {
            break;
        }
        reader.consume(consume);
        if saw_newline {
            if oversized {
                return Ok(BoundedLineRead::Oversized);
            }
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(BoundedLineRead::Line(
                String::from_utf8_lossy(&buf).into_owned(),
            ));
        }
    }
    if oversized {
        Ok(BoundedLineRead::Oversized)
    } else if buf.is_empty() {
        Ok(BoundedLineRead::Eof)
    } else {
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        Ok(BoundedLineRead::Line(
            String::from_utf8_lossy(&buf).into_owned(),
        ))
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_writer_loop<W>(
    mut writer: W,
    mut rx: mpsc::Receiver<OutboundFrame>,
    writer_shutdown: Arc<Notify>,
    alive: Arc<AtomicBool>,
    child: Arc<AsyncMutex<Option<AsyncGroupChild>>>,
    process_job: Arc<Mutex<Option<ProcessTreeJob>>>,
    pending: Arc<Mutex<PendingRpcMap>>,
    stderr_tail: Arc<StderrTail>,
    turn_router: TurnEventRouter,
) where
    W: AsyncWrite + Unpin + Send + 'static,
{
    loop {
        let next = tokio::select! {
            biased;
            _ = writer_shutdown.notified() => None,
            item = rx.recv() => item,
        };
        let Some(frame) = next else {
            break;
        };
        if !alive.load(Ordering::Acquire) {
            if let Some(ack) = frame.ack {
                let _ = ack.send(Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "codex app-server stdin writer closed",
                )));
            }
            break;
        }
        let write_outcome = tokio::select! {
            biased;
            _ = writer_shutdown.notified() => None,
            res = async {
                writer.write_all(&frame.bytes).await?;
                writer.flush().await
            } => Some(res),
        };
        let Some(write_res) = write_outcome else {
            if let Some(ack) = frame.ack {
                let _ = ack.send(Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "codex app-server stdin writer closed",
                )));
            }
            break;
        };
        match write_res {
            Ok(()) => {
                if let Some(ack) = frame.ack {
                    let _ = ack.send(Ok(()));
                }
            }
            Err(err) => {
                if let Some(ack) = frame.ack {
                    let _ = ack.send(Err(err));
                }
                teardown_codex_process(&alive, &writer_shutdown, &process_job, &child).await;
                if let Ok(mut map) = pending.lock() {
                    for (_, (tx, mark)) in map.drain() {
                        let _ = tx.send(Err(EngineError::Transport(format_bounded_diagnostic(
                            "codex app-server stdin write failed",
                            Some(&stderr_tail),
                            Some(mark),
                        ))));
                    }
                }
                turn_router.fail_active_turns("codex app-server stdin write failed", &stderr_tail);
                break;
            }
        }
    }
    drop(writer);
    rx.close();
    while let Some(frame) = rx.recv().await {
        if let Some(ack) = frame.ack {
            let _ = ack.send(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "codex app-server stdin writer closed",
            )));
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_reader_loop<R>(
    reader: R,
    writer_tx: mpsc::Sender<OutboundFrame>,
    writer_shutdown: Arc<Notify>,
    child: Arc<AsyncMutex<Option<AsyncGroupChild>>>,
    process_job: Arc<Mutex<Option<ProcessTreeJob>>>,
    pending: Arc<Mutex<PendingRpcMap>>,
    server_requests: Arc<Mutex<PendingServerRequestMap>>,
    turn_router: TurnEventRouter,
    event_tx: broadcast::Sender<EngineEvent>,
    stderr_tail: Arc<StderrTail>,
    latest_rate_limits: Arc<RwLock<Option<EngineRateLimits>>>,
    compaction_states: Arc<RwLock<HashMap<String, CodexAutoCompactionThreadState>>>,
    alive: Arc<AtomicBool>,
) where
    R: AsyncRead + Unpin + Send + 'static,
{
    let mut reader = BufReader::new(reader);
    loop {
        let line = match read_bounded_line(&mut reader, MAX_STDOUT_LINE_BYTES).await {
            Ok(BoundedLineRead::Line(line)) => line,
            Ok(BoundedLineRead::Oversized) => {
                tracing::warn!(
                    limit_bytes = MAX_STDOUT_LINE_BYTES,
                    "codex app-server emitted stdout line exceeding limit; discarding frame"
                );
                continue;
            }
            Ok(BoundedLineRead::Eof) | Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        let raw_id = msg.get("id").filter(|v| !v.is_null()).cloned();
        let method = msg.get("method").and_then(Value::as_str);

        if let Some(ref id_val) = raw_id
            && method.is_none()
        {
            let numeric_id = id_val
                .as_u64()
                .or_else(|| id_val.as_str().and_then(|s| s.parse::<u64>().ok()));
            if let Some(id) = numeric_id
                && let Some((tx, mark)) = pending.lock().ok().and_then(|mut map| map.remove(&id))
            {
                let outcome = if let Some(err_val) = msg.get("error").filter(|v| !v.is_null()) {
                    let code = err_val
                        .get("code")
                        .and_then(Value::as_i64)
                        .unwrap_or(-32000);
                    let raw_msg = str_any(err_val, &["message"])
                        .or_else(|| err_val.as_str().map(str::to_string))
                        .unwrap_or_else(|| "Codex JSON-RPC error".to_string());
                    Err(EngineError::Rpc {
                        code,
                        message: format_bounded_diagnostic(
                            &raw_msg,
                            Some(&stderr_tail),
                            Some(mark),
                        ),
                    })
                } else {
                    Ok(msg.get("result").cloned().unwrap_or(Value::Null))
                };
                let _ = tx.send(outcome);
            }
            continue;
        }

        if let (Some(id_val), Some(method_name)) = (raw_id, method) {
            let params = msg.get("params").unwrap_or(&Value::Null);
            if let Some((request_key, record, event)) =
                parse_codex_server_request(method_name, &id_val, params)
            {
                if let Ok(mut map) = server_requests.lock() {
                    map.insert(request_key, record);
                }
                turn_router.publish(&event);
                let _ = event_tx.send(event);
            } else {
                let unsupported = json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "error": {
                        "code": -32601,
                        "message": format!("Unsupported server request method `{method_name}`"),
                    }
                });
                if let Ok(mut bytes) = serde_json::to_vec(&unsupported) {
                    bytes.push(b'\n');
                    let frame = OutboundFrame { bytes, ack: None };
                    match writer_tx.try_send(frame) {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Full(frame)) => {
                            tokio::task::yield_now().await;
                            match writer_tx.try_send(frame) {
                                Ok(()) => {}
                                Err(mpsc::error::TrySendError::Full(_)) => {
                                    tracing::warn!(
                                        "codex app-server stdin writer queue saturated; tearing down stalled process"
                                    );
                                    teardown_codex_process(
                                        &alive,
                                        &writer_shutdown,
                                        &process_job,
                                        &child,
                                    )
                                    .await;
                                    break;
                                }
                                Err(mpsc::error::TrySendError::Closed(_)) => break,
                            }
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => break,
                    }
                }
            }
            continue;
        }

        if let Some(method_name) = method {
            let params = msg.get("params").unwrap_or(&Value::Null);
            for ev in normalize_codex_notification(
                method_name,
                params,
                &latest_rate_limits,
                &compaction_states,
            ) {
                turn_router.publish(&ev);
                let _ = event_tx.send(ev);
            }
        }
    }

    alive.store(false, Ordering::Release);
    writer_shutdown.notify_one();
    if let Ok(mut map) = pending.lock() {
        for (_, (tx, mark)) in map.drain() {
            let _ = tx.send(Err(EngineError::Transport(format_bounded_diagnostic(
                "codex app-server exited",
                Some(&stderr_tail),
                Some(mark),
            ))));
        }
    }
    if let Ok(mut map) = server_requests.lock() {
        map.clear();
    }
    turn_router.fail_active_turns("codex app-server exited", &stderr_tail);
}

fn ensure_non_empty_checkpoint(value: Option<&str>, message: &str) -> Result<(), EngineError> {
    if value.is_some_and(|cp| cp.trim().is_empty()) {
        return Err(EngineError::InvalidRequest(message.to_string()));
    }
    Ok(())
}

fn is_unrecoverable_codex_rollout_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("rollout")
        || lower.contains("is empty")
        || lower.contains("failed to read thread")
        || lower.contains("no such file")
        || (lower.contains("not found") && !lower.contains("model"))
}

fn working_dir_skill_roots(working_dir: &Path) -> [PathBuf; 2] {
    [
        working_dir.join(".agents").join("skills"),
        working_dir.join(".codex").join("skills"),
    ]
}

fn enrich_codex_engine_error(err: EngineError, extra_roots: &[PathBuf]) -> EngineError {
    let enrich = |msg: String| {
        crate::skills::enrich_codex_skills_traversal_error(&msg, extra_roots).unwrap_or(msg)
    };
    match err {
        EngineError::Rpc { code, message } => EngineError::Rpc {
            code,
            message: enrich(message),
        },
        EngineError::Transport(message) => EngineError::Transport(enrich(message)),
        other => other,
    }
}

pub async fn resolve_codex_binary(spec: &EngineStartSpec) -> Result<PathBuf, EngineError> {
    let env_val = |key: &str| {
        spec.env
            .get(key)
            .cloned()
            .or_else(|| std::env::var(key).ok())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    if let Some(val) = env_val("DIMO_CODEX_PATH") {
        let p = PathBuf::from(&val);
        return if p.is_file() {
            Ok(p)
        } else {
            Err(EngineError::BinaryNotFound(format!(
                "DIMO_CODEX_PATH `{val}` not found"
            )))
        };
    }
    if let Some(p) = env_val("CODEX_PATH")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Ok(p);
    }

    let bins: &[&str] = if cfg!(windows) {
        &["codex.exe", "codex.cmd"]
    } else {
        &["codex"]
    };
    let find_in = |dir: &Path| bins.iter().map(|n| dir.join(n)).find(|p| p.is_file());

    if let Some(spec_path) = spec.env.get("PATH").or_else(|| spec.env.get("Path"))
        && let Some(found) = std::env::split_paths(spec_path).find_map(|d| find_in(&d))
    {
        return Ok(found);
    }
    for name in bins {
        if let Some(found) = workspace_utils::shell::resolve_executable_path(name).await {
            return Ok(found);
        }
    }

    let mut fallback_dirs: Vec<PathBuf> = env_val("USERPROFILE")
        .or_else(|| env_val("HOME"))
        .into_iter()
        .map(|h| PathBuf::from(h).join(".local/bin"))
        .collect();
    if cfg!(windows) {
        fallback_dirs.extend(
            std::env::var("APPDATA")
                .ok()
                .map(|d| PathBuf::from(d).join("npm")),
        );
        fallback_dirs.extend(
            std::env::var("LOCALAPPDATA")
                .ok()
                .map(|d| PathBuf::from(d).join("Programs/OpenAI/Codex/bin")),
        );
    }
    fallback_dirs
        .iter()
        .find_map(|dir| find_in(dir))
        .ok_or_else(|| EngineError::BinaryNotFound("codex CLI not found".into()))
}

struct CodexHandleContext {
    spec: EngineStartSpec,
    lease: ServerHandleLease<CodexAppServer>,
    active_prompt_id: RwLock<Option<Uuid>>,
    active_turn_id: RwLock<Option<String>>,
    had_additional_directories: AtomicBool,
}

impl CodexHandleContext {
    fn server(&self) -> &Arc<CodexAppServer> {
        self.lease.server()
    }
}

/// `NativeEngineDriver` implementation backed by `CodexAppServer`.
#[derive(Default)]
pub struct CodexNativeDriver {
    handles: RwLock<HashMap<Uuid, Arc<CodexHandleContext>>>,
}

impl CodexNativeDriver {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn connect_duplex<R, W>(
        spec: EngineStartSpec,
        reader: R,
        writer: W,
        stderr_tail: Option<Arc<StderrTail>>,
    ) -> Result<(Self, EngineHandle), EngineError>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let tail = stderr_tail.unwrap_or_else(|| Arc::new(StderrTail::new()));
        let server = CodexAppServer::connect_over_io_with_stderr(
            spec.workspace_id,
            reader,
            writer,
            None,
            None,
            tail,
        );
        let roots = crate::skills::codex_extra_skill_roots(&spec.working_dir, None, &spec.env);
        server
            .handshake()
            .await
            .map_err(|err| enrich_codex_engine_error(err, &roots))?;
        let driver = Self::new();
        let handle = driver.bind_existing_server(spec, server, None);
        Ok((driver, handle))
    }

    pub fn bind_existing_server(
        &self,
        spec: EngineStartSpec,
        server: Arc<CodexAppServer>,
        initial_thread_id: Option<String>,
    ) -> EngineHandle {
        self.bind_leased_server(spec, ServerHandleLease::acquire(server), initial_thread_id)
    }

    fn bind_leased_server(
        &self,
        spec: EngineStartSpec,
        lease: ServerHandleLease<CodexAppServer>,
        initial_thread_id: Option<String>,
    ) -> EngineHandle {
        let connection_id = Uuid::new_v4();
        let official = !spec.uses_custom_base_url(NativeEngineKind::CodexNative);
        let clean_initial = initial_thread_id.filter(|s| !is_placeholder_engine_session_id(s));
        let handle = EngineHandle::new(
            connection_id,
            NativeEngineKind::CodexNative,
            spec.workspace_id,
            spec.working_dir.clone(),
            official,
            clean_initial,
        );
        let had_additional_directories = AtomicBool::new(!spec.additional_directories.is_empty());
        let ctx = Arc::new(CodexHandleContext {
            spec,
            lease,
            active_prompt_id: RwLock::new(None),
            active_turn_id: RwLock::new(None),
            had_additional_directories,
        });
        if let Ok(mut map) = self.handles.write() {
            map.insert(connection_id, ctx);
        }
        handle
    }

    async fn ensure_server_for_handle(
        &self,
        handle: &EngineHandle,
    ) -> Result<(Arc<CodexHandleContext>, Arc<CodexAppServer>), EngineError> {
        let ctx = self
            .handles
            .read()
            .ok()
            .and_then(|map| map.get(&handle.connection_id).cloned())
            .ok_or(EngineError::UnknownHandle(handle.connection_id))?;

        if ctx.server().is_alive() {
            return Ok((Arc::clone(&ctx), Arc::clone(ctx.server())));
        }

        let reconnected = get_or_spawn_workspace_server(&ctx.spec).await?;
        let reconnected_server = Arc::clone(reconnected.server());
        // Preserve in-flight turn identity across reconnection so that steer /
        // interrupt issued immediately after auto-reconnect can still find the
        // active prompt/turn IDs and reach the new server.
        let preserved_prompt_id = ctx.active_prompt_id.read().ok().and_then(|g| *g);
        let preserved_turn_id = ctx.active_turn_id.read().ok().and_then(|g| g.clone());
        let preserved_had_dirs = ctx.had_additional_directories.load(Ordering::Relaxed);
        let updated_ctx = Arc::new(CodexHandleContext {
            spec: ctx.spec.clone(),
            lease: reconnected,
            active_prompt_id: RwLock::new(preserved_prompt_id),
            active_turn_id: RwLock::new(preserved_turn_id),
            had_additional_directories: AtomicBool::new(preserved_had_dirs),
        });
        let previous =
            self.handles
                .write()
                .ok()
                .and_then(|mut map| match map.entry(handle.connection_id) {
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        Some(entry.insert(Arc::clone(&updated_ctx)))
                    }
                    std::collections::hash_map::Entry::Vacant(_) => None,
                });
        let Some(prev) = previous else {
            let new_key = CodexServerCacheKey::from_spec(&updated_ctx.spec);
            global_codex_servers()
                .release_and_shutdown_if_unused(&new_key, &updated_ctx.lease)
                .await;
            return Err(EngineError::UnknownHandle(handle.connection_id));
        };
        let prev_key = CodexServerCacheKey::from_spec(&prev.spec);
        global_codex_servers()
            .release_and_shutdown_if_unused(&prev_key, &prev.lease)
            .await;
        Ok((updated_ctx, reconnected_server))
    }

    pub async fn list_thread_turns(
        &self,
        handle: &EngineHandle,
        paginated: bool,
        before_turn_id: Option<&str>,
        limit: Option<usize>,
    ) -> Result<CodexTurnsPage, EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        let thread_id = handle
            .external_session_id()
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("handle has no bound Codex threadId".to_string())
            })?;
        server
            .list_turns(&thread_id, paginated, before_turn_id, limit)
            .await
    }
}

async fn get_or_spawn_workspace_server(
    spec: &EngineStartSpec,
) -> Result<ServerHandleLease<CodexAppServer>, EngineError> {
    let key = CodexServerCacheKey::from_spec(spec);
    global_codex_servers()
        .get_or_spawn(key, || CodexAppServer::spawn_for_workspace(spec))
        .await
}

async fn find_alive_server_for_provider(spec: &EngineStartSpec) -> Option<Arc<CodexAppServer>> {
    let target = CodexServerCacheKey::from_spec(spec);
    global_codex_servers()
        .find_alive(|key| {
            key.provider_instance_id == target.provider_instance_id
                && key.auth_fingerprint == target.auth_fingerprint
                && key.native_config_fingerprint == target.native_config_fingerprint
        })
        .await
}

#[async_trait]
impl NativeEngineDriver for CodexNativeDriver {
    fn engine_id(&self) -> &str {
        NativeEngineKind::CodexNative.engine_id()
    }

    fn kind(&self) -> Option<NativeEngineKind> {
        Some(NativeEngineKind::CodexNative)
    }

    fn supports_agent(&self, agent_kind_or_id: &str) -> bool {
        matches!(
            normalize_agent_token(agent_kind_or_id).as_str(),
            "codex" | "codex_native" | "openai_codex" | "codex_cli"
        )
    }

    fn capabilities(&self) -> EngineCapabilities {
        codex_capabilities(self.engine_id())
    }

    fn normalize_mode(&self, raw: &str) -> Option<String> {
        codex_normalize_mode(raw)
    }

    fn resolve_auth(&self, env: &HashMap<String, String>) -> EngineAuth {
        resolve_codex_auth(env)
    }

    fn prepare_launch_env(
        &self,
        locked_program: &Path,
        snapshot_env: &HashMap<String, String>,
        launch_env: &mut HashMap<String, String>,
        scrubbed_keys: &mut Vec<String>,
    ) {
        prepare_codex_launch_env(locked_program, snapshot_env, launch_env, scrubbed_keys);
    }

    fn profile_isolation_dir(&self) -> Option<(&'static str, &'static str)> {
        Some(("CODEX_HOME", "codex-home"))
    }

    fn uses_custom_base_url(&self, spec: &EngineStartSpec) -> bool {
        spec.uses_custom_base_url(NativeEngineKind::CodexNative)
    }

    fn resolve_default_model(&self, env: &HashMap<String, String>) -> Option<String> {
        resolve_codex_default_model(env)
    }

    fn resolve_default_mode(&self, env: &HashMap<String, String>) -> Option<String> {
        resolve_codex_default_mode(env)
    }

    fn bundled_models(&self) -> Vec<EngineModelInfo> {
        default_codex_models()
    }

    fn accepts_model_id(&self, model_id: &str, env: &HashMap<String, String>) -> bool {
        codex_accepts_model_id(model_id, env)
    }

    async fn invalidate_caches(&self) -> usize {
        invalidate_codex_servers().await
    }

    async fn start(&self, spec: EngineStartSpec) -> Result<EngineHandle, EngineError> {
        let lease = get_or_spawn_workspace_server(&spec).await?;
        Ok(self.bind_leased_server(spec, lease, None))
    }

    async fn send_prompt(
        &self,
        handle: &EngineHandle,
        request: EnginePromptRequest,
    ) -> Result<EngineEventStream, EngineError> {
        let (ctx, server) = self.ensure_server_for_handle(handle).await?;

        let requested = request
            .session_id
            .clone()
            .or_else(|| handle.external_session_id());
        let effective_model = request.model.as_deref().or(ctx.spec.model.as_deref());
        let effective_mcp = request.mcp_servers.as_ref().or(Some(&ctx.spec.mcp_servers));
        let effective_dirs = &request.additional_directories;
        if !effective_dirs.is_empty() {
            ctx.had_additional_directories
                .store(true, Ordering::Relaxed);
        }
        let force_workspace_policy =
            effective_dirs.is_empty() && ctx.had_additional_directories.load(Ordering::Relaxed);
        let allow_local_network = ctx
            .spec
            .env
            .get("DIMO_CLI_BIN")
            .is_some_and(|v| !v.trim().is_empty());

        let (thread_id, session_init_event) = server
            .ensure_thread(
                requested.as_deref(),
                effective_model,
                &ctx.spec.working_dir,
                effective_mcp,
                request.permission_mode.as_deref(),
            )
            .await?;
        handle.set_external_session_id(Some(thread_id.clone()));

        let turn_stream = server.turn_router().register_turn(
            TurnRouteFilter::CodexThread {
                thread_id: thread_id.clone(),
            },
            Arc::clone(server.stderr_tail()),
        );

        if let Some(init_ev) = session_init_event {
            server.publish_event(init_ev);
        }

        if let Ok(mut pid_guard) = ctx.active_prompt_id.write() {
            *pid_guard = Some(request.prompt_id);
        }
        let start_res = server
            .start_turn_inner(
                &thread_id,
                request.prompt_id,
                &request.blocks,
                effective_model,
                request.effort.as_deref(),
                request.permission_mode.as_deref(),
                &ctx.spec.working_dir,
                effective_dirs,
                request.mode,
                force_workspace_policy,
                allow_local_network,
            )
            .await?;
        if let Ok(mut guard) = ctx.active_turn_id.write() {
            *guard = nested_or_str(&start_res, "turn", "id", "turnId");
        }

        Ok(Box::pin(turn_stream))
    }

    async fn steer(
        &self,
        handle: &EngineHandle,
        request: EngineSteerRequest,
    ) -> Result<EngineSteerReceipt, EngineError> {
        let (ctx, server) = self.ensure_server_for_handle(handle).await?;
        let thread_id = request
            .session_id
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("cannot steer without active Codex threadId".into())
            })?;

        let active_pid = ctx.active_prompt_id.read().ok().and_then(|g| *g);
        if let (Some(expected_pid), Some(current_pid)) = (request.expected_prompt_id, active_pid)
            && expected_pid != current_pid
        {
            return Ok(EngineSteerReceipt::Rejected {
                code: "turn_mismatch".to_string(),
                message: format!(
                    "expected prompt `{expected_pid}` does not match active prompt `{current_pid}`"
                ),
            });
        }

        let actual_turn_id = ctx.active_turn_id.read().ok().and_then(|g| g.clone());
        let receipt = server
            .steer_turn(&thread_id, actual_turn_id.as_deref(), &request.blocks)
            .await?;
        if matches!(receipt, EngineSteerReceipt::Accepted { .. }) {
            server.publish_event(EngineEvent::PromptSteered {
                prompt_id: active_pid.map(|id| id.to_string()),
                session_id: Some(thread_id),
            });
        }
        Ok(receipt)
    }

    async fn interrupt(&self, handle: &EngineHandle) -> Result<(), EngineError> {
        let (ctx, server) = self.ensure_server_for_handle(handle).await?;
        let Some(thread_id) = handle
            .external_session_id()
            .filter(|s| !is_placeholder_engine_session_id(s))
        else {
            return Ok(());
        };
        let turn_id = ctx.active_turn_id.read().ok().and_then(|g| g.clone());
        server.interrupt_turn(&thread_id, turn_id.as_deref()).await
    }

    async fn fork_session(
        &self,
        handle: &EngineHandle,
        request: EngineForkRequest,
    ) -> Result<EngineForkReceipt, EngineError> {
        ensure_non_empty_checkpoint(
            request.checkpoint_point.as_deref(),
            "fork_session checkpoint_point cannot be empty",
        )?;
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        let source = request
            .source_session_id
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("fork_session requires a source Codex threadId".into())
            })?;
        server
            .fork_thread(
                &source,
                request.new_session_id.as_deref(),
                request.checkpoint_point.as_deref(),
            )
            .await
    }

    async fn revert_to(
        &self,
        handle: &EngineHandle,
        checkpoint: EngineCheckpoint,
    ) -> Result<(), EngineError> {
        ensure_non_empty_checkpoint(
            checkpoint.external_session_point.as_deref(),
            "revert_to external_session_point cannot be empty",
        )?;
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        let thread_id = checkpoint
            .session_id
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("revert_to requires a bound Codex threadId".into())
            })?;
        let before = checkpoint.external_session_point.as_deref();
        server
            .revert_thread(&thread_id, before, checkpoint.turn_ordinal)
            .await
    }

    async fn respond_permission(
        &self,
        handle: &EngineHandle,
        decision: EnginePermissionDecision,
    ) -> Result<(), EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        server.respond_server_request(&decision).await
    }

    async fn respond_question(
        &self,
        handle: &EngineHandle,
        request_id: &str,
        answers: Value,
        cancelled: bool,
    ) -> Result<(), EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        server
            .respond_question_request(request_id, &answers, cancelled)
            .await
    }

    async fn list_models(
        &self,
        handle: &EngineHandle,
    ) -> Result<Vec<EngineModelInfo>, EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle).await?;
        Ok(server.list_models().await)
    }

    async fn probe_models_for_provider(
        &self,
        spec: &EngineStartSpec,
    ) -> Result<Option<Vec<EngineModelInfo>>, EngineError> {
        if let Some(existing) = find_alive_server_for_provider(spec).await {
            return existing.probe_models_fresh().await.map(Some);
        }
        let mut probe_spec = spec.clone();
        probe_spec.workspace_id = Uuid::nil();
        let server = CodexAppServer::spawn_for_workspace(&probe_spec).await?;
        let probe_res = server.probe_models_fresh().await;
        let _ = server.shutdown().await;
        probe_res.map(Some)
    }

    fn rate_limits(&self, handle: &EngineHandle) -> Option<EngineRateLimits> {
        self.handles
            .read()
            .ok()?
            .get(&handle.connection_id)?
            .server()
            .latest_rate_limits()
    }

    fn cache_status(&self, _handle: &EngineHandle) -> Option<EngineCacheStatus> {
        None
    }

    async fn shutdown(&self, handle: EngineHandle) -> Result<(), EngineError> {
        let removed = self
            .handles
            .write()
            .ok()
            .and_then(|mut m| m.remove(&handle.connection_id));
        if let Some(ctx) = removed {
            let key = CodexServerCacheKey::from_spec(&ctx.spec);
            global_codex_servers()
                .release_and_shutdown_if_unused(&key, &ctx.lease)
                .await;
        }
        Ok(())
    }
}

/// Converts Dimo's canonical session MCP server map (`build_native_session_mcp_json`)
/// into the Codex `app-server` `config.mcp_servers` schema:
/// - Streamable HTTP/SSE servers use `url` + `http_headers` (NOT `headers`), with no `type`.
/// - Stdio servers use `command` + optional `args`/`env`/`cwd`, with no `type`.
///
/// Passing `headers` or foreign `type` fields raw causes Codex to omit `Authorization`
/// on Bot loopback HTTP MCP relays (401 + OAuth discovery/startup stall).
pub(crate) fn serialize_codex_session_mcp(mcp_servers: &Value) -> Option<Value> {
    let obj = mcp_servers.as_object()?;
    if obj.is_empty() {
        return None;
    }

    let mut mapped = serde_json::Map::new();
    for (name, spec) in obj {
        let trimmed_name = name.trim();
        if trimmed_name.is_empty() {
            continue;
        }
        let Some(entry) = spec.as_object() else {
            continue;
        };
        if entry.get("disabled").and_then(Value::as_bool) == Some(true)
            || entry.get("enabled").and_then(Value::as_bool) == Some(false)
        {
            continue;
        }

        let mut server = serde_json::Map::new();
        if let Some(url) = entry
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            server.insert("url".into(), Value::String(url.to_string()));
            if let Some(headers) = entry
                .get("http_headers")
                .or_else(|| entry.get("headers"))
                .and_then(Value::as_object)
            {
                let mut clean_headers = serde_json::Map::new();
                for (hk, hv) in headers {
                    let Some(val) = hv.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    clean_headers.insert(hk.clone(), Value::String(val.to_string()));
                }
                if !clean_headers.is_empty() {
                    server.insert("http_headers".into(), Value::Object(clean_headers));
                }
            }
        } else if let Some(command) = entry
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            server.insert("command".into(), Value::String(command.to_string()));
            if let Some(args) = entry.get("args").and_then(Value::as_array) {
                let clean_args: Vec<Value> = args
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| Value::String(s.to_string()))
                    .collect();
                if !clean_args.is_empty() {
                    server.insert("args".into(), Value::Array(clean_args));
                }
            }
            if let Some(env) = entry.get("env").and_then(Value::as_object) {
                let mut clean_env = serde_json::Map::new();
                for (ek, ev) in env {
                    let Some(val) = ev.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    clean_env.insert(ek.clone(), Value::String(val.to_string()));
                }
                if !clean_env.is_empty() {
                    server.insert("env".into(), Value::Object(clean_env));
                }
            }
            if let Some(cwd) = entry
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                server.insert("cwd".into(), Value::String(cwd.to_string()));
            }
        } else {
            continue;
        }

        for key in ["enabled", "required"] {
            if let Some(flag) = entry.get(key).and_then(Value::as_bool) {
                server.insert(key.into(), Value::Bool(flag));
            }
        }
        for key in ["startup_timeout_sec", "tool_timeout_sec"] {
            if let Some(val) = entry.get(key).filter(|v| v.is_number()) {
                server.insert(key.into(), val.clone());
            }
        }

        mapped.insert(trimmed_name.to_string(), Value::Object(server));
    }

    (!mapped.is_empty()).then_some(Value::Object(mapped))
}

#[cfg(test)]
mod stdio_pipe_tests {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    use super::*;

    #[tokio::test]
    async fn read_bounded_line_discards_oversized_frame_and_continues() {
        let mut payload = Vec::new();
        payload.extend_from_slice(b"{\"ok\":1}\n");
        payload.extend(std::iter::repeat_n(b'x', 128));
        payload.push(b'\n');
        payload.extend_from_slice(b"{\"ok\":2}\n");

        let mut reader = BufReader::new(std::io::Cursor::new(payload));
        assert_eq!(
            read_bounded_line(&mut reader, 32).await.unwrap(),
            BoundedLineRead::Line("{\"ok\":1}".to_string())
        );
        assert_eq!(
            read_bounded_line(&mut reader, 32).await.unwrap(),
            BoundedLineRead::Oversized
        );
        assert_eq!(
            read_bounded_line(&mut reader, 32).await.unwrap(),
            BoundedLineRead::Line("{\"ok\":2}".to_string())
        );
        assert_eq!(
            read_bounded_line(&mut reader, 32).await.unwrap(),
            BoundedLineRead::Eof
        );
    }

    #[tokio::test]
    async fn reader_loop_does_not_deadlock_when_stdin_pipe_is_full() {
        // Tiny duplex buffers force backpressure immediately when stdin isn't drained yet.
        let (server_stdout_tx, client_stdout_rx) = tokio::io::duplex(64);
        let (client_stdin_tx, server_stdin_rx) = tokio::io::duplex(64);
        let server = CodexAppServer::connect_over_io(
            Uuid::new_v4(),
            client_stdout_rx,
            client_stdin_tx,
            None,
        );

        let peer = tokio::spawn(async move {
            let mut tx = server_stdout_tx;
            let mut rx = BufReader::new(server_stdin_rx);

            // First, read the outgoing RPC request from the client.
            let mut req_line = String::new();
            rx.read_line(&mut req_line).await.unwrap();
            let req: Value = serde_json::from_str(req_line.trim()).unwrap();
            let rpc_id = req["id"].clone();

            // Now flood unsupported server-initiated requests WITHOUT reading stdin.
            // Previously, inline stdin writes in run_reader_loop deadlocked once the 64-byte pipe filled.
            for idx in 1..=24 {
                let frame = json!({
                    "jsonrpc": "2.0",
                    "id": format!("srv-{idx}"),
                    "method": "unknown/method",
                    "params": {}
                });
                let line = format!("{}\n", serde_json::to_string(&frame).unwrap());
                tx.write_all(line.as_bytes()).await.unwrap();
            }

            // Deliver the RPC response before draining the error replies from stdin.
            let resp = json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": { "ok": true }
            });
            let resp_line = format!("{}\n", serde_json::to_string(&resp).unwrap());
            tx.write_all(resp_line.as_bytes()).await.unwrap();
            tx.flush().await.unwrap();

            // Drain all 24 queued error replies written by the dedicated writer task.
            for _ in 0..24 {
                let mut reply = String::new();
                let n = rx.read_line(&mut reply).await.unwrap();
                assert!(n > 0, "expected error reply from writer task");
                let parsed: Value = serde_json::from_str(reply.trim()).unwrap();
                assert!(parsed.get("error").is_some());
            }
        });

        let result = timeout(
            Duration::from_secs(5),
            server.request("test/ping", json!({})),
        )
        .await
        .expect("RPC must not deadlock when stdin pipe fills")
        .expect("RPC result");
        assert_eq!(result["ok"], json!(true));

        timeout(Duration::from_secs(5), peer)
            .await
            .expect("peer task should complete")
            .unwrap();
        let _ = server.shutdown().await;
    }

    #[tokio::test]
    async fn request_times_out_when_stdin_write_blocks_and_shutdown_aborts_writer() {
        // Tiny 32-byte stdin buffer that nobody ever reads forces `writer.write_all` to block.
        let (_server_stdout_tx, client_stdout_rx) = tokio::io::duplex(64);
        let (client_stdin_tx, _server_stdin_rx) = tokio::io::duplex(32);
        let server = CodexAppServer::connect_over_io(
            Uuid::new_v4(),
            client_stdout_rx,
            client_stdin_tx,
            None,
        );

        let large_payload = json!({ "blob": "x".repeat(512) });
        let err = timeout(
            Duration::from_secs(2),
            server.request_with_timeout("test/wedged", large_payload, 100),
        )
        .await
        .expect("wedged stdin write must be bounded by RPC timeout")
        .expect_err("expected RPC timeout error");
        assert!(
            matches!(err, EngineError::Timeout { ref method, timeout_ms: 100 } if method == "test/wedged"),
            "unexpected error: {err:?}"
        );
        assert!(
            server.pending.lock().unwrap().is_empty(),
            "timed-out RPC must clean up pending map entry"
        );

        // Start a second caller whose write is blocked behind the full pipe, then trigger shutdown.
        let server_clone = Arc::clone(&server);
        let blocked_notify = tokio::spawn(async move {
            server_clone
                .notify("test/blocked", json!({ "blob": "y".repeat(512) }))
                .await
        });
        tokio::time::sleep(Duration::from_millis(30)).await;

        server.shutdown().await.expect("shutdown succeeds");
        let notify_res = timeout(Duration::from_secs(2), blocked_notify)
            .await
            .expect("shutdown must immediately cancel blocked write_all and unblock callers")
            .expect("notify task join");
        assert!(
            notify_res.is_err(),
            "blocked notify must fail promptly once writer shuts down"
        );
    }
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
