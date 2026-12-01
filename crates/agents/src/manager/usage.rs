use super::*;

impl SessionControlState {
    pub(in crate::manager) fn merge_turn_usage(&mut self, incoming: &AgentUsage) {
        self.last_turn_usage = Some(crate::merge_agent_usage(
            self.last_turn_usage.clone(),
            incoming,
        ));
    }

    pub(in crate::manager) fn remember_context_window(&mut self, model: Option<&str>, window: u64) {
        if window == 0 {
            return;
        }
        if let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) {
            self.model_context_windows
                .insert(model.to_string(), window);
        }
    }

    pub(in crate::manager) fn resolve_context_window(&self, model: Option<&str>) -> Option<u64> {
        let model = model.map(str::trim).filter(|m| !m.is_empty())?;
        self.model_context_windows
            .get(model)
            .copied()
            .filter(|w| *w > 0)
            .or_else(|| grok_usage::context_window_hint_for_model(model))
    }

    /// Backfill model id, known model context window, and estimated context
    /// occupancy when an ACP agent only emits end-turn spend without an
    /// authoritative `UsageUpdate`.
    pub(in crate::manager) fn enrich_usage(&mut self, usage: &mut AgentUsage) {
        if let Some(model) = usage.model.clone() {
            self.last_model_id = Some(model);
        } else {
            usage.model = current_grok_model_id(&self.config_options)
                .or_else(|| self.last_model_id.clone());
        }
        if let Some(window) = usage.limit.filter(|limit| *limit > 0) {
            self.remember_context_window(usage.model.as_deref(), window);
        } else if let Some(window) = self.resolve_context_window(usage.model.as_deref()) {
            usage.limit = Some(window);
        }
        let has_prior_authoritative_context = self
            .last_turn_usage
            .as_ref()
            .is_some_and(|prev| prev.used > 0 && prev.context_estimated == Some(false));
        if usage.used == 0 && !has_prior_authoritative_context {
            let prompt_context = usage.input_tokens.unwrap_or(0)
                + usage.cache_read_tokens.unwrap_or(0)
                + usage.cache_write_tokens.unwrap_or(0);
            if prompt_context > 0 && usage.limit.is_some_and(|window| window > 0) {
                usage.used = prompt_context;
                if usage.context_estimated.is_none() {
                    usage.context_estimated = Some(true);
                }
            }
        }
    }
}

impl AcpClientBridge {
    /// Grok has no ACP `usage_update`. Occupancy (`_meta.totalTokens`) plus the
    /// model's window become a synthetic `AgentEvent::Usage` so the composer
    /// ring and per-turn token display have facts to show.
    pub(in crate::manager) async fn maybe_emit_grok_usage(
        &self,
        session_id: Option<AgentSessionId>,
        meta: Option<&serde_json::Map<String, serde_json::Value>>,
    ) {
        if self.agent_id.as_str() != "grok" {
            return;
        }
        let Some(used) = grok_usage::occupancy_from_meta(meta) else {
            return;
        };
        let Some(session_id) = session_id else {
            return;
        };
        let (model, wire, last) = {
            let controls = self.session_controls.read().await;
            let state = controls.get(&session_id);
            let model = state.and_then(|state| current_grok_model_id(&state.config_options));
            let wire = model.as_deref().and_then(|model_id| {
                state.and_then(|state| state.model_context_windows.get(model_id).copied())
            });
            (model, wire, state.and_then(|state| state.last_grok_usage))
        };
        let grok_home = grok_usage::grok_home_dir();
        let authoritative_window = wire.filter(|w| *w > 0).or_else(|| {
            model
                .as_deref()
                .zip(grok_home.as_deref())
                .and_then(|(m, home)| grok_usage::catalog_context_window(home, m))
        });
        let window = grok_usage::context_window_for_model(
            model.as_deref(),
            grok_home.as_deref(),
            wire,
        );
        let Some((used, size)) = grok_usage::live_usage_step(used, window, last) else {
            return;
        };
        let usage = {
            let mut controls = self.session_controls.write().await;
            let entry = controls.entry(session_id).or_default();
            entry.last_grok_usage = Some((used, size));
            let model = current_grok_model_id(&entry.config_options)
                .or_else(|| entry.last_model_id.clone());
            let usage = AgentUsage {
                used,
                limit: (size > 0).then_some(size),
                model,
                context_estimated: (size > 0).then_some(authoritative_window.is_none()),
                ..AgentUsage::default()
            };
            entry.merge_turn_usage(&usage);
            usage
        };
        send_manager_event(
            &self.event_tx,
            AgentConnectionManagerEvent {
                connection_id: self.connection_id,
                session_id: Some(session_id),
                prompt_id: None,
                event: AgentEvent::Usage { usage },
            },
        );
    }

    pub(in crate::manager) async fn emit_end_turn_usage(
        &self,
        session_id: Option<AgentSessionId>,
        mut usage: AgentUsage,
    ) {
        if let Some(session_id) = session_id {
            let mut controls = self.session_controls.write().await;
            let entry = controls.entry(session_id).or_default();
            entry.enrich_usage(&mut usage);
            entry.merge_turn_usage(&usage);
        }
        send_manager_event(
            &self.event_tx,
            AgentConnectionManagerEvent {
                connection_id: self.connection_id,
                session_id,
                prompt_id: None,
                event: AgentEvent::Usage { usage },
            },
        );
    }

    pub(in crate::manager) async fn usage_with_session_model(
        &self,
        session_id: Option<AgentSessionId>,
        mut usage: AgentUsage,
    ) -> AgentUsage {
        let Some(session_id) = session_id else {
            return usage;
        };
        let mut controls = self.session_controls.write().await;
        let entry = controls.entry(session_id).or_default();
        entry.enrich_usage(&mut usage);
        entry.merge_turn_usage(&usage);
        usage
    }
}

pub(in crate::manager) fn session_update_is_end_turn_usage(update: &SessionUpdate) -> bool {
    serde_json::to_value(update)
        .ok()
        .is_some_and(|raw| crate::usage_from_session_update(&raw).is_some())
}

pub(in crate::manager) fn agent_usage_from_end_turn(
    usage: &agent_client_protocol::schema::v1::Usage,
) -> AgentUsage {
    let value = serde_json::to_value(usage).unwrap_or(serde_json::Value::Null);
    crate::prompt_usage_from_value(&value).unwrap_or_else(|| AgentUsage {
        model: crate::model_id_from_meta(value.get("_meta")),
        ..AgentUsage::default()
    })
}

pub(in crate::manager) fn agent_usage_from_acp(
    update: agent_client_protocol::schema::v1::UsageUpdate,
) -> AgentUsage {
    let (cost_amount, cost_currency) = update
        .cost
        .map(|cost| (Some(cost.amount), Some(cost.currency)))
        .unwrap_or((None, None));
    let meta = update.meta.as_ref().and_then(|meta| {
        serde_json::to_value(meta)
            .ok()
            .and_then(|value| value.as_object().cloned())
    });
    let context_estimated = meta
        .as_ref()
        .and_then(|m| {
            m.get("estimated")
                .or_else(|| m.get("contextEstimated"))
                .or_else(|| m.get("context_estimated"))
                .and_then(serde_json::Value::as_bool)
        })
        .or_else(|| (update.size > 0).then_some(false));
    let context_categories = meta
        .as_ref()
        .and_then(|m| {
            m.get("contextCategories")
                .or_else(|| m.get("context_categories"))
                .or_else(|| m.get("categories"))
        })
        .map(crate::conversation::parse_context_categories)
        .unwrap_or_default();
    AgentUsage {
        used: update.used,
        limit: (update.size > 0).then_some(update.size),
        input_tokens: meta_u64(meta.as_ref(), &["input_tokens", "prompt_tokens"]),
        output_tokens: meta_u64(meta.as_ref(), &["output_tokens", "completion_tokens"]),
        cache_read_tokens: meta_u64(meta.as_ref(), &["cached_read_tokens", "cache_read_tokens"]),
        cache_write_tokens: meta_u64(
            meta.as_ref(),
            &[
                "cached_write_tokens",
                "cache_write_tokens",
                "cache_creation_input_tokens",
            ],
        ),
        cost_amount,
        cost_currency,
        model: meta.as_ref().and_then(|meta| {
            crate::model_id_from_meta(Some(&serde_json::Value::Object(meta.clone())))
        }),
        context_estimated,
        context_categories,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrich_usage_derives_estimated_context_from_acp_spend_and_model_window() {
        let mut state = SessionControlState::default();
        state
            .model_context_windows
            .insert("gemini-2.5-pro".into(), 1_048_576);
        state.last_model_id = Some("gemini-2.5-pro".into());

        let mut usage = AgentUsage {
            input_tokens: Some(40_000),
            output_tokens: Some(3_000),
            cache_read_tokens: Some(120_000),
            cache_write_tokens: Some(10_000),
            ..AgentUsage::default()
        };
        state.enrich_usage(&mut usage);

        assert_eq!(usage.model.as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(usage.limit, Some(1_048_576));
        assert_eq!(usage.used, 170_000);
        assert_eq!(usage.context_estimated, Some(true));
    }

    #[test]
    fn enrich_usage_advances_estimated_context_across_steps_without_clobbering_authoritative() {
        let mut state = SessionControlState::default();
        state.remember_context_window(Some("gemini-2.5-pro"), 1_048_576);
        state.last_model_id = Some("gemini-2.5-pro".into());

        // Step 1: spend-only estimate.
        let mut step1 = AgentUsage {
            input_tokens: Some(40_000),
            ..AgentUsage::default()
        };
        state.enrich_usage(&mut step1);
        state.merge_turn_usage(&step1);
        assert_eq!(step1.used, 40_000);
        assert_eq!(step1.context_estimated, Some(true));

        // Step 2: newer spend-only step should advance the estimate.
        let mut step2 = AgentUsage {
            input_tokens: Some(75_000),
            ..AgentUsage::default()
        };
        state.enrich_usage(&mut step2);
        state.merge_turn_usage(&step2);
        assert_eq!(step2.used, 75_000);
        assert_eq!(step2.context_estimated, Some(true));

        // Step 3: authoritative UsageUpdate arrives.
        let mut authoritative = AgentUsage {
            used: 60_000,
            limit: Some(1_048_576),
            context_estimated: Some(false),
            ..AgentUsage::default()
        };
        state.enrich_usage(&mut authoritative);
        state.merge_turn_usage(&authoritative);

        // Step 4: trailing spend-only end-turn usage must NOT override authoritative occupancy.
        let mut trailing_spend = AgentUsage {
            input_tokens: Some(90_000),
            ..AgentUsage::default()
        };
        state.enrich_usage(&mut trailing_spend);
        assert_eq!(trailing_spend.used, 0);
        assert_eq!(trailing_spend.context_estimated, None);
    }

    #[test]
    fn enrich_usage_preserves_authoritative_acp_occupancy() {
        let mut state = SessionControlState::default();
        state
            .model_context_windows
            .insert("claude-opus-4-6[1m]".into(), 1_000_000);

        let mut usage = AgentUsage {
            used: 447_400,
            limit: Some(1_000_000),
            model: Some("claude-opus-4-6[1m]".into()),
            context_estimated: Some(false),
            ..AgentUsage::default()
        };
        state.enrich_usage(&mut usage);

        assert_eq!(usage.used, 447_400);
        assert_eq!(usage.limit, Some(1_000_000));
        assert_eq!(usage.context_estimated, Some(false));
    }
}
