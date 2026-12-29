//! Built-in Browser CLI domain (`browser` — 22 browser operations).

use std::{path::Path, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Map, Value, json};

use crate::{
    args::{ParsedArgs, resolve_payload},
    client::HostClient,
    commands::{CommandOutput, insert_opt_str, insert_opt_string, insert_opt_u64},
    output::CliError,
};

async fn call_browser_dispatch(
    client: &HostClient,
    operation: &str,
    input: Map<String, Value>,
) -> Result<Value, CliError> {
    client
        .call_command(
            "browser.dispatch",
            json!({
                "operation": operation,
                "input": Value::Object(input),
            }),
        )
        .await
}

pub async fn dispatch_browser(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let data = match sub {
        "tabs" => client.call_mcp_tool("browser_list_tabs", json!({})).await?,
        "open" => {
            let url = args.req_pos(2, "url")?;
            let mut body = Map::new();
            body.insert("url".to_string(), json!(url));
            insert_opt_str(
                &mut body,
                "profileId",
                args.flag_any(&["profile", "profile-id"]),
            );
            if args.has_bool("no-wait") {
                body.insert("waitForLoad".to_string(), json!(false));
            }
            client
                .call_mcp_tool("browser_open_tab", Value::Object(body))
                .await?
        }
        "navigate" => {
            let url = args.req_pos(2, "url")?;
            let mut body = Map::new();
            body.insert("url".to_string(), json!(url));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            if args.has_bool("no-wait") {
                body.insert("waitForLoad".to_string(), json!(false));
            }
            client
                .call_mcp_tool("browser_navigate", Value::Object(body))
                .await?
        }
        "close" => {
            let mut body = Map::new();
            if let Some(tab_id) = args.pos(2).or_else(|| args.flag_any(&["tab", "tab-id"])) {
                body.insert("tabId".to_string(), json!(tab_id));
            }
            client
                .call_mcp_tool("browser_close_tab", Value::Object(body))
                .await?
        }
        "snapshot" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            insert_opt_u64(&mut body, "maxChars", args.flag_u64("max-chars")?);
            client
                .call_mcp_tool("browser_snapshot", Value::Object(body))
                .await?
        }
        "console" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            insert_opt_u64(&mut body, "since", args.flag_u64("since")?);
            insert_opt_str(&mut body, "minLevel", args.flag("min-level"));
            insert_opt_u64(&mut body, "limit", args.flag_u64("limit")?);
            client
                .call_mcp_tool("browser_console_messages", Value::Object(body))
                .await?
        }
        "screenshot" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            insert_opt_str(&mut body, "generation", args.flag("generation"));
            insert_opt_str(&mut body, "ref", args.flag("ref"));
            insert_opt_u64(&mut body, "maxWidth", args.flag_u64("max-width")?);
            insert_opt_str(&mut body, "format", args.flag("format"));
            insert_opt_u64(&mut body, "overMs", args.flag_u64("over-ms")?);
            insert_opt_u64(&mut body, "everyMs", args.flag_u64("every-ms")?);
            if args.has_bool("reduced-motion") {
                body.insert("reducedMotion".to_string(), json!(true));
            }
            insert_opt_str(&mut body, "colorScheme", args.flag("color-scheme"));
            if let Some(out_path) = args.flag("out") {
                body.insert("outPath".to_string(), json!(out_path));
                body.insert("out".to_string(), json!(out_path));
                let resp = call_browser_dispatch(client, "screenshot", body).await?;
                finalize_screenshot_out_file(out_path, resp)?
            } else {
                client
                    .call_mcp_tool("browser_screenshot", Value::Object(body))
                    .await?
            }
        }
        "prefer" => {
            let mut body = Map::new();
            insert_opt_str(
                &mut body,
                "tabId",
                args.pos(2).or_else(|| args.flag_any(&["tab", "tab-id"])),
            );
            if args.has_bool("reduced-motion") {
                body.insert("reducedMotion".to_string(), json!(true));
            }
            insert_opt_str(&mut body, "colorScheme", args.flag("color-scheme"));
            if args.has_bool("no-settle") {
                body.insert("settle".to_string(), json!(false));
            }
            client
                .call_mcp_tool("browser_prefer", Value::Object(body))
                .await?
        }
        "click" => {
            let target_ref = args.req_pos(2, "ref")?;
            let mut body = Map::new();
            body.insert("ref".to_string(), json!(target_ref));
            insert_opt_str(&mut body, "generation", args.flag("generation"));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            insert_opt_str(&mut body, "button", args.flag("button"));
            insert_opt_str(&mut body, "expectUrl", args.flag("expect-url"));
            if args.has_bool("double-click") {
                body.insert("doubleClick".to_string(), json!(true));
            }
            client
                .call_mcp_tool("browser_click", Value::Object(body))
                .await?
        }
        "hover" => {
            let target_ref = args.req_pos(2, "ref")?;
            let mut body = Map::new();
            body.insert("ref".to_string(), json!(target_ref));
            insert_opt_str(&mut body, "generation", args.flag("generation"));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            client
                .call_mcp_tool("browser_hover", Value::Object(body))
                .await?
        }
        "type" => {
            let target_ref = args.req_pos(2, "ref")?;
            let mut body = Map::new();
            body.insert("ref".to_string(), json!(target_ref));
            insert_opt_str(&mut body, "generation", args.flag("generation"));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            insert_opt_str(&mut body, "expectUrl", args.flag("expect-url"));
            if let Some(secret_ref) = args.flag("secret-ref") {
                body.insert("secretRef".to_string(), json!(secret_ref));
            } else if args.has_bool("value-stdin") {
                let text = resolve_payload("-", "value-stdin")?;
                body.insert("text".to_string(), json!(text));
            } else if let Some(text) = args.payload_flag("text")? {
                body.insert("text".to_string(), json!(text));
            } else if let Some(pos_text) = args.pos(3) {
                body.insert(
                    "text".to_string(),
                    json!(resolve_payload(pos_text, "text")?),
                );
            } else {
                return Err(CliError::invalid_args(
                    "Provide text as positional argument, `--text <text|@file|->`, `--value-stdin`, or `--secret-ref <handle>`.",
                ));
            }
            if args.has_bool("submit") {
                body.insert("submit".to_string(), json!(true));
            }
            client
                .call_mcp_tool("browser_type", Value::Object(body))
                .await?
        }
        "press" => {
            let key = args.req_pos(2, "key")?;
            let mut body = Map::new();
            body.insert("key".to_string(), json!(key));
            insert_opt_str(&mut body, "generation", args.flag("generation"));
            insert_opt_str(&mut body, "ref", args.flag("ref"));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            insert_opt_str(&mut body, "expectUrl", args.flag("expect-url"));
            client
                .call_mcp_tool("browser_press_key", Value::Object(body))
                .await?
        }
        "select" => {
            let target_ref = args.req_pos(2, "ref")?;
            let value = args.pos(3).or_else(|| args.flag("value")).ok_or_else(|| {
                CliError::invalid_args("Missing required `<value>` for `browser select`.")
            })?;
            let mut body = Map::new();
            body.insert("ref".to_string(), json!(target_ref));
            body.insert("value".to_string(), json!(value));
            insert_opt_str(&mut body, "generation", args.flag("generation"));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            insert_opt_str(&mut body, "expectUrl", args.flag("expect-url"));
            client
                .call_mcp_tool("browser_select_option", Value::Object(body))
                .await?
        }
        "eval" => {
            let raw_code = args.pos(2).or_else(|| args.flag("code")).ok_or_else(|| {
                CliError::invalid_args("Missing required `<js|@file>` for `browser eval`.")
            })?;
            let code = resolve_payload(raw_code, "code")?;
            let mut body = Map::new();
            body.insert("code".to_string(), json!(code));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            insert_opt_str(&mut body, "expectUrl", args.flag("expect-url"));
            client
                .call_mcp_tool("browser_eval", Value::Object(body))
                .await?
        }
        "upload" => {
            let target_ref = args.flag("ref").or_else(|| args.pos(2)).ok_or_else(|| {
                CliError::invalid_args("Missing required `--ref <eN>` for `browser upload`.")
            })?;
            let mut files: Vec<String> = Vec::new();
            for entry in args
                .flag_all("files")
                .into_iter()
                .chain(args.flag_all("file"))
            {
                for piece in entry.split(',') {
                    let trimmed = piece.trim();
                    if !trimmed.is_empty() {
                        files.push(trimmed.to_string());
                    }
                }
            }
            if files.is_empty() {
                return Err(CliError::invalid_args(
                    "Missing required `--files <p1,p2,...>` for `browser upload`.",
                ));
            }
            let mut body = Map::new();
            body.insert("ref".to_string(), json!(target_ref));
            body.insert("files".to_string(), json!(files));
            insert_opt_str(&mut body, "generation", args.flag("generation"));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            insert_opt_str(&mut body, "expectUrl", args.flag("expect-url"));
            call_browser_dispatch(client, "browser_upload", body).await?
        }
        "dialog" => {
            let action = args.req_pos(2, "accept|dismiss")?;
            if !matches!(action, "accept" | "dismiss") {
                return Err(CliError::invalid_args(format!(
                    "Invalid `browser dialog` action `{action}` (expected accept|dismiss)."
                )));
            }
            let mut body = Map::new();
            body.insert("action".to_string(), json!(action));
            insert_opt_string(&mut body, "text", args.payload_flag("text")?);
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            call_browser_dispatch(client, "browser_dialog", body).await?
        }
        "wait" => {
            let selector = args.flag("selector");
            let text = args.flag("text");
            let url = args.flag("url");
            let idle = args.has_bool("idle");
            if selector.is_none() && text.is_none() && url.is_none() && !idle {
                return Err(CliError::invalid_args(
                    "Provide at least one wait condition: `--selector`, `--text`, `--url`, or `--idle`.",
                ));
            }
            let mut body = Map::new();
            insert_opt_str(&mut body, "selector", selector);
            insert_opt_str(&mut body, "text", text);
            insert_opt_str(&mut body, "url", url);
            if idle {
                body.insert("idle".to_string(), json!(true));
            }
            let timeout_ms = args.flag_u64("timeout-ms")?.or(args.flag_u64("timeout")?);
            if let Some(ms) = timeout_ms {
                body.insert("timeoutMs".to_string(), json!(ms));
            }
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            let http_timeout =
                timeout_ms.map(|ms| Duration::from_secs((ms / 1000).saturating_add(15).max(30)));
            client
                .call_command_with_timeout(
                    "browser.dispatch",
                    json!({
                        "operation": "browser_wait",
                        "input": Value::Object(body),
                    }),
                    http_timeout,
                )
                .await?
        }
        "storage" => {
            let scope = args.req_pos(2, "local|session")?;
            if !matches!(scope, "local" | "session") {
                return Err(CliError::invalid_args(format!(
                    "Invalid `browser storage` scope `{scope}` (expected local|session)."
                )));
            }
            let action = args.req_pos(3, "get|set|clear")?;
            if !matches!(action, "get" | "set" | "clear") {
                return Err(CliError::invalid_args(format!(
                    "Invalid `browser storage` action `{action}` (expected get|set|clear)."
                )));
            }
            let key = args.flag("key");
            let value = args.payload_flag("value")?;
            if action == "set" && (key.is_none() || value.is_none()) {
                return Err(CliError::invalid_args(
                    "`browser storage set` requires both `--key <k>` and `--value <v>`.",
                ));
            }
            let mut body = Map::new();
            body.insert("scope".to_string(), json!(scope));
            body.insert("action".to_string(), json!(action));
            insert_opt_str(&mut body, "key", key);
            insert_opt_string(&mut body, "value", value);
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            call_browser_dispatch(client, "browser_storage", body).await?
        }
        "cookie" => {
            let action = args.req_pos(2, "list|get|set|clear")?;
            if !matches!(action, "list" | "get" | "set" | "clear") {
                return Err(CliError::invalid_args(format!(
                    "Invalid `browser cookie` action `{action}` (expected list|get|set|clear)."
                )));
            }
            let name = args.flag("name");
            let value = args.payload_flag("value")?;
            if action == "get" && name.is_none() {
                return Err(CliError::invalid_args(
                    "`browser cookie get` requires `--name <name>`.",
                ));
            }
            if action == "set" && (name.is_none() || value.is_none()) {
                return Err(CliError::invalid_args(
                    "`browser cookie set` requires both `--name <name>` and `--value <value>`.",
                ));
            }
            let mut body = Map::new();
            body.insert("action".to_string(), json!(action));
            insert_opt_str(&mut body, "domain", args.flag("domain"));
            insert_opt_str(&mut body, "name", name);
            insert_opt_string(&mut body, "value", value);
            insert_opt_str(&mut body, "url", args.flag("url"));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            call_browser_dispatch(client, "browser_cookie", body).await?
        }
        "pdf" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "outPath", args.flag("out"));
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            call_browser_dispatch(client, "browser_pdf", body).await?
        }
        "profile" => {
            let action = args.req_pos(2, "list|create|set|delete")?;
            if !matches!(action, "list" | "create" | "set" | "delete") {
                return Err(CliError::invalid_args(format!(
                    "Invalid `browser profile` action `{action}` (expected list|create|set|delete)."
                )));
            }
            let name = args
                .flag_any(&["name", "profile", "profile-id"])
                .or_else(|| args.pos(3));
            if matches!(action, "create" | "set" | "delete") && name.is_none() {
                return Err(CliError::invalid_args(format!(
                    "`browser profile {action}` requires `--name <id>`."
                )));
            }
            let mut body = Map::new();
            body.insert("action".to_string(), json!(action));
            insert_opt_str(&mut body, "name", name);
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            call_browser_dispatch(client, "browser_profile", body).await?
        }
        "annotations" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "tabId", args.flag_any(&["tab", "tab-id"]));
            call_browser_dispatch(client, "browser_annotations", body).await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `browser` subcommand `{other}`."),
                "Valid subcommands: tabs, open, navigate, close, snapshot, console, screenshot, prefer, click, hover, type, press, select, eval, upload, dialog, wait, storage, cookie, pdf, profile, annotations.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

fn finalize_screenshot_out_file(out_path: &str, resp: Value) -> Result<Value, CliError> {
    if resp.get("transport").is_some()
        || (resp.get("outPath").is_some() && resp.get("data").is_none())
    {
        return Ok(resp);
    }
    let Some(b64) = resp.get("data").and_then(Value::as_str) else {
        return Ok(resp);
    };
    let bytes = BASE64.decode(b64.trim().as_bytes()).map_err(|err| {
        CliError::runtime(
            "screenshot_decode_failed",
            format!("Failed to decode screenshot base64 payload: {err}"),
        )
    })?;
    let path = Path::new(out_path);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|err| {
            CliError::runtime(
                "screenshot_write_failed",
                format!(
                    "Failed to create screenshot output directory `{}`: {err}",
                    parent.display()
                ),
            )
        })?;
    }
    std::fs::write(path, &bytes).map_err(|err| {
        CliError::runtime(
            "screenshot_write_failed",
            format!("Failed to write screenshot to `{out_path}`: {err}"),
        )
    })?;

    let mut out = Map::new();
    out.insert("ok".to_string(), json!(true));
    if let Some(tab_id) = resp.get("tabId").cloned() {
        out.insert("tabId".to_string(), tab_id);
    }
    out.insert("outPath".to_string(), json!(out_path));
    out.insert("bytes".to_string(), json!(bytes.len()));
    if let Some(mime) = resp.get("mime").cloned() {
        out.insert("mime".to_string(), mime);
    }
    if let Some(width) = resp.get("width").cloned() {
        out.insert("width".to_string(), width);
    }
    if let Some(height) = resp.get("height").cloned() {
        out.insert("height".to_string(), height);
    }
    if let Some(url) = resp.get("url").cloned() {
        out.insert("url".to_string(), url);
    }
    Ok(Value::Object(out))
}
