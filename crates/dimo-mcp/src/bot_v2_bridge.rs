use super::*;

impl Companion {
    pub(super) fn should_proxy_to_mcp_http(&self, name: &str) -> bool {
        if is_browser_tool(name) {
            return true;
        }
        if !is_bot_v2_tool(name) {
            return false;
        }
        // In legacy collaboration+space mode (without bot-coordinator/bot-worker),
        // `memory_search` and `memory_write` continue using the legacy collaboration broker.
        if matches!(name, "memory_search" | "memory_write") && !self.features.is_bot_v2_mode() {
            return false;
        }
        true
    }

    /// Proxy orchestration and Bot v2 tools directly to `dimo-server`'s
    /// Streamable HTTP `/mcp` endpoint using the per-session Bearer token.
    pub(super) async fn run_orchestration_call<W: AsyncWrite + Unpin>(
        &self,
        id: Option<Value>,
        name: &str,
        arguments: Value,
        meta: Option<Value>,
        stdout: &Arc<Mutex<W>>,
        inflight: &Arc<Inflight>,
    ) {
        let Some(server_url) = self.server_url.as_deref().filter(|u| !u.trim().is_empty()) else {
            write_opt(
                stdout,
                respond_error(
                    id,
                    -32603,
                    "orchestration MCP endpoint unavailable: --server-url is not configured",
                ),
            )
            .await;
            return;
        };
        let bearer = (!self.token.trim().is_empty())
            .then_some(self.token.as_str())
            .or(self.server_token.as_deref());
        let tool_use_id = parent_tool_use_id(meta.as_ref());

        let key = id_key(&id);
        let cancel_rx = if let Some(ref k) = key {
            let (tx, rx) = oneshot::channel();
            inflight
                .insert(
                    k.clone(),
                    InflightEntry {
                        external_handle: None,
                        cancel: tx,
                    },
                )
                .await;
            Some(rx)
        } else {
            None
        };

        let call_fut = client::call_mcp_http(
            server_url,
            bearer,
            self.conversation_id.as_deref(),
            &self.product,
            name,
            &arguments,
            &tool_use_id,
        );

        let call_outcome = match cancel_rx {
            Some(rx) => {
                tokio::select! {
                    res = call_fut => Some(res),
                    _ = rx => None,
                }
            }
            None => Some(call_fut.await),
        };

        if let Some(ref k) = key {
            let _ = inflight.take(k).await;
        }

        let Some(res) = call_outcome else {
            return;
        };

        match res {
            Ok(result) => {
                write_opt(
                    stdout,
                    respond(id, modernize_result(meta.as_ref(), result, &self.product)),
                )
                .await;
            }
            Err(err) => {
                let outcome = err.into_mcp_error_outcome();
                write_opt(
                    stdout,
                    respond(
                        id,
                        modernize_result(meta.as_ref(), render_result(&outcome), &self.product),
                    ),
                )
                .await;
            }
        }
    }

    /// Routes `manage_bot` and `manage_group` directly to `bot_v2.*` / `group_v2.*`
    /// Host commands when HTTP transport is configured, so objects created or
    /// updated via MCP are immediately persisted and broadcast in Bot V2 / Group V2.
    /// Returns `true` if handled (response written), `false` to fall through to
    /// the collaboration broker (socket-only mode, unmounted v1 route, or broker-only actions).
    pub(super) async fn try_run_manage_v2_call<W: AsyncWrite + Unpin>(
        &self,
        id: &Option<Value>,
        name: &str,
        arguments: &Value,
        meta: Option<&Value>,
        stdout: &Arc<Mutex<W>>,
    ) -> bool {
        if !self.uses_http() {
            return false;
        }
        let Some(server_url) = self.server_url.as_deref().filter(|u| !u.trim().is_empty()) else {
            return false;
        };
        let bearer = self.effective_bearer_token();
        let operation_id = arguments
            .get("operation_id")
            .and_then(Value::as_str)
            .unwrap_or_default();

        match name {
            "manage_bot" => {
                let Some(mapped) = map_manage_bot_to_v2(arguments) else {
                    return false;
                };
                let plan = match mapped {
                    Ok(plan) => plan,
                    Err(err) => {
                        write_opt(stdout, respond_error(id.clone(), -32602, &err)).await;
                        return true;
                    }
                };
                let mut result = match client::call_host_v1_command(
                    server_url,
                    bearer,
                    self.conversation_id.as_deref(),
                    plan.command,
                    operation_id,
                    &plan.args,
                )
                .await
                {
                    Ok(data) => data,
                    Err(err) if err.unmounted_v1_route => return false,
                    Err(err) => {
                        let outcome = err.into_mcp_error_outcome();
                        write_opt(
                            stdout,
                            respond(
                                id.clone(),
                                modernize_result(meta, render_result(&outcome), &self.product),
                            ),
                        )
                        .await;
                        return true;
                    }
                };

                if let (Some(bot_id), Some(soul)) = (
                    plan.follow_up_soul_bot_id.as_deref(),
                    plan.follow_up_soul.as_deref(),
                ) {
                    let _ = client::call_host_v1_command(
                        server_url,
                        bearer,
                        self.conversation_id.as_deref(),
                        "bot_v2.home_write_file",
                        &format!("{operation_id}:soul"),
                        &json!({
                            "botId": bot_id,
                            "relativePath": "SOUL.md",
                            "content": soul,
                        }),
                    )
                    .await;
                }

                if let (Some(group_id), Some(created_bot_id)) = (
                    plan.attach_group_id.as_deref(),
                    result.get("id").and_then(Value::as_str),
                ) {
                    let _ = self
                        .mutate_group_v2_membership(
                            server_url,
                            bearer,
                            &format!("{operation_id}:attach"),
                            group_id,
                            &GroupV2MemberOp::Add {
                                bot_id: created_bot_id.to_string(),
                                role: plan.attach_role.clone(),
                            },
                        )
                        .await;
                }

                if plan.command == "bot_v2.list" && result.is_array() {
                    result = json!({ "version": "v2", "bots": result });
                } else if plan.command == "bot_v2.delete" && result.is_boolean() {
                    result = json!({
                        "version": "v2",
                        "deleted": result,
                        "bot_id": plan.args.get("botId").cloned().unwrap_or(Value::Null),
                    });
                }

                write_opt(
                    stdout,
                    respond(
                        id.clone(),
                        modernize_result(meta, render_result(&result), &self.product),
                    ),
                )
                .await;
                true
            }
            "manage_group" => {
                let Some(mapped) = map_manage_group_to_v2(arguments) else {
                    return false;
                };
                let plan = match mapped {
                    Ok(plan) => plan,
                    Err(err) => {
                        write_opt(stdout, respond_error(id.clone(), -32602, &err)).await;
                        return true;
                    }
                };
                let outcome = match plan {
                    GroupV2CommandPlan::Direct { command, args } => {
                        match client::call_host_v1_command(
                            server_url,
                            bearer,
                            self.conversation_id.as_deref(),
                            command,
                            operation_id,
                            &args,
                        )
                        .await
                        {
                            Ok(mut data) => {
                                if command == "group_v2.list" && data.is_array() {
                                    data = json!({ "version": "v2", "groups": data });
                                } else if command == "group_v2.delete" && data.is_boolean() {
                                    data = json!({
                                        "version": "v2",
                                        "deleted": data,
                                        "group_id": args.get("groupId").cloned().unwrap_or(Value::Null),
                                    });
                                }
                                Ok(data)
                            }
                            Err(err) if err.unmounted_v1_route => return false,
                            Err(err) => Err(err),
                        }
                    }
                    GroupV2CommandPlan::MutateMembership { group_id, op } => {
                        match self
                            .mutate_group_v2_membership(
                                server_url,
                                bearer,
                                operation_id,
                                &group_id,
                                &op,
                            )
                            .await
                        {
                            Ok(data) => Ok(data),
                            Err(err) if err.unmounted_v1_route => return false,
                            Err(err) => Err(err),
                        }
                    }
                };

                let rendered = match outcome {
                    Ok(data) => data,
                    Err(err) => err.into_mcp_error_outcome(),
                };
                write_opt(
                    stdout,
                    respond(
                        id.clone(),
                        modernize_result(meta, render_result(&rendered), &self.product),
                    ),
                )
                .await;
                true
            }
            _ => false,
        }
    }

    pub(super) async fn mutate_group_v2_membership(
        &self,
        server_url: &str,
        bearer: Option<&str>,
        operation_id: &str,
        group_id: &str,
        op: &GroupV2MemberOp,
    ) -> Result<Value, client::HostCallError> {
        let detail = client::call_host_v1_command(
            server_url,
            bearer,
            self.conversation_id.as_deref(),
            "group_v2.get",
            &format!("{operation_id}:get"),
            &json!({ "groupId": group_id }),
        )
        .await?;
        let members = apply_group_v2_member_mutation(&detail, op);
        client::call_host_v1_command(
            server_url,
            bearer,
            self.conversation_id.as_deref(),
            "group_v2.update",
            operation_id,
            &json!({
                "groupId": group_id,
                "input": { "members": members },
            }),
        )
        .await
    }

    /// Best-effort: tell the broker to cancel the delegation behind `handle`.
    pub(super) async fn send_broker_cancel(&self, handle: String) {
        let message = BrokerMessage::Cancel(BrokerCancelRequest {
            token: self.token.clone(),
            external_handle: handle,
            reason: Some("client cancelled".to_string()),
        });
        let _ =
            tokio::time::timeout(std::time::Duration::from_millis(500), self.send(&message)).await;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct BotV2CommandPlan {
    pub(super) command: &'static str,
    pub(super) args: Value,
    pub(super) follow_up_soul_bot_id: Option<String>,
    pub(super) follow_up_soul: Option<String>,
    pub(super) attach_group_id: Option<String>,
    pub(super) attach_role: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum GroupV2MemberOp {
    Add { bot_id: String, role: String },
    Remove { bot_id: String },
    SetLead { bot_id: String },
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum GroupV2CommandPlan {
    Direct { command: &'static str, args: Value },
    MutateMembership { group_id: String, op: GroupV2MemberOp },
}

pub(super) fn first_non_empty_str<'a>(arguments: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = arguments
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return Some(val);
        }
    }
    None
}

pub(super) fn normalize_group_v2_governance_mode(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "supervisor_led" | "supervisorled" | "supervisor" => "supervisor_led",
        "peer_round_robin" | "peerroundrobin" | "round_robin" => "peer_round_robin",
        _ => "lead_coordinated",
    }
}

pub(super) fn normalize_group_v2_member_role(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "supervisor" => "supervisor",
        "lead" => "lead",
        _ => "member",
    }
}

pub(super) fn map_manage_bot_to_v2(arguments: &Value) -> Option<Result<BotV2CommandPlan, String>> {
    let action = first_non_empty_str(arguments, &["action"])?;
    match action {
        "list" => {
            let mut args = serde_json::Map::new();
            if let Some(status) = first_non_empty_str(arguments, &["status"]) {
                args.insert("status".into(), json!(status));
            }
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.list",
                args: Value::Object(args),
                follow_up_soul_bot_id: None,
                follow_up_soul: None,
                attach_group_id: None,
                attach_role: "member".to_string(),
            }))
        }
        "get" => {
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_bot(get) requires bot_id".to_string()));
            };
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.get",
                args: json!({ "botId": bot_id }),
                follow_up_soul_bot_id: None,
                follow_up_soul: None,
                attach_group_id: None,
                attach_role: "member".to_string(),
            }))
        }
        "create" => {
            let Some(name) = first_non_empty_str(arguments, &["name", "nickname"]) else {
                return Some(Err(
                    "manage_bot(create) requires name or nickname".to_string()
                ));
            };
            let mut req = serde_json::Map::new();
            req.insert("name".into(), json!(name));
            if let Some(slug) = first_non_empty_str(arguments, &["slug"]) {
                req.insert("slug".into(), json!(slug));
            }
            if let Some(agent_id) = first_non_empty_str(
                arguments,
                &["defaultAgentId", "default_agent_id", "agent_id", "agentId"],
            ) {
                req.insert("defaultAgentId".into(), json!(agent_id));
            }
            if let Some(model) = first_non_empty_str(
                arguments,
                &["defaultModel", "default_model", "model"],
            ) {
                req.insert("defaultModel".into(), json!(model));
            }
            if let Some(avatar) = first_non_empty_str(arguments, &["avatarJson", "avatar_json"]) {
                req.insert("avatarJson".into(), json!(avatar));
            }
            if let Some(is_sup) = arguments
                .get("isSupervisor")
                .or_else(|| arguments.get("is_supervisor"))
                .and_then(Value::as_bool)
            {
                req.insert("isSupervisor".into(), json!(is_sup));
            }
            if let Some(soul) = first_non_empty_str(
                arguments,
                &["soulMarkdown", "soul_markdown", "persona_prompt"],
            ) {
                req.insert("soulMarkdown".into(), json!(soul));
            }
            if let Some(memory) =
                first_non_empty_str(arguments, &["memoryMarkdown", "memory_markdown"])
            {
                req.insert("memoryMarkdown".into(), json!(memory));
            }
            if let Some(skip) = arguments
                .get("skipBootstrapGreeting")
                .or_else(|| arguments.get("skip_bootstrap_greeting"))
                .and_then(Value::as_bool)
            {
                req.insert("skipBootstrapGreeting".into(), json!(skip));
            }
            let attach_group_id =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id"])
                    .map(str::to_string);
            let attach_role = first_non_empty_str(arguments, &["role"])
                .map(normalize_group_v2_member_role)
                .unwrap_or("member")
                .to_string();
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.create",
                args: json!({ "request": Value::Object(req) }),
                follow_up_soul_bot_id: None,
                follow_up_soul: None,
                attach_group_id,
                attach_role,
            }))
        }
        "update" => {
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_bot(update) requires bot_id".to_string()));
            };
            let mut req = serde_json::Map::new();
            if let Some(name) = first_non_empty_str(arguments, &["name", "nickname"]) {
                req.insert("name".into(), json!(name));
            }
            if let Some(agent_id) = first_non_empty_str(
                arguments,
                &["defaultAgentId", "default_agent_id", "agent_id", "agentId"],
            ) {
                req.insert("defaultAgentId".into(), json!(agent_id));
            }
            if let Some(model) = first_non_empty_str(
                arguments,
                &["defaultModel", "default_model", "model"],
            ) {
                req.insert("defaultModel".into(), json!(model));
            }
            if let Some(avatar) = first_non_empty_str(arguments, &["avatarJson", "avatar_json"]) {
                req.insert("avatarJson".into(), json!(avatar));
            }
            if let Some(is_sup) = arguments
                .get("isSupervisor")
                .or_else(|| arguments.get("is_supervisor"))
                .and_then(Value::as_bool)
            {
                req.insert("isSupervisor".into(), json!(is_sup));
            }
            if let Some(status) = first_non_empty_str(arguments, &["status"]) {
                req.insert("status".into(), json!(status));
            }
            let follow_up_soul = first_non_empty_str(
                arguments,
                &["soulMarkdown", "soul_markdown", "persona_prompt"],
            )
            .map(str::to_string);
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.update",
                args: json!({
                    "botId": bot_id,
                    "request": Value::Object(req),
                }),
                follow_up_soul_bot_id: follow_up_soul.as_ref().map(|_| bot_id.to_string()),
                follow_up_soul,
                attach_group_id: None,
                attach_role: "member".to_string(),
            }))
        }
        "delete" => {
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_bot(delete) requires bot_id".to_string()));
            };
            let delete_home_dir = arguments
                .get("deleteHomeDir")
                .or_else(|| arguments.get("delete_home_dir"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.delete",
                args: json!({
                    "botId": bot_id,
                    "deleteHomeDir": delete_home_dir,
                }),
                follow_up_soul_bot_id: None,
                follow_up_soul: None,
                attach_group_id: None,
                attach_role: "member".to_string(),
            }))
        }
        _ => None,
    }
}

pub(super) fn map_manage_group_to_v2(arguments: &Value) -> Option<Result<GroupV2CommandPlan, String>> {
    let action = first_non_empty_str(arguments, &["action"])?;
    match action {
        "list" => {
            let mut args = serde_json::Map::new();
            if let Some(status) = first_non_empty_str(arguments, &["status"]) {
                args.insert("status".into(), json!(status));
            }
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.list",
                args: Value::Object(args),
            }))
        }
        "get" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id", "id"])
            else {
                return Some(Err("manage_group(get) requires group_id".to_string()));
            };
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.get",
                args: json!({ "groupId": group_id }),
            }))
        }
        "create" => {
            let Some(name) = first_non_empty_str(arguments, &["name"]) else {
                return Some(Err("manage_group(create) requires name".to_string()));
            };
            let mut input = serde_json::Map::new();
            input.insert("name".into(), json!(name));
            if let Some(slug) = first_non_empty_str(arguments, &["slug"]) {
                input.insert("slug".into(), json!(slug));
            }
            if let Some(mode) = first_non_empty_str(
                arguments,
                &["governanceMode", "governance_mode"],
            ) {
                input.insert(
                    "governanceMode".into(),
                    json!(normalize_group_v2_governance_mode(mode)),
                );
            }
            if let Some(tag_hue) = first_non_empty_str(arguments, &["tagHue", "tag_hue"]) {
                input.insert("tagHue".into(), json!(tag_hue));
            }
            if let Some(charter) = first_non_empty_str(
                arguments,
                &["charterMarkdown", "charter_markdown"],
            ) {
                input.insert("charterMarkdown".into(), json!(charter));
            }
            if let Some(members) = arguments.get("members").and_then(Value::as_array) {
                let normalized: Vec<Value> = members
                    .iter()
                    .filter_map(|entry| {
                        let bot_id = first_non_empty_str(entry, &["botId", "bot_id", "id"])?;
                        let role = first_non_empty_str(entry, &["role"])
                            .map(normalize_group_v2_member_role)
                            .unwrap_or("member");
                        Some(json!({ "botId": bot_id, "role": role }))
                    })
                    .collect();
                if !normalized.is_empty() {
                    input.insert("members".into(), Value::Array(normalized));
                }
            }
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.create",
                args: json!({ "input": Value::Object(input) }),
            }))
        }
        "rename" | "update" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id", "id"])
            else {
                return Some(Err(format!(
                    "manage_group({action}) requires group_id or space_id"
                )));
            };
            let mut input = serde_json::Map::new();
            if let Some(name) = first_non_empty_str(arguments, &["name"]) {
                input.insert("name".into(), json!(name));
            } else if action == "rename" {
                return Some(Err("manage_group(rename) requires name".to_string()));
            }
            if let Some(mode) = first_non_empty_str(
                arguments,
                &["governanceMode", "governance_mode"],
            ) {
                input.insert(
                    "governanceMode".into(),
                    json!(normalize_group_v2_governance_mode(mode)),
                );
            }
            if let Some(tag_hue) = first_non_empty_str(arguments, &["tagHue", "tag_hue"]) {
                input.insert("tagHue".into(), json!(tag_hue));
            }
            if let Some(status) = first_non_empty_str(arguments, &["status"]) {
                input.insert("status".into(), json!(status));
            }
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.update",
                args: json!({
                    "groupId": group_id,
                    "input": Value::Object(input),
                }),
            }))
        }
        "delete" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id", "id"])
            else {
                return Some(Err(
                    "manage_group(delete) requires group_id or space_id".to_string()
                ));
            };
            let delete_home_dir = arguments
                .get("deleteHomeDir")
                .or_else(|| arguments.get("delete_home_dir"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.delete",
                args: json!({
                    "groupId": group_id,
                    "deleteHomeDir": delete_home_dir,
                }),
            }))
        }
        "add_bot" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id"])
            else {
                return Some(Err(
                    "manage_group(add_bot) requires group_id or space_id".to_string()
                ));
            };
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_group(add_bot) requires bot_id".to_string()));
            };
            let role = first_non_empty_str(arguments, &["role"])
                .map(normalize_group_v2_member_role)
                .unwrap_or("member")
                .to_string();
            Some(Ok(GroupV2CommandPlan::MutateMembership {
                group_id: group_id.to_string(),
                op: GroupV2MemberOp::Add {
                    bot_id: bot_id.to_string(),
                    role,
                },
            }))
        }
        "remove_bot" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id"])
            else {
                return Some(Err(
                    "manage_group(remove_bot) requires group_id or space_id".to_string()
                ));
            };
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_group(remove_bot) requires bot_id".to_string()));
            };
            Some(Ok(GroupV2CommandPlan::MutateMembership {
                group_id: group_id.to_string(),
                op: GroupV2MemberOp::Remove {
                    bot_id: bot_id.to_string(),
                },
            }))
        }
        "set_lead" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id"])
            else {
                return Some(Err(
                    "manage_group(set_lead) requires group_id or space_id".to_string()
                ));
            };
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_group(set_lead) requires bot_id".to_string()));
            };
            Some(Ok(GroupV2CommandPlan::MutateMembership {
                group_id: group_id.to_string(),
                op: GroupV2MemberOp::SetLead {
                    bot_id: bot_id.to_string(),
                },
            }))
        }
        _ => None,
    }
}

pub(super) fn apply_group_v2_member_mutation(detail: &Value, op: &GroupV2MemberOp) -> Vec<Value> {
    let mut members: Vec<(String, String)> = detail
        .get("memberships")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let bot_id = first_non_empty_str(m, &["botId", "bot_id"])?.to_string();
                    let role = first_non_empty_str(m, &["role"])
                        .map(normalize_group_v2_member_role)
                        .unwrap_or("member")
                        .to_string();
                    Some((bot_id, role))
                })
                .collect()
        })
        .unwrap_or_default();

    match op {
        GroupV2MemberOp::Add { bot_id, role } => {
            if let Some((_, existing_role)) = members.iter_mut().find(|(id, _)| id == bot_id) {
                *existing_role = role.clone();
            } else {
                members.push((bot_id.clone(), role.clone()));
            }
        }
        GroupV2MemberOp::Remove { bot_id } => {
            members.retain(|(id, _)| id != bot_id);
        }
        GroupV2MemberOp::SetLead { bot_id } => {
            let mut found = false;
            for (id, role) in &mut members {
                if id == bot_id {
                    *role = "lead".to_string();
                    found = true;
                } else if role == "lead" {
                    *role = "member".to_string();
                }
            }
            if !found {
                members.push((bot_id.clone(), "lead".to_string()));
            }
        }
    }

    members
        .into_iter()
        .map(|(bot_id, role)| json!({ "botId": bot_id, "role": role }))
        .collect()
}

