//! Phase 2 Workbench CLI domains:
//! - Extended `dimo worktree` lifecycle (`list`, `show`, `create`, `rm`, `git-status`, `diff`, `ps`)
//! - `dimo file` (`open`, `diff`, `open-changed`)
//! - `dimo terminal` (`list`, `create`, `read`, `send`, `wait`, `close`)

use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Map, Value, json};

use crate::{
    args::ParsedArgs,
    client::HostClient,
    commands::{CommandOutput, insert_opt_str, insert_opt_string, insert_opt_u64},
    output::CliError,
};

/// Handle the extended Phase 2 `worktree` subcommands (`list`, `show`, `create`, `rm`,
/// `git-status`, `diff`, `ps`). `status` and `switch` remain in `orchestration.rs`.
pub async fn dispatch_worktree_extended(
    sub: &str,
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let data = match sub {
        "list" => {
            let project_id = args.flag_any(&["project", "project-id"]);
            let limit = args.flag_u64("limit")?;
            let mut body = Map::new();
            insert_opt_u64(&mut body, "limit", limit);

            let mut resp = if let Some(pid) = project_id {
                body.insert("projectId".to_string(), json!(pid));
                client
                    .call_command("get_project_workspaces", Value::Object(body))
                    .await?
            } else {
                client
                    .call_command("get_workspaces", Value::Object(body))
                    .await?
            };

            if let Some(max) = limit
                && let Some(arr) = resp.as_array_mut()
            {
                arr.truncate(max as usize);
            }
            resp
        }
        "show" => {
            let target = args.req_pos(2, "id|current")?;
            let workspace_id = resolve_workspace_id(Some(target), client).await?;
            client
                .call_command("get_workspace", json!({ "workspaceId": workspace_id }))
                .await?
        }
        "create" => {
            let project_id = args
                .flag_any(&["project", "project-id"])
                .ok_or_else(|| CliError::invalid_args("Missing required flag `--project <id>`."))?;
            let branch = args.req_flag("branch")?;
            let mut body = Map::new();
            body.insert("projectId".to_string(), json!(project_id));
            body.insert("branch".to_string(), json!(branch));
            insert_opt_str(&mut body, "baseRef", args.flag("base-ref"));
            insert_opt_str(&mut body, "title", args.flag("title"));
            insert_opt_str(&mut body, "name", args.flag("name"));

            let workspace = client
                .call_command("worktree_create", Value::Object(body))
                .await?;

            if let Some(agent_id) = args.flag_any(&["agent", "agent-id"]) {
                let ws_id = workspace
                    .get("id")
                    .or_else(|| workspace.get("workspaceId"))
                    .or_else(|| workspace.get("workspace_id"))
                    .and_then(Value::as_str);
                let mut conv_body = Map::new();
                conv_body.insert("agentId".to_string(), json!(agent_id));
                insert_opt_str(&mut conv_body, "workspaceId", ws_id);
                insert_opt_str(&mut conv_body, "projectId", Some(project_id));
                insert_opt_str(&mut conv_body, "title", args.flag("title"));
                insert_opt_string(&mut conv_body, "prompt", args.payload_flag("prompt")?);

                let conv_op_id = crate::client::derive_command_operation_id(
                    &client.config().operation_id,
                    "conv",
                );
                let conversation = client
                    .call_command_with_operation_id(
                        "conversation_create",
                        &conv_op_id,
                        Value::Object(conv_body),
                    )
                    .await?;
                json!({
                    "workspace": workspace,
                    "conversation": conversation,
                })
            } else {
                workspace
            }
        }
        "rm" | "remove" | "delete" => {
            let workspace_id = args.req_pos(2, "id")?;
            let force = args.has_bool("force");
            let mut body = Map::new();
            body.insert("workspaceId".to_string(), json!(workspace_id));
            if force {
                body.insert("force".to_string(), json!(true));
                body.insert("deleteBranches".to_string(), json!(true));
            }
            client
                .call_command("delete_workspace", Value::Object(body))
                .await?
        }
        "git-status" => {
            let workspace_id = resolve_workspace_id(args.pos(2), client).await?;
            let mut body = Map::new();
            body.insert("workspaceId".to_string(), json!(workspace_id));
            insert_opt_str(&mut body, "repoId", args.flag_any(&["repo", "repo-id"]));
            client
                .call_command("get_workspace_git_status", Value::Object(body))
                .await?
        }
        "diff" => {
            let workspace_id = resolve_workspace_id(args.pos(2), client).await?;
            let mut body = Map::new();
            body.insert("workspaceId".to_string(), json!(workspace_id));
            insert_opt_str(&mut body, "filePath", args.flag_any(&["file", "path"]));
            insert_opt_str(&mut body, "repoId", args.flag_any(&["repo", "repo-id"]));
            client
                .call_command("get_workspace_file_diffs", Value::Object(body))
                .await?
        }
        "ps" => {
            let mut body = Map::new();
            insert_opt_u64(&mut body, "limit", args.flag_u64("limit")?);
            insert_opt_str(
                &mut body,
                "projectId",
                args.flag_any(&["project", "project-id"]),
            );
            client
                .call_command("workspace_ps", Value::Object(body))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `worktree` subcommand `{other}`."),
                "Valid subcommands: status, switch, list, show, create, rm, git-status, diff, ps.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub(crate) async fn resolve_workspace_id(
    explicit: Option<&str>,
    client: &HostClient,
) -> Result<String, CliError> {
    if let Some(id) = explicit
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "current")
    {
        return Ok(id.to_string());
    }
    if let Ok(env_ws) = std::env::var("DIMO_WORKSPACE_ID") {
        let trimmed = env_ws.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if let Ok(status) = client.call_mcp_tool("worktree_status", json!({})).await
        && let Some(ws_id) = extract_workspace_id_from_status(&status)
    {
        return Ok(ws_id);
    }
    Err(CliError::invalid_args_with_hint(
        "Could not resolve current workspace ID from `DIMO_WORKSPACE_ID` or `worktree_status`.",
        "Pass an explicit `<workspace-id>` / `--workspace <uuid>`, or run `dimo worktree list --json` to list workspace UUIDs.",
    ))
}

fn extract_workspace_id_from_status(status: &Value) -> Option<String> {
    status
        .pointer("/current_workspace/workspace_id")
        .or_else(|| status.pointer("/current_workspace/id"))
        .or_else(|| status.pointer("/currentWorkspace/workspaceId"))
        .or_else(|| status.pointer("/currentWorkspace/id"))
        .or_else(|| status.get("workspace_id"))
        .or_else(|| status.get("workspaceId"))
        .or_else(|| status.pointer("/workspace/id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `dimo file open|diff|open-changed`
pub async fn dispatch_file(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "open" => {
            let path = args.req_pos(2, "path")?;
            let mut body = Map::new();
            body.insert("path".to_string(), json!(path));
            insert_opt_u64(&mut body, "line", args.flag_u64("line")?);
            insert_opt_u64(&mut body, "column", args.flag_u64("column")?);
            insert_opt_str(
                &mut body,
                "workspaceId",
                args.flag_any(&["workspace", "workspace-id"]),
            );
            body.insert("focus".to_string(), json!(args.has_bool("focus")));
            client
                .call_command("ui.open_file", Value::Object(body))
                .await?
        }
        "diff" => {
            let path = args.req_pos(2, "path")?;
            let mut body = Map::new();
            body.insert("path".to_string(), json!(path));
            body.insert("staged".to_string(), json!(args.has_bool("staged")));
            insert_opt_str(
                &mut body,
                "workspaceId",
                args.flag_any(&["workspace", "workspace-id"]),
            );
            body.insert("focus".to_string(), json!(args.has_bool("focus")));
            client
                .call_command("ui.open_diff", Value::Object(body))
                .await?
        }
        "open-changed" => {
            let mode = args.flag("mode").unwrap_or("diff");
            if !matches!(mode, "edit" | "diff" | "both") {
                return Err(CliError::invalid_args(format!(
                    "Invalid `--mode` value `{mode}` for `file open-changed` (expected edit|diff|both)."
                )));
            }
            let mut body = Map::new();
            body.insert("mode".to_string(), json!(mode));
            insert_opt_str(
                &mut body,
                "workspaceId",
                args.flag_any(&["workspace", "workspace-id"]),
            );
            body.insert("focus".to_string(), json!(args.has_bool("focus")));
            client
                .call_command("ui.open_changed_files", Value::Object(body))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `file` subcommand `{other}`."),
                "Valid subcommands: open, diff, open-changed.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

/// `dimo terminal list|create|read|send|wait|close`
pub async fn dispatch_terminal(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "list" => {
            let mut body = Map::new();
            insert_opt_str(
                &mut body,
                "workspaceId",
                args.flag_any(&["workspace", "workspace-id"]),
            );
            client
                .call_command("terminal_list", Value::Object(body))
                .await?
        }
        "create" => {
            let workspace_id =
                resolve_workspace_id(args.flag_any(&["workspace", "workspace-id"]), client).await?;
            let mut body = Map::new();
            body.insert("workspaceId".to_string(), json!(workspace_id));
            insert_opt_str(&mut body, "title", args.flag("title"));
            if let Some(cmd) = args
                .payload_flag("command")?
                .or(args.payload_flag("initial-command")?)
            {
                body.insert("initialCommand".to_string(), json!(cmd));
            }
            insert_opt_str(&mut body, "cwd", args.flag("cwd"));
            client
                .call_command("create_terminal", Value::Object(body))
                .await?
        }
        "read" => {
            let terminal_id = args.req_pos(2, "terminal-id")?;
            let max_lines = args.flag_u64("lines")?.unwrap_or(200);
            let mut body = Map::new();
            body.insert("sessionId".to_string(), json!(terminal_id));
            body.insert("lines".to_string(), json!(max_lines));
            body.insert("decode".to_string(), json!(true));
            let resp = client
                .call_command("terminal_snapshot", Value::Object(body))
                .await?;
            normalize_terminal_read_output(terminal_id, resp, max_lines as usize)
        }
        "send" => {
            let terminal_id = args.req_pos(2, "terminal-id")?;
            let text = args.payload_flag("text")?;
            let enter = args.has_bool("enter");
            let interrupt = args.has_bool("interrupt");
            if text.is_none() && !enter && !interrupt {
                return Err(CliError::invalid_args(
                    "Provide at least one of `--text <str|@file|->`, `--enter`, or `--interrupt`.",
                ));
            }
            let mut body = Map::new();
            body.insert("terminalId".to_string(), json!(terminal_id));
            insert_opt_string(&mut body, "text", text);
            if enter {
                body.insert("enter".to_string(), json!(true));
            }
            if interrupt {
                body.insert("interrupt".to_string(), json!(true));
            }
            client
                .call_command("terminal_send", Value::Object(body))
                .await?
        }
        "wait" => {
            let terminal_id = args.req_pos(2, "terminal-id")?;
            let wait_for = args.req_flag("for")?;
            if !matches!(wait_for, "exit" | "idle" | "pattern") {
                return Err(CliError::invalid_args(format!(
                    "Invalid `--for` value `{wait_for}` for `terminal wait` (expected exit|idle|pattern)."
                )));
            }
            let pattern = args.flag("pattern");
            if wait_for == "pattern" && pattern.is_none() {
                return Err(CliError::invalid_args(
                    "`--pattern <regex>` is required when `--for pattern` is specified.",
                ));
            }
            let timeout_secs = args.global.timeout_secs.unwrap_or(30);
            let http_timeout = Duration::from_secs(timeout_secs.saturating_add(10));
            let mut body = Map::new();
            body.insert("terminalId".to_string(), json!(terminal_id));
            body.insert("waitFor".to_string(), json!(wait_for));
            insert_opt_str(&mut body, "pattern", pattern);
            body.insert("timeoutSecs".to_string(), json!(timeout_secs));
            client
                .call_command_with_timeout("terminal_wait", Value::Object(body), Some(http_timeout))
                .await?
        }
        "close" => {
            let terminal_id = args.req_pos(2, "terminal-id")?;
            client
                .call_command("close_terminal", json!({ "sessionId": terminal_id }))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `terminal` subcommand `{other}`."),
                "Valid subcommands: list, create, read, send, wait, close.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

fn normalize_terminal_read_output(terminal_id: &str, resp: Value, max_lines: usize) -> Value {
    if resp.get("excerpt").is_some() || resp.get("transport").is_some() {
        return resp;
    }
    let Some(raw_b64) = resp.get("data").and_then(Value::as_str) else {
        return resp;
    };
    let decoded_text = if raw_b64.is_empty() {
        String::new()
    } else {
        match BASE64.decode(raw_b64.as_bytes()) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(_) => raw_b64.to_string(),
        }
    };
    let clean = strip_ansi_sequences(&decoded_text).replace("\r\n", "\n");
    let all_lines: Vec<&str> = clean
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let total_lines = all_lines.len();
    let keep = max_lines.min(total_lines);
    let start = total_lines.saturating_sub(keep);
    let joined = all_lines[start..].join("\n");
    let excerpt = utils::secret_scanner::SecretScanner::redact_text(&joined, &[]);
    let alive = resp.get("alive").and_then(Value::as_bool).unwrap_or(false);
    let seq = resp.get("seq").and_then(Value::as_u64).unwrap_or(0);
    let truncated = resp
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || total_lines > keep;
    json!({
        "terminalId": terminal_id,
        "alive": alive,
        "seq": seq,
        "truncated": truncated,
        "linesReturned": keep,
        "totalLines": total_lines,
        "excerpt": excerpt,
    })
}

fn strip_ansi_sequences(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}
