//! Best-effort local OpenClaw Gateway auto-start for ACP session launch.
//!
//! `openclaw acp` connects to an already-running OpenClaw Gateway. When the
//! configured endpoint is local and not yet listening, this module spawns a
//! detached `openclaw gateway start` process and polls TCP readiness for a
//! bounded window before letting `openclaw acp` launch. Remote endpoints are
//! never auto-started.

use std::{
    collections::HashMap,
    future::Future,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use tokio::sync::Mutex;

use crate::{AgentError, AgentResult};

pub(crate) const OPENCLAW_DEFAULT_GATEWAY_PORT: u16 = 18789;
pub(crate) const OPENCLAW_GATEWAY_TROUBLESHOOTING_URL: &str =
    "https://docs.openclaw.ai/gateway/troubleshooting";
const OPENCLAW_INITIAL_PROBE_TIMEOUT: Duration = Duration::from_millis(500);
const OPENCLAW_AUTO_START_READINESS_TIMEOUT: Duration = Duration::from_secs(5);
const OPENCLAW_AUTO_START_POLL_INTERVAL: Duration = Duration::from_millis(250);
const OPENCLAW_AUTO_START_PROBE_TIMEOUT: Duration = Duration::from_millis(400);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static LOCAL_GATEWAY_START_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenClawGatewayEndpoint {
    pub display: String,
    pub connect_addr: String,
    pub is_local: bool,
}

pub(crate) fn parse_openclaw_gateway_endpoint(raw: &str) -> Option<OpenClawGatewayEndpoint> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (default_port, rest) = if let Some(rest) = trimmed.strip_prefix("wss://") {
        (443u16, rest)
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        (443u16, rest)
    } else if let Some(rest) = trimmed.strip_prefix("ws://") {
        (80u16, rest)
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        (80u16, rest)
    } else {
        (OPENCLAW_DEFAULT_GATEWAY_PORT, trimmed)
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("").trim();
    let authority = authority
        .rsplit_once('@')
        .map(|(_, host_port)| host_port)
        .unwrap_or(authority);
    if authority.is_empty() {
        return None;
    }
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(port_str) => port_str.parse::<u16>().ok()?,
            None if after.is_empty() => default_port,
            None => return None,
        };
        (host, port)
    } else if let Some((host, port_str)) = authority.rsplit_once(':') {
        if host.contains(':') {
            (authority, default_port)
        } else {
            let port = port_str.parse::<u16>().ok()?;
            (host, port)
        }
    } else {
        (authority, default_port)
    };
    let host = host.trim();
    if host.is_empty() {
        return None;
    }
    let host_lower = host.to_ascii_lowercase();
    let is_local = matches!(
        host_lower.as_str(),
        "127.0.0.1" | "localhost" | "::1" | "0.0.0.0" | "::"
    );
    let connect_host = if matches!(host_lower.as_str(), "0.0.0.0" | "::") {
        "127.0.0.1"
    } else {
        host
    };
    let connect_addr = if connect_host.contains(':') {
        format!("[{connect_host}]:{port}")
    } else {
        format!("{connect_host}:{port}")
    };
    Some(OpenClawGatewayEndpoint {
        display: trimmed.to_string(),
        connect_addr,
        is_local,
    })
}

fn openclaw_env_value(environment: &HashMap<String, String>, key: &str) -> Option<String> {
    environment
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var(key)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
}

fn parse_port_str(raw: &str) -> Option<u16> {
    raw.trim().parse::<u16>().ok().filter(|&port| port > 0)
}

fn parse_json_port(value: &serde_json::Value) -> Option<u16> {
    value
        .as_u64()
        .and_then(|port| u16::try_from(port).ok())
        .filter(|&port| port > 0)
        .or_else(|| value.as_str().and_then(parse_port_str))
}

fn strip_json5_comments_and_trailing_commas(source: &str) -> String {
    let mut no_comments = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                no_comments.push(ch);
            }
            '/' if chars.peek() == Some(&'/') => {
                chars.next();
                for next in chars.by_ref() {
                    if next == '\n' {
                        no_comments.push(next);
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = '\0';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
            }
            _ => no_comments.push(ch),
        }
    }

    let bytes = no_comments.as_bytes();
    let mut output = String::with_capacity(no_comments.len());
    let mut index = 0usize;
    in_string = false;
    escaped = false;
    while index < bytes.len() {
        let ch = no_comments[index..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if in_string {
            output.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += ch_len;
            continue;
        }
        if ch == '"' {
            in_string = true;
            output.push(ch);
            index += ch_len;
            continue;
        }
        if ch == ',' {
            let rest = no_comments[index + ch_len..].trim_start();
            if rest.starts_with('}') || rest.starts_with(']') {
                index += ch_len;
                continue;
            }
        }
        output.push(ch);
        index += ch_len;
    }
    output
}

fn parse_openclaw_config_json(bytes: &[u8]) -> Option<serde_json::Value> {
    if let Ok(json) = serde_json::from_slice::<serde_json::Value>(bytes) {
        return Some(json);
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let stripped = strip_json5_comments_and_trailing_commas(text);
    serde_json::from_str::<serde_json::Value>(&stripped).ok()
}

fn resolve_openclaw_config_path(
    home: Option<&Path>,
    environment: &HashMap<String, String>,
) -> Option<PathBuf> {
    if let Some(config_path) = openclaw_env_value(environment, "OPENCLAW_CONFIG_PATH") {
        return Some(PathBuf::from(config_path));
    }
    let openclaw_home = openclaw_env_value(environment, "OPENCLAW_STATE_DIR")
        .or_else(|| openclaw_env_value(environment, "OPENCLAW_HOME"))
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".openclaw")));
    openclaw_home.map(|dir| dir.join("openclaw.json"))
}

fn url_arg_from_launch_args(launch_args: &[String]) -> Option<&str> {
    let mut iter = launch_args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--url" {
            if let Some(value) = iter.next().map(String::as_str).map(str::trim)
                && !value.is_empty()
            {
                return Some(value);
            }
        } else if let Some(value) = arg.strip_prefix("--url=").map(str::trim)
            && !value.is_empty()
        {
            return Some(value);
        }
    }
    None
}

pub(crate) async fn resolve_openclaw_gateway_endpoint(
    home: Option<&Path>,
    environment: &HashMap<String, String>,
    launch_args: &[String],
) -> OpenClawGatewayEndpoint {
    if let Some(raw) = url_arg_from_launch_args(launch_args)
        && let Some(parsed) = parse_openclaw_gateway_endpoint(raw)
    {
        return parsed;
    }
    if let Some(raw) = openclaw_env_value(environment, "OPENCLAW_GATEWAY_URL")
        && let Some(parsed) = parse_openclaw_gateway_endpoint(&raw)
    {
        return parsed;
    }
    let env_port =
        openclaw_env_value(environment, "OPENCLAW_GATEWAY_PORT").and_then(|v| parse_port_str(&v));
    let mut config_port: Option<u16> = None;
    let mut custom_bind_host: Option<String> = None;

    if let Some(config_path) = resolve_openclaw_config_path(home, environment)
        && let Ok(bytes) = tokio::fs::read(&config_path).await
        && let Some(json) = parse_openclaw_config_json(&bytes)
    {
        let gateway_mode = json
            .pointer("/gateway/mode")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .map(str::to_ascii_lowercase);
        if gateway_mode.as_deref() != Some("local")
            && let Some(raw) = json
                .pointer("/gateway/remote/url")
                .and_then(serde_json::Value::as_str)
            && let Some(parsed) = parse_openclaw_gateway_endpoint(raw)
        {
            return parsed;
        }
        config_port = json.pointer("/gateway/port").and_then(parse_json_port);
        if json
            .pointer("/gateway/bind")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|bind| bind.trim().eq_ignore_ascii_case("custom"))
        {
            custom_bind_host = json
                .pointer("/gateway/customBindHost")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|host| !host.is_empty())
                .map(str::to_string);
        }
    }

    let port = env_port
        .or(config_port)
        .unwrap_or(OPENCLAW_DEFAULT_GATEWAY_PORT);
    if let Some(host) = custom_bind_host {
        let candidate = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        if let Some(parsed) = parse_openclaw_gateway_endpoint(&candidate) {
            return parsed;
        }
    }
    let endpoint = format!("127.0.0.1:{port}");
    OpenClawGatewayEndpoint {
        display: endpoint.clone(),
        connect_addr: endpoint,
        is_local: true,
    }
}

fn openclaw_probe_targets(endpoint: &OpenClawGatewayEndpoint) -> Vec<String> {
    let mut targets = vec![endpoint.connect_addr.clone()];
    if !endpoint.is_local {
        return targets;
    }
    let port = if let Some(after) = endpoint.connect_addr.strip_prefix('[') {
        after
            .split_once("]:")
            .and_then(|(_, port)| port.parse::<u16>().ok())
    } else {
        endpoint
            .connect_addr
            .rsplit_once(':')
            .and_then(|(_, port)| port.parse::<u16>().ok())
    };
    if let Some(port) = port {
        for fallback in [format!("127.0.0.1:{port}"), format!("[::1]:{port}")] {
            if !targets.iter().any(|existing| existing == &fallback) {
                targets.push(fallback);
            }
        }
    }
    targets
}

async fn probe_endpoint_once(endpoint: &OpenClawGatewayEndpoint, timeout: Duration) -> bool {
    let mut set = tokio::task::JoinSet::new();
    for target in openclaw_probe_targets(endpoint) {
        set.spawn(async move {
            matches!(
                tokio::time::timeout(timeout, tokio::net::TcpStream::connect(&target)).await,
                Ok(Ok(_stream))
            )
        });
    }
    while let Some(result) = set.join_next().await {
        if matches!(result, Ok(true)) {
            set.abort_all();
            return true;
        }
    }
    false
}

fn spawn_detached_gateway_start(
    program: &Path,
    environment: &HashMap<String, String>,
) -> std::io::Result<()> {
    let mut command =
        workspace_utils::process::new_hidden_tokio_command(program, ["gateway", "start"]);
    command
        .kill_on_drop(false)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (key, value) in environment {
        command.env(key, value);
    }
    workspace_utils::process::scrub_host_secret_env_tokio(&mut command);

    #[cfg(windows)]
    let child = {
        use workspace_utils::process::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP};
        command.creation_flags(
            CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB,
        );
        match command.spawn() {
            Ok(child) => child,
            Err(err) if err.raw_os_error() == Some(5) => {
                command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
                command.spawn()?
            }
            Err(err) => return Err(err),
        }
    };
    #[cfg(not(windows))]
    let child = command.spawn()?;

    // Reap the short-lived `openclaw gateway start` child asynchronously so
    // Unix never retains a zombie entry while keeping the daemon detached.
    tokio::spawn(async move {
        let mut child = child;
        let _ = child.wait().await;
    });
    Ok(())
}

pub(in crate::manager) async fn ensure_local_gateway_ready(
    openclaw_program: &Path,
    home: Option<&Path>,
    environment: &HashMap<String, String>,
    launch_args: &[String],
) -> AgentResult<()> {
    let endpoint = resolve_openclaw_gateway_endpoint(home, environment, launch_args).await;
    ensure_local_gateway_ready_with(
        endpoint,
        OPENCLAW_AUTO_START_READINESS_TIMEOUT,
        OPENCLAW_AUTO_START_POLL_INTERVAL,
        || {
            let program = openclaw_program.to_path_buf();
            let env = environment.clone();
            async move { spawn_detached_gateway_start(&program, &env) }
        },
    )
    .await
}

async fn ensure_local_gateway_ready_with<F, Fut>(
    endpoint: OpenClawGatewayEndpoint,
    readiness_timeout: Duration,
    poll_interval: Duration,
    spawn_start: F,
) -> AgentResult<()>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = std::io::Result<()>>,
{
    if !endpoint.is_local {
        return Ok(());
    }
    if probe_endpoint_once(&endpoint, OPENCLAW_INITIAL_PROBE_TIMEOUT).await {
        return Ok(());
    }

    let _guard = LOCAL_GATEWAY_START_LOCK.lock().await;
    if probe_endpoint_once(&endpoint, OPENCLAW_INITIAL_PROBE_TIMEOUT).await {
        return Ok(());
    }

    tracing::info!(
        endpoint = %endpoint.display,
        "local OpenClaw Gateway is not listening; attempting detached `openclaw gateway start`"
    );
    if let Err(error) = spawn_start().await {
        return Err(AgentError::Runtime(workspace_utils::ui_text!(
            "The local OpenClaw Gateway ({}) is not running, and `openclaw gateway start` failed: {}. \
             Run `openclaw gateway start` yourself (if the background service is not installed, run `openclaw onboard` or `openclaw gateway run`). \
             Troubleshooting: {}",
            "OpenClaw 本地 Gateway ({}) 未启动，自动启动 `openclaw gateway start` 失败：{}。\
             请手动运行 `openclaw gateway start`（未安装后台服务时请运行 `openclaw onboard` 或 `openclaw gateway run`）。\
             排查指南：{}",
            endpoint.display,
            error,
            OPENCLAW_GATEWAY_TROUBLESHOOTING_URL
        )));
    }

    let deadline = Instant::now() + readiness_timeout;
    loop {
        if probe_endpoint_once(&endpoint, OPENCLAW_AUTO_START_PROBE_TIMEOUT).await {
            tracing::info!(
                endpoint = %endpoint.display,
                "local OpenClaw Gateway became ready after auto-start"
            );
            return Ok(());
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        tokio::time::sleep(poll_interval.min(deadline - now)).await;
    }

    Err(AgentError::Runtime(workspace_utils::ui_text!(
        "The local OpenClaw Gateway ({}) is not running and could not be reached within {} seconds of `openclaw gateway start`. \
         Run `openclaw gateway start` first (if the background service is not installed, run `openclaw onboard` or `openclaw gateway run`), \
         or set a remote Gateway address in Settings. Troubleshooting: {}",
        "OpenClaw 本地 Gateway ({}) 未启动，自动执行 `openclaw gateway start` 后在 {} 秒内仍无法连接。\
         请先运行 `openclaw gateway start`（未安装后台服务时请运行 `openclaw onboard` 或 `openclaw gateway run`），\
         或在设置中配置远程 Gateway 地址。排查指南：{}",
        endpoint.display,
        readiness_timeout.as_secs().max(1),
        OPENCLAW_GATEWAY_TROUBLESHOOTING_URL
    )))
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;

    #[tokio::test]
    async fn remote_gateway_endpoint_never_triggers_local_auto_start() {
        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_clone = Arc::clone(&spawns);
        let endpoint =
            parse_openclaw_gateway_endpoint("wss://remote-gw.example.com:18789/ws").unwrap();
        assert!(!endpoint.is_local);

        let result = ensure_local_gateway_ready_with(
            endpoint,
            Duration::from_millis(500),
            Duration::from_millis(50),
            move || async move {
                spawns_clone.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;

        assert!(result.is_ok());
        assert_eq!(spawns.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn listening_local_gateway_skips_auto_start() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let endpoint = parse_openclaw_gateway_endpoint(&format!("ws://{addr}")).unwrap();
        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_clone = Arc::clone(&spawns);

        let result = ensure_local_gateway_ready_with(
            endpoint,
            Duration::from_millis(500),
            Duration::from_millis(50),
            move || async move {
                spawns_clone.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await;

        assert!(result.is_ok());
        assert_eq!(spawns.load(Ordering::SeqCst), 0);
        drop(listener);
    }

    #[tokio::test]
    async fn unreachable_local_gateway_auto_starts_and_waits_for_readiness() {
        let reserved = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = reserved.local_addr().unwrap();
        drop(reserved);

        let endpoint = parse_openclaw_gateway_endpoint(&format!("ws://{addr}")).unwrap();
        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_clone = Arc::clone(&spawns);
        let held_listener = Arc::new(tokio::sync::Mutex::new(None));
        let held_clone = Arc::clone(&held_listener);

        let result = ensure_local_gateway_ready_with(
            endpoint,
            Duration::from_secs(2),
            Duration::from_millis(50),
            move || async move {
                spawns_clone.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    if let Ok(listener) = tokio::net::TcpListener::bind(addr).await {
                        *held_clone.lock().await = Some(listener);
                    }
                });
                Ok(())
            },
        )
        .await;

        assert!(result.is_ok(), "expected auto-start readiness: {result:?}");
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn unreachable_local_gateway_returns_actionable_error_when_start_times_out() {
        let reserved = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = reserved.local_addr().unwrap();
        drop(reserved);

        let endpoint = parse_openclaw_gateway_endpoint(&format!("ws://{addr}")).unwrap();
        let spawns = Arc::new(AtomicUsize::new(0));
        let spawns_clone = Arc::clone(&spawns);

        let err = ensure_local_gateway_ready_with(
            endpoint,
            Duration::from_millis(250),
            Duration::from_millis(50),
            move || async move {
                spawns_clone.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        )
        .await
        .expect_err("must fail when gateway never binds");

        let message = err.to_string();
        assert_eq!(spawns.load(Ordering::SeqCst), 1);
        assert!(message.contains("openclaw gateway start"), "{message}");
        assert!(
            message.contains(OPENCLAW_GATEWAY_TROUBLESHOOTING_URL),
            "{message}"
        );
    }

    #[tokio::test]
    async fn launch_args_url_overrides_local_default_as_remote() {
        let temp = tempfile::tempdir().unwrap();
        let endpoint = resolve_openclaw_gateway_endpoint(
            Some(temp.path()),
            &HashMap::new(),
            &[
                "acp".to_string(),
                "--url".to_string(),
                "https://gw.example.com:8443/acp".to_string(),
            ],
        )
        .await;
        assert_eq!(endpoint.connect_addr, "gw.example.com:8443");
        assert!(!endpoint.is_local);
    }
}
