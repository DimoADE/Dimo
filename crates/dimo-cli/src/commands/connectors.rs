//! Phase 3 Built-in SaaS Connector CLI domains:
//! - Universal gateway: `dimo connector list | tools | call`
//! - Ergonomic shortcuts: `dimo google`, `dimo slack`, `dimo linear`, `dimo github`
//!
//! All calls route through `HostCommandRegistry` (`connector.list` and `connector.call`)
//! so OAuth tokens and API keys stay strictly inside Host `CredentialVault`.

use serde_json::{Map, Value, json};

use crate::{
    args::ParsedArgs,
    client::HostClient,
    commands::{CommandOutput, insert_bot_id, insert_opt_str, insert_opt_string, insert_opt_u64},
    output::CliError,
};

async fn call_connector_list(
    args: &ParsedArgs,
    client: &HostClient,
    provider: Option<&str>,
) -> Result<Value, CliError> {
    let mut body = Map::new();
    insert_bot_id(&mut body, args, client);
    insert_opt_str(&mut body, "provider", provider);
    client
        .call_command("connector.list", Value::Object(body))
        .await
}

async fn call_connector_tool(
    args: &ParsedArgs,
    client: &HostClient,
    provider: &str,
    tool: &str,
    arguments: Value,
) -> Result<Value, CliError> {
    let mut body = Map::new();
    body.insert("provider".to_string(), json!(provider));
    body.insert("tool".to_string(), json!(tool));
    body.insert("arguments".to_string(), arguments);
    insert_bot_id(&mut body, args, client);
    client
        .call_command("connector.call", Value::Object(body))
        .await
}

/// `dimo connector list|tools|call`
pub async fn dispatch_connector(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "list" => call_connector_list(args, client, args.flag("provider")).await?,
        "tools" => {
            let provider = args.req_pos(2, "provider")?;
            call_connector_list(args, client, Some(provider)).await?
        }
        "call" => {
            let provider = args.req_pos(2, "provider")?;
            let tool = args.req_pos(3, "tool")?;
            let arguments = args
                .json_flag("payload")?
                .or(args.json_flag("args")?)
                .unwrap_or_else(|| json!({}));
            call_connector_tool(args, client, provider, tool, arguments).await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `connector` subcommand `{other}`."),
                "Valid subcommands: list, tools, call.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

/// `dimo google status | mail ... | calendar ... | drive ... | docs ... | sheets ... | contacts ...`
pub async fn dispatch_google(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "status" => call_connector_list(args, client, Some("google")).await?,
        "mail" | "gmail" => dispatch_google_mail(args, client).await?,
        "calendar" | "cal" => dispatch_google_calendar(args, client).await?,
        "drive" => dispatch_google_drive(args, client).await?,
        "docs" => dispatch_google_docs(args, client).await?,
        "sheets" => dispatch_google_sheets(args, client).await?,
        "contacts" => dispatch_google_contacts(args, client).await?,
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `google` subcommand `{other}`."),
                "Valid subcommands: status, mail, calendar, drive, docs, sheets, contacts.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

async fn dispatch_google_mail(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let action = args.req_pos(2, "search|read|draft|send")?;
    match action {
        "search" => {
            let mut a = Map::new();
            insert_opt_str(&mut a, "query", args.pos(3).or_else(|| args.flag("query")));
            insert_opt_u64(
                &mut a,
                "max_results",
                args.flag_u64("max-results")?.or(args.flag_u64("limit")?),
            );
            call_connector_tool(
                args,
                client,
                "google",
                "gmail_search_messages",
                Value::Object(a),
            )
            .await
        }
        "read" => {
            let msg_id = args.req_pos(3, "message-id")?;
            call_connector_tool(
                args,
                client,
                "google",
                "gmail_get_message",
                json!({ "message_id": msg_id }),
            )
            .await
        }
        "draft" => {
            let to = args.req_flag("to")?;
            let subject = args.req_flag("subject")?;
            let body = args.req_payload_flag("body")?;
            let mut a = Map::new();
            a.insert("to".to_string(), json!(to));
            a.insert("subject".to_string(), json!(subject));
            a.insert("body".to_string(), json!(body));
            insert_opt_str(&mut a, "cc", args.flag("cc"));
            insert_opt_str(&mut a, "thread_id", args.flag("thread-id"));
            call_connector_tool(
                args,
                client,
                "google",
                "gmail_create_draft",
                Value::Object(a),
            )
            .await
        }
        "send" => {
            let draft_id = args.flag("draft-id");
            let to = args.flag("to");
            let subject = args.flag("subject");
            let body = args.payload_flag("body")?;
            if draft_id.is_none() && (to.is_none() || subject.is_none() || body.is_none()) {
                return Err(CliError::invalid_args(
                    "`google mail send` requires `--draft-id <id>` OR `--to <email> --subject <s> --body <text|@file|->`.",
                ));
            }
            let mut a = Map::new();
            insert_opt_str(&mut a, "draft_id", draft_id);
            insert_opt_str(&mut a, "to", to);
            insert_opt_str(&mut a, "subject", subject);
            insert_opt_string(&mut a, "body", body);
            insert_opt_str(&mut a, "cc", args.flag("cc"));
            insert_opt_str(&mut a, "thread_id", args.flag("thread-id"));
            call_connector_tool(
                args,
                client,
                "google",
                "gmail_send_message",
                Value::Object(a),
            )
            .await
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `google mail` action `{other}`."),
            "Valid actions: search, read, draft, send.",
        )),
    }
}

async fn dispatch_google_calendar(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<Value, CliError> {
    let action = args.req_pos(2, "list|create|update|delete")?;
    match action {
        "list" => {
            let mut a = Map::new();
            insert_opt_str(
                &mut a,
                "calendar_id",
                args.flag_any(&["calendar", "calendar-id"]),
            );
            insert_opt_str(&mut a, "time_min", args.flag("time-min"));
            insert_opt_str(&mut a, "time_max", args.flag("time-max"));
            insert_opt_str(&mut a, "query", args.flag("query"));
            insert_opt_u64(
                &mut a,
                "max_results",
                args.flag_u64("max-results")?.or(args.flag_u64("limit")?),
            );
            call_connector_tool(
                args,
                client,
                "google",
                "google_calendar_list_events",
                Value::Object(a),
            )
            .await
        }
        "create" => {
            let summary = args.flag_any(&["summary", "title"]).ok_or_else(|| {
                CliError::invalid_args("Missing required flag `--summary <title>`.")
            })?;
            let start = args.req_flag("start")?;
            let end = args.req_flag("end")?;
            let mut a = Map::new();
            insert_opt_str(
                &mut a,
                "calendar_id",
                args.flag_any(&["calendar", "calendar-id"]),
            );
            a.insert("summary".to_string(), json!(summary));
            a.insert("start".to_string(), json!(start));
            a.insert("end".to_string(), json!(end));
            insert_opt_string(&mut a, "description", args.payload_flag("description")?);
            insert_opt_str(&mut a, "location", args.flag("location"));
            let attendees = args.flag_all("attendee");
            if !attendees.is_empty() {
                a.insert("attendees".to_string(), json!(attendees));
            }
            call_connector_tool(
                args,
                client,
                "google",
                "google_calendar_create_event",
                Value::Object(a),
            )
            .await
        }
        "update" => {
            let event_id = args.req_pos(3, "event-id")?;
            let mut a = Map::new();
            a.insert("event_id".to_string(), json!(event_id));
            insert_opt_str(
                &mut a,
                "calendar_id",
                args.flag_any(&["calendar", "calendar-id"]),
            );
            insert_opt_str(&mut a, "summary", args.flag_any(&["summary", "title"]));
            insert_opt_str(&mut a, "start", args.flag("start"));
            insert_opt_str(&mut a, "end", args.flag("end"));
            insert_opt_string(&mut a, "description", args.payload_flag("description")?);
            insert_opt_str(&mut a, "location", args.flag("location"));
            call_connector_tool(
                args,
                client,
                "google",
                "google_calendar_update_event",
                Value::Object(a),
            )
            .await
        }
        "delete" => {
            let event_id = args.req_pos(3, "event-id")?;
            let mut a = Map::new();
            a.insert("event_id".to_string(), json!(event_id));
            insert_opt_str(
                &mut a,
                "calendar_id",
                args.flag_any(&["calendar", "calendar-id"]),
            );
            call_connector_tool(
                args,
                client,
                "google",
                "google_calendar_delete_event",
                Value::Object(a),
            )
            .await
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `google calendar` action `{other}`."),
            "Valid actions: list, create, update, delete.",
        )),
    }
}

async fn dispatch_google_drive(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let action = args.req_pos(2, "search|read")?;
    match action {
        "search" => {
            let mut a = Map::new();
            insert_opt_str(&mut a, "query", args.pos(3).or_else(|| args.flag("query")));
            insert_opt_u64(
                &mut a,
                "max_results",
                args.flag_u64("max-results")?.or(args.flag_u64("limit")?),
            );
            call_connector_tool(
                args,
                client,
                "google",
                "google_drive_search_files",
                Value::Object(a),
            )
            .await
        }
        "read" => {
            let file_id = args.req_pos(3, "file-id")?;
            call_connector_tool(
                args,
                client,
                "google",
                "google_drive_read_file",
                json!({ "file_id": file_id }),
            )
            .await
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `google drive` action `{other}`."),
            "Valid actions: search, read.",
        )),
    }
}

async fn dispatch_google_docs(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let action = args.req_pos(2, "append")?;
    if action != "append" {
        return Err(CliError::invalid_args_with_hint(
            format!("Unknown `google docs` action `{action}`."),
            "Use `dimo google docs append <document-id> --text <str|@file|->`.",
        ));
    }
    let document_id = args.req_pos(3, "document-id")?;
    let text = args.req_payload_flag("text")?;
    call_connector_tool(
        args,
        client,
        "google",
        "google_docs_append_text",
        json!({ "document_id": document_id, "text": text }),
    )
    .await
}

async fn dispatch_google_sheets(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let action = args.req_pos(2, "read|update")?;
    let spreadsheet_id = args.req_pos(3, "spreadsheet-id")?;
    let range = args.pos(4).or_else(|| args.flag("range")).ok_or_else(|| {
        CliError::invalid_args("Missing required `<range>` (e.g. Sheet1!A1:D20).")
    })?;
    match action {
        "read" => {
            call_connector_tool(
                args,
                client,
                "google",
                "google_sheets_read_range",
                json!({ "spreadsheet_id": spreadsheet_id, "range": range }),
            )
            .await
        }
        "update" => {
            let values = args.json_flag("values")?.ok_or_else(|| {
                CliError::invalid_args("Missing required flag `--values <2d-json-array|@file|->`.")
            })?;
            call_connector_tool(
                args,
                client,
                "google",
                "google_sheets_update_range",
                json!({
                    "spreadsheet_id": spreadsheet_id,
                    "range": range,
                    "values": values,
                }),
            )
            .await
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `google sheets` action `{other}`."),
            "Valid actions: read, update.",
        )),
    }
}

async fn dispatch_google_contacts(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<Value, CliError> {
    let action = args.req_pos(2, "search")?;
    if action != "search" {
        return Err(CliError::invalid_args_with_hint(
            format!("Unknown `google contacts` action `{action}`."),
            "Use `dimo google contacts search <query> [--limit <n>]`.",
        ));
    }
    let query = args.pos(3).or_else(|| args.flag("query")).ok_or_else(|| {
        CliError::invalid_args("Missing required `<query>` for `google contacts search`.")
    })?;
    let mut a = Map::new();
    a.insert("query".to_string(), json!(query));
    insert_opt_u64(&mut a, "limit", args.flag_u64("limit")?);
    call_connector_tool(
        args,
        client,
        "google",
        "google_contacts_search",
        Value::Object(a),
    )
    .await
}

/// `dimo slack status|channels|users|read|post|search`
pub async fn dispatch_slack(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "status" => call_connector_list(args, client, Some("slack")).await?,
        "channels" => {
            let mut a = Map::new();
            insert_opt_u64(&mut a, "limit", args.flag_u64("limit")?);
            call_connector_tool(
                args,
                client,
                "slack",
                "slack_list_channels",
                Value::Object(a),
            )
            .await?
        }
        "users" => {
            let mut a = Map::new();
            insert_opt_u64(&mut a, "limit", args.flag_u64("limit")?);
            call_connector_tool(args, client, "slack", "slack_list_users", Value::Object(a)).await?
        }
        "read" => {
            let channel_id = args.req_pos(2, "channel-id")?;
            let mut a = Map::new();
            a.insert("channel_id".to_string(), json!(channel_id));
            insert_opt_u64(&mut a, "limit", args.flag_u64("limit")?);
            call_connector_tool(
                args,
                client,
                "slack",
                "slack_read_channel_history",
                Value::Object(a),
            )
            .await?
        }
        "post" => {
            let channel_id = args.req_pos(2, "channel-id")?;
            let text = args
                .payload_flag("text")?
                .or(args.payload_flag("message")?)
                .ok_or_else(|| {
                    CliError::invalid_args("Missing required flag `--text <str|@file|->`.")
                })?;
            let mut a = Map::new();
            a.insert("channel_id".to_string(), json!(channel_id));
            a.insert("text".to_string(), json!(text));
            insert_opt_str(&mut a, "thread_ts", args.flag("thread-ts"));
            call_connector_tool(
                args,
                client,
                "slack",
                "slack_post_message",
                Value::Object(a),
            )
            .await?
        }
        "search" => {
            let query = args.pos(2).or_else(|| args.flag("query")).ok_or_else(|| {
                CliError::invalid_args("Missing required `<query>` for `slack search`.")
            })?;
            let mut a = Map::new();
            a.insert("query".to_string(), json!(query));
            insert_opt_u64(
                &mut a,
                "count",
                args.flag_u64("count")?.or(args.flag_u64("limit")?),
            );
            call_connector_tool(
                args,
                client,
                "slack",
                "slack_search_messages",
                Value::Object(a),
            )
            .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `slack` subcommand `{other}`."),
                "Valid subcommands: status, channels, users, read, post, search.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

/// `dimo linear status|teams|search|get|create|update|comment`
pub async fn dispatch_linear(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "status" => call_connector_list(args, client, Some("linear")).await?,
        "teams" => {
            call_connector_tool(args, client, "linear", "linear_list_teams", json!({})).await?
        }
        "search" => {
            let mut a = Map::new();
            insert_opt_str(&mut a, "query", args.pos(2).or_else(|| args.flag("query")));
            insert_opt_u64(&mut a, "limit", args.flag_u64("limit")?);
            call_connector_tool(
                args,
                client,
                "linear",
                "linear_search_issues",
                Value::Object(a),
            )
            .await?
        }
        "get" => {
            let id = args.req_pos(2, "issue-id")?;
            call_connector_tool(
                args,
                client,
                "linear",
                "linear_get_issue",
                json!({ "id": id }),
            )
            .await?
        }
        "create" => {
            let team_id = args.flag_any(&["team", "team-id"]).ok_or_else(|| {
                CliError::invalid_args("Missing required flag `--team <team-id>`.")
            })?;
            let title = args.req_flag("title")?;
            let mut a = Map::new();
            a.insert("team_id".to_string(), json!(team_id));
            a.insert("title".to_string(), json!(title));
            insert_opt_string(&mut a, "description", args.payload_flag("description")?);
            insert_opt_u64(&mut a, "priority", args.flag_u64("priority")?);
            call_connector_tool(
                args,
                client,
                "linear",
                "linear_create_issue",
                Value::Object(a),
            )
            .await?
        }
        "update" => {
            let issue_id = args.req_pos(2, "issue-id")?;
            let mut a = Map::new();
            a.insert("issue_id".to_string(), json!(issue_id));
            insert_opt_str(&mut a, "title", args.flag("title"));
            insert_opt_string(&mut a, "description", args.payload_flag("description")?);
            insert_opt_str(&mut a, "state_id", args.flag_any(&["state", "state-id"]));
            insert_opt_u64(&mut a, "priority", args.flag_u64("priority")?);
            call_connector_tool(
                args,
                client,
                "linear",
                "linear_update_issue",
                Value::Object(a),
            )
            .await?
        }
        "comment" => {
            let issue_id = args.req_pos(2, "issue-id")?;
            let body = args
                .payload_flag("body")?
                .or(args.payload_flag("message")?)
                .ok_or_else(|| {
                    CliError::invalid_args("Missing required flag `--body <text|@file|->`.")
                })?;
            call_connector_tool(
                args,
                client,
                "linear",
                "linear_add_comment",
                json!({ "issue_id": issue_id, "body": body }),
            )
            .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `linear` subcommand `{other}`."),
                "Valid subcommands: status, teams, search, get, create, update, comment.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

/// `dimo github status|repos|file|issues|issue-get|issue-create|comment|prs|runs`
pub async fn dispatch_github(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "status" => call_connector_list(args, client, Some("github")).await?,
        "repos" => {
            let mut a = Map::new();
            insert_opt_u64(
                &mut a,
                "per_page",
                args.flag_u64("per-page")?.or(args.flag_u64("limit")?),
            );
            call_connector_tool(
                args,
                client,
                "github",
                "github_list_repos",
                Value::Object(a),
            )
            .await?
        }
        "file" => {
            let (owner, repo) = parse_owner_repo(args, 2)?;
            let path = args.pos(3).or_else(|| args.flag("path")).ok_or_else(|| {
                CliError::invalid_args("Missing required `<path>` for `github file`.")
            })?;
            let mut a = Map::new();
            a.insert("owner".to_string(), json!(owner));
            a.insert("repo".to_string(), json!(repo));
            a.insert("path".to_string(), json!(path));
            insert_opt_str(&mut a, "git_ref", args.flag_any(&["ref", "git-ref"]));
            call_connector_tool(args, client, "github", "github_get_file", Value::Object(a)).await?
        }
        "issues" => {
            let query = args.pos(2).or_else(|| args.flag("query")).ok_or_else(|| {
                CliError::invalid_args("Missing required `<query>` for `github issues`.")
            })?;
            let mut a = Map::new();
            a.insert("query".to_string(), json!(query));
            insert_opt_u64(
                &mut a,
                "per_page",
                args.flag_u64("per-page")?.or(args.flag_u64("limit")?),
            );
            call_connector_tool(
                args,
                client,
                "github",
                "github_search_issues",
                Value::Object(a),
            )
            .await?
        }
        "issue-get" => {
            let (owner, repo) = parse_owner_repo(args, 2)?;
            let num_raw = args.req_pos(3, "number")?;
            let issue_number = num_raw.parse::<u64>().map_err(|_| {
                CliError::invalid_args(format!(
                    "Invalid issue number `{num_raw}` (expected positive integer)."
                ))
            })?;
            call_connector_tool(
                args,
                client,
                "github",
                "github_get_issue",
                json!({
                    "owner": owner,
                    "repo": repo,
                    "issue_number": issue_number,
                }),
            )
            .await?
        }
        "issue-create" => {
            let (owner, repo) = parse_owner_repo(args, 2)?;
            let title = args.req_flag("title")?;
            let mut a = Map::new();
            a.insert("owner".to_string(), json!(owner));
            a.insert("repo".to_string(), json!(repo));
            a.insert("title".to_string(), json!(title));
            insert_opt_string(&mut a, "body", args.payload_flag("body")?);
            let labels = args.flag_all("label");
            if !labels.is_empty() {
                a.insert("labels".to_string(), json!(labels));
            }
            call_connector_tool(
                args,
                client,
                "github",
                "github_create_issue",
                Value::Object(a),
            )
            .await?
        }
        "comment" => {
            let (owner, repo) = parse_owner_repo(args, 2)?;
            let num_raw = args.req_pos(3, "number")?;
            let issue_number = num_raw.parse::<u64>().map_err(|_| {
                CliError::invalid_args(format!(
                    "Invalid issue/PR number `{num_raw}` (expected positive integer)."
                ))
            })?;
            let body = args
                .payload_flag("body")?
                .or(args.payload_flag("message")?)
                .ok_or_else(|| {
                    CliError::invalid_args("Missing required flag `--body <text|@file|->`.")
                })?;
            call_connector_tool(
                args,
                client,
                "github",
                "github_add_comment",
                json!({
                    "owner": owner,
                    "repo": repo,
                    "issue_number": issue_number,
                    "body": body,
                }),
            )
            .await?
        }
        "prs" => {
            let (owner, repo) = parse_owner_repo(args, 2)?;
            let mut a = Map::new();
            a.insert("owner".to_string(), json!(owner));
            a.insert("repo".to_string(), json!(repo));
            insert_opt_str(&mut a, "state", args.flag("state"));
            insert_opt_u64(
                &mut a,
                "per_page",
                args.flag_u64("per-page")?.or(args.flag_u64("limit")?),
            );
            call_connector_tool(args, client, "github", "github_list_prs", Value::Object(a)).await?
        }
        "runs" => {
            let (owner, repo) = parse_owner_repo(args, 2)?;
            let mut a = Map::new();
            a.insert("owner".to_string(), json!(owner));
            a.insert("repo".to_string(), json!(repo));
            insert_opt_u64(
                &mut a,
                "per_page",
                args.flag_u64("per-page")?.or(args.flag_u64("limit")?),
            );
            call_connector_tool(
                args,
                client,
                "github",
                "github_list_workflow_runs",
                Value::Object(a),
            )
            .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `github` subcommand `{other}`."),
                "Valid subcommands: status, repos, file, issues, issue-get, issue-create, comment, prs, runs.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

fn parse_owner_repo(args: &ParsedArgs, pos_idx: usize) -> Result<(String, String), CliError> {
    if let (Some(owner), Some(repo)) = (args.flag("owner"), args.flag("repo")) {
        return Ok((owner.to_string(), repo.to_string()));
    }
    let raw = args.req_pos(pos_idx, "owner/repo")?;
    let Some((owner, repo)) = raw.split_once('/') else {
        return Err(CliError::invalid_args(format!(
            "Invalid repository `{raw}`: expected `<owner>/<repo>` (or pass `--owner` and `--repo`)."
        )));
    };
    let owner = owner.trim();
    let repo = repo.trim();
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return Err(CliError::invalid_args(format!(
            "Invalid repository `{raw}`: expected `<owner>/<repo>`."
        )));
    }
    Ok((owner.to_string(), repo.to_string()))
}
