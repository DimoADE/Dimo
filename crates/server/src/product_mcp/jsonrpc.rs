use super::*;

/// Unified Streamable HTTP JSON-RPC 2.0 MCP endpoint for Dimo's agent
/// orchestration, delegation, cross-project thread launch, and Bot v2 tools.
///
/// Accepts either:
/// - Per-session Bearer tokens registered in `TokenRegistry`, or
/// - Product tokens validated by `OfficialMcpRuntime` paired with
///   `X-Dimo-Conversation-Id` (never allowed to impersonate a Bot session).
pub(super) async fn mcp_jsonrpc(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    let id = payload.get("id").cloned();
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    match method {
        "initialize" => {
            return jsonrpc_ok(
                id,
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "dimo-orchestration-mcp",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                }),
            );
        }
        "notifications/initialized" => {
            return StatusCode::ACCEPTED.into_response();
        }
        "ping" => {
            return jsonrpc_ok(id, json!({}));
        }
        "tools/list" => {
            let Some(bearer) = extract_bearer(&headers) else {
                return StatusCode::UNAUTHORIZED.into_response();
            };
            if state.tokens.lookup(bearer).is_none() && !state.gate.is_valid_product_token(bearer) {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let bot_claims = match resolve_authenticated_bot_claims(&state, &headers, bearer) {
                Ok(claims) => claims,
                Err((status, message)) => {
                    return (
                        status,
                        Json(json!({
                            "jsonrpc": "2.0",
                            "id": id.unwrap_or(Value::Null),
                            "error": {
                                "code": -32001,
                                "message": message,
                            },
                        })),
                    )
                        .into_response();
                }
            };
            let allow_browser = match bot_claims.as_ref() {
                None => true,
                Some(claims) => {
                    claims.role == BotMcpCallerRole::Coordinator
                        || bot_worker_has_browser_grant(claims)
                }
            };
            let mut tools = if let Some(claims) = bot_claims {
                let permissions = state
                    .tokens
                    .permissions(bearer)
                    .unwrap_or_else(|| default_permissions_for_bot_role(claims.role));
                let scopes = scopes_for_bot_claims(&claims);
                bot_v2_tool_schemas_for_caller(&claims, &permissions, &scopes)
            } else {
                orchestration_tool_schemas()
            };
            if allow_browser
                && let Some(browser) = state.browser_tools.service().await
            {
                tools.extend(browser_tool_schemas_for_service(&browser));
            }
            return jsonrpc_ok(
                id,
                json!({
                    "tools": tools,
                }),
            );
        }
        "tools/call" => {}
        other => {
            return jsonrpc_err(id, -32601, format!("method '{other}' not found"));
        }
    }

    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    let Some(tool_name) = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return jsonrpc_err(id, -32602, "params.name is required");
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    let parent_tool_use_id = extract_tool_use_id(&headers, params.get("_meta"));
    let ctx = match resolve_mcp_invocation_context(&state, &headers, parent_tool_use_id).await {
        Ok(ctx) => ctx,
        Err((status, message)) => {
            if status == StatusCode::UNAUTHORIZED {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            if status == StatusCode::FORBIDDEN {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "error": {
                            "code": -32001,
                            "message": message,
                        },
                    })),
                )
                    .into_response();
            }
            return jsonrpc_err(id, -32001, message);
        }
    };
    let bearer = extract_bearer(&headers).unwrap_or_default();
    let bot_claims = match resolve_authenticated_bot_claims(&state, &headers, bearer) {
        Ok(claims) => claims,
        Err((status, message)) => {
            return (
                status,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": id.unwrap_or(Value::Null),
                    "error": {
                        "code": -32001,
                        "message": message,
                    },
                })),
            )
                .into_response();
        }
    };

    if delegation_proto::is_browser_tool(tool_name) {
        if let Some(claims) = bot_claims.as_ref()
            && claims.role == BotMcpCallerRole::Worker
            && !bot_worker_has_browser_grant(claims)
        {
            let payload = json!({
                "error_code": "forbidden",
                "message": "Bot Worker session does not have the 'browser' connector grant required to invoke built-in browser tools",
            });
            let text =
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
            return jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": true,
                }),
            );
        }
        let browser = state
            .browser_tools
            .service()
            .await
            .unwrap_or_else(|| Arc::new(browser_host::BrowserService::unavailable()));
        let conv_id = (!ctx.caller_conversation_id.is_nil()).then_some(ctx.caller_conversation_id);
        let project_id = match conv_id {
            Some(cid) if tool_name == "browser_open_tab" => {
                state.sessions.resolve_project_id(cid).await
            }
            _ => None,
        };
        let outcome = call_browser_mcp_tool_with_project(
            &browser,
            &state.secret_vault,
            conv_id,
            project_id,
            tool_name,
            arguments,
        )
        .await;
        return jsonrpc_ok(id, outcome);
    }

    if is_bot_v2_tool(tool_name) {
        let Some(mut claims) = bot_claims else {
            let payload = json!({
                "error_code": "forbidden",
                "message": "Bot v2 tools require an authenticated Bot Coordinator or Bot Worker session",
            });
            let text =
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
            return jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": true,
                }),
            );
        };
        let Some(bot_ctx) = state.bot_tools.context().await else {
            return jsonrpc_err(
                id,
                -32000,
                "bot v2 MCP tools service is not enabled on this gateway",
            );
        };
        // Enforce monotonic request mode_limit ceiling across Bot v2 tool invocations.
        claims.mode_limit = claims.mode_limit.intersect(ctx.mode_limit);
        let scopes = scopes_for_bot_claims(&claims);
        return match call_bot_v2_tool(
            &bot_ctx,
            &claims,
            &ctx.permissions,
            &scopes,
            tool_name,
            arguments,
        )
        .await
        {
            Ok(value) => {
                let text =
                    serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
                jsonrpc_ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "structuredContent": value,
                        "isError": false,
                    }),
                )
            }
            Err(error) => {
                let payload = error.to_json_error();
                let text =
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| error.to_string());
                jsonrpc_ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "structuredContent": payload,
                        "isError": true,
                    }),
                )
            }
        };
    }

    if let Some(claims) = bot_claims.as_ref() {
        let role_label = match claims.role {
            BotMcpCallerRole::Coordinator => "Bot Coordinator",
            BotMcpCallerRole::Worker => "Bot Worker",
        };
        let payload = json!({
            "error_code": "forbidden",
            "message": format!(
                "{role_label} session is not permitted to invoke legacy global orchestration tool '{tool_name}'; use scoped Bot v2 tools instead"
            ),
        });
        let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
        return jsonrpc_ok(
            id,
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": payload,
                "isError": true,
            }),
        );
    }

    let Some(orchestration) = state.orchestration.as_ref() else {
        return jsonrpc_err(
            id,
            -32000,
            "orchestration service is not enabled on this gateway",
        );
    };

    // Keep OrchestrationConfig limits in sync with live Host settings.
    sync_orchestration_config_from_gate(orchestration, &state.gate);

    match orchestration.call_tool(&ctx, tool_name, arguments).await {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": value,
                    "isError": false,
                }),
            )
        }
        Err(error) => {
            let payload = error.to_json_error();
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| error.to_string());
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": true,
                }),
            )
        }
    }
}

/// Authenticated remote Streamable HTTP MCP handler mounted at `/mcp` and
/// `/api/v1/mcp` for cross-machine `environment_id` forwarding and external
/// OAuth 2.1 MCP clients.
#[cfg(test)]
pub(crate) async fn remote_mcp_jsonrpc(headers: HeaderMap, payload: Json<Value>) -> Response {
    remote_mcp_jsonrpc_with_auth(headers, payload, None).await
}

pub(crate) async fn remote_mcp_jsonrpc_with_auth(
    headers: HeaderMap,
    Json(payload): Json<Value>,
    oauth: Option<crate::mcp_oauth::VerifiedMcpOAuthToken>,
) -> Response {
    let id = payload.get("id").cloned();
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();

    match method {
        "initialize" => {
            return jsonrpc_ok(
                id,
                json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "dimo-remote-orchestration",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }),
            );
        }
        "notifications/initialized" => {
            return StatusCode::ACCEPTED.into_response();
        }
        "ping" => {
            return jsonrpc_ok(id, json!({}));
        }
        "tools/list" => {
            let mut tools = orchestration_tool_schemas();
            if let Some(verified) = oauth.as_ref() {
                tools.retain(|tool| {
                    let Some(name) = tool.get("name").and_then(Value::as_str) else {
                        return false;
                    };
                    if crate::mcp_oauth::is_external_disallowed_tool(name) {
                        return false;
                    }
                    if verified.scope == crate::mcp_oauth::McpOAuthScope::Read {
                        verified.scope.allows_tool(name, &json!({})) || name == "pending_request"
                    } else {
                        true
                    }
                });
            }
            return jsonrpc_ok(
                id,
                json!({
                    "tools": tools,
                }),
            );
        }
        "tools/call" => {}
        other => {
            return jsonrpc_err(id, -32601, format!("method '{other}' not found"));
        }
    }

    let params = payload.get("params").cloned().unwrap_or_else(|| json!({}));
    let Some(tool_name) = params
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return jsonrpc_err(id, -32602, "params.name is required");
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));

    if let Some(verified) = oauth.as_ref()
        && let Err(err) = verified.check_tool_access(tool_name, &arguments)
    {
        let err_payload = err.to_json_error();
        let text =
            serde_json::to_string_pretty(&err_payload).unwrap_or_else(|_| err.to_string());
        return jsonrpc_ok(
            id,
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": err_payload,
                "isError": true,
            }),
        );
    }

    let Some(orchestration) = crate::delegation_runtime::active_orchestration_service() else {
        return jsonrpc_err(
            id,
            -32000,
            "orchestration service is not enabled on this host",
        );
    };

    // When authenticated via OAuth 2.1, pin mode_limit directly to the granted
    // scope ceiling so X-Dimo-Mode-Limit can NEVER escalate privileges.
    // Otherwise (paired host/device token), fail closed to approval_required if
    // X-Dimo-Mode-Limit is absent or invalid.
    let mode_limit = if let Some(verified) = oauth.as_ref() {
        verified.mode_limit
    } else {
        headers
            .get("x-dimo-mode-limit")
            .and_then(|v| v.to_str().ok())
            .and_then(OrchestrationModeLimit::from_header_value)
            .unwrap_or_else(OrchestrationModeLimit::approval_required)
    };

    let caller_conversation_id = headers
        .get("x-dimo-conversation-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
        .unwrap_or(Uuid::nil());

    let ctx = McpInvocationContext {
        caller_connection_id: String::new(),
        caller_conversation_id,
        working_root: PathBuf::from("."),
        permissions: TokenPermissions {
            delegation: true,
            feedback: true,
            ask: true,
            session_info: true,
            session_control: true,
            workspace_write: true,
            collaboration: false,
            space_session: false,
        },
        mode_limit,
        parent_tool_use_id: extract_tool_use_id(&headers, params.get("_meta")),
    };

    match orchestration.call_tool(&ctx, tool_name, arguments).await {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": value,
                    "isError": false,
                }),
            )
        }
        Err(error) => {
            let payload = error.to_json_error();
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| error.to_string());
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": true,
                }),
            )
        }
    }
}

pub(super) async fn resolve_mcp_invocation_context(
    state: &GatewayState,
    headers: &HeaderMap,
    parent_tool_use_id: String,
) -> Result<McpInvocationContext, (StatusCode, String)> {
    let bearer = extract_bearer(headers)
        .ok_or_else(|| (StatusCode::UNAUTHORIZED, "missing bearer token".to_string()))?;

    let header_mode_limit = headers
        .get("x-dimo-mode-limit")
        .and_then(|v| v.to_str().ok())
        .and_then(OrchestrationModeLimit::from_header_value);

    // 1. Direct per-session token registered in TokenRegistry (zero DB lookup for identity).
    if let Some(entry) = state.tokens.lookup(bearer) {
        if let Some(header_conv) = extract_conversation_id(headers)
            && header_conv != entry.parent_conversation_id
        {
            return Err((
                StatusCode::FORBIDDEN,
                "X-Dimo-Conversation-Id does not match authenticated session token".to_string(),
            ));
        }
        let permissions = state.tokens.permissions(bearer).unwrap_or_default();
        let mut base_limit = state.tokens.mode_limit(bearer).unwrap_or_default();
        if let Some(header_limit) = header_mode_limit {
            base_limit = base_limit.intersect(header_limit);
        }
        let effective_limit = if let Some(orch) = state.orchestration.as_ref() {
            orch.resolve_caller_mode_limit(entry.parent_conversation_id, base_limit)
                .await
        } else {
            base_limit
        };
        return Ok(McpInvocationContext {
            caller_connection_id: entry.parent_connection_id,
            caller_conversation_id: entry.parent_conversation_id,
            working_root: entry.working_root,
            permissions,
            mode_limit: effective_limit,
            parent_tool_use_id,
        });
    }

    // 2. Product token + X-Dimo-Conversation-Id (used by dimo-mcp proxy or remote Host forwarding).
    let product = headers
        .get("x-dimo-product")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("superagent");
    let expected = state.gate.token_for_product(product);
    if expected.as_deref() != Some(bearer) && !state.gate.is_valid_product_token(bearer) {
        return Err((StatusCode::UNAUTHORIZED, "invalid bearer token".to_string()));
    }

    let conversation_id = headers
        .get("x-dimo-conversation-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
        .unwrap_or(Uuid::nil());

    // Never allow a shared product token to impersonate a registered Bot session.
    if !conversation_id.is_nil()
        && state
            .bot_sessions
            .lookup_conversation(conversation_id)
            .is_some()
    {
        return Err((
            StatusCode::FORBIDDEN,
            "shared product token cannot impersonate a Bot session via X-Dimo-Conversation-Id; a bound Bot session token is required".to_string(),
        ));
    }

    let (connection_id, working_root) = if !conversation_id.is_nil() {
        state
            .sessions
            .resolve(conversation_id)
            .await
            .unwrap_or_else(|| (String::new(), PathBuf::from(".")))
    } else {
        (String::new(), PathBuf::from("."))
    };

    let permissions = if product == "bot-worker" {
        bot_worker_token_permissions()
    } else if product == "bot-coordinator" {
        bot_coordinator_token_permissions()
    } else {
        let delegation_on = state.gate.allow_delegation_mcp();
        let bits = state.gate.session_features();
        let space_session = if delegation_on && !conversation_id.is_nil() {
            state.sessions.is_space_session(conversation_id).await
        } else {
            false
        };
        TokenPermissions {
            delegation: delegation_on,
            feedback: bits & plugins::SESSION_FEAT_FEEDBACK != 0,
            ask: bits & plugins::SESSION_FEAT_ASK != 0,
            session_info: delegation_on || (bits & plugins::SESSION_FEAT_SESSIONS != 0),
            session_control: bits & plugins::SESSION_FEAT_SESSION_CONTROL != 0,
            workspace_write: delegation_on,
            collaboration: delegation_on,
            space_session,
        }
    };

    let base_limit = header_mode_limit.unwrap_or_default();
    let effective_limit = if let Some(orch) = state.orchestration.as_ref()
        && !conversation_id.is_nil()
    {
        orch.resolve_caller_mode_limit(conversation_id, base_limit)
            .await
    } else {
        base_limit
    };

    Ok(McpInvocationContext {
        caller_connection_id: connection_id,
        caller_conversation_id: conversation_id,
        working_root,
        permissions,
        mode_limit: effective_limit,
        parent_tool_use_id,
    })
}

pub(super) fn extract_tool_use_id(headers: &HeaderMap, meta: Option<&Value>) -> String {
    if let Some(meta) = meta {
        for key in [
            "tool_use_id",
            "toolCallId",
            "tool_call_id",
            "progressToken",
            "progress_token",
        ] {
            if let Some(val) = meta.get(key) {
                if let Some(s) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    return s.to_string();
                }
                if let Some(n) = val.as_i64() {
                    return n.to_string();
                }
                if let Some(n) = val.as_u64() {
                    return n.to_string();
                }
            }
        }
    }
    headers
        .get("x-dimo-tool-use-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_default()
}

pub(super) fn sync_orchestration_config_from_gate(
    orchestration: &OrchestrationService,
    gate: &OfficialMcpRuntime,
) {
    let Some(limits) = gate.host_delegation_limits() else {
        return;
    };
    orchestration.update_config(|next| {
        next.depth_limit = limits.depth_limit.clamp(1, 8);
        next.conversation_list_default_days = limits.conversation_list_default_days.clamp(1, 365);
        next.delay_max_hours = limits.delay_max_hours.clamp(1, 720);
        next.agent_defaults = limits
            .agent_defaults
            .into_iter()
            .map(|(agent_id, (mode_id, config_values))| {
                (
                    agent_id,
                    AgentDelegationDefaults {
                        mode_id,
                        config_values,
                    },
                )
            })
            .collect();
    });
}

pub(super) fn jsonrpc_ok(id: Option<Value>, result: Value) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "result": result,
    }))
    .into_response()
}

pub(super) fn jsonrpc_err(id: Option<Value>, code: i64, message: impl Into<String>) -> Response {
    Json(json!({
        "jsonrpc": "2.0",
        "id": id.unwrap_or(Value::Null),
        "error": {
            "code": code,
            "message": message.into(),
        },
    }))
    .into_response()
}
