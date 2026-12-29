//! Collaboration, feedback, approval, structured ask, and async secret-offer CLI domains:
//! `space`, `feedback`, `approval`, `secret`, and `ask` — routed directly via
//! `BrokerMessage` (`/internal/companion`).

use std::time::Duration;

use delegation_proto::{
    BrokerAskRequest, BrokerCollaborateRequest, BrokerCommitFeedbackRequest, BrokerFeedbackRequest,
    BrokerMessage, BrokerSecretRequest,
};
use serde_json::{Map, Value, json};

use crate::{
    args::ParsedArgs,
    client::HostClient,
    commands::{CommandOutput, insert_opt_str, insert_opt_string, insert_opt_u64},
    output::CliError,
};

pub async fn dispatch_space(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "list" => {
            let mut body = Map::new();
            insert_opt_str(
                &mut body,
                "space_id",
                args.pos(2)
                    .or_else(|| args.flag_any(&["space", "space-id"])),
            );
            client
                .call_companion(&BrokerMessage::Collaborate(BrokerCollaborateRequest {
                    token: client.broker_token(),
                    name: "list_spaces".to_string(),
                    arguments: Value::Object(body),
                }))
                .await?
        }
        "read" => {
            let space_id = args.req_pos(2, "space_id")?;
            let mut body = Map::new();
            body.insert("space_id".to_string(), json!(space_id));
            insert_opt_u64(&mut body, "since_seq", args.flag_u64("since-seq")?);
            insert_opt_u64(&mut body, "limit", args.flag_u64("limit")?);
            client
                .call_companion(&BrokerMessage::Collaborate(BrokerCollaborateRequest {
                    token: client.broker_token(),
                    name: "read_space_messages".to_string(),
                    arguments: Value::Object(body),
                }))
                .await?
        }
        "post" => {
            let space_id = args.req_pos(2, "space_id")?;
            let content = args
                .payload_flag("message")?
                .or(args.payload_flag("content")?)
                .ok_or_else(|| {
                    CliError::invalid_args("Missing required flag `--message <text|@file>`.")
                })?;
            let mut body = Map::new();
            body.insert("space_id".to_string(), json!(space_id));
            body.insert("content".to_string(), json!(content));
            body.insert(
                "operation_id".to_string(),
                json!(client.config().operation_id),
            );
            let recipients = args.flag_all("to");
            if !recipients.is_empty() {
                body.insert("to".to_string(), json!(recipients));
            }
            insert_opt_str(&mut body, "reply_to", args.flag("reply-to"));
            insert_opt_u64(&mut body, "delay_seconds", args.flag_u64("delay-seconds")?);
            client
                .call_companion(&BrokerMessage::Collaborate(BrokerCollaborateRequest {
                    token: client.broker_token(),
                    name: "post_space_message".to_string(),
                    arguments: Value::Object(body),
                }))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `space` subcommand `{other}`."),
                "Valid subcommands: list, read, post.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub async fn dispatch_feedback(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "check" => {
            client
                .call_companion(&BrokerMessage::Feedback(BrokerFeedbackRequest {
                    token: client.broker_token(),
                }))
                .await?
        }
        "commit" => {
            let mut ids = args.flag_all("id");
            if ids.is_empty() {
                ids.extend(args.positionals.iter().skip(2).cloned());
            }
            if ids.is_empty() {
                return Err(CliError::invalid_args(
                    "Provide at least one feedback ID via `--id <id>` or positional arguments.",
                ));
            }
            client
                .call_companion(&BrokerMessage::CommitFeedback(
                    BrokerCommitFeedbackRequest {
                        token: client.broker_token(),
                        ids,
                    },
                ))
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `feedback` subcommand `{other}`."),
                "Valid subcommands: check, commit.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub async fn dispatch_approval(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    if sub != "request" {
        return Err(CliError::invalid_args_with_hint(
            format!("Unknown `approval` subcommand `{sub}`."),
            "Use `dimo approval request --title <t> --summary <s> [--space <id>] [--async]`.",
        ));
    }
    let title = args.req_flag("title")?;
    let summary = args
        .payload_flag("summary")?
        .or(args.payload_flag("reason")?)
        .ok_or_else(|| CliError::invalid_args("Missing required flag `--summary <text|@file>`."))?;

    let mut body = Map::new();
    body.insert("action".to_string(), json!(title));
    body.insert("reason".to_string(), json!(summary));
    body.insert(
        "operation_id".to_string(),
        json!(client.config().operation_id),
    );
    if let Some(space_id) = args
        .flag_any(&["space", "space-id"])
        .or(client.config().conversation_id.as_deref())
    {
        body.insert("space_id".to_string(), json!(space_id));
    }
    insert_opt_str(&mut body, "command", args.flag("command"));
    if args.has_bool("async") {
        body.insert("async".to_string(), json!(true));
    }
    let data = client
        .call_companion(&BrokerMessage::Collaborate(BrokerCollaborateRequest {
            token: client.broker_token(),
            name: "request_approval".to_string(),
            arguments: Value::Object(body),
        }))
        .await?;
    Ok(CommandOutput::Structured(data))
}

pub async fn dispatch_secret(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    if sub != "offer" {
        return Err(CliError::invalid_args_with_hint(
            format!("Unknown `secret` subcommand `{sub}`."),
            "Use `dimo secret offer --key <name> --label <label> [--reason <r>] [--delivery secret_ref|file]`.",
        ));
    }

    let request_payload = if let Some(spec) = args.spec_file_flag("file")? {
        spec
    } else {
        let key = args.req_flag("key")?;
        let label = args.flag("label").unwrap_or(key);
        let title = args
            .flag("title")
            .map(str::to_string)
            .unwrap_or_else(|| format!("Provide {label}"));
        let mut field = Map::new();
        field.insert("id".to_string(), json!(key));
        field.insert("label".to_string(), json!(label));
        insert_opt_string(&mut field, "description", args.payload_flag("description")?);
        insert_opt_str(&mut field, "placeholder", args.flag("placeholder"));
        insert_opt_str(&mut field, "delivery", args.flag("delivery"));
        if args.has_bool("optional") {
            field.insert("required".to_string(), json!(false));
        } else {
            field.insert("required".to_string(), json!(true));
        }

        let mut body = Map::new();
        body.insert("title".to_string(), json!(title));
        insert_opt_string(&mut body, "reason", args.payload_flag("reason")?);
        insert_opt_str(&mut body, "scope", args.flag("scope"));
        body.insert("fields".to_string(), json!([Value::Object(field)]));
        Value::Object(body)
    };

    let spec = delegation_proto::validate_secret_request(&request_payload).map_err(|errors| {
        let violations: Vec<Value> = errors
            .iter()
            .map(|msg| json!({ "code": "invalid_secret_request", "message": msg }))
            .collect();
        CliError::from_host_error(
            Some(422),
            "invalid_secret_request",
            errors.join("; "),
            violations,
        )
    })?;
    let request = serde_json::to_value(&spec).map_err(|err| {
        CliError::runtime(
            "secret_serialize_error",
            format!("Failed to encode request_secret spec: {err}"),
        )
    })?;

    let data = client
        .call_companion(&BrokerMessage::RequestSecret(BrokerSecretRequest {
            token: client.broker_token(),
            request,
        }))
        .await?;
    Ok(CommandOutput::Structured(data))
}

/// Structured user clarification prompt (`dimo ask`) routed via `BrokerMessage::Ask`.
///
/// Accepts either:
/// - `--file <spec.json|->` (`{ "questions": [...] }` or `[...]`)
/// - `--question <q> [--header <h>] --option <label[::description]> --option <label[::description]> [--multi-select]`
pub async fn dispatch_ask(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let raw_payload = if let Some(spec) = args.spec_file_flag("file")? {
        spec
    } else {
        let question = args
            .payload_flag("question")?
            .or_else(|| args.pos(1).map(str::to_string))
            .ok_or_else(|| {
                CliError::invalid_args_with_hint(
                    "Missing required `--question <text>` (or `--file <questions.json|->`).",
                    "Example: dimo ask --question \"Which approach?\" --header \"Approach\" --option \"Patch\" --option \"Rewrite\"",
                )
            })?;
        let header = args
            .flag("header")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| "Question".to_string());
        let raw_options = args.flag_all("option");
        if raw_options.is_empty() {
            return Err(CliError::invalid_args_with_hint(
                "Missing required `--option <label>` flags (provide 2..=4 options, or use `--file`).",
                "Example: dimo ask --question \"Deploy now?\" --header \"Deploy\" --option \"Yes\" --option \"No\"",
            ));
        }
        let options: Vec<Value> = raw_options
            .into_iter()
            .map(|entry| match entry.split_once("::") {
                Some((label, desc)) => json!({
                    "label": label.trim(),
                    "description": desc.trim(),
                }),
                None => json!({ "label": entry.trim() }),
            })
            .collect();

        json!({
            "questions": [{
                "question": question,
                "header": header,
                "multiSelect": args.has_bool("multi-select"),
                "options": options,
            }]
        })
    };

    let questions = delegation_proto::parse_questions(&raw_payload).map_err(|err| {
        CliError::invalid_args_with_hint(
            err,
            "Provide 1..=4 questions, each with a header (<=12 chars) and 2..=4 options.",
        )
    })?;

    let timeout = Duration::from_secs(args.global.timeout_secs.unwrap_or(600));
    let data = client
        .call_companion_with_timeout(
            &BrokerMessage::Ask(BrokerAskRequest {
                token: client.broker_token(),
                questions,
            }),
            Some(timeout),
        )
        .await?;
    Ok(CommandOutput::Structured(data))
}
