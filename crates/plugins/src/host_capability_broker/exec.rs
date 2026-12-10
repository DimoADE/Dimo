use std::{collections::HashMap, process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

use super::{HostCapabilityBroker, broker_error, capability_matches};

pub(super) const MAX_SPAWNED_PROCESSES_PER_PLUGIN: usize = 16;

pub(super) struct SpawnedPluginProcess {
    plugin_id: String,
    pid: Option<u32>,
    child: tokio::process::Child,
    process_job: Option<utils::process::ProcessTreeJob>,
}

impl HostCapabilityBroker {
    pub async fn kill_plugin_processes(&self, plugin_id: &str) -> usize {
        let mut processes = self.spawned_processes.lock().await;
        let ids: Vec<String> = processes
            .iter()
            .filter(|(_, proc)| proc.plugin_id == plugin_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut killed = 0usize;
        for id in ids {
            if let Some(mut proc) = processes.remove(&id) {
                kill_spawned_plugin_process(&mut proc).await;
                killed += 1;
            }
        }
        killed
    }

    pub(super) async fn call_exec(
        &self,
        plugin_id: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        let grants = self.effective_grants_for_plugin(plugin_id).await;
        let requested_key = format!("exec.{operation}");
        if !grants
            .iter()
            .any(|grant| capability_matches(&grant.capability, &requested_key, "exec"))
        {
            return Err(broker_error(
                "exec_permission_denied",
                format!("Capability `{requested_key}` is not granted for plugin `{plugin_id}`"),
            ));
        }
        match operation {
            "run" => {
                let program = input
                    .get("program")
                    .or_else(|| input.get("command"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| broker_error("exec_invalid_program", "program is required"))?;
                let args: Vec<String> = input
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let timeout_ms = input
                    .get("timeoutMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(60_000)
                    .clamp(100, 300_000);
                let stdin_bytes = if let Some(stdin_text) =
                    input.get("stdin").and_then(Value::as_str)
                {
                    if stdin_text.len() > 16 * 1024 * 1024 {
                        return Err(broker_error("exec_stdin_too_large", "stdin exceeds 16 MiB"));
                    }
                    Some(stdin_text.as_bytes().to_vec())
                } else {
                    None
                };
                let mut cmd = utils::process::new_hidden_tokio_command(program, &args);
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                #[cfg(unix)]
                cmd.process_group(0);
                if let Some(cwd) = input
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    cmd.current_dir(cwd);
                }
                if let Some(env_map) = input.get("env").and_then(Value::as_object) {
                    for (k, v) in env_map {
                        if let Some(val) = v.as_str() {
                            cmd.env(k, val);
                        }
                    }
                }
                let (mut child, process_job) = utils::process::spawn_tokio_in_managed_job(&mut cmd)
                    .map_err(|error| broker_error("exec_spawn_failed", error))?;
                let (status, stdout_bytes, stderr_bytes) = run_child_with_pipes_and_job(
                    &mut child,
                    Some(process_job),
                    stdin_bytes,
                    Duration::from_millis(timeout_ms),
                    32 * 1024 * 1024,
                    4 * 1024 * 1024,
                )
                .await
                .map_err(|err| match err {
                    PipeExecError::Timeout => {
                        broker_error("exec_timeout", "Command execution timed out")
                    }
                    PipeExecError::OutputTooLarge => {
                        broker_error("exec_output_too_large", "Command output exceeds Host limit")
                    }
                    PipeExecError::Stdin(error) => broker_error("exec_stdin_failed", error),
                    PipeExecError::Io(error) => broker_error("exec_failed", error),
                })?;
                let exit_code = status.code().unwrap_or(-1);
                let stdout = String::from_utf8_lossy(&stdout_bytes).into_owned();
                let stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();
                self.audit(
                    plugin_id,
                    "exec_run",
                    json!({ "program": program, "exitCode": exit_code }),
                )
                .await;
                Ok(json!({
                    "exitCode": exit_code,
                    "stdout": stdout,
                    "stderr": stderr,
                    "success": status.success(),
                }))
            }
            "spawn" => {
                let program = input
                    .get("program")
                    .or_else(|| input.get("command"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| broker_error("exec_invalid_program", "program is required"))?;
                let args: Vec<String> = input
                    .get("args")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let mut cmd = utils::process::new_hidden_tokio_command(program, &args);
                cmd.stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .kill_on_drop(true);
                #[cfg(unix)]
                cmd.process_group(0);
                if let Some(cwd) = input
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    cmd.current_dir(cwd);
                }
                if let Some(env_map) = input.get("env").and_then(Value::as_object) {
                    for (k, v) in env_map {
                        if let Some(val) = v.as_str() {
                            cmd.env(k, val);
                        }
                    }
                }
                let process_id = uuid::Uuid::new_v4().to_string();
                let pid = {
                    let mut processes = self.spawned_processes.lock().await;
                    reap_exited_spawned_processes(&mut processes);
                    let running = processes
                        .values()
                        .filter(|proc| proc.plugin_id == plugin_id)
                        .count();
                    if running >= MAX_SPAWNED_PROCESSES_PER_PLUGIN {
                        return Err(broker_error(
                            "exec_limit_exceeded",
                            "Plugin reached maximum concurrent spawned processes limit",
                        ));
                    }
                    let (child, process_job) =
                        utils::process::spawn_tokio_in_managed_job(&mut cmd)
                            .map_err(|error| broker_error("exec_spawn_failed", error))?;
                    let pid = child.id();
                    processes.insert(
                        process_id.clone(),
                        SpawnedPluginProcess {
                            plugin_id: plugin_id.to_owned(),
                            pid,
                            child,
                            process_job: Some(process_job),
                        },
                    );
                    pid
                };
                self.audit(
                    plugin_id,
                    "exec_spawn",
                    json!({ "program": program, "processId": process_id, "pid": pid }),
                )
                .await;
                Ok(json!({
                    "processId": process_id,
                    "pid": pid,
                }))
            }
            "kill" => {
                if let Some(process_id) = input
                    .get("processId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    let mut processes = self.spawned_processes.lock().await;
                    let belongs = processes
                        .get(process_id)
                        .is_some_and(|proc| proc.plugin_id == plugin_id);
                    if !belongs {
                        return Err(broker_error(
                            "exec_process_not_found",
                            format!("Process {process_id} is not owned by {plugin_id}"),
                        ));
                    }
                    if let Some(mut proc) = processes.remove(process_id) {
                        kill_spawned_plugin_process(&mut proc).await;
                    }
                    self.audit(plugin_id, "exec_kill", json!({ "processId": process_id }))
                        .await;
                    Ok(json!({
                        "killed": true,
                        "processId": process_id,
                    }))
                } else {
                    let count = self.kill_plugin_processes(plugin_id).await;
                    Ok(json!({
                        "killed": count > 0,
                        "killedCount": count,
                    }))
                }
            }
            "status" => {
                let process_id = input
                    .get("processId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| broker_error("exec_process_missing", "processId is required"))?;
                let mut processes = self.spawned_processes.lock().await;
                let Some(proc) = processes.get_mut(process_id) else {
                    return Ok(json!({
                        "processId": process_id,
                        "running": false,
                        "exitCode": Value::Null,
                    }));
                };
                if proc.plugin_id != plugin_id {
                    return Err(broker_error(
                        "exec_process_not_found",
                        format!("Process {process_id} is not owned by {plugin_id}"),
                    ));
                }
                match proc.child.try_wait() {
                    Ok(Some(status)) => {
                        let exit_code = status.code();
                        let pid = proc.pid;
                        processes.remove(process_id);
                        Ok(json!({
                            "processId": process_id,
                            "pid": pid,
                            "running": false,
                            "exitCode": exit_code,
                        }))
                    }
                    Ok(None) => Ok(json!({
                        "processId": process_id,
                        "pid": proc.pid,
                        "running": true,
                        "exitCode": Value::Null,
                    })),
                    Err(error) => Err(broker_error("exec_status_failed", error)),
                }
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("exec.{operation} is not implemented"),
            )),
        }
    }
}

fn reap_exited_spawned_processes(processes: &mut HashMap<String, SpawnedPluginProcess>) {
    processes.retain(|_, proc| matches!(proc.child.try_wait(), Ok(None)));
}

async fn kill_spawned_plugin_process(proc: &mut SpawnedPluginProcess) {
    let job = proc.process_job.take();
    if let Some(pid) = proc.pid.or_else(|| proc.child.id()) {
        kill_process_tree_before_reap(pid, job).await;
    } else if let Some(job) = job {
        let _ = job.terminate();
    }
    let _ = proc.child.kill().await;
    let _ = proc.child.wait().await;
}

#[derive(Debug)]
pub(super) enum PipeExecError {
    Timeout,
    OutputTooLarge,
    Stdin(std::io::Error),
    Io(std::io::Error),
}

/// Concurrently streams `stdin_bytes` to the child, drains bounded `stdout` and `stderr`,
/// and awaits child exit inside `run_timeout` so large bidirectional payloads never
/// deadlock OS pipe buffers (4 KiB on Windows, 64 KiB on POSIX).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) async fn run_child_with_pipes(
    child: &mut tokio::process::Child,
    stdin_bytes: Option<Vec<u8>>,
    run_timeout: Duration,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), PipeExecError> {
    let process_job = child.id().map(utils::process::ProcessTreeJob::create_and_assign);
    run_child_with_pipes_and_job(
        child,
        process_job,
        stdin_bytes,
        run_timeout,
        max_stdout_bytes,
        max_stderr_bytes,
    )
    .await
}

async fn run_child_with_pipes_and_job(
    child: &mut tokio::process::Child,
    process_job: Option<utils::process::ProcessTreeJob>,
    stdin_bytes: Option<Vec<u8>>,
    run_timeout: Duration,
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), PipeExecError> {
    // Capture PID before `child.wait()` can clear `child.id()`.
    let child_pid = child.id();
    let child_stdin = child.stdin.take();
    let child_stdout = child.stdout.take();
    let child_stderr = child.stderr.take();

    let io_result = timeout(run_timeout, async {
        let write_fut = async move {
            if let Some(mut stdin) = child_stdin {
                if let Some(bytes) = stdin_bytes {
                    if let Err(err) = stdin.write_all(&bytes).await
                        && err.kind() != std::io::ErrorKind::BrokenPipe
                    {
                        return Err(PipeExecError::Stdin(err));
                    }
                    let _ = stdin.shutdown().await;
                }
                drop(stdin);
            }
            Ok::<(), PipeExecError>(())
        };
        let stdout_fut = read_pipe_bounded(child_stdout, max_stdout_bytes);
        let stderr_fut = read_pipe_bounded(child_stderr, max_stderr_bytes);
        let wait_fut = async { child.wait().await.map_err(PipeExecError::Io) };
        let ((), stdout, stderr, status) =
            tokio::try_join!(write_fut, stdout_fut, stderr_fut, wait_fut)?;
        Ok::<_, PipeExecError>((status, stdout, stderr))
    })
    .await;

    match io_result {
        Ok(Ok(result)) => {
            if let Some(job) = process_job {
                job.close();
            }
            Ok(result)
        }
        Ok(Err(err)) => {
            kill_and_reap_child(child, child_pid, process_job).await;
            Err(err)
        }
        Err(_) => {
            kill_and_reap_child(child, child_pid, process_job).await;
            Err(PipeExecError::Timeout)
        }
    }
}

async fn read_pipe_bounded<R: AsyncRead + Unpin>(
    pipe: Option<R>,
    max_bytes: usize,
) -> Result<Vec<u8>, PipeExecError> {
    let Some(pipe) = pipe else {
        return Ok(Vec::new());
    };
    let mut buf = Vec::new();
    let limit = (max_bytes as u64).saturating_add(1);
    pipe.take(limit)
        .read_to_end(&mut buf)
        .await
        .map_err(PipeExecError::Io)?;
    if buf.len() > max_bytes {
        return Err(PipeExecError::OutputTooLarge);
    }
    Ok(buf)
}

async fn kill_process_tree_before_reap(
    pid: u32,
    process_job: Option<utils::process::ProcessTreeJob>,
) {
    #[cfg(windows)]
    {
        let job_terminated = process_job.is_some_and(|job| job.terminate());
        if !job_terminated {
            let mut cmd = tokio::process::Command::new("taskkill");
            utils::process::configure_tokio_command_no_window(&mut cmd);
            cmd.args(["/F", "/T", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            if let Ok(mut taskkill) = cmd.spawn() {
                let _ = timeout(Duration::from_secs(2), taskkill.wait()).await;
            } else {
                crate::worker_host::kill_os_process_tree(pid);
            }
        }
    }
    #[cfg(unix)]
    {
        let terminated = process_job.is_some_and(|job| job.terminate());
        if !terminated {
            crate::worker_host::kill_os_process_tree(pid);
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if let Ok(pgid) = libc::pid_t::try_from(pid)
                && pgid > 1
            {
                // SAFETY: `cmd.process_group(0)` placed the child in its own process
                // group whose pgid equals `pid`; signaling `-pgid` kills grandchildren
                // even if the leader exited. Guarded against signaling our own pgid.
                unsafe {
                    if libc::getpgrp() != pgid {
                        let _ = libc::kill(-pgid, libc::SIGKILL);
                    }
                }
            }
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (pid, process_job);
    }
}

async fn kill_and_reap_child(
    child: &mut tokio::process::Child,
    captured_pid: Option<u32>,
    process_job: Option<utils::process::ProcessTreeJob>,
) {
    if let Some(pid) = captured_pid.or_else(|| child.id()) {
        kill_process_tree_before_reap(pid, process_job).await;
    } else if let Some(job) = process_job {
        let _ = job.terminate();
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node_binary() -> String {
        if let Ok(path) = std::env::var("DIMO_TEST_NODE")
            && !path.trim().is_empty()
        {
            return path;
        }
        "node".to_string()
    }

    #[tokio::test]
    async fn run_child_with_pipes_handles_large_bidirectional_io_without_deadlock() {
        // 128 KiB exceeds both Windows 4 KiB and POSIX 64 KiB pipe buffers.
        let payload = "A".repeat(128 * 1024);
        let mut cmd = utils::process::new_hidden_tokio_command(
            node_binary(),
            ["-e", "process.stdin.pipe(process.stdout);"],
        );
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().expect("spawn node echo process");

        let (status, stdout, stderr) = run_child_with_pipes(
            &mut child,
            Some(payload.as_bytes().to_vec()),
            Duration::from_secs(10),
            32 * 1024 * 1024,
            4 * 1024 * 1024,
        )
        .await
        .expect("large bidirectional stdin+stdout must complete without deadlock");

        assert!(
            status.success(),
            "stderr={}",
            String::from_utf8_lossy(&stderr)
        );
        assert_eq!(stdout.len(), payload.len());
        assert_eq!(stdout, payload.as_bytes());
    }

    #[tokio::test]
    async fn run_child_with_pipes_enforces_timeout_even_when_stdin_blocked() {
        // Child sleeps without reading stdin; large stdin write must be bounded by timeout.
        let payload = vec![b'B'; 128 * 1024];
        let mut cmd = utils::process::new_hidden_tokio_command(
            node_binary(),
            ["-e", "setTimeout(() => {}, 30000);"],
        );
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().expect("spawn sleeping node process");

        let started = std::time::Instant::now();
        let result = run_child_with_pipes(
            &mut child,
            Some(payload),
            Duration::from_millis(250),
            32 * 1024 * 1024,
            4 * 1024 * 1024,
        )
        .await;

        assert!(
            matches!(result, Err(PipeExecError::Timeout)),
            "expected PipeExecError::Timeout"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "timeout must bound blocked stdin writes promptly"
        );
    }
}
