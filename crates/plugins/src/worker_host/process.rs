use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    process::Stdio,
};

use dimo_plugin_sdk::protocol::MAX_LOGICAL_MESSAGE_BYTES;
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader},
    process::{Child, Command},
};

use super::{capability::WorkerHostError, diagnostics::record_plugin_log};
use crate::PluginPackage;

pub(super) const STDERR_LINE_MAX_BYTES: usize = 64 * 1024;

pub(super) fn stdout_line_max_bytes(max_frame_bytes: usize) -> usize {
    max_frame_bytes
        .saturating_add(4096)
        .min(MAX_LOGICAL_MESSAGE_BYTES)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum BoundedRead {
    Eof,
    Line(String),
    Truncated { prefix: String },
}

/// Read one LF-terminated line without letting a missing newline grow the
/// host heap without bound. Bytes past `max_bytes` are discarded until `\n`
/// or EOF; the first `max_bytes` are kept as a prefix for callers that log.
pub(super) async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<BoundedRead> {
    let mut buf = Vec::new();
    let mut truncated = false;
    loop {
        let (consume, saw_newline, eof) = {
            let available = reader.fill_buf().await?;
            if available.is_empty() {
                (0, false, true)
            } else if let Some(newline_at) = available.iter().position(|&b| b == b'\n') {
                if !truncated {
                    let room = max_bytes.saturating_sub(buf.len());
                    let take = newline_at.min(room);
                    buf.extend_from_slice(&available[..take]);
                    truncated |= take < newline_at;
                }
                (newline_at + 1, true, false)
            } else {
                let n = available.len();
                if !truncated {
                    let room = max_bytes.saturating_sub(buf.len());
                    if n > room {
                        buf.extend_from_slice(&available[..room]);
                        truncated = true;
                    } else {
                        buf.extend_from_slice(available);
                    }
                }
                (n, false, false)
            }
        };
        if eof {
            break;
        }
        reader.consume(consume);
        if saw_newline {
            return Ok(finish_bounded_line(buf, truncated));
        }
    }
    if buf.is_empty() && !truncated {
        Ok(BoundedRead::Eof)
    } else {
        Ok(finish_bounded_line(buf, truncated))
    }
}

fn finish_bounded_line(mut buf: Vec<u8>, truncated: bool) -> BoundedRead {
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    if truncated {
        BoundedRead::Truncated { prefix: text }
    } else {
        BoundedRead::Line(text)
    }
}

pub(super) async fn read_worker_stdout_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<String, WorkerHostError> {
    match read_bounded_line(reader, max_bytes).await {
        Ok(BoundedRead::Line(line)) => Ok(line),
        Ok(BoundedRead::Truncated { .. }) => Err(WorkerHostError::new(
            "worker_frame_too_large",
            "Worker stdout line exceeded the bounded read limit",
        )),
        Ok(BoundedRead::Eof) => Err(WorkerHostError::new(
            "worker_closed",
            "Worker closed stdout",
        )),
        Err(error) => Err(WorkerHostError::new(
            "worker_transport_failed",
            error.to_string(),
        )),
    }
}

pub(super) fn spawn_stderr_log_reader(
    plugin_id: impl Into<String>,
    stderr: impl AsyncRead + Unpin + Send + 'static,
) {
    let plugin_id = plugin_id.into();
    tokio::spawn(async move {
        let mut reader = BufReader::new(stderr);
        loop {
            match read_bounded_line(&mut reader, STDERR_LINE_MAX_BYTES).await {
                Ok(BoundedRead::Line(line)) => {
                    record_plugin_log(&plugin_id, "stderr", line);
                }
                Ok(BoundedRead::Truncated { prefix }) => {
                    record_plugin_log(&plugin_id, "stderr", format!("{prefix}...[truncated]"));
                }
                Ok(BoundedRead::Eof) | Err(_) => break,
            }
        }
    });
}

pub(super) fn isolate_worker_process_group(command: &mut Command) {
    let _command = command;
    #[cfg(unix)]
    _command.process_group(0);
}

/// Best-effort process-tree kill. Windows uses `taskkill /T`; Unix signals the
/// isolated process group in-process via `ProcessTreeJob` (`killpg`).
/// Callers still `start_kill`/`kill` the leader as a fallback.
pub(crate) fn kill_os_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        let mut command = std::process::Command::new("taskkill");
        utils::process::configure_std_command_no_window(&mut command);
        let _ = command
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    #[cfg(unix)]
    {
        let _ = utils::process::ProcessTreeJob::create_and_assign(pid).terminate();
    }
}

pub(super) struct HostedChild {
    child: Option<Child>,
    process_job: Option<utils::process::ProcessTreeJob>,
}

impl HostedChild {
    /// Atomically spawns `command` inside a breakaway-free managed Job Object
    /// (`CREATE_SUSPENDED` -> `AssignProcessToJobObject` -> `ResumeThread` on Windows;
    /// isolated process group on Unix).
    pub(super) fn spawn_managed(command: &mut Command) -> std::io::Result<Self> {
        let (child, process_job) = utils::process::spawn_tokio_in_managed_job(command)?;
        Ok(Self {
            child: Some(child),
            process_job: Some(process_job),
        })
    }

    #[allow(dead_code)]
    pub(super) fn from_child(child: Child) -> Self {
        let pid = child.id();
        #[cfg(windows)]
        if let Some(pid) = pid {
            let _ = utils::process::assign_pid_to_guardian_job(pid);
        }
        let process_job = pid.map(utils::process::ProcessTreeJob::create_and_assign);
        Self {
            child: Some(child),
            process_job,
        }
    }

    pub(super) fn take_stdio(
        &mut self,
    ) -> (
        Option<tokio::process::ChildStdin>,
        Option<tokio::process::ChildStdout>,
        Option<tokio::process::ChildStderr>,
    ) {
        match self.child.as_mut() {
            Some(child) => (child.stdin.take(), child.stdout.take(), child.stderr.take()),
            None => (None, None, None),
        }
    }

    pub(super) fn id(&self) -> Option<u32> {
        self.child.as_ref().and_then(Child::id)
    }

    pub(super) fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        match self.child.as_mut() {
            Some(child) => {
                let status = child.try_wait()?;
                if status.is_some()
                    && let Some(job) = self.process_job.take()
                {
                    job.close();
                }
                Ok(status)
            }
            None => Ok(None),
        }
    }

    pub(super) async fn kill(&mut self) -> std::io::Result<()> {
        let Some(child) = self.child.as_mut() else {
            if let Some(job) = self.process_job.take() {
                job.close();
            }
            return Ok(());
        };
        let Some(pid) = child.id() else {
            // Child was already reaped; disarm job without post-reap killpg.
            if let Some(job) = self.process_job.take() {
                job.close();
            }
            return Ok(());
        };
        let job_terminated = self.process_job.take().is_some_and(|job| job.terminate());
        if !job_terminated {
            kill_os_process_tree(pid);
        }
        child.kill().await
    }

    pub(super) async fn wait(&mut self) -> std::io::Result<()> {
        let result = match self.child.as_mut() {
            Some(child) => child.wait().await.map(|_| ()),
            None => Ok(()),
        };
        if let Some(job) = self.process_job.take() {
            job.close();
        }
        result
    }
}

impl Drop for HostedChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if let Some(pid) = child.id() {
                let job_terminated = self.process_job.take().is_some_and(|job| job.terminate());
                if !job_terminated {
                    kill_os_process_tree(pid);
                }
                let _ = child.start_kill();
                if matches!(child.try_wait(), Ok(None))
                    && let Ok(handle) = tokio::runtime::Handle::try_current()
                {
                    handle.spawn(async move {
                        let _ = child.wait().await;
                    });
                }
            } else if let Some(job) = self.process_job.take() {
                job.close();
            }
        } else if let Some(job) = self.process_job.take() {
            job.close();
        }
    }
}

pub(super) struct WorkerProcess {
    pub(super) child: HostedChild,
    pub(super) stdin: Box<dyn AsyncWrite + Unpin + Send>,
    pub(super) stdout: BufReader<Box<dyn AsyncRead + Unpin + Send>>,
    pub(super) sequence: u64,
    pub(super) terminal_error: Option<String>,
}

pub(super) type SpawnedWorkerIo = (
    HostedChild,
    Box<dyn AsyncWrite + Unpin + Send>,
    Box<dyn AsyncRead + Unpin + Send>,
    Option<tokio::process::ChildStderr>,
);

pub(super) type SpawnedSharedNodeIo = (
    HostedChild,
    Option<u32>,
    Box<dyn AsyncWrite + Unpin + Send>,
    Box<dyn AsyncRead + Unpin + Send>,
    Option<tokio::process::ChildStderr>,
);

pub(super) async fn resolve_python_executable(
    node_executable: &Path,
) -> Result<PathBuf, WorkerHostError> {
    let data_root = node_executable
        .ancestors()
        .find(|path| {
            path.file_name()
                .is_some_and(|name| name == "worker-runtimes")
        })
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| {
            node_executable
                .parent()
                .unwrap_or(Path::new("."))
                .to_path_buf()
        });
    crate::PluginWorkerRuntimeProvider::new(data_root)
        .resolve_python()
        .await
        .map_err(|error| WorkerHostError::new("worker_runtime_missing", error.to_string()))
}

pub(super) fn spawn_hosted_worker(
    program: &Path,
    package_root: &Path,
    entrypoint: &Path,
    runtime: &str,
) -> Result<SpawnedWorkerIo, WorkerHostError> {
    let mut command = hosted_worker_command(program, package_root, entrypoint, runtime);
    let mut hosted = HostedChild::spawn_managed(&mut command)
        .map_err(|error| WorkerHostError::new("worker_spawn_failed", error.to_string()))?;
    let (stdin, stdout, stderr) = hosted.take_stdio();
    let stdin = stdin.ok_or_else(|| {
        WorkerHostError::new("worker_transport_failed", "Worker stdin is unavailable")
    })?;
    let stdout = stdout.ok_or_else(|| {
        WorkerHostError::new("worker_transport_failed", "Worker stdout is unavailable")
    })?;
    Ok((hosted, Box::new(stdin), Box::new(stdout), stderr))
}

pub(super) fn hosted_worker_command(
    program: &Path,
    package_root: &Path,
    entrypoint: &Path,
    runtime: &str,
) -> Command {
    let program = worker_process_path(program);
    let package_root = worker_process_path(package_root);
    let entrypoint = worker_process_path(entrypoint);
    let mut command = Command::new(&program);
    if runtime == "python" {
        command.arg(&entrypoint);
    } else if runtime != "native" {
        command.arg("--max-old-space-size=128").arg(&entrypoint);
    }
    command
        .current_dir(&package_root)
        .env("NO_COLOR", "1")
        .env("DIMO_PACKAGE_CLASS", "full-trust")
        .env("DIMO_HOST_DATA_DIR", utils::assets::host_data_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    utils::process::configure_tokio_command_no_window(&mut command);
    utils::process::scrub_host_secret_env_tokio(&mut command);
    isolate_worker_process_group(&mut command);
    command
}

/// Confine with `canonicalize()` (verbatim `\\?\` on Windows), then convert
/// before Node/Python argv or `current_dir`. Node 22.22.3 treats
/// `\\?\C:\...worker.mjs` as `C:` and exits with EISDIR, which the Host
/// surfaces as "Worker closed stdout".
pub(super) fn worker_process_path(path: &Path) -> PathBuf {
    utils::path::normalize_windows_extended_path_prefix(path)
}

pub(super) fn resolve_executable(executable: &Path) -> Result<PathBuf, WorkerHostError> {
    if executable.is_absolute() {
        return executable
            .canonicalize()
            .map_err(|error| WorkerHostError::new("worker_runtime_missing", error.to_string()));
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|directory| directory.join(executable))
        .find(|candidate| candidate.is_file())
        .and_then(|candidate| candidate.canonicalize().ok())
        .ok_or_else(|| {
            WorkerHostError::new(
                "worker_runtime_missing",
                format!("{} was not found on PATH", executable.display()),
            )
        })
}

pub(super) fn validate_registrations(
    package: &PluginPackage,
    handlers: &[String],
) -> Result<(), WorkerHostError> {
    let is_v2_runtime = package.api_version == "2.0";
    let declared = package
        .invocations
        .iter()
        .filter_map(|invocation| invocation.handler.as_deref())
        .chain(
            package
                .app
                .preview_providers
                .iter()
                .map(|provider| provider.handler.as_str()),
        )
        .chain(package.app.surfaces.iter().flat_map(|surface| {
            std::iter::once(surface.handler.as_str())
                .chain(surface.allowed_methods.iter().map(String::as_str))
        }))
        .chain(
            package
                .app
                .remote_provisioners
                .iter()
                .map(|item| item.handler.as_str()),
        )
        .chain(
            package
                .app
                .commands
                .iter()
                .map(|item| item.handler.as_str()),
        )
        .chain(
            package
                .app
                .toolbar_items
                .iter()
                .map(|item| item.handler.as_str()),
        )
        .chain(
            package
                .app
                .status_items
                .iter()
                .map(|item| item.handler.as_str()),
        )
        .chain(
            package
                .app
                .host_services
                .iter()
                .map(|item| item.handler.as_str()),
        )
        .chain(
            package
                .app
                .provider_import_sources
                .iter()
                .map(|item| item.handler.as_str()),
        )
        .filter(|handler| !(is_v2_runtime && *handler == "app.activate"))
        .collect::<BTreeSet<_>>();
    let actual = handlers.iter().map(String::as_str).collect::<BTreeSet<_>>();
    if !is_v2_runtime && let Some(undeclared) = actual.difference(&declared).next() {
        return Err(WorkerHostError::new(
            "handler_undeclared",
            format!("Worker registered undeclared handler {undeclared}"),
        ));
    }
    if let Some(missing) = declared.difference(&actual).next() {
        return Err(WorkerHostError::new(
            "handler_required_missing",
            format!("Worker did not register required handler {missing}"),
        ));
    }
    Ok(())
}

pub(super) fn confined_path(root: &Path, relative: &str) -> Result<PathBuf, WorkerHostError> {
    let root = root
        .canonicalize()
        .map_err(|error| WorkerHostError::new("package_root_invalid", error.to_string()))?;
    let path = root
        .join(relative)
        .canonicalize()
        .map_err(|error| WorkerHostError::new("worker_entrypoint_missing", error.to_string()))?;
    if !path.starts_with(&root) {
        return Err(WorkerHostError::new(
            "worker_entrypoint_escape",
            "Worker entrypoint escapes package root",
        ));
    }
    Ok(path)
}
