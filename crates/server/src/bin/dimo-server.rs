use std::{io::Write, net::SocketAddr, path::PathBuf, process::ExitCode, sync::Arc};

use server::{
    HeadlessServer, LaunchCommand, ParsedArgs, ServerBootstrapConfig, ServerConfig, ServerLaunch,
    ServerToken, format_host_console, issue_host_token, parse_args, read_host_token,
    resolve_console_token, run_agents_command, run_connectivity_command, run_pairing_command,
    usage, write_host_token,
};
use tokio::sync::Notify;

#[derive(Default)]
struct CapturedStartupTokens {
    desktop_token: Option<String>,
    server_token: Option<String>,
}

fn capture_and_scrub_startup_tokens() -> CapturedStartupTokens {
    let take_var = |key: &str| {
        let value = std::env::var(key)
            .ok()
            .filter(|token| !token.trim().is_empty());
        if std::env::var_os(key).is_some() {
            // SAFETY: Called in `main()` before the Tokio runtime or any background threads spawn.
            unsafe {
                std::env::remove_var(key);
            }
        }
        value
    };
    CapturedStartupTokens {
        desktop_token: take_var("DIMO_DESKTOP_TOKEN"),
        server_token: take_var("DIMO_SERVER_TOKEN"),
    }
}

fn main() -> ExitCode {
    let parsed = parse_args(std::env::args().skip(1));
    let startup_tokens = if let Ok(ParsedArgs::Start(ref launch)) = parsed {
        apply_launch_process_hints(launch);
        utils::shell::bootstrap_desktop_path();
        capture_and_scrub_startup_tokens()
    } else {
        CapturedStartupTokens::default()
    };

    // Boxed command dispatch keeps async frames compact; 4 MiB safely accommodates
    // debug builds on Windows without reserving 16 MiB per worker thread.
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(4 * 1024 * 1024)
        .build()
        .expect("could not initialize Host runtime")
        .block_on(run_command(parsed, startup_tokens))
}

fn apply_launch_process_hints(launch: &ServerLaunch) {
    if let Some(version) = launch
        .app_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        && std::env::var_os("DIMO_APP_VERSION").is_none()
    {
        // SAFETY: Called in `main()` before the Tokio runtime or any background threads spawn.
        unsafe {
            std::env::set_var("DIMO_APP_VERSION", version);
        }
    }

    if let Some(resources_dir) = launch.resources_dir.as_ref() {
        let candidate = resources_dir
            .join("scripts")
            .join("claude-native-driver.mjs");
        if candidate.is_file() {
            agents::engine::claude_events::register_claude_driver_script(candidate.clone());
            if std::env::var_os("DIMO_CLAUDE_DRIVER_SCRIPT").is_none() {
                // SAFETY: Called in `main()` before the Tokio runtime or any background threads spawn.
                unsafe {
                    std::env::set_var("DIMO_CLAUDE_DRIVER_SCRIPT", &candidate);
                }
            }
        }
    }
}

async fn run_command(
    parsed: Result<ParsedArgs, server::ParseError>,
    startup_tokens: CapturedStartupTokens,
) -> ExitCode {
    match parsed {
        Ok(ParsedArgs::Command(LaunchCommand::Version)) => {
            println!("{}", utils::version::runtime_app_version());
            ExitCode::SUCCESS
        }
        Ok(ParsedArgs::Command(LaunchCommand::Help)) => {
            print!("{}", usage());
            ExitCode::SUCCESS
        }
        Ok(ParsedArgs::Agents(command)) => run_agents_command(command).await,
        Ok(ParsedArgs::Pairing(command)) => run_pairing_command(command).await,
        Ok(ParsedArgs::Connectivity(command)) => run_connectivity_command(command).await,
        Ok(ParsedArgs::Start(launch)) => run(launch, startup_tokens).await,
        Err(error) => {
            eprintln!("{error}");
            eprint!("{}", usage());
            ExitCode::from(2)
        }
    }
}

async fn run(launch: ServerLaunch, startup_tokens: CapturedStartupTokens) -> ExitCode {
    if let Some(explicit) = utils::assets::renamed_env_var("DIMO_DATA_DIR") {
        let path = PathBuf::from(explicit);
        let _ = std::fs::create_dir_all(&path);
        utils::assets::use_data_dir_for_this_run(path);
    }
    let data_dir_adoptions = server::adopt_legacy_data_dir().await;
    let _log_guard = server::desktop::logging::init_logging(launch.desktop, launch.reveal_console);
    if launch.desktop {
        server::desktop::crash_reports::install_panic_hook();
    }
    for outcome in &data_dir_adoptions {
        server::log_data_dir_adoption(outcome);
    }
    let _ = std::thread::Builder::new()
        .name("acp-temp-sweep".into())
        .spawn(agents::sweep_stale_agent_runtime_temps);

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    if launch.desktop {
        server::init_system_proxy().await;
    }

    let data_dir = utils::assets::host_data_dir();
    let listen_addr = match env_listen_override() {
        Some(address) if !launch.reveal_console && !launch.desktop => address,
        _ => launch.listen_addr(),
    };
    let mut server = match ServerConfig::default().with_listen_addr(listen_addr, launch.allow_lan) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    if let Some(version) = launch.app_version.as_deref()
        && !version.trim().is_empty()
    {
        server.server_version = version.trim().to_string();
    }
    if let Some(static_root) = std::env::var_os("DIMO_STATIC_ROOT") {
        server = server.with_static_root(PathBuf::from(static_root));
    } else if let Some(sibling) = sibling_web_root() {
        server = server.with_static_root(sibling);
    }
    if let Ok(origins) = std::env::var("DIMO_SERVER_ALLOWED_ORIGINS") {
        server = server.with_allowed_origins(
            origins
                .split(',')
                .map(str::trim)
                .filter(|origin| !origin.is_empty()),
        );
    }
    if launch.desktop {
        server = server.with_desktop_mode(true);
    }
    match utils::assets::load_or_create_local_host_id(&data_dir) {
        Ok(host_id) => {
            server.host_id = host_id;
        }
        Err(error) => {
            tracing::warn!(%error, "could not load machine-stable host identity; falling back to data_dir");
        }
    }

    let mut bootstrap = ServerBootstrapConfig::new(data_dir.clone());
    bootstrap.server = server;

    if launch.desktop {
        let desktop_token = match resolve_desktop_token(startup_tokens.desktop_token) {
            Ok(token) => token,
            Err(error) => {
                eprintln!("invalid DIMO_DESKTOP_TOKEN: {error}");
                return ExitCode::from(2);
            }
        };
        let desktop_token_raw = desktop_token.as_str().to_string();
        let app_version_for_daemon = bootstrap.server.server_version.clone();
        let shutdown_notify = Arc::new(Notify::new());
        let daemon_detached = Arc::new(std::sync::atomic::AtomicBool::new(false));
        bootstrap.desktop_mode = true;
        bootstrap.desktop_token = Some(desktop_token);
        bootstrap.resources_dir = launch.resources_dir.clone();
        bootstrap.shutdown_notify = Some(Arc::clone(&shutdown_notify));
        bootstrap.daemon_detached = Some(Arc::clone(&daemon_detached));

        let headless = match HeadlessServer::bootstrap(bootstrap).await {
            Ok(headless) => headless,
            Err(error) => {
                tracing::error!(%error, "failed to initialize dimo-server in desktop mode");
                return ExitCode::from(1);
            }
        };
        spawn_startup_cli_and_skill_provisioning();
        spawn_desktop_watchdogs(
            launch.parent_pid,
            Arc::clone(&shutdown_notify),
            Arc::clone(&daemon_detached),
        );
        let signal_shutdown = async move {
            let _ = tokio::signal::ctrl_c().await;
        };
        let ready_data_dir = data_dir.to_string_lossy().into_owned();
        let daemon_data_dir = data_dir.clone();
        let daemon_guard: Arc<
            std::sync::Mutex<Option<server::desktop::daemon::DaemonLockfileGuard>>,
        > = Arc::new(std::sync::Mutex::new(None));
        let daemon_guard_for_ready = Arc::clone(&daemon_guard);
        let result = headless
            .serve_with_ready_info_and_shutdown(
                move |ready| {
                    let record = server::desktop::daemon::DesktopDaemonRecord {
                        pid: std::process::id(),
                        port: ready.listen_addr.port(),
                        listen_addr: ready.listen_addr.to_string(),
                        token: desktop_token_raw.clone(),
                        tls_fingerprint: (!ready.tls_fingerprint.is_empty())
                            .then(|| ready.tls_fingerprint.clone()),
                        incarnation: Some(ready.incarnation.clone()),
                        dual_mode: ready.dual_mode,
                        app_version: app_version_for_daemon.clone(),
                        data_dir: ready_data_dir.clone(),
                        protocol_version: remote_protocol::PROTOCOL_VERSION.to_string(),
                        started_at: chrono::Utc::now().to_rfc3339(),
                    };
                    match server::desktop::daemon::DaemonLockfileGuard::arm(
                        daemon_data_dir.clone(),
                        &record,
                    ) {
                        Ok(guard) => {
                            if let Ok(mut slot) = daemon_guard_for_ready.lock() {
                                *slot = Some(guard);
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error, "could not write desktop-daemon.json lockfile");
                        }
                    }
                    let payload = serde_json::json!({
                        "type": "dimo-server-ready",
                        "listen_addr": ready.listen_addr.to_string(),
                        "port": ready.listen_addr.port(),
                        "pid": std::process::id(),
                        "protocol_version": remote_protocol::PROTOCOL_VERSION,
                        "data_dir": ready_data_dir,
                        "tlsFingerprint": ready.tls_fingerprint,
                        "incarnation": ready.incarnation,
                        "dualMode": ready.dual_mode,
                    });
                    let mut stdout = std::io::stdout().lock();
                    let _ = writeln!(stdout, "{payload}");
                    let _ = stdout.flush();
                },
                signal_shutdown,
            )
            .await;
        drop(daemon_guard);
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                tracing::error!(%error, "dimo-server desktop mode stopped");
                ExitCode::from(1)
            }
        };
    }

    let supplied_token =
        match resolve_startup_token(&data_dir, &launch, startup_tokens.server_token) {
            Ok(token) => token,
            Err(error) => {
                eprintln!("invalid host token: {error}");
                return ExitCode::from(2);
            }
        };
    if let Some(token) = &supplied_token
        && let Err(error) = write_host_token(&data_dir, token)
    {
        eprintln!("could not save host token: {error}");
        return ExitCode::from(2);
    }

    bootstrap.token = supplied_token.clone();

    let mut headless = match HeadlessServer::bootstrap(bootstrap).await {
        Ok(headless) => headless,
        Err(error) => {
            tracing::error!(%error, "failed to initialize dimo-server");
            return ExitCode::from(1);
        }
    };
    spawn_startup_cli_and_skill_provisioning();
    if let Some(token) = headless.take_issued_token() {
        if let Err(error) = write_host_token(&data_dir, &token) {
            eprintln!("could not save host token: {error}");
            return ExitCode::from(2);
        }
        if !launch.reveal_console {
            println!(
                "Dimo server token (saved for `serve`; keep it secret): {}",
                token.expose_once()
            );
        }
    }
    if launch.reveal_console {
        let saved = read_host_token(&data_dir);
        let token = supplied_token
            .as_ref()
            .or(saved.as_ref())
            .map(ServerToken::as_str)
            .unwrap_or("");
        print_console(&launch, token);
    }
    match headless.serve().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "dimo-server stopped");
            ExitCode::from(1)
        }
    }
}

fn resolve_desktop_token(
    captured_env_token: Option<String>,
) -> Result<ServerToken, server::ServerTokenError> {
    if let Some(value) = captured_env_token {
        return ServerToken::try_new(value);
    }
    Ok(issue_host_token())
}

fn trigger_shutdown(shutdown: &Notify) {
    shutdown.notify_waiters();
    // Retain a single permit in case `serve_with_ready_info_and_shutdown` has not yet registered its waiter.
    shutdown.notify_one();
}

fn spawn_desktop_watchdogs(
    parent_pid: Option<u32>,
    shutdown: Arc<Notify>,
    detached: Arc<std::sync::atomic::AtomicBool>,
) {
    if let Some(pid) = parent_pid {
        let shutdown_pid = Arc::clone(&shutdown);
        let detached_pid = Arc::clone(&detached);
        let _ = std::thread::Builder::new()
            .name("dimo-parent-watchdog".into())
            .spawn(move || {
                wait_for_parent_exit(pid);
                if detached_pid.load(std::sync::atomic::Ordering::SeqCst) {
                    tracing::info!(
                        parent_pid = pid,
                        "parent process exited while detached; keeping dimo-server alive"
                    );
                    return;
                }
                tracing::info!(parent_pid = pid, "parent process exited; shutting down");
                trigger_shutdown(&shutdown_pid);
            });
    }
    // On Windows, a blocking ReadFile on a synchronous piped stdin holds the
    // kernel FILE_OBJECT lock indefinitely, causing any child process that
    // inherits stdin (e.g. git.exe via tokio::process::Command::output) to
    // deadlock on startup. When parent_pid is provided, wait_for_parent_exit
    // already monitors the parent via OpenProcess + WaitForSingleObject.
    #[cfg(target_os = "windows")]
    if parent_pid.is_some() {
        return;
    }

    // Also monitor stdin EOF so if Electron spawns with a piped stdin and dies
    // unexpectedly, the server shuts down promptly on every OS.
    let shutdown_stdin = shutdown;
    let detached_stdin = detached;
    let _ = std::thread::Builder::new()
        .name("dimo-stdin-watchdog".into())
        .spawn(move || {
            use std::io::Read;
            let mut stdin = std::io::stdin().lock();
            let mut buf = [0u8; 64];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) => {
                        if detached_stdin.load(std::sync::atomic::Ordering::SeqCst) {
                            tracing::info!(
                                "desktop stdin closed while detached; keeping dimo-server alive"
                            );
                            break;
                        }
                        tracing::info!("desktop stdin closed; shutting down");
                        trigger_shutdown(&shutdown_stdin);
                        break;
                    }
                    Ok(_) => continue,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => {
                        if detached_stdin.load(std::sync::atomic::Ordering::SeqCst) {
                            tracing::info!(
                                "desktop stdin pipe broken while detached; keeping dimo-server alive"
                            );
                            break;
                        }
                        tracing::info!("desktop stdin pipe broken; shutting down");
                        trigger_shutdown(&shutdown_stdin);
                        break;
                    }
                    Err(error) => {
                        tracing::warn!(%error, "desktop stdin watchdog stopped");
                        break;
                    }
                }
            }
        });
}

fn wait_for_parent_exit(pid: u32) {
    utils::parent_watch::wait_for_parent_exit(pid);
}

fn resolve_startup_token(
    data_dir: &std::path::Path,
    launch: &ServerLaunch,
    captured_env_token: Option<String>,
) -> Result<Option<ServerToken>, server::ServerTokenError> {
    if let Some(value) = captured_env_token {
        return ServerToken::try_new(value).map(Some);
    }
    if launch.reveal_console || launch.rotate_token {
        let token = resolve_console_token(data_dir, launch.rotate_token);
        return Ok(Some(token));
    }
    Ok(read_host_token(data_dir))
}

fn env_listen_override() -> Option<SocketAddr> {
    std::env::var("DIMO_SERVER_LISTEN").ok()?.parse().ok()
}

fn print_console(launch: &ServerLaunch, token: &str) {
    let mut origins = utils::net::advertised_http_origins(launch.port, launch.allow_lan);
    if launch.allow_lan
        && let Some(ip) = utils::net::public_ipv4()
    {
        let origin = format!("http://{ip}:{}", launch.port);
        if !origins.iter().any(|item| item == &origin) {
            origins.push(origin);
        }
    }
    print!("{}", format_host_console("running", token, &origins));
}

fn sibling_web_root() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let directory = executable.parent()?;
    let web = directory.join("web");
    web.join("index.html").is_file().then_some(web)
}

const CLI_AUTO_INSTALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAutoInstallDecision {
    Install { stale: bool, target_bin: String },
    UpToDate { target_bin: String },
    SkipConflict { target_bin: String },
    InvalidPayload,
}

fn evaluate_cli_auto_install(status_envelope: &serde_json::Value) -> CliAutoInstallDecision {
    if status_envelope
        .get("ok")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return CliAutoInstallDecision::InvalidPayload;
    }
    let Some(data) = status_envelope
        .get("data")
        .and_then(serde_json::Value::as_object)
    else {
        return CliAutoInstallDecision::InvalidPayload;
    };
    let installed = data
        .get("installed")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let stale = data
        .get("stale")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let conflict = data
        .get("conflict")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let target_bin = data
        .get("targetBin")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();

    if conflict {
        CliAutoInstallDecision::SkipConflict { target_bin }
    } else if !installed || stale {
        CliAutoInstallDecision::Install { stale, target_bin }
    } else {
        CliAutoInstallDecision::UpToDate { target_bin }
    }
}

fn resolve_bundled_dimo_cli_binary() -> Option<PathBuf> {
    utils::host_bin::locate_runnable_host_family_binary("dimo")
}

async fn run_cli_json_command(
    cli_bin: &std::path::Path,
    args: &[&str],
) -> Result<serde_json::Value, String> {
    let mut cmd = tokio::process::Command::new(cli_bin);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = tokio::time::timeout(CLI_AUTO_INSTALL_TIMEOUT, cmd.output())
        .await
        .map_err(|_| format!("timed out running `{}`", args.join(" ")))?
        .map_err(|error| format!("failed to spawn `{}`: {error}", cli_bin.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "command `{}` exited with {}: {}",
            args.join(" "),
            output.status,
            stderr.trim()
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("invalid JSON from `{}`: {error}", args.join(" ")))
}

async fn auto_install_bundled_dimo_cli() {
    if cfg!(test) {
        return;
    }
    if std::env::var("DIMO_SKIP_CLI_AUTO_INSTALL").as_deref() == Ok("1") {
        tracing::debug!(
            "skipping bundled dimo CLI PATH auto-install (DIMO_SKIP_CLI_AUTO_INSTALL=1)"
        );
        return;
    }
    let Some(cli_bin) = resolve_bundled_dimo_cli_binary() else {
        tracing::debug!("bundled dimo CLI sidecar not found; skipping PATH auto-install");
        return;
    };

    let status_json = match run_cli_json_command(&cli_bin, &["cli", "status", "--json"]).await {
        Ok(value) => value,
        Err(error) => {
            tracing::debug!(
                cli_bin = %cli_bin.display(),
                %error,
                "bundled dimo CLI status probe skipped"
            );
            return;
        }
    };

    match evaluate_cli_auto_install(&status_json) {
        CliAutoInstallDecision::UpToDate { target_bin } => {
            tracing::debug!(
                %target_bin,
                "bundled dimo CLI is already installed and up to date"
            );
        }
        CliAutoInstallDecision::SkipConflict { target_bin } => {
            tracing::info!(
                %target_bin,
                "skipping dimo CLI auto-install because a non-Dimo binary already occupies the target path"
            );
        }
        CliAutoInstallDecision::InvalidPayload => {
            tracing::debug!(
                cli_bin = %cli_bin.display(),
                "unexpected JSON from `dimo cli status --json`; skipping PATH auto-install"
            );
        }
        CliAutoInstallDecision::Install { stale, target_bin } => {
            match run_cli_json_command(&cli_bin, &["cli", "install", "--json"]).await {
                Ok(result) => {
                    let data = result.get("data");
                    let strategy = data
                        .and_then(|d| d.get("strategy"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("unknown");
                    let path_updated = data
                        .and_then(|d| d.get("pathUpdated"))
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false);
                    let installed_target = data
                        .and_then(|d| d.get("targetBin"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(&target_bin);
                    tracing::info!(
                        target_bin = installed_target,
                        strategy,
                        path_updated,
                        upgraded = stale,
                        "provisioned bundled dimo CLI into user PATH"
                    );
                }
                Err(error) => {
                    tracing::debug!(
                        cli_bin = %cli_bin.display(),
                        %target_bin,
                        %error,
                        "bundled dimo CLI auto-install did not complete"
                    );
                }
            }
        }
    }
}

fn spawn_startup_cli_and_skill_provisioning() {
    tokio::spawn(async {
        match tokio::task::spawn_blocking(agents::skills::sync_builtin_workflow_pulse_skills).await
        {
            Ok(Ok(())) => {
                tracing::debug!("synced built-in CLI/workflow/pulse skills on startup");
            }
            Ok(Err(error)) => {
                tracing::warn!(
                    %error,
                    "built-in CLI/workflow/pulse skill projection failed on startup"
                );
            }
            Err(error) => {
                tracing::warn!(%error, "built-in startup skill projection task failed");
            }
        }

        auto_install_bundled_dimo_cli().await;
    });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{CliAutoInstallDecision, evaluate_cli_auto_install};

    #[test]
    fn evaluate_cli_auto_install_installs_when_missing_or_stale() {
        let missing = json!({
            "ok": true,
            "data": {
                "installed": false,
                "stale": false,
                "conflict": false,
                "targetBin": "/usr/local/bin/dimo"
            }
        });
        assert_eq!(
            evaluate_cli_auto_install(&missing),
            CliAutoInstallDecision::Install {
                stale: false,
                target_bin: "/usr/local/bin/dimo".to_string(),
            }
        );

        let stale = json!({
            "ok": true,
            "data": {
                "installed": true,
                "stale": true,
                "conflict": false,
                "targetBin": "/usr/local/bin/dimo"
            }
        });
        assert_eq!(
            evaluate_cli_auto_install(&stale),
            CliAutoInstallDecision::Install {
                stale: true,
                target_bin: "/usr/local/bin/dimo".to_string(),
            }
        );
    }

    #[test]
    fn evaluate_cli_auto_install_skips_when_up_to_date_or_conflicting() {
        let up_to_date = json!({
            "ok": true,
            "data": {
                "installed": true,
                "stale": false,
                "conflict": false,
                "targetBin": "/usr/local/bin/dimo"
            }
        });
        assert_eq!(
            evaluate_cli_auto_install(&up_to_date),
            CliAutoInstallDecision::UpToDate {
                target_bin: "/usr/local/bin/dimo".to_string(),
            }
        );

        let conflict = json!({
            "ok": true,
            "data": {
                "installed": false,
                "stale": false,
                "conflict": true,
                "targetBin": "/usr/local/bin/dimo"
            }
        });
        assert_eq!(
            evaluate_cli_auto_install(&conflict),
            CliAutoInstallDecision::SkipConflict {
                target_bin: "/usr/local/bin/dimo".to_string(),
            }
        );

        let error_envelope = json!({
            "ok": false,
            "error": { "code": "runtime_error" }
        });
        assert_eq!(
            evaluate_cli_auto_install(&error_envelope),
            CliAutoInstallDecision::InvalidPayload
        );
    }
}
