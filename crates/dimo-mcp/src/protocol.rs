use super::*;

impl pulse_bridge::HostCommandCaller for Companion {
    fn call_host_command<'a>(
        &'a self,
        command: &'a str,
        operation_id: &'a str,
        args: &'a Value,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Value, client::HostCallError>> + Send + 'a>,
    > {
        Box::pin(async move {
            if self.uses_http() {
                let server_url = self.server_url.as_deref().unwrap_or_default();
                let bearer = self.effective_bearer_token();
                match client::call_host_v1_command(
                    server_url,
                    bearer,
                    self.conversation_id.as_deref(),
                    command,
                    operation_id,
                    args,
                )
                .await
                {
                    Ok(data) => Ok(data),
                    Err(v1_err) if v1_err.unmounted_v1_route => {
                        let message = BrokerMessage::Collaborate(BrokerCollaborateRequest {
                            token: self.token.clone(),
                            name: command.to_string(),
                            arguments: args.clone(),
                        });
                        let broker_resp = client::call_http(
                            server_url,
                            bearer,
                            self.conversation_id.as_deref(),
                            &self.product,
                            &message,
                        )
                        .await
                        .map_err(|io_err| client::HostCallError::transport(io_err.to_string()))?;
                        client::unwrap_broker_command_response(broker_resp)
                    }
                    Err(err) => Err(err),
                }
            } else if self.uses_socket() {
                let message = BrokerMessage::Collaborate(BrokerCollaborateRequest {
                    token: self.token.clone(),
                    name: command.to_string(),
                    arguments: args.clone(),
                });
                let broker_resp = client::call_broker(&self.socket_path, &message)
                    .await
                    .map_err(|io_err| client::HostCallError::transport(io_err.to_string()))?;
                client::unwrap_broker_command_response(broker_resp)
            } else {
                Err(client::HostCallError::transport(
                    "no Host HTTP or Socket IPC transport configured",
                ))
            }
        })
    }
}

pub(super) fn required_string(arguments: &Value, name: &str) -> Result<String, String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("{name} is required"))
}

pub(super) fn resolve_conversation_id(flag: Option<String>) -> Option<String> {
    flag.or_else(|| std::env::var("DIMO_CONVERSATION_ID").ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Handshake-era MCP revisions this companion can speak. `2026-07-28` is
/// modern/stateless: Claude Code 2.1.292+ stdio probes it via `server/discover`
/// and stays on that revision when the probe returns `supportedVersions`.
/// An `initialize` request still selects handshake semantics; an omitted or
/// unknown handshake version must not be answered as modern.
pub(super) const SUPPORTED_MCP_PROTOCOLS: &[&str] = &[
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
    "2026-07-28",
];
pub(super) const DEFAULT_MCP_PROTOCOL: &str = "2025-11-25";
pub(super) const MODERN_MCP_PROTOCOL: &str = "2026-07-28";
pub(super) const MCP_PROTOCOL_VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";
pub(super) const MCP_SERVER_INFO_META: &str = "io.modelcontextprotocol/serverInfo";

pub(super) fn negotiate_protocol(params: Option<&Value>) -> &'static str {
    let requested = params
        .and_then(|value| value.get("protocolVersion"))
        .and_then(Value::as_str);
    SUPPORTED_MCP_PROTOCOLS
        .iter()
        .copied()
        .find(|version| Some(*version) == requested)
        .unwrap_or(DEFAULT_MCP_PROTOCOL)
}

pub(super) fn server_info(product: &str) -> Value {
    let name = if product == "superagent" {
        "Dimo-superagent-mcp"
    } else {
        "dimo-mcp"
    };
    json!({
        "name": name,
        "version": env!("CARGO_PKG_VERSION")
    })
}

pub(super) fn meta_protocol_version(params: Option<&Value>) -> Option<&str> {
    params.and_then(|value| {
        value
            .get(MCP_PROTOCOL_VERSION_META)
            .or_else(|| {
                value
                    .get("_meta")
                    .and_then(|meta| meta.get(MCP_PROTOCOL_VERSION_META))
            })
            .and_then(Value::as_str)
    })
}

pub(super) fn discover_result(product: &str) -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": [MODERN_MCP_PROTOCOL],
        "capabilities": { "tools": {} },
        "_meta": { MCP_SERVER_INFO_META: server_info(product) }
    })
}

pub(super) fn modernize_result(params: Option<&Value>, mut result: Value, product: &str) -> Value {
    if meta_protocol_version(params) != Some(MODERN_MCP_PROTOCOL) {
        return result;
    }
    if let Some(object) = result.as_object_mut() {
        object
            .entry("resultType")
            .or_insert_with(|| json!("complete"));
        object
            .entry("_meta")
            .or_insert_with(|| json!({ MCP_SERVER_INFO_META: server_info(product) }));
    }
    result
}

pub(super) fn initialize_result(params: Option<&Value>, product: &str) -> Value {
    json!({
        "protocolVersion": negotiate_protocol(params),
        "capabilities": { "tools": {} },
        "serverInfo": server_info(product)
    })
}

pub(super) fn next_handle() -> String {
    format!(
        "h-{}-{}",
        std::process::id(),
        HANDLE_COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// Stable string key for a JSON-RPC id (number or string).
pub(super) fn id_key(id: &Option<Value>) -> Option<String> {
    id.as_ref().map(Value::to_string)
}

pub(super) fn respond(id: Option<Value>, result: Value) -> Option<String> {
    let id = id?;
    serde_json::to_string(&json!({ "jsonrpc": "2.0", "id": id, "result": result })).ok()
}

pub(super) fn respond_error(id: Option<Value>, code: i64, message: &str) -> Option<String> {
    let id = id?;
    serde_json::to_string(
        &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    )
    .ok()
}

pub(super) async fn write_opt<W: AsyncWrite + Unpin>(
    stdout: &Arc<Mutex<W>>,
    response: Option<String>,
) -> bool {
    let Some(response) = response else {
        return false;
    };
    let mut out = stdout.lock().await;
    out.write_all(response.as_bytes()).await.is_ok()
        && out.write_all(b"\n").await.is_ok()
        && out.flush().await.is_ok()
}

/// Blocks on a background OS thread until `parent_pid` terminates.
/// Returns `true` when the parent process has exited, or `false` if monitoring
/// could not be established (e.g. `ERROR_ACCESS_DENIED`), in which case stdin
/// EOF remains the shutdown trigger.
pub(super) fn wait_for_parent_exit(parent_pid: u32) -> bool {
    if parent_pid == 0 || parent_pid == std::process::id() {
        return false;
    }
    #[cfg(windows)]
    {
        wait_for_parent_exit_windows(parent_pid)
    }
    #[cfg(unix)]
    {
        wait_for_parent_exit_unix(parent_pid)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = parent_pid;
        false
    }
}

#[cfg(windows)]
pub(super) fn wait_for_parent_exit_windows(parent_pid: u32) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const WAIT_OBJECT_0: u32 = 0;
    const ERROR_ACCESS_DENIED: i32 = 5;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(
            desired_access: u32,
            inherit_handle: i32,
            process_id: u32,
        ) -> *mut std::ffi::c_void;
        fn WaitForSingleObject(handle: *mut std::ffi::c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }

    // SAFETY: Standard Win32 synchronization APIs on a PID owned by the host.
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, parent_pid);
        if handle.is_null() {
            return std::io::Error::last_os_error().raw_os_error() != Some(ERROR_ACCESS_DENIED);
        }
        let wait_result = WaitForSingleObject(handle, INFINITE);
        let _ = CloseHandle(handle);
        wait_result == WAIT_OBJECT_0
    }
}

#[cfg(unix)]
pub(super) fn wait_for_parent_exit_unix(parent_pid: u32) -> bool {
    const EPERM: i32 = 1;
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
        fn getppid() -> i32;
    }
    let Ok(target_pid) = i32::try_from(parent_pid) else {
        return false;
    };
    if target_pid <= 0 {
        return false;
    }
    // SAFETY: `getppid()` and `kill(pid, 0)` are POSIX liveness checks for positive pids.
    let tracking_direct_parent = unsafe { getppid() } == target_pid;
    loop {
        if tracking_direct_parent && unsafe { getppid() } != target_pid {
            return true;
        }
        let rc = unsafe { kill(target_pid, 0) };
        if rc != 0 && std::io::Error::last_os_error().raw_os_error() != Some(EPERM) {
            return true;
        }
        std::thread::park_timeout(Duration::from_millis(250));
    }
}

pub(super) fn spawn_parent_watch(parent_pid: u32) -> Option<oneshot::Receiver<()>> {
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .name("dimo-mcp-parent-watch".to_string())
        .spawn(move || {
            if wait_for_parent_exit(parent_pid) {
                let _ = tx.send(());
            }
        })
        .ok()?;
    Some(rx)
}

