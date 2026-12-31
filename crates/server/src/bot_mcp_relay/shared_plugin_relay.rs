use super::*;

// Shared Stateless Plugin HTTP MCP Relay (`POST /mcp/plugin/{server_key}`)
// ---------------------------------------------------------------------------

/// Names the owning plugin in a relay entry written to native Agent configs.
pub(crate) const PLUGIN_ID_HEADER: &str = "X-Dimo-Plugin-Id";

/// Specification for a stateless plugin stdio MCP server (such as `computer-use.mjs`)
/// that can be converged behind a single shared loopback HTTP MCP relay endpoint
/// instead of spawning one Node.js subprocess per active agent session or bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedPluginMcpSpec {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    /// Explicit override (`Some(true)` = stateless, `Some(false)` = stateful).
    pub stateless: Option<bool>,
}

pub(super) const WORKSPACE_BOUND_MCP_ENV_KEYS: &[&str] = &[
    "WORKSPACE_ROOT",
    "WORKSPACE_DIR",
    "PROJECT_ROOT",
    "DIMO_WORKSPACE_ID",
    "DIMO_SESSION_ID",
    "DIMO_BOT_ID",
];

/// Classifies whether `spec` is safe to converge into the shared stateless plugin
/// HTTP MCP relay.
///
/// Strictly preserves stateful per-workspace / per-session MCP servers untouched:
/// - Any spec with `stateless == Some(false)` returns `false`.
/// - Any spec with a non-empty `cwd` returns `false` (workspace-scoped).
/// - Any spec containing workspace/session-scoped environment keys returns `false`.
/// - Explicitly marked `stateless == Some(true)` or known stateless plugin MCP
///   entrypoints (e.g. `computer-use.mjs`) return `true`.
pub fn is_stateless_plugin_mcp_spec(spec: &SharedPluginMcpSpec) -> bool {
    if spec.stateless == Some(false) {
        return false;
    }
    if spec
        .cwd
        .as_deref()
        .is_some_and(|dir| !dir.trim().is_empty())
    {
        return false;
    }
    if spec.env.keys().any(|k| {
        WORKSPACE_BOUND_MCP_ENV_KEYS
            .iter()
            .any(|bound| k.eq_ignore_ascii_case(bound))
    }) {
        return false;
    }
    if spec.stateless == Some(true) {
        return true;
    }
    spec.args.iter().any(|arg| {
        let normalized = arg.replace('\\', "/").to_ascii_lowercase();
        normalized.ends_with("/computer-use.mjs")
            || normalized == "computer-use.mjs"
            || (normalized.contains("/dist/mcp/") && spec.env.contains_key("DIMO_PLUGIN_MCP_TOKEN"))
    })
}

pub(super) fn constant_time_token_eq(a: &str, b: &str) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    if a_bytes.len() != b_bytes.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a_bytes.iter().zip(b_bytes.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(super) fn generate_per_process_plugin_mcp_token() -> String {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    format!("dimo_pmcp_{}", URL_SAFE_NO_PAD.encode(raw))
}

pub(super) struct SharedMultiplexedStdioBackend {
    pub(super) fingerprint: String,
    pub(super) pid: Option<u32>,
    pub(super) transport: Arc<utils::jsonrpc_stdio::JsonRpcStdioTransport>,
    pub(super) init_result: Value,
    pub(super) child: Arc<AsyncMutex<Option<Child>>>,
    pub(super) process_job: Arc<StdMutex<Option<utils::process::ProcessTreeJob>>>,
    pub(super) stderr_tail: Arc<StdMutex<String>>,
    pub(super) last_used: StdMutex<Instant>,
}

impl Drop for SharedMultiplexedStdioBackend {
    fn drop(&mut self) {
        self.terminate_sync();
    }
}

impl SharedMultiplexedStdioBackend {
    pub(super) fn is_alive(&self) -> bool {
        self.transport.is_alive()
    }

    pub(super) fn touch(&self) {
        if let Ok(mut guard) = self.last_used.lock() {
            *guard = Instant::now();
        }
    }

    pub(super) fn terminate_sync(&self) {
        self.transport
            .close("shared stateless plugin MCP backend terminated");
        if let Ok(mut guard) = self.process_job.lock()
            && let Some(job) = guard.take()
        {
            let _ = job.terminate();
        }
        if let Ok(mut child_guard) = self.child.try_lock()
            && let Some(mut child) = child_guard.take()
        {
            terminate_stdio_child_process(self.pid, &mut child);
        }
    }

    pub(super) fn stderr_suffix(&self) -> String {
        let tail = self
            .stderr_tail
            .lock()
            .map(|guard| guard.trim().to_string())
            .unwrap_or_default();
        if tail.is_empty() {
            String::new()
        } else {
            let redacted = SecretScanner::redact_text(&tail, &[]);
            format!(" (stderr: {redacted})")
        }
    }

    pub(super) async fn spawn(
        spec: &SharedPluginMcpSpec,
        fingerprint: String,
        timeout: Duration,
    ) -> Result<Arc<Self>, ForwardError> {
        let resolved_program = resolve_stdio_program(&spec.command, None, &spec.env);
        let mut cmd = Command::new(&resolved_program);
        cmd.args(&spec.args)
            .envs(&spec.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        utils::process::scrub_host_secret_env_tokio(&mut cmd);

        let (mut child, process_job) = utils::process::spawn_tokio_in_managed_job(&mut cmd)
            .map_err(|err| {
                ForwardError::Transport(format!(
                    "failed to spawn shared stateless plugin MCP command: {err}"
                ))
            })?;
        let pid = child.id();

        let Some(stdin) = child.stdin.take() else {
            let _ = process_job.terminate();
            terminate_stdio_child_process(pid, &mut child);
            return Err(ForwardError::Transport(
                "shared stateless plugin MCP stdin pipe unavailable".to_string(),
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = process_job.terminate();
            terminate_stdio_child_process(pid, &mut child);
            return Err(ForwardError::Transport(
                "shared stateless plugin MCP stdout pipe unavailable".to_string(),
            ));
        };

        let stderr_tail = Arc::new(StdMutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail_ref = Arc::clone(&stderr_tail);
            tokio::spawn(async move {
                let mut buf = [0u8; 1024];
                while let Ok(n) = stderr.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    if let Ok(mut guard) = tail_ref.lock() {
                        guard.push_str(&chunk);
                        if guard.len() > STDIO_STDERR_TAIL_BYTES {
                            let mut trim_at = guard.len() - STDIO_STDERR_TAIL_BYTES;
                            while !guard.is_char_boundary(trim_at) && trim_at < guard.len() {
                                trim_at += 1;
                            }
                            guard.drain(..trim_at);
                        }
                    }
                }
            });
        }

        let (transport, mut incoming_rx) = utils::jsonrpc_stdio::JsonRpcStdioTransport::spawn(
            stdout,
            stdin,
            utils::jsonrpc_stdio::JsonRpcStdioConfig::default()
                .with_label(format!("shared-plugin-mcp:{}", spec.command)),
        );
        let child_arc = Arc::new(AsyncMutex::new(Some(child)));
        let job_arc = Arc::new(StdMutex::new(Some(process_job)));

        // Drain incoming notifications/events and clean up child/job on transport close.
        let child_for_drain = Arc::clone(&child_arc);
        let job_for_drain = Arc::clone(&job_arc);
        tokio::spawn(async move {
            while let Some(ev) = incoming_rx.recv().await {
                if matches!(ev, utils::jsonrpc_stdio::JsonRpcIncoming::Closed { .. }) {
                    break;
                }
            }
            if let Ok(mut guard) = job_for_drain.lock()
                && let Some(job) = guard.take()
            {
                let _ = job.terminate();
            }
            if let Some(mut c) = child_for_drain.lock().await.take() {
                let _ = c.kill().await;
            }
        });

        let init_result = transport
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "dimo-shared-plugin-mcp-relay",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                }),
                timeout,
            )
            .await
            .map_err(|err| {
                transport.close(err.to_string());
                ForwardError::Transport(format!(
                    "shared stateless plugin MCP initialize failed: {err}"
                ))
            })?;

        transport
            .notify("notifications/initialized", Value::Null, timeout)
            .await
            .map_err(|err| {
                transport.close(err.to_string());
                ForwardError::Transport(format!(
                    "shared stateless plugin MCP notifications/initialized failed: {err}"
                ))
            })?;

        Ok(Arc::new(Self {
            fingerprint,
            pid,
            transport,
            init_result,
            child: child_arc,
            process_job: job_arc,
            stderr_tail,
            last_used: StdMutex::new(Instant::now()),
        }))
    }
}

pub(super) struct SharedPluginMcpRelayInner {
    pub(super) bearer_token: String,
    pub(super) specs: StdMutex<HashMap<String, (SharedPluginMcpSpec, String)>>,
    pub(super) backends: StdMutex<HashMap<String, Arc<SharedMultiplexedStdioBackend>>>,
    pub(super) spawn_locks: StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    pub(super) spawn_count: std::sync::atomic::AtomicUsize,
    pub(super) request_timeout: Duration,
}

impl Drop for SharedPluginMcpRelayInner {
    fn drop(&mut self) {
        let backends: Vec<Arc<SharedMultiplexedStdioBackend>> = match self.backends.get_mut() {
            Ok(map) => map.drain().map(|(_, b)| b).collect(),
            Err(poisoned) => poisoned.into_inner().drain().map(|(_, b)| b).collect(),
        };
        for backend in backends {
            backend.terminate_sync();
        }
    }
}

/// Shared loopback HTTP MCP relay for stateless plugin MCP servers
/// (e.g. `computer-use.mjs`).
///
/// Authenticated with a per-process bearer token, multiplexing concurrent
/// agent sessions onto 1 shared backend subprocess per unique stateless server
/// fingerprint via `JsonRpcStdioTransport`.
#[derive(Clone)]
pub struct SharedPluginMcpRelayState {
    pub(super) inner: Arc<SharedPluginMcpRelayInner>,
}

impl Default for SharedPluginMcpRelayState {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedPluginMcpRelayState {
    pub fn new() -> Self {
        Self::with_timeout(UPSTREAM_TIMEOUT)
    }

    pub fn with_timeout(request_timeout: Duration) -> Self {
        Self {
            inner: Arc::new(SharedPluginMcpRelayInner {
                bearer_token: generate_per_process_plugin_mcp_token(),
                specs: StdMutex::new(HashMap::new()),
                backends: StdMutex::new(HashMap::new()),
                spawn_locks: StdMutex::new(HashMap::new()),
                spawn_count: std::sync::atomic::AtomicUsize::new(0),
                request_timeout,
            }),
        }
    }

    /// Returns the per-process bearer token required on `Authorization: Bearer <token>`.
    pub fn bearer_token(&self) -> &str {
        &self.inner.bearer_token
    }

    /// Registers a stateless plugin MCP server under `server_key`.
    /// Rejects stateful per-workspace MCP specs (`is_stateless_plugin_mcp_spec == false`)
    /// so workspace-bound MCP servers remain strictly isolated.
    pub fn register_stateless_server(
        &self,
        server_key: impl Into<String>,
        spec: SharedPluginMcpSpec,
    ) -> Result<String, &'static str> {
        if !is_stateless_plugin_mcp_spec(&spec) {
            return Err(
                "stateful or workspace-bound MCP server cannot be registered in shared stateless relay",
            );
        }
        let server_key = server_key.into();
        let fingerprint = compute_stdio_fingerprint(&spec.command, &spec.args, None, &spec.env);
        let replaced_fingerprint = {
            let mut specs = self
                .inner
                .specs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let old = specs
                .insert(server_key, (spec, fingerprint.clone()))
                .map(|(_, old_fp)| old_fp);
            old.filter(|old_fp| {
                old_fp != &fingerprint && !specs.values().any(|(_, fp)| fp == old_fp)
            })
        };
        if let Some(old_fp) = replaced_fingerprint {
            self.evict_backend_by_fingerprint(&old_fp);
        }
        Ok(fingerprint)
    }

    /// Unregisters `server_key` and terminates its shared backend process if no
    /// other registered server key references the same backend fingerprint.
    pub fn unregister_stateless_server(&self, server_key: &str) -> bool {
        let (removed, orphaned_fingerprint) = {
            let mut specs = self
                .inner
                .specs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some((_, fp)) = specs.remove(server_key) else {
                return false;
            };
            let still_referenced = specs.values().any(|(_, other_fp)| other_fp == &fp);
            (true, (!still_referenced).then_some(fp))
        };
        if let Some(fp) = orphaned_fingerprint {
            self.evict_backend_by_fingerprint(&fp);
        }
        removed
    }

    /// Keys of the servers registered for `plugin_id`.
    pub fn server_keys_of_plugin(&self, plugin_id: &str) -> Vec<String> {
        self.inner
            .specs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|(_, (spec, _))| {
                spec.env
                    .get(plugins::HOST_CALL_PLUGIN_ID_ENV)
                    .is_some_and(|owner| owner == plugin_id)
            })
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Returns `true` if `server_key` is currently registered in this relay.
    pub fn is_registered(&self, server_key: &str) -> bool {
        self.inner
            .specs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(server_key)
    }

    pub(super) fn evict_backend_by_fingerprint(&self, fingerprint: &str) {
        let removed = {
            let mut backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.remove(fingerprint)
        };
        if let Some(old) = removed {
            old.terminate_sync();
        }
        let mut locks = self
            .inner
            .spawn_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks.remove(fingerprint);
    }

    /// Builds a standard Streamable HTTP MCP client config pointing at this relay's
    /// loopback endpoint with per-process bearer token authentication.
    ///
    /// The entry names its plugin, so a later Host process can tell it from a
    /// server the user configured.
    pub fn http_mcp_client_config(&self, base_url: &str, server_key: &str) -> Value {
        let base = base_url.trim_end_matches('/');
        let mut config = json!({
            "type": "http",
            "url": format!("{base}/mcp/plugin/{server_key}"),
            "headers": {
                "Authorization": format!("Bearer {}", self.inner.bearer_token),
            }
        });
        let specs = self
            .inner
            .specs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(plugin_id) = specs
            .get(server_key)
            .and_then(|(spec, _)| spec.env.get(plugins::HOST_CALL_PLUGIN_ID_ENV))
        {
            config["headers"][PLUGIN_ID_HEADER] = json!(plugin_id);
        }
        config
    }

    /// Total number of backend subprocess spawns performed by this relay (for diagnostics/tests).
    pub fn spawn_count(&self) -> usize {
        self.inner
            .spawn_count
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Terminates and evicts all active shared plugin MCP backends.
    pub fn evict_all(&self) -> usize {
        let drained: Vec<Arc<SharedMultiplexedStdioBackend>> = {
            let mut backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.drain().map(|(_, b)| b).collect()
        };
        let count = drained.len();
        for backend in drained {
            backend.terminate_sync();
        }
        count
    }

    pub(super) fn spawn_lock_for(&self, fingerprint: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self
            .inner
            .spawn_locks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        locks
            .entry(fingerprint.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    pub(super) async fn get_or_spawn_backend(
        &self,
        server_key: &str,
    ) -> Result<Arc<SharedMultiplexedStdioBackend>, (StatusCode, i64, String)> {
        let (spec, fingerprint) = {
            let specs = self
                .inner
                .specs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            specs.get(server_key).cloned().ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    -32004,
                    format!("shared stateless plugin MCP server `{server_key}` is not registered"),
                )
            })?
        };

        // Fast-path hit without acquiring spawn lock.
        if let Some(existing) = {
            let backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.get(&fingerprint).cloned()
        } && existing.is_alive()
        {
            existing.touch();
            return Ok(existing);
        }

        // Cold-start path: serialize concurrent cold starts per fingerprint.
        let lock = self.spawn_lock_for(&fingerprint);
        let _guard = lock.lock().await;

        if let Some(existing) = {
            let backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.get(&fingerprint).cloned()
        } && existing.is_alive()
        {
            existing.touch();
            return Ok(existing);
        }

        let spawned = SharedMultiplexedStdioBackend::spawn(
            &spec,
            fingerprint.clone(),
            self.inner.request_timeout,
        )
        .await
        .map_err(|err| {
            let detail = match err {
                ForwardError::AccountUnavailable(msg)
                | ForwardError::SsrfBlocked(msg)
                | ForwardError::Transport(msg) => msg,
                ForwardError::RedirectBlocked { status } => {
                    format!("upstream redirect ({status}) blocked")
                }
                ForwardError::ResponseTooLarge { limit } => {
                    format!("upstream response exceeded {limit} bytes")
                }
                ForwardError::UpstreamHttp { status, body } => {
                    format!("upstream returned HTTP {status}: {body}")
                }
            };
            (StatusCode::BAD_GATEWAY, -32004, detail)
        })?;

        self.inner
            .spawn_count
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);

        let replaced = {
            let mut backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            backends.insert(fingerprint, Arc::clone(&spawned))
        };
        if let Some(old) = replaced {
            old.terminate_sync();
        }
        Ok(spawned)
    }

    pub(super) fn evict_backend_if_same(&self, backend: &Arc<SharedMultiplexedStdioBackend>) {
        let removed = {
            let mut backends = self
                .inner
                .backends
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if backends
                .get(&backend.fingerprint)
                .is_some_and(|current| Arc::ptr_eq(current, backend))
            {
                backends.remove(&backend.fingerprint)
            } else {
                None
            }
        };
        if let Some(old) = removed {
            old.terminate_sync();
        }
    }
}

/// Builds the Axum [`Router`] serving `POST /mcp/plugin/{server_key}` for
/// shared stateless plugin MCP servers.
pub fn shared_plugin_mcp_relay_router(state: SharedPluginMcpRelayState) -> Router {
    Router::new()
        .route(
            "/mcp/plugin/{server_key}",
            post(handle_shared_plugin_mcp_jsonrpc),
        )
        .with_state(state)
}

/// Binds an ephemeral loopback listener on `127.0.0.1:0` serving
/// [`shared_plugin_mcp_relay_router`] and returns its base URL.
pub async fn start_shared_plugin_mcp_relay(
    state: SharedPluginMcpRelayState,
) -> Result<String, std::io::Error> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let base_url = format!("http://{addr}");
    let app = shared_plugin_mcp_relay_router(state);
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            tracing::warn!("shared stateless plugin MCP relay stopped: {error}");
        }
    });
    Ok(base_url)
}

/// Process-wide [`SharedPluginMcpRelayState`] singleton used by plugin MCP
/// projection to converge stateless plugin MCP servers behind a single loopback
/// HTTP endpoint instead of per-session Node stdio spawns.
pub fn global_shared_plugin_mcp_relay() -> &'static SharedPluginMcpRelayState {
    static RELAY: std::sync::OnceLock<SharedPluginMcpRelayState> = std::sync::OnceLock::new();
    RELAY.get_or_init(SharedPluginMcpRelayState::new)
}

/// Lazily binds and starts the process-wide shared stateless plugin HTTP MCP
/// relay once on `127.0.0.1:0`, returning its base URL.
pub async fn ensure_global_shared_plugin_mcp_relay_url() -> Result<String, std::io::Error> {
    static BASE_URL: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();
    BASE_URL
        .get_or_try_init(|| async {
            start_shared_plugin_mcp_relay(global_shared_plugin_mcp_relay().clone()).await
        })
        .await
        .cloned()
}

pub(super) async fn handle_shared_plugin_mcp_jsonrpc(
    State(state): State<SharedPluginMcpRelayState>,
    Path(server_key): Path<String>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    let id = payload.get("id").cloned();

    let Some(bearer) = extract_bearer(&headers) else {
        return jsonrpc_http_err(
            StatusCode::UNAUTHORIZED,
            id,
            -32001,
            "missing or malformed bearer token",
        );
    };
    if !constant_time_token_eq(bearer, state.bearer_token()) {
        return jsonrpc_http_err(
            StatusCode::UNAUTHORIZED,
            id,
            -32001,
            "invalid shared plugin MCP bearer token",
        );
    }

    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    if method == "notifications/initialized" {
        return StatusCode::ACCEPTED.into_response();
    }
    if method == "ping" {
        return jsonrpc_ok(id, json!({}));
    }

    let backend = match state.get_or_spawn_backend(&server_key).await {
        Ok(backend) => backend,
        Err((status, code, msg)) => return jsonrpc_http_err(status, id, code, msg),
    };

    if method == "initialize" {
        backend.touch();
        return jsonrpc_ok(id, backend.init_result.clone());
    }

    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    match backend
        .transport
        .request(method, params, state.inner.request_timeout)
        .await
    {
        Ok(result) => {
            backend.touch();
            let serialized = serde_json::to_string(&result).unwrap_or_default();
            let redacted = SecretScanner::redact_text(&serialized, &[]);
            let parsed = serde_json::from_str::<Value>(&redacted).unwrap_or(result);
            jsonrpc_ok(id, parsed)
        }
        Err(utils::jsonrpc_stdio::JsonRpcStdioError::Rpc { code, message, .. }) => {
            backend.touch();
            let redacted = SecretScanner::redact_text(&message, &[]);
            jsonrpc_http_err(StatusCode::OK, id, code, redacted)
        }
        Err(err) => {
            let detail = format!(
                "shared stateless plugin MCP `{server_key}` failed: {err}{}",
                backend.stderr_suffix()
            );
            state.evict_backend_if_same(&backend);
            let redacted = SecretScanner::redact_text(&detail, &[]);
            jsonrpc_http_err(StatusCode::BAD_GATEWAY, id, -32004, redacted)
        }
    }
}
