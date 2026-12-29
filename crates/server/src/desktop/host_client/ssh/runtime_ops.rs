use super::*;

impl SshHostRuntime {
    pub(super) fn spawn_log_forwarder(
        &self,
        job_id: &str,
        step: &str,
        events: &crate::HostEventBus,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String, String)>,
    ) -> tokio::task::JoinHandle<()> {
        // Swap out receiver so the spawned task owns it while the caller holds tx.
        let (_dummy_tx, dummy_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut owned_rx = std::mem::replace(rx, dummy_rx);
        let job_id = job_id.to_string();
        let step = step.to_string();
        let events_ref = events.clone();
        // Safe because SshHostRuntime is only used for `'static` jobs when spawning.
        // We push log lines back via the global runtime or directly into self.jobs via pointer-free design:
        // Actually, let's collect into `runtime()` — note `run_provision_job` is only called on `runtime()`.
        tokio::spawn(async move {
            while let Some((stream, text)) = owned_rx.recv().await {
                let snapshot = {
                    let mut jobs = runtime().jobs.lock().await;
                    if let Some(job) = jobs.get_mut(&job_id) {
                        append_job_log(job, &text, Some(&step), &stream);
                        Some(job.clone())
                    } else {
                        None
                    }
                };
                if let Some(job) = snapshot {
                    events_ref.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
                }
            }
        })
    }

    pub(super) async fn emit_step_start(
        &self,
        job_id: &str,
        step: &str,
        message: &str,
        events: &crate::HostEventBus,
    ) {
        let snapshot = {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                mark_job_step(job, step, "running", "");
                append_job_log(job, message, Some(step), "stdout");
                Some(job.clone())
            } else {
                None
            }
        };
        if let Some(job) = snapshot {
            events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
        }
    }

    pub(super) async fn emit_step_done(
        &self,
        job_id: &str,
        step: &str,
        detail: &str,
        events: &crate::HostEventBus,
    ) {
        let snapshot = {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                mark_job_step(job, step, "done", detail);
                Some(job.clone())
            } else {
                None
            }
        };
        if let Some(job) = snapshot {
            events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
        }
    }

    pub(super) async fn emit_step_failed(
        &self,
        job_id: &str,
        step: &str,
        error: &str,
        events: &crate::HostEventBus,
    ) {
        let snapshot = {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                append_job_log(job, error, Some(step), "stderr");
                mark_job_step(job, step, "failed", error);
                Some(job.clone())
            } else {
                None
            }
        };
        if let Some(job) = snapshot {
            events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
        }
    }

    pub async fn job_status(&self, job_id: &str) -> Option<SshProvisionJob> {
        self.jobs.lock().await.get(job_id).cloned()
    }

    pub async fn cancel_job(
        &self,
        job_id: &str,
        events: &crate::HostEventBus,
    ) -> Result<bool, DesktopError> {
        if let Some(token) = self.job_cancels.lock().await.remove(job_id) {
            token.cancel();
        }
        let session_key = self.job_sessions.lock().await.remove(job_id);
        if let Some(key) = session_key {
            let still_used = self
                .job_sessions
                .lock()
                .await
                .values()
                .any(|value| value == &key);
            if !still_used {
                let removed = self.sessions.lock().await.remove(&key);
                if let Some(session) = removed {
                    session.close().await;
                }
            }
        }
        let snapshot = {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id)
                && job.status == "running"
            {
                job.status = "cancelled".to_string();
                job.error = Some("cancelled".to_string());
                job.updated_at = now_millis();
                Some(job.clone())
            } else {
                None
            }
        };
        if let Some(job) = snapshot {
            events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
        }
        Ok(true)
    }

    pub(super) async fn store_secret(
        &self,
        pool: Option<&SqlitePool>,
        user: &str,
        host: &str,
        port: u16,
        password: &str,
    ) -> Result<(), DesktopError> {
        let _guard = self.store_lock.lock().await;
        let mut store = self.load_store_unlocked(pool).await?;
        let key = transport::secret_key(user, host, port);
        if password.is_empty() {
            store.secrets.remove(&key);
        } else {
            store.secrets.insert(key, password.to_string());
        }
        self.save_store_unlocked(&store).await
    }

    pub(super) async fn record_completion(
        &self,
        pool: &SqlitePool,
        target: &SshTargetInput,
        profile_id: &str,
        origin: &str,
    ) -> Result<(), DesktopError> {
        let _guard = self.store_lock.lock().await;
        let mut store = self.load_store_unlocked(Some(pool)).await?;
        store.settings = SshSavedSettings {
            name: target.name.clone(),
            host: target.host.clone(),
            port: target.port,
            user: target.user.clone(),
            jump: target.jump.clone(),
            data_dir: target.data_dir.clone(),
            remember_password: target.remember_password,
        };
        if !target.password.is_empty() {
            store.secrets.insert(
                transport::secret_key(&target.user, &target.host, target.port),
                target.password.clone(),
            );
        }
        let record = SshHistoryRecord {
            name: profile_name(&target.name, &target.user, &target.host),
            host: target.host.clone(),
            port: target.port,
            user: target.user.clone(),
            password: target.password.clone(),
            jump: target.jump.clone(),
            profile_id: profile_id.to_string(),
            origin: origin.to_string(),
            status: "completed".to_string(),
            at: now_millis(),
        };
        store.history = upsert_history(&store.history, record, HISTORY_LIMIT);
        self.save_store_unlocked(&store).await
    }

    pub(super) async fn record_history(
        &self,
        pool: &SqlitePool,
        target: &SshTargetInput,
        profile_id: &str,
        origin: &str,
        status: &str,
    ) -> Result<(), DesktopError> {
        let _guard = self.store_lock.lock().await;
        let mut store = self.load_store_unlocked(Some(pool)).await?;
        let record = SshHistoryRecord {
            name: profile_name(&target.name, &target.user, &target.host),
            host: target.host.clone(),
            port: target.port,
            user: target.user.clone(),
            password: target.password.clone(),
            jump: target.jump.clone(),
            profile_id: profile_id.to_string(),
            origin: origin.to_string(),
            status: status.to_string(),
            at: now_millis(),
        };
        store.history = upsert_history(&store.history, record, HISTORY_LIMIT);
        self.save_store_unlocked(&store).await
    }

    pub async fn save_history(
        &self,
        pool: Option<&SqlitePool>,
        host_client: &HostClientRuntime,
        req: SshHistorySaveRequest,
    ) -> Result<Vec<SshHistoryRecord>, DesktopError> {
        let host = req.host.trim().to_string();
        let user = req.user.trim().to_string();
        if host.is_empty() || user.is_empty() {
            return Err(DesktopError::BadRequest(
                "host and user are required".to_string(),
            ));
        }
        let port = if req.port == 0 { 22 } else { req.port };
        let jump = req.jump.trim().to_string();
        let name = profile_name(&req.name, &user, &host);

        let previous = {
            let store = self.load_store(pool).await?;
            store
                .history
                .get(req.index)
                .cloned()
                .ok_or_else(|| DesktopError::NotFound("history entry is missing".to_string()))?
        };

        self.forget_target(&previous.user, &previous.host, previous.port)
            .await;
        self.forget_target(&user, &host, port).await;

        // Update matching saved Host profile if one exists.
        let mut updated_profile_id = if !req.profile_id.trim().is_empty() {
            req.profile_id.trim().to_string()
        } else {
            previous.profile_id.clone()
        };
        let mut updated_origin = if !req.origin.trim().is_empty() {
            req.origin.trim().to_string()
        } else {
            previous.origin.clone()
        };

        if let Ok(profiles) = host_client.list_profiles().await
            && let Some(matched) = find_matching_profile(&profiles, &previous)
        {
            let mut provision = matched
                .provision
                .as_ref()
                .and_then(serde_json::Value::as_object)
                .cloned()
                .unwrap_or_default();
            provision.insert("host".to_string(), json!(host));
            provision.insert("port".to_string(), json!(port));
            provision.insert("user".to_string(), json!(user));
            if jump.is_empty() {
                provision.remove("jump");
            } else {
                provision.insert("jump".to_string(), json!(jump));
            }
            if let Ok(saved) = host_client
                .upsert_provisioned(
                    Some(&matched.id),
                    matched.origin.clone(),
                    Some(name.clone()),
                    "ssh".to_string(),
                    Some(serde_json::Value::Object(provision)),
                )
                .await
            {
                updated_profile_id = saved.id.clone();
                updated_origin = saved.origin.clone();
                pipeline::persist_user_ssh_host_file(&saved.id, &name, &host, &user, port, &jump);
            }
        }

        let _guard = self.store_lock.lock().await;
        let mut store = self.load_store_unlocked(pool).await?;
        let next_key = transport::secret_key(&user, &host, port);
        if req.password.is_empty() {
            store.secrets.remove(&next_key);
        } else {
            store.secrets.insert(next_key.clone(), req.password.clone());
        }
        let prev_key = transport::secret_key(&previous.user, &previous.host, previous.port);
        if prev_key != next_key {
            store.secrets.remove(&prev_key);
        }

        let record = SshHistoryRecord {
            name,
            host,
            port,
            user,
            password: req.password,
            jump,
            profile_id: updated_profile_id,
            origin: updated_origin,
            status: if previous.status.is_empty() {
                "completed".to_string()
            } else {
                previous.status
            },
            at: now_millis(),
        };
        store.history = replace_history(&store.history, req.index, record, HISTORY_LIMIT);
        self.save_store_unlocked(&store).await?;
        Ok(Self::hydrate_history(&store))
    }

    pub async fn ensure(
        &self,
        pool: Option<&SqlitePool>,
        host_client: &HostClientRuntime,
        req: SshEnsureRequest,
    ) -> Result<SshEnsureResult, DesktopError> {
        let profile_id = req
            .profile_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| DesktopError::BadRequest("profileId is required".to_string()))?;
        let profile = host_client
            .profile(profile_id)
            .await?
            .ok_or_else(|| DesktopError::NotFound("saved Host was not found".to_string()))?;
        let provision = profile
            .provision
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        let host = provision
            .get("host")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let user = provision
            .get("user")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        if host.is_empty() || user.is_empty() {
            return Err(DesktopError::BadRequest(
                "host and user are required".to_string(),
            ));
        }
        let port = provision
            .get("port")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .filter(|v| *v > 0)
            .unwrap_or(22);
        let jump = provision
            .get("jump")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let data_dir = provision
            .get("dataDir")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let existing_addresses: Vec<String> = provision
            .get("addresses")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let stored = profile.origin.trim().trim_end_matches('/');
        if pipeline::is_loopback_origin(stored) {
            let candidate = pipeline::connectable_origin(stored);
            if !candidate.is_empty() && pipeline::health_check(&self.client, &candidate).await {
                return Ok(SshEnsureResult { origin: candidate });
            }
        }
        if let Some(live) = self.live_origin_from_sessions(&user, &host, port).await {
            return Ok(SshEnsureResult { origin: live });
        }

        self.forget_target(&user, &host, port).await;
        let supplied_password = req.password.as_deref().unwrap_or("");
        let (session, _) = self
            .open_session(pool, &user, &host, port, &jump, supplied_password)
            .await
            .map_err(DesktopError::BadRequest)?;
        let cancel = CancellationToken::new();
        let mut sink = |_stream: &str, _chunk: &str| {};
        let start_output = pipeline::start_remote(&session, &data_dir, false, &cancel, &mut sink)
            .await
            .map_err(DesktopError::BadRequest)?;
        let advertised = pipeline::parse_advertised_addresses(&start_output);
        let tunnel_origin = session
            .forward(pipeline::default_remote_port(), &cancel)
            .await
            .map_err(DesktopError::BadRequest)?;
        if !pipeline::health_check(&self.client, &tunnel_origin).await {
            return Err(DesktopError::BadRequest(
                "remote Host did not become healthy".to_string(),
            ));
        }

        let addresses = if !advertised.is_empty() {
            advertised
        } else {
            existing_addresses
        };
        let advertised_origin =
            pipeline::pick_durable_origin(&addresses, &host, pipeline::default_remote_port());
        let name = profile_name(&profile.name, &user, &host);
        let mut next_provision = serde_json::Map::new();
        next_provision.insert("host".to_string(), json!(host));
        next_provision.insert("port".to_string(), json!(port));
        next_provision.insert("user".to_string(), json!(user));
        if !jump.is_empty() {
            next_provision.insert("jump".to_string(), json!(jump));
        }
        if !data_dir.is_empty() {
            next_provision.insert("dataDir".to_string(), json!(data_dir));
        }
        next_provision.insert(
            "servicePort".to_string(),
            json!(pipeline::default_remote_port()),
        );
        if !addresses.is_empty() {
            next_provision.insert("addresses".to_string(), json!(addresses));
        }
        if let Ok(saved) = host_client
            .upsert_provisioned(
                Some(&profile.id),
                if !advertised_origin.is_empty() {
                    advertised_origin
                } else {
                    tunnel_origin.clone()
                },
                Some(name.clone()),
                "ssh".to_string(),
                Some(serde_json::Value::Object(next_provision)),
            )
            .await
        {
            pipeline::persist_user_ssh_host_file(&saved.id, &name, &host, &user, port, &jump);
        }

        Ok(SshEnsureResult {
            origin: tunnel_origin,
        })
    }

    pub async fn shutdown(&self) {
        let cancels: Vec<CancellationToken> = self
            .job_cancels
            .lock()
            .await
            .drain()
            .map(|(_, token)| token)
            .collect();
        for token in cancels {
            token.cancel();
        }
        let sessions: Vec<Arc<transport::SshSession>> = self
            .sessions
            .lock()
            .await
            .drain()
            .map(|(_, session)| session)
            .collect();
        for session in sessions {
            session.close().await;
        }
        self.job_sessions.lock().await.clear();
    }
}

pub(super) fn find_matching_profile<'a>(
    profiles: &'a [super::super::HostClientProfileView],
    entry: &SshHistoryRecord,
) -> Option<&'a super::super::HostClientProfileView> {
    if !entry.profile_id.is_empty()
        && let Some(by_id) = profiles.iter().find(|p| p.id == entry.profile_id)
    {
        return Some(by_id);
    }
    profiles.iter().find(|profile| {
        if profile.provision_kind.as_deref() != Some("ssh") {
            return false;
        }
        let Some(prov) = profile
            .provision
            .as_ref()
            .and_then(serde_json::Value::as_object)
        else {
            return false;
        };
        let host = prov
            .get("host")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let user = prov
            .get("user")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let port = prov
            .get("port")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(22) as u16;
        let jump = prov
            .get("jump")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        host == entry.host
            && user == entry.user
            && port == (if entry.port == 0 { 22 } else { entry.port })
            && jump == entry.jump
    })
}
