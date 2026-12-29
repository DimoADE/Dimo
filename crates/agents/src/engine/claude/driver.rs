use super::*;

pub(super) struct ClaudeHandleEntry {
    pub(super) spec: EngineStartSpec,
    spawn_pool_key: ClaudePoolKey,
    sidecar: Arc<ClaudeSidecarClient>,
}

/// `NativeEngineDriver` backed by `scripts/claude-native-driver.mjs` with a
/// strictly isolated warm subprocess pool.
pub struct ClaudeNativeDriver {
    pub(super) handles: RwLock<HashMap<Uuid, Arc<ClaudeHandleEntry>>>,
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

    pub(super) async fn acquire_or_spawn_sidecar(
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

    pub(super) async fn ensure_sidecar(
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
        let respawned = self
            .acquire_or_spawn_sidecar(&entry.spec, &pool_key)
            .await?;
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

pub(super) fn normalize_additional_directories(dirs: &[PathBuf]) -> Vec<PathBuf> {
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
                    self.pool
                        .release(current_key, Arc::clone(&entry.sidecar))
                        .await;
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
