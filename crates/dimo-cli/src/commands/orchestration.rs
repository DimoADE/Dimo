//! Orchestration CLI domains: `session`, `task`, `worktree`, `project`, and `env`.

use std::time::Duration;

use delegation_proto::{
    BrokerCollaborateRequest, BrokerMessage, BrokerSessionRequest, BrokerSessionWaitRequest,
    SessionHistoryRequest,
};
use serde_json::{Map, Value, json};

use crate::{
    args::ParsedArgs,
    client::HostClient,
    commands::{CommandOutput, insert_env_id, insert_opt_str, insert_opt_string, insert_opt_u64},
    output::CliError,
};

pub async fn dispatch_session(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "launch" => {
            if let Some(spec) = args.spec_file_flag("batch-file")? {
                let mut body = match spec {
                    Value::Array(threads) => {
                        let mut map = Map::new();
                        map.insert("threads".to_string(), Value::Array(threads));
                        map
                    }
                    Value::Object(map) => map,
                    _ => {
                        return Err(CliError::invalid_args(
                            "`--batch-file` must be a JSON object `{ \"threads\": [...] }` or JSON array.",
                        ));
                    }
                };
                if !body.contains_key("environment_id") {
                    insert_env_id(&mut body, args);
                }
                client
                    .call_mcp_tool("create_threads", Value::Object(body))
                    .await?
            } else {
                let agent = args.req_flag("agent")?;
                let mut target = Map::new();
                target.insert("agent_id".to_string(), json!(agent));
                insert_opt_str(
                    &mut target,
                    "provider_instance_id",
                    args.flag_any(&["provider", "provider-instance-id"]),
                );
                insert_opt_str(&mut target, "model", args.flag("model"));
                if let Some(opts) = args.json_flag("options")? {
                    target.insert("options".to_string(), opts);
                }

                let mut body = Map::new();
                body.insert("target".to_string(), Value::Object(target));
                insert_opt_str(
                    &mut body,
                    "project_id",
                    args.flag_any(&["project", "project-id"]),
                );
                if args.has_bool("scratch") {
                    body.insert("scratch".to_string(), json!(true));
                }
                insert_opt_str(&mut body, "title", args.flag("title"));
                if let Some(wt) = args.flag("worktree") {
                    let mut strategy = Map::new();
                    strategy.insert("kind".to_string(), json!(normalize_session_worktree(wt)));
                    insert_opt_str(&mut strategy, "base_ref", args.flag("base-ref"));
                    insert_opt_str(&mut strategy, "branch", args.flag("branch"));
                    insert_opt_str(&mut strategy, "worktree_path", args.flag("worktree-path"));
                    if args.has_bool("start-from-origin") {
                        strategy.insert("start_from_origin".to_string(), json!(true));
                    }
                    body.insert("workspace_strategy".to_string(), Value::Object(strategy));
                }
                insert_opt_str(&mut body, "runtime_mode", args.flag("runtime-mode"));
                insert_opt_str(&mut body, "interaction_mode", args.flag("interaction-mode"));
                let msg = args
                    .payload_flag("prompt")?
                    .or(args.payload_flag("message")?);
                insert_opt_string(&mut body, "message", msg);
                let attachments = args.flag_all("attachment");
                if !attachments.is_empty() {
                    body.insert("attachment_paths".to_string(), json!(attachments));
                }
                body.insert(
                    "client_request_id".to_string(),
                    json!(client.config().operation_id),
                );
                insert_env_id(&mut body, args);
                client
                    .call_mcp_tool("thread_launch", Value::Object(body))
                    .await?
            }
        }
        "list" => {
            if args.flag_any(&["workspace", "workspace-id"]).is_some()
                || args.flag("since-days").is_some()
            {
                let mut body = Map::new();
                insert_opt_str(
                    &mut body,
                    "project_id",
                    args.flag_any(&["project", "project-id"]),
                );
                insert_opt_str(
                    &mut body,
                    "workspace_id",
                    args.flag_any(&["workspace", "workspace-id"]),
                );
                insert_opt_u64(&mut body, "since_days", args.flag_u64("since-days")?);
                insert_opt_u64(&mut body, "limit", args.flag_u64("limit")?);
                client
                    .call_companion(&BrokerMessage::Collaborate(BrokerCollaborateRequest {
                        token: client.broker_token(),
                        name: "list_conversations".to_string(),
                        arguments: Value::Object(body),
                    }))
                    .await?
            } else {
                let mut body = Map::new();
                insert_opt_str(
                    &mut body,
                    "project_id",
                    args.flag_any(&["project", "project-id"]),
                );
                insert_opt_str(
                    &mut body,
                    "parent_conversation_id",
                    args.flag_any(&["parent", "parent-conversation-id"]),
                );
                insert_opt_str(&mut body, "status", args.flag("status"));
                insert_opt_str(&mut body, "query", args.flag("query"));
                insert_opt_u64(&mut body, "limit", args.flag_u64("limit")?);
                insert_env_id(&mut body, args);
                client
                    .call_mcp_tool("thread_list", Value::Object(body))
                    .await?
            }
        }
        "read" => {
            let conversation_id = args.req_pos(2, "conversation_id")?;
            let item_ids: Vec<String> = args
                .flag_all("item-id")
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !item_ids.is_empty() {
                client
                    .call_companion(&BrokerMessage::SessionInfo(BrokerSessionRequest {
                        token: client.broker_token(),
                        conversation_id: conversation_id.to_string(),
                        max_messages: 0,
                        history: SessionHistoryRequest {
                            item_ids,
                            ..Default::default()
                        },
                    }))
                    .await?
            } else {
                let mut body = Map::new();
                body.insert("conversation_id".to_string(), json!(conversation_id));
                insert_opt_u64(&mut body, "max_chars", args.flag_u64("max-chars")?);
                insert_opt_u64(&mut body, "limit", args.flag_u64("limit")?);
                if args.has_bool("tail") {
                    body.insert("tail".to_string(), json!(true));
                }
                insert_env_id(&mut body, args);
                client
                    .call_mcp_tool("thread_read", Value::Object(body))
                    .await?
            }
        }
        "send" => {
            let conversation_id = args.req_pos(2, "conversation_id")?;
            let message = args
                .payload_flag("message")?
                .or(args.payload_flag("prompt")?)
                .ok_or_else(|| {
                    CliError::invalid_args("Missing required flag `--message <text|@file>`.")
                })?;
            let mode = match args.flag("mode").unwrap_or("enqueue") {
                "normal" | "enqueue" => "enqueue",
                "steer" => "steer",
                other => {
                    return Err(CliError::invalid_args(format!(
                        "Invalid `--mode` value `{other}` (expected normal|enqueue|steer)."
                    )));
                }
            };
            let mut body = Map::new();
            body.insert("conversation_id".to_string(), json!(conversation_id));
            body.insert("message".to_string(), json!(message));
            body.insert("mode".to_string(), json!(mode));
            body.insert(
                "client_request_id".to_string(),
                json!(client.config().operation_id),
            );
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("thread_send", Value::Object(body))
                .await?
        }
        "wait" => {
            let conversation_id = args.req_pos(2, "conversation_id")?;
            let wait_secs = args.global.timeout_secs.unwrap_or(30);
            let timeout_ms = wait_secs.saturating_mul(1000).clamp(100, 60_000);
            let http_timeout = Duration::from_secs(wait_secs.saturating_add(10));

            if let Some(after_seq) = args.flag_u64("after-sequence")? {
                client
                    .call_companion_with_timeout(
                        &BrokerMessage::SessionWait(BrokerSessionWaitRequest {
                            token: client.broker_token(),
                            conversation_id: conversation_id.to_string(),
                            after_sequence: Some(after_seq as i64),
                            wait_ms: Some(timeout_ms),
                        }),
                        Some(http_timeout),
                    )
                    .await?
            } else {
                let mut body = Map::new();
                body.insert("conversation_ids".to_string(), json!([conversation_id]));
                body.insert("timeout_ms".to_string(), json!(timeout_ms));
                insert_env_id(&mut body, args);
                client
                    .call_mcp_tool_with_timeout(
                        "thread_wait",
                        Value::Object(body),
                        Some(http_timeout),
                    )
                    .await?
            }
        }
        "cancel" => {
            let conversation_id = args.req_pos(2, "conversation_id")?;
            let mut body = Map::new();
            body.insert("conversation_id".to_string(), json!(conversation_id));
            insert_opt_string(&mut body, "reason", args.payload_flag("reason")?);
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("thread_interrupt", Value::Object(body))
                .await?
        }
        "transfer" => {
            let source_id = args.req_pos(2, "conversation_id")?;
            let to_agent = args.flag_any(&["to-agent", "agent"]);
            let to_session = args.flag_any(&["to-session", "target-conversation-id"]);
            let action = args.flag("action").unwrap_or_else(|| {
                if to_session.is_some() {
                    "merge_back"
                } else {
                    "fork"
                }
            });
            let mut body = Map::new();
            body.insert("action".to_string(), json!(action));
            body.insert("source_conversation_id".to_string(), json!(source_id));
            insert_opt_str(&mut body, "target_conversation_id", to_session);
            insert_opt_str(&mut body, "agent_id", to_agent);
            insert_opt_str(&mut body, "title", args.flag("title"));
            insert_opt_string(&mut body, "summary", args.payload_flag("summary")?);
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("thread_transfer", Value::Object(body))
                .await?
        }
        "hand-to-bot" => {
            let conversation_id = args.req_pos(2, "conversation_id")?;
            let target_bot_id = args
                .flag_any(&["bot", "to-bot", "target-bot"])
                .ok_or_else(|| CliError::invalid_args("Missing required flag `--bot <bot_id>`."))?;
            let mut body = Map::new();
            body.insert("conversationId".to_string(), json!(conversation_id));
            body.insert("targetBotId".to_string(), json!(target_bot_id));
            insert_opt_str(&mut body, "title", args.flag("title"));
            insert_opt_string(&mut body, "note", args.payload_flag("note")?);
            client
                .call_command("bot_v2.session_hand_to_bot", Value::Object(body))
                .await?
        }
        "info" => {
            let conversation_id = args.pos(2).unwrap_or("").to_string();
            let max_messages = args.flag_u64("max-messages")?.unwrap_or(20).min(200) as u32;
            let history = SessionHistoryRequest {
                item_id: args.flag("item-id").map(str::to_string),
                after_item_id: args.flag("after-item-id").map(str::to_string),
                text_offset: args.flag_u64("text-offset")?.map(|v| v as usize),
                max_chars: args.flag_u64("max-chars")?.map(|v| v as usize),
                history_revision: args.flag_u64("history-revision")?.map(|v| v as i64),
                item_ids: Vec::new(),
            };
            client
                .call_companion(&BrokerMessage::SessionInfo(BrokerSessionRequest {
                    token: client.broker_token(),
                    conversation_id,
                    max_messages,
                    history,
                }))
                .await?
        }
        "create" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "role_id", args.flag_any(&["role", "role-id"]));
            insert_opt_str(&mut body, "agent_id", args.flag_any(&["agent", "agent-id"]));
            insert_opt_str(
                &mut body,
                "workspace_id",
                args.flag_any(&["workspace", "workspace-id"]),
            );
            insert_opt_str(&mut body, "title", args.flag("title"));
            insert_opt_string(&mut body, "prompt", args.payload_flag("prompt")?);
            insert_opt_str(&mut body, "mode_id", args.flag_any(&["mode", "mode-id"]));
            body.insert(
                "operation_id".to_string(),
                json!(client.config().operation_id),
            );
            if let Some(cfg) = args.json_flag("config")? {
                body.insert("config_values".to_string(), cfg);
            }
            client
                .call_companion(&BrokerMessage::Collaborate(BrokerCollaborateRequest {
                    token: client.broker_token(),
                    name: "create_conversation".to_string(),
                    arguments: Value::Object(body),
                }))
                .await?
        }
        "pending" => {
            let conversation_id = args.req_pos(2, "conversation_id")?;
            let mut body = Map::new();
            body.insert("conversation_id".to_string(), json!(conversation_id));
            if let Some(respond) = args.json_flag("respond")? {
                body.insert("action".to_string(), json!("respond"));
                if let Value::Object(map) = respond {
                    for (k, v) in map {
                        body.insert(k, v);
                    }
                } else {
                    body.insert("answers".to_string(), respond);
                }
            } else {
                body.insert("action".to_string(), json!("read"));
            }
            insert_opt_str(&mut body, "request_id", args.flag("request-id"));
            insert_opt_str(&mut body, "decision", args.flag("decision"));
            insert_opt_str(&mut body, "option_id", args.flag("option-id"));
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("pending_request", Value::Object(body))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `session` subcommand `{other}`."),
                "Valid subcommands: launch, list, read, send, wait, cancel, transfer, hand-to-bot, info, create, pending.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub async fn dispatch_task(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "delegate" => {
            let agent = args.req_flag("agent")?;
            let task = args.req_payload_flag("prompt")?;
            let mut target = Map::new();
            target.insert("agent_id".to_string(), json!(agent));
            insert_opt_str(
                &mut target,
                "provider_instance_id",
                args.flag_any(&["provider", "provider-instance-id"]),
            );
            insert_opt_str(&mut target, "model", args.flag("model"));
            insert_opt_str(
                &mut target,
                "project_id",
                args.flag_any(&["project", "project-id"]),
            );
            if let Some(env_id) = args
                .global
                .env
                .as_deref()
                .filter(|e| !e.is_empty() && *e != "local")
            {
                target.insert("environment_id".to_string(), json!(env_id));
            }
            if let Some(opts) = args.json_flag("options")? {
                target.insert("options".to_string(), opts);
            }

            let mut body = Map::new();
            body.insert("task".to_string(), json!(task));
            body.insert("target".to_string(), Value::Object(target));
            insert_opt_str(&mut body, "role", args.flag("role"));
            let isolation = args
                .flag("isolation")
                .or_else(|| args.flag("worktree").map(|_| "worktree"));
            insert_opt_str(&mut body, "isolation", isolation);
            if args.flag("branch").is_some()
                || args.flag("base-ref").is_some()
                || args.flag("worktree").is_some()
            {
                let mut wt = Map::new();
                insert_opt_str(&mut wt, "branch", args.flag("branch"));
                insert_opt_str(&mut wt, "base_ref", args.flag("base-ref"));
                if !wt.is_empty() {
                    body.insert("worktree".to_string(), Value::Object(wt));
                }
            }
            insert_opt_str(&mut body, "mode", args.flag("mode"));
            if let Some(secs) = args.global.timeout_secs {
                body.insert("timeout_ms".to_string(), json!(secs.saturating_mul(1000)));
            }
            body.insert(
                "client_request_id".to_string(),
                json!(client.config().operation_id),
            );
            client
                .call_mcp_tool("delegate_task", Value::Object(body))
                .await?
        }
        "status" => {
            let task_id = args.req_pos(2, "task_id")?;
            let mut body = Map::new();
            body.insert("run_id".to_string(), json!(task_id));
            if args.has_bool("wait") {
                body.insert("wait".to_string(), json!(true));
                if let Some(secs) = args.global.timeout_secs {
                    body.insert("timeout_ms".to_string(), json!(secs.saturating_mul(1000)));
                }
            }
            insert_env_id(&mut body, args);
            let timeout_override = args.has_bool("wait").then(|| {
                Duration::from_secs(args.global.timeout_secs.unwrap_or(60).saturating_add(10))
            });
            client
                .call_mcp_tool_with_timeout("task_status", Value::Object(body), timeout_override)
                .await?
        }
        "cancel" => {
            let task_id = args.req_pos(2, "task_id")?;
            let mut body = Map::new();
            body.insert("run_id".to_string(), json!(task_id));
            insert_opt_string(&mut body, "reason", args.payload_flag("reason")?);
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("task_cancel", Value::Object(body))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `task` subcommand `{other}`."),
                "Valid subcommands: delegate, status, cancel.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub async fn dispatch_worktree(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "status" => client.call_mcp_tool("worktree_status", json!({})).await?,
        "switch" => {
            let target = args.pos(2);
            let explicit_strategy = args.flag("strategy");
            let mut body = Map::new();

            let strategy = if let Some(s) = explicit_strategy {
                s
            } else if target == Some("root") {
                "root"
            } else if args.flag("workspace-id").is_some()
                || args.flag("worktree-path").is_some()
                || target.is_some_and(|t| t.contains('/') || t.contains('\\'))
            {
                "existing_worktree"
            } else {
                "new_worktree"
            };

            body.insert("strategy".to_string(), json!(strategy));
            if let Some(t) = target {
                if strategy == "existing_worktree" && args.flag("worktree-path").is_none() {
                    body.insert("worktree_path".to_string(), json!(t));
                } else if strategy == "new_worktree" && args.flag("branch").is_none() {
                    body.insert("branch".to_string(), json!(t));
                }
            }
            insert_opt_str(&mut body, "branch", args.flag("branch"));
            insert_opt_str(&mut body, "base_ref", args.flag("base-ref"));
            insert_opt_str(&mut body, "title", args.flag("title"));
            insert_opt_str(&mut body, "workspace_id", args.flag("workspace-id"));
            insert_opt_str(&mut body, "worktree_path", args.flag("worktree-path"));
            if args.has_bool("start-from-origin") {
                body.insert("start_from_origin".to_string(), json!(true));
            }
            if args.has_bool("include-uncommitted") {
                body.insert("include_uncommitted".to_string(), json!(true));
            }
            insert_opt_string(
                &mut body,
                "continuation_prompt",
                args.payload_flag("prompt")?,
            );
            client
                .call_mcp_tool("worktree_switch", Value::Object(body))
                .await?
        }
        other => {
            return crate::commands::workbench::dispatch_worktree_extended(other, args, client)
                .await;
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub async fn dispatch_project(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "list" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "query", args.flag("query"));
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("project_list", Value::Object(body))
                .await?
        }
        "read" => {
            let project_id = args.req_pos(2, "project_id")?;
            let mut body = Map::new();
            body.insert("project_id".to_string(), json!(project_id));
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("project_read", Value::Object(body))
                .await?
        }
        "create" => {
            let root_path = args.req_flag("path")?;
            let mut body = Map::new();
            body.insert("root_path".to_string(), json!(root_path));
            insert_opt_str(&mut body, "name", args.flag("name"));
            insert_opt_str(
                &mut body,
                "default_main_branch",
                args.flag_any(&["branch", "default-main-branch"]),
            );
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("project_create", Value::Object(body))
                .await?
        }
        "clone" => {
            let repo_url = args.req_flag("url")?;
            let mut body = Map::new();
            body.insert("repo_url".to_string(), json!(repo_url));
            if let Some(dest) = args.flag_any(&["dest", "destination", "path"]) {
                body.insert("destination_path".to_string(), json!(dest));
            }
            insert_opt_str(&mut body, "name", args.flag("name"));
            insert_opt_str(&mut body, "branch", args.flag("branch"));
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("project_clone", Value::Object(body))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `project` subcommand `{other}`."),
                "Valid subcommands: list, read, create, clone.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub async fn dispatch_env(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "capabilities" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "query", args.flag("query"));
            if args.has_bool("refresh") {
                body.insert("refresh".to_string(), json!(true));
            }
            insert_env_id(&mut body, args);
            client
                .call_mcp_tool("orchestrator_capabilities", Value::Object(body))
                .await?
        }
        "links" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "query", args.flag("query"));
            client
                .call_mcp_tool("environment_links", Value::Object(body))
                .await?
        }
        "topology" => {
            let mut body = Map::new();
            if args.has_bool("include-offline") {
                body.insert("include_offline_hosts".to_string(), json!(true));
            }
            if args.has_bool("include-unavailable") {
                body.insert("include_unavailable_agents".to_string(), json!(true));
            }
            client
                .call_mcp_tool("workspace_topology", Value::Object(body))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `env` subcommand `{other}`."),
                "Valid subcommands: capabilities, links, topology.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

fn normalize_session_worktree(raw: &str) -> &str {
    match raw.trim() {
        "new" | "new_worktree" | "worktree" => "worktree",
        "existing" | "existing_worktree" => "existing_worktree",
        "root" => "root",
        other => other,
    }
}
