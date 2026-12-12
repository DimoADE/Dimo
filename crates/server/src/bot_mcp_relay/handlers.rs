use super::*;

pub(super) async fn handle_bot_mcp_jsonrpc(
    State(state): State<BotMcpRelayState>,
    Path(path_bot_id): Path<String>,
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
    let Some(claims) = state.tokens.validate(bearer) else {
        return jsonrpc_http_err(
            StatusCode::UNAUTHORIZED,
            id,
            -32001,
            "invalid or expired bot relay bearer token",
        );
    };

    // Never trust path or body bot_id unless it matches the authenticated token's bot_id.
    if claims.bot_id != path_bot_id {
        return jsonrpc_http_err(
            StatusCode::FORBIDDEN,
            id,
            -32003,
            "token bot_id does not match requested /mcp/bot/{bot_id} route",
        );
    }
    if has_mismatched_body_bot_id(&payload, &claims.bot_id) {
        return jsonrpc_http_err(
            StatusCode::FORBIDDEN,
            id,
            -32003,
            "request body bot_id does not match authenticated session token",
        );
    }

    // Enforce that the authenticated bot exists and is Active (reject paused/archived/deleted bots).
    match BotDb::get_by_id(&state.pool, &claims.bot_id).await {
        Ok(Some(bot)) if bot.status == BotStatus::Active => {}
        Ok(Some(bot)) => {
            state.evict_stdio_sessions_for_bot(&claims.bot_id).await;
            return jsonrpc_http_err(
                StatusCode::FORBIDDEN,
                id,
                -32003,
                format!(
                    "bot `{}` is `{}` and cannot access the MCP relay",
                    claims.bot_id,
                    bot.status.as_str()
                ),
            );
        }
        Ok(None) => {
            state.evict_stdio_sessions_for_bot(&claims.bot_id).await;
            return jsonrpc_http_err(
                StatusCode::FORBIDDEN,
                id,
                -32003,
                format!(
                    "bot `{}` does not exist or is no longer active",
                    claims.bot_id
                ),
            );
        }
        Err(error) => {
            return jsonrpc_http_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                id,
                -32000,
                format!("failed to verify bot status: {error}"),
            );
        }
    }

    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    match method {
        "initialize" => jsonrpc_ok(
            id,
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "dimo-bot-mcp-relay",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            }),
        ),
        "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
        "ping" => jsonrpc_ok(id, json!({})),
        "tools/list" => handle_tools_list(&state, &claims, id).await,
        "tools/call" => handle_tools_call(&state, &claims, id, &payload).await,
        other => jsonrpc_http_err(
            StatusCode::OK,
            id,
            -32601,
            format!("method '{other}' not found"),
        ),
    }
}

pub(super) async fn handle_tools_list(
    state: &BotMcpRelayState,
    claims: &BotRelaySessionClaims,
    id: Option<Value>,
) -> Response {
    let bindings = match authorized_mcp_bindings(state, claims).await {
        Ok(bindings) => bindings,
        Err(error) => {
            return jsonrpc_http_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                id,
                -32000,
                format!("failed to list bot connector bindings: {error}"),
            );
        }
    };

    let mut tools = Vec::new();
    for binding in bindings {
        let discovered = discover_tools_for_binding(state, &claims.bot_id, &binding).await;
        for mut tool in discovered {
            let Some(raw_name) = tool
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned)
            else {
                continue;
            };

            let upstream_name = strip_binding_prefix(&binding.binding_id, &raw_name);
            if !DefaultBotConnectorService::is_tool_allowed(&binding, upstream_name) {
                continue;
            }

            let exposed_name = format!(
                "{}{TOOL_NAMESPACE_SEPARATOR}{upstream_name}",
                binding.binding_id
            );
            if let Some(obj) = tool.as_object_mut() {
                obj.insert("name".to_string(), Value::String(exposed_name));
                obj.insert(
                    "_meta".to_string(),
                    json!({
                        "bindingId": binding.binding_id,
                        "upstreamToolName": upstream_name,
                    }),
                );
            }
            tools.push(tool);
        }
    }

    jsonrpc_ok(id, json!({ "tools": tools }))
}

pub(super) async fn handle_tools_call(
    state: &BotMcpRelayState,
    claims: &BotRelaySessionClaims,
    id: Option<Value>,
    payload: &Value,
) -> Response {
    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    let Some(raw_tool_name) = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
    else {
        return jsonrpc_http_err(
            StatusCode::BAD_REQUEST,
            id,
            -32602,
            "params.name is required",
        );
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let Some((binding_id, upstream_tool_name)) =
        resolve_tool_target(state, claims, &params, raw_tool_name).await
    else {
        return jsonrpc_http_err(
            StatusCode::FORBIDDEN,
            id,
            -32003,
            format!(
                "tool `{raw_tool_name}` is not authorized for bot `{}`",
                claims.bot_id
            ),
        );
    };

    let binding = match state
        .connectors
        .authorize_tool_call(AuthorizedToolCallCheck {
            bot_id: claims.bot_id.clone(),
            binding_id: binding_id.clone(),
            tool_name: upstream_tool_name.clone(),
            is_worker: claims.is_worker(),
            worker_connector_grants: claims.worker_connector_grants.clone(),
        })
        .await
    {
        Ok(binding) => binding,
        Err(BotError::UnauthorizedConnector { bot_id, tool_name }) => {
            return jsonrpc_http_err(
                StatusCode::FORBIDDEN,
                id,
                -32003,
                format!("connector tool `{tool_name}` is not authorized for bot `{bot_id}`"),
            );
        }
        Err(error) => {
            return jsonrpc_http_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                id,
                -32000,
                format!("connector authorization failed: {error}"),
            );
        }
    };

    if binding.owner_kind == ConnectorOwnerKind::Group {
        match GroupSpaceV2Db::get_by_id(&state.pool, &binding.owner_id).await {
            Ok(Some(group)) if group.status == BotStatus::Active => {}
            Ok(Some(group)) => {
                state
                    .evict_stdio_sessions_for_group(&binding.owner_id)
                    .await;
                return jsonrpc_http_err(
                    StatusCode::FORBIDDEN,
                    id,
                    -32003,
                    format!(
                        "group `{}` is `{}` and cannot access MCP binding `{}`",
                        binding.owner_id,
                        group.status.as_str(),
                        binding.binding_id
                    ),
                );
            }
            Ok(None) => {
                state
                    .evict_stdio_sessions_for_group(&binding.owner_id)
                    .await;
                return jsonrpc_http_err(
                    StatusCode::FORBIDDEN,
                    id,
                    -32003,
                    format!(
                        "group `{}` does not exist or is no longer active",
                        binding.owner_id
                    ),
                );
            }
            Err(error) => {
                return jsonrpc_http_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    id,
                    -32000,
                    format!("failed to verify group status: {error}"),
                );
            }
        }
    }

    let Some(transport) = resolve_binding_transport(&binding) else {
        return jsonrpc_http_err(
            StatusCode::BAD_GATEWAY,
            id,
            -32004,
            format!(
                "MCP binding `{}` has no configured upstream endpoint or stdio command",
                binding.binding_id
            ),
        );
    };

    let upstream_rpc = json!({
        "jsonrpc": "2.0",
        "id": id.clone().unwrap_or_else(|| json!(1)),
        "method": "tools/call",
        "params": {
            "name": upstream_tool_name,
            "arguments": arguments,
        }
    });

    match forward_upstream_jsonrpc(state, &claims.bot_id, &binding, &transport, &upstream_rpc).await
    {
        Ok(UpstreamOutcome::Result(result_value)) => jsonrpc_ok(id, result_value),
        Ok(UpstreamOutcome::RpcError { code, message }) => {
            jsonrpc_http_err(StatusCode::OK, id, code, message)
        }
        Err(ForwardError::AccountUnavailable(message)) => {
            jsonrpc_http_err(StatusCode::FORBIDDEN, id, -32003, message)
        }
        Err(ForwardError::SsrfBlocked(message)) => {
            jsonrpc_http_err(StatusCode::FORBIDDEN, id, -32003, message)
        }
        Err(ForwardError::RedirectBlocked { status }) => jsonrpc_http_err(
            StatusCode::BAD_GATEWAY,
            id,
            -32005,
            format!("upstream MCP redirect ({status}) was blocked to prevent credential leakage"),
        ),
        Err(ForwardError::ResponseTooLarge { limit }) => jsonrpc_http_err(
            StatusCode::BAD_GATEWAY,
            id,
            -32004,
            format!("upstream MCP response exceeded maximum allowed size ({limit} bytes)"),
        ),
        Err(ForwardError::UpstreamHttp { status, body }) => jsonrpc_http_err(
            StatusCode::BAD_GATEWAY,
            id,
            -32004,
            format!("upstream MCP returned HTTP {status}: {body}"),
        ),
        Err(ForwardError::Transport(message)) => {
            jsonrpc_http_err(StatusCode::BAD_GATEWAY, id, -32004, message)
        }
    }
}

pub(super) fn is_mcp_binding_eligible_for_claims(
    binding: &BotConnectorBindingRecord,
    claims: &BotRelaySessionClaims,
) -> bool {
    binding.connector_kind == ConnectorBindingKind::McpServer
        && binding.enabled
        && (!claims.is_worker()
            || (binding.inheritable_by_workers
                && claims
                    .worker_connector_grants
                    .iter()
                    .any(|grant| grant == &binding.binding_id)))
}

pub(super) async fn active_group_ids_for_bot(
    pool: &SqlitePool,
    bot_id: &str,
) -> Result<Vec<String>, BotError> {
    let memberships = GroupMembershipV2Db::list_by_bot(pool, bot_id).await?;
    let mut seen = HashSet::with_capacity(memberships.len());
    let mut active_groups = Vec::new();
    for membership in memberships {
        if !seen.insert(membership.group_id.clone()) {
            continue;
        }
        if let Some(group) = GroupSpaceV2Db::get_by_id(pool, &membership.group_id).await?
            && group.status == BotStatus::Active
        {
            active_groups.push(group.id);
        }
    }
    Ok(active_groups)
}

pub(super) async fn authorized_mcp_bindings(
    state: &BotMcpRelayState,
    claims: &BotRelaySessionClaims,
) -> Result<Vec<BotConnectorBindingRecord>, BotError> {
    let bot_bindings = state
        .connectors
        .list_bindings(ConnectorOwnerKind::Bot, &claims.bot_id)
        .await?;

    let mut claimed_binding_ids = HashSet::new();
    let mut authorized = Vec::new();

    for binding in bot_bindings {
        if binding.owner_kind != ConnectorOwnerKind::Bot
            || binding.owner_id != claims.bot_id
            || binding.connector_kind != ConnectorBindingKind::McpServer
        {
            continue;
        }
        // Bot-level bindings shadow group-level bindings with the same binding_id (even when
        // disabled or non-inheritable) to prevent privilege escalation.
        claimed_binding_ids.insert(binding.binding_id.clone());
        if is_mcp_binding_eligible_for_claims(&binding, claims) {
            authorized.push(binding);
        }
    }

    for group_id in active_group_ids_for_bot(&state.pool, &claims.bot_id).await? {
        let group_bindings = state
            .connectors
            .list_bindings(ConnectorOwnerKind::Group, &group_id)
            .await?;
        for binding in group_bindings {
            if binding.owner_kind != ConnectorOwnerKind::Group
                || binding.owner_id != group_id
                || binding.connector_kind != ConnectorBindingKind::McpServer
                || !binding.enabled
            {
                continue;
            }
            if !claimed_binding_ids.insert(binding.binding_id.clone()) {
                continue;
            }
            if is_mcp_binding_eligible_for_claims(&binding, claims) {
                authorized.push(binding);
            }
        }
    }

    Ok(authorized)
}

pub(super) async fn discover_tools_for_binding(
    state: &BotMcpRelayState,
    bot_id: &str,
    binding: &BotConnectorBindingRecord,
) -> Vec<Value> {
    if let Some(static_tools) = binding.config_json.get("tools").and_then(Value::as_array) {
        return static_tools.clone();
    }

    if let Some(transport) = resolve_binding_transport(binding) {
        if let BindingTransport::BuiltinProvider(provider) = transport {
            let selected = connector_providers::binding_selected_services(provider, binding);
            return connector_providers::list_tools(provider, &selected);
        }
        let rpc = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {},
        });
        if let Ok(UpstreamOutcome::Result(result)) =
            forward_upstream_jsonrpc(state, bot_id, binding, &transport, &rpc).await
            && let Some(tools) = result.get("tools").and_then(Value::as_array)
        {
            return tools.clone();
        }
    }

    // Fallback: synthesize descriptors from explicitly configured non-wildcard allowed_tools.
    binding
        .allowed_tools
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|tool| !tool.is_empty() && *tool != "*")
        .map(|tool| {
            json!({
                "name": tool,
                "description": format!("MCP tool `{tool}` via binding `{}`", binding.binding_id),
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                }
            })
        })
        .collect()
}

pub(super) async fn resolve_tool_target(
    state: &BotMcpRelayState,
    claims: &BotRelaySessionClaims,
    params: &Value,
    raw_tool_name: &str,
) -> Option<(String, String)> {
    let explicit_binding = params
        .get("bindingId")
        .or_else(|| params.get("binding_id"))
        .or_else(|| {
            params
                .get("_meta")
                .and_then(|meta| meta.get("bindingId").or_else(|| meta.get("binding_id")))
        })
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(binding_id) = explicit_binding {
        let upstream_name = strip_binding_prefix(binding_id, raw_tool_name).to_string();
        return Some((binding_id.to_string(), upstream_name));
    }

    if let Some((binding_id, upstream_name)) = raw_tool_name.split_once(TOOL_NAMESPACE_SEPARATOR) {
        let binding_id = binding_id.trim();
        let upstream_name = upstream_name.trim();
        if !binding_id.is_empty() && !upstream_name.is_empty() {
            return Some((binding_id.to_string(), upstream_name.to_string()));
        }
    }

    // Unprefixed tool name: match strictly against the authenticated bot's enabled MCP bindings.
    let bindings = authorized_mcp_bindings(state, claims).await.ok()?;
    for binding in bindings {
        let listed_in_static_tools = binding
            .config_json
            .get("tools")
            .and_then(Value::as_array)
            .is_some_and(|tools| {
                tools.iter().any(|tool| {
                    tool.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| {
                            strip_binding_prefix(&binding.binding_id, name) == raw_tool_name
                        })
                })
            });
        let listed_in_builtin = match resolve_binding_transport(&binding) {
            Some(BindingTransport::BuiltinProvider(provider)) => {
                let selected = connector_providers::binding_selected_services(provider, &binding);
                connector_providers::list_tools(provider, &selected)
                    .iter()
                    .any(|tool| {
                        tool.get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|name| name == raw_tool_name)
                    })
            }
            _ => false,
        };
        let listed_in_allowed = binding
            .allowed_tools
            .iter()
            .any(|tool| tool.trim() == raw_tool_name);
        if listed_in_static_tools || listed_in_builtin || listed_in_allowed {
            return Some((binding.binding_id, raw_tool_name.to_string()));
        }
    }

    None
}

