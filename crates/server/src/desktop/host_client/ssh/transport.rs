use std::{
    collections::HashMap,
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    process::{Child, Command},
    sync::Mutex,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const DEFAULT_REMOTE_PORT: u16 = 17891;

#[derive(Clone, Debug)]
pub struct SshDestination {
    pub host: String,
    pub user: String,
    pub port: u16,
    pub jump: String,
    pub password: String,
}

impl SshDestination {
    pub fn validate(&self) -> Result<(), String> {
        if self.host.trim().is_empty() {
            return Err("host is required".to_string());
        }
        if self.user.trim().is_empty() {
            return Err("user is required".to_string());
        }
        if self.port == 0 {
            return Err("port is invalid".to_string());
        }
        Ok(())
    }

    pub fn cache_key(&self) -> String {
        session_cache_key(&self.user, &self.host, self.port, &self.password)
    }

    pub fn prefix(&self) -> String {
        session_prefix(&self.user, &self.host, self.port)
    }
}

pub fn session_prefix(user: &str, host: &str, port: u16) -> String {
    let port = if port == 0 { 22 } else { port };
    format!(
        "{user}@{host}:{port}:",
        user = user.trim(),
        host = host.trim()
    )
}

pub fn session_cache_key(user: &str, host: &str, port: u16, password: &str) -> String {
    let port = if port == 0 { 22 } else { port };
    let auth = if password.is_empty() {
        "agent".to_string()
    } else {
        let digest = Sha256::digest(password.as_bytes());
        let mut hex = String::with_capacity(12);
        for byte in digest.iter().take(6) {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    };
    format!(
        "{user}@{host}:{port}:{auth}",
        user = user.trim(),
        host = host.trim()
    )
}

pub fn secret_key(user: &str, host: &str, port: u16) -> String {
    let port = if port == 0 { 22 } else { port };
    format!(
        "ssh:{user}@{host}:{port}",
        user = user.trim(),
        host = host.trim()
    )
}

pub fn ssh_control_master_supported() -> bool {
    !cfg!(windows)
}

pub fn ssh_tunnel_options(local_port: u16, remote_port: u16) -> Vec<String> {
    vec![
        "-n".to_string(),
        "-N".to_string(),
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-o".to_string(),
        "ControlMaster=no".to_string(),
        "-L".to_string(),
        format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}"),
    ]
}

pub fn ssh_argv(
    dest: &SshDestination,
    extra_options: &[String],
    command: Option<&str>,
) -> Vec<String> {
    let port = if dest.port == 0 { 22 } else { dest.port };
    let mut args = vec![
        "-p".to_string(),
        port.to_string(),
        "-o".to_string(),
        "StrictHostKeyChecking=accept-new".to_string(),
        "-o".to_string(),
        "UpdateHostKeys=yes".to_string(),
        "-o".to_string(),
        "ServerAliveInterval=15".to_string(),
        "-o".to_string(),
        "ServerAliveCountMax=3".to_string(),
        "-o".to_string(),
        "GSSAPIAuthentication=no".to_string(),
        "-o".to_string(),
        "ConnectTimeout=20".to_string(),
    ];
    if !dest.password.is_empty() {
        args.extend([
            "-o".to_string(),
            "PreferredAuthentications=password,keyboard-interactive".to_string(),
            "-o".to_string(),
            "PasswordAuthentication=yes".to_string(),
            "-o".to_string(),
            "KbdInteractiveAuthentication=yes".to_string(),
            "-o".to_string(),
            "PubkeyAuthentication=no".to_string(),
            "-o".to_string(),
            "NumberOfPasswordPrompts=1".to_string(),
        ]);
    } else {
        args.extend([
            "-o".to_string(),
            "BatchMode=yes".to_string(),
            "-o".to_string(),
            "PreferredAuthentications=publickey".to_string(),
        ]);
    }
    let jump = dest.jump.trim();
    if !jump.is_empty() {
        args.push("-J".to_string());
        args.push(jump.to_string());
    }
    args.extend(extra_options.iter().cloned());
    args.push("--".to_string());
    args.push(format!("{}@{}", dest.user.trim(), dest.host.trim()));
    if let Some(cmd) = command
        && !cmd.is_empty()
    {
        args.push(cmd.to_string());
    }
    args
}

pub fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn redact_secret(text: &str, password: &str) -> String {
    if password.is_empty() {
        text.to_string()
    } else {
        text.replace(password, "********")
    }
}

pub fn pick_local_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    drop(listener);
    Ok(port)
}

pub fn askpass_program(dir: &Path) -> PathBuf {
    dir.join(if cfg!(windows) {
        "askpass.cmd"
    } else {
        "askpass.sh"
    })
}

pub fn askpass_script_contents() -> &'static str {
    if cfg!(windows) {
        "@echo off\r\ntype \"%DIMO_SSH_SECRET%\"\r\n"
    } else {
        "#!/bin/sh\nexec cat \"$DIMO_SSH_SECRET\"\n"
    }
}

struct ForwardEntry {
    local_port: u16,
    child: Child,
}

struct SessionInner {
    askpass_dir: Option<PathBuf>,
    control_path: Option<PathBuf>,
    forwards: Vec<ForwardEntry>,
}

pub struct SshSession {
    dest: SshDestination,
    inner: Mutex<SessionInner>,
}

impl SshSession {
    pub fn new(dest: SshDestination) -> Result<Self, String> {
        dest.validate()?;
        Ok(Self {
            dest,
            inner: Mutex::new(SessionInner {
                askpass_dir: None,
                control_path: None,
                forwards: Vec::new(),
            }),
        })
    }

    async fn mux_options(&self) -> Result<Vec<String>, String> {
        if !ssh_control_master_supported() {
            return Ok(Vec::new());
        }
        let mut inner = self.inner.lock().await;
        if inner.control_path.is_none() {
            let dir = std::env::temp_dir().join(format!("dimo-ssh-cm-{}", Uuid::new_v4().simple()));
            tokio::fs::create_dir_all(&dir)
                .await
                .map_err(|error| error.to_string())?;
            restrict_dir_mode(&dir);
            inner.control_path = Some(dir.join("c"));
        }
        let path = inner.control_path.as_ref().expect("control path");
        Ok(vec![
            "-o".to_string(),
            format!("ControlPath={}", path.display()),
            "-o".to_string(),
            "ControlMaster=auto".to_string(),
            "-o".to_string(),
            "ControlPersist=30".to_string(),
        ])
    }

    async fn ensure_askpass(&self) -> Result<Option<PathBuf>, String> {
        if self.dest.password.is_empty() {
            return Ok(None);
        }
        let mut inner = self.inner.lock().await;
        if let Some(dir) = inner.askpass_dir.clone() {
            return Ok(Some(dir));
        }
        let dir = std::env::temp_dir().join(format!("dimo-ssh-{}", Uuid::new_v4().simple()));
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(|error| error.to_string())?;
        restrict_dir_mode(&dir);

        let secret_path = dir.join("secret");
        let secret_body = if self.dest.password.ends_with('\n') {
            self.dest.password.clone()
        } else {
            format!("{}\n", self.dest.password)
        };
        tokio::fs::write(&secret_path, secret_body.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        restrict_file_mode(&secret_path, 0o600);

        let helper_path = askpass_program(&dir);
        tokio::fs::write(&helper_path, askpass_script_contents().as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        restrict_file_mode(&helper_path, 0o700);

        inner.askpass_dir = Some(dir.clone());
        Ok(Some(dir))
    }

    async fn build_env(&self) -> Result<HashMap<String, String>, String> {
        let mut env: HashMap<String, String> = std::env::vars().collect();
        if self.dest.password.is_empty() {
            return Ok(env);
        }
        env.remove("SSH_AUTH_SOCK");
        if let Some(dir) = self.ensure_askpass().await? {
            env.insert(
                "DIMO_SSH_SECRET".to_string(),
                dir.join("secret").to_string_lossy().to_string(),
            );
            env.insert(
                "SSH_ASKPASS".to_string(),
                askpass_program(&dir).to_string_lossy().to_string(),
            );
            env.insert("SSH_ASKPASS_REQUIRE".to_string(), "force".to_string());
            env.entry("DISPLAY".to_string())
                .or_insert_with(|| ":".to_string());
        }
        Ok(env)
    }

    pub async fn exec<F>(
        &self,
        command: &str,
        timeout: Duration,
        cancel: &CancellationToken,
        on_chunk: &mut F,
    ) -> Result<String, String>
    where
        F: FnMut(&str, &str),
    {
        let mux = self.mux_options().await?;
        let args = ssh_argv(&self.dest, &mux, Some(command));
        let env = self.build_env().await?;
        let (code, stdout, stderr) = run_ssh_process(
            &args,
            &env,
            None,
            timeout,
            &self.dest.password,
            cancel,
            on_chunk,
        )
        .await?;
        if code != 0 {
            let detail = if !stderr.trim().is_empty() {
                stderr.trim().to_string()
            } else if !stdout.trim().is_empty() {
                stdout.trim().to_string()
            } else {
                format!("ssh exited {code}")
            };
            return Err(detail);
        }
        Ok(stdout)
    }

    pub async fn push<F>(
        &self,
        local_path: &Path,
        remote_path: &str,
        cancel: &CancellationToken,
        on_chunk: &mut F,
    ) -> Result<(), String>
    where
        F: FnMut(&str, &str),
    {
        let quoted = shell_single_quote(remote_path);
        let cmd = format!("mkdir -p \"$(dirname -- {quoted})\" && cat > {quoted}");
        let mux = self.mux_options().await?;
        let args = ssh_argv(&self.dest, &mux, Some(&cmd));
        let env = self.build_env().await?;
        let (code, stdout, stderr) = run_ssh_process(
            &args,
            &env,
            Some(local_path),
            Duration::from_secs(600),
            &self.dest.password,
            cancel,
            on_chunk,
        )
        .await?;
        if code != 0 {
            let detail = if !stderr.trim().is_empty() {
                stderr.trim().to_string()
            } else if !stdout.trim().is_empty() {
                stdout.trim().to_string()
            } else {
                format!("ssh exited {code}")
            };
            return Err(detail);
        }
        Ok(())
    }

    pub async fn forward(
        &self,
        remote_port: u16,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        let local_port = pick_local_port()?;
        let options = ssh_tunnel_options(local_port, remote_port);
        let args = ssh_argv(&self.dest, &options, None);
        let env = self.build_env().await?;

        let mut cmd = Command::new("ssh");
        cmd.args(&args)
            .env_clear()
            .envs(&env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        utils::process::configure_tokio_command_no_window(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|error| format!("failed to launch ssh: {error}"))?;
        if let Some(pid) = child.id() {
            crate::desktop::register_owned_companion_pid(pid);
        }

        let mut stderr_pipe = child.stderr.take();
        let stderr_buf = std::sync::Arc::new(Mutex::new(String::new()));
        let stderr_clone = stderr_buf.clone();
        let password = self.dest.password.clone();
        if let Some(mut reader) = stderr_pipe.take() {
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                while let Ok(n) = reader.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    let text = redact_secret(&String::from_utf8_lossy(&buf[..n]), &password);
                    stderr_clone.lock().await.push_str(&text);
                }
            });
        }

        let wait_res = wait_for_listen(
            local_port,
            &mut child,
            &stderr_buf,
            Duration::from_secs(20),
            cancel,
        )
        .await;
        if let Err(error) = wait_res {
            let _ = child.kill().await;
            return Err(error);
        }

        self.inner
            .lock()
            .await
            .forwards
            .push(ForwardEntry { local_port, child });
        Ok(format!("http://127.0.0.1:{local_port}"))
    }

    pub async fn live_origins(&self) -> Vec<String> {
        let mut inner = self.inner.lock().await;
        let mut origins = Vec::new();
        inner.forwards.retain_mut(|entry| {
            let alive = matches!(entry.child.try_wait(), Ok(None));
            if alive {
                origins.push(format!("http://127.0.0.1:{}", entry.local_port));
            }
            alive
        });
        origins
    }

    pub async fn close(&self) {
        let mut inner = self.inner.lock().await;
        for mut entry in inner.forwards.drain(..) {
            let _ = entry.child.kill().await;
            let _ = entry.child.wait().await;
        }
        if let Some(control_path) = inner.control_path.take() {
            let mut exit_cmd = std::process::Command::new("ssh");
            exit_cmd
                .args([
                    "-O",
                    "exit",
                    "-o",
                    &format!("ControlPath={}", control_path.display()),
                    "exit",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            utils::process::configure_std_command_no_window(&mut exit_cmd);
            let _ = exit_cmd.status();
            if let Some(parent) = control_path.parent() {
                let _ = tokio::fs::remove_dir_all(parent).await;
            }
        }
        if let Some(askpass_dir) = inner.askpass_dir.take() {
            let _ = tokio::fs::remove_dir_all(askpass_dir).await;
        }
    }
}

async fn run_ssh_process<F>(
    args: &[String],
    env: &HashMap<String, String>,
    stdin_file: Option<&Path>,
    timeout: Duration,
    password: &str,
    cancel: &CancellationToken,
    on_chunk: &mut F,
) -> Result<(i32, String, String), String>
where
    F: FnMut(&str, &str),
{
    let mut cmd = Command::new("ssh");
    cmd.args(args)
        .env_clear()
        .envs(env)
        .stdin(if stdin_file.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    utils::process::configure_tokio_command_no_window(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|error| format!("failed to launch ssh: {error}"))?;

    let mut stdout_reader = child.stdout.take();
    let mut stderr_reader = child.stderr.take();

    let stdin_task = if let Some(path) = stdin_file {
        let mut child_stdin = child
            .stdin
            .take()
            .ok_or_else(|| "ssh stdin pipe unavailable".to_string())?;
        let path = path.to_path_buf();
        Some(tokio::spawn(async move {
            let mut file = tokio::fs::File::open(&path)
                .await
                .map_err(|error| error.to_string())?;
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = file
                    .read(&mut buf)
                    .await
                    .map_err(|error| error.to_string())?;
                if n == 0 {
                    break;
                }
                child_stdin
                    .write_all(&buf[..n])
                    .await
                    .map_err(|error| error.to_string())?;
            }
            child_stdin
                .shutdown()
                .await
                .map_err(|error| error.to_string())?;
            Ok::<(), String>(())
        }))
    } else {
        None
    };

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(&'static str, String)>();
    if let Some(mut reader) = stdout_reader.take() {
        let tx_out = tx.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let _ = tx_out.send(("stdout", text));
            }
        });
    }
    if let Some(mut reader) = stderr_reader.take() {
        let tx_err = tx.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let _ = tx_err.send(("stderr", text));
            }
        });
    }
    drop(tx);

    let deadline = tokio::time::Instant::now() + timeout;
    let mut stdout = String::new();
    let mut stderr = String::new();

    let status = loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                return Err("cancelled".to_string());
            }
            _ = tokio::time::sleep_until(deadline) => {
                let _ = child.kill().await;
                let detail = redact_secret(stderr.trim(), password);
                return Err(if detail.is_empty() {
                    format!("ssh timed out after {}ms", timeout.as_millis())
                } else {
                    format!("ssh timed out after {}ms: {detail}", timeout.as_millis())
                });
            }
            maybe_chunk = rx.recv() => {
                if let Some((stream, raw)) = maybe_chunk {
                    let clean = redact_secret(&raw, password);
                    if stream == "stdout" {
                        stdout.push_str(&clean);
                    } else {
                        stderr.push_str(&clean);
                    }
                    on_chunk(stream, &clean);
                } else {
                    break child.wait().await.map_err(|error| error.to_string())?;
                }
            }
        }
    };

    while let Some((stream, raw)) = rx.recv().await {
        let clean = redact_secret(&raw, password);
        if stream == "stdout" {
            stdout.push_str(&clean);
        } else {
            stderr.push_str(&clean);
        }
        on_chunk(stream, &clean);
    }

    if let Some(handle) = stdin_task {
        let _ = handle.await;
    }

    Ok((status.code().unwrap_or(1), stdout, stderr))
}

async fn wait_for_listen(
    port: u16,
    child: &mut Child,
    stderr_buf: &Mutex<String>,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + timeout;
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    loop {
        if cancel.is_cancelled() {
            return Err("cancelled".to_string());
        }
        if let Ok(Some(status)) = child.try_wait() {
            let err = stderr_buf.lock().await.trim().to_string();
            return Err(if err.is_empty() {
                format!(
                    "SSH tunnel closed before the local port was listening (exit {})",
                    status.code().unwrap_or(1)
                )
            } else {
                err
            });
        }
        if tokio::time::timeout(Duration::from_millis(400), TcpStream::connect(addr))
            .await
            .is_ok_and(|res| res.is_ok())
        {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            let err = stderr_buf.lock().await.trim().to_string();
            return Err(if err.is_empty() {
                "ssh tunnel did not become ready".to_string()
            } else {
                err
            });
        }
        tokio::select! {
            _ = cancel.cancelled() => return Err("cancelled".to_string()),
            _ = tokio::time::sleep(Duration::from_millis(150)) => {}
        }
    }
}

#[cfg(unix)]
fn restrict_file_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn restrict_file_mode(_path: &Path, _mode: u32) {}

#[cfg(unix)]
fn restrict_dir_mode(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn restrict_dir_mode(_path: &Path) {}
