//! Antigravity ACP sign-in.
//!
//! Official `agy acp` advertises auth methods from `initialize` and
//! launches a loopback Google OAuth flow from `authenticate`. We suppress the
//! server's own `webbrowser.open()` launch via `BROWSER`, strictly validate
//! captured Google OAuth authorization URLs, and open the browser at most once
//! so duplicate login tabs and non-auth links (such as subscription or docs
//! URLs) are never launched.

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::Command,
};
use url::Url;
use workspace_utils::process::new_hidden_tokio_command;

use crate::{
    AgentId, AgentSessionControlsSnapshot, prepare_agent_runtime_temp_session, recorded_auth_method,
};

pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

const ANTIGRAVITY_AUTH_STDOUT_PREFIX: &str =
    "Open the following link to authenticate the ACP server: ";
const DIMO_ANTIGRAVITY_AUTH_BROWSER_MARKER: &str = "__DIMO_ANTIGRAVITY_AUTH_URL__";
const ANTIGRAVITY_CODE_REDIRECT_URI: &str = "https://antigravity.google/oauth-callback";
const MAX_AUTHORIZATION_URL_LENGTH: usize = 16_384;
const MAX_BROWSER_HELPER_LINE_LENGTH: usize = MAX_AUTHORIZATION_URL_LENGTH + 128;

// Python's `webbrowser` splits `BROWSER` on `os.pathsep` (`;` on Windows, `:` on Unix)
// before shlex-splitting arguments. Keep this snippet free of `;` and `:`, and exit 0
// on EPIPE so Python never falls back to launching the OS browser after cancellation.
const NODE_BROWSER_HELPER_SOURCE: &str = concat!(
    r#"process.stderr.on("error",()=>process.exit(0)).write(""#,
    "__DIMO_ANTIGRAVITY_AUTH_URL__",
    r#""+JSON.stringify(process.argv[1])+"\n",()=>process.exit(0))"#,
);

const REMOVED_INHERITED_ENV_KEYS: &[&str] = &[
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GCLOUD_PROJECT",
    "CLOUDSDK_CORE_PROJECT",
    "AGY_ACP_CCPA_PROJECT",
    "AGY_ACP_ENABLE_OAUTH",
    "BROWSER",
    "CHROME_CRASHPAD_PIPE_NAME",
    "ELECTRON_RUN_AS_NODE",
];

struct SignInOpener {
    opened: Mutex<Option<String>>,
    open: Box<dyn Fn(&str) + Send + Sync>,
}

impl SignInOpener {
    fn system() -> Arc<Self> {
        Arc::new(Self {
            opened: Mutex::new(None),
            open: Box::new(|url: &str| {
                let url = url.to_string();
                tokio::spawn(async move {
                    if let Err(error) = workspace_utils::browser::open_browser(&url).await {
                        tracing::warn!(%error, "could not open the Antigravity sign-in page");
                    }
                });
            }),
        })
    }

    fn discard() -> Arc<Self> {
        Arc::new(Self {
            opened: Mutex::new(None),
            open: Box::new(|_| {}),
        })
    }

    /// Validates `raw_url` as a genuine Google OAuth sign-in URL and opens the
    /// browser at most once per sign-in flow.
    fn note_authorization_url(&self, raw_url: &str) -> bool {
        let Some(valid_url) = parse_antigravity_authorization_url(raw_url) else {
            return false;
        };
        let should_open = {
            let mut opened = self
                .opened
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if opened.is_some() {
                false
            } else {
                *opened = Some(valid_url.clone());
                true
            }
        };
        if should_open {
            (self.open)(&valid_url);
        }
        true
    }

    fn note_stderr_line(&self, line: &str) {
        let message = line.trim_end_matches(['\r', '\n']);
        if message.len() > MAX_BROWSER_HELPER_LINE_LENGTH {
            return;
        }
        if let Some(payload) = message.strip_prefix(DIMO_ANTIGRAVITY_AUTH_BROWSER_MARKER) {
            let decoded =
                serde_json::from_str::<String>(payload).unwrap_or_else(|_| payload.to_string());
            self.note_authorization_url(&decoded);
            return;
        }
        if let Some(url) = message.strip_prefix(ANTIGRAVITY_AUTH_STDOUT_PREFIX) {
            self.note_authorization_url(url);
        }
    }

    fn note_stdout_non_json_line(&self, line: &str) {
        let message = line.trim();
        if message.len() > MAX_BROWSER_HELPER_LINE_LENGTH {
            return;
        }
        if let Some(url) = message.strip_prefix(ANTIGRAVITY_AUTH_STDOUT_PREFIX) {
            self.note_authorization_url(url);
        }
    }
}

/// Query the active CLI login without reading keyring contents. Only an
/// explicit logout action may request removal of the active credential.
#[derive(Clone, Copy)]
pub enum AntigravityAccountAction {
    Check,
    Logout,
}

pub async fn antigravity_account_action(
    program: &Path,
    env: &HashMap<String, String>,
    action: AntigravityAccountAction,
) -> Result<bool, String> {
    let mut args = Vec::new();
    crate::antigravity_auth::antigravity_acp_args(env, &mut args)?;
    let mut command = new_hidden_tokio_command(program, &args);
    command
        .envs(env)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    crate::antigravity_auth::isolate_antigravity_environment(&mut command, env);
    workspace_utils::process::scrub_host_secret_env_tokio(&mut command);
    let mut child = command.spawn().map_err(|err| err.to_string())?;
    let mut reader = BufReader::new(child.stdout.take().ok_or("Missing ACP stdout")?);
    let mut writer = child.stdin.take().ok_or("Missing ACP stdin")?;
    let opener = SignInOpener::discard();
    tokio::time::timeout(Duration::from_secs(8), async {
        let mut id = 1;
        let init = call(
            &mut reader,
            &mut writer,
            &mut id,
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{}}),
            &opener,
        )
        .await
        .map_err(|err| err.message)?;
        crate::validate_antigravity_version(
            init.pointer("/agentInfo/version")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )?;
        let method = match action {
            AntigravityAccountAction::Check => "session/list",
            AntigravityAccountAction::Logout => "logout",
        };
        match call(
            &mut reader,
            &mut writer,
            &mut id,
            method,
            json!({}),
            &opener,
        )
        .await
        {
            Ok(_) => Ok(matches!(action, AntigravityAccountAction::Check)),
            Err(err) if err.auth_required => Ok(false),
            Err(err) => Err(err.message),
        }
    })
    .await
    .map_err(|_| "Antigravity account check timed out".to_owned())?
}

pub async fn run_antigravity_login(
    program: &Path,
    args: &[String],
    env: &HashMap<String, String>,
    cwd: &Path,
    timeout: Duration,
) -> Result<Option<AgentSessionControlsSnapshot>, String> {
    run_antigravity_login_with_progress(program, args, env, cwd, timeout, || {}).await
}

pub async fn run_antigravity_login_with_progress<F>(
    program: &Path,
    args: &[String],
    env: &HashMap<String, String>,
    _cwd: &Path,
    timeout: Duration,
    on_authenticated: F,
) -> Result<Option<AgentSessionControlsSnapshot>, String>
where
    F: Fn() + Send + Sync,
{
    let mut env = env.clone();
    let agent_id = AgentId::parse("antigravity").expect("bundled AgentId");
    // Declared before `child` so the temp directory is removed after
    // `kill_on_drop` stops the CLI.
    let runtime_temp = prepare_agent_runtime_temp_session(&agent_id).map_err(|err| {
        format!("could not create a writable temporary directory for Antigravity ({err})")
    })?;
    runtime_temp.bind_env(&mut env);

    // Use a disposable empty workspace so `session/new` verification never scans
    // the user's home directory or leaves stray session files behind.
    let login_cwd = runtime_temp.path().join("workspace");
    std::fs::create_dir_all(&login_cwd)
        .map_err(|err| format!("could not create an Antigravity sign-in workspace ({err})"))?;

    let mut args = args.to_vec();
    crate::antigravity_auth::antigravity_acp_args(&env, &mut args)?;
    env.insert(
        "AGY_CLI_DISABLE_AUTO_UPDATE".to_string(),
        "true".to_string(),
    );
    if let Some(browser_cmd) = resolve_browser_suppression_command().await {
        env.insert("BROWSER".to_string(), browser_cmd);
    }

    let mut command: Command = new_hidden_tokio_command(program, &args);
    for key in REMOVED_INHERITED_ENV_KEYS {
        command.env_remove(key);
    }
    command
        .envs(&env)
        .current_dir(&login_cwd)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    crate::antigravity_auth::isolate_antigravity_environment(&mut command, &env);
    workspace_utils::process::scrub_host_secret_env_tokio(&mut command);
    let mut child = command
        .spawn()
        .map_err(|err| format!("could not start {} ({err})", program.display()))?;
    if let Some(pid) = child.id() {
        runtime_temp.record_owner_pid(pid);
    }
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("the Antigravity server did not expose its stdio".to_string());
    };
    let opener = SignInOpener::system();
    if let Some(stderr) = child.stderr.take() {
        let opener = Arc::clone(&opener);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                opener.note_stderr_line(&line);
            }
        });
    }
    let cwd = login_cwd.to_string_lossy().into_owned();
    let preferred = recorded_auth_method(&env).unwrap_or("oauth-personal");
    match tokio::time::timeout(
        timeout,
        sign_in_with(
            BufReader::new(stdout),
            stdin,
            &cwd,
            preferred,
            &opener,
            &on_authenticated,
        ),
    )
    .await
    {
        Ok(Ok(None)) => Err(
            "Antigravity sign-in returned no available models. Check the active account and retry."
                .into(),
        ),
        Ok(result) => result,
        Err(_) => Err(format!(
            "sign-in did not finish within {} seconds",
            timeout.as_secs()
        )),
    }
}

async fn resolve_browser_suppression_command() -> Option<String> {
    if let Some(node_path) = workspace_utils::shell::resolve_executable_path("node").await
        && let Some(cmd) = build_node_browser_suppression_command(&node_path, cfg!(windows))
    {
        return Some(cmd);
    }
    #[cfg(windows)]
    {
        Some(
            [
                "powershell.exe",
                "-NoProfile",
                "-Command",
                r#"[Console]::Error.WriteLine("__DIMO_ANTIGRAVITY_AUTH_URL__" + $args[0])"#,
                "%s",
            ]
            .into_iter()
            .map(quote_browser_argument)
            .collect::<Vec<_>>()
            .join(" "),
        )
    }
    #[cfg(not(windows))]
    {
        Some(
            [
                "/bin/sh",
                "-c",
                r#"printf "__DIMO_ANTIGRAVITY_AUTH_URL__%s\n" "$1" >&2"#,
                "_",
                "%s",
            ]
            .into_iter()
            .map(quote_browser_argument)
            .collect::<Vec<_>>()
            .join(" "),
        )
    }
}

fn quote_browser_argument(value: &str) -> String {
    format!("'{}'", value.replace('\'', r#"'"'"'"#))
}

fn build_node_browser_suppression_command(node_executable: &Path, windows: bool) -> Option<String> {
    let raw = node_executable.to_str()?;
    let helper_executable = if windows {
        raw.replace('\\', "/")
    } else {
        raw.to_string()
    };
    if helper_executable.is_empty()
        || helper_executable.contains('\r')
        || helper_executable.contains('\n')
        || helper_executable.contains('\0')
        || helper_executable.contains("%s")
    {
        return None;
    }
    let command = [
        helper_executable.as_str(),
        "-e",
        NODE_BROWSER_HELPER_SOURCE,
        "--",
        "%s",
    ]
    .into_iter()
    .map(quote_browser_argument)
    .collect::<Vec<_>>()
    .join(" ");
    let path_sep = if windows { ';' } else { ':' };
    if command.contains(path_sep) {
        return None;
    }
    Some(command)
}

/// Validates that `raw` is a genuine Antigravity Google OAuth sign-in URL
/// (loopback `/o/oauth2/v2/auth` or code-flow `/o/oauth2/auth`), rejecting
/// subscription links, docs pages, and arbitrary URLs.
pub(crate) fn parse_antigravity_authorization_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_AUTHORIZATION_URL_LENGTH
        || trimmed.chars().any(char::is_whitespace)
    {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https"
        || parsed.host_str() != Some("accounts.google.com")
        || parsed.port().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    let is_loopback_flow = match parsed.path() {
        "/o/oauth2/v2/auth" => true,
        "/o/oauth2/auth" => false,
        _ => return None,
    };

    let mut response_types = Vec::new();
    let mut states = Vec::new();
    let mut redirect_uris = Vec::new();
    for (key, value) in parsed.query_pairs() {
        match key.as_ref() {
            "response_type" => response_types.push(value.into_owned()),
            "state" => states.push(value.into_owned()),
            "redirect_uri" => redirect_uris.push(value.into_owned()),
            _ => {}
        }
    }
    if response_types.len() != 1 || response_types[0] != "code" {
        return None;
    }
    if states.len() != 1 {
        return None;
    }
    let state = &states[0];
    if state.is_empty() || state.len() > 512 || state.chars().any(char::is_whitespace) {
        return None;
    }
    if redirect_uris.len() != 1 {
        return None;
    }
    let redirect_uri = &redirect_uris[0];
    if is_loopback_flow {
        let redirect = Url::parse(redirect_uri).ok()?;
        if redirect.scheme() != "http"
            || redirect.host_str() != Some("127.0.0.1")
            || redirect.path() != "/"
            || redirect.query().is_some()
            || redirect.fragment().is_some()
            || !redirect.username().is_empty()
            || redirect.password().is_some()
            || redirect.port().is_none_or(|port| port < 1024)
        {
            return None;
        }
    } else if redirect_uri != ANTIGRAVITY_CODE_REDIRECT_URI {
        return None;
    }

    Some(trimmed.to_string())
}

#[cfg(test)]
async fn sign_in<R, W>(
    reader: R,
    writer: W,
    cwd: &str,
) -> Result<Option<AgentSessionControlsSnapshot>, String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    sign_in_with(
        reader,
        writer,
        cwd,
        "oauth-personal",
        &SignInOpener::discard(),
        &|| {},
    )
    .await
}

async fn sign_in_with<R, W, F>(
    mut reader: R,
    mut writer: W,
    cwd: &str,
    preferred_method: &str,
    opener: &SignInOpener,
    on_authenticated: &F,
) -> Result<Option<AgentSessionControlsSnapshot>, String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
    F: Fn(),
{
    let agent_id = AgentId::parse("antigravity").expect("bundled AgentId");
    let mut next_id = 1u64;
    let initialized = call(
        &mut reader,
        &mut writer,
        &mut next_id,
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": { "elicitation": { "url": {} } }
        }),
        opener,
    )
    .await
    .map_err(|error| error.message)?;
    if let Some(version) = initialized
        .pointer("/agentInfo/version")
        .and_then(Value::as_str)
    {
        crate::validate_antigravity_version(version)?;
    }
    let methods = advertised_methods(&initialized);
    // Recent agy releases share a single Google sign-in for personal and enterprise accounts.
    let preferred_method = if preferred_method == "oauth-business"
        && !methods.iter().any(|method| method == preferred_method)
        && methods.iter().any(|method| method == "oauth-personal")
    {
        "oauth-personal"
    } else {
        preferred_method
    };
    if !methods.is_empty() && !methods.iter().any(|method| method == preferred_method) {
        return Err(format!(
            "This agy version does not offer {preferred_method} authentication."
        ));
    }
    let mut authenticated = false;
    if !methods.is_empty() {
        let method = preferred_method;
        call(
            &mut reader,
            &mut writer,
            &mut next_id,
            "authenticate",
            json!({ "methodId": method }),
            opener,
        )
        .await
        .map_err(|error| error.message)?;
        authenticated = true;
        on_authenticated();
    }
    let session_new = match call(
        &mut reader,
        &mut writer,
        &mut next_id,
        "session/new",
        json!({ "cwd": cwd, "mcpServers": [] }),
        opener,
    )
    .await
    {
        Ok(result) => result,
        Err(error) if error.auth_required && !authenticated => {
            let method = preferred_method;
            call(
                &mut reader,
                &mut writer,
                &mut next_id,
                "authenticate",
                json!({ "methodId": method }),
                opener,
            )
            .await
            .map_err(|error| error.message)?;
            on_authenticated();
            call(
                &mut reader,
                &mut writer,
                &mut next_id,
                "session/new",
                json!({ "cwd": cwd, "mcpServers": [] }),
                opener,
            )
            .await
            .map_err(|error| error.message)?
        }
        Err(error) => return Err(error.message),
    };
    Ok(crate::manager::controls_snapshot_from_acp_handshake(
        &agent_id,
        &initialized,
        session_new,
    ))
}

struct RequestError {
    message: String,
    auth_required: bool,
}

async fn call<R, W>(
    reader: &mut R,
    writer: &mut W,
    next_id: &mut u64,
    method: &str,
    params: Value,
    opener: &SignInOpener,
) -> Result<Value, RequestError>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let id = *next_id;
    *next_id += 1;
    let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
    writer
        .write_all(format!("{message}\n").as_bytes())
        .await
        .map_err(|err| RequestError::plain(err.to_string()))?;
    writer
        .flush()
        .await
        .map_err(|err| RequestError::plain(err.to_string()))?;
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .await
            .map_err(|err| RequestError::plain(err.to_string()))?;
        if read == 0 {
            return Err(RequestError::plain(
                "the Antigravity server stopped before sign-in finished".to_string(),
            ));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(response) = serde_json::from_str::<Value>(trimmed) else {
            opener.note_stdout_non_json_line(trimmed);
            continue;
        };
        if response.get("method").is_some() && response.get("id").is_some() {
            reply_to_server(writer, &response, opener).await?;
            continue;
        }
        if response.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        if let Some(error) = response.get("error") {
            return Err(RequestError::from_agent(error));
        }
        return Ok(response.get("result").cloned().unwrap_or(Value::Null));
    }
}

async fn reply_to_server<W>(
    writer: &mut W,
    request: &Value,
    opener: &SignInOpener,
) -> Result<(), RequestError>
where
    W: AsyncWrite + Unpin,
{
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let result = if method == "session/request_permission" {
        json!({ "outcome": { "outcome": "cancelled" } })
    } else if method == "elicitation/create" {
        let accepted = request
            .pointer("/params/url")
            .and_then(Value::as_str)
            .is_some_and(|url| opener.note_authorization_url(url));
        let action = if accepted { "accept" } else { "cancel" };
        json!({ "action": action })
    } else {
        json!({})
    };
    let reply = json!({
        "jsonrpc": "2.0",
        "id": request.get("id").cloned().unwrap_or(Value::Null),
        "result": result
    });
    writer
        .write_all(format!("{reply}\n").as_bytes())
        .await
        .map_err(|err| RequestError::plain(err.to_string()))?;
    writer
        .flush()
        .await
        .map_err(|err| RequestError::plain(err.to_string()))?;
    Ok(())
}

impl RequestError {
    fn plain(message: String) -> Self {
        Self {
            message,
            auth_required: false,
        }
    }

    fn from_agent(error: &Value) -> Self {
        let message = error_message(error);
        let top = error.get("message").and_then(Value::as_str).unwrap_or("");
        let detail = error
            .pointer("/data/message")
            .and_then(Value::as_str)
            .unwrap_or("");
        let auth_required = top == "Authentication required"
            && (detail.is_empty() || detail == "Authentication required");
        Self {
            message,
            auth_required,
        }
    }
}

fn advertised_methods(result: &Value) -> Vec<String> {
    result
        .get("authMethods")
        .and_then(Value::as_array)
        .map(|methods| {
            methods
                .iter()
                .filter_map(|method| method.get("id").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn error_message(error: &Value) -> String {
    error
        .pointer("/data/message")
        .or_else(|| error.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("sign-in failed")
        .to_string()
}

#[cfg(test)]
mod tests {
    use tokio::io::{DuplexStream, duplex};

    use super::*;

    const SAMPLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&client_id=abc&redirect_uri=http%3A%2F%2F127.0.0.1%3A58720%2F&scope=openid+email&state=state-123";

    async fn serve(stream: DuplexStream, session_new: Value) -> Vec<String> {
        let (read, mut write) = tokio::io::split(stream);
        let mut lines = BufReader::new(read).lines();
        let mut methods = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            let request: Value = serde_json::from_str(&line).unwrap();
            let method = request["method"].as_str().unwrap().to_string();
            let reply = if method == "session/new" {
                let mut reply = session_new.clone();
                reply["id"] = request["id"].clone();
                reply
            } else {
                json!({ "jsonrpc": "2.0", "id": request["id"], "result": {} })
            };
            methods.push(method);
            write
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
            if methods.len() == 2 {
                break;
            }
        }
        methods
    }

    #[tokio::test]
    async fn sign_in_succeeds_once_the_server_opens_a_session() {
        let (client, server) = duplex(4096);
        let server = tokio::spawn(serve(
            server,
            json!({ "jsonrpc": "2.0", "result": { "sessionId": "s1" } }),
        ));
        let (read, write) = tokio::io::split(client);

        let result = sign_in(BufReader::new(read), write, "/work").await;

        assert!(result.is_ok());
        assert_eq!(server.await.unwrap(), ["initialize", "session/new"]);
    }

    #[tokio::test]
    async fn sign_in_reports_why_the_server_refused() {
        let (client, server) = duplex(4096);
        tokio::spawn(serve(
            server,
            json!({
                "jsonrpc": "2.0",
                "error": {
                    "code": -32000,
                    "message": "Authentication required",
                    "data": { "message": "gcp.project is required" }
                }
            }),
        ));
        let (read, write) = tokio::io::split(client);

        let result = sign_in(BufReader::new(read), write, "/work").await;

        assert_eq!(result, Err("gcp.project is required".to_string()));
    }

    #[tokio::test]
    async fn sign_in_fails_when_the_server_exits_first() {
        let (client, server) = duplex(4096);
        drop(server);
        let (read, write) = tokio::io::split(client);

        let result = sign_in(BufReader::new(read), write, "/work").await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn sign_in_authenticates_with_the_advertised_method_before_opening_a_session() {
        let (client, server) = duplex(8192);
        let server = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut lines = BufReader::new(read).lines();
            let mut methods = Vec::new();
            let mut method_id = None;
            while let Some(line) = lines.next_line().await.unwrap() {
                let request: Value = serde_json::from_str(&line).unwrap();
                let method = request["method"].as_str().unwrap().to_string();
                let reply = if method == "initialize" {
                    json!({
                        "jsonrpc": "2.0",
                        "id": request["id"],
                        "result": {
                            "authMethods": [
                                { "id": "oauth-business" },
                                { "id": "oauth-personal" }
                            ]
                        }
                    })
                } else if method == "authenticate" {
                    method_id = request["params"]["methodId"].as_str().map(str::to_string);
                    json!({ "jsonrpc": "2.0", "id": request["id"], "result": {} })
                } else {
                    json!({
                        "jsonrpc": "2.0",
                        "id": request["id"],
                        "result": { "sessionId": "s1" }
                    })
                };
                methods.push(method);
                write
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
                if methods.len() == 3 {
                    break;
                }
            }
            (methods, method_id)
        });
        let (read, write) = tokio::io::split(client);

        let auth_notified = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let auth_notified_clone = Arc::clone(&auth_notified);
        let result = sign_in_with(
            BufReader::new(read),
            write,
            "/work",
            "oauth-business",
            &SignInOpener::discard(),
            &move || {
                auth_notified_clone.store(true, std::sync::atomic::Ordering::SeqCst);
            },
        )
        .await;

        assert!(result.is_ok());
        assert!(auth_notified.load(std::sync::atomic::Ordering::SeqCst));
        let (methods, method_id) = server.await.unwrap();
        assert_eq!(methods, ["initialize", "authenticate", "session/new"]);
        assert_eq!(method_id.as_deref(), Some("oauth-business"));
    }

    #[tokio::test]
    async fn sign_in_opens_only_one_validated_auth_url_and_ignores_subscription_and_response_links()
    {
        let (client, server) = duplex(16384);
        let opened = Arc::new(Mutex::new(Vec::new()));
        let opener = Arc::new(SignInOpener {
            opened: Mutex::new(None),
            open: {
                let opened = Arc::clone(&opened);
                Box::new(move |url: &str| opened.lock().unwrap().push(url.to_string()))
            },
        });
        let server = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut lines = BufReader::new(read).lines();
            let mut client_replies = Vec::new();
            while let Some(line) = lines.next_line().await.unwrap() {
                let request: Value = serde_json::from_str(&line).unwrap();
                let method = request["method"].as_str().unwrap();
                if method == "initialize" {
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": request["id"],
                        "result": {
                            "docsUrl": "https://antigravity.google/docs",
                            "subscriptionUrl": "https://one.google.com/about/google-ai-plans/"
                        }
                    });
                    write
                        .write_all(format!("{reply}\n").as_bytes())
                        .await
                        .unwrap();
                    continue;
                }
                write
                    .write_all(
                        format!("{ANTIGRAVITY_AUTH_STDOUT_PREFIX}{SAMPLE_AUTH_URL}\n").as_bytes(),
                    )
                    .await
                    .unwrap();
                // Duplicate auth elicitation must not open a second browser tab.
                let auth_elicitation = json!({
                    "jsonrpc": "2.0",
                    "id": 9,
                    "method": "elicitation/create",
                    "params": { "mode": "url", "url": SAMPLE_AUTH_URL }
                });
                write
                    .write_all(format!("{auth_elicitation}\n").as_bytes())
                    .await
                    .unwrap();
                let reply1: Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                client_replies.push(reply1);

                // Subscription elicitation must be cancelled and never opened in browser.
                let sub_elicitation = json!({
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "elicitation/create",
                    "params": { "mode": "url", "url": "https://one.google.com/about/google-ai-plans/" }
                });
                write
                    .write_all(format!("{sub_elicitation}\n").as_bytes())
                    .await
                    .unwrap();
                let reply2: Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                client_replies.push(reply2);

                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": request["id"],
                    "result": {
                        "sessionId": "s1",
                        "upgradeUrl": "https://one.google.com/ai-student"
                    }
                });
                write
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
                break;
            }
            client_replies
        });
        let (read, write) = tokio::io::split(client);

        let result = sign_in_with(
            BufReader::new(read),
            write,
            "/work",
            "oauth-personal",
            &opener,
            &|| {},
        )
        .await;

        assert!(result.is_ok());
        assert_eq!(opened.lock().unwrap().as_slice(), [SAMPLE_AUTH_URL]);
        let replies = server.await.unwrap();
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[0]["id"], 9);
        assert_eq!(replies[0]["result"]["action"], "accept");
        assert_eq!(replies[1]["id"], 10);
        assert_eq!(replies[1]["result"]["action"], "cancel");
    }

    #[test]
    fn authorization_url_validation_accepts_only_google_oauth_flows() {
        assert_eq!(
            parse_antigravity_authorization_url(SAMPLE_AUTH_URL).as_deref(),
            Some(SAMPLE_AUTH_URL)
        );
        let code_url = "https://accounts.google.com/o/oauth2/auth?response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=abc";
        assert_eq!(
            parse_antigravity_authorization_url(code_url).as_deref(),
            Some(code_url)
        );

        // Reject subscription, docs, non-loopback redirects, low ports, and fragments.
        for rejected in [
            "https://one.google.com/about/google-ai-plans/",
            "https://antigravity.google/pricing",
            "https://cloud.google.com/vertex-ai",
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=abc",
            "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&redirect_uri=https%3A%2F%2Fevil.example%2F&state=s",
            "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A80%2F&state=s",
            "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&redirect_uri=http%3A%2F%2F127.0.0.1%3A58720%2F&state=s#frag",
        ] {
            assert_eq!(parse_antigravity_authorization_url(rejected), None);
        }
    }

    #[test]
    fn stderr_handler_deduplicates_browser_marker_and_prefix_and_ignores_noise() {
        let opened = Arc::new(Mutex::new(Vec::new()));
        let opener = SignInOpener {
            opened: Mutex::new(None),
            open: {
                let opened = Arc::clone(&opened);
                Box::new(move |url: &str| opened.lock().unwrap().push(url.to_string()))
            },
        };

        opener.note_stderr_line(
            "I1130 11:56:27 main.py:124] Upgrade at https://one.google.com/about/google-ai-plans/",
        );
        opener.note_stderr_line(&format!(
            "{DIMO_ANTIGRAVITY_AUTH_BROWSER_MARKER}{}",
            serde_json::to_string(SAMPLE_AUTH_URL).unwrap()
        ));
        opener.note_stderr_line(&format!(
            "{ANTIGRAVITY_AUTH_STDOUT_PREFIX}{SAMPLE_AUTH_URL}"
        ));

        assert_eq!(opened.lock().unwrap().as_slice(), [SAMPLE_AUTH_URL]);
    }

    #[test]
    fn node_browser_suppression_command_avoids_os_path_separator() {
        let win = build_node_browser_suppression_command(
            Path::new(r"C:\Program Files\nodejs\node.exe"),
            true,
        )
        .expect("windows node command");
        assert!(!win.contains(';'));
        assert!(win.starts_with("'C:/Program Files/nodejs/node.exe'"));

        let unix = build_node_browser_suppression_command(Path::new("/usr/local/bin/node"), false)
            .expect("unix node command");
        assert!(!unix.contains(':'));
        assert!(unix.starts_with("'/usr/local/bin/node'"));

        assert_eq!(
            build_node_browser_suppression_command(Path::new("/bad:dir/node"), false),
            None
        );
    }

    #[tokio::test]
    async fn sign_in_captures_session_controls_and_models_from_handshake() {
        let (client, server) = duplex(16384);
        let server = tokio::spawn(async move {
            let (read, mut write) = tokio::io::split(server);
            let mut lines = BufReader::new(read).lines();
            while let Some(line) = lines.next_line().await.unwrap() {
                let request: Value = serde_json::from_str(&line).unwrap();
                let method = request["method"].as_str().unwrap();
                let reply = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": request["id"],
                        "result": {
                            "protocolVersion": 1,
                            "agentCapabilities": {
                                "loadSession": true,
                                "sessionCapabilities": { "resume": {}, "list": {} },
                                "auth": { "logout": {} }
                            },
                            "authMethods": [{ "id": "oauth-personal" }]
                        }
                    }),
                    "authenticate" => json!({
                        "jsonrpc": "2.0",
                        "id": request["id"],
                        "result": {}
                    }),
                    "session/new" => json!({
                        "jsonrpc": "2.0",
                        "id": request["id"],
                        "result": {
                            "sessionId": "s-ultra",
                            "modes": {
                                "currentModeId": "default",
                                "availableModes": [
                                    { "id": "default", "name": "Default" },
                                    { "id": "accept-edits", "name": "Accept edits" },
                                    { "id": "plan", "name": "Plan" }
                                ]
                            },
                            "configOptions": [
                                {
                                    "id": "model",
                                    "name": "Model",
                                    "category": "model",
                                    "type": "select",
                                    "currentValue": "gemini-4-neon",
                                    "options": [
                                        { "value": "gemini-4-neon", "name": "Gemini 4 Neon" },
                                        { "value": "gemini-4-carbon", "name": "Gemini 4 Carbon" },
                                        { "value": "gemini-4-hydrogen", "name": "Gemini 4 Hydrogen" },
                                        { "value": "gemini-3.8-flash", "name": "Gemini 3.8 Flash" }
                                    ]
                                },
                                {
                                    "id": "thinking_level",
                                    "name": "Thinking Level",
                                    "category": "thought_level",
                                    "type": "select",
                                    "currentValue": "high",
                                    "options": [
                                        { "value": "low", "name": "Low" },
                                        { "value": "high", "name": "High" }
                                    ]
                                },
                                {
                                    "id": "mode",
                                    "name": "Session Mode",
                                    "category": "mode",
                                    "type": "select",
                                    "currentValue": "default",
                                    "options": [
                                        { "value": "default", "name": "Default" },
                                        { "value": "accept-edits", "name": "Accept edits" },
                                        { "value": "plan", "name": "Plan" }
                                    ]
                                }
                            ]
                        }
                    }),
                    _ => break,
                };
                write
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .unwrap();
                if method == "session/new" {
                    break;
                }
            }
        });
        let (read, write) = tokio::io::split(client);

        let controls = sign_in(BufReader::new(read), write, "/work")
            .await
            .expect("sign_in succeeds")
            .expect("controls captured");
        server.await.unwrap();

        assert_eq!(controls.current_mode.as_deref(), Some("accept-edits"));
        let mode_ids: Vec<&str> = controls.modes.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(mode_ids, vec!["accept-edits", "plan", "yolo"]);
        let model_option = controls
            .config_options
            .iter()
            .find(|opt| opt.key == "model")
            .expect("model option");
        let model_values: Vec<&str> = model_option
            .choices
            .iter()
            .filter_map(|c| c.value.as_str())
            .collect();
        assert_eq!(
            model_values,
            vec![
                "gemini-4-neon",
                "gemini-4-carbon",
                "gemini-4-hydrogen",
                "gemini-3.8-flash"
            ]
        );
        assert!(
            controls
                .capabilities
                .as_ref()
                .is_some_and(|c| c.load_session)
        );
    }
}
