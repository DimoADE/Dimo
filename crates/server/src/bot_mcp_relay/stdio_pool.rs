use super::*;

pub(super) fn resolve_stdio_program(
    command: &str,
    cwd: Option<&str>,
    env: &BTreeMap<String, String>,
) -> String {
    let command_path = FsPath::new(command);
    // Keep existing direct-path behavior intact when `command` already includes a path separator.
    if command_path.components().count() > 1 || command.contains('/') || command.contains('\\') {
        return command.to_string();
    }

    let injected_path = env
        .iter()
        .find(|(key, _)| {
            #[cfg(windows)]
            {
                key.eq_ignore_ascii_case("PATH")
            }
            #[cfg(not(windows))]
            {
                key.as_str() == "PATH"
            }
        })
        .map(|(_, value)| OsString::from(value));
    let effective_path = injected_path.or_else(|| std::env::var_os("PATH"));
    let search_cwd = cwd
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));

    which::which_in(command, effective_path, &search_cwd)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| command.to_string())
}

pub(super) fn terminate_stdio_pid(pid: u32) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    {
        utils::parent_watch::terminate_owned_pid(pid);
    }
}

pub(super) fn terminate_stdio_child_process(pid: Option<u32>, child: &mut Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    let effective_pid = child.id().or(pid);
    #[cfg(windows)]
    {
        if let Some(pid) = effective_pid {
            terminate_stdio_pid(pid);
        }
        let _ = child.start_kill();
    }
    #[cfg(not(windows))]
    {
        let _ = child.start_kill();
        if let Some(pid) = effective_pid {
            terminate_stdio_pid(pid);
        }
    }
}

pub(super) fn terminate_pooled_stdio_session(entry: &PooledStdioSession) {
    if let Ok(mut guard) = entry.session.try_lock() {
        guard.terminate();
    } else if let Some(pid) = entry.pid {
        terminate_stdio_pid(pid);
    }
}

pub(super) fn compute_stdio_fingerprint(
    command: &str,
    args: &[String],
    cwd: Option<&str>,
    env: &BTreeMap<String, String>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(command.as_bytes());
    hasher.update(b"\0");
    for arg in args {
        hasher.update(arg.as_bytes());
        hasher.update(b"\0");
    }
    hasher.update(b"\x1f");
    if let Some(dir) = cwd {
        hasher.update(dir.as_bytes());
    }
    hasher.update(b"\x1f");
    for (k, v) in env {
        hasher.update(k.as_bytes());
        hasher.update(b"=");
        hasher.update(v.as_bytes());
        hasher.update(b"\0");
    }
    format!("{:x}", hasher.finalize())
}

pub(super) async fn read_bounded_line(
    reader: &mut BufReader<ChildStdout>,
    max_bytes: usize,
) -> Result<Option<String>, ForwardError> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await.map_err(|err| {
            ForwardError::Transport(format!("failed to read stdio MCP stdout: {err}"))
        })?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            let take_len = newline_pos + 1;
            if buf.len().saturating_add(take_len) > max_bytes {
                return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
            }
            buf.extend_from_slice(&available[..take_len]);
            reader.consume(take_len);
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        let avail_len = available.len();
        if buf.len().saturating_add(avail_len) > max_bytes {
            return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
        }
        buf.extend_from_slice(available);
        reader.consume(avail_len);
    }
}

/// Reads one JSON-RPC message from a stdio MCP child process, supporting both standard
/// newline-delimited JSON and `Content-Length` framed payloads while skipping non-JSON noise.
pub(super) async fn read_stdio_jsonrpc_message(
    reader: &mut BufReader<ChildStdout>,
    max_bytes: usize,
) -> Result<Option<String>, ForwardError> {
    while let Some(line) = read_bounded_line(reader, max_bytes).await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed
            .get(..15)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("content-length:"))
        {
            let len_str = trimmed[15..].trim();
            let content_len = len_str.parse::<usize>().map_err(|err| {
                ForwardError::Transport(format!("invalid Content-Length header `{len_str}`: {err}"))
            })?;
            if content_len > max_bytes {
                return Err(ForwardError::ResponseTooLarge { limit: max_bytes });
            }
            // Drain remaining header lines until the blank separator line.
            while let Some(hdr_line) = read_bounded_line(reader, max_bytes).await? {
                if hdr_line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0u8; content_len];
            reader.read_exact(&mut body).await.map_err(|err| {
                ForwardError::Transport(format!(
                    "failed to read Content-Length framed stdio MCP payload: {err}"
                ))
            })?;
            return Ok(Some(String::from_utf8_lossy(&body).into_owned()));
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            return Ok(Some(trimmed.to_string()));
        }
    }
    Ok(None)
}

pub(super) fn jsonrpc_id_matches(msg: &Value, expected_id: u64) -> bool {
    let Some(id) = msg.get("id") else {
        return false;
    };
    if id.as_u64() == Some(expected_id) || id.as_i64() == Some(expected_id as i64) {
        return true;
    }
    id.as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|parsed| parsed == expected_id)
}

impl Drop for StdioMcpSession {
    fn drop(&mut self) {
        self.terminate();
    }
}

impl StdioMcpSession {
    pub(super) fn is_alive(&mut self) -> bool {
        !self.terminated && matches!(self.child.try_wait(), Ok(None))
    }

    pub(super) fn terminate(&mut self) {
        if self.terminated {
            return;
        }
        self.terminated = true;
        if let Some(job) = self.process_job.take() {
            let _ = job.terminate();
        }
        terminate_stdio_child_process(self.pid, &mut self.child);
    }

    pub(super) fn redacted_stderr_suffix(&self, secret_refs: &[&str]) -> String {
        let tail = self
            .stderr_tail
            .lock()
            .map(|guard| guard.trim().to_string())
            .unwrap_or_default();
        if tail.is_empty() {
            String::new()
        } else {
            let redacted = SecretScanner::redact_text(&tail, secret_refs);
            format!(" (stderr: {redacted})")
        }
    }

    pub(super) async fn write_message(
        &mut self,
        payload: &Value,
        secret_refs: &[&str],
    ) -> Result<(), ForwardError> {
        let serialized = serde_json::to_string(payload).map_err(|err| {
            ForwardError::Transport(format!("failed to serialize stdio MCP request: {err}"))
        })?;
        self.stdin
            .write_all(serialized.as_bytes())
            .await
            .map_err(|err| {
                let redacted_err = SecretScanner::redact_text(&err.to_string(), secret_refs);
                ForwardError::Transport(format!(
                    "failed to write to stdio MCP stdin: {redacted_err}{}",
                    self.redacted_stderr_suffix(secret_refs)
                ))
            })?;
        self.stdin
            .write_all(b"\n")
            .await
            .map_err(|err| {
                let redacted_err = SecretScanner::redact_text(&err.to_string(), secret_refs);
                ForwardError::Transport(format!(
                    "failed to write newline to stdio MCP stdin: {redacted_err}{}",
                    self.redacted_stderr_suffix(secret_refs)
                ))
            })?;
        self.stdin.flush().await.map_err(|err| {
            let redacted_err = SecretScanner::redact_text(&err.to_string(), secret_refs);
            ForwardError::Transport(format!(
                "failed to flush stdio MCP stdin: {redacted_err}{}",
                self.redacted_stderr_suffix(secret_refs)
            ))
        })
    }

    pub(super) async fn read_response_for_id(
        &mut self,
        expected_id: u64,
        secret_refs: &[&str],
        max_response_bytes: usize,
    ) -> Result<String, ForwardError> {
        loop {
            let raw = match read_stdio_jsonrpc_message(&mut self.stdout, max_response_bytes).await {
                Ok(Some(msg)) => msg,
                Ok(None) => {
                    return Err(ForwardError::Transport(format!(
                        "stdio MCP server closed stdout before responding{}",
                        self.redacted_stderr_suffix(secret_refs)
                    )));
                }
                Err(ForwardError::ResponseTooLarge { limit }) => {
                    return Err(ForwardError::ResponseTooLarge { limit });
                }
                Err(ForwardError::Transport(msg)) => {
                    let redacted = SecretScanner::redact_text(&msg, secret_refs);
                    return Err(ForwardError::Transport(format!(
                        "{redacted}{}",
                        self.redacted_stderr_suffix(secret_refs)
                    )));
                }
                Err(other) => return Err(other),
            };
            let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            if jsonrpc_id_matches(&parsed, expected_id) {
                return Ok(raw);
            }
        }
    }

    pub(super) async fn spawn(
        command: &str,
        args: &[String],
        cwd: Option<&str>,
        env: &BTreeMap<String, String>,
        secret_refs: &[&str],
        max_response_bytes: usize,
        timeout: Duration,
    ) -> Result<Self, ForwardError> {
        let resolved_program = resolve_stdio_program(command, cwd, env);

        let mut cmd = Command::new(&resolved_program);
        cmd.args(args);
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        cmd.envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let (mut child, process_job) = utils::process::spawn_tokio_in_managed_job(&mut cmd)
            .map_err(|err| {
                let redacted = SecretScanner::redact_text(&err.to_string(), secret_refs);
                ForwardError::Transport(format!("failed to spawn stdio MCP command: {redacted}"))
            })?;

        let pid = child.id();

        let Some(stdin) = child.stdin.take() else {
            let _ = process_job.terminate();
            terminate_stdio_child_process(pid, &mut child);
            return Err(ForwardError::Transport(
                "stdio MCP child stdin pipe unavailable".to_string(),
            ));
        };
        let Some(stdout) = child.stdout.take() else {
            let _ = process_job.terminate();
            terminate_stdio_child_process(pid, &mut child);
            return Err(ForwardError::Transport(
                "stdio MCP child stdout pipe unavailable".to_string(),
            ));
        };
        let stderr_tail = Arc::new(StdMutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail_ref = stderr_tail.clone();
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

        let mut session = Self {
            pid,
            terminated: false,
            child,
            process_job: Some(process_job),
            stdin,
            stdout: BufReader::new(stdout),
            stderr_tail,
            next_request_id: 2,
        };

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {
                    "name": "dimo-bot-mcp-relay",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            },
        });
        let init_notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
        });

        let handshake = async {
            session.write_message(&init_req, secret_refs).await?;
            let raw_init = session
                .read_response_for_id(1, secret_refs, max_response_bytes)
                .await?;
            let redacted_init = SecretScanner::redact_text(&raw_init, secret_refs);
            if let UpstreamOutcome::RpcError { code, message } =
                parse_redacted_jsonrpc_outcome(&redacted_init, secret_refs)
            {
                return Err(ForwardError::Transport(format!(
                    "stdio MCP initialize failed ({code}): {message}"
                )));
            }
            session.write_message(&init_notif, secret_refs).await?;
            Ok(())
        };

        tokio::time::timeout(timeout, handshake)
            .await
            .map_err(|_| {
                ForwardError::Transport(format!(
                    "stdio MCP initialize handshake timed out after {}s{}",
                    timeout.as_secs(),
                    session.redacted_stderr_suffix(secret_refs)
                ))
            })??;

        Ok(session)
    }

    pub(super) async fn call(
        &mut self,
        rpc_payload: &Value,
        secret_refs: &[&str],
        max_response_bytes: usize,
        timeout: Duration,
    ) -> Result<UpstreamOutcome, ForwardError> {
        let req_id = self.next_request_id;
        self.next_request_id = self.next_request_id.saturating_add(1);

        let mut outbound = rpc_payload.clone();
        if let Some(obj) = outbound.as_object_mut() {
            obj.insert("jsonrpc".to_string(), json!("2.0"));
            obj.insert("id".to_string(), json!(req_id));
        }

        let exchange = async {
            self.write_message(&outbound, secret_refs).await?;
            self.read_response_for_id(req_id, secret_refs, max_response_bytes)
                .await
        };

        let raw_response = tokio::time::timeout(timeout, exchange)
            .await
            .map_err(|_| {
                ForwardError::Transport(format!(
                    "stdio MCP request timed out after {}s{}",
                    timeout.as_secs(),
                    self.redacted_stderr_suffix(secret_refs)
                ))
            })??;

        let redacted = SecretScanner::redact_text(&raw_response, secret_refs);
        Ok(parse_redacted_jsonrpc_outcome(&redacted, secret_refs))
    }
}

pub(super) fn evict_stdio_session_if_fingerprint(
    state: &BotMcpRelayState,
    pool_key: &str,
    fingerprint: Option<&str>,
) {
    let evicted = state.stdio_pool.take_matching(|key, entry| {
        if key != pool_key {
            return false;
        }
        match fingerprint {
            Some(expected) => entry.fingerprint == expected,
            None => true,
        }
    });
    for entry in evicted {
        terminate_pooled_stdio_session(&entry);
    }
}

pub(super) fn lookup_pooled_stdio_session(
    state: &BotMcpRelayState,
    pool_key: &str,
    bot_id: &str,
    fingerprint: &str,
) -> Option<Arc<AsyncMutex<StdioMcpSession>>> {
    let now = Instant::now();
    let mut sessions = state
        .stdio_pool
        .sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let entry = sessions.get_mut(pool_key)?;
    if entry.fingerprint != fingerprint {
        return None;
    }
    if now.saturating_duration_since(entry.last_used) >= state.stdio_idle_ttl {
        return None;
    }
    entry.last_used = now;
    entry.associated_bot_ids.insert(bot_id.to_string());
    Some(entry.session.clone())
}

pub(super) fn touch_pooled_stdio_session(state: &BotMcpRelayState, pool_key: &str, fingerprint: &str) {
    let mut sessions = state
        .stdio_pool
        .sessions
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(entry) = sessions.get_mut(pool_key)
        && entry.fingerprint == fingerprint
    {
        entry.last_used = Instant::now();
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn get_or_spawn_stdio_session(
    state: &BotMcpRelayState,
    pool_key: &str,
    bot_id: &str,
    binding: &BotConnectorBindingRecord,
    spec: &StdioServerSpec,
    effective_args: &[String],
    effective_env: &BTreeMap<String, String>,
    fingerprint: &str,
    secret_refs: &[&str],
) -> Result<Arc<AsyncMutex<StdioMcpSession>>, ForwardError> {
    // 1. Always sweep expired idle sessions on every pool lookup.
    state.sweep_idle_stdio_sessions().await;

    // 2. Fast-path cache hit.
    if let Some(session_arc) = lookup_pooled_stdio_session(state, pool_key, bot_id, fingerprint) {
        let mut guard = session_arc.lock().await;
        if guard.is_alive() {
            drop(guard);
            return Ok(session_arc);
        }
        guard.terminate();
        drop(guard);
        evict_stdio_session_if_fingerprint(state, pool_key, Some(fingerprint));
    }

    // 3. Cold-start path: serialize concurrent cold starts per pool_key with double-checked locking.
    let spawn_lock = state.stdio_pool.spawn_lock_for(pool_key);
    let _spawn_guard = spawn_lock.lock().await;

    if let Some(session_arc) = lookup_pooled_stdio_session(state, pool_key, bot_id, fingerprint) {
        let mut guard = session_arc.lock().await;
        if guard.is_alive() {
            drop(guard);
            return Ok(session_arc);
        }
        guard.terminate();
        drop(guard);
        evict_stdio_session_if_fingerprint(state, pool_key, Some(fingerprint));
    }

    // Terminate any stale or superseded entry for `pool_key` before spawning its replacement.
    evict_stdio_session_if_fingerprint(state, pool_key, None);

    let fresh_session = StdioMcpSession::spawn(
        &spec.command,
        effective_args,
        spec.cwd.as_deref(),
        effective_env,
        secret_refs,
        state.max_response_bytes,
        state.stdio_timeout,
    )
    .await?;

    let pid = fresh_session.pid;
    let session_arc = Arc::new(AsyncMutex::new(fresh_session));
    let mut associated_bot_ids = HashSet::new();
    associated_bot_ids.insert(bot_id.to_string());
    let replaced = {
        let mut sessions = state
            .stdio_pool
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        sessions.insert(
            pool_key.to_string(),
            PooledStdioSession {
                fingerprint: fingerprint.to_string(),
                bot_id: bot_id.to_string(),
                associated_bot_ids,
                owner_kind: binding.owner_kind,
                owner_id: binding.owner_id.clone(),
                binding_id: binding.binding_id.clone(),
                binding_row_id: binding.id.clone(),
                pid,
                last_used: Instant::now(),
                session: session_arc.clone(),
            },
        )
    };
    if let Some(old_entry) = replaced {
        terminate_pooled_stdio_session(&old_entry);
    }

    Ok(session_arc)
}

pub(super) async fn forward_stdio_jsonrpc(
    state: &BotMcpRelayState,
    bot_id: &str,
    binding: &BotConnectorBindingRecord,
    spec: &StdioServerSpec,
    rpc_payload: &Value,
) -> Result<UpstreamOutcome, ForwardError> {
    let pool_key = format!(
        "{}:{}:{}",
        binding.owner_kind.as_str(),
        binding.owner_id,
        binding.binding_id
    );

    let secrets = match resolve_binding_secrets(state, binding).await {
        Ok(secrets) => secrets,
        Err(err) => {
            // Immediately drop/kill any pooled child process if its account became unavailable/revoked.
            evict_stdio_session_if_fingerprint(state, &pool_key, None);
            return Err(err);
        }
    };
    let secret_refs: Vec<&str> = secrets.known_secrets.iter().map(String::as_str).collect();
    let (effective_args, effective_env) = prepare_stdio_env_and_args(binding, spec, &secrets);
    let fingerprint = compute_stdio_fingerprint(
        &spec.command,
        &effective_args,
        spec.cwd.as_deref(),
        &effective_env,
    );

    // Converge uncredentialed, workspace-independent stateless plugin MCP servers
    // (such as `computer-use.mjs` or `config_json.stateless == true`) onto a single
    // shared fingerprint key while keeping stateful / credentialed per-bot or
    // per-workspace MCP servers strictly isolated.
    let explicit_stateless = binding
        .config_json
        .get("stateless")
        .or_else(|| binding.config_json.get("shared"))
        .and_then(Value::as_bool);
    let candidate_spec = SharedPluginMcpSpec {
        command: spec.command.clone(),
        args: effective_args.clone(),
        cwd: spec.cwd.clone(),
        env: effective_env.clone(),
        stateless: explicit_stateless,
    };
    let pool_key = if binding.account_id.is_none()
        && secrets.known_secrets.is_empty()
        && is_stateless_plugin_mcp_spec(&candidate_spec)
    {
        format!("shared:stateless:{fingerprint}")
    } else {
        pool_key
    };

    let session_arc = get_or_spawn_stdio_session(
        state,
        &pool_key,
        bot_id,
        binding,
        spec,
        &effective_args,
        &effective_env,
        &fingerprint,
        &secret_refs,
    )
    .await?;

    let mut session = session_arc.lock().await;
    match session
        .call(
            rpc_payload,
            &secret_refs,
            state.max_response_bytes,
            state.stdio_timeout,
        )
        .await
    {
        Ok(outcome) => {
            drop(session);
            touch_pooled_stdio_session(state, &pool_key, &fingerprint);
            Ok(outcome)
        }
        Err(err) => {
            session.terminate();
            drop(session);
            evict_stdio_session_if_fingerprint(state, &pool_key, Some(&fingerprint));
            Err(err)
        }
    }
}

pub(super) fn collect_known_secrets_from_raw(raw_secret: &str, out: &mut Vec<String>) {
    push_secret_variants(raw_secret, out);
    if let Ok(parsed) = serde_json::from_str::<Value>(raw_secret) {
        collect_json_strings(&parsed, out);
    }
}

pub(super) fn collect_json_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => push_secret_variants(s, out),
        Value::Array(items) => {
            for item in items {
                collect_json_strings(item, out);
            }
        }
        Value::Object(map) => {
            for val in map.values() {
                collect_json_strings(val, out);
            }
        }
        _ => {}
    }
}

pub(super) fn push_secret_variants(secret: &str, out: &mut Vec<String>) {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return;
    }
    out.push(trimmed.to_string());
    // Also capture JSON-escaped representation so escaped secrets in JSON payloads are redacted.
    if let Ok(escaped) = serde_json::to_string(trimmed)
        && escaped.len() >= 2
    {
        let inner = &escaped[1..escaped.len() - 1];
        if inner != trimmed {
            out.push(inner.to_string());
        }
    }
}

pub(super) fn extract_stdio_spec_from_value(source: &Value) -> Option<StdioServerSpec> {
    let command = source
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();

    let args = source
        .get("args")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();

    let cwd = source
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let static_env = source
        .get("env")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();

    Some(StdioServerSpec {
        command,
        args,
        cwd,
        static_env,
    })
}

pub(super) fn binding_endpoint(binding: &BotConnectorBindingRecord) -> Option<&str> {
    ["endpoint", "endpointUrl", "endpoint_url", "url"]
        .iter()
        .find_map(|key| {
            binding
                .config_json
                .get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

pub(super) fn resolve_binding_transport(binding: &BotConnectorBindingRecord) -> Option<BindingTransport> {
    let transport_kind = binding
        .config_json
        .get("transport")
        .or_else(|| binding.config_json.get("type"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());

    let extract_stdio = || {
        extract_stdio_spec_from_value(&binding.config_json).or_else(|| {
            binding
                .config_json
                .get("stdio")
                .and_then(extract_stdio_spec_from_value)
        })
    };

    match transport_kind.as_deref() {
        Some("builtin_provider" | "native_provider" | "builtin") => binding
            .config_json
            .get("provider")
            .and_then(Value::as_str)
            .and_then(BuiltinConnectorProvider::parse)
            .or_else(|| BuiltinConnectorProvider::parse(&binding.binding_id))
            .map(BindingTransport::BuiltinProvider),
        Some("stdio") => extract_stdio().map(BindingTransport::Stdio),
        Some("http" | "https" | "sse" | "streamable-http" | "streamable_http") => {
            binding_endpoint(binding).map(|endpoint| BindingTransport::Http {
                endpoint: endpoint.to_string(),
            })
        }
        _ => {
            if let Some(endpoint) = binding_endpoint(binding) {
                Some(BindingTransport::Http {
                    endpoint: endpoint.to_string(),
                })
            } else {
                extract_stdio().map(BindingTransport::Stdio)
            }
        }
    }
}

pub(super) fn strip_binding_prefix<'a>(binding_id: &str, name: &'a str) -> &'a str {
    name.strip_prefix(binding_id)
        .and_then(|rest| rest.strip_prefix(TOOL_NAMESPACE_SEPARATOR))
        .unwrap_or(name)
}

pub(super) fn has_mismatched_body_bot_id(payload: &Value, expected_bot_id: &str) -> bool {
    let top_level = payload
        .get("bot_id")
        .or_else(|| payload.get("botId"))
        .and_then(Value::as_str);
    if let Some(claimed) = top_level
        && claimed != expected_bot_id
    {
        return true;
    }

    let param_level = payload
        .get("params")
        .and_then(|params| params.get("bot_id").or_else(|| params.get("botId")))
        .and_then(Value::as_str);
    if let Some(claimed) = param_level
        && claimed != expected_bot_id
    {
        return true;
    }

    false
}

pub(super) fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())?;
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("Bearer ")
        .or_else(|| trimmed.strip_prefix("bearer "))
        .or_else(|| trimmed.strip_prefix("BEARER "))
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

pub(super) fn jsonrpc_ok(id: Option<Value>, result: Value) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "result": result,
        })),
    )
        .into_response()
}

pub(super) fn jsonrpc_http_err(
    status: StatusCode,
    id: Option<Value>,
    code: i64,
    message: impl Into<String>,
) -> Response {
    (
        status,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {
                "code": code,
                "message": message.into(),
            },
        })),
    )
        .into_response()
}

// ---------------------------------------------------------------------------
