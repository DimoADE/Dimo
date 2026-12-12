//! Native Rust MSP JSON-RPC 2.0 client (`MuseServer`) and `MuseNativeDriver` for `muse serve`.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use command_group::AsyncGroupChild;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{Mutex as AsyncMutex, broadcast, mpsc},
    time::timeout,
};
use uuid::Uuid;
use workspace_utils::{
    jsonrpc_stdio::{JsonRpcIncoming, JsonRpcStdioConfig, JsonRpcStdioTransport},
    process::{ProcessTreeJob, group_spawn_no_window_with_job, new_hidden_tokio_command},
};

use crate::{
    conversation::ContentBlock,
    engine::{
        EngineAuth, EngineCacheStatus, EngineCapabilities, EngineCheckpoint, EngineError,
        EngineEvent, EngineEventStream, EngineHandle, EngineModelInfo, EnginePermissionDecision,
        EnginePromptRequest, EngineRateLimits, EngineStartSpec, EngineSteerReceipt,
        EngineSteerRequest, EngineToolClassification, NativeEngineDriver, NativeEngineKind,
        PromptMode, TurnEventRouter, TurnRouteFilter,
        descriptor::normalize_agent_token,
        format_bounded_diagnostic, is_placeholder_engine_session_id, map_jsonrpc_stdio_error,
        muse_protocol::{
            MuseNotificationTracker, build_muse_user_input_answers, is_muse_full_access,
            mint_uuid_v7, muse_approval_mode, muse_canonical_path, muse_capabilities,
            muse_classify_tool_call, muse_normalize_mode, muse_permission_profile,
            muse_workspace_root, normalize_muse_notification, parse_muse_models_response,
            pick_muse_approval_choice_id, prepare_muse_launch_env, resolve_muse_auth,
            resolve_muse_default_mode, resolve_muse_default_model, serialize_muse_input_items,
            serialize_muse_session_mcp, str_any,
        },
        prepare_instance_isolation_env,
        server_pool::{PooledWorkspaceServer, ServerHandleLease, WorkspaceServerPool},
        stream_router::spawn_stderr_tail_reader,
    },
    stderr_tail::StderrTail,
};

const MUSE_RPC_TIMEOUT_MS: u64 = 30_000;
const EVENT_CHANNEL_CAPACITY: usize = 512;

pub use super::muse_protocol::MuseServerCacheKey;

/// Evicts all pooled `MuseServer` instances so subsequent session launches pick up
/// modified `settings.json`, `auth.json`, or `trust.json`, shutting down idle servers.
pub async fn invalidate_muse_servers() -> usize {
    global_muse_servers().invalidate_all().await
}

const MAX_LOADED_SESSIONS: usize = 512;

#[derive(Default)]
struct LoadedSessionCache {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl LoadedSessionCache {
    fn insert(&mut self, session_id: &str) {
        if self.set.insert(session_id.to_string()) {
            self.order.push_back(session_id.to_string());
            while self.order.len() > MAX_LOADED_SESSIONS {
                if let Some(oldest) = self.order.pop_front() {
                    self.set.remove(&oldest);
                }
            }
        }
    }

    fn contains(&self, session_id: &str) -> bool {
        self.set.contains(session_id)
    }
}

#[derive(Debug, Clone, Default)]
struct MuseHandshakeInfo {
    muse_home: Option<String>,
    granted_capabilities: HashSet<String>,
}

/// Long-lived per-(workspace, instance, auth, config, sandbox) MSP JSON-RPC 2.0
/// client connected to `muse serve`.
pub struct MuseServer {
    workspace_id: Uuid,
    disable_sandbox: bool,
    transport: Arc<JsonRpcStdioTransport>,
    child: Arc<AsyncMutex<Option<AsyncGroupChild>>>,
    process_job: Arc<Mutex<Option<ProcessTreeJob>>>,
    stderr_tail: Arc<StderrTail>,
    tracker: Arc<Mutex<MuseNotificationTracker>>,
    loaded_sessions: Mutex<LoadedSessionCache>,
    session_models: RwLock<HashMap<String, String>>,
    handshake_info: RwLock<MuseHandshakeInfo>,
    turn_router: TurnEventRouter,
    event_tx: broadcast::Sender<EngineEvent>,
    latest_rate_limits: Arc<RwLock<Option<EngineRateLimits>>>,
    alive: Arc<AtomicBool>,
    active_handles: AtomicUsize,
}

impl std::fmt::Debug for MuseServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MuseServer")
            .field("workspace_id", &self.workspace_id)
            .field("disable_sandbox", &self.disable_sandbox)
            .field("alive", &self.is_alive())
            .finish()
    }
}

impl Drop for MuseServer {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        self.transport.close("muse serve dropped");
        if let Ok(mut guard) = self.process_job.lock()
            && let Some(job) = guard.take()
        {
            let _ = job.terminate();
        }
    }
}

#[async_trait]
impl PooledWorkspaceServer for MuseServer {
    fn is_alive(&self) -> bool {
        MuseServer::is_alive(self)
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

fn global_muse_servers() -> &'static WorkspaceServerPool<MuseServerCacheKey, MuseServer> {
    static SERVERS: OnceLock<WorkspaceServerPool<MuseServerCacheKey, MuseServer>> = OnceLock::new();
    SERVERS.get_or_init(WorkspaceServerPool::new)
}

impl MuseServer {
    pub async fn spawn_for_workspace(
        spec: &EngineStartSpec,
        disable_sandbox: bool,
    ) -> Result<Arc<Self>, EngineError> {
        let muse_path = resolve_muse_binary(spec).await?;
        let isolation_env = prepare_instance_isolation_env(spec, NativeEngineKind::MuseNative)?;
        let cwd = muse_canonical_path(&spec.working_dir);

        let mut args: Vec<&str> = vec!["serve", "--trust-workspace"];
        if disable_sandbox {
            args.push("--disable-sandbox");
        }

        let mut cmd = new_hidden_tokio_command(&muse_path, args);
        cmd.current_dir(&cwd);
        cmd.env("MUSE_NO_AUTO_UPDATE", "1");

        // Scrub parent credentials requested by launch policy (always scrub inherited META_API_KEY
        // unless explicitly provided in spec.env / spec.auth).
        let explicit_api_key = spec
            .env
            .get("META_API_KEY")
            .map(String::as_str)
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
            || matches!(spec.auth, EngineAuth::ApiKey { .. });
        if !explicit_api_key {
            cmd.env_remove("META_API_KEY");
        }
        for key in &spec.scrubbed_env_keys {
            if !spec.env.contains_key(key) {
                cmd.env_remove(key);
            }
        }
        for (k, v) in &isolation_env {
            cmd.env(k, v);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }

        if let EngineAuth::ApiKey { api_key, base_url } = &spec.auth {
            cmd.env("META_API_KEY", api_key);
            if let Some(url) = base_url {
                cmd.env("META_API_BASE_URL", url);
            }
        }

        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let (mut child, job) = group_spawn_no_window_with_job(&mut cmd).map_err(|e| {
            EngineError::Transport(format_bounded_diagnostic(
                &format!("spawn {}: {e}", muse_path.display()),
                None,
                None,
            ))
        })?;

        let stdin = child
            .inner()
            .stdin
            .take()
            .ok_or_else(|| EngineError::Transport("muse stdin unavailable".into()))?;
        let stdout = child
            .inner()
            .stdout
            .take()
            .ok_or_else(|| EngineError::Transport("muse stdout unavailable".into()))?;

        let stderr_tail = Arc::new(StderrTail::new());
        if let Some(stderr) = child.inner().stderr.take() {
            spawn_stderr_tail_reader(stderr, Arc::clone(&stderr_tail), "muse");
        }

        let server = Self::connect_over_io_with_stderr(
            spec.workspace_id,
            disable_sandbox,
            stdout,
            stdin,
            Some(child),
            Some(job),
            stderr_tail,
        );
        if let Err(err) = server.handshake().await {
            let _ = server.shutdown().await;
            return Err(err);
        }
        Ok(server)
    }

    pub fn connect_over_io_with_stderr<R, W>(
        workspace_id: Uuid,
        disable_sandbox: bool,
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
        let (transport, incoming_rx) = JsonRpcStdioTransport::spawn(
            reader,
            writer,
            JsonRpcStdioConfig::default().with_label("muse serve"),
        );
        let turn_router = TurnEventRouter::new();
        let server = Arc::new(Self {
            workspace_id,
            disable_sandbox,
            transport: Arc::clone(&transport),
            child: Arc::new(AsyncMutex::new(child)),
            process_job: Arc::new(Mutex::new(process_job)),
            stderr_tail: Arc::clone(&stderr_tail),
            tracker: Arc::new(Mutex::new(MuseNotificationTracker::default())),
            loaded_sessions: Mutex::new(LoadedSessionCache::default()),
            session_models: RwLock::new(HashMap::new()),
            handshake_info: RwLock::new(MuseHandshakeInfo::default()),
            turn_router: turn_router.clone(),
            event_tx: event_tx.clone(),
            latest_rate_limits: Arc::new(RwLock::new(None)),
            alive: Arc::new(AtomicBool::new(true)),
            active_handles: AtomicUsize::new(0),
        });

        let auto_approve_server = Arc::downgrade(&server);
        tokio::spawn(run_incoming_loop(
            incoming_rx,
            transport,
            Arc::clone(&server.child),
            Arc::clone(&server.process_job),
            Arc::clone(&server.tracker),
            turn_router,
            event_tx,
            stderr_tail,
            Arc::clone(&server.latest_rate_limits),
            Arc::clone(&server.alive),
            auto_approve_server,
        ));
        server
    }

    pub async fn handshake(&self) -> Result<Value, EngineError> {
        let init_params = json!({
            "clientInfo": {
                "name": "dimo",
                "title": "Dimo",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "capabilities": {
                "requestedCapabilities": ["sessionMcp"],
            },
        });
        let init_result = self.request("initialize", init_params).await?;

        let schema_version = init_result
            .get("schema")
            .and_then(|s| s.get("version"))
            .and_then(Value::as_i64);
        if let Some(version) = schema_version
            && version != 1
        {
            return Err(EngineError::Transport(format!(
                "Muse returned unsupported MSP protocol schema version `{version}`"
            )));
        }

        let granted: HashSet<String> = init_result
            .get("grantedCapabilities")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        let muse_home = str_any(&init_result, &["museHome"]);
        if let Ok(mut guard) = self.handshake_info.write() {
            guard.muse_home = muse_home;
            guard.granted_capabilities = granted;
        }

        self.notify("initialized", Value::Null).await?;
        Ok(init_result)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire) && self.transport.is_alive()
    }

    pub fn disable_sandbox(&self) -> bool {
        self.disable_sandbox
    }

    pub fn supports_session_mcp(&self) -> bool {
        self.handshake_info
            .read()
            .ok()
            .is_some_and(|info| info.granted_capabilities.contains("sessionMcp"))
    }

    pub fn muse_home(&self) -> Option<String> {
        self.handshake_info
            .read()
            .ok()
            .and_then(|info| info.muse_home.clone())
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

    pub fn mark_session_loaded(&self, session_id: &str) {
        if !is_placeholder_engine_session_id(session_id)
            && let Ok(mut guard) = self.loaded_sessions.lock()
        {
            guard.insert(session_id);
        }
    }

    pub fn is_session_loaded(&self, session_id: &str) -> bool {
        self.loaded_sessions
            .lock()
            .ok()
            .is_some_and(|guard| guard.contains(session_id))
    }

    pub fn set_session_full_access(&self, session_id: &str, full_access: bool) {
        if let Ok(mut state) = self.tracker.lock() {
            if full_access {
                state.full_access_sessions.insert(session_id.to_string());
            } else {
                state.full_access_sessions.remove(session_id);
            }
        }
    }

    pub fn mark_session_compacting(&self, session_id: &str, active: bool) {
        if let Ok(mut state) = self.tracker.lock() {
            if active {
                state.active_compact_sessions.insert(session_id.to_string());
            } else {
                state.active_compact_sessions.remove(session_id);
            }
        }
    }

    pub fn cleanup_session(&self, session_id: &str) {
        if let Ok(mut state) = self.tracker.lock() {
            state.clear_session(session_id);
        }
        if let Ok(mut models) = self.session_models.write() {
            models.remove(session_id);
        }
    }

    #[cfg(test)]
    pub(crate) fn tracker_counts_for_test(&self) -> (usize, usize) {
        self.tracker
            .lock()
            .map(|state| (state.tracked_item_count(), state.full_access_sessions.len()))
            .unwrap_or((0, 0))
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        self.request_with_timeout(method, params, MUSE_RPC_TIMEOUT_MS)
            .await
    }

    async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout_ms: u64,
    ) -> Result<Value, EngineError> {
        let mark = self.stderr_tail.mark();
        if !self.is_alive() {
            return Err(EngineError::Transport(format_bounded_diagnostic(
                "muse serve process closed",
                Some(&self.stderr_tail),
                Some(mark),
            )));
        }
        self.transport
            .request(method, params, Duration::from_millis(timeout_ms))
            .await
            .map_err(|err| map_jsonrpc_stdio_error(err, &self.stderr_tail, mark))
    }

    /// Sends a mutating MSP command RPC with an idempotent UUIDv7 `commandId`.
    pub async fn command(
        &self,
        method: &str,
        mut params: Value,
        command_id: Option<String>,
    ) -> Result<Value, EngineError> {
        let cid = command_id.unwrap_or_else(mint_uuid_v7);
        if let Some(obj) = params.as_object_mut() {
            obj.entry("commandId".to_string())
                .or_insert_with(|| json!(cid));
        }
        self.request(method, params).await
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<(), EngineError> {
        let payload = if params.is_null() {
            json!({ "jsonrpc": "2.0", "method": method })
        } else {
            json!({ "jsonrpc": "2.0", "method": method, "params": params })
        };
        self.write_line(&payload, method).await
    }

    pub(crate) fn publish_event(&self, event: EngineEvent) {
        self.turn_router.publish(&event);
        let _ = self.event_tx.send(event);
    }

    async fn write_line(&self, message: &Value, method: &str) -> Result<(), EngineError> {
        let mark = self.stderr_tail.mark();
        self.transport
            .send_raw(message, method, Duration::from_millis(MUSE_RPC_TIMEOUT_MS))
            .await
            .map_err(|err| map_jsonrpc_stdio_error(err, &self.stderr_tail, mark))
    }

    pub async fn ensure_session(
        &self,
        existing_session_id: Option<&str>,
        model: Option<&str>,
        working_dir: &Path,
        mcp_servers: Option<&Value>,
        permission_mode: Option<&str>,
    ) -> Result<(String, Option<EngineEvent>), EngineError> {
        let approval_mode = muse_approval_mode(permission_mode);
        let permission_profile = muse_permission_profile(permission_mode);
        let full_access = is_muse_full_access(permission_mode);
        let config_obj = if self.supports_session_mcp() {
            mcp_servers.and_then(serialize_muse_session_mcp)
        } else {
            None
        };

        if let Some(id) = existing_session_id
            .map(str::trim)
            .filter(|s| !is_placeholder_engine_session_id(s))
        {
            self.set_session_full_access(id, full_access);
            if self.is_session_loaded(id) {
                return Ok((id.to_string(), None));
            }

            let mut resume_params = json!({
                "sessionId": id,
                "excludeItems": true,
                "permissionProfile": permission_profile,
            });
            if let Some(cfg) = config_obj {
                resume_params["config"] = cfg;
            }
            let result = match self.command("session/resume", resume_params, None).await {
                Ok(result) => result,
                Err(error) => {
                    self.cleanup_session(id);
                    return Err(error);
                }
            };
            if result
                .get("history")
                .and_then(|h| h.get("noneReason"))
                .and_then(Value::as_str)
                == Some("projectionUnavailable")
            {
                self.cleanup_session(id);
                return Err(EngineError::Transport(format!(
                    "Muse session `{id}` history projection is unavailable; start a new session"
                )));
            }
            let resumed_model = result
                .get("session")
                .and_then(|s| s.get("modelId"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| model.map(str::to_string));

            let _ = self
                .command(
                    "session/setApprovalMode",
                    json!({ "sessionId": id, "mode": approval_mode }),
                    None,
                )
                .await;

            self.mark_session_loaded(id);
            if let Some(ref m) = resumed_model
                && let Ok(mut guard) = self.session_models.write()
            {
                guard.insert(id.to_string(), m.clone());
            }
            let init_ev = EngineEvent::SessionInitialized {
                session_id: Some(id.to_string()),
                model: resumed_model,
                slash_commands: vec!["compact".to_string()],
            };
            return Ok((id.to_string(), Some(init_ev)));
        }

        let new_session_id = mint_uuid_v7();
        self.set_session_full_access(&new_session_id, full_access);
        let canonical_cwd = muse_canonical_path(working_dir);
        let mut start_params = json!({
            "sessionId": new_session_id,
            "workspaceRoot": canonical_cwd.to_string_lossy(),
            "providerId": "meta",
            "approvalMode": approval_mode,
            "permissionProfile": permission_profile,
        });
        if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
            start_params["modelId"] = json!(m);
        }
        if let Some(cfg) = config_obj {
            start_params["config"] = cfg;
        }
        let result = match self.command("session/start", start_params, None).await {
            Ok(res) => res,
            Err(err) => {
                self.cleanup_session(&new_session_id);
                return Err(err);
            }
        };
        let returned_session_id = result
            .get("session")
            .and_then(|s| s.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let session_id = match returned_session_id {
            Some(returned) => {
                if returned != new_session_id {
                    self.cleanup_session(&new_session_id);
                }
                returned
            }
            None => new_session_id,
        };
        self.set_session_full_access(&session_id, full_access);

        let started_model = result
            .get("session")
            .and_then(|s| s.get("modelId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| model.map(str::to_string));

        self.mark_session_loaded(&session_id);
        if let Some(ref m) = started_model
            && let Ok(mut guard) = self.session_models.write()
        {
            guard.insert(session_id.clone(), m.clone());
        }

        let init_ev = EngineEvent::SessionInitialized {
            session_id: Some(session_id.clone()),
            model: started_model,
            slash_commands: vec!["compact".to_string()],
        };
        Ok((session_id, Some(init_ev)))
    }

    pub async fn maybe_switch_model(
        &self,
        session_id: &str,
        target_model: Option<&str>,
    ) -> Result<(), EngineError> {
        let Some(target) = target_model.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        let current = self
            .session_models
            .read()
            .ok()
            .and_then(|m| m.get(session_id).cloned());
        if current.as_deref() == Some(target) {
            return Ok(());
        }
        self.command(
            "session/setModel",
            json!({
                "sessionId": session_id,
                "model": { "modelId": target, "providerId": "meta" },
            }),
            None,
        )
        .await?;
        if let Ok(mut guard) = self.session_models.write() {
            guard.insert(session_id.to_string(), target.to_string());
        }
        Ok(())
    }

    pub async fn set_approval_mode(
        &self,
        session_id: &str,
        permission_mode: &str,
    ) -> Result<(), EngineError> {
        let mode = muse_approval_mode(Some(permission_mode));
        self.set_session_full_access(session_id, is_muse_full_access(Some(permission_mode)));
        let _ = self
            .command(
                "session/setApprovalMode",
                json!({ "sessionId": session_id, "mode": mode }),
                None,
            )
            .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn start_turn(
        &self,
        session_id: &str,
        blocks: &[ContentBlock],
        effort: Option<&str>,
        working_dir: &Path,
        additional_directories: &[PathBuf],
        mode: PromptMode,
        command_id: Option<String>,
    ) -> Result<Value, EngineError> {
        if mode == PromptMode::Compact {
            let result = self
                .command(
                    "session/compact",
                    json!({ "sessionId": session_id }),
                    command_id,
                )
                .await?;
            return Ok(result);
        }

        let (input, display_text) = serialize_muse_input_items(blocks, mode);
        let mut workspace_roots = vec![muse_workspace_root(working_dir)];
        for extra in additional_directories {
            let root = muse_workspace_root(extra);
            if !workspace_roots.contains(&root) {
                workspace_roots.push(root);
            }
        }
        let turn_command_id = command_id.unwrap_or_else(mint_uuid_v7);
        let mut params = json!({
            "sessionId": session_id,
            "input": input,
            "displayText": display_text,
            "workspaceRoots": workspace_roots,
            "ifBusy": "queue",
        });
        if let Some(eff) = effort.map(str::trim).filter(|s| !s.is_empty()) {
            params["reasoningEffort"] = json!(eff);
        }
        self.command("turn/start", params, Some(turn_command_id))
            .await
    }

    pub async fn steer_turn(
        &self,
        session_id: &str,
        expected_turn_id: Option<&str>,
        blocks: &[ContentBlock],
    ) -> Result<EngineSteerReceipt, EngineError> {
        let Some(turn_id) = expected_turn_id.filter(|s| !s.trim().is_empty()) else {
            return Ok(EngineSteerReceipt::Rejected {
                code: "no_active_turn".to_string(),
                message: "Muse requires an active turnId to steer".to_string(),
            });
        };
        let (input, _) = serialize_muse_input_items(blocks, PromptMode::Steer);
        let params = json!({
            "sessionId": session_id,
            "expectedTurnId": turn_id,
            "input": input,
        });
        match self.command("turn/steer", params, None).await {
            Ok(result) => Ok(EngineSteerReceipt::Accepted {
                prompt_id: str_any(&result, &["turnId"]).or_else(|| Some(turn_id.to_string())),
                session_id: Some(session_id.to_string()),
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
        session_id: &str,
        turn_id: Option<&str>,
    ) -> Result<(), EngineError> {
        let Some(tid) = turn_id.filter(|s| !s.trim().is_empty()) else {
            return Ok(());
        };
        let _ = self
            .command(
                "turn/interrupt",
                json!({ "sessionId": session_id, "turnId": tid }),
                None,
            )
            .await?;
        Ok(())
    }

    pub async fn decide_approval(
        &self,
        decision: &EnginePermissionDecision,
    ) -> Result<(), EngineError> {
        let pending = self
            .tracker
            .lock()
            .ok()
            .and_then(|s| s.pending_approvals.get(&decision.permission_id).cloned())
            .ok_or_else(|| {
                EngineError::InvalidRequest(format!(
                    "unknown or already-resolved Muse approval `{}`",
                    decision.permission_id
                ))
            })?;

        let (choice_id, behavior) =
            pick_muse_approval_choice_id(&pending, decision).ok_or_else(|| {
                EngineError::InvalidRequest(format!(
                    "Muse approval `{}` has no matching choice for decision",
                    decision.permission_id
                ))
            })?;

        self.command(
            "approval/decide",
            json!({
                "sessionId": pending.session_id,
                "approvalId": pending.approval_id,
                "requirementId": pending.requirement_id,
                "choiceId": choice_id,
            }),
            None,
        )
        .await?;

        if let Ok(mut state) = self.tracker.lock() {
            state.pending_approvals.remove(&decision.permission_id);
        }

        self.publish_event(EngineEvent::PermissionResolved {
            permission_id: pending.approval_id,
            prompt_id: pending.turn_id,
            session_id: Some(pending.session_id),
            behavior,
        });
        Ok(())
    }

    pub async fn answer_user_input(
        &self,
        request_id: &str,
        answers: &Value,
        cancelled: bool,
    ) -> Result<(), EngineError> {
        let pending = self
            .tracker
            .lock()
            .ok()
            .and_then(|s| s.pending_user_inputs.get(request_id).cloned())
            .ok_or_else(|| {
                EngineError::InvalidRequest(format!(
                    "unknown or already-resolved Muse userInput request `{request_id}`"
                ))
            })?;

        let encoded = build_muse_user_input_answers(&pending, answers, cancelled);
        self.command(
            "userInput/answer",
            json!({
                "sessionId": pending.session_id,
                "userInputId": pending.user_input_id,
                "answers": encoded,
            }),
            None,
        )
        .await?;

        if let Ok(mut state) = self.tracker.lock() {
            state.pending_user_inputs.remove(request_id);
        }
        Ok(())
    }

    pub async fn list_models(&self) -> Vec<EngineModelInfo> {
        if let Ok(Ok(result)) = timeout(
            Duration::from_secs(5),
            self.request("model/list", json!({})),
        )
        .await
        {
            return parse_muse_models_response(&result);
        }
        Vec::new()
    }

    pub async fn shutdown(&self) -> Result<(), EngineError> {
        teardown_muse_process(
            &self.alive,
            &self.transport,
            &self.process_job,
            &self.child,
            "muse serve shut down",
        )
        .await;
        Ok(())
    }
}


mod driver;
pub use driver::{MuseNativeDriver, resolve_muse_binary};
use driver::*;

#[cfg(test)]
mod stdio_pipe_tests;

#[cfg(test)]
#[path = "../muse_tests.rs"]
mod tests;
