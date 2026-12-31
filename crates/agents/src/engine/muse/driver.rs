use super::*;

pub(super) async fn teardown_muse_process(
    alive: &AtomicBool,
    transport: &JsonRpcStdioTransport,
    process_job: &Mutex<Option<ProcessTreeJob>>,
    child: &AsyncMutex<Option<AsyncGroupChild>>,
    reason: &str,
) {
    alive.store(false, Ordering::Release);
    transport.close(reason);
    if let Ok(mut guard) = process_job.lock()
        && let Some(job) = guard.take()
    {
        let _ = job.terminate();
    }
    if let Some(mut c) = child.lock().await.take() {
        let _ = c.kill().await;
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_incoming_loop(
    mut incoming_rx: mpsc::Receiver<JsonRpcIncoming>,
    transport: Arc<JsonRpcStdioTransport>,
    child: Arc<AsyncMutex<Option<AsyncGroupChild>>>,
    process_job: Arc<Mutex<Option<ProcessTreeJob>>>,
    tracker: Arc<Mutex<MuseNotificationTracker>>,
    turn_router: TurnEventRouter,
    event_tx: broadcast::Sender<EngineEvent>,
    stderr_tail: Arc<StderrTail>,
    latest_rate_limits: Arc<RwLock<Option<EngineRateLimits>>>,
    alive: Arc<AtomicBool>,
    server_for_auto_approve: std::sync::Weak<MuseServer>,
) {
    let mut close_reason = "muse serve exited".to_string();
    while let Some(frame) = incoming_rx.recv().await {
        match frame {
            JsonRpcIncoming::ServerRequest {
                id: id_val,
                method: method_name,
                ..
            } => {
                let reply = if method_name == "approval/request"
                    || method_name == "userInput/request"
                {
                    json!({ "jsonrpc": "2.0", "id": id_val, "result": {} })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": id_val,
                        "error": {
                            "code": -32601,
                            "message": format!("Unsupported Muse server request `{method_name}`"),
                        }
                    })
                };
                if transport.try_send_raw(&reply).is_err() {
                    tokio::task::yield_now().await;
                    if transport.try_send_raw(&reply).is_err() {
                        tracing::warn!(
                            "muse serve stdin writer queue saturated; tearing down stalled process"
                        );
                        close_reason = "muse serve stdin writer queue saturated".into();
                        break;
                    }
                }
            }
            JsonRpcIncoming::Notification { method, params, .. } => {
                let (events, auto_approves) =
                    normalize_muse_notification(&method, &params, &tracker, &latest_rate_limits);
                for ev in events {
                    turn_router.publish(&ev);
                    let _ = event_tx.send(ev);
                }
                for action in auto_approves {
                    if let Some(srv) = server_for_auto_approve.upgrade() {
                        tokio::spawn(async move {
                            let _ = srv
                                .command(
                                    "approval/decide",
                                    json!({
                                        "sessionId": action.session_id,
                                        "approvalId": action.approval_id,
                                        "requirementId": action.requirement_id,
                                        "choiceId": action.choice_id,
                                    }),
                                    None,
                                )
                                .await;
                        });
                    }
                }
            }
            JsonRpcIncoming::OversizedLine { limit_bytes } => {
                close_reason =
                    format!("muse serve emitted stdout line exceeding {limit_bytes} bytes");
            }
            JsonRpcIncoming::Closed { reason } => {
                close_reason = reason;
                break;
            }
            JsonRpcIncoming::Unmatched(_) | JsonRpcIncoming::NonJsonLine(_) => {}
        }
    }

    teardown_muse_process(&alive, &transport, &process_job, &child, &close_reason).await;
    if let Ok(mut state) = tracker.lock() {
        state.clear_all();
    }
    turn_router.fail_active_turns(&close_reason, &stderr_tail);
}

pub use super::super::muse_protocol::resolve_muse_binary;

pub(super) struct MuseHandleContext {
    spec: EngineStartSpec,
    lease: ServerHandleLease<MuseServer>,
    active_prompt_id: RwLock<Option<Uuid>>,
    active_turn_id: RwLock<Option<String>>,
}

impl MuseHandleContext {
    pub(super) fn server(&self) -> &Arc<MuseServer> {
        self.lease.server()
    }
}

/// `NativeEngineDriver` implementation backed by `MuseServer` (`muse serve`).
#[derive(Default)]
pub struct MuseNativeDriver {
    handles: RwLock<HashMap<Uuid, Arc<MuseHandleContext>>>,
}

impl MuseNativeDriver {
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
        let disable_sandbox = spec
            .config_overrides
            .get("permissionMode")
            .and_then(Value::as_str)
            .is_some_and(|m| is_muse_full_access(Some(m)));
        let server = MuseServer::connect_over_io_with_stderr(
            spec.workspace_id,
            disable_sandbox,
            reader,
            writer,
            None,
            None,
            tail,
        );
        server.handshake().await?;
        let driver = Self::new();
        let handle = driver.bind_existing_server(spec, server, None);
        Ok((driver, handle))
    }

    pub fn bind_existing_server(
        &self,
        spec: EngineStartSpec,
        server: Arc<MuseServer>,
        initial_session_id: Option<String>,
    ) -> EngineHandle {
        self.bind_leased_server(spec, ServerHandleLease::acquire(server), initial_session_id)
    }

    pub(super) fn bind_leased_server(
        &self,
        spec: EngineStartSpec,
        lease: ServerHandleLease<MuseServer>,
        initial_session_id: Option<String>,
    ) -> EngineHandle {
        let connection_id = Uuid::new_v4();
        let official = !spec.uses_custom_base_url(NativeEngineKind::MuseNative);
        let clean_initial = initial_session_id.filter(|s| !is_placeholder_engine_session_id(s));
        let handle = EngineHandle::new(
            connection_id,
            NativeEngineKind::MuseNative,
            spec.workspace_id,
            spec.working_dir.clone(),
            official,
            clean_initial,
        );
        let ctx = Arc::new(MuseHandleContext {
            spec,
            lease,
            active_prompt_id: RwLock::new(None),
            active_turn_id: RwLock::new(None),
        });
        if let Ok(mut map) = self.handles.write() {
            map.insert(connection_id, ctx);
        }
        handle
    }

    pub(super) async fn ensure_server_for_handle(
        &self,
        handle: &EngineHandle,
        desired_disable_sandbox: Option<bool>,
    ) -> Result<(Arc<MuseHandleContext>, Arc<MuseServer>), EngineError> {
        let ctx = self
            .handles
            .read()
            .ok()
            .and_then(|map| map.get(&handle.connection_id).cloned())
            .ok_or(EngineError::UnknownHandle(handle.connection_id))?;

        let want_disable =
            desired_disable_sandbox.unwrap_or_else(|| ctx.server().disable_sandbox());
        if ctx.server().is_alive() && ctx.server().disable_sandbox() == want_disable {
            return Ok((Arc::clone(&ctx), Arc::clone(ctx.server())));
        }

        let reconnected = get_or_spawn_workspace_server(&ctx.spec, want_disable).await?;
        let reconnected_server = Arc::clone(reconnected.server());
        let preserved_prompt_id = ctx.active_prompt_id.read().ok().and_then(|g| *g);
        let preserved_turn_id = ctx.active_turn_id.read().ok().and_then(|g| g.clone());
        let updated_ctx = Arc::new(MuseHandleContext {
            spec: ctx.spec.clone(),
            lease: reconnected,
            active_prompt_id: RwLock::new(preserved_prompt_id),
            active_turn_id: RwLock::new(preserved_turn_id),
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
            let new_key = MuseServerCacheKey::from_spec(&updated_ctx.spec, want_disable);
            global_muse_servers()
                .release_and_shutdown_if_unused(&new_key, &updated_ctx.lease)
                .await;
            return Err(EngineError::UnknownHandle(handle.connection_id));
        };
        if let Some(sid) = handle
            .external_session_id()
            .filter(|s| !is_placeholder_engine_session_id(s))
        {
            prev.server().cleanup_session(&sid);
        }
        let prev_key = MuseServerCacheKey::from_spec(&prev.spec, prev.server().disable_sandbox());
        global_muse_servers()
            .release_and_shutdown_if_unused(&prev_key, &prev.lease)
            .await;
        Ok((updated_ctx, reconnected_server))
    }
}

pub(super) async fn get_or_spawn_workspace_server(
    spec: &EngineStartSpec,
    disable_sandbox: bool,
) -> Result<ServerHandleLease<MuseServer>, EngineError> {
    let key = MuseServerCacheKey::from_spec(spec, disable_sandbox);
    global_muse_servers()
        .get_or_spawn(key, || {
            MuseServer::spawn_for_workspace(spec, disable_sandbox)
        })
        .await
}

#[async_trait]
impl NativeEngineDriver for MuseNativeDriver {
    fn engine_id(&self) -> &str {
        NativeEngineKind::MuseNative.engine_id()
    }

    fn kind(&self) -> Option<NativeEngineKind> {
        Some(NativeEngineKind::MuseNative)
    }

    fn supports_agent(&self, agent_kind_or_id: &str) -> bool {
        matches!(
            normalize_agent_token(agent_kind_or_id).as_str(),
            "muse_code" | "musecode" | "muse" | "muse_native"
        )
    }

    fn capabilities(&self) -> EngineCapabilities {
        muse_capabilities(self.engine_id())
    }

    fn normalize_mode(&self, raw: &str) -> Option<String> {
        muse_normalize_mode(raw)
    }

    fn resolve_auth(&self, env: &HashMap<String, String>) -> EngineAuth {
        resolve_muse_auth(env)
    }

    fn prepare_launch_env(
        &self,
        locked_program: &Path,
        snapshot_env: &HashMap<String, String>,
        launch_env: &mut HashMap<String, String>,
        scrubbed_keys: &mut Vec<String>,
    ) {
        prepare_muse_launch_env(locked_program, snapshot_env, launch_env, scrubbed_keys);
    }

    fn profile_isolation_dir(&self) -> Option<(&'static str, &'static str)> {
        Some(("XDG_CONFIG_HOME", "muse-config"))
    }

    fn uses_custom_base_url(&self, spec: &EngineStartSpec) -> bool {
        spec.uses_custom_base_url(NativeEngineKind::MuseNative)
    }

    fn resolve_default_model(&self, env: &HashMap<String, String>) -> Option<String> {
        resolve_muse_default_model(env)
    }

    fn resolve_default_mode(&self, env: &HashMap<String, String>) -> Option<String> {
        resolve_muse_default_mode(env)
    }

    fn classify_tool_call(
        &self,
        raw_name: &str,
        input: &Value,
        parent_tool_use_id: Option<&str>,
    ) -> EngineToolClassification {
        muse_classify_tool_call(raw_name, input, parent_tool_use_id)
    }

    async fn invalidate_caches(&self) -> usize {
        invalidate_muse_servers().await
    }

    async fn start(&self, spec: EngineStartSpec) -> Result<EngineHandle, EngineError> {
        let default_mode_id = self.capabilities().modes.default_mode_id;
        let initial_mode = spec
            .config_overrides
            .get("permissionMode")
            .and_then(Value::as_str)
            .or(Some(default_mode_id.as_str()));
        let disable_sandbox = is_muse_full_access(initial_mode);
        let lease = get_or_spawn_workspace_server(&spec, disable_sandbox).await?;
        Ok(self.bind_leased_server(spec, lease, None))
    }

    async fn send_prompt(
        &self,
        handle: &EngineHandle,
        mut request: EnginePromptRequest,
    ) -> Result<EngineEventStream, EngineError> {
        let servers = request.mcp_servers.take();
        self.send_prompt_with_mcp(handle, request, Box::pin(std::future::ready(servers)))
            .await
    }

    async fn send_prompt_with_mcp(
        &self,
        handle: &EngineHandle,
        request: EnginePromptRequest,
        servers: futures::future::BoxFuture<'_, Option<Value>>,
    ) -> Result<EngineEventStream, EngineError> {
        let want_disable_sandbox = request
            .permission_mode
            .as_deref()
            .map(|m| is_muse_full_access(Some(m)));
        let (ctx, server) = self
            .ensure_server_for_handle(handle, want_disable_sandbox)
            .await?;

        let requested = request
            .session_id
            .clone()
            .or_else(|| handle.external_session_id());
        let effective_model = request.model.as_deref().or(ctx.spec.model.as_deref());
        // Resolving the list grants plugin access, so skip it when this server
        // has no session MCP support or already loaded the session.
        let loaded = requested
            .as_deref()
            .is_some_and(|id| server.is_session_loaded(id));
        let mcp = if server.supports_session_mcp() && !loaded {
            servers.await
        } else {
            None
        };
        let effective_mcp = mcp.as_ref().or(Some(&ctx.spec.mcp_servers));
        let effective_dirs = &request.additional_directories;

        let (session_id, session_init_event) = server
            .ensure_session(
                requested.as_deref(),
                effective_model,
                &ctx.spec.working_dir,
                effective_mcp,
                request.permission_mode.as_deref(),
            )
            .await?;
        handle.set_external_session_id(Some(session_id.clone()));

        server
            .maybe_switch_model(&session_id, effective_model)
            .await?;

        let turn_stream = server.turn_router().register_turn(
            TurnRouteFilter::MuseSession {
                session_id: session_id.clone(),
            },
            Arc::clone(server.stderr_tail()),
        );

        if let Some(init_ev) = session_init_event {
            server.publish_event(init_ev);
        }

        if let Ok(mut pid_guard) = ctx.active_prompt_id.write() {
            *pid_guard = Some(request.prompt_id);
        }
        let command_id = mint_uuid_v7();
        if let Ok(mut guard) = ctx.active_turn_id.write() {
            *guard = Some(command_id.clone());
        }
        let is_compact = request.mode == PromptMode::Compact;
        if is_compact {
            server.mark_session_compacting(&session_id, true);
        }
        let start_res = match server
            .start_turn(
                &session_id,
                &request.blocks,
                request.effort.as_deref(),
                &ctx.spec.working_dir,
                effective_dirs,
                request.mode,
                Some(command_id),
            )
            .await
        {
            Ok(res) => res,
            Err(err) => {
                if is_compact {
                    server.mark_session_compacting(&session_id, false);
                }
                return Err(err);
            }
        };
        if is_compact {
            let status = str_any(&start_res, &["status"]);
            if status.as_deref() != Some("accepted") {
                server.mark_session_compacting(&session_id, false);
                let message = match status.as_deref() {
                    Some("noop") => str_any(&start_res, &["reason"])
                        .unwrap_or_else(|| "Muse has no context to compact.".to_string()),
                    Some(other) => {
                        format!("Muse returned an unsupported compaction status: `{other}`")
                    }
                    None => str_any(&start_res, &["reason"])
                        .unwrap_or_else(|| "Muse declined compaction request.".to_string()),
                };
                server.publish_event(EngineEvent::TurnError {
                    prompt_id: Some(request.prompt_id.to_string()),
                    session_id: Some(session_id.clone()),
                    message,
                });
            }
        } else if let Some(turn_id) = str_any(&start_res, &["turnId"])
            && let Ok(mut guard) = ctx.active_turn_id.write()
        {
            *guard = Some(turn_id);
        }

        Ok(Box::pin(turn_stream))
    }

    async fn steer(
        &self,
        handle: &EngineHandle,
        request: EngineSteerRequest,
    ) -> Result<EngineSteerReceipt, EngineError> {
        let (ctx, server) = self.ensure_server_for_handle(handle, None).await?;
        let session_id = request
            .session_id
            .or_else(|| handle.external_session_id())
            .filter(|s| !is_placeholder_engine_session_id(s))
            .ok_or_else(|| {
                EngineError::InvalidRequest("cannot steer without active Muse sessionId".into())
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
            .steer_turn(&session_id, actual_turn_id.as_deref(), &request.blocks)
            .await?;
        if matches!(receipt, EngineSteerReceipt::Accepted { .. }) {
            server.publish_event(EngineEvent::PromptSteered {
                prompt_id: active_pid.map(|id| id.to_string()),
                session_id: Some(session_id),
            });
        }
        Ok(receipt)
    }

    async fn interrupt(&self, handle: &EngineHandle) -> Result<(), EngineError> {
        let (ctx, server) = self.ensure_server_for_handle(handle, None).await?;
        let Some(session_id) = handle
            .external_session_id()
            .filter(|s| !is_placeholder_engine_session_id(s))
        else {
            return Ok(());
        };
        let turn_id = ctx.active_turn_id.read().ok().and_then(|g| g.clone());
        server.interrupt_turn(&session_id, turn_id.as_deref()).await
    }

    async fn revert_to(
        &self,
        _handle: &EngineHandle,
        _checkpoint: EngineCheckpoint,
    ) -> Result<(), EngineError> {
        Err(EngineError::Unsupported(
            "Muse Code does not support native session rollback".to_string(),
        ))
    }

    async fn set_permission_mode(
        &self,
        handle: &EngineHandle,
        mode: &str,
    ) -> Result<(), EngineError> {
        let want_disable_sandbox = is_muse_full_access(Some(mode));
        let (_, server) = self
            .ensure_server_for_handle(handle, Some(want_disable_sandbox))
            .await?;
        if let Some(session_id) = handle
            .external_session_id()
            .filter(|s| !is_placeholder_engine_session_id(s))
        {
            server.set_session_full_access(&session_id, want_disable_sandbox);
            // Switching between sandboxed (`default`) and unsandboxed (`full-access`)
            // routes to a different `muse serve` process where `session_id` has not
            // been resumed yet; `ensure_session` will resume with the updated profile
            // and approval mode on the next prompt.
            if server.is_session_loaded(&session_id) {
                server.set_approval_mode(&session_id, mode).await?;
            }
        }
        Ok(())
    }

    async fn respond_permission(
        &self,
        handle: &EngineHandle,
        decision: EnginePermissionDecision,
    ) -> Result<(), EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle, None).await?;
        server.decide_approval(&decision).await
    }

    async fn respond_question(
        &self,
        handle: &EngineHandle,
        request_id: &str,
        answers: Value,
        cancelled: bool,
    ) -> Result<(), EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle, None).await?;
        server
            .answer_user_input(request_id, &answers, cancelled)
            .await
    }

    async fn list_models(
        &self,
        handle: &EngineHandle,
    ) -> Result<Vec<EngineModelInfo>, EngineError> {
        let (_, server) = self.ensure_server_for_handle(handle, None).await?;
        Ok(server.list_models().await)
    }

    fn rate_limits(&self, handle: &EngineHandle) -> Option<EngineRateLimits> {
        let ctx = self
            .handles
            .read()
            .ok()
            .and_then(|map| map.get(&handle.connection_id).cloned())?;
        ctx.server().latest_rate_limits()
    }

    fn cache_status(&self, _handle: &EngineHandle) -> Option<EngineCacheStatus> {
        None
    }

    async fn shutdown(&self, handle: EngineHandle) -> Result<(), EngineError> {
        let removed = self
            .handles
            .write()
            .ok()
            .and_then(|mut map| map.remove(&handle.connection_id));
        if let Some(ctx) = removed {
            if let Some(sid) = handle
                .external_session_id()
                .filter(|s| !is_placeholder_engine_session_id(s))
            {
                ctx.server().cleanup_session(&sid);
            }
            let key = MuseServerCacheKey::from_spec(&ctx.spec, ctx.server().disable_sandbox());
            global_muse_servers()
                .release_and_shutdown_if_unused(&key, &ctx.lease)
                .await;
        }
        Ok(())
    }
}
