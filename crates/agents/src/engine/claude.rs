//! Native Claude Code driver communicating over stdio JSON-RPC 2.0 with
//! `scripts/claude-native-driver.mjs` on Dimo's managed or system Node.js runtime.
//!
//! Surfaces `canUseTool` permission hooks, `AskUserQuestion` elicitation, `session/fork`,
//! `session/revert` (`resumeSessionAt`), `SDKRateLimitInfo`, live subagent telemetry,
//! `TodoWrite` plan updates, token usage, and official-session-only `promptCacheExpiresAt`.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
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
    jsonrpc_stdio::{
        JsonRpcIncoming, JsonRpcStdioConfig, JsonRpcStdioError, JsonRpcStdioTransport,
    },
    process::{ProcessTreeJob, group_spawn_no_window_with_job, new_hidden_tokio_command},
};

use super::{
    claude_events::{
        apply_claude_env_to_models, classify_claude_tool_call, claude_accepts_model_id,
        claude_capabilities, claude_normalize_mode, default_claude_permission_options,
        encode_claude_question_answers, normalize_sidecar_event, parse_sidecar_models,
        prepare_claude_launch_env, resolve_claude_auth, resolve_claude_default_mode,
        resolve_claude_default_model, serialize_sidecar_blocks, str_opt, str_or,
    },
    claude_pool::{
        CLAUDE_POOL_DEFAULT_IDLE_TTL, ClaudePoolKey, ClaudeSidecarPool, global_claude_sidecar_pool,
    },
};
pub use super::claude_events::{
    default_claude_models, resolve_claude_driver_script, resolve_node_executable,
};
use crate::{
    engine::{
        EngineAuth, EngineCacheStatus, EngineCapabilities, EngineCheckpoint, EngineError,
        EngineEvent, EngineEventStream, EngineForkReceipt, EngineForkRequest, EngineHandle,
        EngineModelInfo, EnginePermissionDecision, EnginePromptRequest, EngineRateLimits,
        EngineStartSpec, EngineSteerReceipt, EngineSteerRequest, EngineToolClassification,
        NativeEngineDriver, NativeEngineKind, PromptMode, TurnEventRouter, TurnRouteFilter,
        descriptor::normalize_agent_token, format_bounded_diagnostic,
        is_placeholder_engine_session_id, map_jsonrpc_stdio_error,
        prepare_instance_isolation_env_for_keys, stream_router::spawn_stderr_tail_reader,
    },
    stderr_tail::StderrTail,
};

const CLAUDE_SIDECAR_RPC_TIMEOUT_MS: u64 = 30_000;
const EVENT_CHANNEL_CAPACITY: usize = 512;

fn claude_provider_models_cache() -> &'static RwLock<HashMap<String, Vec<EngineModelInfo>>> {
    static CACHE: OnceLock<RwLock<HashMap<String, Vec<EngineModelInfo>>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

pub(crate) fn claude_provider_cache_key(spec: &EngineStartSpec) -> String {
    let instance = spec
        .provider_instance_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default");
    format!(
        "{instance}:{}:{}",
        spec.isolate_profile as u8,
        spec.auth_fingerprint()
    )
}

fn read_cached_claude_provider_models(key: &str) -> Option<Vec<EngineModelInfo>> {
    claude_provider_models_cache()
        .read()
        .ok()
        .and_then(|guard| guard.get(key).cloned())
        .filter(|models| !models.is_empty())
}

fn store_cached_claude_provider_models(key: &str, models: &[EngineModelInfo]) {
    if models.is_empty() {
        return;
    }
    if let Ok(mut guard) = claude_provider_models_cache().write() {
        guard.insert(key.to_string(), models.to_vec());
    }
}

pub fn invalidate_claude_provider_model_cache() -> usize {
    claude_provider_models_cache()
        .write()
        .map(|mut guard| {
            let count = guard.len();
            guard.clear();
            count
        })
        .unwrap_or(0)
}

fn merge_local_models_with_defaults(local: Vec<EngineModelInfo>) -> Vec<EngineModelInfo> {
    if local.is_empty() {
        return default_claude_models();
    }
    let mut merged = local;
    for fallback in default_claude_models() {
        if !merged.iter().any(|existing| existing.id == fallback.id) {
            merged.push(fallback);
        }
    }
    merged
}

#[derive(Debug, Clone)]
struct PendingSidecarServerRequest {
    raw_rpc_id: Value,
    prompt_id: Option<String>,
    session_id: Option<String>,
    input: Value,
}

/// Live JSON-RPC 2.0 connection to a `claude-native-driver.mjs` Node sidecar process.
pub struct ClaudeSidecarClient {
    transport: Arc<JsonRpcStdioTransport>,
    child: Arc<AsyncMutex<Option<AsyncGroupChild>>>,
    process_job: Arc<Mutex<Option<ProcessTreeJob>>>,
    stderr_tail: Arc<StderrTail>,
    server_requests: Arc<Mutex<HashMap<String, PendingSidecarServerRequest>>>,
    active_turns: Arc<Mutex<HashSet<String>>>,
    turn_router: TurnEventRouter,
    event_tx: broadcast::Sender<EngineEvent>,
    latest_rate_limits: Arc<RwLock<Option<EngineRateLimits>>>,
    latest_cache_status: Arc<RwLock<Option<EngineCacheStatus>>>,
    discovered_models: Arc<RwLock<Vec<EngineModelInfo>>>,
    provider_cache_key: Option<String>,
    official_session: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    poisoned: Arc<AtomicBool>,
}

impl std::fmt::Debug for ClaudeSidecarClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeSidecarClient")
            .field("alive", &self.is_alive())
            .field("poisoned", &self.is_poisoned())
            .field(
                "official_session",
                &self.official_session.load(Ordering::Relaxed),
            )
            .finish()
    }
}

impl Drop for ClaudeSidecarClient {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        self.transport.close("Claude native sidecar dropped");
        if let Ok(mut guard) = self.process_job.lock()
            && let Some(job) = guard.take()
        {
            let _ = job.terminate();
        }
    }
}

impl ClaudeSidecarClient {
    pub async fn spawn(spec: &EngineStartSpec) -> Result<Arc<Self>, EngineError> {
        let node_binary = resolve_node_executable(spec).await?;
        let script_path = resolve_claude_driver_script(spec)?;
        let isolation_env = prepare_instance_isolation_env_for_keys(
            spec,
            Some(("CLAUDE_CONFIG_DIR", "claude-config")),
        )?;

        let mut cmd = new_hidden_tokio_command(&node_binary, [&script_path]);
        cmd.current_dir(&spec.working_dir);
        for key in crate::codex_shadow_home::AMBIENT_PROVIDER_CREDENTIAL_ENV_KEYS {
            if !spec.env.contains_key(*key) {
                cmd.env_remove(key);
            }
        }
        if !spec.env.contains_key("CLAUDE_CONFIG_DIR")
            && !isolation_env.contains_key("CLAUDE_CONFIG_DIR")
        {
            cmd.env_remove("CLAUDE_CONFIG_DIR");
        }
        cmd.envs(&isolation_env).envs(&spec.env);
        for key in &spec.scrubbed_env_keys {
            cmd.env_remove(key);
        }

        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let (mut child, job) = group_spawn_no_window_with_job(&mut cmd).map_err(|err| {
            EngineError::Transport(format_bounded_diagnostic(
                &format!(
                    "failed to spawn Claude native sidecar ({} {}): {err}",
                    node_binary.display(),
                    script_path.display()
                ),
                None,
                None,
            ))
        })?;

        let stdin = child.inner().stdin.take().ok_or_else(|| {
            EngineError::Transport("Claude native sidecar stdin unavailable".into())
        })?;
        let stdout = child.inner().stdout.take().ok_or_else(|| {
            EngineError::Transport("Claude native sidecar stdout unavailable".into())
        })?;

        let stderr_tail = Arc::new(StderrTail::new());
        if let Some(stderr) = child.inner().stderr.take() {
            spawn_stderr_tail_reader(stderr, Arc::clone(&stderr_tail), "claude");
        }

        let initial_official = spec
            .auth
            .is_official_anthropic_session(&spec.env, &spec.config_overrides);
        let provider_cache_key = Some(claude_provider_cache_key(spec));
        let client = Self::connect_over_io_with_stderr_and_cache_key(
            stdout,
            stdin,
            Some(child),
            Some(job),
            stderr_tail,
            initial_official,
            provider_cache_key,
        );

        let mut merged_spec = spec.clone();
        for (k, v) in isolation_env {
            merged_spec.env.entry(k).or_insert(v);
        }
        if let Err(err) = client.initialize(&merged_spec).await {
            let _ = client.shutdown().await;
            return Err(err);
        }
        Ok(client)
    }

    pub fn connect_over_io<R, W>(
        reader: R,
        writer: W,
        child: Option<AsyncGroupChild>,
        official_session: bool,
    ) -> Arc<Self>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::connect_over_io_with_stderr_and_cache_key(
            reader,
            writer,
            child,
            None,
            Arc::new(StderrTail::new()),
            official_session,
            None,
        )
    }

    pub fn connect_over_io_with_stderr<R, W>(
        reader: R,
        writer: W,
        child: Option<AsyncGroupChild>,
        process_job: Option<ProcessTreeJob>,
        stderr_tail: Arc<StderrTail>,
        official_session: bool,
    ) -> Arc<Self>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        Self::connect_over_io_with_stderr_and_cache_key(
            reader,
            writer,
            child,
            process_job,
            stderr_tail,
            official_session,
            None,
        )
    }

    pub(crate) fn connect_over_io_with_stderr_and_cache_key<R, W>(
        reader: R,
        writer: W,
        child: Option<AsyncGroupChild>,
        process_job: Option<ProcessTreeJob>,
        stderr_tail: Arc<StderrTail>,
        official_session: bool,
        provider_cache_key: Option<String>,
    ) -> Arc<Self>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (event_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let (transport, incoming_rx) = JsonRpcStdioTransport::spawn(
            reader,
            writer,
            JsonRpcStdioConfig::default().with_label("Claude native sidecar"),
        );
        let child = Arc::new(AsyncMutex::new(child));
        let process_job = Arc::new(Mutex::new(process_job));
        let server_requests = Arc::new(Mutex::new(HashMap::new()));
        let active_turns = Arc::new(Mutex::new(HashSet::new()));
        let turn_router = TurnEventRouter::new();
        let latest_rate_limits = Arc::new(RwLock::new(None));
        let latest_cache_status = Arc::new(RwLock::new(None));
        let discovered_models = Arc::new(RwLock::new(Vec::new()));
        let official_flag = Arc::new(AtomicBool::new(official_session));
        let alive = Arc::new(AtomicBool::new(true));
        let poisoned = Arc::new(AtomicBool::new(false));

        let client = Arc::new(Self {
            transport: Arc::clone(&transport),
            child: Arc::clone(&child),
            process_job: Arc::clone(&process_job),
            stderr_tail: Arc::clone(&stderr_tail),
            server_requests: Arc::clone(&server_requests),
            active_turns: Arc::clone(&active_turns),
            turn_router: turn_router.clone(),
            event_tx: event_tx.clone(),
            latest_rate_limits: Arc::clone(&latest_rate_limits),
            latest_cache_status: Arc::clone(&latest_cache_status),
            discovered_models: Arc::clone(&discovered_models),
            provider_cache_key: provider_cache_key.clone(),
            official_session: Arc::clone(&official_flag),
            alive: Arc::clone(&alive),
            poisoned: Arc::clone(&poisoned),
        });

        tokio::spawn(run_sidecar_incoming_loop(
            incoming_rx,
            transport,
            child,
            process_job,
            server_requests,
            active_turns,
            turn_router,
            event_tx,
            stderr_tail,
            latest_rate_limits,
            latest_cache_status,
            discovered_models,
            provider_cache_key,
            official_flag,
            alive,
            poisoned,
        ));
        client
    }

    pub async fn initialize(&self, spec: &EngineStartSpec) -> Result<Value, EngineError> {
        let auth_json = match &spec.auth {
            EngineAuth::Ambient => json!({}),
            EngineAuth::ApiKey { api_key, base_url } => {
                json!({ "apiKey": api_key, "baseUrl": base_url })
            }
            EngineAuth::OAuth {
                oauth_token,
                account_email,
            } => json!({ "oauthToken": oauth_token, "accountEmail": account_email }),
        };

        let local_official = spec
            .auth
            .is_official_anthropic_session(&spec.env, &spec.config_overrides);

        let additional_dirs: Vec<String> = spec
            .additional_directories
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let mcp_servers = spec
            .mcp_servers
            .is_object()
            .then(|| spec.mcp_servers.clone());

        let params = json!({
            "workspaceId": spec.workspace_id.to_string(),
            "workingDir": spec.working_dir.to_string_lossy(),
            "model": spec.model,
            "auth": auth_json,
            "env": spec.env,
            "configOverrides": spec.config_overrides,
            "mcpServers": mcp_servers,
            "additionalDirectories": additional_dirs,
            "skipModelProbe": true,
        });
        let result = self.request("initialize", params).await?;

        let parsed_models = parse_sidecar_models(result.get("models"));
        let probe_skipped = result
            .get("modelsProbeSkipped")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if probe_skipped {
            let merged = merge_local_models_with_defaults(parsed_models);
            if let Ok(mut guard) = self.discovered_models.write() {
                *guard = merged;
            }
        } else if !parsed_models.is_empty() {
            if let Some(ref cache_key) = self.provider_cache_key {
                store_cached_claude_provider_models(cache_key, &parsed_models);
            }
            if let Ok(mut guard) = self.discovered_models.write() {
                *guard = parsed_models;
            }
        }

        let sidecar_official = result
            .get("officialAnthropicSession")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let effective_official = local_official && sidecar_official;
        self.official_session
            .store(effective_official, Ordering::Release);
        if !effective_official && let Ok(mut guard) = self.latest_cache_status.write() {
            *guard = None;
        }
        Ok(result)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire) && self.transport.is_alive()
    }

    pub fn is_poisoned(&self) -> bool {
        self.poisoned.load(Ordering::Acquire)
    }

    pub fn mark_poisoned(&self) {
        self.poisoned.store(true, Ordering::Release);
    }

    pub(crate) fn note_turn_started(&self, prompt_id: impl Into<String>) {
        if let Ok(mut turns) = self.active_turns.lock() {
            turns.insert(prompt_id.into());
        }
    }

    pub(crate) fn note_turn_finished(&self, prompt_id: &str) {
        if let Ok(mut turns) = self.active_turns.lock() {
            turns.remove(prompt_id);
        }
    }

    pub fn has_active_turns(&self) -> bool {
        self.active_turns
            .lock()
            .map(|turns| !turns.is_empty())
            .unwrap_or(true)
    }

    /// Returns `true` only when this sidecar is alive, unpoisoned, has zero
    /// active turns, zero pending in-flight RPCs, and zero unresolved server
    /// requests so it can safely be parked in the warm [`ClaudeSidecarPool`].
    pub fn is_reusable_for_pool(&self) -> bool {
        if !self.is_alive()
            || self.is_poisoned()
            || self.transport.inflight_count() > 0
            || self.has_active_turns()
        {
            return false;
        }
        self.server_requests
            .lock()
            .map(|map| map.is_empty())
            .unwrap_or(false)
    }

    /// Sends `session/reset` to clear all per-session driver state (including
    /// `permissionMode`, `establishedSessions`, `pendingSessionState`, and
    /// `cacheTracker`) and clears Rust-side session caches before returning this
    /// sidecar to [`ClaudeSidecarPool`].
    pub async fn reset_for_pool(&self) -> Result<(), EngineError> {
        if !self.is_reusable_for_pool() {
            return Err(EngineError::Transport(
                "Claude native sidecar is busy or unhealthy and cannot be returned to pool".into(),
            ));
        }
        let _ = self
            .request_with_timeout("session/reset", json!({}), Duration::from_secs(3))
            .await?;
        if let Ok(mut guard) = self.latest_cache_status.write() {
            *guard = None;
        }
        if let Ok(mut guard) = self.latest_rate_limits.write() {
            *guard = None;
        }
        if let Ok(mut map) = self.server_requests.lock() {
            map.clear();
        }
        if !self.is_reusable_for_pool() {
            return Err(EngineError::Transport(
                "Claude native sidecar became non-reusable during pool reset".into(),
            ));
        }
        Ok(())
    }

    async fn kill_process_immediately(&self, reason: &str) {
        self.alive.store(false, Ordering::Release);
        self.transport.close(reason);
        if let Ok(mut guard) = self.process_job.lock()
            && let Some(job) = guard.take()
        {
            let _ = job.terminate();
        }
        let mut child_guard = self.child.lock().await;
        if let Some(mut child) = child_guard.take() {
            let _ = child.kill().await;
        }
    }

    pub fn is_official_session(&self) -> bool {
        self.official_session.load(Ordering::Acquire)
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

    pub fn discovered_models(&self) -> Vec<EngineModelInfo> {
        if let Some(ref cache_key) = self.provider_cache_key
            && let Some(cached) = read_cached_claude_provider_models(cache_key)
        {
            return cached;
        }
        let models = self
            .discovered_models
            .read()
            .ok()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        if models.is_empty() {
            default_claude_models()
        } else {
            models
        }
    }

    pub async fn list_models_full(&self) -> Result<Vec<EngineModelInfo>, EngineError> {
        let result = self.request("models/list", json!({})).await?;
        let parsed = parse_sidecar_models(result.get("models"));
        if !parsed.is_empty() {
            if let Some(ref cache_key) = self.provider_cache_key {
                store_cached_claude_provider_models(cache_key, &parsed);
            }
            if let Ok(mut guard) = self.discovered_models.write() {
                *guard = parsed.clone();
            }
        }
        Ok(parsed)
    }

    pub fn latest_rate_limits(&self) -> Option<EngineRateLimits> {
        self.latest_rate_limits
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    pub fn latest_cache_status(&self) -> Option<EngineCacheStatus> {
        if !self.is_official_session() {
            return None;
        }
        self.latest_cache_status
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, EngineError> {
        self.request_with_timeout(
            method,
            params,
            Duration::from_millis(CLAUDE_SIDECAR_RPC_TIMEOUT_MS),
        )
        .await
    }

    pub(crate) async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        request_timeout: Duration,
    ) -> Result<Value, EngineError> {
        let mark = self.stderr_tail.mark();
        if !self.is_alive() {
            return Err(EngineError::Transport(format_bounded_diagnostic(
                "Claude native sidecar connection is closed",
                Some(&self.stderr_tail),
                Some(mark),
            )));
        }

        match self.transport.request(method, params, request_timeout).await {
            Ok(value) => Ok(value),
            Err(err) => {
                // Any transport, timeout, or oversized-line protocol error poisons
                // and immediately terminates the sidecar so it can never be reused.
                if !matches!(err, JsonRpcStdioError::Rpc { .. }) {
                    self.mark_poisoned();
                    self.kill_process_immediately(&err.to_string()).await;
                }
                Err(map_jsonrpc_stdio_error(err, &self.stderr_tail, mark))
            }
        }
    }

    pub async fn respond_permission_or_server_request(
        &self,
        decision: &EnginePermissionDecision,
    ) -> Result<(), EngineError> {
        let server_req = self
            .server_requests
            .lock()
            .ok()
            .and_then(|mut map| map.remove(&decision.permission_id));

        if let Some(pending) = server_req {
            let mark = self.stderr_tail.mark();
            let behavior = if decision.approved && !decision.interrupt {
                "allow"
            } else {
                "deny"
            };
            let response = json!({
                "jsonrpc": "2.0",
                "id": pending.raw_rpc_id,
                "result": {
                    "behavior": behavior,
                    "approved": decision.approved,
                    "optionId": decision.option_id,
                    "updatedInput": decision.updated_input,
                    "message": decision.message,
                    "interrupt": decision.interrupt,
                }
            });
            if let Err(err) = self
                .transport
                .send_raw(
                    &response,
                    "permission/respond",
                    Duration::from_millis(CLAUDE_SIDECAR_RPC_TIMEOUT_MS),
                )
                .await
            {
                self.mark_poisoned();
                self.kill_process_immediately(&err.to_string()).await;
                return Err(map_jsonrpc_stdio_error(err, &self.stderr_tail, mark));
            }
            let resolved = EngineEvent::PermissionResolved {
                permission_id: decision.permission_id.clone(),
                prompt_id: pending.prompt_id,
                session_id: pending.session_id,
                behavior: behavior.to_string(),
            };
            self.turn_router.publish(&resolved);
            let _ = self.event_tx.send(resolved);
            return Ok(());
        }

        let params = json!({
            "permissionId": decision.permission_id,
            "approved": decision.approved && !decision.interrupt,
            "decision": decision.option_id,
            "optionId": decision.option_id,
            "updatedInput": decision.updated_input,
            "message": decision.message,
            "interrupt": decision.interrupt,
        });
        let _ = self.request("permission/respond", params).await?;
        Ok(())
    }

    pub async fn respond_question(
        &self,
        request_id: &str,
        answers: Value,
        cancelled: bool,
    ) -> Result<(), EngineError> {
        let server_req = self
            .server_requests
            .lock()
            .ok()
            .and_then(|mut map| map.remove(request_id));
        if let Some(pending) = server_req {
            let mark = self.stderr_tail.mark();
            let result = if cancelled {
                json!({
                    "behavior": "deny",
                    "message": "User cancelled question",
                })
            } else {
                let mut updated = pending.input.as_object().cloned().unwrap_or_default();
                updated.insert("answers".to_string(), answers);
                json!({
                    "behavior": "allow",
                    "updatedInput": Value::Object(updated),
                })
            };
            let reply = json!({
                "jsonrpc": "2.0",
                "id": pending.raw_rpc_id,
                "result": result,
            });
            if let Err(err) = self
                .transport
                .send_raw(
                    &reply,
                    "question/respond",
                    Duration::from_millis(CLAUDE_SIDECAR_RPC_TIMEOUT_MS),
                )
                .await
            {
                self.mark_poisoned();
                self.kill_process_immediately(&err.to_string()).await;
                return Err(map_jsonrpc_stdio_error(err, &self.stderr_tail, mark));
            }
            return Ok(());
        }

        let params = json!({
            "requestId": request_id,
            "answers": answers,
            "cancelled": cancelled,
        });
        let _ = self.request("question/respond", params).await?;
        Ok(())
    }

    pub async fn shutdown(&self) -> Result<(), EngineError> {
        if self.is_alive() {
            let _ = timeout(
                Duration::from_secs(3),
                self.transport
                    .request("shutdown", json!({}), Duration::from_secs(3)),
            )
            .await;
        }
        self.kill_process_immediately("Claude native sidecar shut down")
            .await;
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_sidecar_incoming_loop(
    mut incoming_rx: mpsc::Receiver<JsonRpcIncoming>,
    transport: Arc<JsonRpcStdioTransport>,
    child: Arc<AsyncMutex<Option<AsyncGroupChild>>>,
    process_job: Arc<Mutex<Option<ProcessTreeJob>>>,
    server_requests: Arc<Mutex<HashMap<String, PendingSidecarServerRequest>>>,
    active_turns: Arc<Mutex<HashSet<String>>>,
    turn_router: TurnEventRouter,
    event_tx: broadcast::Sender<EngineEvent>,
    stderr_tail: Arc<StderrTail>,
    latest_rate_limits: Arc<RwLock<Option<EngineRateLimits>>>,
    latest_cache_status: Arc<RwLock<Option<EngineCacheStatus>>>,
    discovered_models: Arc<RwLock<Vec<EngineModelInfo>>>,
    provider_cache_key: Option<String>,
    official_session: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    poisoned: Arc<AtomicBool>,
) {
    let mut close_reason = "Claude native sidecar exited unexpectedly".to_string();
    while let Some(frame) = incoming_rx.recv().await {
        match frame {
            JsonRpcIncoming::ServerRequest {
                id: id_val,
                method: method_name,
                params,
                ..
            } => {
                if matches!(method_name.as_str(), "permission/request" | "canUseTool") {
                    let prompt_id = str_opt(&params, "promptId");
                    let session_id = str_opt(&params, "sessionId");
                    let tool_name = str_or(&params, "toolName", "unknown");
                    let input = params.get("input").cloned().unwrap_or_else(|| json!({}));
                    let event = if tool_name == "AskUserQuestion" {
                        let request_id = str_opt(&params, "requestId")
                            .or_else(|| str_opt(&params, "permissionId"))
                            .unwrap_or_else(|| match &id_val {
                                Value::Number(n) => format!("claude-question-{n}"),
                                Value::String(s) => s.clone(),
                                other => format!("claude-question-{other}"),
                            });
                        if let Ok(mut map) = server_requests.lock() {
                            map.insert(
                                request_id.clone(),
                                PendingSidecarServerRequest {
                                    raw_rpc_id: id_val,
                                    prompt_id: prompt_id.clone(),
                                    session_id: session_id.clone(),
                                    input: input.clone(),
                                },
                            );
                        }
                        EngineEvent::QuestionRequested {
                            request_id,
                            prompt_id,
                            session_id,
                            tool_call_id: str_opt(&params, "toolCallId")
                                .or_else(|| str_opt(&params, "toolUseID")),
                            questions: input
                                .get("questions")
                                .cloned()
                                .unwrap_or_else(|| json!([])),
                        }
                    } else {
                        let permission_id =
                            str_opt(&params, "permissionId").unwrap_or_else(|| match &id_val {
                                Value::Number(n) => format!("claude-perm-{n}"),
                                Value::String(s) => s.clone(),
                                other => format!("claude-perm-{other}"),
                            });
                        if let Ok(mut map) = server_requests.lock() {
                            map.insert(
                                permission_id.clone(),
                                PendingSidecarServerRequest {
                                    raw_rpc_id: id_val,
                                    prompt_id: prompt_id.clone(),
                                    session_id: session_id.clone(),
                                    input: input.clone(),
                                },
                            );
                        }
                        EngineEvent::PermissionRequested {
                            permission_id,
                            prompt_id,
                            session_id,
                            tool_name,
                            input,
                            decision_reason: str_opt(&params, "decisionReason"),
                            blocked_path: str_opt(&params, "blockedPath")
                                .or_else(|| str_opt(&params, "blocked_path")),
                            options: default_claude_permission_options(),
                        }
                    };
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
                    if transport.try_send_raw(&unsupported).is_err() {
                        poisoned.store(true, Ordering::Release);
                        transport.close("Claude native sidecar stdin writer queue saturated");
                        break;
                    }
                }
            }
            JsonRpcIncoming::Notification { method, params, .. } => {
                if method == "models/updated" {
                    let parsed = parse_sidecar_models(params.get("models"));
                    if !parsed.is_empty() {
                        if let Some(ref cache_key) = provider_cache_key {
                            store_cached_claude_provider_models(cache_key, &parsed);
                        }
                        if let Ok(mut guard) = discovered_models.write() {
                            *guard = parsed;
                        }
                    }
                } else if method == "engine/event"
                    && let Some(normalized) = normalize_sidecar_event(
                        &params,
                        &latest_rate_limits,
                        &latest_cache_status,
                        official_session.load(Ordering::Acquire),
                    )
                {
                    match &normalized {
                        EngineEvent::TurnStarted {
                            prompt_id: Some(pid),
                            ..
                        } => {
                            if let Ok(mut turns) = active_turns.lock() {
                                turns.insert(pid.clone());
                            }
                        }
                        EngineEvent::TurnCompleted { prompt_id, .. }
                        | EngineEvent::TurnError { prompt_id, .. }
                        | EngineEvent::TurnInterrupted { prompt_id, .. } => {
                            if let Ok(mut turns) = active_turns.lock() {
                                if let Some(pid) = prompt_id {
                                    turns.remove(pid);
                                } else {
                                    turns.clear();
                                }
                            }
                        }
                        _ => {}
                    }
                    turn_router.publish(&normalized);
                    let _ = event_tx.send(normalized);
                }
            }
            JsonRpcIncoming::OversizedLine { limit_bytes } => {
                poisoned.store(true, Ordering::Release);
                close_reason = format!(
                    "Claude native sidecar emitted stdout line exceeding {limit_bytes} bytes"
                );
            }
            JsonRpcIncoming::Closed { reason } => {
                close_reason = reason;
                break;
            }
            JsonRpcIncoming::Unmatched(_) | JsonRpcIncoming::NonJsonLine(_) => {}
        }
    }

    alive.store(false, Ordering::Release);
    transport.close(&close_reason);
    if let Ok(mut guard) = process_job.lock()
        && let Some(job) = guard.take()
    {
        let _ = job.terminate();
    }
    if let Some(mut c) = child.lock().await.take() {
        let _ = c.kill().await;
    }
    if let Ok(mut map) = server_requests.lock() {
        map.clear();
    }
    if let Ok(mut turns) = active_turns.lock() {
        turns.clear();
    }
    turn_router.fail_active_turns(&close_reason, &stderr_tail);
}

struct ClaudeHandleEntry {
    spec: EngineStartSpec,
    spawn_pool_key: ClaudePoolKey,
    sidecar: Arc<ClaudeSidecarClient>,
}

/// `NativeEngineDriver` backed by `scripts/claude-native-driver.mjs` with a
/// strictly isolated warm subprocess pool.
pub struct ClaudeNativeDriver {
    handles: RwLock<HashMap<Uuid, Arc<ClaudeHandleEntry>>>,
    pool: Arc<ClaudeSidecarPool>,
}

impl Default for ClaudeNativeDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl ClaudeNativeDriver {
    pub fn new() -> Self {
        Self::with_pool(Arc::clone(global_claude_sidecar_pool()))
    }

    pub fn with_pool(pool: Arc<ClaudeSidecarPool>) -> Self {
        Self {
            handles: RwLock::new(HashMap::new()),
            pool,
        }
    }

    pub fn pool(&self) -> &Arc<ClaudeSidecarPool> {
        &self.pool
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
        let initial_official = spec
            .auth
            .is_official_anthropic_session(&spec.env, &spec.config_overrides);
        let tail = stderr_tail.unwrap_or_else(|| Arc::new(StderrTail::new()));
        let sidecar = ClaudeSidecarClient::connect_over_io_with_stderr(
            reader,
            writer,
            None,
            None,
            tail,
            initial_official,
        );
        sidecar.initialize(&spec).await?;
        // In-memory duplex mocks use a zero-capacity pool so shutdown never leaks mocks into global state.
        let driver = Self::with_pool(Arc::new(ClaudeSidecarPool::new(
            0,
            CLAUDE_POOL_DEFAULT_IDLE_TTL,
        )));
        let handle = driver.bind_existing_sidecar(spec, sidecar, None);
        Ok((driver, handle))
    }

    pub fn bind_existing_sidecar(
        &self,
        spec: EngineStartSpec,
        sidecar: Arc<ClaudeSidecarClient>,
        initial_session_id: Option<String>,
    ) -> EngineHandle {
        let connection_id = Uuid::new_v4();
        let official = sidecar.is_official_session();
        let clean_initial = initial_session_id.filter(|s| !is_placeholder_engine_session_id(s));
        let spawn_pool_key = ClaudePoolKey::from_spec(&spec);
        let handle = EngineHandle::new(
            connection_id,
            NativeEngineKind::ClaudeNative,
            spec.workspace_id,
            spec.working_dir.clone(),
            official,
            clean_initial,
        );
        let entry = Arc::new(ClaudeHandleEntry {
            spec,
            spawn_pool_key,
            sidecar,
        });
        if let Ok(mut map) = self.handles.write() {
            map.insert(connection_id, entry);
        }
        handle
    }

    /// Updates the stored `additional_directories` on `handle`'s spec so that
    /// any future sidecar crash respawn via `ensure_sidecar` initializes with
    /// the latest deduplicated directory list instead of the stale initial one.
    pub fn update_additional_directories(
        &self,
        handle: &EngineHandle,
        additional_directories: &[PathBuf],
    ) {
        let normalized = normalize_additional_directories(additional_directories);
        if let Ok(mut map) = self.handles.write()
            && let Some(entry) = map.get(&handle.connection_id)
            && entry.spec.additional_directories != normalized
        {
            let mut updated_spec = entry.spec.clone();
            updated_spec.additional_directories = normalized;
            let spawn_pool_key = entry.spawn_pool_key.clone();
            let sidecar = Arc::clone(&entry.sidecar);
            map.insert(
                handle.connection_id,
                Arc::new(ClaudeHandleEntry {
                    spec: updated_spec,
                    spawn_pool_key,
                    sidecar,
                }),
            );
        }
    }

    async fn acquire_or_spawn_sidecar(
        &self,
        spec: &EngineStartSpec,
        pool_key: &ClaudePoolKey,
    ) -> Result<Arc<ClaudeSidecarClient>, EngineError> {
        if let Some(pooled) = self.pool.acquire(pool_key).await {
            let mut merged_spec = spec.clone();
            if let Ok(isolation_env) = prepare_instance_isolation_env_for_keys(
                spec,
                Some(("CLAUDE_CONFIG_DIR", "claude-config")),
            ) {
                for (k, v) in isolation_env {
                    merged_spec.env.entry(k).or_insert(v);
                }
            }
            if pooled.initialize(&merged_spec).await.is_ok() {
                return Ok(pooled);
            }
            pooled.mark_poisoned();
            let _ = pooled.shutdown().await;
        }
        ClaudeSidecarClient::spawn(spec).await
    }

    async fn ensure_sidecar(
        &self,
        handle: &EngineHandle,
    ) -> Result<Arc<ClaudeSidecarClient>, EngineError> {
        let entry = self
            .handles
            .read()
            .ok()
            .and_then(|map| map.get(&handle.connection_id).cloned())
            .ok_or(EngineError::UnknownHandle(handle.connection_id))?;

        if entry.sidecar.is_alive() {
            return Ok(Arc::clone(&entry.sidecar));
        }

        let pool_key = ClaudePoolKey::from_spec(&entry.spec);
        let respawned = self.acquire_or_spawn_sidecar(&entry.spec, &pool_key).await?;
        let replaced = Arc::new(ClaudeHandleEntry {
            spec: entry.spec.clone(),
            spawn_pool_key: pool_key,
            sidecar: Arc::clone(&respawned),
        });
        if let Ok(mut map) = self.handles.write() {
            map.insert(handle.connection_id, replaced);
        }
        Ok(respawned)
    }
}

fn normalize_additional_directories(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut normalized = Vec::with_capacity(dirs.len());
    for dir in dirs {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if !normalized.iter().any(|existing| existing == dir) {
            normalized.push(dir.clone());
        }
    }
    normalized
}

#[async_trait]
impl NativeEngineDriver for ClaudeNativeDriver {
    fn engine_id(&self) -> &str {
        NativeEngineKind::ClaudeNative.engine_id()
    }

    fn kind(&self) -> Option<NativeEngineKind> {
        Some(NativeEngineKind::ClaudeNative)
    }

    fn supports_agent(&self, agent_kind_or_id: &str) -> bool {
        matches!(
            normalize_agent_token(agent_kind_or_id).as_str(),
            "claude_code" | "claudecode" | "claude" | "claude_native"
        )
    }

    fn capabilities(&self) -> EngineCapabilities {
        claude_capabilities(self.engine_id())
    }

    fn normalize_mode(&self, raw: &str) -> Option<String> {
        claude_normalize_mode(raw)
    }

    fn resolve_auth(&self, env: &HashMap<String, String>) -> EngineAuth {
        resolve_claude_auth(env)
    }

    fn prepare_launch_env(
        &self,
        locked_program: &Path,
        _snapshot_env: &HashMap<String, String>,
        launch_env: &mut HashMap<String, String>,
        _scrubbed_keys: &mut Vec<String>,
    ) {
        prepare_claude_launch_env(locked_program, launch_env);
    }

    fn profile_isolation_dir(&self) -> Option<(&'static str, &'static str)> {
        Some(("CLAUDE_CONFIG_DIR", "claude-config"))
    }

    fn uses_custom_base_url(&self, spec: &EngineStartSpec) -> bool {
        !spec
            .auth
            .is_official_anthropic_session(&spec.env, &spec.config_overrides)
    }

    fn resolve_default_model(&self, env: &HashMap<String, String>) -> Option<String> {
        resolve_claude_default_model(env)
    }

    fn resolve_default_mode(&self, env: &HashMap<String, String>) -> Option<String> {
        resolve_claude_default_mode(env)
    }

    fn model_aliases(&self, env: &HashMap<String, String>) -> HashMap<String, String> {
        crate::end_turn_usage::collect_claude_model_aliases(env)
    }

    fn bundled_models(&self) -> Vec<EngineModelInfo> {
        default_claude_models()
    }

    fn apply_env_to_models(
        &self,
        models: &mut Vec<EngineModelInfo>,
        env: &HashMap<String, String>,
    ) {
        apply_claude_env_to_models(models, env);
    }

    fn accepts_model_id(&self, model_id: &str, env: &HashMap<String, String>) -> bool {
        claude_accepts_model_id(model_id, env)
    }

    fn classify_tool_call(
        &self,
        raw_name: &str,
        input: &Value,
        parent_tool_use_id: Option<&str>,
    ) -> EngineToolClassification {
        classify_claude_tool_call(raw_name, input, parent_tool_use_id)
    }

    fn encode_question_answers(
        &self,
        entries: &[(String, Vec<String>)],
        question_keys: &[(String, String)],
    ) -> Value {
        encode_claude_question_answers(entries, question_keys)
    }

    async fn start(&self, spec: EngineStartSpec) -> Result<EngineHandle, EngineError> {
        let pool_key = ClaudePoolKey::from_spec(&spec);
        let sidecar = self.acquire_or_spawn_sidecar(&spec, &pool_key).await?;
        Ok(self.bind_existing_sidecar(spec, sidecar, None))
    }

    async fn send_prompt(
        &self,
        handle: &EngineHandle,
        request: EnginePromptRequest,
    ) -> Result<EngineEventStream, EngineError> {
        let normalized_dirs = normalize_additional_directories(&request.additional_directories);
        self.update_additional_directories(handle, &normalized_dirs);
        let sidecar = self.ensure_sidecar(handle).await?;

        let prompt_id_str = request.prompt_id.to_string();
        let session_id = request
            .session_id
            .clone()
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s));
        let (text, blocks) = serialize_sidecar_blocks(&request.blocks, request.mode);

        let turn_stream = sidecar.turn_router().register_turn(
            TurnRouteFilter::ClaudePrompt {
                prompt_id: prompt_id_str.clone(),
                handle: handle.clone(),
            },
            Arc::clone(sidecar.stderr_tail()),
        );

        let additional_dirs: Vec<String> = normalized_dirs
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();

        let mut params = json!({
            "promptId": prompt_id_str,
            "sessionId": session_id,
            "resume": session_id.is_some(),
            "text": text,
            "blocks": blocks,
            "model": request.model,
            "effort": request.effort,
            "permissionMode": request.permission_mode,
        });
        if let Some(mcp) = request.mcp_servers.filter(|v| v.is_object()) {
            params["mcpServers"] = mcp;
        }
        // Always include `additionalDirectories` (even when empty) so clearing
        // linked directories on a live session overrides the initial config.
        params["additionalDirectories"] = json!(additional_dirs);

        sidecar.note_turn_started(&prompt_id_str);
        let send_result = match sidecar.request("prompt/send", params).await {
            Ok(result) => result,
            Err(err) => {
                sidecar.note_turn_finished(&prompt_id_str);
                return Err(err);
            }
        };
        if let Some(returned_sid) =
            str_opt(&send_result, "sessionId").filter(|s| !is_placeholder_engine_session_id(s))
        {
            handle.set_external_session_id(Some(returned_sid));
        }

        Ok(Box::pin(turn_stream))
    }

    async fn steer(
        &self,
        handle: &EngineHandle,
        request: EngineSteerRequest,
    ) -> Result<EngineSteerReceipt, EngineError> {
        let sidecar = self.ensure_sidecar(handle).await?;
        let (text, blocks) = serialize_sidecar_blocks(&request.blocks, PromptMode::Steer);
        let params = json!({
            "expectedPromptId": request.expected_prompt_id.map(|id| id.to_string()),
            "text": text,
            "blocks": blocks,
        });
        let result = sidecar.request("prompt/steer", params).await?;

        if result.get("status").and_then(Value::as_str) == Some("accepted") {
            Ok(EngineSteerReceipt::Accepted {
                prompt_id: str_opt(&result, "promptId"),
                session_id: str_opt(&result, "sessionId"),
                delivery_mode: str_or(&result, "deliveryMode", "native"),
            })
        } else {
            Ok(EngineSteerReceipt::Rejected {
                code: str_or(&result, "code", "rejected"),
                message: str_or(&result, "message", "Steering rejected by Claude sidecar"),
            })
        }
    }

    async fn interrupt(&self, handle: &EngineHandle) -> Result<(), EngineError> {
        let sidecar = self.ensure_sidecar(handle).await?;
        let _ = sidecar
            .request("prompt/interrupt", json!({ "reason": "user_interrupted" }))
            .await?;
        Ok(())
    }

    async fn set_permission_mode(
        &self,
        handle: &EngineHandle,
        mode: &str,
    ) -> Result<(), EngineError> {
        let sidecar = self.ensure_sidecar(handle).await?;
        let _ = sidecar
            .request("session/set_mode", json!({ "permissionMode": mode }))
            .await?;
        Ok(())
    }

    async fn fork_session(
        &self,
        handle: &EngineHandle,
        request: EngineForkRequest,
    ) -> Result<EngineForkReceipt, EngineError> {
        if let Some(ref cp) = request.checkpoint_point
            && cp.trim().is_empty()
        {
            return Err(EngineError::InvalidRequest(
                "fork_session checkpoint_point (`resumeSessionAt`) cannot be empty".into(),
            ));
        }
        let sidecar = self.ensure_sidecar(handle).await?;
        let source_session_id = request
            .source_session_id
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest(
                    "fork_session requires a source Claude sessionId".into(),
                )
            })?;

        let params = json!({
            "sessionId": source_session_id,
            "newSessionId": request.new_session_id,
            "resumeSessionAt": request.checkpoint_point,
        });
        let result = sidecar.request("session/fork", params).await?;
        let forked_id = str_opt(&result, "sessionId").ok_or_else(|| {
            EngineError::Transport("session/fork did not return sessionId".to_string())
        })?;

        Ok(EngineForkReceipt {
            source_session_id,
            forked_session_id: forked_id,
            checkpoint_point: str_opt(&result, "resumeSessionAt"),
        })
    }

    async fn revert_to(
        &self,
        handle: &EngineHandle,
        checkpoint: EngineCheckpoint,
    ) -> Result<(), EngineError> {
        let sidecar = self.ensure_sidecar(handle).await?;
        let session_id = checkpoint
            .session_id
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("revert_to requires a Claude sessionId".into())
            })?;
        let resume_session_at = checkpoint
            .external_session_point
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                EngineError::InvalidRequest(
                    "Claude native revert_to requires non-empty external_session_point (`resumeSessionAt`)"
                        .into(),
                )
            })?;

        let params = json!({ "sessionId": session_id, "resumeSessionAt": resume_session_at });
        let _ = sidecar.request("session/revert", params).await?;
        Ok(())
    }

    async fn respond_permission(
        &self,
        handle: &EngineHandle,
        decision: EnginePermissionDecision,
    ) -> Result<(), EngineError> {
        let sidecar = self.ensure_sidecar(handle).await?;
        sidecar
            .respond_permission_or_server_request(&decision)
            .await
    }

    async fn respond_question(
        &self,
        handle: &EngineHandle,
        request_id: &str,
        answers: Value,
        cancelled: bool,
    ) -> Result<(), EngineError> {
        let sidecar = self.ensure_sidecar(handle).await?;
        sidecar
            .respond_question(request_id, answers, cancelled)
            .await
    }

    async fn invalidate_caches(&self) -> usize {
        invalidate_claude_provider_model_cache() + self.pool.invalidate_and_shutdown_all().await
    }

    async fn list_models(
        &self,
        handle: &EngineHandle,
    ) -> Result<Vec<EngineModelInfo>, EngineError> {
        let sidecar = self.ensure_sidecar(handle).await?;
        Ok(sidecar.discovered_models())
    }

    async fn probe_models_for_provider(
        &self,
        spec: &EngineStartSpec,
    ) -> Result<Option<Vec<EngineModelInfo>>, EngineError> {
        let sidecar = ClaudeSidecarClient::spawn(spec).await?;
        let probe_res = sidecar.list_models_full().await;
        let _ = sidecar.shutdown().await;
        let models = probe_res?;
        if models.is_empty() {
            Ok(Some(default_claude_models()))
        } else {
            Ok(Some(models))
        }
    }

    fn rate_limits(&self, handle: &EngineHandle) -> Option<EngineRateLimits> {
        let entry = self
            .handles
            .read()
            .ok()
            .and_then(|map| map.get(&handle.connection_id).cloned())?;
        entry.sidecar.latest_rate_limits()
    }

    fn cache_status(&self, handle: &EngineHandle) -> Option<EngineCacheStatus> {
        let entry = self
            .handles
            .read()
            .ok()
            .and_then(|map| map.get(&handle.connection_id).cloned())?;
        entry.sidecar.latest_cache_status()
    }

    async fn shutdown(&self, handle: EngineHandle) -> Result<(), EngineError> {
        let removed = self
            .handles
            .write()
            .ok()
            .and_then(|mut map| map.remove(&handle.connection_id));
        if let Some(entry) = removed {
            let current_key = ClaudePoolKey::from_spec(&entry.spec);
            if current_key == entry.spawn_pool_key
                && self.pool.max_idle() > 0
                && entry.sidecar.is_reusable_for_pool()
            {
                if entry.sidecar.reset_for_pool().await.is_ok() {
                    self.pool.release(current_key, Arc::clone(&entry.sidecar)).await;
                } else {
                    entry.sidecar.mark_poisoned();
                    entry.sidecar.shutdown().await?;
                }
            } else {
                entry.sidecar.shutdown().await?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use futures::StreamExt;
    use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};

    use super::*;
    use crate::conversation::ContentBlock;

    fn test_spec(base_url: Option<&str>) -> EngineStartSpec {
        let mut env = HashMap::new();
        if let Some(url) = base_url {
            env.insert("ANTHROPIC_BASE_URL".to_string(), url.to_string());
        }
        EngineStartSpec {
            workspace_id: Uuid::new_v4(),
            working_dir: PathBuf::from("."),
            provider_instance_id: None,
            auth: EngineAuth::Ambient,
            model: Some("claude-sonnet-4-5".to_string()),
            config_overrides: Value::Null,
            env,
            ..Default::default()
        }
    }

    async fn send_reply<W: AsyncWrite + Unpin>(writer: &mut W, id: &Option<Value>, result: Value) {
        let line = format!(
            "{}\n",
            json!({ "jsonrpc": "2.0", "id": id, "result": result })
        );
        writer.write_all(line.as_bytes()).await.unwrap();
    }

    async fn send_event<W: AsyncWrite + Unpin>(writer: &mut W, params: Value) {
        let line = format!(
            "{}\n",
            json!({ "jsonrpc": "2.0", "method": "engine/event", "params": params })
        );
        writer.write_all(line.as_bytes()).await.unwrap();
    }

    #[tokio::test]
    async fn claude_native_driver_handles_permissions_questions_subagents_cache_ttl_and_revert() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (client_read, client_write) = tokio::io::split(client_io);
        let (server_read, mut server_write) = tokio::io::split(server_io);

        let spec = test_spec(None);
        let sidecar = ClaudeSidecarClient::connect_over_io(client_read, client_write, None, true);

        let mock_sidecar = tokio::spawn(async move {
            let mut lines = BufReader::new(server_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let req: Value = serde_json::from_str(&line).expect("valid jsonrpc");
                let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                let id = req.get("id").cloned();

                match method {
                    "initialize" => {
                        let res = json!({
                            "protocolVersion": "1.0",
                            "engineId": "claude-native",
                            "officialAnthropicSession": true,
                            "models": [{ "value": "claude-opus-4-7", "displayName": "Claude Opus 4.7" }],
                        });
                        send_reply(&mut server_write, &id, res).await;
                    }
                    "prompt/send" => {
                        assert!(req["params"]["sessionId"].is_null());
                        assert_eq!(req["params"]["resume"], false);
                        let pid = req["params"]["promptId"].as_str().unwrap_or("").to_string();
                        let res = json!({ "accepted": true, "promptId": pid, "sessionId": "claude-sess-1" });
                        send_reply(&mut server_write, &id, res).await;

                        let mock_events = [
                            json!({ "kind": "session_initialized", "sessionId": "claude-sess-1", "model": "claude-opus-4-7", "slashCommands": ["compact", "review"] }),
                            json!({ "kind": "permission_requested", "permissionId": "perm-1", "promptId": pid, "sessionId": "claude-sess-1", "toolName": "Bash", "input": { "command": "ls" } }),
                            json!({ "kind": "question_requested", "requestId": "q-1", "promptId": pid, "sessionId": "claude-sess-1", "questions": [{ "question": "Target?", "options": [{ "label": "web" }] }] }),
                            json!({ "kind": "plan_updated", "promptId": pid, "sessionId": "claude-sess-1", "entries": [{ "content": "Audit engine", "status": "in_progress" }] }),
                            json!({ "kind": "usage_updated", "promptId": pid, "sessionId": "claude-sess-1", "usage": { "inputTokens": 200, "outputTokens": 50, "totalCostUsd": 0.01 } }),
                            json!({ "kind": "subagent/spawn", "promptId": pid, "sessionId": "claude-sess-1", "subagentId": "sub-1", "subagentType": "research", "description": "Inspect files" }),
                            json!({ "kind": "cache_status_updated", "promptId": pid, "sessionId": "claude-sess-1", "cacheStatus": { "promptCacheExpiresAt": "2026-11-14T12:05:00Z", "promptCacheTtlRemainingMs": 295_000, "cacheTtlTier": "5m" } }),
                            json!({ "kind": "rate_limits_updated", "promptId": pid, "sessionId": "claude-sess-1", "rateLimits": { "requestsRemaining": 12, "utilization": 0.75, "resetAt": "2026-11-14T13:00:00Z" } }),
                            json!({ "kind": "turn_completed", "promptId": pid, "sessionId": "claude-sess-1", "uuid": "msg-uuid-42", "stopReason": "end_turn", "served_model": "claude-opus-4-7" }),
                        ];
                        for ev in mock_events {
                            send_event(&mut server_write, ev).await;
                        }
                    }
                    "permission/respond" => {
                        assert_eq!(req["params"]["permissionId"], "perm-1");
                        assert_eq!(req["params"]["approved"], true);
                        let res = json!({ "resolved": true, "permissionId": "perm-1", "behavior": "allow" });
                        send_reply(&mut server_write, &id, res).await;
                    }
                    "question/respond" => {
                        assert_eq!(req["params"]["requestId"], "q-1");
                        assert_eq!(req["params"]["answers"]["Target?"], "web");
                        let res = json!({ "resolved": true, "requestId": "q-1" });
                        send_reply(&mut server_write, &id, res).await;
                    }
                    "session/revert" => {
                        assert_eq!(req["params"]["resumeSessionAt"], "msg-uuid-10");
                        let res = json!({ "reverted": true, "sessionId": "claude-sess-1", "resumeSessionAt": "msg-uuid-10" });
                        send_reply(&mut server_write, &id, res).await;
                        break;
                    }
                    _ => {}
                }
            }
        });

        sidecar.initialize(&spec).await.expect("init succeeds");
        let driver = ClaudeNativeDriver::new();
        let handle = driver.bind_existing_sidecar(
            spec,
            Arc::clone(&sidecar),
            Some("prepared-placeholder".into()),
        );
        assert!(handle.external_session_id().is_none());

        let models = driver.list_models(&handle).await.unwrap();
        assert_eq!(models[0].id, "claude-opus-4-7");

        let req = EnginePromptRequest {
            prompt_id: Uuid::new_v4(),
            blocks: vec![ContentBlock::Text {
                text: "Inspect project".into(),
            }],
            session_id: Some("prepared-placeholder".into()),
            mode: PromptMode::Normal,
            ..Default::default()
        };
        let events: Vec<EngineEvent> = driver
            .send_prompt(&handle, req)
            .await
            .unwrap()
            .collect()
            .await;
        assert!(events.iter().any(|ev| matches!(
            ev,
            EngineEvent::QuestionRequested { request_id, .. } if request_id == "q-1"
        )));
        assert!(
            events
                .iter()
                .any(|ev| matches!(ev, EngineEvent::PlanUpdated { .. }))
        );
        assert!(
            events
                .iter()
                .any(|ev| matches!(ev, EngineEvent::UsageUpdated { .. }))
        );

        let decision = EnginePermissionDecision {
            permission_id: "perm-1".into(),
            approved: true,
            option_id: Some("allow_always".into()),
            updated_input: None,
            message: None,
            interrupt: false,
        };
        driver.respond_permission(&handle, decision).await.unwrap();
        driver
            .respond_question(&handle, "q-1", json!({ "Target?": "web" }), false)
            .await
            .unwrap();

        let checkpoint = EngineCheckpoint {
            turn_ordinal: 1,
            external_session_point: Some("msg-uuid-10".into()),
            ..Default::default()
        };
        driver.revert_to(&handle, checkpoint).await.unwrap();
        mock_sidecar.await.expect("mock sidecar finished");
    }

    #[test]
    fn resolve_claude_driver_script_never_loads_from_untrusted_working_dir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let fake_scripts = tmp.path().join("scripts");
        std::fs::create_dir_all(&fake_scripts).unwrap();
        let untrusted = fake_scripts.join("claude-native-driver.mjs");
        std::fs::write(&untrusted, "console.log('hijack');").unwrap();

        let mut spec = test_spec(None);
        spec.working_dir = tmp.path().to_path_buf();

        let resolved = resolve_claude_driver_script(&spec).expect("resolves repo script");
        assert_ne!(
            resolved.canonicalize().unwrap(),
            untrusted.canonicalize().unwrap()
        );
    }

    #[test]
    fn non_official_proxy_sessions_never_expose_synthesized_cache_status() {
        let proxy_spec = test_spec(Some("https://my-proxy.example.com/v1"));
        assert!(
            !proxy_spec
                .auth
                .is_official_anthropic_session(&proxy_spec.env, &proxy_spec.config_overrides)
        );

        let latest_rate = Arc::new(RwLock::new(None));
        let latest_cache = Arc::new(RwLock::new(None));
        let dropped = normalize_sidecar_event(
            &json!({
                "kind": "cache_status_updated",
                "sessionId": "s1",
                "cacheStatus": {
                    "promptCacheExpiresAt": "2026-11-14T12:05:00Z",
                    "promptCacheTtlRemainingMs": 120_000,
                    "cacheTtlTier": "5m"
                }
            }),
            &latest_rate,
            &latest_cache,
            false,
        );
        assert!(dropped.is_none());
        assert!(latest_cache.read().unwrap().is_none());
    }

    #[test]
    fn claude_driver_accepts_model_id_filters_foreign_models_unless_custom_base_url() {
        let driver = ClaudeNativeDriver::new();
        let official = HashMap::new();
        assert!(driver.accepts_model_id("claude-opus-4-7", &official));
        assert!(driver.accepts_model_id("sonnet", &official));
        assert!(!driver.accepts_model_id("gpt-5.4", &official));
        assert!(!driver.accepts_model_id("codex-mini", &official));
        assert!(!driver.accepts_model_id("gemini-2.5-pro", &official));

        let mut custom = HashMap::new();
        custom.insert(
            "ANTHROPIC_BASE_URL".to_string(),
            "https://proxy.example.com/v1".to_string(),
        );
        assert!(driver.accepts_model_id("gpt-5.4", &custom));
    }

    #[test]
    fn assistant_message_event_prefers_message_id_over_per_frame_uuid() {
        let latest_rate = Arc::new(RwLock::new(None));
        let latest_cache = Arc::new(RwLock::new(None));

        let with_message_id = normalize_sidecar_event(
            &json!({
                "kind": "assistant_message",
                "sessionId": "sess-1",
                "promptId": "p-1",
                "messageId": "msg_api_42",
                "uuid": "frame-uuid-99",
                "text": "Hello"
            }),
            &latest_rate,
            &latest_cache,
            true,
        );
        assert!(matches!(
            with_message_id,
            Some(EngineEvent::AssistantMessage {
                message_id: Some(ref mid),
                ref text,
                ..
            }) if mid == "msg_api_42" && text == "Hello"
        ));

        let fallback_uuid = normalize_sidecar_event(
            &json!({
                "kind": "assistant_message",
                "sessionId": "sess-1",
                "promptId": "p-1",
                "uuid": "frame-uuid-100",
                "text": "Fallback"
            }),
            &latest_rate,
            &latest_cache,
            true,
        );
        assert!(matches!(
            fallback_uuid,
            Some(EngineEvent::AssistantMessage {
                message_id: Some(ref mid),
                ref text,
                ..
            }) if mid == "frame-uuid-100" && text == "Fallback"
        ));
    }

    #[test]
    fn apply_claude_env_to_models_replaces_alias_labels_and_inserts_mapped_models() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut models = default_claude_models();
        let mut env = HashMap::new();
        env.insert(
            "CLAUDE_CONFIG_DIR".to_string(),
            dir.path().to_string_lossy().to_string(),
        );
        env.insert("ANTHROPIC_MODEL".to_string(), "glm-5".to_string());
        env.insert(
            "ANTHROPIC_DEFAULT_SONNET_MODEL".to_string(),
            "claude-sonnet-5-5".to_string(),
        );
        env.insert(
            "ANTHROPIC_DEFAULT_FABLE_MODEL".to_string(),
            "glm-fable".to_string(),
        );

        let driver = ClaudeNativeDriver::new();
        driver.apply_env_to_models(&mut models, &env);

        let sonnet = models
            .iter()
            .find(|m| m.id == "sonnet")
            .expect("sonnet alias");
        assert_eq!(sonnet.label, "Claude Sonnet 5.5");

        let opus = models.iter().find(|m| m.id == "opus").expect("opus alias");
        assert_eq!(opus.label, "Opus (Latest Alias)");

        let glm = models
            .iter()
            .find(|m| m.id == "glm-5")
            .expect("glm-5 concrete");
        assert!(glm.is_default);
        assert!(models.iter().any(|m| m.id == "glm-fable"));
    }

    #[tokio::test]
    async fn claude_sidecar_skips_init_probe_and_updates_provider_cache_on_models_events() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (client_read, client_write) = tokio::io::split(client_io);
        let (server_read, mut server_write) = tokio::io::split(server_io);

        let mut spec = test_spec(None);
        spec.provider_instance_id = Some(format!("test-claude-cache-{}", Uuid::new_v4()));
        let cache_key = claude_provider_cache_key(&spec);
        let sidecar = ClaudeSidecarClient::connect_over_io_with_stderr_and_cache_key(
            client_read,
            client_write,
            None,
            None,
            Arc::new(StderrTail::new()),
            true,
            Some(cache_key.clone()),
        );

        let emit_live_update = Arc::new(tokio::sync::Notify::new());
        let emit_live_update_peer = Arc::clone(&emit_live_update);

        let mock_sidecar = tokio::spawn(async move {
            let mut lines = BufReader::new(server_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let req: Value = serde_json::from_str(&line).expect("valid jsonrpc");
                let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                let id = req.get("id").cloned();
                match method {
                    "initialize" => {
                        assert_eq!(req["params"]["skipModelProbe"], true);
                        let res = json!({
                            "protocolVersion": "1.0",
                            "engineId": "claude-native",
                            "officialAnthropicSession": true,
                            "modelsProbeSkipped": true,
                            "models": [{ "value": "custom-local-model", "displayName": "Custom Local" }],
                        });
                        send_reply(&mut server_write, &id, res).await;
                    }
                    "models/list" => {
                        let res = json!({
                            "models": [
                                { "value": "claude-probed-5", "displayName": "Claude Probed 5" },
                                { "value": "sonnet", "displayName": "Sonnet" }
                            ],
                        });
                        send_reply(&mut server_write, &id, res).await;

                        // Wait until the caller finishes recording the models/list reply,
                        // then emit an async models/updated notification (as on live turns).
                        emit_live_update_peer.notified().await;
                        let notif = format!(
                            "{}\n",
                            json!({
                                "jsonrpc": "2.0",
                                "method": "models/updated",
                                "params": {
                                    "models": [
                                        { "value": "claude-live-5-1", "displayName": "Claude Live 5.1" }
                                    ]
                                }
                            })
                        );
                        server_write.write_all(notif.as_bytes()).await.unwrap();
                        break;
                    }
                    _ => {}
                }
            }
        });

        sidecar.initialize(&spec).await.expect("init succeeds");
        let init_models = sidecar.discovered_models();
        assert_eq!(init_models[0].id, "custom-local-model");
        assert!(init_models.iter().any(|m| m.id == "claude-sonnet-4-6"));
        assert!(read_cached_claude_provider_models(&cache_key).is_none());

        let probed = sidecar
            .list_models_full()
            .await
            .expect("models/list succeeds");
        assert_eq!(probed[0].id, "claude-probed-5");
        assert_eq!(
            read_cached_claude_provider_models(&cache_key).unwrap()[0].id,
            "claude-probed-5"
        );

        emit_live_update.notify_one();
        mock_sidecar.await.expect("mock sidecar finished");
        tokio::time::sleep(Duration::from_millis(30)).await;

        let updated = sidecar.discovered_models();
        assert_eq!(updated[0].id, "claude-live-5-1");
        assert_eq!(
            read_cached_claude_provider_models(&cache_key).unwrap()[0].id,
            "claude-live-5-1"
        );
    }

    #[tokio::test]
    async fn claude_native_update_additional_directories_updates_handle_spec_for_respawn() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (client_read, client_write) = tokio::io::split(client_io);
        let (server_read, mut server_write) = tokio::io::split(server_io);

        let captured_prompts = Arc::new(Mutex::new(Vec::<Value>::new()));
        let captured_for_peer = Arc::clone(&captured_prompts);

        let mock_sidecar = tokio::spawn(async move {
            let mut lines = BufReader::new(server_read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let req: Value = serde_json::from_str(&line).expect("valid jsonrpc");
                let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                let id = req.get("id").cloned();
                match method {
                    "initialize" => {
                        send_reply(
                            &mut server_write,
                            &id,
                            json!({
                                "protocolVersion": "1.0",
                                "engineId": "claude-native",
                                "models": []
                            }),
                        )
                        .await;
                    }
                    "prompt/send" => {
                        let params = req.get("params").cloned().unwrap_or(Value::Null);
                        let pid = params["promptId"].as_str().unwrap_or("").to_string();
                        captured_for_peer.lock().unwrap().push(params);
                        send_reply(
                            &mut server_write,
                            &id,
                            json!({
                                "accepted": true,
                                "promptId": pid,
                                "sessionId": "claude-sess-respawn-spec"
                            }),
                        )
                        .await;
                        send_event(
                            &mut server_write,
                            json!({
                                "kind": "turn_completed",
                                "promptId": pid,
                                "sessionId": "claude-sess-respawn-spec",
                                "stopReason": "end_turn"
                            }),
                        )
                        .await;
                    }
                    _ => {}
                }
            }
        });

        let mut spec = test_spec(None);
        spec.additional_directories = vec![PathBuf::from("/stale/initial")];
        let (driver, handle) =
            ClaudeNativeDriver::connect_duplex(spec, client_read, client_write, None)
                .await
                .unwrap();

        driver.update_additional_directories(
            &handle,
            &[
                PathBuf::from("/linked/a"),
                PathBuf::from(""),
                PathBuf::from("/linked/a"),
                PathBuf::from("/linked/b"),
            ],
        );
        {
            let map = driver.handles.read().unwrap();
            let entry = map.get(&handle.connection_id).expect("handle entry");
            assert_eq!(
                entry.spec.additional_directories,
                vec![PathBuf::from("/linked/a"), PathBuf::from("/linked/b")]
            );
        }

        let mut s1 = driver
            .send_prompt(
                &handle,
                EnginePromptRequest {
                    prompt_id: Uuid::new_v4(),
                    blocks: vec![ContentBlock::Text { text: "t1".into() }],
                    additional_directories: vec![
                        PathBuf::from("/linked/c"),
                        PathBuf::from("/linked/c"),
                    ],
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        while let Some(ev) = s1.next().await {
            if matches!(ev, EngineEvent::TurnCompleted { .. }) {
                break;
            }
        }
        {
            let map = driver.handles.read().unwrap();
            let entry = map.get(&handle.connection_id).expect("handle entry");
            assert_eq!(
                entry.spec.additional_directories,
                vec![PathBuf::from("/linked/c")]
            );
        }

        let mut s2 = driver
            .send_prompt(
                &handle,
                EnginePromptRequest {
                    prompt_id: Uuid::new_v4(),
                    blocks: vec![ContentBlock::Text { text: "t2".into() }],
                    additional_directories: Vec::new(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        while let Some(ev) = s2.next().await {
            if matches!(ev, EngineEvent::TurnCompleted { .. }) {
                break;
            }
        }
        {
            let map = driver.handles.read().unwrap();
            let entry = map.get(&handle.connection_id).expect("handle entry");
            assert!(entry.spec.additional_directories.is_empty());
        }

        let _ = driver.shutdown(handle).await;
        mock_sidecar.abort();

        let prompts = captured_prompts.lock().unwrap();
        assert_eq!(prompts.len(), 2);
        assert_eq!(prompts[0]["additionalDirectories"], json!(["/linked/c"]));
        assert_eq!(prompts[1]["additionalDirectories"], json!([]));
    }
}
