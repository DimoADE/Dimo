//! Phase 1 Host lifecycle & agent discovery commands:
//! - `dimo open [--headless] [--wait-timeout <s=15>]`
//! - `dimo serve [args...]`
//! - `dimo host login|logout|status|pairing|tunnel ...`
//! - `dimo agent list|models|detail|install`

use std::{
    env,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use serde_json::{Map, Value, json};

use crate::{
    args::ParsedArgs,
    client::{HostClient, HostConfig},
    commands::CommandOutput,
    output::{CliError, ExitCode},
};

#[cfg(windows)]
const SERVER_BIN_NAME: &str = "dimo-server.exe";
#[cfg(not(windows))]
const SERVER_BIN_NAME: &str = "dimo-server";

const HOST_SUBCOMMANDS: &[&str] = &["login", "logout", "status", "pairing", "tunnel"];

/// `dimo open [--headless] [--wait-timeout <s=15>]`
pub async fn dispatch_open(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let headless = args.has_bool("headless");
    let wait_timeout_secs = args
        .flag_u64("wait-timeout")?
        .or(args.global.timeout_secs)
        .unwrap_or(15);

    if client.probe_reachable(Duration::from_secs(2)).await {
        return Ok(CommandOutput::Structured(json!({
            "alreadyRunning": true,
            "launched": false,
            "reachable": true,
            "mode": if headless { "headless" } else { "desktop" },
            "hostUrl": client.config().host_url,
            "ipcEndpoint": client.config().ipc_endpoint,
        })));
    }

    let (exe_path, launch_mode, spawn_args): (PathBuf, &str, Vec<&str>) = if headless {
        let server_bin = locate_dimo_server_binary()?;
        (server_bin, "headless", vec!["serve", "--local"])
    } else if let Some(desktop_bin) = locate_desktop_executable() {
        (desktop_bin, "desktop", Vec::new())
    } else {
        let server_bin = locate_dimo_server_binary()?;
        (server_bin, "headless_fallback", vec!["serve", "--local"])
    };

    spawn_detached(&exe_path, &spawn_args)?;

    let started = Instant::now();
    let deadline = started + Duration::from_secs(wait_timeout_secs);
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let fresh_cfg = HostConfig::discover(&args.global);
        let probe_client = if fresh_cfg.host_url.is_some() || fresh_cfg.broker_socket.is_some() {
            HostClient::new(fresh_cfg)
        } else {
            client.clone()
        };
        if probe_client.probe_reachable(Duration::from_secs(1)).await {
            return Ok(CommandOutput::Structured(json!({
                "alreadyRunning": false,
                "launched": true,
                "reachable": true,
                "mode": launch_mode,
                "executable": exe_path.display().to_string(),
                "hostUrl": probe_client.config().host_url,
                "ipcEndpoint": probe_client.config().ipc_endpoint,
                "elapsedMs": started.elapsed().as_millis() as u64,
            })));
        }
    }

    Err(CliError::transport_blocked(
        format!(
            "Launched `{}` ({launch_mode}) but Dimo Host did not become reachable within {wait_timeout_secs}s.",
            exe_path.display()
        ),
        "Inspect Dimo Host logs or retry with `--wait-timeout <seconds>`.",
    ))
}

/// `dimo serve [args...]` — delegates to sibling `dimo-server` forwarding `serve` + raw args.
pub fn dispatch_serve(args: &ParsedArgs) -> Result<CommandOutput, CliError> {
    let server_bin = locate_dimo_server_binary()?;
    let mut forward = vec!["serve".to_string()];
    forward.extend(extract_args_after_token(&args.raw_args, "serve"));
    run_inherited(&server_bin, &forward)
}

/// `dimo host login|logout|status|pairing|tunnel ...` — delegates cleanly to sibling `dimo-server`.
pub fn dispatch_host(args: &ParsedArgs) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    if !HOST_SUBCOMMANDS.contains(&sub) {
        return Err(CliError::invalid_args_with_hint(
            format!("Unknown `host` subcommand `{sub}`."),
            "Valid subcommands: login, logout, status, pairing, tunnel.",
        ));
    }
    let server_bin = locate_dimo_server_binary()?;
    let forward = strip_cli_output_flags(&extract_args_after_token(&args.raw_args, "host"));
    if args.global.json && sub != "login" {
        return run_captured_host_json(&server_bin, sub, &forward);
    }
    run_inherited(&server_bin, &forward)
}

/// Remove `dimo-cli` global output-formatting flags (`--json`, `--pretty`) before forwarding
/// arguments to `dimo-server`, which does not accept them.
pub fn strip_cli_output_flags(args: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut after_double_dash = false;
    for arg in args {
        if after_double_dash {
            out.push(arg.clone());
            continue;
        }
        if arg == "--" {
            after_double_dash = true;
            out.push(arg.clone());
            continue;
        }
        if arg == "--json"
            || arg.starts_with("--json=")
            || arg == "--pretty"
            || arg.starts_with("--pretty=")
        {
            continue;
        }
        out.push(arg.clone());
    }
    out
}

fn run_captured_host_json(
    server_bin: &Path,
    sub: &str,
    forward: &[String],
) -> Result<CommandOutput, CliError> {
    let output = Command::new(server_bin)
        .args(forward)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| {
            CliError::runtime(
                "delegate_spawn_failed",
                format!("Failed to execute `{}`: {err}", server_bin.display()),
            )
        })?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        let detail = stderr.trim();
        let fallback = stdout.trim();
        let message = if !detail.is_empty() {
            detail.to_string()
        } else if !fallback.is_empty() {
            fallback.to_string()
        } else {
            format!(
                "`dimo-server {sub}` exited with code {}",
                output.status.code().unwrap_or(1)
            )
        };
        return Err(CliError::runtime("host_command_failed", message));
    }
    if let Ok(parsed) = serde_json::from_str::<Value>(stdout.trim()) {
        return Ok(CommandOutput::Structured(parsed));
    }
    Ok(CommandOutput::Structured(parse_host_cli_stdout(
        sub,
        &stdout,
        stderr.trim(),
    )))
}

/// Parse plain-text output from `dimo-server status|tunnel|pairing|logout` into structured JSON.
pub fn parse_host_cli_stdout(sub: &str, stdout: &str, stderr: &str) -> Value {
    if sub == "status" {
        let mut host_id: Option<String> = None;
        let mut account: Option<String> = None;
        let mut custom_urls: Vec<String> = Vec::new();
        let mut published_endpoints: Vec<String> = Vec::new();
        let mut section: Option<&str> = None;
        for raw_line in stdout.lines() {
            let trimmed = raw_line.trim();
            if let Some(rest) = trimmed.strip_prefix("Host ID") {
                let val = rest.trim();
                if !val.is_empty() {
                    host_id = Some(val.to_string());
                }
                section = None;
            } else if let Some(rest) = trimmed.strip_prefix("Account") {
                let val = rest.trim();
                if !val.is_empty() {
                    account = Some(val.to_string());
                }
                section = None;
            } else if trimmed.starts_with("Custom public URLs") {
                section = Some("custom");
            } else if trimmed.starts_with("Published tunnel endpoints") {
                section = Some("published");
            } else if let Some(entry) = trimmed.strip_prefix("- ") {
                match section {
                    Some("custom") => custom_urls.push(entry.trim().to_string()),
                    Some("published") => published_endpoints.push(entry.trim().to_string()),
                    _ => {}
                }
            }
        }
        let mut obj = Map::new();
        obj.insert("subcommand".to_string(), json!("status"));
        obj.insert("hostId".to_string(), json!(host_id));
        obj.insert("account".to_string(), json!(account));
        obj.insert("customPublicUrls".to_string(), json!(custom_urls));
        obj.insert(
            "publishedTunnelEndpoints".to_string(),
            json!(published_endpoints),
        );
        obj.insert("output".to_string(), json!(stdout.trim()));
        if !stderr.is_empty() {
            obj.insert("stderr".to_string(), json!(stderr));
        }
        return Value::Object(obj);
    }

    let mut obj = Map::new();
    obj.insert("subcommand".to_string(), json!(sub));
    obj.insert("output".to_string(), json!(stdout.trim()));
    if !stderr.is_empty() {
        obj.insert("stderr".to_string(), json!(stderr));
    }
    Value::Object(obj)
}

/// `dimo agent list|models|detail|install`
pub async fn dispatch_agent(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    match sub {
        "list" => {
            let include_all = args.has_bool("all");
            let refresh = args.has_bool("refresh");
            let mut req = Map::new();
            if include_all {
                req.insert("all".to_string(), json!(true));
            }
            if refresh {
                req.insert("refresh".to_string(), json!(true));
            }

            let snapshots_op = crate::client::derive_command_operation_id(
                &client.config().operation_id,
                "catalogs",
            );
            let (raw_res, snapshots_res) = tokio::join!(
                client.call_command("agent_management_bar", Value::Object(req)),
                client.call_command_with_operation_id(
                    "agent_capability_catalogs_snapshot",
                    &snapshots_op,
                    json!({}),
                ),
            );
            let raw = raw_res?;

            // If Host returned an array of agent management views, normalize into a clean summary.
            if let Some(items) = raw.as_array() {
                let snapshots = snapshots_res.ok();

                let mut agents = Vec::new();
                for item in items {
                    let retired = item
                        .get("retired")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if retired && !include_all {
                        continue;
                    }
                    let agent_id = item
                        .get("agentId")
                        .or_else(|| item.get("agent_id"))
                        .or_else(|| item.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let display_name = item
                        .get("display_name")
                        .or_else(|| item.get("displayName"))
                        .or_else(|| item.get("name"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(agent_id);
                    let engine_mode = item
                        .get("engineMode")
                        .or_else(|| item.get("engine_mode"))
                        .or_else(|| item.get("runtimeKind"))
                        .or_else(|| item.get("runtime_kind"))
                        .or_else(|| item.get("protocol"))
                        .and_then(Value::as_str)
                        .unwrap_or("native");
                    let lifecycle = item
                        .get("lifecycle")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let installed = resolve_agent_installed(item, lifecycle.as_deref());
                    let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                    let auth_status = item
                        .get("authentication")
                        .filter(|v| !v.is_null())
                        .or_else(|| item.get("authStatus").filter(|v| !v.is_null()))
                        .or_else(|| item.get("auth_status").filter(|v| !v.is_null()))
                        .or_else(|| item.pointer("/auth/status").filter(|v| !v.is_null()))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let version = item
                        .get("runtime_version")
                        .filter(|v| !v.is_null())
                        .or_else(|| item.get("acp_version").filter(|v| !v.is_null()))
                        .or_else(|| {
                            item.pointer("/local_runtime/version")
                                .filter(|v| !v.is_null())
                        })
                        .or_else(|| {
                            item.pointer("/localRuntime/version")
                                .filter(|v| !v.is_null())
                        })
                        .or_else(|| item.get("version").filter(|v| !v.is_null()))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let executable_path = item
                        .pointer("/local_runtime/path")
                        .filter(|v| !v.is_null())
                        .or_else(|| item.pointer("/localRuntime/path").filter(|v| !v.is_null()))
                        .or_else(|| item.get("executablePath").filter(|v| !v.is_null()))
                        .or_else(|| item.get("executable_path").filter(|v| !v.is_null()))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let default_model = snapshots
                        .as_ref()
                        .and_then(|s| s.get(agent_id))
                        .map(extract_default_model)
                        .unwrap_or(Value::Null);

                    agents.push(json!({
                        "agentId": agent_id,
                        "displayName": display_name,
                        "engineMode": engine_mode,
                        "lifecycle": lifecycle,
                        "installed": installed,
                        "enabled": enabled,
                        "retired": retired,
                        "authStatus": auth_status,
                        "version": version,
                        "executablePath": executable_path,
                        "defaultModel": default_model,
                    }));
                }
                return Ok(CommandOutput::Structured(json!({
                    "count": agents.len(),
                    "agents": agents,
                })));
            }

            Ok(CommandOutput::Structured(raw))
        }
        "models" => {
            let agent_id = args.req_pos(2, "agent-id")?;
            let refresh = args.has_bool("refresh");
            let mut req = Map::new();
            req.insert("agentId".to_string(), json!(agent_id));
            if let Some(provider) = args.flag_any(&["provider", "provider-instance-id"]) {
                req.insert("providerInstanceId".to_string(), json!(provider));
            }

            let provider_op = crate::client::derive_command_operation_id(
                &client.config().operation_id,
                "provider-catalog",
            );
            let (catalog_res, provider_res) = tokio::join!(
                async {
                    if refresh {
                        let refreshed = client
                            .call_command(
                                "agent_refresh_capability_catalog",
                                Value::Object(req.clone()),
                            )
                            .await?;
                        if refreshed.is_object() {
                            Ok(refreshed)
                        } else {
                            let fetch_op = crate::client::derive_command_operation_id(
                                &client.config().operation_id,
                                "catalog",
                            );
                            client
                                .call_command_with_operation_id(
                                    "agent_capability_catalog",
                                    &fetch_op,
                                    Value::Object(req.clone()),
                                )
                                .await
                        }
                    } else {
                        client
                            .call_command("agent_capability_catalog", Value::Object(req.clone()))
                            .await
                    }
                },
                client.call_command_with_operation_id(
                    "agent_model_provider_catalog",
                    &provider_op,
                    Value::Object(req.clone()),
                ),
            );
            let catalog = catalog_res?;

            // If the catalog is a structured capability object (or null when uncached,
            // not a mock transport envelope), normalize exact model IDs, default model,
            // and reasoning/effort controls.
            if (catalog.is_object() || catalog.is_null()) && catalog.get("transport").is_none() {
                let provider_catalog = provider_res.ok();
                let summary =
                    normalize_agent_models_output(agent_id, &catalog, provider_catalog.as_ref());
                return Ok(CommandOutput::Structured(summary));
            }

            Ok(CommandOutput::Structured(catalog))
        }
        "detail" => {
            let agent_id = args.req_pos(2, "agent-id")?;
            let data = client
                .call_command("agent_management_detail", json!({ "agentId": agent_id }))
                .await?;
            Ok(CommandOutput::Structured(data))
        }
        "install" => {
            let agent_id = args.req_pos(2, "agent-id")?;
            let yes = args.has_bool("yes");
            let mut req = Map::new();
            req.insert("agentId".to_string(), json!(agent_id));
            if yes {
                req.insert("yes".to_string(), json!(true));
            }

            match client
                .call_command("agent_registry_add_and_install", Value::Object(req))
                .await
            {
                Ok(data) => Ok(CommandOutput::Structured(data)),
                Err(err) if err.exit_code == ExitCode::TransportBlocked => {
                    // Offline fallback: delegate to sibling `dimo-server install <agent-id> [--yes]`.
                    let server_bin = locate_dimo_server_binary()?;
                    let mut forward = vec!["install".to_string(), agent_id.to_string()];
                    if yes {
                        forward.push("--yes".to_string());
                    }
                    run_inherited(&server_bin, &forward)
                }
                Err(err) => Err(err),
            }
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `agent` subcommand `{other}`."),
            "Valid subcommands: list, models, detail, install.",
        )),
    }
}

fn resolve_agent_installed(item: &Value, lifecycle: Option<&str>) -> bool {
    if let Some(flag) = item
        .get("installed")
        .or_else(|| item.pointer("/runtime/installed"))
        .or_else(|| item.pointer("/localRuntime/installed"))
        .or_else(|| item.pointer("/local_runtime/installed"))
        .and_then(Value::as_bool)
    {
        return flag;
    }

    if let Some(state) = lifecycle.map(|s| s.to_ascii_lowercase()) {
        match state.as_str() {
            "ready" | "needs_auth" | "needs_config" | "needs_repair" | "updating" | "repairing" => {
                return true;
            }
            "uninstalled" | "retired" | "platform_unsupported" | "queued" | "installing" => {
                return false;
            }
            _ => {}
        }
    }

    item.pointer("/local_runtime/path")
        .or_else(|| item.pointer("/localRuntime/path"))
        .or_else(|| item.get("executablePath"))
        .or_else(|| item.get("executable_path"))
        .and_then(Value::as_str)
        .is_some_and(|p| !p.trim().is_empty())
}

fn catalog_option_entries(catalog: &Value) -> Vec<&Value> {
    let mut entries = Vec::new();
    for key in ["config_options", "configOptions", "controls"] {
        if let Some(arr) = catalog.get(key).and_then(Value::as_array) {
            entries.extend(arr.iter());
        }
    }
    if entries.is_empty()
        && let Some(nested) = catalog.get("snapshot")
    {
        for key in ["config_options", "configOptions", "controls"] {
            if let Some(arr) = nested.get(key).and_then(Value::as_array) {
                entries.extend(arr.iter());
            }
        }
    }
    entries
}

fn is_model_option(ctrl: &Value) -> bool {
    let category = ctrl.get("category").and_then(Value::as_str).unwrap_or("");
    let key = ctrl
        .get("key")
        .or_else(|| ctrl.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    category.eq_ignore_ascii_case("model") || key.eq_ignore_ascii_case("model")
}

fn is_reasoning_option(ctrl: &Value) -> bool {
    let category = ctrl.get("category").and_then(Value::as_str).unwrap_or("");
    if category.eq_ignore_ascii_case("thought_level") {
        return true;
    }
    let key = ctrl
        .get("key")
        .or_else(|| ctrl.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    key.contains("reason") || key.contains("effort") || key.contains("think")
}

fn extract_option_value(ctrl: &Value) -> Option<Value> {
    ctrl.get("value")
        .filter(|v| !v.is_null())
        .or_else(|| ctrl.get("defaultValue").filter(|v| !v.is_null()))
        .or_else(|| ctrl.get("currentValue").filter(|v| !v.is_null()))
        .or_else(|| ctrl.get("default").filter(|v| !v.is_null()))
        .cloned()
}

fn extract_default_model(catalog: &Value) -> Value {
    if let Some(m) = catalog
        .get("defaultModel")
        .filter(|v| !v.is_null())
        .or_else(|| catalog.get("default_model").filter(|v| !v.is_null()))
    {
        return m.clone();
    }
    for ctrl in catalog_option_entries(catalog) {
        if is_model_option(ctrl)
            && let Some(val) = extract_option_value(ctrl)
        {
            return val;
        }
    }
    if let Some(nested) = catalog.get("snapshot") {
        return extract_default_model(nested);
    }
    Value::Null
}

fn normalize_agent_models_output(
    agent_id: &str,
    catalog: &Value,
    provider_catalog: Option<&Value>,
) -> Value {
    let mut models: Vec<Value> = Vec::new();
    let mut reasoning_controls: Vec<Value> = Vec::new();
    let mut default_model = extract_default_model(catalog);

    if let Some(arr) = catalog.get("models").and_then(Value::as_array) {
        models.extend(arr.iter().cloned());
    }

    for ctrl in catalog_option_entries(catalog) {
        if is_model_option(ctrl) {
            if default_model.is_null()
                && let Some(v) = extract_option_value(ctrl)
            {
                default_model = v;
            }
            if models.is_empty()
                && let Some(opts) = ctrl
                    .get("choices")
                    .or_else(|| ctrl.get("options"))
                    .and_then(Value::as_array)
            {
                models.extend(opts.iter().cloned());
            }
        } else if is_reasoning_option(ctrl) {
            reasoning_controls.push(ctrl.clone());
        }
    }

    if models.is_empty()
        && let Some(pc) = provider_catalog
    {
        if let Some(arr) = pc.get("models").and_then(Value::as_array) {
            models.extend(arr.iter().cloned());
        } else if let Some(arr) = pc.as_array() {
            models.extend(arr.iter().cloned());
        }
    }

    let mut out = Map::new();
    out.insert("agentId".to_string(), json!(agent_id));
    out.insert("defaultModel".to_string(), default_model);
    out.insert("models".to_string(), Value::Array(models));
    out.insert(
        "reasoningControls".to_string(),
        Value::Array(reasoning_controls),
    );
    out.insert("catalog".to_string(), catalog.clone());
    if let Some(pc) = provider_catalog {
        out.insert("providerCatalog".to_string(), pc.clone());
    }
    Value::Object(out)
}

/// Extract all raw argv tokens appearing strictly after the first occurrence of `anchor`.
pub fn extract_args_after_token(raw_args: &[String], anchor: &str) -> Vec<String> {
    if let Some(pos) = raw_args.iter().position(|t| t == anchor) {
        raw_args[pos + 1..].to_vec()
    } else {
        Vec::new()
    }
}

/// Locate sibling `dimo-server(.exe)` in the same directory as `current_exe()`,
/// falling back to `DIMO_SERVER_BIN` env override and `PATH`.
pub fn locate_dimo_server_binary() -> Result<PathBuf, CliError> {
    if let Some(explicit) = env::var_os("DIMO_SERVER_BIN")
        && !explicit.is_empty()
    {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Ok(path);
        }
    }

    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(SERVER_BIN_NAME);
        if sibling.is_file() {
            return Ok(sibling);
        }
    }

    if let Some(found) = find_in_path(SERVER_BIN_NAME) {
        return Ok(found);
    }

    Err(CliError::not_found(
        "server_binary_not_found",
        format!("Could not locate sibling `{SERVER_BIN_NAME}` executable."),
    )
    .with_hint(
        "Ensure `dimo-server` is installed alongside `dimo`, available in PATH, or set `DIMO_SERVER_BIN`.",
    ))
}

/// Locate parent Dimo Desktop executable relative to `current_exe()` or standard install paths.
pub fn locate_desktop_executable() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("DIMO_DESKTOP_BIN")
        && !explicit.is_empty()
    {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return Some(path);
        }
    }

    let exe = env::current_exe().ok()?;
    let bin_dir = exe.parent()?;

    #[cfg(windows)]
    let candidates: Vec<PathBuf> = vec![
        bin_dir.join("Dimo.exe"),
        bin_dir.join("..").join("Dimo.exe"),
        bin_dir.join("..").join("..").join("Dimo.exe"),
        bin_dir.join("..").join("..").join("..").join("Dimo.exe"),
    ];

    #[cfg(target_os = "macos")]
    let candidates: Vec<PathBuf> = vec![
        bin_dir.join("..").join("..").join("MacOS").join("Dimo"),
        bin_dir
            .join("..")
            .join("..")
            .join("..")
            .join("MacOS")
            .join("Dimo"),
        PathBuf::from("/Applications/Dimo.app/Contents/MacOS/Dimo"),
    ];

    #[cfg(all(unix, not(target_os = "macos")))]
    let candidates: Vec<PathBuf> = vec![
        bin_dir.join("dimo-desktop"),
        bin_dir.join("Dimo"),
        bin_dir.join("..").join("..").join("dimo-desktop"),
        bin_dir.join("..").join("..").join("Dimo"),
    ];

    candidates.into_iter().find(|p| p.is_file())
}

fn find_in_path(binary_name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(binary_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn spawn_detached(exe: &Path, args: &[&str]) -> Result<(), CliError> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }

    cmd.spawn().map_err(|err| {
        CliError::runtime(
            "spawn_failed",
            format!("Failed to launch `{}`: {err}", exe.display()),
        )
    })?;
    Ok(())
}

/// Run a child executable inheriting stdio and returning its exact exit code.
pub fn run_inherited(exe: &Path, args: &[String]) -> Result<CommandOutput, CliError> {
    let status = Command::new(exe)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|err| {
            CliError::runtime(
                "delegate_spawn_failed",
                format!("Failed to execute `{}`: {err}", exe.display()),
            )
        })?;
    Ok(CommandOutput::ForwardedExit(status.code().unwrap_or(1)))
}
