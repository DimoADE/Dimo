//! Phase 4 Unified Plugin CLI (`dimo plugin` dual-track) and Isolated Plugin CLI
//! Extension Seam (`dimo x`).
//!
//! Zero Host privilege: `dimo-cli` contains zero plugin-ID special cases. All official
//! and third-party v4 plugins resolve identically through `plugin_cli_catalog` and
//! `plugin_cli_invoke`.

use std::{
    env,
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{Map, Value, json};

use crate::{
    args::{ParsedArgs, resolve_payload},
    client::HostClient,
    commands::{
        CommandOutput,
        host_ops::{extract_args_after_token, run_inherited},
        insert_opt_str, insert_opt_u64,
    },
    output::CliError,
    spec::PLUGIN_AUTHORING_SUBCOMMANDS,
};

/// Best-effort fetch of `plugin_cli_catalog` for `dimo agent-context` and `dimo x --help`.
/// Gracefully returns `None` when Host is offline or route is not mounted.
pub async fn fetch_plugin_cli_catalog_best_effort(client: &HostClient) -> Option<Value> {
    client.config().host_url.as_ref()?;
    client
        .call_command_with_timeout(
            "plugin_cli_catalog",
            json!({}),
            Some(Duration::from_secs(2)),
        )
        .await
        .ok()
}

/// `dimo plugin <runtime-subcommand | authoring-subcommand>`
pub async fn dispatch_plugin(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;

    // Local authoring track: delegate transparently to bundled `plugin-cli` via `node`.
    if PLUGIN_AUTHORING_SUBCOMMANDS.contains(&sub) {
        return dispatch_plugin_authoring(args);
    }

    // Host runtime track: call `HostCommandRegistry` directly.
    let data = match sub {
        "list" => {
            client
                .call_command("plugin_control_catalog", json!({}))
                .await?
        }
        "info" => {
            let plugin_id = args.req_pos(2, "plugin-id")?;
            client
                .call_command("plugin_product_detail", json!({ "pluginId": plugin_id }))
                .await?
        }
        "enable" => {
            let plugin_id = args.req_pos(2, "plugin-id")?;
            client
                .call_command(
                    "plugin_control_set_enabled",
                    json!({ "pluginId": plugin_id, "enabled": true }),
                )
                .await?
        }
        "disable" => {
            let plugin_id = args.req_pos(2, "plugin-id")?;
            client
                .call_command(
                    "plugin_control_set_enabled",
                    json!({ "pluginId": plugin_id, "enabled": false }),
                )
                .await?
        }
        "install" => {
            let source = args.req_pos(2, "path|owner/name")?;
            let conflict = args.flag("conflict");
            if is_local_plugin_source(source) {
                let mut body = Map::new();
                body.insert("path".to_string(), json!(source));
                insert_opt_str(&mut body, "conflict", conflict);
                client
                    .call_command("plugin_control_import", Value::Object(body))
                    .await?
            } else {
                let (owner, plugin_name) = match source.split_once('/') {
                    Some((o, p)) if !o.trim().is_empty() && !p.trim().is_empty() => {
                        (o.trim(), p.trim())
                    }
                    _ => ("dimo", source.trim()),
                };
                let mut body = Map::new();
                body.insert("owner".to_string(), json!(owner));
                body.insert("pluginName".to_string(), json!(plugin_name));
                insert_opt_str(&mut body, "tag", args.flag("tag"));
                insert_opt_str(&mut body, "conflict", conflict);
                client
                    .call_command("plugin_marketplace_install", Value::Object(body))
                    .await?
            }
        }
        "update" => {
            let plugin_id = args.req_pos(2, "plugin-id")?;
            client
                .call_command("plugin_control_update", json!({ "pluginId": plugin_id }))
                .await?
        }
        "uninstall" => {
            let plugin_id = args.req_pos(2, "plugin-id")?;
            let delete_data = args.has_bool("delete-data");
            client
                .call_command(
                    "plugin_control_uninstall",
                    json!({
                        "pluginId": plugin_id,
                        "retainData": !delete_data,
                    }),
                )
                .await?
        }
        "logs" => {
            let plugin_id = args.req_pos(2, "plugin-id")?;
            let tail = args.flag_u64("tail")?;
            let after = args.flag_u64("after")?.unwrap_or(0);
            let mut body = Map::new();
            body.insert("pluginId".to_string(), json!(plugin_id));
            body.insert("after".to_string(), json!(after));
            insert_opt_u64(&mut body, "tail", tail);
            let mut resp = client
                .call_command("plugin_control_logs", Value::Object(body))
                .await?;
            if let Some(limit) = tail
                && let Some(lines) = resp.get_mut("lines").and_then(Value::as_array_mut)
            {
                let max = limit as usize;
                if lines.len() > max {
                    let start = lines.len() - max;
                    *lines = lines.split_off(start);
                }
            }
            resp
        }
        "doctor" => {
            let plugin_id = args.req_pos(2, "plugin-id")?;
            client
                .call_command(
                    "plugin_control_diagnostics",
                    json!({ "pluginId": plugin_id }),
                )
                .await?
        }
        "marketplace" => {
            let mut body = Map::new();
            let positional_query = args
                .pos(2)
                .map(str::trim)
                .filter(|q| !q.is_empty() && !q.eq_ignore_ascii_case("list"));
            insert_opt_str(&mut body, "query", args.flag("query").or(positional_query));
            client
                .call_command("plugin_marketplace_catalog", Value::Object(body))
                .await?
        }
        "mcp-status" => {
            let mut body = Map::new();
            insert_opt_str(&mut body, "pluginId", args.pos(2));
            client
                .call_command("plugin_mcp_status", Value::Object(body))
                .await?
        }
        "invoke" => {
            let plugin_id = args.req_pos(2, "plugin-id")?;
            let command = args.req_pos(3, "command")?;
            let payload = args
                .json_flag("payload")?
                .or(args.json_flag("input")?)
                .unwrap_or(Value::Null);
            client
                .call_command(
                    "plugin_command_invoke",
                    json!({
                        "pluginId": plugin_id,
                        "command": command,
                        "input": payload,
                    }),
                )
                .await?
        }
        "cli-alias" => dispatch_plugin_cli_alias(args, client).await?,
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `plugin` subcommand `{other}`."),
                "Runtime: list, info, enable, disable, install, update, uninstall, logs, doctor, marketplace, mcp-status, invoke, cli-alias. Authoring: init, validate, build, test, dev, reload, pack, toolchain, run.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

async fn dispatch_plugin_cli_alias(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<Value, CliError> {
    let action = args.pos(2).unwrap_or("list");
    match action {
        "list" => {
            client
                .call_command("plugin_cli_alias_list", json!({}))
                .await
        }
        "set" => {
            let namespace = args.req_pos(3, "namespace")?;
            let plugin = args.req_pos(4, "publisher/plugin-id")?;
            if !plugin.contains('/') {
                return Err(CliError::invalid_args(format!(
                    "Canonical plugin key `{plugin}` must be formatted as `<publisher>/<plugin-id>`."
                )));
            }
            client
                .call_command(
                    "plugin_cli_alias_set",
                    json!({
                        "namespace": namespace,
                        "plugin": plugin,
                    }),
                )
                .await
        }
        "clear" => {
            let namespace = args.req_pos(3, "namespace")?;
            client
                .call_command("plugin_cli_alias_clear", json!({ "namespace": namespace }))
                .await
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `plugin cli-alias` action `{other}`."),
            "Valid actions: list, set <namespace> <publisher/plugin-id>, clear <namespace>.",
        )),
    }
}

/// `dimo x [list | <namespace|publisher/plugin-id> <subcommand> [flags...]]`
pub async fn dispatch_x(args: &ParsedArgs, client: &HostClient) -> Result<CommandOutput, CliError> {
    let Some(target_raw) = args.pos(1) else {
        let catalog = client.call_command("plugin_cli_catalog", json!({})).await?;
        return Ok(CommandOutput::Structured(catalog));
    };

    if target_raw == "list" && args.pos(2).is_none() {
        let catalog = client.call_command("plugin_cli_catalog", json!({})).await?;
        return Ok(CommandOutput::Structured(catalog));
    }

    let subcommand = args.req_pos(2, "subcommand")?;
    let target = build_plugin_cli_target(target_raw)?;
    let arguments = collect_plugin_cli_arguments(args)?;

    let invoke_timeout = if args.flag("timeout").is_some() {
        None
    } else {
        Some(client.config().timeout.max(Duration::from_secs(210)))
    };
    let mut invoke_payload = json!({
        "target": target,
        "subcommand": subcommand,
        "arguments": arguments,
    });
    if let Some(conv_id) = client.config().conversation_id.as_deref()
        && !conv_id.trim().is_empty()
    {
        invoke_payload["conversationId"] = json!(conv_id.trim());
    }
    let data = client
        .call_command_with_timeout("plugin_cli_invoke", invoke_payload, invoke_timeout)
        .await?;
    Ok(CommandOutput::Structured(data))
}

/// Build the `{ kind: "canonical", plugin }` or `{ kind: "namespace", namespace }` target object.
pub fn build_plugin_cli_target(raw: &str) -> Result<Value, CliError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CliError::invalid_args(
            "Plugin target cannot be empty. Use `dimo x <namespace|publisher/plugin-id> <subcommand>`.",
        ));
    }
    if let Some((publisher, plugin_id)) = trimmed.split_once('/') {
        if publisher.trim().is_empty() || plugin_id.trim().is_empty() || plugin_id.contains('/') {
            return Err(CliError::invalid_args(format!(
                "Invalid canonical plugin target `{trimmed}`: expected `<publisher>/<plugin-id>`."
            )));
        }
        Ok(json!({
            "kind": "canonical",
            "plugin": trimmed,
        }))
    } else {
        Ok(json!({
            "kind": "namespace",
            "namespace": trimmed,
        }))
    }
}

/// Collect arbitrary `--flag val`, `--bool`, `@file`, `-` stdin, and `--value-stdin`
/// arguments for `dimo x <target> <subcommand> ...` into a JSON object.
pub fn collect_plugin_cli_arguments(args: &ParsedArgs) -> Result<Value, CliError> {
    let mut map = Map::new();

    // If `--payload <json|@file|->` was passed as a JSON object, seed the argument map first
    // so explicit `--flag` overrides can layer cleanly on top.
    if let Some(payload_val) = args.json_flag("payload")? {
        match payload_val {
            Value::Object(obj) => {
                for (k, v) in obj {
                    map.insert(k, v);
                }
            }
            other => {
                map.insert("payload".to_string(), other);
            }
        }
    }

    // Collect remaining value flags (skip global flags and already-consumed `payload`).
    for (name, values) in &args.flags {
        if matches!(name.as_str(), "env" | "timeout" | "payload") {
            continue;
        }
        if values.len() > 1 {
            let mut arr = Vec::with_capacity(values.len());
            for raw in values {
                arr.push(parse_dynamic_flag_value(name, raw)?);
            }
            map.insert(name.clone(), Value::Array(arr));
        } else if let Some(raw) = values.last() {
            map.insert(name.clone(), parse_dynamic_flag_value(name, raw)?);
        }
    }

    // Collect boolean flags (handling `--value-stdin` specially to read stdin without argv exposure).
    for name in &args.bools {
        if matches!(name.as_str(), "json" | "pretty" | "help") {
            continue;
        }
        if name == "value-stdin" {
            let text = resolve_payload("-", "value-stdin")?;
            if !map.contains_key("text") {
                map.insert("text".to_string(), json!(text));
            }
            if !map.contains_key("value") {
                map.insert("value".to_string(), json!(text));
            }
            continue;
        }
        map.insert(name.clone(), json!(true));
    }

    // Forward any trailing positional arguments beyond `<x> <target> <subcommand>`.
    if args.positionals.len() > 3 {
        let extra: Vec<Value> = args.positionals[3..]
            .iter()
            .map(|p| Value::String(p.clone()))
            .collect();
        map.insert("positionals".to_string(), Value::Array(extra));
    }

    Ok(Value::Object(map))
}

fn parse_dynamic_flag_value(flag_name: &str, raw: &str) -> Result<Value, CliError> {
    let resolved = resolve_payload(raw, flag_name)?;
    let trimmed = resolved.trim();
    let looks_json = (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'));
    if looks_json && let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
        return Ok(parsed);
    }
    Ok(Value::String(resolved))
}

fn is_local_plugin_source(source: &str) -> bool {
    let trimmed = source.trim();
    if trimmed.starts_with('.')
        || trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.starts_with('~')
        || trimmed.ends_with(".vxp")
        || trimmed.ends_with(".zip")
        || trimmed.ends_with(".tgz")
        || trimmed.ends_with(".tar.gz")
        || trimmed.ends_with(".dimo-plugin")
    {
        return true;
    }
    // Windows drive path (e.g. C:\... or C:/...)
    if trimmed.len() >= 3
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
        && matches!(trimmed.as_bytes()[2], b'\\' | b'/')
    {
        return true;
    }
    Path::new(trimmed).exists()
}

fn dispatch_plugin_authoring(args: &ParsedArgs) -> Result<CommandOutput, CliError> {
    let cli_js = locate_plugin_cli_js()?;
    let node_bin = locate_node_binary()?;
    let mut forward = vec![cli_js.display().to_string()];
    forward.extend(extract_args_after_token(&args.raw_args, "plugin"));
    run_inherited(&node_bin, &forward)
}

/// Locate the bundled `@dimoai/plugin-cli` JS entrypoint (`resources/plugin-cli/cli.js`
/// in packaged builds, or `packages/plugin-cli/dist/cli.js` in dev checkouts).
pub fn locate_plugin_cli_js() -> Result<PathBuf, CliError> {
    if let Some(explicit) = env::var_os("DIMO_PLUGIN_CLI_JS")
        && !explicit.is_empty()
    {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
    }

    let mut candidates = Vec::new();
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        // Packaged Electron / standalone sidecar layouts.
        candidates.push(dir.join("plugin-cli").join("cli.js"));
        candidates.push(dir.join("..").join("plugin-cli").join("cli.js"));
        candidates.push(
            dir.join("..")
                .join("resources")
                .join("plugin-cli")
                .join("cli.js"),
        );
        candidates.push(dir.join("..").join("..").join("plugin-cli").join("cli.js"));
        candidates.push(
            dir.join("..")
                .join("..")
                .join("packages")
                .join("plugin-cli")
                .join("dist")
                .join("cli.js"),
        );
        candidates.push(
            dir.join("..")
                .join("..")
                .join("..")
                .join("packages")
                .join("plugin-cli")
                .join("dist")
                .join("cli.js"),
        );
    }

    if let Ok(cwd) = env::current_dir() {
        candidates.push(
            cwd.join("packages")
                .join("plugin-cli")
                .join("dist")
                .join("cli.js"),
        );
        candidates.push(
            cwd.join("electron")
                .join("resources")
                .join("plugin-cli")
                .join("cli.js"),
        );
    }

    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Ok(found);
    }

    Err(CliError::not_found(
        "plugin_cli_not_found",
        "Could not locate bundled `plugin-cli` (`cli.js`) for local plugin authoring.",
    )
    .with_hint(
        "Build `@dimoai/plugin-cli` (`pnpm --filter @dimoai/plugin-cli build`) or set `DIMO_PLUGIN_CLI_JS`.",
    ))
}

fn locate_node_binary() -> Result<PathBuf, CliError> {
    if let Some(explicit) = env::var_os("DIMO_NODE_BIN")
        && !explicit.is_empty()
    {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
    }

    #[cfg(windows)]
    let names: &[&str] = &["node.exe", "node.cmd", "node"];
    #[cfg(not(windows))]
    let names: &[&str] = &["node"];

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }

    Err(CliError::not_found(
        "node_binary_not_found",
        "Node.js (`node`) is required for local plugin authoring commands (`dimo plugin init|build|...`).",
    )
    .with_hint("Install Node.js >= 20 and ensure `node` is on PATH, or set `DIMO_NODE_BIN`."))
}
