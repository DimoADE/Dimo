use super::*;

pub(in crate::manager) const ACP_STDOUT_LINE_CAP: usize = 1024 * 1024;
const ACP_STDOUT_LINE_RESERVE: usize = 4096;
pub(crate) const DIMO_CLI_BIN_ENV: &str = "DIMO_CLI_BIN";

fn normalize_path_segment_for_dedup(segment: &str) -> String {
    let trimmed = segment.trim();
    if cfg!(windows) {
        let mut normalized = trimmed.replace('/', "\\").to_ascii_lowercase();
        while normalized.len() > 3 && normalized.ends_with('\\') {
            normalized.pop();
        }
        normalized
    } else if trimmed == "/" {
        "/".to_string()
    } else {
        trimmed.trim_end_matches('/').to_string()
    }
}

/// Applies host-injected `dimo` CLI binary path, `PATH` prefix directory, and
/// scoped environment variables to a child launch environment map.
pub(crate) fn apply_injected_cli_environment(
    env: &mut BTreeMap<String, String>,
    injected: &crate::InjectedCliEnvironment,
) {
    if let Some(dir) = injected.prepend_path_dir.as_ref() {
        let dir_str = dir.to_string_lossy().trim().to_string();
        if !dir_str.is_empty() {
            let separator = if cfg!(windows) { ';' } else { ':' };
            let path_key = env
                .keys()
                .find(|key| key.eq_ignore_ascii_case("PATH"))
                .cloned()
                .unwrap_or_else(|| "PATH".to_string());
            let target_norm = normalize_path_segment_for_dedup(&dir_str);
            let mut entries = vec![dir_str];
            let mut seen = std::collections::HashSet::from([target_norm]);
            if let Some(existing) = env.get(&path_key) {
                for segment in existing.split(separator) {
                    let trimmed = segment.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let norm = normalize_path_segment_for_dedup(trimmed);
                    if seen.insert(norm) {
                        entries.push(trimmed.to_string());
                    }
                }
            }
            let sep_str = separator.to_string();
            env.insert(path_key, entries.join(&sep_str));
        }
    }

    if let Some(cli_bin) = injected.cli_bin.as_ref() {
        let bin_str = cli_bin.to_string_lossy().trim().to_string();
        if !bin_str.is_empty() {
            env.insert(DIMO_CLI_BIN_ENV.to_string(), bin_str);
        }
    }

    for (key, value) in &injected.env {
        if !key.trim().is_empty() {
            env.insert(key.clone(), value.clone());
        }
    }
}

fn inherited_process_path_entry() -> Option<(String, String)> {
    std::env::vars().find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
}

fn release_oversized_line_buf(line_buf: &mut Vec<u8>) {
    if line_buf.capacity() > ACP_STDOUT_LINE_RESERVE {
        *line_buf = Vec::with_capacity(ACP_STDOUT_LINE_RESERVE);
    }
}

fn take_capped_line(line_buf: &mut Vec<u8>) -> Vec<u8> {
    let line = std::mem::take(line_buf);
    line_buf.reserve(ACP_STDOUT_LINE_RESERVE);
    line
}

/// Read one stdout line. A line past `cap` is discarded through its newline
/// and the reusable buffer is shrunk, so one newline-less or multi-megabyte
/// JSON-RPC frame cannot stay resident for the life of the reader task.
pub(in crate::manager) async fn read_capped_acp_stdout_line<R>(
    reader: &mut R,
    line_buf: &mut Vec<u8>,
    cap: usize,
) -> std::io::Result<Option<Vec<u8>>>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;

    line_buf.clear();
    let mut discarded = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if discarded || line_buf.is_empty() {
                line_buf.clear();
                release_oversized_line_buf(line_buf);
                return Ok(None);
            }
            return Ok(Some(take_capped_line(line_buf)));
        }
        if let Some(newline_at) = available.iter().position(|byte| *byte == b'\n') {
            let take = newline_at + 1;
            let fits = !discarded && line_buf.len().saturating_add(take) <= cap;
            if fits {
                line_buf.extend_from_slice(&available[..take]);
            }
            reader.consume(take);
            if fits {
                return Ok(Some(take_capped_line(line_buf)));
            }
            discarded = false;
            line_buf.clear();
            release_oversized_line_buf(line_buf);
            continue;
        }
        let take = available.len();
        let fits = !discarded && line_buf.len().saturating_add(take) <= cap;
        if fits {
            line_buf.extend_from_slice(&available[..take]);
        } else {
            discarded = true;
            line_buf.clear();
            release_oversized_line_buf(line_buf);
        }
        reader.consume(take);
    }
}

impl AgentConnectionRunner {
    pub(in crate::manager) async fn run_acp(
        &self,
        mut cmd_rx: mpsc::Receiver<AgentConnectionCommand>,
        ready_tx: Arc<Mutex<Option<oneshot::Sender<AgentResult<()>>>>>,
    ) -> AgentResult<()> {
        let launch_lock = &self.snapshot.launch_lock;
        if launch_lock.agent_id != self.snapshot.agent_id {
            return Err(AgentError::Runtime(
                "Installation lock belongs to another Agent".to_string(),
            ));
        }
        if !launch_lock.absolute_acp_program.is_absolute() {
            return Err(AgentError::Runtime(
                "Installation lock does not contain an absolute ACP program".to_string(),
            ));
        }
        // The persisted program can go stale (Agent self-update, interrupted
        // install cleanup, moved external install). Fail with an actionable
        // repair message instead of a raw ENOENT from `Command::spawn`.
        let acp_program = crate::prefer_path_launch_program(&launch_lock.absolute_acp_program);
        if self.snapshot.agent_id.as_str() == "antigravity"
            && crate::launch_program_is_legacy_acp_shim(&self.snapshot.agent_id, &acp_program)
        {
            return Err(AgentError::Runtime(
                "Antigravity requires agy >= 1.5.5. Reinstall it in Settings.".into(),
            ));
        }
        if !crate::launch_program_available(&acp_program) {
            return Err(AgentError::Runtime(crate::missing_launch_program_error(
                &acp_program,
            )));
        }
        if !self.snapshot.working_dir.is_dir() {
            return Err(AgentError::Runtime(format!(
                "workspace working directory is missing: {}",
                self.snapshot.working_dir.display()
            )));
        }
        let mut launch_program = acp_program.clone();
        let mut launch_args = launch_lock.args.clone();
        if let Some(profile) =
            crate::BuiltInProfileCatalog::management().profile(&self.snapshot.agent_id)
        {
            let matched_component = [
                crate::ProfileComponent::AcpAdapter,
                crate::ProfileComponent::CombinedRuntime,
            ]
            .into_iter()
            .find(|component| {
                crate::external_candidate_for_program(profile, *component, &acp_program).is_some()
            });
            if let Some(component) = matched_component {
                crate::normalize_acp_launch_args_for_program(
                    profile,
                    component,
                    Some(&acp_program),
                    &mut launch_args,
                );
            }
        }
        if self.snapshot.agent_id.as_str() == "antigravity" {
            crate::antigravity_auth::antigravity_acp_args(&self.snapshot.env, &mut launch_args)
                .map_err(AgentError::Runtime)?;
        }
        let mut zcode_launch_env = HashMap::new();
        if self.snapshot.agent_id.as_str() == "zcode" {
            // The install lock points at the npm shim. Official ZCode and a
            // Node 22 runtime that can load `node:sqlite` are resolved here,
            // then the shim is replaced by that Node and the bridge entry.
            let mut overrides = self.snapshot.env.clone();
            for (key, value) in &launch_lock.env {
                overrides.insert(key.clone(), value.clone());
            }
            match crate::zcode::prepare_launch(
                &acp_program,
                &launch_lock.args,
                &overrides,
                &self.snapshot.working_dir,
            )
            .await
            {
                Ok(prepared) => {
                    launch_program = prepared.program;
                    launch_args = prepared.args;
                    zcode_launch_env = prepared.env;
                }
                Err(error) => return Err(error.into_agent_error()),
            }
        }
        let mut command = new_hidden_tokio_command(&launch_program, &launch_args);
        command
            .kill_on_drop(true)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .current_dir(&self.snapshot.working_dir);

        let mut launch_env = merged_agent_env(&self.snapshot.env);
        for (key, value) in &launch_lock.env {
            launch_env.insert(key.clone(), value.clone());
        }
        crate::sanitize_runtime_executable_env(&self.snapshot.agent_id, &mut launch_env);
        let runtime_env_key = crate::runtime_executable_env_key(&self.snapshot.agent_id);
        let drop_inherited_runtime_path = runtime_env_key.is_some_and(|key| {
            self.snapshot.env.contains_key(key) || launch_lock.env.contains_key(key)
        });
        if drop_inherited_runtime_path
            && let Some(key) = runtime_env_key
            && !launch_env.contains_key(key)
        {
            command.env_remove(key);
        }
        if self.snapshot.agent_id.as_str() == "pi" {
            for key in [PI_CONFIG_DIR_ENV, PI_SESSION_DIR_ENV] {
                match self
                    .snapshot
                    .env
                    .get(key)
                    .map(String::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    Some(value) => {
                        launch_env.insert(key.to_string(), value.to_string());
                    }
                    None => {
                        launch_env.remove(key);
                    }
                }
            }
            let requested = self
                .snapshot
                .env
                .get(PI_COMMAND_ENV)
                .map(String::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty());
            if requested.is_none() {
                launch_env.remove(PI_COMMAND_ENV);
            }
            crate::bind_pi_acp_pi_command(&mut launch_env, requested);
            if let Some(message) = crate::pi_trust::launch_preflight(&launch_env) {
                return Err(AgentError::NotInstalled(message));
            }
            let home = launch_env
                .get("HOME")
                .or_else(|| launch_env.get("USERPROFILE"))
                .map(PathBuf::from)
                .or_else(dirs::home_dir);
            if let Some(home) = home
                && let Some(message) = crate::pi_trust::launch_block(
                    &self.snapshot.working_dir,
                    &launch_env,
                    &home,
                    &crate::pi_trust::default_ack_path(),
                )
            {
                return Err(AgentError::PiProjectTrustRequired(message));
            }
        }
        // Resolved ZCode paths win over an inherited or lock-captured value.
        // `ZCODE_ACP_REMOTE` is forced off; a non-blank runtime choice is kept.
        for (key, value) in &zcode_launch_env {
            launch_env.insert(key.clone(), value.clone());
        }
        if self.snapshot.agent_id.as_str() == "openclaw" {
            let home = launch_env
                .get("HOME")
                .or_else(|| launch_env.get("USERPROFILE"))
                .map(PathBuf::from)
                .or_else(dirs::home_dir);
            super::openclaw_gateway::ensure_local_gateway_ready(
                &acp_program,
                home.as_deref(),
                &launch_env,
                &launch_args,
            )
            .await?;
        }
        // Declared before `child` so this guard drops after `kill_on_drop`.
        let runtime_temp = crate::prepare_agent_runtime_temp_session(&self.snapshot.agent_id)
            .map_err(|error| {
                AgentError::Runtime(format!(
                    "could not create a writable temporary directory for the ACP agent: {error}"
                ))
            })?;
        runtime_temp.bind_env(&mut launch_env);
        self.inject_cli_environment_for_launch(&mut launch_env);
        for (key, value) in &launch_env {
            command.env(key, value);
        }
        // Pi runtime preferences are mutable user settings. They must win over
        // values captured by an older external-adoption lock; clearing a field
        // must also remove an inherited or legacy lock value.
        if self.snapshot.agent_id.as_str() == "pi" {
            for key in [PI_COMMAND_ENV, PI_CONFIG_DIR_ENV, PI_SESSION_DIR_ENV] {
                if launch_env
                    .get(key)
                    .map(String::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .is_none()
                {
                    command.env_remove(key);
                }
            }
        }
        for key in
            crate::built_in_auth_mode_scrubbed_env_keys(&self.snapshot.agent_id, &self.snapshot.env)
        {
            command.env_remove(key);
        }
        for key in crate::codex_shadow_home::scrub_keys_for_agent_launch(
            &self.snapshot.agent_id,
            &self.snapshot.env,
        ) {
            command.env_remove(key);
        }
        if self.snapshot.agent_id.as_str() == "antigravity" {
            crate::antigravity_auth::isolate_antigravity_environment(
                &mut command,
                &self.snapshot.env,
            );
        }
        // This is a Dimo-side policy toggle, not an environment variable Pi
        // or pi-acp should observe.
        command.env_remove(PI_TRUST_WORKSPACE_ENV);
        workspace_utils::process::scrub_host_secret_env_tokio(&mut command);
        // The child inherits the full parent env. A blank `OPENAI_API_KEY=""`
        // (or `OPENAI_BASE_URL=""`) leaked from the shell that launched Dimo
        // can derail OAuth/provider authentication. Drop such empty,
        // non-user-configured creds while leaving non-empty values untouched.
        for key in ["OPENAI_API_KEY", "OPENAI_BASE_URL"] {
            let inherited_blank = std::env::var(key)
                .map(|value| value.trim().is_empty())
                .unwrap_or(false);
            if inherited_blank && !self.snapshot.env.contains_key(key) {
                command.env_remove(key);
            }
        }

        let (mut child, job) = group_spawn_no_window_with_job(&mut command)
            .map_err(|error| AgentError::Runtime(format!("failed to spawn ACP agent: {error}")))?;
        let child_pid = child.id();
        *self
            .child_pid
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = child_pid;
        if let Some(pid) = child_pid {
            runtime_temp.record_owner_pid(pid);
        }
        *self
            .process_job
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(job);
        let stdout = child
            .inner()
            .stdout
            .take()
            .ok_or_else(|| AgentError::Runtime("ACP child missing stdout".to_string()))?;
        let stdin = child
            .inner()
            .stdin
            .take()
            .ok_or_else(|| AgentError::Runtime("ACP child missing stdin".to_string()))?;
        let stderr = child.inner().stderr.take();

        let (mut to_acp_writer, acp_incoming_reader) = tokio::io::duplex(64 * 1024);
        let (stdout_closed_tx, stdout_closed_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            use tokio::io::BufReader;
            let mut reader = BufReader::new(stdout);
            let mut line_buf = Vec::with_capacity(ACP_STDOUT_LINE_RESERVE);
            loop {
                match read_capped_acp_stdout_line(&mut reader, &mut line_buf, ACP_STDOUT_LINE_CAP)
                    .await
                {
                    Ok(None) => break,
                    Ok(Some(line)) => {
                        if let Ok(raw_str) = std::str::from_utf8(&line) {
                            let has_newline = raw_str.ends_with('\n');
                            let trimmed = raw_str.trim_end_matches(['\r', '\n']);
                            let cleaned = sanitize_incoming_jsonrpc_line(trimmed.to_string());
                            if cleaned.is_empty() {
                                continue;
                            }
                            if to_acp_writer.write_all(cleaned.as_bytes()).await.is_err() {
                                break;
                            }
                            if has_newline && to_acp_writer.write_all(b"\n").await.is_err() {
                                break;
                            }
                        } else if to_acp_writer.write_all(&line).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = stdout_closed_tx.send(());
        });

        let (acp_out_writer, acp_out_reader) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let mut child_stdin = stdin;
            let mut outbound = ReaderStream::new(acp_out_reader);
            while let Some(result) = outbound.next().await {
                match result {
                    Ok(bytes) => {
                        if child_stdin.write_all(&bytes).await.is_err() {
                            break;
                        }
                        let _ = child_stdin.flush().await;
                    }
                    Err(_) => break,
                }
            }
        });
        if let Some(stderr) = stderr {
            let stderr_tail = Arc::clone(&self.stderr_tail);
            tokio::spawn(async move {
                let mut stderr_stream = ReaderStream::new(stderr);
                while let Some(result) = stderr_stream.next().await {
                    match result {
                        Ok(bytes) => {
                            let text = String::from_utf8_lossy(&bytes);
                            stderr_tail.push(&text);
                        }
                        Err(_) => break,
                    }
                }
            });
        }

        let transport =
            acp::ByteStreams::new(acp_out_writer.compat_write(), acp_incoming_reader.compat());
        let bridge = AcpClientBridge::new(
            self.snapshot.connection_id,
            self.snapshot.agent_id.clone(),
            self.event_tx.clone(),
            Arc::clone(&self.session_map),
            Arc::clone(&self.session_controls),
            Arc::clone(&self.pending_permissions),
            Arc::clone(&self.pending_elicitations),
            Arc::clone(&self.auto_approve_mode),
            Arc::clone(&self.stream_dedup),
            Arc::clone(&self.last_activity),
            Arc::clone(&self.grok_subagent),
            Arc::clone(&self.grok_mcp),
            Arc::clone(&self.pending_session_id),
            self.snapshot.working_dir.clone(),
            self.snapshot.env.clone(),
            self.clone(),
        );
        let request_bridge = bridge.clone();
        let notification_bridge = bridge;
        let runner = self.clone();
        let handshake_timeout_duration =
            handshake_timeout_for_agent(&self.snapshot.agent_id, &self.snapshot.env);
        let handshake_timed_out = Arc::new(AtomicBool::new(false));
        let handshake_timed_out_for_connection = Arc::clone(&handshake_timed_out);

        let acp_run = acp::Client
            .builder()
            .name("Dimo")
            .on_receive_request(
                async move |request: AgentRequest, responder, cx| {
                    // agent-client-protocol awaits each handler inside the
                    // dispatch loop, so a blocking reverse-request answered
                    // inline freezes session/update and session/cancel.
                    // `terminal/wait_for_exit` can wait forever (dev servers).
                    // Grok `x.ai/ask_user_question` and `elicitation/create`
                    // wait for the user; answering them inline lets the agent
                    // time out and treat the question as cancelled.
                    // Codeg answers wait_for_exit from `cx.spawn`.
                    if acp_request_must_run_off_dispatch_loop(&request) {
                        let request_bridge = request_bridge.clone();
                        cx.spawn(async move {
                            let send = match request_bridge.handle_agent_request(request).await {
                                Ok(response) => serde_json::to_value(response)
                                    .map_err(acp::Error::into_internal_error)
                                    .and_then(|value| responder.respond(value)),
                                Err(error) => responder.respond_with_error(error),
                            };
                            if let Err(error) = send {
                                tracing::warn!(
                                    error = %error,
                                    "failed to answer off-dispatch ACP request"
                                );
                            }
                            Ok(())
                        })?;
                        return Ok(());
                    }
                    let response = request_bridge.handle_agent_request(request).await?;
                    let response =
                        serde_json::to_value(response).map_err(acp::Error::into_internal_error)?;
                    responder.respond(response)
                },
                acp::on_receive_request!(),
            )
            .on_receive_notification(
                async move |notification: AgentNotification, _cx| {
                    notification_bridge
                        .handle_agent_notification(notification)
                        .await
                },
                acp::on_receive_notification!(),
            )
            .connect_with(transport, |conn: ConnectionTo<Agent>| async move {
                runner
                    .run_acp_session(
                        conn,
                        &mut cmd_rx,
                        ready_tx,
                        handshake_timeout_duration,
                        handshake_timed_out_for_connection,
                    )
                    .await
            });

        let stop = wait_for_acp_or_process_death(acp_run, child.wait(), async {
            let _ = stdout_closed_rx.await;
        })
        .await;
        let process_job = self
            .process_job
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if !matches!(stop, AcpProcessStop::ChildExited(_)) {
            if let Some(ref job) = process_job {
                let _ = job.terminate();
            }
            let _ = kill_process_group(&mut child).await;
        } else if let Some(job) = process_job {
            job.close();
        }
        *self
            .child_pid
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = None;
        if handshake_timed_out.load(Ordering::SeqCst) {
            let stderr = self.stderr_tail.summary();
            return Err(AgentError::Runtime(format_handshake_timeout_error(
                handshake_timeout_duration,
                stderr,
            )));
        }
        let prompt_in_flight = self.active_prompt.lock().await.is_some();
        let stderr = self.stderr_tail.summary();
        resolve_acp_process_stop(stop, prompt_in_flight, stderr)
    }

    fn active_conversation_id_for_launch(&self) -> uuid::Uuid {
        self.snapshot
            .env
            .get("DIMO_CONVERSATION_ID")
            .and_then(|raw| uuid::Uuid::parse_str(raw.trim()).ok())
            .or_else(|| {
                self.pending_session_id
                    .try_lock()
                    .ok()
                    .and_then(|guard| guard.map(|id| id.0))
            })
            .or_else(|| {
                self.session_map
                    .try_read()
                    .ok()
                    .and_then(|map| map.keys().next().map(|id| id.0))
            })
            .unwrap_or_else(uuid::Uuid::nil)
    }

    fn inject_cli_environment_for_launch(&self, launch_env: &mut HashMap<String, String>) {
        let Some(injector) = &self.delegation_injector else {
            return;
        };
        let conversation_id = self.active_conversation_id_for_launch();
        let injected = injector.cli_environment(
            conversation_id,
            &self.snapshot.working_dir,
            &self.snapshot.agent_id,
        );
        if injected.is_empty() {
            return;
        }
        let mut env_tree: BTreeMap<String, String> =
            std::mem::take(launch_env).into_iter().collect();
        if injected.prepend_path_dir.is_some()
            && !env_tree.keys().any(|key| key.eq_ignore_ascii_case("PATH"))
            && let Some((key, value)) = inherited_process_path_entry()
        {
            env_tree.insert(key, value);
        }
        apply_injected_cli_environment(&mut env_tree, &injected);
        *launch_env = env_tree.into_iter().collect();
    }

    /// Builds the sanitized environment map and parent-env scrub list for a native engine
    /// connection, delegating engine-specific executable binding and credential scrubbing
    /// to [`crate::engine::NativeEngineDriver::prepare_launch_env`].
    pub(in crate::manager) fn build_native_engine_launch_env(
        &self,
        driver: &dyn crate::engine::NativeEngineDriver,
    ) -> AgentResult<(
        HashMap<String, String>,
        Vec<String>,
        crate::AgentRuntimeTempSession,
    )> {
        if !self.snapshot.working_dir.is_dir() {
            return Err(AgentError::Runtime(format!(
                "workspace working directory is missing: {}",
                self.snapshot.working_dir.display()
            )));
        }

        let (mut launch_env, scrubbed_keys, runtime_temp) = prepare_native_engine_launch_env(
            &self.snapshot.agent_id,
            &self.snapshot.launch_lock,
            &self.snapshot.env,
            driver,
        )?;
        self.inject_cli_environment_for_launch(&mut launch_env);
        Ok((launch_env, scrubbed_keys, runtime_temp))
    }
}

/// Builds the sanitized environment map, parent-env scrub list, and runtime temp
/// session for a native engine invocation (either a workspace connection or a
/// lightweight provider-level capability probe).
pub(crate) fn prepare_native_engine_launch_env(
    agent_id: &AgentId,
    launch_lock: &SessionLaunchLock,
    snapshot_env: &HashMap<String, String>,
    driver: &dyn crate::engine::NativeEngineDriver,
) -> AgentResult<(
    HashMap<String, String>,
    Vec<String>,
    crate::AgentRuntimeTempSession,
)> {
    let mut launch_env = merged_agent_env(snapshot_env);
    for (key, value) in &launch_lock.env {
        if !snapshot_env.contains_key(key) {
            launch_env.insert(key.clone(), value.clone());
        }
    }

    let runtime_temp = crate::prepare_agent_runtime_temp_session(agent_id).map_err(|error| {
        AgentError::Runtime(format!(
            "could not create a writable temporary directory for the native engine: {error}"
        ))
    })?;
    runtime_temp.bind_env(&mut launch_env);
    // Do NOT record `std::process::id()` (dimo-server's own PID) into
    // `.dimo-runtime-owner`: live in-process sessions are protected by
    // `AgentRuntimeTempSession`'s active set while alive and immediately
    // reclaimable on drop without waiting for a server restart.

    let mut scrubbed_keys = Vec::new();
    for key in crate::built_in_auth_mode_scrubbed_env_keys(agent_id, snapshot_env) {
        launch_env.remove(*key);
        scrubbed_keys.push((*key).to_string());
    }
    for key in crate::codex_shadow_home::scrub_keys_for_agent_launch(agent_id, snapshot_env) {
        launch_env.remove(key);
        scrubbed_keys.push(key.to_string());
    }
    launch_env.remove(PI_TRUST_WORKSPACE_ENV);
    scrubbed_keys.push(PI_TRUST_WORKSPACE_ENV.to_string());
    for key in workspace_utils::process::HOST_SECRET_ENV_KEYS {
        launch_env.remove(key);
        scrubbed_keys.push(key.to_string());
    }

    driver.prepare_launch_env(
        &launch_lock.absolute_acp_program,
        snapshot_env,
        &mut launch_env,
        &mut scrubbed_keys,
    );

    Ok((launch_env, scrubbed_keys, runtime_temp))
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, HashMap},
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
    };

    use super::{
        ACP_STDOUT_LINE_CAP, ACP_STDOUT_LINE_RESERVE, AgentConnectionRunner, DIMO_CLI_BIN_ENV,
        ManagedAgentConnectionSnapshot, apply_injected_cli_environment, manager_event_channel,
        read_capped_acp_stdout_line,
    };
    use crate::{
        AgentAutoApproveMode, AgentConnectionId, AgentId, CompanionInjection,
        CompanionInjectionContext, DelegationInjector, InjectedCliEnvironment,
    };

    #[derive(Debug)]
    struct TestCliEnvInjector {
        injected: InjectedCliEnvironment,
        seen_conversation_id: Arc<Mutex<Option<uuid::Uuid>>>,
    }

    impl DelegationInjector for TestCliEnvInjector {
        fn companion(&self, _context: CompanionInjectionContext<'_>) -> CompanionInjection {
            CompanionInjection::Unsupported { code: "test" }
        }

        fn cli_environment(
            &self,
            conversation_id: uuid::Uuid,
            _working_root: &Path,
            _agent_id: &AgentId,
        ) -> InjectedCliEnvironment {
            *self.seen_conversation_id.lock().unwrap() = Some(conversation_id);
            self.injected.clone()
        }
    }

    #[tokio::test]
    async fn capped_stdout_line_keeps_a_short_frame() {
        let mut reader = tokio::io::BufReader::new(&b"{\"ok\":1}\n"[..]);
        let mut line_buf = Vec::new();
        let line = read_capped_acp_stdout_line(&mut reader, &mut line_buf, ACP_STDOUT_LINE_CAP)
            .await
            .unwrap();
        assert_eq!(line.as_deref(), Some(&b"{\"ok\":1}\n"[..]));
    }

    #[tokio::test]
    async fn capped_stdout_line_discards_an_oversize_frame_and_shrinks() {
        let mut payload = vec![b'x'; ACP_STDOUT_LINE_RESERVE + 128];
        payload.push(b'\n');
        payload.extend_from_slice(b"kept\n");
        let mut reader = tokio::io::BufReader::with_capacity(1024, payload.as_slice());
        let mut line_buf = Vec::new();
        let line = read_capped_acp_stdout_line(&mut reader, &mut line_buf, ACP_STDOUT_LINE_RESERVE)
            .await
            .unwrap();
        assert_eq!(line.as_deref(), Some(&b"kept\n"[..]));
        assert!(line_buf.capacity() <= ACP_STDOUT_LINE_RESERVE);

        let next = read_capped_acp_stdout_line(&mut reader, &mut line_buf, ACP_STDOUT_LINE_RESERVE)
            .await
            .unwrap();
        assert!(next.is_none());
    }

    #[tokio::test]
    async fn capped_stdout_line_discards_a_newline_less_oversize_stream() {
        let payload = vec![b'y'; ACP_STDOUT_LINE_RESERVE + 64];
        let mut reader = tokio::io::BufReader::with_capacity(512, payload.as_slice());
        let mut line_buf = Vec::new();
        let line = read_capped_acp_stdout_line(&mut reader, &mut line_buf, ACP_STDOUT_LINE_RESERVE)
            .await
            .unwrap();
        assert!(line.is_none());
        assert!(line_buf.capacity() <= ACP_STDOUT_LINE_RESERVE);
        assert!(line_buf.is_empty());
    }

    #[test]
    fn apply_injected_cli_environment_preserves_path_case_and_deduplicates() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let dimo_dir = if cfg!(windows) {
            r"C:\Dimo\bin"
        } else {
            "/opt/dimo/bin"
        };
        let dup_dir = if cfg!(windows) {
            r"c:\dimo\bin\"
        } else {
            "/opt/dimo/bin/"
        };
        let sys_a = if cfg!(windows) {
            r"C:\Windows\System32"
        } else {
            "/usr/bin"
        };
        let sys_b = if cfg!(windows) { r"C:\Tools" } else { "/bin" };

        let mut env = BTreeMap::from([(
            "Path".to_string(),
            format!("{sys_a}{sep}{dup_dir}{sep}{sys_b}{sep}"),
        )]);
        let injected = InjectedCliEnvironment {
            cli_bin: Some(PathBuf::from(if cfg!(windows) {
                r"C:\Dimo\bin\dimo.exe"
            } else {
                "/opt/dimo/bin/dimo"
            })),
            prepend_path_dir: Some(PathBuf::from(dimo_dir)),
            env: vec![
                ("DIMO_SESSION_TOKEN".to_string(), "dimo_cst_123".to_string()),
                (
                    "DIMO_HOST_URL".to_string(),
                    "http://127.0.0.1:4123".to_string(),
                ),
            ],
        };

        apply_injected_cli_environment(&mut env, &injected);

        assert!(
            !env.contains_key("PATH"),
            "existing Windows-style `Path` key must be preserved without creating duplicate `PATH`"
        );
        assert_eq!(
            env.get("Path").map(String::as_str),
            Some(format!("{dimo_dir}{sep}{sys_a}{sep}{sys_b}").as_str())
        );
        assert_eq!(
            env.get(DIMO_CLI_BIN_ENV).map(String::as_str),
            Some(if cfg!(windows) {
                r"C:\Dimo\bin\dimo.exe"
            } else {
                "/opt/dimo/bin/dimo"
            })
        );
        assert_eq!(
            env.get("DIMO_SESSION_TOKEN").map(String::as_str),
            Some("dimo_cst_123")
        );
        assert_eq!(
            env.get("DIMO_HOST_URL").map(String::as_str),
            Some("http://127.0.0.1:4123")
        );
    }

    #[test]
    fn apply_injected_cli_environment_avoids_empty_trailing_delimiter_and_noop_when_empty() {
        let mut env = BTreeMap::new();
        apply_injected_cli_environment(&mut env, &InjectedCliEnvironment::default());
        assert!(env.is_empty());

        let dir = if cfg!(windows) {
            r"C:\Dimo\bin"
        } else {
            "/opt/dimo/bin"
        };
        apply_injected_cli_environment(
            &mut env,
            &InjectedCliEnvironment {
                cli_bin: None,
                prepend_path_dir: Some(PathBuf::from(dir)),
                env: Vec::new(),
            },
        );
        assert_eq!(env.get("PATH").map(String::as_str), Some(dir));
        assert!(!env.contains_key(DIMO_CLI_BIN_ENV));
    }

    #[test]
    fn build_native_engine_launch_env_applies_delegation_cli_environment() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bin_dir = dir.path().join("dimo-bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let dimo_bin = bin_dir.join(if cfg!(windows) { "dimo.exe" } else { "dimo" });
        let claude_bin = bin_dir.join(if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        });
        std::fs::write(&claude_bin, b"MZ").unwrap();

        let conversation_id = uuid::Uuid::new_v4();
        let seen_conversation_id = Arc::new(Mutex::new(None));
        let injector = Arc::new(TestCliEnvInjector {
            injected: InjectedCliEnvironment {
                cli_bin: Some(dimo_bin.clone()),
                prepend_path_dir: Some(bin_dir.clone()),
                env: vec![(
                    "DIMO_SESSION_TOKEN".to_string(),
                    "dimo_cst_native".to_string(),
                )],
            },
            seen_conversation_id: Arc::clone(&seen_conversation_id),
        });

        let (event_tx, _event_rx) = manager_event_channel();
        let runner = AgentConnectionRunner::new(
            ManagedAgentConnectionSnapshot {
                connection_id: AgentConnectionId::new(),
                agent_id: AgentId::parse("claude_code").unwrap(),
                launch_lock: crate::SessionLaunchLock {
                    agent_id: AgentId::parse("claude_code").unwrap(),
                    absolute_acp_program: claude_bin,
                    args: Vec::new(),
                    env: BTreeMap::new(),
                    runtime_version: String::new(),
                    acp_version: String::new(),
                },
                workspace_id: uuid::Uuid::nil(),
                working_dir: dir.path().to_path_buf(),
                additional_directories: Vec::new(),
                auto_approve_mode: AgentAutoApproveMode::default(),
                env: HashMap::from([(
                    "DIMO_CONVERSATION_ID".to_string(),
                    conversation_id.to_string(),
                )]),
            },
            event_tx,
            Some(injector),
        );

        let (env, _, _temp) = runner
            .build_native_engine_launch_env(&crate::engine::ClaudeNativeDriver::new())
            .expect("native launch env");

        assert_eq!(*seen_conversation_id.lock().unwrap(), Some(conversation_id));
        assert_eq!(
            env.get(DIMO_CLI_BIN_ENV).map(PathBuf::from),
            Some(dimo_bin)
        );
        assert_eq!(
            env.get("DIMO_SESSION_TOKEN").map(String::as_str),
            Some("dimo_cst_native")
        );
        let path_val = env
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
            .map(|(_, v)| v.as_str())
            .expect("PATH/Path present");
        let first_path = path_val
            .split(if cfg!(windows) { ';' } else { ':' })
            .next()
            .unwrap();
        assert_eq!(first_path, bin_dir.to_string_lossy().as_ref());
    }
}
