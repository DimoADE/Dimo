use super::*;

impl BotRuntime {
    pub(super) async fn load_google_setup_run(&self, bot_id: &str) -> BotResult<Option<GoogleSetupRunRecord>> {
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let key = format!("{GOOGLE_SETUP_RUN_KEY_PREFIX}{bot_id}");
        let Some(mapping) = get_migration_mapping(&self.pool, MigrationEntityKind::Run, &key)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        else {
            return Ok(None);
        };
        let run = mapping
            .metadata_json
            .get("run")
            .cloned()
            .and_then(|val| serde_json::from_value::<GoogleSetupRunRecord>(val).ok());
        Ok(run)
    }

    pub(super) async fn save_google_setup_run(&self, run: &GoogleSetupRunRecord) -> BotResult<()> {
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let key = format!("{GOOGLE_SETUP_RUN_KEY_PREFIX}{}", run.bot_id);
        let metadata = json!({
            "kind": "bot_google_setup_run",
            "run": run,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &key,
            &run.bot_id,
            None,
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        Ok(())
    }

    pub(super) fn emit_google_setup_updated(&self, run: &GoogleSetupRunRecord) {
        let group_id = run
            .origin
            .as_ref()
            .and_then(|o| o.effective_group_id())
            .map(ToOwned::to_owned);
        self.emit_event(BotHostEvent::BotGoogleSetupUpdated {
            bot_id: run.bot_id.clone(),
            group_id: group_id.clone(),
            run_id: Some(run.id.clone()),
            revision: run.revision,
        });
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: run.bot_id.clone(),
        });
        if let Some(gid) = group_id {
            self.emit_event(BotHostEvent::GroupSpaceChanged { group_id: gid });
        }
    }

    pub(super) fn spawn_google_setup_bot_wake(
        &self,
        origin: Option<&BotInteractionOrigin>,
        bot_id: &str,
        message: String,
    ) {
        bot_reply_router::enqueue_google_setup_wake(self, origin, bot_id, message);
    }

    pub(super) async fn resolve_google_connection_info(
        &self,
        bot_id: &str,
    ) -> (Option<String>, Option<String>, Vec<String>, Option<String>) {
        let accounts = self
            .connectors
            .list_accounts(Some("google"))
            .await
            .unwrap_or_default();
        let host_connected_email = accounts
            .iter()
            .find(|acc| acc.status == api_types::bot_v2::ConnectorAccountStatus::Active)
            .map(|acc| acc.label.clone());

        let bindings = self
            .connectors
            .list_bindings(ConnectorOwnerKind::Bot, bot_id)
            .await
            .unwrap_or_default();
        let google_binding = bindings.into_iter().find(|b| {
            let cfg_provider = b
                .config_json
                .get("provider")
                .or_else(|| b.config_json.get("builtin_provider"))
                .and_then(Value::as_str);
            b.enabled
                && (b.binding_id.eq_ignore_ascii_case("google")
                    || cfg_provider.is_some_and(|p| p.eq_ignore_ascii_case("google")))
        });

        let Some(binding) = google_binding else {
            return (host_connected_email, None, Vec::new(), None);
        };
        let bot_account_id = binding.account_id.clone();
        let bot_connected_email = bot_account_id
            .as_deref()
            .and_then(|aid| accounts.iter().find(|acc| acc.id == aid))
            .map(|acc| acc.label.clone())
            .or_else(|| host_connected_email.clone());
        let bot_connected_services = binding
            .config_json
            .get("selectedServices")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        (
            host_connected_email,
            bot_connected_email,
            bot_connected_services,
            bot_account_id,
        )
    }

    pub(super) async fn build_google_setup_snapshot(
        &self,
        bot_id: &str,
        mut run: Option<GoogleSetupRunRecord>,
    ) -> BotResult<GoogleSetupSnapshot> {
        let host_client = load_host_google_client(&self.vault).await.unwrap_or(None);
        if let (Some(r), Some(client)) = (run.as_mut(), host_client.as_ref())
            && !r.has_client_key
            && r.state != GoogleSetupRunState::Cancelled
        {
            r.has_client_key = true;
            if r.client_id.is_none() {
                r.client_id = Some(client.client_id.clone());
            }
            if r.client_project_id.is_none() {
                r.client_project_id = client.project_id.clone();
            }
        }
        let (host_connected_email, bot_connected_email, bot_connected_services, _) =
            self.resolve_google_connection_info(bot_id).await;
        let redirect_uri = self
            .connector_oauth
            .ensure_redirect_uri()
            .await
            .unwrap_or_else(|_| {
                format!(
                    "http://127.0.0.1:{}/oauth/callback",
                    crate::connector_oauth::PREFERRED_OAUTH_LOOPBACK_PORT
                )
            });
        let blocker = run.as_ref().and_then(derive_blocker);
        Ok(GoogleSetupSnapshot {
            bot_id: bot_id.to_string(),
            run,
            blocker,
            has_host_client: host_client.is_some(),
            host_client_project_id: host_client.and_then(|c| c.project_id),
            host_connected_email,
            bot_connected_email,
            bot_connected_services,
            redirect_uri,
        })
    }

    pub(super) fn google_setup_next_urls(run: Option<&GoogleSetupRunRecord>) -> Value {
        let project_id = run.and_then(|r| r.project_id.as_deref());
        let services: Vec<String> = run
            .map(|r| r.services.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| vec!["gmail".to_string()]);
        json!({
            "account": console_url_for_step(GoogleSetupStep::Account, project_id, &services),
            "project": console_url_for_step(GoogleSetupStep::Project, project_id, &services),
            "apis": console_url_for_step(GoogleSetupStep::Apis, project_id, &services),
            "branding": console_url_for_step(GoogleSetupStep::Branding, project_id, &services),
            "links": console_url_for_step(GoogleSetupStep::Links, project_id, &services),
            "publish": console_url_for_step(GoogleSetupStep::Publish, project_id, &services),
            "client": console_url_for_step(GoogleSetupStep::Client, project_id, &services),
            "connect": console_url_for_step(GoogleSetupStep::Connect, project_id, &services),
        })
    }

    /// Returns the current Google setup snapshot for `bot_id`.
    pub async fn google_setup_get(&self, bot_id: &str) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(bot_id).await?;
        let run = self.load_google_setup_run(bot_id).await?;
        self.build_google_setup_snapshot(bot_id, run).await
    }

    /// Returns the Google setup snapshot filtered to the requested room scope (`group_id = None`
    /// hides group-originated runs from the Bot's 1v1 DM timeline).
    pub async fn google_setup_get_for_scope(
        &self,
        bot_id: &str,
        group_id: Option<&str>,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(bot_id).await?;
        let target_group = group_id.map(str::trim).filter(|g| !g.is_empty());
        let run = self.load_google_setup_run(bot_id).await?.filter(|r| {
            let run_group = r.origin.as_ref().and_then(|o| o.effective_group_id());
            match target_group {
                Some(gid) => run_group == Some(gid),
                None => run_group.is_none(),
            }
        });
        self.build_google_setup_snapshot(bot_id, run).await
    }

    /// Starts (or resumes) the Orca-aligned Google setup run for `bot_id`.
    pub async fn google_setup_start(
        &self,
        request: GoogleSetupStartRequest,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let new_app = request.new_app.unwrap_or(false);
        let existing_client = load_host_google_client(&self.vault).await.unwrap_or(None);

        // Inherit room origin from request, or from the linked connector offer if present.
        let mut resolved_origin = request.origin.clone();
        if resolved_origin.is_none()
            && let Some(ref oid) = request.offer_id
            && let Ok(offers) = self.list_connector_offers(&request.bot_id).await
        {
            resolved_origin = offers
                .into_iter()
                .find(|o| o.offer_id == *oid)
                .and_then(|o| o.origin);
        }

        if !new_app
            && request.services.is_none()
            && let Some(mut existing) = self.load_google_setup_run(&request.bot_id).await?
            && existing.state == GoogleSetupRunState::Running
        {
            let mut changed = false;
            let mut previous_group_id: Option<String> = None;
            if request.offer_id.is_some() && existing.offer_id.is_none() {
                existing.offer_id = request.offer_id.clone();
                changed = true;
            }
            if resolved_origin.is_some() && existing.origin != resolved_origin {
                previous_group_id = existing
                    .origin
                    .as_ref()
                    .and_then(|o| o.effective_group_id())
                    .map(ToOwned::to_owned);
                existing.origin = resolved_origin.clone();
                changed = true;
            }
            if changed {
                let now = Utc::now().to_rfc3339();
                bump_revision(&mut existing, &now);
                self.save_google_setup_run(&existing).await?;
                self.emit_google_setup_updated(&existing);
                if let Some(prev_gid) = previous_group_id
                    && existing.origin.as_ref().and_then(|o| o.effective_group_id())
                        != Some(prev_gid.as_str())
                {
                    self.emit_event(BotHostEvent::GroupSpaceChanged { group_id: prev_gid });
                }
            }
            return self
                .build_google_setup_snapshot(&request.bot_id, Some(existing))
                .await;
        }

        let mut run = new_google_setup_run(
            &request.bot_id,
            request.offer_id,
            existing_client.as_ref(),
            new_app,
            request.services.as_deref(),
        );
        run.origin = resolved_origin
            .or_else(|| Some(BotInteractionOrigin::bot_dm(request.bot_id.clone(), None)));
        self.save_google_setup_run(&run).await?;
        self.emit_google_setup_updated(&run);
        self.build_google_setup_snapshot(&request.bot_id, Some(run))
            .await
    }

    /// Applies an owner card answer (`path`, `services`, `account`, `step`, `progress`, `connect`).
    pub async fn google_setup_answer(
        &self,
        request: GoogleSetupAnswerRequest,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let mut run = match self.load_google_setup_run(&request.bot_id).await? {
            Some(existing) => existing,
            None => {
                let existing_client = load_host_google_client(&self.vault).await.unwrap_or(None);
                new_google_setup_run(
                    &request.bot_id,
                    None,
                    existing_client.as_ref(),
                    false,
                    None,
                )
            }
        };

        let mut outcome = apply_owner_answer(&mut run, &request.card, &request.values, request.step)
            .map_err(BotError::InvalidInput)?;

        if outcome.should_dismiss_offer
            && let Some(offer_id) = run.offer_id.clone()
        {
            let _ = self.remove_connector_offer(&request.bot_id, &offer_id).await;
        }

        if outcome.should_scan_downloads {
            let since = DateTime::parse_from_rfc3339(&run.created_at)
                .ok()
                .map(|dt| dt.with_timezone(&Utc));
            let scanned = user_downloads_dir().and_then(|dir| {
                find_downloaded_google_client_key(&dir, since, run.project_id.as_deref())
            });
            if let Some((_path, key)) = scanned {
                save_host_google_client(&self.vault, &key).await?;
                let import_outcome = apply_imported_client_key(&mut run, &key, false);
                outcome.bot_wake_message = import_outcome.bot_wake_message;
            } else {
                let now = Utc::now().to_rfc3339();
                run.key_missed = true;
                if let Some(client) = step_entry_mut(&mut run, GoogleSetupStep::Client) {
                    client.status = GoogleSetupStepStatus::NeedsUser;
                    client.note = Some(
                        "No client_secret_*.json found in Downloads yet. Click \"Import key file\" to pick it manually."
                            .to_string(),
                    );
                }
                emit_card(&mut run, GoogleSetupCardKind::Step, Some(GoogleSetupStep::Client), &now);
                bump_revision(&mut run, &now);
            }
        }

        self.save_google_setup_run(&run).await?;
        self.emit_google_setup_updated(&run);

        if outcome.should_check_readiness {
            return self.google_setup_check_readiness(&request.bot_id).await;
        }

        if let Some(wake) = outcome.bot_wake_message {
            self.spawn_google_setup_bot_wake(run.origin.as_ref(), &request.bot_id, wake);
        }

        self.build_google_setup_snapshot(&request.bot_id, Some(run))
            .await
    }

    /// Stops an active Google setup run cleanly and notifies the Bot Coordinator to halt browser actions.
    pub async fn google_setup_stop(
        &self,
        request: GoogleSetupStopRequest,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let Some(mut run) = self.load_google_setup_run(&request.bot_id).await? else {
            return self.build_google_setup_snapshot(&request.bot_id, None).await;
        };
        if let Some(expected_id) = request.run_id.as_deref()
            && !expected_id.trim().is_empty()
            && run.id != expected_id.trim()
        {
            return self
                .build_google_setup_snapshot(&request.bot_id, Some(run))
                .await;
        }
        let now = Utc::now().to_rfc3339();
        run.state = GoogleSetupRunState::Cancelled;
        run.person_step = None;
        emit_card(&mut run, GoogleSetupCardKind::Progress, None, &now);
        bump_revision(&mut run, &now);
        self.save_google_setup_run(&run).await?;
        self.emit_google_setup_updated(&run);
        self.spawn_google_setup_bot_wake(
            run.origin.as_ref(),
            &request.bot_id,
            "[Google Setup] Owner clicked \"Stop setup\". Halt any Google Cloud browser actions immediately."
                .to_string(),
        );
        self.build_google_setup_snapshot(&request.bot_id, Some(run))
            .await
    }

    /// Imports a Google OAuth `client_secret_*.json` (from uploaded text or auto-scanned from `~/Downloads`),
    /// saves it strictly in Host Vault, updates the active setup run, and returns the updated snapshot.
    pub async fn google_setup_import_key(
        &self,
        request: GoogleSetupImportKeyRequest,
    ) -> BotResult<GoogleSetupImportKeyResponse> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let mut run = match self.load_google_setup_run(&request.bot_id).await? {
            Some(existing) => existing,
            None => new_google_setup_run(&request.bot_id, None, None, true, None),
        };

        let parsed_result: Result<(Option<String>, crate::google_setup_run::ParsedGoogleClientKey), String> =
            if let Some(raw_json) = request
                .json_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                parse_google_client_json(raw_json).map(|key| (None, key))
            } else if request.scan_downloads.unwrap_or(true) {
                let since = DateTime::parse_from_rfc3339(&run.created_at)
                    .ok()
                    .map(|dt| dt.with_timezone(&Utc));
                match user_downloads_dir().and_then(|dir| {
                    find_downloaded_google_client_key(&dir, since, run.project_id.as_deref())
                }) {
                    Some((path, key)) => Ok((
                        path.file_name()
                            .and_then(|n| n.to_str())
                            .map(ToOwned::to_owned),
                        key,
                    )),
                    None => Err(
                        "No recent Google OAuth client_secret_*.json file found in Downloads."
                            .to_string(),
                    ),
                }
            } else {
                Err("Please select a Google OAuth client_secret_*.json file.".to_string())
            };

        match parsed_result {
            Ok((source_file, key)) => {
                save_host_google_client(&self.vault, &key).await?;
                let from_path_shortcut = !run.answers.contains_key("path")
                    || run
                        .answers
                        .get("path")
                        .and_then(|a| a.values.first())
                        .is_some_and(|v| v == "import");
                let outcome = apply_imported_client_key(&mut run, &key, from_path_shortcut);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                if let Some(wake) = outcome.bot_wake_message {
                    self.spawn_google_setup_bot_wake(run.origin.as_ref(), &request.bot_id, wake);
                }
                let snapshot = self
                    .build_google_setup_snapshot(&request.bot_id, Some(run))
                    .await?;
                Ok(GoogleSetupImportKeyResponse {
                    imported: true,
                    client_id: Some(key.client_id),
                    project_id: key.project_id,
                    source_file,
                    error: None,
                    snapshot,
                })
            }
            Err(err_msg) => {
                let now = Utc::now().to_rfc3339();
                run.key_missed = true;
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(&request.bot_id, Some(run))
                    .await?;
                Ok(GoogleSetupImportKeyResponse {
                    imported: false,
                    client_id: None,
                    project_id: None,
                    source_file: None,
                    error: Some(err_msg),
                    snapshot,
                })
            }
        }
    }

    /// Starts the local loopback Google OAuth 2.0 flow using the Host Vault Google client key
    /// and optional `login_hint` so the user clicks a single "Sign in with Google" button.
    pub async fn google_setup_start_oauth(
        &self,
        request: GoogleSetupStartOAuthRequest,
    ) -> BotResult<ConnectorOAuthStartResponse> {
        let _ = self.homes.get_bot(&request.bot_id).await?;
        let client = load_host_google_client(&self.vault)
            .await?
            .ok_or_else(|| {
                BotError::InvalidInput(
                    "No Google OAuth client key is saved yet. Import or create a Desktop App OAuth key first."
                        .to_string(),
                )
            })?;

        let run = self.load_google_setup_run(&request.bot_id).await?;
        let selected_services = request
            .services
            .filter(|s| !s.is_empty())
            .or_else(|| {
                run.as_ref()
                    .map(|r| r.services.clone())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| vec!["gmail".to_string()]);
        let login_hint = request
            .login_hint
            .filter(|s| !s.trim().is_empty())
            .or_else(|| run.as_ref().and_then(|r| r.account.clone()));
        let offer_id = request
            .offer_id
            .or_else(|| run.as_ref().and_then(|r| r.offer_id.clone()));

        self.connector_oauth
            .start_oauth_with_hint(
                ConnectorOAuthStartRequest {
                    bot_id: request.bot_id,
                    provider: "google".to_string(),
                    client_id: client.client_id,
                    client_secret: Some(client.client_secret),
                    selected_services,
                    offer_id,
                    inheritable_by_workers: Some(false),
                    custom_redirect_uri: None,
                },
                login_hint.as_deref(),
            )
            .await
    }

    /// Probes live Google REST endpoints for every selected service (+ Contacts), updates
    /// the active `GoogleSetupRun` readiness & blocker state, and promotes to `Done` when ready.
    pub async fn google_setup_check_readiness(
        &self,
        bot_id: &str,
    ) -> BotResult<GoogleSetupSnapshot> {
        let _ = self.homes.get_bot(bot_id).await?;
        let Some(mut run) = self.load_google_setup_run(bot_id).await? else {
            return self.build_google_setup_snapshot(bot_id, None).await;
        };

        let (_, bot_connected_email, _, bot_account_id) =
            self.resolve_google_connection_info(bot_id).await;
        let Some(account_id) = bot_account_id else {
            return self
                .build_google_setup_snapshot(bot_id, Some(run))
                .await;
        };

        let (readiness, key_gone_error) = match resolve_valid_provider_credentials(
            &self.pool,
            &self.vault,
            self.connector_oauth.http_client(),
            &account_id,
        )
        .await
        {
            Ok(creds) => {
                let probes = probe_google_services_readiness(
                    self.connector_oauth.http_client(),
                    &creds,
                    &run.services,
                    run.project_id.as_deref(),
                )
                .await;
                (probes, None)
            }
            Err(err) => {
                let lower = err.to_ascii_lowercase();
                if lower.contains("invalid_client")
                    || lower.contains("deleted_client")
                    || lower.contains("oauth client was not found")
                {
                    (Vec::new(), Some(err))
                } else {
                    let services = if run.services.is_empty() {
                        vec!["gmail".to_string()]
                    } else {
                        run.services.clone()
                    };
                    let probes = services
                        .into_iter()
                        .map(|service| api_types::bot_v2::GoogleServiceReadiness {
                            service,
                            state: api_types::bot_v2::GoogleServiceReadinessState::SignedOut,
                            detail: Some(err.clone()),
                            enable_url: None,
                        })
                        .collect();
                    (probes, None)
                }
            }
        };

        let signed_in_email = bot_connected_email.or_else(|| run.connected_email.clone());
        let outcome = apply_readiness_outcome(
            &mut run,
            signed_in_email,
            readiness,
            key_gone_error,
        );
        if outcome.should_dismiss_offer
            && let Some(offer_id) = run.offer_id.clone()
        {
            let _ = self.remove_connector_offer(bot_id, &offer_id).await;
        }
        self.save_google_setup_run(&run).await?;
        self.emit_google_setup_updated(&run);
        if let Some(wake) = outcome.bot_wake_message {
            self.spawn_google_setup_bot_wake(run.origin.as_ref(), bot_id, wake);
        }
        self.build_google_setup_snapshot(bot_id, Some(run)).await
    }

    /// Invoked automatically by `ConnectorOAuthManager` when a Google OAuth loopback callback settles.
    pub async fn on_google_oauth_completed(
        &self,
        bot_id: &str,
        result: Result<(String, Vec<String>), String>,
    ) {
        let Ok(Some(mut run)) = self.load_google_setup_run(bot_id).await else {
            self.emit_event(BotHostEvent::BotChanged {
                bot_id: bot_id.to_string(),
            });
            return;
        };

        match result {
            Ok((email, services)) => {
                let now = Utc::now().to_rfc3339();
                run.connected_email = Some(email);
                if run.services.is_empty() && !services.is_empty() {
                    run.services = normalize_google_services(&services);
                }
                run.last_error = None;
                bump_revision(&mut run, &now);
                let _ = self.save_google_setup_run(&run).await;
                let _ = self.google_setup_check_readiness(bot_id).await;
            }
            Err(err) => {
                let now = Utc::now().to_rfc3339();
                run.last_error = Some(err);
                if let Some(connect) = step_entry_mut(&mut run, GoogleSetupStep::Connect) {
                    connect.status = GoogleSetupStepStatus::NeedsUser;
                }
                emit_card(&mut run, GoogleSetupCardKind::Connect, None, &now);
                bump_revision(&mut run, &now);
                let _ = self.save_google_setup_run(&run).await;
                self.emit_google_setup_updated(&run);
            }
        }
    }

    /// Executes the Coordinator MCP tool `google_setup_control` (`show|start|step|need_user|set|done|fail`).
    pub async fn google_setup_bot_control(
        &self,
        bot_id: &str,
        origin: Option<BotInteractionOrigin>,
        args: &Value,
    ) -> BotResult<Value> {
        let action = args
            .get("action")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| BotError::InvalidInput("`action` is required".to_string()))?;

        let caller_group_id = origin
            .as_ref()
            .and_then(|o| o.effective_group_id())
            .map(ToOwned::to_owned);
        let ensure_run_scope = |run: &GoogleSetupRunRecord| -> BotResult<()> {
            if origin.is_some() {
                let run_group = run.origin.as_ref().and_then(|o| o.effective_group_id());
                if run_group != caller_group_id.as_deref() {
                    return Err(BotError::InvalidInput(
                        "Active Google setup run belongs to a different room; call `google_setup_control(action='start')` in this room first."
                            .to_string(),
                    ));
                }
            }
            Ok(())
        };
        match action.as_str() {
            "show" => {
                let snapshot = self
                    .google_setup_get_for_scope(bot_id, caller_group_id.as_deref())
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "show",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "start" => {
                let new_app = args.get("newApp").and_then(Value::as_bool);
                let services = args.get("services").and_then(Value::as_array).map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect::<Vec<_>>()
                });
                let snapshot = self
                    .google_setup_start(GoogleSetupStartRequest {
                        bot_id: bot_id.to_string(),
                        offer_id: None,
                        new_app,
                        services,
                        origin,
                    })
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "start",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "step" => {
                let mut run = self.load_google_setup_run(bot_id).await?.ok_or_else(|| {
                    BotError::InvalidInput(
                        "No active Google setup run. Call `google_setup_control(action='start')` or wait for the owner to click Connect Google."
                            .to_string(),
                    )
                })?;
                ensure_run_scope(&run)?;
                let step_raw = args
                    .get("step")
                    .and_then(Value::as_str)
                    .ok_or_else(|| BotError::InvalidInput("`step` is required for action='step'".to_string()))?;
                let step = GoogleSetupStep::from_str(step_raw).map_err(BotError::InvalidInput)?;
                let status_raw = args
                    .get("status")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .ok_or_else(|| {
                        BotError::InvalidInput("`status` is required for action='step'".to_string())
                    })?;
                let note = args
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let by = match args
                    .get("by")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    Some("owner") => GoogleSetupActor::Owner,
                    _ => GoogleSetupActor::Bot,
                };
                let now = Utc::now().to_rfc3339();

                // Auto-import downloaded client_secret_*.json when marking `client` done.
                if step == GoogleSetupStep::Client && status_raw == "done" && !run.has_client_key {
                    let since = DateTime::parse_from_rfc3339(&run.created_at)
                        .ok()
                        .map(|dt| dt.with_timezone(&Utc));
                    let scanned = user_downloads_dir().and_then(|dir| {
                        find_downloaded_google_client_key(&dir, since, run.project_id.as_deref())
                    });
                    if let Some((path, key)) = scanned {
                        save_host_google_client(&self.vault, &key).await?;
                        let _ = apply_imported_client_key(&mut run, &key, false);
                        self.save_google_setup_run(&run).await?;
                        self.emit_google_setup_updated(&run);
                        let snapshot = self
                            .build_google_setup_snapshot(bot_id, Some(run))
                            .await?;
                        let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                        return Ok(json!({
                            "ok": true,
                            "action": "step",
                            "importedClientKey": true,
                            "sourceFile": path.file_name().and_then(|n| n.to_str()),
                            "snapshot": snapshot,
                            "nextUrls": next_urls,
                            "note": "Downloaded OAuth client JSON was automatically imported into Host Vault and the Step 3 Sign-in card is now displayed."
                        }));
                    } else {
                        run.key_missed = true;
                        if let Some(entry) = step_entry_mut(&mut run, GoogleSetupStep::Client) {
                            entry.status = GoogleSetupStepStatus::NeedsUser;
                            entry.note = Some(
                                "Could not find downloaded client_secret_*.json in Downloads. Please click \"Import key file\" on the card."
                                    .to_string(),
                            );
                        }
                        emit_card(&mut run, GoogleSetupCardKind::Step, Some(GoogleSetupStep::Client), &now);
                        bump_revision(&mut run, &now);
                        self.save_google_setup_run(&run).await?;
                        self.emit_google_setup_updated(&run);
                        let snapshot = self
                            .build_google_setup_snapshot(bot_id, Some(run))
                            .await?;
                        let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                        return Ok(json!({
                            "ok": false,
                            "action": "step",
                            "importedClientKey": false,
                            "snapshot": snapshot,
                            "nextUrls": next_urls,
                            "note": "No downloaded client_secret_*.json found in ~/Downloads yet. Do NOT read or snapshot the secret modal; ask the owner to download the JSON or click \"Import key file\" on the card."
                        }));
                    }
                }

                let new_status = match status_raw.as_str() {
                    "active" => GoogleSetupStepStatus::Active,
                    "done" => GoogleSetupStepStatus::Done,
                    "skipped" => GoogleSetupStepStatus::Skipped,
                    "failed" => GoogleSetupStepStatus::Failed,
                    other => {
                        return Err(BotError::InvalidInput(format!(
                            "invalid step status `{other}` (expected active|done|skipped|failed)"
                        )));
                    }
                };
                if let Some(entry) = step_entry_mut(&mut run, step) {
                    entry.status = new_status;
                    entry.note = note;
                    if matches!(new_status, GoogleSetupStepStatus::Done | GoogleSetupStepStatus::Skipped) {
                        entry.by = Some(by);
                        entry.at = Some(now.clone());
                    }
                }
                if run.person_step == Some(step)
                    && matches!(new_status, GoogleSetupStepStatus::Done | GoogleSetupStepStatus::Skipped)
                {
                    run.person_step = None;
                }
                if matches!(new_status, GoogleSetupStepStatus::Done | GoogleSetupStepStatus::Skipped)
                    && step != GoogleSetupStep::Connect
                {
                    advance_to_next_step(&mut run, &now);
                }
                emit_card(&mut run, GoogleSetupCardKind::Progress, None, &now);
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(bot_id, Some(run))
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "step",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "need_user" => {
                let mut run = self.load_google_setup_run(bot_id).await?.ok_or_else(|| {
                    BotError::InvalidInput("No active Google setup run.".to_string())
                })?;
                ensure_run_scope(&run)?;
                let step_raw = args
                    .get("step")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        BotError::InvalidInput("`step` is required for action='need_user'".to_string())
                    })?;
                let step = GoogleSetupStep::from_str(step_raw).map_err(BotError::InvalidInput)?;
                let note = args
                    .get("note")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let now = Utc::now().to_rfc3339();
                run.person_step = Some(step);
                if let Some(entry) = step_entry_mut(&mut run, step) {
                    entry.status = GoogleSetupStepStatus::NeedsUser;
                    if note.is_some() {
                        entry.note = note;
                    }
                }
                emit_card(&mut run, GoogleSetupCardKind::Step, Some(step), &now);
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(bot_id, Some(run))
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "need_user",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "set" => {
                let mut run = self.load_google_setup_run(bot_id).await?.ok_or_else(|| {
                    BotError::InvalidInput("No active Google setup run.".to_string())
                })?;
                ensure_run_scope(&run)?;
                let now = Utc::now().to_rfc3339();
                if let Some(mode_raw) = args.get("mode").and_then(Value::as_str) {
                    run.mode = GoogleSetupMode::from_str(mode_raw).map_err(BotError::InvalidInput)?;
                }
                if let Some(account_raw) = args
                    .get("account")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    run.account = Some(account_raw.to_string());
                    if args.get("kind").is_none() {
                        let inferred = infer_account_kind(account_raw);
                        apply_account_kind(&mut run, inferred, &now);
                    }
                }
                if let Some(kind_raw) = args.get("kind").and_then(Value::as_str) {
                    let kind = match kind_raw.trim().to_ascii_lowercase().as_str() {
                        "personal" => GoogleAccountKind::Personal,
                        "work" => GoogleAccountKind::Work,
                        other => {
                            return Err(BotError::InvalidInput(format!(
                                "invalid account kind `{other}` (expected personal|work)"
                            )));
                        }
                    };
                    apply_account_kind(&mut run, kind, &now);
                }
                if let Some(accounts_arr) = args.get("accounts").and_then(Value::as_array) {
                    let parsed: Vec<GoogleSetupAccountOption> = accounts_arr
                        .iter()
                        .filter_map(|item| {
                            let email = item
                                .get("email")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())?
                                .to_string();
                            let kind = item
                                .get("kind")
                                .and_then(Value::as_str)
                                .and_then(|k| match k.trim().to_ascii_lowercase().as_str() {
                                    "personal" => Some(GoogleAccountKind::Personal),
                                    "work" => Some(GoogleAccountKind::Work),
                                    _ => None,
                                })
                                .or_else(|| Some(infer_account_kind(&email)));
                            Some(GoogleSetupAccountOption { email, kind })
                        })
                        .collect();
                    if !parsed.is_empty() {
                        run.accounts = parsed;
                        if run.accounts.len() >= 2 && run.account.is_none() {
                            emit_card(&mut run, GoogleSetupCardKind::Account, None, &now);
                        }
                    }
                }
                if let Some(services_arr) = args.get("services").and_then(Value::as_array) {
                    let raw_services: Vec<String> = services_arr
                        .iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect();
                    if !raw_services.is_empty() {
                        run.services = normalize_google_services(&raw_services);
                    }
                }
                if let Some(project_id) = args
                    .get("projectId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    run.project_id = Some(project_id.to_string());
                }
                if let Some(page_id) = args
                    .get("browserPageId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    run.browser_page_id = Some(page_id.to_string());
                }
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(bot_id, Some(run))
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "set",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            "done" => {
                let snapshot = self.google_setup_check_readiness(bot_id).await?;
                let is_done = snapshot
                    .run
                    .as_ref()
                    .is_some_and(|r| r.state == GoogleSetupRunState::Done);
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": is_done,
                    "action": "done",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                    "note": if is_done {
                        "Google readiness check passed. The Connected card is now shown."
                    } else {
                        "Google is not ready yet; inspect `snapshot.blocker` and help the owner resolve it."
                    }
                }))
            }
            "fail" => {
                let mut run = self.load_google_setup_run(bot_id).await?.ok_or_else(|| {
                    BotError::InvalidInput("No active Google setup run.".to_string())
                })?;
                ensure_run_scope(&run)?;
                let reason = args
                    .get("reason")
                    .or_else(|| args.get("note"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Setup paused due to an error.")
                    .to_string();
                let now = Utc::now().to_rfc3339();
                run.state = GoogleSetupRunState::Failed;
                run.last_error = Some(reason.clone());
                run.person_step = None;
                if let Some(active) = current_active_step(&run)
                    && let Some(entry) = step_entry_mut(&mut run, active)
                {
                    entry.status = GoogleSetupStepStatus::Failed;
                    entry.note = Some(reason);
                }
                emit_card(&mut run, GoogleSetupCardKind::Progress, None, &now);
                bump_revision(&mut run, &now);
                self.save_google_setup_run(&run).await?;
                self.emit_google_setup_updated(&run);
                let snapshot = self
                    .build_google_setup_snapshot(bot_id, Some(run))
                    .await?;
                let next_urls = Self::google_setup_next_urls(snapshot.run.as_ref());
                Ok(json!({
                    "ok": true,
                    "action": "fail",
                    "snapshot": snapshot,
                    "nextUrls": next_urls,
                }))
            }
            other => Err(BotError::InvalidInput(format!(
                "unsupported google_setup_control action `{other}` (expected show|start|step|need_user|set|done|fail)"
            ))),
        }
    }

}
