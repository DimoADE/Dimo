//! Bot v2 CLI domains: `item`, `worker`, `bot`, and `group`.

use serde_json::{Map, Value, json};

use crate::{
    args::ParsedArgs,
    client::HostClient,
    commands::{CommandOutput, insert_bot_id, insert_opt_str, insert_opt_string, insert_opt_u64},
    output::CliError,
};

pub async fn dispatch_item(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "create" => {
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            body.insert("title".to_string(), json!(args.req_flag("title")?));
            insert_opt_string(&mut body, "summary", args.payload_flag("summary")?);
            insert_opt_str(&mut body, "priority", args.flag("priority"));
            insert_opt_str(&mut body, "status", args.flag("status"));
            insert_opt_str(&mut body, "group_id", args.flag_any(&["group", "group-id"]));
            insert_opt_str(
                &mut body,
                "parent_item_id",
                args.flag_any(&["parent", "parent-item-id"]),
            );
            insert_opt_str(&mut body, "source_kind", args.flag("source-kind"));
            insert_opt_str(&mut body, "source_ref", args.flag("source-ref"));
            insert_opt_string(
                &mut body,
                "needs_you_reason",
                args.payload_flag("needs-you-reason")?,
            );
            if let Some(payload) = args.json_flag("needs-you-payload")? {
                body.insert("needs_you_payload".to_string(), payload);
            }
            insert_opt_str(&mut body, "waiting_until", args.flag("waiting-until"));
            insert_opt_str(
                &mut body,
                "waiting_event_topic",
                args.flag("waiting-event-topic"),
            );
            client
                .call_mcp_tool("bot_item_create", Value::Object(body))
                .await?
        }
        "update" => {
            let item_id = args.req_pos(2, "item_id")?;
            let version = args.req_flag_u64("version")?;
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            body.insert("item_id".to_string(), json!(item_id));
            body.insert("expected_version".to_string(), json!(version));
            insert_opt_str(&mut body, "title", args.flag("title"));
            insert_opt_string(&mut body, "summary", args.payload_flag("summary")?);
            insert_opt_str(&mut body, "status", args.flag("status"));
            insert_opt_str(&mut body, "priority", args.flag("priority"));
            insert_opt_string(
                &mut body,
                "needs_you_reason",
                args.payload_flag("needs-you-reason")?,
            );
            if let Some(payload) = args.json_flag("needs-you-payload")? {
                body.insert("needs_you_payload".to_string(), payload);
            }
            insert_opt_str(&mut body, "waiting_until", args.flag("waiting-until"));
            insert_opt_str(
                &mut body,
                "waiting_event_topic",
                args.flag("waiting-event-topic"),
            );
            client
                .call_mcp_tool("bot_item_update", Value::Object(body))
                .await?
        }
        "list" => {
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            insert_opt_str(&mut body, "status", args.flag("status"));
            insert_opt_u64(&mut body, "limit", args.flag_u64("limit")?);
            client
                .call_mcp_tool("bot_item_list", Value::Object(body))
                .await?
        }
        "resolve" => {
            let item_id = args.req_pos(2, "item_id")?;
            let version = args.req_flag_u64("version")?;
            let status = args.flag("status").unwrap_or("done");
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            body.insert("item_id".to_string(), json!(item_id));
            body.insert("expected_version".to_string(), json!(version));
            body.insert("status".to_string(), json!(status));
            insert_opt_string(&mut body, "summary", args.payload_flag("summary")?);
            client
                .call_mcp_tool("bot_item_update", Value::Object(body))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `item` subcommand `{other}`."),
                "Valid subcommands: create, update, list, resolve.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub async fn dispatch_worker(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "dispatch" => {
            let item_id = args
                .flag_any(&["item", "item-id"])
                .ok_or_else(|| CliError::invalid_args("Missing required flag `--item <id>`."))?;
            let prompt = args.req_payload_flag("prompt")?;
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            body.insert("item_id".to_string(), json!(item_id));
            body.insert("prompt".to_string(), json!(prompt));
            insert_opt_str(
                &mut body,
                "role_label",
                args.flag_any(&["role", "role-label"]),
            );
            insert_opt_str(
                &mut body,
                "project",
                args.flag_any(&["project", "project-id"]),
            );
            if let Some(env_id) = args.global.env.as_deref().filter(|e| !e.is_empty()) {
                body.insert("host".to_string(), json!(env_id));
            }
            if let Some(wt) = args.flag("worktree") {
                body.insert("worktree".to_string(), json!(normalize_worker_worktree(wt)));
            }
            insert_opt_str(&mut body, "worktree_path", args.flag("worktree-path"));
            insert_opt_str(
                &mut body,
                "git_branch",
                args.flag_any(&["branch", "git-branch"]),
            );
            insert_opt_str(&mut body, "agent_id", args.flag_any(&["agent", "agent-id"]));
            insert_opt_str(&mut body, "model", args.flag_any(&["model", "model-id"]));
            insert_opt_str(
                &mut body,
                "completion_wake",
                args.flag_any(&["wake", "completion-wake"]),
            );
            let grants = args.flag_all("grant");
            if !grants.is_empty() {
                body.insert("connector_grants".to_string(), json!(grants));
            }
            client
                .call_mcp_tool("worker_dispatch", Value::Object(body))
                .await?
        }
        "batch-dispatch" => {
            let spec = args.req_spec_file_flag("file")?;
            let mut body = match spec {
                Value::Array(workers) => {
                    let mut map = Map::new();
                    map.insert("workers".to_string(), Value::Array(workers));
                    map
                }
                Value::Object(map) => map,
                _ => {
                    return Err(CliError::invalid_args(
                        "`--file` for `worker batch-dispatch` must be a JSON object `{ \"workers\": [...] }` or JSON array.",
                    ));
                }
            };
            if !body.contains_key("bot_id") {
                insert_bot_id(&mut body, args, client);
            }
            client
                .call_mcp_tool("worker_batch_dispatch", Value::Object(body))
                .await?
        }
        "inspect" => {
            let worker_run_id = args.req_pos(2, "worker_run_id")?;
            client
                .call_mcp_tool("worker_inspect", json!({ "worker_run_id": worker_run_id }))
                .await?
        }
        "steer" => {
            let worker_run_id = args.req_pos(2, "worker_run_id")?;
            let instruction = args
                .payload_flag("message")?
                .or(args.payload_flag("instruction")?)
                .ok_or_else(|| {
                    CliError::invalid_args("Missing required flag `--message <text|@file>`.")
                })?;
            client
                .call_mcp_tool(
                    "worker_steer",
                    json!({
                        "worker_run_id": worker_run_id,
                        "instruction": instruction,
                    }),
                )
                .await?
        }
        "respond" => {
            let worker_run_id = args.req_pos(2, "worker_run_id")?;
            let raw = args.flag_any(&["payload", "response"]).ok_or_else(|| {
                CliError::invalid_args("Missing required flag `--payload <json|@file>`.")
            })?;
            let resolved_text = crate::args::resolve_payload(raw, "payload")?;
            let response_val: Value = serde_json::from_str(&resolved_text)
                .unwrap_or_else(|_| Value::String(resolved_text));
            client
                .call_mcp_tool(
                    "worker_respond",
                    json!({
                        "worker_run_id": worker_run_id,
                        "response": response_val,
                    }),
                )
                .await?
        }
        "cancel" => {
            let worker_run_id = args.req_pos(2, "worker_run_id")?;
            let mut body = Map::new();
            body.insert("worker_run_id".to_string(), json!(worker_run_id));
            insert_opt_string(&mut body, "reason", args.payload_flag("reason")?);
            client
                .call_mcp_tool("worker_cancel", Value::Object(body))
                .await?
        }
        "transfer" => {
            let worker_run_id = args.req_pos(2, "worker_run_id")?;
            let target_bot_id =
                args.flag_any(&["to-bot", "bot", "target-bot"])
                    .ok_or_else(|| {
                        CliError::invalid_args("Missing required flag `--to-bot <bot_id>`.")
                    })?;
            let mut body = Map::new();
            body.insert("workerRunId".to_string(), json!(worker_run_id));
            body.insert("targetBotId".to_string(), json!(target_bot_id));
            insert_opt_string(&mut body, "note", args.payload_flag("note")?);
            client
                .call_command("bot_v2.worker_transfer", Value::Object(body))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `worker` subcommand `{other}`."),
                "Valid subcommands: dispatch, batch-dispatch, inspect, steer, respond, cancel, transfer.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub async fn dispatch_bot(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "offer" => {
            let provider = args.req_flag("provider")?;
            let reason = args
                .payload_flag("reason")?
                .unwrap_or_else(|| format!("Connect {provider} service for this Bot"));
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            body.insert("provider".to_string(), json!(provider));
            body.insert("reason".to_string(), json!(reason));
            insert_opt_str(
                &mut body,
                "connector_kind",
                args.flag_any(&["kind", "connector-kind"]),
            );
            insert_opt_str(
                &mut body,
                "suggested_binding_id",
                args.flag_any(&["binding", "suggested-binding-id"]),
            );
            insert_opt_str(&mut body, "name", args.flag("name"));
            insert_opt_str(
                &mut body,
                "endpoint_url",
                args.flag_any(&["endpoint", "endpoint-url"]),
            );
            if let Some(cfg) = args.json_flag("config")? {
                body.insert("suggested_config".to_string(), cfg);
            }
            insert_opt_str(
                &mut body,
                "suggested_account_id",
                args.flag_any(&["account", "account-id"]),
            );
            let allowed = args.flag_all("allow-tool");
            if !allowed.is_empty() {
                body.insert("suggested_allowed_tools".to_string(), json!(allowed));
            }
            if args.has_bool("inheritable") {
                body.insert("inheritable_by_workers".to_string(), json!(true));
            }
            client
                .call_mcp_tool("connector_offer", Value::Object(body))
                .await?
        }
        "google-setup" => dispatch_google_setup(args, client).await?,
        "memory" => dispatch_bot_memory(args, client).await?,
        "automation" => dispatch_bot_automation(args, client).await?,
        "notify" => {
            let message = args
                .payload_flag("message")?
                .or(args.payload_flag("body")?)
                .or(args.payload_flag("text")?)
                .ok_or_else(|| {
                    CliError::invalid_args("Missing required flag `--message <text|@file|->`.")
                })?;
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            if let Some(conv_id) = client.config().conversation_id.as_deref() {
                body.insert("conversationId".to_string(), json!(conv_id));
            }
            insert_opt_str(&mut body, "groupId", args.flag_any(&["group", "group-id"]));
            insert_opt_string(&mut body, "title", args.payload_flag("title")?);
            body.insert("message".to_string(), json!(message));
            insert_opt_str(&mut body, "level", args.flag_any(&["level", "kind"]));
            if args.has_bool("respect-focus") {
                body.insert("respectFocus".to_string(), json!(true));
            }
            client
                .call_command("bot_v2.notify", Value::Object(body))
                .await?
        }
        "list" => client.call_command("bot_v2.list", json!({})).await?,
        "get" => {
            let bot_id = args.req_pos(2, "bot_id")?;
            client
                .call_command("bot_v2.get", json!({ "botId": bot_id }))
                .await?
        }
        "create" => {
            let mut req = if let Some(Value::Object(map)) = args.spec_file_flag("file")? {
                map
            } else {
                Map::new()
            };
            if let Some(legacy_persona) = req.remove("personaPrompt")
                && !req.contains_key("soulMarkdown")
            {
                req.insert("soulMarkdown".to_string(), legacy_persona);
            }
            if let Some(name) = args.flag("name") {
                req.insert("name".to_string(), json!(name));
            } else if !req.contains_key("name") {
                return Err(CliError::invalid_args(
                    "Missing required flag `--name <name>` (or `--file <spec.json>`).",
                ));
            }
            insert_opt_str(&mut req, "slug", args.flag("slug"));
            insert_opt_str(
                &mut req,
                "defaultAgentId",
                args.flag_any(&["agent", "agent-id", "default-agent-id"]),
            );
            insert_opt_str(
                &mut req,
                "defaultModel",
                args.flag_any(&["model", "default-model"]),
            );
            let soul = match args.payload_flag("soul")? {
                Some(v) => Some(v),
                None => args.payload_flag("persona")?,
            };
            insert_opt_string(&mut req, "soulMarkdown", soul);
            client
                .call_command("bot_v2.create", json!({ "request": Value::Object(req) }))
                .await?
        }
        "update" => {
            let bot_id = args.req_pos(2, "bot_id")?;
            let mut body = if let Some(Value::Object(map)) = args.spec_file_flag("file")? {
                map
            } else {
                Map::new()
            };
            let file_soul = body
                .remove("soulMarkdown")
                .or_else(|| body.remove("personaPrompt"))
                .and_then(|v| v.as_str().map(str::to_string));
            let flag_soul = match args.payload_flag("soul")? {
                Some(v) => Some(v),
                None => args.payload_flag("persona")?,
            };
            let soul = flag_soul.or(file_soul);

            insert_opt_str(&mut body, "name", args.flag("name"));
            insert_opt_str(&mut body, "status", args.flag("status"));
            insert_opt_str(
                &mut body,
                "defaultAgentId",
                args.flag_any(&["agent", "agent-id", "default-agent-id"]),
            );
            insert_opt_str(
                &mut body,
                "defaultModel",
                args.flag_any(&["model", "default-model"]),
            );

            let has_metadata_fields = !body.is_empty();
            if has_metadata_fields {
                body.insert("botId".to_string(), json!(bot_id));
                let bot_res = client
                    .call_command("bot_v2.update", Value::Object(body))
                    .await?;
                if let Some(soul_content) = soul {
                    let soul_op = crate::client::derive_command_operation_id(
                        &client.config().operation_id,
                        "soul",
                    );
                    let soul_res = client
                        .call_command_with_operation_id(
                            "bot_v2.home_write_file",
                            &soul_op,
                            json!({
                                "botId": bot_id,
                                "relativePath": "SOUL.md",
                                "content": soul_content,
                            }),
                        )
                        .await?;
                    json!({
                        "bot": bot_res,
                        "soul": soul_res,
                    })
                } else {
                    bot_res
                }
            } else if let Some(soul_content) = soul {
                client
                    .call_command(
                        "bot_v2.home_write_file",
                        json!({
                            "botId": bot_id,
                            "relativePath": "SOUL.md",
                            "content": soul_content,
                        }),
                    )
                    .await?
            } else {
                body.insert("botId".to_string(), json!(bot_id));
                client
                    .call_command("bot_v2.update", Value::Object(body))
                    .await?
            }
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `bot` subcommand `{other}`."),
                "Valid subcommands: notify, offer, google-setup, memory, automation, list, get, create, update.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

async fn dispatch_google_setup(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let raw_action = args.pos(2).unwrap_or("show");
    let action = match raw_action {
        "status" | "show" => "show",
        "start" => "start",
        "step" => "step",
        "need-user" | "need_user" => "need_user",
        "answer" | "set" => "set",
        "check" | "done" => "done",
        "stop" | "fail" => "fail",
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `bot google-setup` action `{other}`."),
                "Valid actions: status, start, step, need-user, set, answer, check, stop.",
            ));
        }
    };
    let mut body = Map::new();
    insert_bot_id(&mut body, args, client);
    body.insert("action".to_string(), json!(action));
    insert_opt_str(&mut body, "step", args.flag("step"));
    insert_opt_str(&mut body, "status", args.flag("status"));
    insert_opt_string(&mut body, "note", args.payload_flag("note")?);
    insert_opt_str(&mut body, "account", args.flag("account"));
    if let Some(accounts) = args.json_flag("accounts")? {
        body.insert("accounts".to_string(), accounts);
    }
    insert_opt_str(&mut body, "kind", args.flag("kind"));
    insert_opt_str(
        &mut body,
        "project_id",
        args.flag_any(&["project-id", "project"]),
    );
    insert_opt_str(&mut body, "browser_page_id", args.flag("browser-page-id"));
    let services = args.flag_all("service");
    if !services.is_empty() {
        body.insert("services".to_string(), json!(services));
    }
    if args.has_bool("new-app") {
        body.insert("new_app".to_string(), json!(true));
    }
    insert_opt_string(&mut body, "error", args.payload_flag("error")?);
    client
        .call_mcp_tool("google_setup_control", Value::Object(body))
        .await
}

async fn dispatch_bot_memory(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let op = args.req_pos(2, "read|write|search")?;
    match op {
        "read" => {
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            if let Some(target) = args.flag("target") {
                body.insert("target".to_string(), json!(target));
            } else if let Some(path) = args.flag("path") {
                let (target, topic) = parse_memory_path(path);
                body.insert("target".to_string(), json!(target));
                if let Some(slug) = topic {
                    body.insert("topic".to_string(), json!(slug));
                }
            }
            insert_opt_str(&mut body, "topic", args.flag("topic"));
            insert_opt_u64(
                &mut body,
                "max_journal_lines",
                args.flag_u64("max-journal-lines")?,
            );
            if args.has_bool("unfenced") {
                body.insert("fenced".to_string(), json!(false));
            } else if args.has_bool("fenced") {
                body.insert("fenced".to_string(), json!(true));
            }
            client
                .call_mcp_tool("memory_read", Value::Object(body))
                .await
        }
        "write" => {
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            if let Some(target) = args.flag("target") {
                body.insert("target".to_string(), json!(target));
            } else if let Some(path) = args.flag("path") {
                let (target, topic) = parse_memory_path(path);
                body.insert("target".to_string(), json!(target));
                if let Some(slug) = topic {
                    body.insert("topic".to_string(), json!(slug));
                }
            }
            insert_opt_str(&mut body, "op", args.flag("op"));
            insert_opt_string(&mut body, "content", args.payload_flag("content")?);
            insert_opt_str(&mut body, "section", args.flag("section"));
            insert_opt_str(&mut body, "topic", args.flag("topic"));
            insert_opt_str(
                &mut body,
                "match_text",
                args.flag_any(&["match", "match-text"]),
            );
            insert_opt_string(&mut body, "reason", args.payload_flag("reason")?);
            if args.has_bool("undated") {
                body.insert("dated".to_string(), json!(false));
            } else if args.has_bool("dated") {
                body.insert("dated".to_string(), json!(true));
            }
            client
                .call_mcp_tool("memory_write", Value::Object(body))
                .await
        }
        "search" => {
            let query = args.pos(3).or_else(|| args.flag("query")).ok_or_else(|| {
                CliError::invalid_args("Missing required `<query>` for `bot memory search`.")
            })?;
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            body.insert("query".to_string(), json!(query));
            insert_opt_str(&mut body, "topic", args.flag("topic"));
            insert_opt_u64(&mut body, "limit", args.flag_u64("limit")?);
            if args.has_bool("unfenced") {
                body.insert("fenced".to_string(), json!(false));
            }
            client
                .call_mcp_tool("memory_search", Value::Object(body))
                .await
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `bot memory` subcommand `{other}`."),
            "Valid subcommands: read, write, search.",
        )),
    }
}

async fn dispatch_bot_automation(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<Value, CliError> {
    let op = args.req_pos(2, "list|upsert|delete")?;
    match op {
        "list" => {
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            client
                .call_mcp_tool("bot_automation_list", Value::Object(body))
                .await
        }
        "upsert" => {
            let mut body = if let Some(Value::Object(map)) = args.spec_file_flag("file")? {
                map
            } else {
                Map::new()
            };
            if !body.contains_key("bot_id") {
                insert_bot_id(&mut body, args, client);
            }
            insert_opt_str(
                &mut body,
                "automation_id",
                args.flag_any(&["id", "automation-id"]),
            );
            insert_opt_str(&mut body, "name", args.flag("name"));
            insert_opt_string(&mut body, "description", args.payload_flag("description")?);
            insert_opt_string(&mut body, "prompt", args.payload_flag("prompt")?);
            insert_opt_str(&mut body, "trigger_kind", args.flag("trigger-kind"));
            insert_opt_str(&mut body, "cron", args.flag("cron"));
            insert_opt_str(&mut body, "timezone", args.flag("timezone"));
            insert_opt_u64(&mut body, "every_seconds", args.flag_u64("every-seconds")?);
            insert_opt_str(&mut body, "fire_at", args.flag("fire-at"));
            insert_opt_str(&mut body, "source_kind", args.flag("source-kind"));
            let event_types = args.flag_all("event-type");
            if !event_types.is_empty() {
                body.insert("event_types".to_string(), json!(event_types));
            }
            if args.has_bool("weekdays-only") {
                body.insert("weekdays_only".to_string(), json!(true));
            }
            if args.has_bool("disabled") {
                body.insert("enabled".to_string(), json!(false));
            } else if args.has_bool("enabled") {
                body.insert("enabled".to_string(), json!(true));
            }
            insert_opt_str(&mut body, "conversation_scope", args.flag("scope"));
            client
                .call_mcp_tool("bot_automation_upsert", Value::Object(body))
                .await
        }
        "delete" => {
            let automation_id = args.req_pos(3, "automation_id")?;
            let mut body = Map::new();
            insert_bot_id(&mut body, args, client);
            body.insert("automation_id".to_string(), json!(automation_id));
            client
                .call_mcp_tool("bot_automation_delete", Value::Object(body))
                .await
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `bot automation` subcommand `{other}`."),
            "Valid subcommands: list, upsert, delete.",
        )),
    }
}

pub async fn dispatch_group(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "list" => client.call_command("group_v2.list", json!({})).await?,
        "get" => {
            let group_id = args.req_pos(2, "group_id")?;
            client
                .call_command("group_v2.get", json!({ "groupId": group_id }))
                .await?
        }
        "create" => {
            let mut req = if let Some(Value::Object(map)) = args.spec_file_flag("file")? {
                map
            } else {
                Map::new()
            };
            if let Some(legacy_desc) = req.remove("description")
                && !req.contains_key("charterMarkdown")
            {
                req.insert("charterMarkdown".to_string(), legacy_desc);
            }
            if let Some(name) = args.flag("name") {
                req.insert("name".to_string(), json!(name));
            } else if !req.contains_key("name") {
                return Err(CliError::invalid_args(
                    "Missing required flag `--name <name>` (or `--file <spec.json>`).",
                ));
            }
            let charter = match args.payload_flag("charter")? {
                Some(v) => Some(v),
                None => args.payload_flag("description")?,
            };
            insert_opt_string(&mut req, "charterMarkdown", charter);
            if let Some(members) = args.json_flag("members")? {
                req.insert("members".to_string(), members);
            }
            client
                .call_command("group_v2.create", json!({ "request": Value::Object(req) }))
                .await?
        }
        "update" => {
            let group_id = args.req_pos(2, "group_id")?;
            let mut body = if let Some(Value::Object(map)) = args.spec_file_flag("file")? {
                map
            } else {
                Map::new()
            };
            let file_charter = body
                .remove("charterMarkdown")
                .or_else(|| body.remove("description"))
                .and_then(|v| v.as_str().map(str::to_string));
            let flag_charter = match args.payload_flag("charter")? {
                Some(v) => Some(v),
                None => args.payload_flag("description")?,
            };
            let charter = flag_charter.or(file_charter);

            insert_opt_str(&mut body, "name", args.flag("name"));
            if let Some(members) = args.json_flag("members")? {
                body.insert("members".to_string(), members);
            }

            let has_metadata_fields = !body.is_empty();
            if has_metadata_fields {
                body.insert("groupId".to_string(), json!(group_id));
                let group_res = client
                    .call_command("group_v2.update", Value::Object(body))
                    .await?;
                if let Some(charter_content) = charter {
                    let charter_op = crate::client::derive_command_operation_id(
                        &client.config().operation_id,
                        "charter",
                    );
                    let charter_res = client
                        .call_command_with_operation_id(
                            "group_v2.charter_write",
                            &charter_op,
                            json!({
                                "groupId": group_id,
                                "content": charter_content,
                            }),
                        )
                        .await?;
                    json!({
                        "group": group_res,
                        "charter": charter_res,
                    })
                } else {
                    group_res
                }
            } else if let Some(charter_content) = charter {
                client
                    .call_command(
                        "group_v2.charter_write",
                        json!({
                            "groupId": group_id,
                            "content": charter_content,
                        }),
                    )
                    .await?
            } else {
                body.insert("groupId".to_string(), json!(group_id));
                client
                    .call_command("group_v2.update", Value::Object(body))
                    .await?
            }
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `group` subcommand `{other}`."),
                "Valid subcommands: list, get, create, update.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

fn normalize_worker_worktree(raw: &str) -> &str {
    match raw.trim() {
        "new" | "new_worktree" | "worktree" => "new_worktree",
        "existing" | "existing_worktree" => "existing_worktree",
        "root" => "root",
        "scratch" => "scratch",
        other => other,
    }
}

fn parse_memory_path(raw: &str) -> (&'static str, Option<String>) {
    let trimmed = raw.trim().trim_start_matches("./").replace('\\', "/");
    let lower = trimmed.to_ascii_lowercase();
    if lower == "soul.md" || lower == "soul" {
        return ("soul", None);
    }
    if lower == "memory/archive.md" || lower == "archive.md" || lower == "archive" {
        return ("archive", None);
    }
    if lower.starts_with("memory/journal") || lower == "journal" {
        return ("journal", None);
    }
    if lower == "snapshot" {
        return ("snapshot", None);
    }
    if let Some(rest) = trimmed
        .strip_prefix("memory/topics/")
        .or_else(|| trimmed.strip_prefix("topics/"))
    {
        let slug = rest.trim_end_matches(".md").trim();
        if !slug.is_empty() {
            return ("topic", Some(slug.to_string()));
        }
    }
    ("memory", None)
}
