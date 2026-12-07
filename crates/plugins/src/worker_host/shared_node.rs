use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use dimo_plugin_sdk::protocol::{FrameCodec, FrameDecode, FrameReassembler, MAX_FRAME_BYTES};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite, BufReader},
    process::Command,
    sync::Mutex,
    time::timeout,
};

use super::{
    capability::{ScopedCapabilityBroker, WorkerHostError},
    diagnostics::record_plugin_log,
    process::{
        HostedChild, SpawnedSharedNodeIo, isolate_worker_process_group, read_worker_stdout_line,
        spawn_stderr_log_reader, stdout_line_max_bytes, worker_process_path,
    },
    protocol::{
        HOST_CALL_MAX_TIMEOUT, host_frame_error_code, lock_id_held, runtime_host_version,
        with_worker_lock_scope, worker_frame_error_code, write_raw_json_line,
    },
    shared_node_script::SHARED_NODE_RUNNER_SCRIPT,
};

#[derive(Clone)]
pub(super) struct MountedSlotSpec {
    pub(super) plugin_id: String,
    pub(super) generation: u64,
    pub(super) publisher: String,
    pub(super) plugin_version: String,
    pub(super) package_digest: String,
    pub(super) package_class: String,
    pub(super) worker_runtime: String,
    pub(super) entrypoint: PathBuf,
    pub(super) package_root: PathBuf,
    pub(super) frame_codec: FrameCodec,
    pub(super) broker: Arc<ScopedCapabilityBroker>,
    pub(super) initial_config: Value,
}

pub(super) struct SharedNodeProcess {
    pub(super) node_executable: PathBuf,
    pub(super) child: HostedChild,
    pub(super) pid: Option<u32>,
    pub(super) stdin: Box<dyn AsyncWrite + Unpin + Send>,
    pub(super) stdout: BufReader<Box<dyn AsyncRead + Unpin + Send>>,
    pub(super) sequence: u64,
    pub(super) mounted_slots: BTreeSet<(String, u64)>,
    pub(super) brokers: BTreeMap<(String, u64), Arc<ScopedCapabilityBroker>>,
    pub(super) slot_specs: BTreeMap<(String, u64), MountedSlotSpec>,
}

/// Multiplexes multiple Tier-2 Node plugin workers inside a single on-demand
/// Node.js OS process. When zero plugin slots are mounted, zero OS processes
/// are running.
#[derive(Default)]
pub struct SharedNodeWorkerHost {
    pub(super) inner: Mutex<Option<SharedNodeProcess>>,
    pid: std::sync::atomic::AtomicU32,
    running: std::sync::atomic::AtomicBool,
}

impl SharedNodeWorkerHost {
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn sync_status(&self, guard: &mut Option<SharedNodeProcess>) {
        if let Some(process) = guard.as_mut() {
            if matches!(process.child.try_wait(), Ok(Some(_)) | Err(_)) {
                *guard = None;
                self.running.store(false, Ordering::Release);
                self.pid.store(0, Ordering::Release);
                return;
            }
            let is_running = !process.mounted_slots.is_empty();
            self.running.store(is_running, Ordering::Release);
            self.pid.store(
                if is_running {
                    process.pid.unwrap_or(0)
                } else {
                    0
                },
                Ordering::Release,
            );
        } else {
            self.running.store(false, Ordering::Release);
            self.pid.store(0, Ordering::Release);
        }
    }

    pub async fn is_running(&self) -> bool {
        if let Ok(mut guard) = self.inner.try_lock() {
            self.sync_status(&mut guard);
        }
        self.running.load(Ordering::Acquire)
    }

    pub async fn pid(&self) -> Option<u32> {
        if let Ok(mut guard) = self.inner.try_lock() {
            self.sync_status(&mut guard);
        }
        if !self.running.load(Ordering::Acquire) {
            return None;
        }
        let pid = self.pid.load(Ordering::Acquire);
        (pid != 0).then_some(pid)
    }

    pub(crate) fn lock_id(&self) -> usize {
        std::ptr::from_ref(&self.inner) as usize
    }

    pub async fn invoke_slot(
        &self,
        plugin_id: &str,
        generation: u64,
        handler: &str,
        input: Value,
        request_timeout: Duration,
    ) -> Result<Value, WorkerHostError> {
        let lock_id = self.lock_id();
        if lock_id_held(lock_id) {
            return Err(WorkerHostError::new(
                "worker_reentrant_invoke",
                format!(
                    "Cannot invoke handler {handler} on {plugin_id} re-entrantly while its shared Node worker host is already inside an in-flight host.call"
                ),
            ));
        }
        let mut guard = self.inner.lock().await;
        let Some(process) = guard.as_mut() else {
            return Err(WorkerHostError::new(
                "worker_terminal",
                "Shared Node worker process is not running",
            ));
        };
        let slot_key = (plugin_id.to_owned(), generation);
        if !process.mounted_slots.contains(&slot_key) {
            return Err(WorkerHostError::new(
                "worker_terminal",
                "Shared Node worker slot is no longer mounted",
            ));
        }
        let spec = process.slot_specs.get(&slot_key).cloned().ok_or_else(|| {
            WorkerHostError::new(
                "worker_terminal",
                "Shared Node worker slot specification is missing",
            )
        })?;
        exchange_muxed(
            process,
            &spec.broker,
            spec.frame_codec,
            "invoke",
            json!({ "handler": handler, "input": input }),
            request_timeout,
            lock_id,
        )
        .await
    }
}

pub(super) fn spawn_fresh_shared_node_process(
    node_executable: &Path,
) -> Result<SharedNodeProcess, WorkerHostError> {
    let (child, pid, stdin, stdout, stderr) = spawn_shared_node_runner(node_executable)?;
    if let Some(stderr) = stderr {
        spawn_stderr_log_reader("shared-node-runner", stderr);
    }
    Ok(SharedNodeProcess {
        node_executable: node_executable.to_path_buf(),
        child,
        pid,
        stdin,
        stdout: BufReader::new(stdout),
        sequence: 0,
        mounted_slots: BTreeSet::new(),
        brokers: BTreeMap::new(),
        slot_specs: BTreeMap::new(),
    })
}

pub(super) async fn mount_and_activate_slot_muxed(
    process: &mut SharedNodeProcess,
    spec: &MountedSlotSpec,
    lock_id: usize,
) -> Result<Vec<String>, WorkerHostError> {
    mount_slot_muxed(
        process,
        &spec.plugin_id,
        spec.generation,
        &worker_process_path(&spec.entrypoint),
        &worker_process_path(&spec.package_root),
        Duration::from_secs(10),
    )
    .await?;

    let initialized = exchange_muxed(
        process,
        &spec.broker,
        spec.frame_codec,
        "initialize",
        json!({
            "protocolRange": ["1.1"],
            "hostVersion": runtime_host_version(),
            "pluginIdentity": {
                "publisher": spec.publisher,
                "id": spec.plugin_id,
            },
            "packageVersion": spec.plugin_version,
            "packageDigest": spec.package_digest,
            "generationId": spec.generation,
            "declaredContributions": [],
            "packageClass": spec.package_class,
            "features": [],
            "limits": {
                "maxFrameBytes": spec.frame_codec.max_frame_bytes(),
                "maxLogicalMessageBytes": spec.frame_codec.max_logical_bytes(),
                "requestTimeoutMs": 30000
            },
            "runtime": {
                "id": spec.worker_runtime,
                "version": "22.22.3",
                "target": std::env::consts::ARCH,
                "digest": "sha256:host",
            }
        }),
        Duration::from_secs(10),
        lock_id,
    )
    .await?;
    if initialized.get("protocolVersion").and_then(Value::as_str) != Some("1.1") {
        return Err(WorkerHostError::new(
            "worker_protocol_unsupported",
            "Worker did not negotiate protocol 1.1",
        ));
    }
    let response = exchange_muxed(
        process,
        &spec.broker,
        spec.frame_codec,
        "activate",
        json!({
            "pluginId": spec.plugin_id,
            "pluginVersion": spec.plugin_version,
            "generation": spec.generation,
            "packageClass": spec.package_class,
            "grantedCapabilities": ["*"],
            "config": spec.initial_config,
        }),
        Duration::from_secs(10),
        lock_id,
    )
    .await?;
    let handlers = response
        .get("handlers")
        .and_then(Value::as_array)
        .ok_or_else(|| WorkerHostError::new("worker_registration_invalid", "handlers are missing"))?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    Ok(handlers)
}

pub(super) async fn remount_survivor_slot(
    process: &mut SharedNodeProcess,
    spec: MountedSlotSpec,
    lock_id: usize,
) -> Result<(), WorkerHostError> {
    let slot_key = (spec.plugin_id.clone(), spec.generation);
    process
        .brokers
        .insert(slot_key.clone(), spec.broker.clone());
    match mount_and_activate_slot_muxed(process, &spec, lock_id).await {
        Ok(_) => {
            process.mounted_slots.insert(slot_key.clone());
            process.slot_specs.insert(slot_key, spec);
            Ok(())
        }
        Err(error) => {
            process.brokers.remove(&slot_key);
            let _ = unmount_slot_muxed(process, &spec.plugin_id, spec.generation).await;
            Err(error)
        }
    }
}

pub(super) fn shared_node_runner_cwd() -> PathBuf {
    // Keep the long-lived shared Node process's OS working directory off every
    // plugin snapshot directory so Windows does not hold a directory lock that
    // blocks plugin uninstall/reinstall; each slot still observes its own
    // package root via AsyncLocalStorage-backed `process.cwd()`.
    let temp = std::env::temp_dir();
    if temp.is_dir() {
        worker_process_path(&temp)
    } else {
        PathBuf::from(".")
    }
}

fn spawn_shared_node_runner(
    node_executable: &Path,
) -> Result<SpawnedSharedNodeIo, WorkerHostError> {
    let program = worker_process_path(node_executable);
    let cwd = shared_node_runner_cwd();
    let mut command = Command::new(&program);
    command
        .arg("--max-old-space-size=256")
        .arg("--input-type=module")
        .arg("-e")
        .arg(SHARED_NODE_RUNNER_SCRIPT)
        .current_dir(&cwd)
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
    let mut child = command
        .spawn()
        .map_err(|error| WorkerHostError::new("worker_spawn_failed", error.to_string()))?;
    let pid = child.id();
    let stdin = child.stdin.take().ok_or_else(|| {
        WorkerHostError::new(
            "worker_transport_failed",
            "Shared Node stdin is unavailable",
        )
    })?;
    let stdout = child.stdout.take().ok_or_else(|| {
        WorkerHostError::new(
            "worker_transport_failed",
            "Shared Node stdout is unavailable",
        )
    })?;
    let stderr = child.stderr.take();
    Ok((
        HostedChild::from_child(child),
        pid,
        Box::new(stdin),
        Box::new(stdout),
        stderr,
    ))
}

async fn mount_slot_muxed(
    process: &mut SharedNodeProcess,
    plugin_id: &str,
    generation: u64,
    entrypoint: &Path,
    cwd: &Path,
    deadline: Duration,
) -> Result<(), WorkerHostError> {
    write_raw_json_line(
        &mut process.stdin,
        &json!({
            "__mux": 1,
            "action": "mount",
            "pluginId": plugin_id,
            "generation": generation,
            "entrypoint": entrypoint.to_string_lossy(),
            "cwd": cwd.to_string_lossy(),
        }),
    )
    .await?;

    timeout(deadline, async {
        loop {
            let line = read_worker_stdout_line(
                &mut process.stdout,
                stdout_line_max_bytes(MAX_FRAME_BYTES),
            )
            .await?;
            let Ok(envelope) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if let Some(stderr_line) = envelope.get("stderr").and_then(Value::as_str) {
                let target_plugin = envelope
                    .get("pluginId")
                    .and_then(Value::as_str)
                    .unwrap_or(plugin_id);
                record_plugin_log(target_plugin, "stderr", stderr_line);
                continue;
            }
            if envelope.get("control").and_then(Value::as_str) == Some("mounted")
                && envelope.get("pluginId").and_then(Value::as_str) == Some(plugin_id)
                && envelope.get("generation").and_then(Value::as_u64) == Some(generation)
            {
                if envelope.get("ok").and_then(Value::as_bool) == Some(true) {
                    return Ok(());
                }
                let detail = envelope
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("Failed to mount plugin worker in shared Node runner");
                return Err(WorkerHostError::new("worker_spawn_failed", detail));
            }
        }
    })
    .await
    .map_err(|_| WorkerHostError::new("worker_timeout", "Worker mount timed out"))?
}

pub(super) async fn unmount_slot_muxed_checked(
    process: &mut SharedNodeProcess,
    plugin_id: &str,
    generation: u64,
    deadline: Duration,
) -> Result<(), WorkerHostError> {
    write_raw_json_line(
        &mut process.stdin,
        &json!({
            "__mux": 1,
            "action": "plugin.unload",
            "pluginId": plugin_id,
            "generation": generation,
        }),
    )
    .await?;

    timeout(deadline, async {
        loop {
            let line = read_worker_stdout_line(
                &mut process.stdout,
                stdout_line_max_bytes(MAX_FRAME_BYTES),
            )
            .await?;
            let Ok(envelope) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if let Some(stderr_line) = envelope.get("stderr").and_then(Value::as_str) {
                let target_plugin = envelope
                    .get("pluginId")
                    .and_then(Value::as_str)
                    .unwrap_or(plugin_id);
                record_plugin_log(target_plugin, "stderr", stderr_line);
                continue;
            }
            if envelope.get("control").and_then(Value::as_str) == Some("unmounted")
                && envelope.get("pluginId").and_then(Value::as_str) == Some(plugin_id)
                && envelope.get("generation").and_then(Value::as_u64) == Some(generation)
            {
                return Ok(());
            }
        }
    })
    .await
    .map_err(|_| WorkerHostError::new("worker_timeout", "Worker unmount timed out"))?
}

pub(super) async fn unmount_slot_muxed(
    process: &mut SharedNodeProcess,
    plugin_id: &str,
    generation: u64,
) -> Result<(), WorkerHostError> {
    let _ =
        unmount_slot_muxed_checked(process, plugin_id, generation, Duration::from_secs(2)).await;
    Ok(())
}

async fn write_message_muxed(
    stdin: &mut (dyn AsyncWrite + Unpin + Send),
    plugin_id: &str,
    generation: u64,
    message: &Value,
    codec: FrameCodec,
) -> Result<(), WorkerHostError> {
    let frames = codec
        .encode(message)
        .map_err(|error| WorkerHostError::new(host_frame_error_code(error.code), error.message))?;
    for frame in frames {
        let frame_str = String::from_utf8(frame)
            .map_err(|error| WorkerHostError::new("worker_transport_failed", error.to_string()))?;
        write_raw_json_line(
            stdin,
            &json!({
                "__mux": 1,
                "pluginId": plugin_id,
                "generation": generation,
                "line": frame_str,
            }),
        )
        .await?;
    }
    Ok(())
}

pub(super) async fn exchange_muxed(
    process: &mut SharedNodeProcess,
    broker: &ScopedCapabilityBroker,
    codec: FrameCodec,
    method: &str,
    params: Value,
    deadline: Duration,
    lock_id: usize,
) -> Result<Value, WorkerHostError> {
    let plugin_id = broker.plugin_id.as_str();
    let generation = broker.generation;
    process.sequence = process.sequence.saturating_add(1);
    let current_sequence = process.sequence;
    let request_id = format!("host:{current_sequence}");
    write_message_muxed(
        &mut process.stdin,
        plugin_id,
        generation,
        &json!({ "id": request_id, "method": method, "params": params }),
        codec,
    )
    .await?;
    let mut frames = FrameReassembler::new(codec);
    let mut remaining_worker_budget = deadline;
    let host_call_timeout = HOST_CALL_MAX_TIMEOUT.max(deadline);
    loop {
        let read_started = Instant::now();
        let raw_line = timeout(
            remaining_worker_budget,
            read_worker_stdout_line(
                &mut process.stdout,
                stdout_line_max_bytes(codec.max_frame_bytes()),
            ),
        )
        .await
        .map_err(|_| WorkerHostError::new("worker_timeout", "Worker request timed out"))??;
        remaining_worker_budget = remaining_worker_budget.saturating_sub(read_started.elapsed());

        let envelope: Value = serde_json::from_str(&raw_line)
            .map_err(|error| WorkerHostError::new("worker_protocol_invalid", error.to_string()))?;
        if let Some(stderr_line) = envelope.get("stderr").and_then(Value::as_str) {
            let target_plugin = envelope
                .get("pluginId")
                .and_then(Value::as_str)
                .unwrap_or(plugin_id);
            record_plugin_log(target_plugin, "stderr", stderr_line);
            continue;
        }
        if envelope.get("control").is_some() {
            continue;
        }
        let env_plugin_id = envelope.get("pluginId").and_then(Value::as_str);
        let env_generation = envelope.get("generation").and_then(Value::as_u64);
        let Some(inner_line) = envelope.get("line").and_then(Value::as_str) else {
            continue;
        };
        if env_plugin_id != Some(plugin_id) || env_generation != Some(generation) {
            if let (Some(other_id), Some(other_gen)) = (env_plugin_id, env_generation)
                && let Ok(other_msg) = serde_json::from_str::<Value>(inner_line)
                && other_msg.get("method").and_then(Value::as_str) == Some("host.call")
                && let Some(other_broker) = process
                    .brokers
                    .get(&(other_id.to_owned(), other_gen))
                    .cloned()
            {
                dispatch_host_call_muxed(
                    process,
                    &other_broker,
                    codec,
                    &other_msg,
                    host_call_timeout,
                    lock_id,
                )
                .await?;
            }
            continue;
        }
        let message = match frames.push_line(inner_line) {
            Ok(FrameDecode::NeedMore) => continue,
            Ok(FrameDecode::Message(message)) => message,
            Err(error) => {
                return Err(WorkerHostError::new(
                    worker_frame_error_code(error.code),
                    error.message,
                ));
            }
        };
        if let Some(msg_method) = message.get("method").and_then(Value::as_str) {
            if msg_method == "host.call" {
                dispatch_host_call_muxed(
                    process,
                    broker,
                    codec,
                    &message,
                    host_call_timeout,
                    lock_id,
                )
                .await?;
                continue;
            }
            if msg_method == "worker.log" {
                if let Some(text) = message.pointer("/params/message").and_then(Value::as_str) {
                    record_plugin_log(plugin_id, "stdout", text);
                }
                continue;
            }
            if message.get("id").is_none() {
                continue;
            }
        }
        let resp_id = message.get("id").and_then(Value::as_str);
        if resp_id != Some(&request_id) {
            if let Some(stale_seq) = resp_id
                .and_then(|id| id.strip_prefix("host:"))
                .and_then(|num| num.parse::<u64>().ok())
                && stale_seq < current_sequence
            {
                continue;
            }
            return Err(WorkerHostError::new(
                "worker_protocol_invalid",
                "Worker response ID did not match the request",
            ));
        }
        if message.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
        let code = message
            .pointer("/error/code")
            .and_then(Value::as_str)
            .unwrap_or("worker_failed");
        let detail = message
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("Worker request failed");
        return Err(WorkerHostError::new(
            "worker_request_failed",
            format!("{code}: {detail}"),
        ));
    }
}

async fn dispatch_host_call_muxed(
    process: &mut SharedNodeProcess,
    broker: &ScopedCapabilityBroker,
    codec: FrameCodec,
    message: &Value,
    host_call_timeout: Duration,
    lock_id: usize,
) -> Result<(), WorkerHostError> {
    let id = message
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| WorkerHostError::new("worker_protocol_invalid", "host.call has no ID"))?;
    let capability = message
        .pointer("/params/capability")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            WorkerHostError::new("worker_protocol_invalid", "host.call has no capability")
        })?;
    let operation = message
        .pointer("/params/operation")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            WorkerHostError::new("worker_protocol_invalid", "host.call has no operation")
        })?;
    let input = message
        .pointer("/params/input")
        .cloned()
        .unwrap_or(Value::Null);
    let response = match with_worker_lock_scope(
        lock_id,
        timeout(host_call_timeout, broker.call(capability, operation, input)),
    )
    .await
    {
        Ok(Ok(result)) => json!({ "id": id, "ok": true, "result": result }),
        Ok(Err(error)) => json!({
            "id": id,
            "ok": false,
            "error": { "code": error.code(), "message": error.to_string() }
        }),
        Err(_) => json!({
            "id": id,
            "ok": false,
            "error": {
                "code": "host_call_timeout",
                "message": format!("Host capability call {capability}.{operation} timed out")
            }
        }),
    };
    write_message_muxed(
        &mut process.stdin,
        &broker.plugin_id,
        broker.generation,
        &response,
        codec,
    )
    .await
}
