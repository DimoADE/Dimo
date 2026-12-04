use std::{collections::HashMap, process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, time::timeout};

use super::{HostCapabilityBroker, broker_error, capability_matches};

pub(super) const MAX_SPAWNED_PROCESSES_PER_PLUGIN: usize = 16;

pub(super) struct SpawnedPluginProcess {
    plugin_id: String,
    pid: Option<u32>,
    child: tokio::process::Child,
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
                let mut cmd = utils::process::new_hidden_tokio_command(program, &args);
                cmd.stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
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
                let mut child = cmd
                    .spawn()
                    .map_err(|error| broker_error("exec_spawn_failed", error))?;
                if let Some(stdin_text) = input.get("stdin").and_then(Value::as_str) {
                    if stdin_text.len() > 16 * 1024 * 1024 {
                        return Err(broker_error("exec_stdin_too_large", "stdin exceeds 16 MiB"));
                    }
                    if let Some(mut stdin) = child.stdin.take() {
                        stdin
                            .write_all(stdin_text.as_bytes())
                            .await
                            .map_err(|error| broker_error("exec_stdin_failed", error))?;
                    }
                } else {
                    drop(child.stdin.take());
                }
                let output = timeout(Duration::from_millis(timeout_ms), child.wait_with_output())
                    .await
                    .map_err(|_| broker_error("exec_timeout", "Command execution timed out"))?
                    .map_err(|error| broker_error("exec_failed", error))?;
                if output.stdout.len() > 32 * 1024 * 1024 || output.stderr.len() > 4 * 1024 * 1024 {
                    return Err(broker_error(
                        "exec_output_too_large",
                        "Command output exceeds Host limit",
                    ));
                }
                let exit_code = output.status.code().unwrap_or(-1);
                let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
                let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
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
                    "success": output.status.success(),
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
                    let child = cmd
                        .spawn()
                        .map_err(|error| broker_error("exec_spawn_failed", error))?;
                    let pid = child.id();
                    processes.insert(
                        process_id.clone(),
                        SpawnedPluginProcess {
                            plugin_id: plugin_id.to_owned(),
                            pid,
                            child,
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
    if let Some(pid) = proc.pid.or_else(|| proc.child.id()) {
        crate::worker_host::kill_os_process_tree(pid);
    }
    let _ = proc.child.kill().await;
}
