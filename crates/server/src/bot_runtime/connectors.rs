use super::*;

impl BotRuntime {
    /// Deletes all polymorphic `bot_connector_bindings` owned by a Bot or GroupSpace.
    pub async fn cleanup_owner_connector_bindings(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> BotResult<usize> {
        let bindings = BotConnectorBindingDb::list_by_owner(&self.pool, owner_kind, owner_id)
            .await
            .map_err(BotError::from)?;
        let mut deleted = 0usize;
        for binding in bindings {
            if BotConnectorBindingDb::delete_by_owner_and_binding_id(
                &self.pool,
                owner_kind,
                owner_id,
                &binding.binding_id,
            )
            .await
            .map_err(BotError::from)?
            {
                self.evict_connector_binding_stdio(&binding.binding_id)
                    .await;
                deleted += 1;
            }
        }
        if deleted > 0 {
            self.emit_event(BotHostEvent::BotConnectorBindingsChanged {
                owner_kind,
                owner_id: owner_id.to_string(),
            });
        }
        Ok(deleted)
    }

    /// Cascade-deletes all Pulse rules targeting a deleted Bot (both built-in automations
    /// and user-created rules referencing `bot_id`), returning deleted rule IDs so the caller
    /// can disarm any active Pulse SLAs.
    pub async fn cleanup_bot_pulse_rules(&self, bot_id: &str) -> BotResult<Vec<String>> {
        db::models::pulse::ensure_pulse_schema(&self.pool)
            .await
            .map_err(|err| BotError::Internal(err.into()))?;
        let store = db::models::pulse::SqlitePulseStore::new(self.pool.clone());
        let rules = store
            .list_rules(None)
            .await
            .map_err(|err| BotError::Internal(err.into()))?;
        let mut deleted_ids = Vec::new();
        for rule in rules {
            if pulse_rule_targets_bot(&rule, bot_id)
                && store
                    .delete_rule(&rule.id)
                    .await
                    .map_err(|err| BotError::Internal(err.into()))?
            {
                deleted_ids.push(rule.id);
            }
        }
        Ok(deleted_ids)
    }

    /// Cascade-deletes all Pulse rules targeting a deleted Group (`PulseTargetSpec::Group`
    /// with `space_id == group_id`), returning deleted rule IDs so the caller can disarm SLAs.
    pub async fn cleanup_group_pulse_rules(&self, group_id: &str) -> BotResult<Vec<String>> {
        db::models::pulse::ensure_pulse_schema(&self.pool)
            .await
            .map_err(|err| BotError::Internal(err.into()))?;
        let store = db::models::pulse::SqlitePulseStore::new(self.pool.clone());
        let rules = store
            .list_rules(None)
            .await
            .map_err(|err| BotError::Internal(err.into()))?;
        let mut deleted_ids = Vec::new();
        for rule in rules {
            if pulse_rule_targets_group(&rule, group_id)
                && store
                    .delete_rule(&rule.id)
                    .await
                    .map_err(|err| BotError::Internal(err.into()))?
            {
                deleted_ids.push(rule.id);
            }
        }
        Ok(deleted_ids)
    }

    /// Persists an inline [`BotConnectorOfferRecord`] for `offer.bot_id` in `bot_v2_migration_state`
    /// under key `connector_offers:{bot_id}` so it survives reloads and can be listed via
    /// `bot_v2.connector_offers_list` and accepted/dismissed via `bot_v2.connector_offer_decide`.
    pub async fn persist_connector_offer(
        &self,
        mut offer: BotConnectorOfferRecord,
    ) -> BotResult<BotConnectorOfferRecord> {
        let _ = self.homes.get_bot(&offer.bot_id).await?;
        let candidate_provider = offer
            .provider
            .as_deref()
            .or(offer.suggested_binding_id.as_deref())
            .unwrap_or(&offer.name);
        let mut guided_provider: Option<BuiltinConnectorProvider> = None;
        if offer.connector_kind == ConnectorBindingKind::McpServer
            && let Some(builtin) = BuiltinConnectorProvider::parse(candidate_provider)
            && !offer
                .suggested_config
                .as_ref()
                .is_some_and(mcp_config_has_transport)
            && let Ok(redirect_uri) = self.connector_oauth.ensure_redirect_uri().await
        {
            guided_provider = Some(builtin);
            let mut map = match offer.suggested_config.take() {
                Some(Value::Object(existing)) => existing,
                _ => serde_json::Map::new(),
            };
            map.insert("guidedWizard".to_string(), Value::Bool(true));
            map.insert(
                "provider".to_string(),
                Value::String(builtin.as_str().to_string()),
            );
            map.insert("redirectUri".to_string(), Value::String(redirect_uri));
            offer.suggested_config = Some(Value::Object(map));
            if offer.provider.is_none() {
                offer.provider = Some(builtin.as_str().to_string());
            }
        }
        let incoming_group_id = offer
            .origin
            .as_ref()
            .and_then(|o| o.effective_group_id())
            .map(ToOwned::to_owned);
        let mut offers = self.list_connector_offers(&offer.bot_id).await?;
        offers.retain(|existing| {
            if existing.offer_id == offer.offer_id {
                return false;
            }
            if let Some(target_provider) = guided_provider {
                let same_provider = existing
                    .provider
                    .as_deref()
                    .and_then(BuiltinConnectorProvider::parse)
                    == Some(target_provider);
                let is_guided = existing
                    .suggested_config
                    .as_ref()
                    .and_then(|c| c.get("guidedWizard"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let same_room = existing
                    .origin
                    .as_ref()
                    .and_then(|o| o.effective_group_id())
                    == incoming_group_id.as_deref();
                if same_provider && is_guided && same_room {
                    return false;
                }
            }
            true
        });
        offers.push(offer.clone());
        self.save_connector_offers(&offer.bot_id, &offers).await?;
        Ok(offer)
    }

    /// Removes a pending connector offer after OAuth / direct token completion and returns the
    /// removed record (if any) so callers can route completion wakes back to `offer.origin`.
    pub async fn remove_connector_offer(
        &self,
        bot_id: &str,
        offer_id: &str,
    ) -> BotResult<Option<BotConnectorOfferRecord>> {
        let trimmed_offer_id = offer_id.trim();
        if trimmed_offer_id.is_empty() {
            return Ok(None);
        }
        let mut offers = self.list_connector_offers(bot_id).await?;
        let removed = offers
            .iter()
            .find(|existing| existing.offer_id == trimmed_offer_id)
            .cloned();
        let removed_group_id = removed
            .as_ref()
            .and_then(|existing| existing.origin.as_ref())
            .and_then(|o| o.effective_group_id())
            .map(ToOwned::to_owned);
        let before = offers.len();
        offers.retain(|existing| existing.offer_id != trimmed_offer_id);
        if offers.len() != before {
            self.save_connector_offers(bot_id, &offers).await?;
            self.emit_event(BotHostEvent::BotChanged {
                bot_id: bot_id.to_string(),
            });
            if let Some(group_id) = removed_group_id {
                self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
            }
        }
        Ok(removed)
    }

    /// Probes local Host readiness for an Orca-aligned zero-secret connector flow
    /// (`github`, `linear`, `slack`).
    pub async fn connector_provider_probe(
        &self,
        bot_id: &str,
        provider: &str,
    ) -> BotResult<ConnectorProviderProbeResponse> {
        let _ = self.homes.get_bot(bot_id).await?;
        crate::connector_quick_connect::probe_provider(
            &self.connector_oauth,
            &self.vault,
            bot_id,
            provider,
        )
        .await
    }

    /// Executes an Orca-aligned zero-secret quick-connect action for `github`, `linear`, or `slack`.
    pub async fn connector_quick_connect(
        &self,
        request: ConnectorQuickConnectRequest,
    ) -> BotResult<ConnectorQuickConnectResponse> {
        let bot = self.homes.get_bot(&request.bot_id).await?;
        let response = crate::connector_quick_connect::quick_connect(
            &self.connector_oauth,
            &self.vault,
            &bot.name,
            request,
        )
        .await?;
        if let Some(binding) = &response.binding {
            self.evict_connector_binding_stdio(&binding.binding_id).await;
            self.emit_event(BotHostEvent::BotChanged {
                bot_id: bot.id.clone(),
            });
        }
        Ok(response)
    }

    /// Starts the Orca-style 3-step guided setup wizard for a built-in provider (`google`, `slack`,
    /// `linear`, `github`), pre-warming the local loopback OAuth callback server and persisting
    /// an inline chat offer card for `bot_id`.
    pub async fn start_guided_connector_setup(
        &self,
        bot_id: &str,
        provider_raw: &str,
        reason: Option<&str>,
        origin: Option<BotInteractionOrigin>,
    ) -> BotResult<ConnectorSetupStartResponse> {
        let _ = self.homes.get_bot(bot_id).await?;
        let provider = BuiltinConnectorProvider::parse(provider_raw).ok_or_else(|| {
            BotError::InvalidInput(format!(
                "unsupported guided connector provider `{provider_raw}` (supported: google, slack, linear, github)"
            ))
        })?;
        let redirect_uri = self.connector_oauth.ensure_redirect_uri().await?;
        let offer_id = Uuid::new_v4().to_string();
        let summary = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("Connect {} to this assistant", provider.display_name()));

        let resolved_origin =
            origin.unwrap_or_else(|| BotInteractionOrigin::bot_dm(bot_id.to_string(), None));
        let origin_group_id = resolved_origin
            .effective_group_id()
            .map(ToOwned::to_owned);

        let offer_record = BotConnectorOfferRecord {
            offer_id: offer_id.clone(),
            bot_id: bot_id.to_string(),
            connector_kind: ConnectorBindingKind::McpServer,
            name: provider.display_name().to_string(),
            summary: summary.clone(),
            suggested_config: Some(json!({
                "guidedWizard": true,
                "provider": provider.as_str(),
                "redirectUri": redirect_uri.clone(),
            })),
            created_at: Utc::now().to_rfc3339(),
            provider: Some(provider.as_str().to_string()),
            suggested_binding_id: Some(provider.as_str().to_string()),
            suggested_account_id: None,
            suggested_allowed_tools: vec!["*".to_string()],
            inheritable_by_workers: false,
            origin: Some(resolved_origin.clone()),
        };

        // Persist and replace any stale pending guided wizard offer for the same provider and room.
        let offer_record = self.persist_connector_offer(offer_record).await?;

        self.emit_event(BotHostEvent::BotConnectorOfferEmitted {
            offer: BotConnectorOffer {
                offer_id,
                bot_id: bot_id.to_string(),
                provider: provider.as_str().to_string(),
                connector_kind: ConnectorBindingKind::McpServer,
                suggested_binding_id: provider.as_str().to_string(),
                reason: summary,
                suggested_account_id: None,
                suggested_allowed_tools: vec!["*".to_string()],
                inheritable_by_workers: false,
                origin: Some(resolved_origin),
            },
            group_id: origin_group_id.clone(),
        });
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot_id.to_string(),
        });
        if let Some(group_id) = origin_group_id {
            self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
        }

        Ok(ConnectorSetupStartResponse {
            offer: offer_record,
            redirect_uri,
        })
    }

    /// Lists pending persisted connector offers scoped to a room (`group_id = None` returns 1v1 DM
    /// and legacy unscoped offers; `group_id = Some(gid)` returns only offers originating in `gid`).
    pub async fn list_connector_offers_for_scope(
        &self,
        bot_id: &str,
        group_id: Option<&str>,
    ) -> BotResult<Vec<BotConnectorOfferRecord>> {
        let target_group = group_id.map(str::trim).filter(|g| !g.is_empty());
        let offers = self.list_connector_offers(bot_id).await?;
        Ok(offers
            .into_iter()
            .filter(|offer| {
                let offer_group = offer.origin.as_ref().and_then(|o| o.effective_group_id());
                match target_group {
                    Some(gid) => offer_group == Some(gid),
                    None => offer_group.is_none(),
                }
            })
            .collect())
    }

    /// Lists all pending persisted connector offers for `bot_id`.
    pub async fn list_connector_offers(
        &self,
        bot_id: &str,
    ) -> BotResult<Vec<BotConnectorOfferRecord>> {
        let _ = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let key = format!("{CONNECTOR_OFFERS_KEY_PREFIX}{bot_id}");
        let Some(mapping) = get_migration_mapping(&self.pool, MigrationEntityKind::Run, &key)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        else {
            return Ok(Vec::new());
        };
        let offers = mapping
            .metadata_json
            .get("offers")
            .cloned()
            .and_then(|val| serde_json::from_value::<Vec<BotConnectorOfferRecord>>(val).ok())
            .unwrap_or_default();
        Ok(offers)
    }

    pub(super) async fn save_connector_offers(
        &self,
        bot_id: &str,
        offers: &[BotConnectorOfferRecord],
    ) -> BotResult<()> {
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let key = format!("{CONNECTOR_OFFERS_KEY_PREFIX}{bot_id}");
        let metadata = json!({
            "kind": "bot_connector_offers",
            "offers": offers,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &key,
            bot_id,
            None,
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        Ok(())
    }


    /// Accepts or dismisses a persisted [`BotConnectorOfferRecord`].
    ///
    /// - On `dismiss`: removes the offer from persisted storage without creating a binding.
    /// - On `accept`: merges optional `endpoint_url`, `account_id`, and `config_json` overrides
    ///   with `offer.suggested_config`, validates that `mcp_server` offers have a valid HTTP
    ///   endpoint or stdio `command` (never silently creating a broken MCP binding), upserts the
    ///   connector binding, and removes the decided offer from persisted storage.
    #[allow(clippy::too_many_arguments)]
    pub async fn decide_connector_offer(
        &self,
        bot_id: &str,
        offer_id: &str,
        decision: &str,
        binding_id_override: Option<&str>,
        connector_kind_override: Option<ConnectorBindingKind>,
        account_id_override: Option<String>,
        endpoint_url_override: Option<String>,
        config_json_override: Option<Value>,
        allowed_tools_override: Option<Vec<String>>,
        inheritable_override: Option<bool>,
    ) -> BotResult<BotConnectorOfferDecisionResult> {
        let trimmed_offer_id = offer_id.trim();
        if trimmed_offer_id.is_empty() {
            return Err(BotError::InvalidInput(
                "offer_id cannot be empty".to_string(),
            ));
        }

        let normalized_decision = match decision.trim().to_ascii_lowercase().as_str() {
            "accept" | "accepted" | "approve" => "accept",
            "dismiss" | "dismissed" | "reject" | "decline" => "dismiss",
            other => {
                return Err(BotError::InvalidInput(format!(
                    "invalid connector offer decision `{other}` (expected `accept` or `dismiss`)"
                )));
            }
        };

        let mut offers = self.list_connector_offers(bot_id).await?;
        let existing_idx = offers.iter().position(|o| o.offer_id == trimmed_offer_id);

        if normalized_decision == "dismiss" {
            if let Some(idx) = existing_idx {
                let removed = offers.remove(idx);
                self.save_connector_offers(bot_id, &offers).await?;
                self.emit_event(BotHostEvent::BotChanged {
                    bot_id: bot_id.to_string(),
                });
                if let Some(group_id) = removed
                    .origin
                    .as_ref()
                    .and_then(|o| o.effective_group_id())
                    .map(ToOwned::to_owned)
                {
                    self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
                }
            }
            return Ok(BotConnectorOfferDecisionResult {
                offer_id: trimmed_offer_id.to_string(),
                bot_id: bot_id.to_string(),
                decision: "dismiss".to_string(),
                binding: None,
                needs_configuration: false,
            });
        }

        let stored_offer = existing_idx.map(|idx| offers[idx].clone());
        if stored_offer.is_none()
            && (binding_id_override.is_none() || connector_kind_override.is_none())
        {
            return Err(BotError::NotFound(format!(
                "connector offer `{trimmed_offer_id}` for bot `{bot_id}`"
            )));
        }

        let connector_kind = connector_kind_override
            .or_else(|| stored_offer.as_ref().map(|o| o.connector_kind))
            .unwrap_or(ConnectorBindingKind::McpServer);

        let binding_id = binding_id_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                stored_offer
                    .as_ref()
                    .and_then(|o| o.suggested_binding_id.clone())
            })
            .or_else(|| stored_offer.as_ref().map(|o| o.name.clone()))
            .ok_or_else(|| {
                BotError::InvalidInput("binding_id is required to accept offer".to_string())
            })?;

        let account_id = account_id_override
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                stored_offer
                    .as_ref()
                    .and_then(|o| o.suggested_account_id.clone())
            });

        let allowed_tools = allowed_tools_override.unwrap_or_else(|| {
            stored_offer
                .as_ref()
                .map(|o| o.suggested_allowed_tools.clone())
                .unwrap_or_default()
        });
        let inheritable_by_workers = inheritable_override.unwrap_or_else(|| {
            stored_offer
                .as_ref()
                .map(|o| o.inheritable_by_workers)
                .unwrap_or(false)
        });

        let mut merged_config = match stored_offer
            .as_ref()
            .and_then(|o| o.suggested_config.clone())
        {
            Some(Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        let mut override_requests_stdio = false;
        if let Some(Value::Object(override_map)) = config_json_override {
            let override_has_endpoint = ["endpoint", "endpointUrl", "endpoint_url", "url"]
                .iter()
                .any(|key| {
                    override_map
                        .get(*key)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .is_some_and(|s| !s.is_empty())
                });
            let override_transport_is_stdio = override_map
                .get("transport")
                .or_else(|| override_map.get("type"))
                .and_then(Value::as_str)
                .map(|s| s.trim().eq_ignore_ascii_case("stdio"))
                .unwrap_or(false);
            let override_has_command = override_map
                .get("command")
                .or_else(|| override_map.get("stdio").and_then(|s| s.get("command")))
                .and_then(Value::as_str)
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            override_requests_stdio =
                (override_transport_is_stdio || override_has_command) && !override_has_endpoint;
            for (k, v) in override_map {
                merged_config.insert(k, v);
            }
        }
        if let Some(url) = endpoint_url_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            merged_config.insert("endpoint".to_string(), Value::String(url.to_string()));
            merged_config.insert("endpointUrl".to_string(), Value::String(url.to_string()));
            merged_config.remove("endpoint_url");
            merged_config.remove("url");
        } else if override_requests_stdio {
            for key in ["endpoint", "endpointUrl", "endpoint_url", "url"] {
                merged_config.remove(key);
            }
        } else {
            let existing_endpoint = merged_config
                .get("endpoint")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if existing_endpoint.is_none()
                && let Some(normalized_url) = ["endpointUrl", "endpoint_url", "url"]
                    .iter()
                    .find_map(|key| {
                        merged_config
                            .get(*key)
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
            {
                merged_config.insert("endpoint".to_string(), Value::String(normalized_url));
            }
        }
        merged_config.insert(
            "acceptedFromOfferId".to_string(),
            Value::String(trimmed_offer_id.to_string()),
        );

        let config_value = Value::Object(merged_config);

        if connector_kind == ConnectorBindingKind::McpServer
            && !mcp_config_has_transport(&config_value)
        {
            return Err(BotError::InvalidInput(format!(
                "cannot accept MCP server offer `{trimmed_offer_id}` without an `endpointUrl` or stdio `command`; provide transport configuration before enabling"
            )));
        }

        let binding = self
            .connectors
            .upsert_binding(UpsertConnectorBindingInput {
                owner_kind: ConnectorOwnerKind::Bot,
                owner_id: bot_id.to_string(),
                binding_id,
                connector_kind,
                account_id,
                config_json: config_value,
                allowed_tools,
                inheritable_by_workers,
                who_can_ask: None,
                enabled: true,
            })
            .await?;

        if let Some(idx) = existing_idx {
            offers.remove(idx);
            self.save_connector_offers(bot_id, &offers).await?;
        }
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot_id.to_string(),
        });
        if let Some(ref offer) = stored_offer {
            if let Some(group_id) = offer
                .origin
                .as_ref()
                .and_then(|o| o.effective_group_id())
                .map(ToOwned::to_owned)
            {
                self.emit_event(BotHostEvent::GroupSpaceChanged { group_id });
            }
            bot_reply_router::enqueue_connector_offer_accepted_wake(
                self,
                offer,
                &binding.binding_id,
            );
        }

        Ok(BotConnectorOfferDecisionResult {
            offer_id: trimmed_offer_id.to_string(),
            bot_id: bot_id.to_string(),
            decision: "accept".to_string(),
            binding: Some(binding),
            needs_configuration: false,
        })
    }

}
