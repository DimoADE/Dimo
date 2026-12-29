use super::*;

pub(super) async fn handle_bot_item_create(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let title = required_non_empty_str(args, "title")?.to_string();
    let summary = args
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let priority = match optional_non_empty_str(args, "priority") {
        Some(raw) => BotItemPriority::from_str(raw).map_err(BotMcpToolError::InvalidInput)?,
        None => BotItemPriority::Normal,
    };
    let status = match optional_non_empty_str(args, "status") {
        Some(raw) => {
            let parsed = BotItemStatus::from_str(raw).map_err(BotMcpToolError::InvalidInput)?;
            if matches!(parsed, BotItemStatus::Done | BotItemStatus::Dismissed) {
                return Err(BotMcpToolError::InvalidInput(
                    "new BotItem cannot be created directly in terminal status".to_string(),
                ));
            }
            parsed
        }
        None => BotItemStatus::Open,
    };
    let source_kind = match optional_non_empty_str(args, "source_kind") {
        Some(raw) => BotItemSourceKind::from_str(raw).map_err(BotMcpToolError::InvalidInput)?,
        None => BotItemSourceKind::User,
    };

    let inherited_group_id = optional_non_empty_str(args, "group_id")
        .map(str::to_string)
        .or_else(|| {
            claims
                .origin
                .as_ref()
                .and_then(|o| o.effective_group_id())
                .map(str::to_string)
        });

    let item = ctx
        .items
        .create_item(CreateBotItemRequest {
            bot_id: claims.bot_id.clone(),
            group_id: inherited_group_id,
            parent_item_id: optional_non_empty_str(args, "parent_item_id").map(str::to_string),
            title,
            summary,
            status,
            priority,
            source_kind,
            source_ref: optional_non_empty_str(args, "source_ref").map(str::to_string),
            needs_you_reason: optional_non_empty_str(args, "needs_you_reason").map(str::to_string),
            needs_you_payload: args.get("needs_you_payload").cloned(),
            waiting_until: optional_non_empty_str(args, "waiting_until").map(str::to_string),
            waiting_event_topic: optional_non_empty_str(args, "waiting_event_topic")
                .map(str::to_string),
        })
        .await?;

    Ok(json!({ "item": item }))
}

pub(super) async fn handle_bot_item_update(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let item_id = required_non_empty_str(args, "item_id")?.to_string();
    let expected_version = args
        .get("expected_version")
        .and_then(Value::as_i64)
        .filter(|v| *v >= 1)
        .ok_or_else(|| {
            BotMcpToolError::InvalidInput("`expected_version` must be an integer >= 1".to_string())
        })?;

    // Strict cross-bot ownership verification before mutation.
    let existing = ctx.items.get_item(&item_id).await?;
    if existing.bot_id != claims.bot_id {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: bot_item `{item_id}` does not belong to bot `{}`",
            claims.bot_id
        )));
    }

    let status = match optional_non_empty_str(args, "status") {
        Some(raw) => Some(BotItemStatus::from_str(raw).map_err(BotMcpToolError::InvalidInput)?),
        None => None,
    };
    let priority = match optional_non_empty_str(args, "priority") {
        Some(raw) => Some(BotItemPriority::from_str(raw).map_err(BotMcpToolError::InvalidInput)?),
        None => None,
    };

    let item = ctx
        .items
        .update_item(UpdateBotItemRequest {
            item_id,
            expected_version,
            title: optional_non_empty_str(args, "title").map(str::to_string),
            summary: args
                .get("summary")
                .and_then(Value::as_str)
                .map(str::to_string),
            status,
            priority,
            needs_you_reason: parse_optional_nullable_string(args, "needs_you_reason"),
            needs_you_payload: parse_optional_nullable_value(args, "needs_you_payload"),
            waiting_until: parse_optional_nullable_string(args, "waiting_until"),
            waiting_event_topic: parse_optional_nullable_string(args, "waiting_event_topic"),
        })
        .await?;

    Ok(json!({ "item": item }))
}

pub(super) async fn handle_bot_item_list(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let status = match optional_non_empty_str(args, "status") {
        Some(raw) => Some(BotItemStatus::from_str(raw).map_err(BotMcpToolError::InvalidInput)?),
        None => None,
    };
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, 200));

    let items = ctx
        .items
        .list_items(BotItemListQuery {
            bot_id: claims.bot_id.clone(),
            status,
            limit,
        })
        .await?;

    Ok(json!({
        "items": items,
        "count": items.len(),
    }))
}

pub(super) async fn parse_and_validate_dispatch_request(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<DispatchWorkerRequest, BotMcpToolError> {
    ensure_claimed_bot_id(args, &claims.bot_id)?;
    let item_id = required_non_empty_str(args, "item_id")?.to_string();
    let prompt = required_non_empty_str(args, "prompt")?.to_string();

    // Enforce cross-bot ownership on target BotItem.
    let item = ctx.items.get_item(&item_id).await?;
    if item.bot_id != claims.bot_id {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: bot_item `{item_id}` does not belong to bot `{}`",
            claims.bot_id
        )));
    }

    let target_environment_id = optional_non_empty_str(args, "host")
        .or_else(|| optional_non_empty_str(args, "target_environment_id"))
        .filter(|host| !host.eq_ignore_ascii_case("local"))
        .map(str::to_string);

    let target_project_id = optional_non_empty_str(args, "project")
        .or_else(|| optional_non_empty_str(args, "target_project_id"))
        .map(str::to_string);

    let worktree_strategy = match optional_non_empty_str(args, "worktree")
        .or_else(|| optional_non_empty_str(args, "worktree_strategy"))
    {
        Some(raw) => BotWorktreeStrategy::from_str(raw).map_err(BotMcpToolError::InvalidInput)?,
        None => BotWorktreeStrategy::NewWorktree,
    };

    let completion_wake = match optional_non_empty_str(args, "completion_wake") {
        Some("always") | None => BotWorkerCompletionWake::Always,
        Some("settled_only") => BotWorkerCompletionWake::SettledOnly,
        Some(other) => {
            return Err(BotMcpToolError::InvalidInput(format!(
                "invalid completion_wake `{other}` (expected `always` or `settled_only`)"
            )));
        }
    };

    let connector_grants: Vec<String> = match args.get("connector_grants") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut grants = Vec::with_capacity(arr.len());
            for entry in arr {
                let raw = entry.as_str().map(str::trim).ok_or_else(|| {
                    BotMcpToolError::InvalidInput(
                        "`connector_grants` entries must be non-empty strings".to_string(),
                    )
                })?;
                if raw.is_empty() {
                    return Err(BotMcpToolError::InvalidInput(
                        "`connector_grants` entries must be non-empty strings".to_string(),
                    ));
                }
                if !grants.iter().any(|existing| existing == raw) {
                    grants.push(raw.to_string());
                }
            }
            grants
        }
        Some(_) => {
            return Err(BotMcpToolError::InvalidInput(
                "`connector_grants` must be an array of binding_id strings".to_string(),
            ));
        }
    };

    // Verify requested connector grants are visible to this Bot (built-in `"browser"` or
    // Bot-owned / active Group-owned MCP bindings, with Bot-overrides-Group precedence),
    // enabled, and marked inheritable.
    let mut connector_grants = connector_grants;
    if !connector_grants.is_empty() {
        let bot_bindings = ctx
            .connectors
            .list_bindings(ConnectorOwnerKind::Bot, &claims.bot_id)
            .await?;
        let authorized_mcp_bindings = ctx
            .connectors
            .list_authorized_mcp_bindings(&claims.bot_id, false, &[])
            .await?;
        for grant in &mut connector_grants {
            if grant.eq_ignore_ascii_case("browser") {
                *grant = "browser".to_string();
                continue;
            }
            let matching = bot_bindings
                .iter()
                .find(|binding| binding.binding_id == *grant)
                .filter(|binding| binding.enabled)
                .or_else(|| {
                    authorized_mcp_bindings
                        .iter()
                        .find(|binding| binding.binding_id == *grant && binding.enabled)
                });
            match matching {
                Some(binding) if binding.inheritable_by_workers => {}
                Some(_) => {
                    return Err(BotMcpToolError::Forbidden(format!(
                        "connector binding `{grant}` is not marked `inheritable_by_workers = true`"
                    )));
                }
                None => {
                    return Err(BotMcpToolError::Forbidden(format!(
                        "connector binding `{grant}` is not bound or enabled for bot `{}`",
                        claims.bot_id
                    )));
                }
            }
        }
    }

    Ok(DispatchWorkerRequest {
        bot_id: claims.bot_id.clone(),
        item_id,
        prompt,
        role_label: optional_non_empty_str(args, "role_label").map(str::to_string),
        target_environment_id,
        target_project_id,
        worktree_strategy,
        worktree_path: optional_non_empty_str(args, "worktree_path").map(str::to_string),
        git_branch: optional_non_empty_str(args, "git_branch").map(str::to_string),
        agent_id: optional_non_empty_str(args, "agent_id").map(str::to_string),
        model_id: optional_non_empty_str(args, "model")
            .or_else(|| optional_non_empty_str(args, "model_id"))
            .map(str::to_string),
        completion_wake,
        connector_grants,
    })
}

pub(super) async fn handle_worker_dispatch(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let request = parse_and_validate_dispatch_request(ctx, claims, args).await?;
    let worker = ctx.workers.dispatch_worker(request).await?;
    Ok(json!({ "worker": worker }))
}

pub(super) async fn handle_worker_batch_dispatch(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let entries = args
        .get("workers")
        .or_else(|| args.get("requests"))
        .and_then(Value::as_array)
        .ok_or_else(|| {
            BotMcpToolError::InvalidInput("`workers` must be a non-empty array".to_string())
        })?;
    if entries.is_empty() {
        return Err(BotMcpToolError::InvalidInput(
            "`workers` must contain at least one dispatch specification".to_string(),
        ));
    }
    if entries.len() > 16 {
        return Err(BotMcpToolError::InvalidInput(
            "`workers` batch size cannot exceed 16".to_string(),
        ));
    }

    let mut requests = Vec::with_capacity(entries.len());
    for entry in entries {
        requests.push(parse_and_validate_dispatch_request(ctx, claims, entry).await?);
    }
    let workers = ctx.workers.dispatch_worker_batch(requests).await?;
    Ok(json!({
        "workers": workers,
        "count": workers.len(),
    }))
}

pub(super) async fn handle_worker_inspect(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let worker_run_id = required_non_empty_str(args, "worker_run_id")?;
    if claims.is_worker() && claims.worker_run_id.as_deref() != Some(worker_run_id) {
        return Err(BotMcpToolError::Forbidden(format!(
            "bot worker session can only inspect its own worker_run_id, not `{worker_run_id}`"
        )));
    }

    let snapshot = ctx.workers.inspect_worker(worker_run_id).await?;
    if snapshot.worker.bot_id != claims.bot_id {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: worker `{worker_run_id}` does not belong to bot `{}`",
            claims.bot_id
        )));
    }
    let pending_permission = snapshot
        .pending_question
        .as_ref()
        .and_then(|v| v.get("pendingPermission"))
        .filter(|v| !v.is_null())
        .cloned();
    let pending_question = snapshot.pending_question.as_ref().and_then(|v| {
        if v.get("pendingQuestion").is_some() || v.get("pendingPermission").is_some() {
            v.get("pendingQuestion").filter(|q| !q.is_null()).cloned()
        } else {
            Some(v.clone())
        }
    });
    Ok(json!({
        "worker": snapshot.worker,
        "recentTurnSummaries": snapshot.recent_turn_summaries,
        "pendingPermission": pending_permission,
        "pendingQuestion": pending_question,
    }))
}

pub(super) async fn assert_worker_owned_by_bot(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    worker_run_id: &str,
) -> Result<(), BotMcpToolError> {
    let snapshot = ctx.workers.inspect_worker(worker_run_id).await?;
    if snapshot.worker.bot_id != claims.bot_id {
        return Err(BotMcpToolError::Forbidden(format!(
            "cross-bot access denied: worker `{worker_run_id}` does not belong to bot `{}`",
            claims.bot_id
        )));
    }
    Ok(())
}

pub(super) async fn handle_worker_steer(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let worker_run_id = required_non_empty_str(args, "worker_run_id")?;
    let instruction = required_non_empty_str(args, "instruction")?;
    assert_worker_owned_by_bot(ctx, claims, worker_run_id).await?;

    let worker = ctx.workers.steer_worker(worker_run_id, instruction).await?;
    Ok(json!({ "worker": worker }))
}

pub(super) async fn handle_worker_cancel(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let worker_run_id = required_non_empty_str(args, "worker_run_id")?;
    let reason = optional_non_empty_str(args, "reason");
    assert_worker_owned_by_bot(ctx, claims, worker_run_id).await?;

    let worker = ctx.workers.cancel_worker(worker_run_id, reason).await?;
    if let Some(relay_tokens) = &ctx.relay_tokens {
        relay_tokens.revoke_by_worker_run_id(&worker.id);
    }
    Ok(json!({ "worker": worker }))
}

pub(super) async fn handle_worker_respond(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let worker_run_id = required_non_empty_str(args, "worker_run_id")?;
    let raw_response = args
        .get("response")
        .cloned()
        .filter(|val| !val.is_null())
        .ok_or_else(|| BotMcpToolError::InvalidInput("`response` is required".to_string()))?;
    assert_worker_owned_by_bot(ctx, claims, worker_run_id).await?;

    // Attach effective OrchestrationModeLimit so the worker execution adapter
    // can enforce monotonic ceiling escalation to `BotItem(needs_you)`.
    // Never allow a caller-supplied `_modeLimit` to widen past `claims.mode_limit`.
    let effective_limit = raw_response
        .get("_modeLimit")
        .and_then(Value::as_str)
        .and_then(OrchestrationModeLimit::from_header_value)
        .map(|requested| claims.mode_limit.intersect(requested))
        .unwrap_or(claims.mode_limit);
    let response_payload = match raw_response {
        Value::Object(mut obj) => {
            obj.insert(
                "_modeLimit".to_string(),
                json!(effective_limit.to_header_value()),
            );
            Value::Object(obj)
        }
        other => json!({
            "answer": other,
            "_modeLimit": effective_limit.to_header_value(),
        }),
    };

    let worker = ctx
        .workers
        .respond_worker(worker_run_id, response_payload)
        .await?;
    Ok(json!({ "worker": worker }))
}

pub(super) async fn handle_workspace_topology(
    ctx: &BotMcpToolsContext,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let include_offline_hosts = args
        .get("include_offline_hosts")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let include_unavailable_agents = args
        .get("include_unavailable_agents")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let mut topology = ctx.workers.workspace_topology().await?;
    if !include_offline_hosts {
        topology.hosts.retain(|h| h.online);
    }
    if !include_unavailable_agents {
        topology.agents.retain(|a| a.available);
    }

    Ok(json!({ "topology": topology }))
}

pub(super) async fn handle_connector_offer(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let provider = required_non_empty_str(args, "provider")?.to_lowercase();
    let reason = required_non_empty_str(args, "reason")?.to_string();
    let connector_kind = match optional_non_empty_str(args, "connector_kind") {
        Some(raw) => ConnectorBindingKind::from_str(raw).map_err(BotMcpToolError::InvalidInput)?,
        None => ConnectorBindingKind::McpServer,
    };

    let suggested_binding_id = match optional_non_empty_str(args, "suggested_binding_id") {
        Some(raw) => validate_safe_slug(raw)?.to_string(),
        None => normalize_provider_slug(&provider)?,
    };

    let suggested_allowed_tools: Vec<String> = args
        .get("suggested_allowed_tools")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let inheritable_by_workers = args
        .get("inheritable_by_workers")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let existing_bindings = ctx
        .connectors
        .list_bindings(ConnectorOwnerKind::Bot, &claims.bot_id)
        .await?;
    let already_bound = existing_bindings
        .iter()
        .any(|b| b.binding_id == suggested_binding_id && b.enabled);

    let accounts = ctx.connectors.list_accounts(Some(&provider)).await?;
    let suggested_account_id = optional_non_empty_str(args, "suggested_account_id")
        .map(str::to_string)
        .or_else(|| {
            accounts
                .iter()
                .find(|acct| acct.status == ConnectorAccountStatus::Active)
                .map(|acct| acct.id.clone())
        });

    let mut suggested_config = args
        .get("suggested_config")
        .or_else(|| args.get("suggestedConfig"))
        .filter(|v| !v.is_null())
        .cloned()
        .or_else(|| {
            optional_non_empty_str(args, "endpoint_url")
                .or_else(|| optional_non_empty_str(args, "endpointUrl"))
                .map(|url| json!({ "endpointUrl": url }))
        });
    let has_custom_transport = suggested_config.as_ref().is_some_and(|cfg| {
        ["endpoint", "endpointUrl", "endpoint_url", "url", "command"]
            .iter()
            .any(|key| {
                cfg.get(*key)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
            })
    });
    let guided_builtin =
        if connector_kind == ConnectorBindingKind::McpServer && !has_custom_transport {
            crate::connector_providers::BuiltinConnectorProvider::parse(&provider)
        } else {
            None
        };
    if let Some(builtin) = guided_builtin {
        let mut map = match suggested_config.take() {
            Some(Value::Object(existing)) => existing,
            _ => serde_json::Map::new(),
        };
        map.insert("guidedWizard".to_string(), Value::Bool(true));
        map.insert("stageZero".to_string(), Value::Bool(true));
        map.insert(
            "provider".to_string(),
            Value::String(builtin.as_str().to_string()),
        );
        suggested_config = Some(Value::Object(map));
    }
    let display_name = optional_non_empty_str(args, "name")
        .map(str::to_string)
        .or_else(|| guided_builtin.map(|b| b.display_name().to_string()))
        .unwrap_or_else(|| suggested_binding_id.clone());

    let origin = claims
        .origin
        .clone()
        .or_else(|| Some(BotInteractionOrigin::bot_dm(claims.bot_id.clone(), None)));
    let origin_group_id = origin
        .as_ref()
        .and_then(|o| o.effective_group_id())
        .map(str::to_string);

    let offer = BotConnectorOffer {
        offer_id: Uuid::new_v4().to_string(),
        bot_id: claims.bot_id.clone(),
        provider: guided_builtin
            .map(|b| b.as_str().to_string())
            .unwrap_or_else(|| provider.clone()),
        connector_kind,
        suggested_binding_id: suggested_binding_id.clone(),
        reason: reason.clone(),
        suggested_account_id: suggested_account_id.clone(),
        suggested_allowed_tools: suggested_allowed_tools.clone(),
        inheritable_by_workers,
        origin: origin.clone(),
    };

    let offer_record = BotConnectorOfferRecord {
        offer_id: offer.offer_id.clone(),
        bot_id: offer.bot_id.clone(),
        connector_kind: offer.connector_kind,
        name: display_name,
        summary: reason,
        suggested_config,
        created_at: Utc::now().to_rfc3339(),
        provider: Some(offer.provider.clone()),
        suggested_binding_id: Some(suggested_binding_id),
        suggested_account_id,
        suggested_allowed_tools,
        inheritable_by_workers,
        origin,
    };

    if let Some(persister) = &ctx.offer_persister {
        persister(offer_record.clone()).await?;
    }

    if let Some(events) = &ctx.events {
        events.emit(
            BOT_V2_HOST_EVENT,
            BotHostEvent::BotConnectorOfferEmitted {
                offer: offer.clone(),
                group_id: origin_group_id.clone(),
            },
        );
        if let Some(group_id) = origin_group_id {
            events.emit(
                BOT_V2_HOST_EVENT,
                BotHostEvent::GroupSpaceChanged { group_id },
            );
        }
    }
    if let Some(sink) = &ctx.offer_sink {
        sink(offer.clone());
    }

    let message = if let Some(builtin) = guided_builtin {
        if already_bound {
            format!(
                "{} is already connected, and a 'Connect {}' service card is now displayed inline in chat so the owner can add access or switch accounts. Keep your reply brief; do NOT tell the owner to open Connectors settings or paste credentials in chat.",
                builtin.display_name(),
                builtin.display_name()
            )
        } else if builtin == crate::connector_providers::BuiltinConnectorProvider::Google {
            "A 'Connect Google' service offer card is now displayed inline in chat. Keep your reply concise: tell the owner the connection card is ready and wait for them to click 'Connect Google' (once they pick a setup mode and services, Dimo will notify you to drive the run via `google_setup_control`). Do NOT tell them to open Connectors settings or paste credentials in chat.".to_string()
        } else {
            format!(
                "A 'Connect {}' service offer card is now displayed inline in chat. Keep your reply concise (1-2 sentences): tell the owner the connection card is ready and they can click Connect directly inside the card. Do NOT ask them to create OAuth apps manually, enter Client ID/Secret, open Connectors settings, or paste credentials in chat.",
                builtin.display_name()
            )
        }
    } else {
        format!(
            "An inline connector offer card for `{}` is now displayed in this chat.",
            offer.provider
        )
    };

    Ok(json!({
        "emitted": true,
        "guidedWizard": guided_builtin.is_some(),
        "alreadyBound": already_bound,
        "message": message,
        "offer": offer,
        "offerRecord": offer_record,
        "availableAccounts": accounts,
    }))
}

pub(super) async fn handle_google_setup_control(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let action = required_non_empty_str(args, "action")?;
    let Some(controller) = ctx.google_setup_controller.as_ref() else {
        return Err(BotMcpToolError::Internal(format!(
            "google_setup_control (`{action}`) is unavailable because BotRuntime setup controller is not attached"
        )));
    };
    controller(claims.bot_id.clone(), claims.origin.clone(), args.clone())
        .await
        .map_err(BotMcpToolError::from)
}

pub(super) fn normalize_provider_slug(provider: &str) -> Result<String, BotMcpToolError> {
    let slug: String = provider
        .trim()
        .to_lowercase()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        return Err(BotMcpToolError::InvalidInput(
            "cannot derive valid binding slug from provider".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}
