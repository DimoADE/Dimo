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


mod driver;
pub use driver::ClaudeNativeDriver;

#[cfg(test)]
mod tests;
