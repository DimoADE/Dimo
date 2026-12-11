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
    let forward = extract_args_after_token(&args.raw_args, "host");
    run_inherited(&server_bin, &forward)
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

            let (raw_res, snapshots_res) = tokio::join!(
                client.call_command("agent_management_bar", Value::Object(req)),
                client.call_command_with_timeout(
                    "agent_capability_catalogs_snapshot",
                    json!({}),
                    Some(Duration::from_secs(3)),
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
                        .get("displayName")
                        .or_else(|| item.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or(agent_id);
                    let engine_mode = item
                        .get("engineMode")
                        .or_else(|| item.get("runtimeKind"))
                        .or_else(|| item.get("protocol"))
                        .and_then(Value::as_str)
                        .unwrap_or("native");
                    let installed = item
                        .get("installed")
                        .or_else(|| item.pointer("/runtime/installed"))
                        .or_else(|| item.pointer("/localRuntime/installed"))
                        .and_then(Value::as_bool)
                        .unwrap_or_else(|| {
                            item.get("executablePath")
                                .or_else(|| item.pointer("/localRuntime/path"))
                                .and_then(Value::as_str)
                                .is_some_and(|p| !p.is_empty())
                        });
                    let enabled = item
                        .get("enabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    let auth_status = item
                        .get("authStatus")
                        .or_else(|| item.get("auth_status"))
                        .or_else(|| item.pointer("/auth/status"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let version = item
                        .get("version")
                        .or_else(|| item.pointer("/localRuntime/version"))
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
                        "installed": installed,
                        "enabled": enabled,
                        "retired": retired,
                        "authStatus": auth_status,
                        "version": version,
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

            let command = if refresh {
                "agent_refresh_capability_catalog"
            } else {
                "agent_capability_catalog"
            };
            let (catalog_res, provider_res) = tokio::join!(
                client.call_command(command, Value::Object(req.clone())),
                client.call_command_with_timeout(
                    "agent_model_provider_catalog",
                    Value::Object(req),
                    Some(Duration::from_secs(3)),
                ),
            );
            let catalog = catalog_res?;

            // If the catalog is a structured capability object (not a mock transport envelope),
            // normalize exact model IDs, default model, and reasoning/effort controls.
            if catalog.is_object() && catalog.get("transport").is_none() {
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

fn extract_default_model(catalog: &Value) -> Value {
    if let Some(m) = catalog
        .get("defaultModel")
        .or_else(|| catalog.get("default_model"))
    {
        return m.clone();
    }
    if let Some(controls) = catalog.get("controls").and_then(Value::as_array) {
        for ctrl in controls {
            let id = ctrl
                .get("id")
                .or_else(|| ctrl.get("key"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if id.eq_ignore_ascii_case("model")
                && let Some(val) = ctrl
                    .get("defaultValue")
                    .or_else(|| ctrl.get("currentValue"))
                    .or_else(|| ctrl.get("default"))
            {
                return val.clone();
            }
        }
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

    if let Some(controls) = catalog.get("controls").and_then(Value::as_array) {
        for ctrl in controls {
            let id = ctrl
                .get("id")
                .or_else(|| ctrl.get("key"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if id == "model" {
                if default_model.is_null()
                    && let Some(v) = ctrl
                        .get("defaultValue")
                        .or_else(|| ctrl.get("currentValue"))
                {
                    default_model = v.clone();
                }
                if models.is_empty()
                    && let Some(opts) = ctrl.get("options").and_then(Value::as_array)
                {
                    models.extend(opts.iter().cloned());
                }
            } else if id.contains("reason") || id.contains("effort") || id.contains("think") {
                reasoning_controls.push(ctrl.clone());
            }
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
