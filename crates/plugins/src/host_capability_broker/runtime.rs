use std::{process::Stdio, time::Duration};

use serde_json::{Value, json};
use tokio::process::Command;

use super::{HostCapabilityBroker, broker_error};

impl HostCapabilityBroker {
    pub(super) async fn get_runtime_lock(
        &self,
        plugin_id: &str,
        generation: u64,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        if operation != "get" {
            return Err(broker_error(
                "runtime_lock_operation_invalid",
                "runtime.lock only supports get",
            ));
        }
        let runtime_id = input
            .get("runtimeId")
            .and_then(Value::as_str)
            .ok_or_else(|| broker_error("runtime_identity_missing", "runtimeId is required"))?;
        let runtime = self
            .plugins
            .runtime_for_generation(plugin_id, generation, runtime_id)
            .await
            .map_err(|error| broker_error("runtime_lock_failed", error))?
            .ok_or_else(|| broker_error("runtime_not_locked", "Runtime lock is missing"))?;
        Ok(json!({
            "executablePath": runtime.executable_path,
            "version": runtime.version,
            "target": runtime.target,
            "contentDigest": runtime.content_digest,
        }))
    }

    pub(super) async fn execute_runtime(
        &self,
        plugin_id: &str,
        generation: u64,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        let runtime_id = input
            .get("runtimeId")
            .and_then(Value::as_str)
            .ok_or_else(|| broker_error("runtime_identity_missing", "runtimeId is required"))?;
        let runtime = self
            .plugins
            .runtime_for_generation(plugin_id, generation, runtime_id)
            .await
            .map_err(|error| broker_error("runtime_lock_failed", error))?
            .ok_or_else(|| broker_error("runtime_not_locked", "Runtime lock is missing"))?;
        let document = serde_json::to_vec(&input)
            .map_err(|error| broker_error("runtime_input_invalid", error))?;
        if document.len() > 16 * 1024 * 1024 {
            return Err(broker_error(
                "runtime_input_too_large",
                "Runtime input exceeds 16 MiB",
            ));
        }
        let timeout_ms = input
            .get("timeoutMs")
            .and_then(Value::as_u64)
            .unwrap_or(120_000)
            .clamp(100, 300_000);
        let mut command = Command::new(&runtime.executable_path);
        utils::process::configure_tokio_command_no_window(&mut command);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .arg(operation)
            .arg("--json")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| broker_error("runtime_spawn_failed", error))?;
        let (status, stdout_bytes, stderr_bytes) = super::exec::run_child_with_pipes(
            &mut child,
            Some(document),
            Duration::from_millis(timeout_ms),
            32 * 1024 * 1024,
            1024 * 1024,
        )
        .await
        .map_err(|err| match err {
            super::exec::PipeExecError::Timeout => {
                broker_error("runtime_timeout", "Runtime execution timed out")
            }
            super::exec::PipeExecError::OutputTooLarge => broker_error(
                "runtime_output_too_large",
                "Runtime output exceeds the Host limit",
            ),
            super::exec::PipeExecError::Stdin(error) => broker_error("runtime_stdin_failed", error),
            super::exec::PipeExecError::Io(error) => broker_error("runtime_failed", error),
        })?;
        if !status.success() {
            return Err(broker_error(
                "runtime_exit_failed",
                String::from_utf8_lossy(&stderr_bytes),
            ));
        }
        serde_json::from_slice(&stdout_bytes).or_else(|_| {
            Ok(json!({
                "stdout": String::from_utf8_lossy(&stdout_bytes),
                "exitCode": status.code(),
            }))
        })
    }

    pub(super) async fn call_plugin_self(
        &self,
        plugin_id: &str,
        generation: u64,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        match operation {
            "doctor" => {
                let quarantine_reason = self
                    .plugins
                    .quarantine_reason(plugin_id)
                    .await
                    .unwrap_or(None);
                Ok(json!({
                    "pluginId": plugin_id,
                    "generation": generation,
                    "quarantined": quarantine_reason.is_some(),
                    "quarantineReason": quarantine_reason,
                    "diagnostics": [],
                    "recentCrashes": [],
                }))
            }
            "status" => {
                let quarantine_reason = self
                    .plugins
                    .quarantine_reason(plugin_id)
                    .await
                    .unwrap_or(None);
                Ok(json!({
                    "pluginId": plugin_id,
                    "generation": generation,
                    "quarantined": quarantine_reason.is_some(),
                    "quarantineReason": quarantine_reason,
                }))
            }
            "quarantine" => {
                let reason = input
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("Quarantined after repeated crashes");
                self.kill_plugin_processes(plugin_id).await;
                self.plugins
                    .quarantine_plugin(plugin_id, reason)
                    .await
                    .map_err(|error| broker_error("plugin_quarantine_failed", error))?;
                Ok(json!({
                    "quarantined": true,
                    "pluginId": plugin_id,
                    "reason": reason,
                }))
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("plugin.self.{operation} is not implemented"),
            )),
        }
    }
}
