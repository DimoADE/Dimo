use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use dimo_plugin_sdk::protocol::{
    FrameCodec, FrameDecode, FrameReassembler, MAX_LOGICAL_MESSAGE_BYTES,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite, BufReader},
    process::Command,
    sync::{Mutex, Notify},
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

const SHARED_NODE_STDOUT_QUEUE_CAP: usize = 1024;

pub(super) enum SharedNodeStdoutEvent {
    Envelope(Value),
    Error(WorkerHostError),
}

struct SharedNodeStdoutQueueState {
    items: VecDeque<SharedNodeStdoutEvent>,
    terminal_error: Option<(&'static str, String)>,
}

pub(super) struct SharedNodeStdoutQueue {
    state: std::sync::Mutex<SharedNodeStdoutQueueState>,
    notify: Notify,
    space_notify: Notify,
}

impl SharedNodeStdoutQueue {
    fn new() -> Self {
        Self {
            state: std::sync::Mutex::new(SharedNodeStdoutQueueState {
                items: VecDeque::new(),
                terminal_error: None,
            }),
            notify: Notify::new(),
            space_notify: Notify::new(),
        }
    }

    async fn push(&self, event: SharedNodeStdoutEvent) {
        let mut pending = Some(event);
        loop {
            let space_notified = self.space_notify.notified();
            tokio::pin!(space_notified);
            space_notified.as_mut().enable();
            if let Ok(mut state) = self.state.lock() {
                if state.terminal_error.is_some() {
                    return;
                }
                if state.items.len() < SHARED_NODE_STDOUT_QUEUE_CAP {
                    if let Some(ev) = pending.take() {
                        state.items.push_back(ev);
                    }
                    drop(state);
                    self.notify.notify_one();
                    return;
                }
            } else {
                return;
            }
            space_notified.await;
        }
    }

    fn push_terminal_error(&self, error: WorkerHostError) {
        if let Ok(mut state) = self.state.lock()
            && state.terminal_error.is_none()
        {
            state.terminal_error = Some((error.code(), error.message().to_owned()));
        }
        self.notify.notify_waiters();
        self.space_notify.notify_waiters();
    }

    fn push_front_batch(&self, events: Vec<SharedNodeStdoutEvent>) {
        if events.is_empty() {
            return;
        }
        if let Ok(mut state) = self.state.lock() {
            for event in events.into_iter().rev() {
                state.items.push_front(event);
            }
        }
        self.notify.notify_waiters();
    }

    async fn recv(&self) -> SharedNodeStdoutEvent {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Ok(mut state) = self.state.lock() {
                if let Some(event) = state.items.pop_front() {
                    drop(state);
                    self.space_notify.notify_one();
                    return event;
                }
                if let Some((code, ref message)) = state.terminal_error {
                    return SharedNodeStdoutEvent::Error(WorkerHostError::new(
                        code,
                        message.clone(),
                    ));
                }
            }
            notified.await;
        }
    }
}

struct DeferredEnvelopeGuard {
    queue: Arc<SharedNodeStdoutQueue>,
    deferred: Vec<SharedNodeStdoutEvent>,
}

impl Drop for DeferredEnvelopeGuard {
    fn drop(&mut self) {
        if !self.deferred.is_empty() {
            self.queue
                .push_front_batch(std::mem::take(&mut self.deferred));
        }
    }
}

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
    pub(super) stdout_queue: Arc<SharedNodeStdoutQueue>,
    pub(super) stdout_reader_task: tokio::task::JoinHandle<()>,
    pub(super) sequence: u64,
    pub(super) last_lock_id: usize,
    pub(super) mounted_slots: BTreeSet<(String, u64)>,
    pub(super) brokers: BTreeMap<(String, u64), Arc<ScopedCapabilityBroker>>,
    pub(super) slot_specs: BTreeMap<(String, u64), MountedSlotSpec>,
}

impl Drop for SharedNodeProcess {
    fn drop(&mut self) {
        self.stdout_reader_task.abort();
    }
}

impl SharedNodeProcess {
    fn next_stdout_envelope(
        &mut self,
    ) -> impl std::future::Future<Output = Result<Value, WorkerHostError>> + Send + 'static {
        let queue = Arc::clone(&self.stdout_queue);
        async move {
            match queue.recv().await {
                SharedNodeStdoutEvent::Envelope(envelope) => Ok(envelope),
                SharedNodeStdoutEvent::Error(error) => Err(error),
            }
        }
    }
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

fn spawn_shared_node_stdout_reader(
    stdout: Box<dyn AsyncRead + Unpin + Send>,
    queue: Arc<SharedNodeStdoutQueue>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stdout);
        let max_bytes = stdout_line_max_bytes(MAX_LOGICAL_MESSAGE_BYTES);
        loop {
            match read_worker_stdout_line(&mut reader, max_bytes).await {
                Ok(raw_line) => {
                    let Ok(envelope) = serde_json::from_str::<Value>(&raw_line) else {
                        record_plugin_log("shared-node-runner", "stdout", &raw_line);
                        tracing::debug!(line = %raw_line, "shared node runner non-JSON stdout");
                        continue;
                    };
                    if let Some(stderr_line) = envelope.get("stderr").and_then(Value::as_str) {
                        let target_plugin = envelope
                            .get("pluginId")
                            .and_then(Value::as_str)
                            .unwrap_or("shared-node-runner");
                        record_plugin_log(target_plugin, "stderr", stderr_line);
                        tracing::debug!(
                            plugin_id = %target_plugin,
                            "shared node worker stderr: {stderr_line}"
                        );
                        continue;
                    }
                    if let Some(inner_line) = envelope.get("line").and_then(Value::as_str) {
                        let target_plugin = envelope
                            .get("pluginId")
                            .and_then(Value::as_str)
                            .unwrap_or("shared-node-runner");
                        match serde_json::from_str::<Value>(inner_line) {
                            Ok(msg) => {
                                let method = msg.get("method").and_then(Value::as_str);
                                if method == Some("worker.log") {
                                    if let Some(text) =
                                        msg.pointer("/params/message").and_then(Value::as_str)
                                    {
                                        record_plugin_log(target_plugin, "stdout", text);
                                        tracing::debug!(
                                            plugin_id = %target_plugin,
                                            "shared node worker log: {text}"
                                        );
                                    }
                                    continue;
                                }
                                if method.is_some()
                                    && method != Some("host.call")
                                    && method != Some("frame.chunk")
                                    && msg.get("id").is_none()
                                {
                                    continue;
                                }
                            }
                            Err(_) => {
                                record_plugin_log(target_plugin, "stdout", inner_line);
                                tracing::debug!(
                                    plugin_id = %target_plugin,
                                    "shared node worker stdout: {inner_line}"
                                );
                                continue;
                            }
                        }
                    }
                    queue.push(SharedNodeStdoutEvent::Envelope(envelope)).await;
                }
                Err(error) => {
                    let fatal = error.code() != "worker_frame_too_large";
                    if fatal {
                        queue.push_terminal_error(error);
                        break;
                    }
                    queue.push(SharedNodeStdoutEvent::Error(error)).await;
                }
            }
        }
    })
}

pub(super) fn spawn_fresh_shared_node_process(
    node_executable: &Path,
) -> Result<SharedNodeProcess, WorkerHostError> {
    let (child, pid, stdin, stdout, stderr) = spawn_shared_node_runner(node_executable)?;
    if let Some(stderr) = stderr {
        spawn_stderr_log_reader("shared-node-runner", stderr);
    }
    let stdout_queue = Arc::new(SharedNodeStdoutQueue::new());
    let stdout_reader_task = spawn_shared_node_stdout_reader(stdout, Arc::clone(&stdout_queue));
    Ok(SharedNodeProcess {
        node_executable: node_executable.to_path_buf(),
        child,
        pid,
        stdin,
        stdout_queue,
        stdout_reader_task,
        sequence: 0,
        last_lock_id: 0,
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
    if lock_id != 0 {
        process.last_lock_id = lock_id;
    }
    mount_slot_muxed(
        process,
        &spec.plugin_id,
        spec.generation,
        &worker_process_path(&spec.entrypoint),
        &worker_process_path(&spec.package_root),
        Duration::from_secs(10),
        lock_id,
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
    lock_id: usize,
) -> Result<(), WorkerHostError> {
    let mut remaining_budget = deadline;
    let write_started = Instant::now();
    timeout(
        remaining_budget,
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
        ),
    )
    .await
    .map_err(|_| WorkerHostError::new("worker_timeout", "Worker mount timed out"))??;
    remaining_budget = remaining_budget.saturating_sub(write_started.elapsed());

    let host_call_timeout = HOST_CALL_MAX_TIMEOUT.max(deadline);
    let mut deferred = DeferredEnvelopeGuard {
        queue: Arc::clone(&process.stdout_queue),
        deferred: Vec::new(),
    };
    loop {
        let read_started = Instant::now();
        let envelope = timeout(remaining_budget, process.next_stdout_envelope())
            .await
            .map_err(|_| WorkerHostError::new("worker_timeout", "Worker mount timed out"))??;
        remaining_budget = remaining_budget.saturating_sub(read_started.elapsed());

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
        if try_dispatch_sibling_host_call_muxed(
            process,
            &envelope,
            &mut remaining_budget,
            host_call_timeout,
            lock_id,
        )
        .await?
        {
            continue;
        }
        deferred
            .deferred
            .push(SharedNodeStdoutEvent::Envelope(envelope));
    }
}

pub(super) async fn unmount_slot_muxed_checked(
    process: &mut SharedNodeProcess,
    plugin_id: &str,
    generation: u64,
    deadline: Duration,
) -> Result<(), WorkerHostError> {
    let mut remaining_budget = deadline;
    let write_started = Instant::now();
    timeout(
        remaining_budget,
        write_raw_json_line(
            &mut process.stdin,
            &json!({
                "__mux": 1,
                "action": "plugin.unload",
                "pluginId": plugin_id,
                "generation": generation,
            }),
        ),
    )
    .await
    .map_err(|_| WorkerHostError::new("worker_timeout", "Worker unmount timed out"))??;
    remaining_budget = remaining_budget.saturating_sub(write_started.elapsed());

    let lock_id = process.last_lock_id;
    let host_call_timeout = HOST_CALL_MAX_TIMEOUT.max(deadline);
    let mut deferred = DeferredEnvelopeGuard {
        queue: Arc::clone(&process.stdout_queue),
        deferred: Vec::new(),
    };
    loop {
        let read_started = Instant::now();
        let envelope = timeout(remaining_budget, process.next_stdout_envelope())
            .await
            .map_err(|_| WorkerHostError::new("worker_timeout", "Worker unmount timed out"))??;
        remaining_budget = remaining_budget.saturating_sub(read_started.elapsed());

        if envelope.get("control").and_then(Value::as_str) == Some("unmounted")
            && envelope.get("pluginId").and_then(Value::as_str) == Some(plugin_id)
            && envelope.get("generation").and_then(Value::as_u64) == Some(generation)
        {
            return Ok(());
        }
        if try_dispatch_sibling_host_call_muxed(
            process,
            &envelope,
            &mut remaining_budget,
            host_call_timeout,
            lock_id,
        )
        .await?
        {
            continue;
        }
        deferred
            .deferred
            .push(SharedNodeStdoutEvent::Envelope(envelope));
    }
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

async fn try_dispatch_sibling_host_call_muxed(
    process: &mut SharedNodeProcess,
    envelope: &Value,
    remaining_budget: &mut Duration,
    host_call_timeout: Duration,
    lock_id: usize,
) -> Result<bool, WorkerHostError> {
    let Some(other_id) = envelope.get("pluginId").and_then(Value::as_str) else {
        return Ok(false);
    };
    let Some(other_gen) = envelope.get("generation").and_then(Value::as_u64) else {
        return Ok(false);
    };
    let Some(inner_line) = envelope.get("line").and_then(Value::as_str) else {
        return Ok(false);
    };
    let Ok(other_msg) = serde_json::from_str::<Value>(inner_line) else {
        return Ok(false);
    };
    if other_msg.get("method").and_then(Value::as_str) != Some("host.call") {
        return Ok(false);
    }
    let slot_key = (other_id.to_owned(), other_gen);
    let Some(other_broker) = process.brokers.get(&slot_key).cloned() else {
        return Ok(false);
    };
    let other_codec = process
        .slot_specs
        .get(&slot_key)
        .map(|spec| spec.frame_codec)
        .unwrap_or_else(FrameCodec::protocol);
    if inner_line.len() > stdout_line_max_bytes(other_codec.max_frame_bytes()) {
        return Ok(false);
    }
    dispatch_host_call_muxed(
        process,
        &other_broker,
        other_codec,
        &other_msg,
        host_call_timeout,
        remaining_budget,
        lock_id,
    )
    .await?;
    Ok(true)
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
    if lock_id != 0 {
        process.last_lock_id = lock_id;
    }
    let plugin_id = broker.plugin_id.as_str();
    let generation = broker.generation;
    process.sequence = process.sequence.saturating_add(1);
    let current_sequence = process.sequence;
    let request_id = format!("host:{current_sequence}");
    let mut remaining_worker_budget = deadline;
    let write_started = Instant::now();
    timeout(
        remaining_worker_budget,
        write_message_muxed(
            &mut process.stdin,
            plugin_id,
            generation,
            &json!({ "id": request_id, "method": method, "params": params }),
            codec,
        ),
    )
    .await
    .map_err(|_| WorkerHostError::new("worker_timeout", "Worker request timed out"))??;
    remaining_worker_budget = remaining_worker_budget.saturating_sub(write_started.elapsed());

    let mut frames = FrameReassembler::new(codec);
    let host_call_timeout = HOST_CALL_MAX_TIMEOUT.max(deadline);
    loop {
        let read_started = Instant::now();
        let envelope = timeout(remaining_worker_budget, process.next_stdout_envelope())
            .await
            .map_err(|_| WorkerHostError::new("worker_timeout", "Worker request timed out"))??;
        remaining_worker_budget = remaining_worker_budget.saturating_sub(read_started.elapsed());

        if envelope.get("control").is_some() {
            continue;
        }
        let env_plugin_id = envelope.get("pluginId").and_then(Value::as_str);
        let env_generation = envelope.get("generation").and_then(Value::as_u64);
        let Some(inner_line) = envelope.get("line").and_then(Value::as_str) else {
            continue;
        };
        if env_plugin_id != Some(plugin_id) || env_generation != Some(generation) {
            let _ = try_dispatch_sibling_host_call_muxed(
                process,
                &envelope,
                &mut remaining_worker_budget,
                host_call_timeout,
                lock_id,
            )
            .await?;
            continue;
        }
        if inner_line.len() > stdout_line_max_bytes(codec.max_frame_bytes()) {
            return Err(WorkerHostError::new(
                "worker_frame_too_large",
                "Worker stdout line exceeded the bounded read limit",
            ));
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
                    &mut remaining_worker_budget,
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
    remaining_budget: &mut Duration,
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
    let write_started = Instant::now();
    timeout(
        (*remaining_budget).min(host_call_timeout),
        write_message_muxed(
            &mut process.stdin,
            &broker.plugin_id,
            broker.generation,
            &response,
            codec,
        ),
    )
    .await
    .map_err(|_| {
        WorkerHostError::new(
            "worker_timeout",
            "Worker host.call response write timed out",
        )
    })??;
    *remaining_budget = remaining_budget.saturating_sub(write_started.elapsed());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker_host::{CapabilityBroker, recent_plugin_logs};

    struct NoopBroker;

    #[async_trait::async_trait]
    impl CapabilityBroker for NoopBroker {
        async fn call(
            &self,
            _plugin_id: &str,
            _generation: u64,
            _capability: &str,
            _operation: &str,
            _input: Value,
        ) -> Result<Value, WorkerHostError> {
            Ok(Value::Null)
        }
    }

    fn node_executable() -> PathBuf {
        if let Ok(path) = std::env::var("DIMO_TEST_NODE")
            && !path.trim().is_empty()
        {
            return PathBuf::from(path);
        }
        PathBuf::from("node")
    }

    #[tokio::test]
    async fn shared_node_drains_large_unsolicited_idle_logs_without_blocking_rpcs() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dimo-shared-node-idle-logs-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).expect("create temp plugin dir");
        let entry = temp_dir.join("worker.mjs");
        std::fs::write(
            &entry,
            r#"
let emitted = 0;
export default {
  setup(registrar, env) {
    registrar.handle("schedule_logs", async () => {
      setTimeout(() => {
        const chunk = "L".repeat(512);
        for (let i = 0; i < 64; i += 1) {
          env.log.info(`idle-log-${i}-${chunk}`);
          console.log(`idle-stdout-${i}-${chunk}`);
          emitted += 1;
        }
      }, 20);
      return { scheduled: true };
    });
    registrar.handle("status", async () => ({ emitted }));
  }
};
"#,
        )
        .expect("write worker script");

        let host = SharedNodeWorkerHost::new();
        let plugin_id = "test.idle-logs";
        let generation = 1u64;
        let package = crate::PluginPackage::for_test(
            plugin_id,
            "Idle Logs Test",
            "1.0.0",
            crate::PluginSourceKind::Snapshot,
            &temp_dir,
        );
        let broker = Arc::new(
            ScopedCapabilityBroker::new(&package, generation, &[], Arc::new(NoopBroker))
                .expect("create scoped broker"),
        );
        let spec = MountedSlotSpec {
            plugin_id: plugin_id.to_string(),
            generation,
            publisher: "test".to_string(),
            plugin_version: "1.0.0".to_string(),
            package_digest: "sha256:test".to_string(),
            package_class: "full-trust".to_string(),
            worker_runtime: "node".to_string(),
            entrypoint: entry.clone(),
            package_root: temp_dir.clone(),
            frame_codec: FrameCodec::protocol(),
            broker: Arc::clone(&broker),
            initial_config: json!({}),
        };

        let lock_id = host.lock_id();
        let mut process =
            spawn_fresh_shared_node_process(&node_executable()).expect("spawn shared node");
        let slot_key = (plugin_id.to_string(), generation);
        process.brokers.insert(slot_key.clone(), broker);
        let handlers = mount_and_activate_slot_muxed(&mut process, &spec, lock_id)
            .await
            .expect("mount and activate slot");
        assert!(handlers.iter().any(|h| h == "schedule_logs"));
        assert!(handlers.iter().any(|h| h == "status"));
        process.mounted_slots.insert(slot_key.clone());
        process.slot_specs.insert(slot_key, spec);
        *host.inner.lock().await = Some(process);

        // Schedule >64 KiB of unsolicited stderr + stdout logs to fire while idle.
        let scheduled = host
            .invoke_slot(
                plugin_id,
                generation,
                "schedule_logs",
                json!({}),
                Duration::from_secs(5),
            )
            .await
            .expect("schedule_logs RPC");
        assert_eq!(scheduled["scheduled"], json!(true));

        // Remain completely idle (no in-flight RPC) while Node emits >64 KiB of logs.
        tokio::time::sleep(Duration::from_millis(300)).await;

        // Subsequent RPC must complete cleanly without deadlock, proving all idle logs drained.
        let status = host
            .invoke_slot(
                plugin_id,
                generation,
                "status",
                json!({}),
                Duration::from_secs(5),
            )
            .await
            .expect("status RPC after idle log burst must not block or time out");
        assert_eq!(status["emitted"], json!(64));

        let logs = recent_plugin_logs(plugin_id, 0);
        assert!(
            logs.iter().any(|entry| entry.text.contains("idle-log-63")),
            "expected drained idle logs in diagnostics buffer"
        );

        // Clean up process and temp dir.
        if let Some(mut proc) = host.inner.lock().await.take() {
            let _ = proc.child.kill().await;
            let _ = proc.child.wait().await;
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn shared_node_runner_exits_promptly_on_stdin_eof_even_with_active_timer() {
        let temp_dir = std::env::temp_dir().join(format!(
            "dimo-shared-node-eof-exit-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).expect("create temp plugin dir");
        let entry = temp_dir.join("timer-worker.mjs");
        std::fs::write(
            &entry,
            r#"
export default {
  setup(registrar) {
    // Deliberately keep a ref'd timer open without disposing it to verify EOF process.exit(0).
    setInterval(() => {}, 60_000);
    registrar.handle("ping", async () => ({ pong: true }));
  }
};
"#,
        )
        .expect("write timer worker script");

        let plugin_id = "test.eof-exit";
        let generation = 1u64;
        let package = crate::PluginPackage::for_test(
            plugin_id,
            "EOF Exit Test",
            "1.0.0",
            crate::PluginSourceKind::Snapshot,
            &temp_dir,
        );
        let broker = Arc::new(
            ScopedCapabilityBroker::new(&package, generation, &[], Arc::new(NoopBroker))
                .expect("create scoped broker"),
        );
        let spec = MountedSlotSpec {
            plugin_id: plugin_id.to_string(),
            generation,
            publisher: "test".to_string(),
            plugin_version: "1.0.0".to_string(),
            package_digest: "sha256:test".to_string(),
            package_class: "full-trust".to_string(),
            worker_runtime: "node".to_string(),
            entrypoint: entry.clone(),
            package_root: temp_dir.clone(),
            frame_codec: FrameCodec::protocol(),
            broker,
            initial_config: json!({}),
        };

        let mut process =
            spawn_fresh_shared_node_process(&node_executable()).expect("spawn shared node");
        mount_and_activate_slot_muxed(&mut process, &spec, 0)
            .await
            .expect("mount timer worker");

        // Replace stdin with a closed sink by dropping the real stdin pipe.
        let (sink_read, _sink_write) = tokio::io::duplex(16);
        drop(sink_read);
        let old_stdin = std::mem::replace(&mut process.stdin, Box::new(tokio::io::sink()));
        drop(old_stdin);

        timeout(Duration::from_secs(5), process.child.wait())
            .await
            .expect("shared node runner must exit promptly on stdin EOF")
            .expect("wait on shared node child");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn stdout_queue_sticky_terminal_error_returns_immediately_on_repeated_recv_after_eof() {
        let queue = Arc::new(SharedNodeStdoutQueue::new());
        let (mut writer, reader) = tokio::io::duplex(256);
        let reader_task =
            spawn_shared_node_stdout_reader(Box::new(reader), Arc::clone(&queue));

        // Write one valid envelope then close stdout to simulate worker EOF/crash.
        use tokio::io::AsyncWriteExt;
        writer
            .write_all(b"{\"__mux\":1,\"control\":\"mounted\",\"pluginId\":\"p\",\"generation\":1,\"ok\":true}\n")
            .await
            .expect("write envelope");
        drop(writer);

        // First recv drains the buffered envelope before EOF.
        let first = timeout(Duration::from_secs(2), queue.recv())
            .await
            .expect("first recv must not time out");
        match first {
            SharedNodeStdoutEvent::Envelope(env) => {
                assert_eq!(env["control"], json!("mounted"));
            }
            SharedNodeStdoutEvent::Error(err) => panic!("unexpected early error: {err}"),
        }

        // Subsequent recvs (including concurrent callers) must all immediately observe the sticky error.
        for attempt in 0..3 {
            let started = Instant::now();
            let ev = timeout(Duration::from_millis(500), queue.recv())
                .await
                .unwrap_or_else(|_| panic!("recv attempt {attempt} hung instead of returning sticky terminal error"));
            match ev {
                SharedNodeStdoutEvent::Error(err) => {
                    assert_eq!(err.code(), "worker_closed");
                }
                SharedNodeStdoutEvent::Envelope(env) => {
                    panic!("expected sticky worker_closed error on attempt {attempt}, got {env}");
                }
            }
            assert!(started.elapsed() < Duration::from_millis(250));
        }

        let _ = reader_task.await;
    }

    #[tokio::test]
    async fn stdout_queue_wakes_all_parked_waiters_on_terminal_error() {
        let queue = Arc::new(SharedNodeStdoutQueue::new());
        let q1 = Arc::clone(&queue);
        let q2 = Arc::clone(&queue);

        let w1 = tokio::spawn(async move { q1.recv().await });
        let w2 = tokio::spawn(async move { q2.recv().await });
        tokio::task::yield_now().await;

        queue.push_terminal_error(WorkerHostError::new(
            "worker_closed",
            "Worker closed stdout",
        ));

        for handle in [w1, w2] {
            let ev = timeout(Duration::from_millis(500), handle)
                .await
                .expect("parked waiter must wake immediately on terminal error")
                .expect("waiter task join");
            match ev {
                SharedNodeStdoutEvent::Error(err) => assert_eq!(err.code(), "worker_closed"),
                SharedNodeStdoutEvent::Envelope(env) => panic!("unexpected envelope: {env}"),
            }
        }
    }

    #[tokio::test]
    async fn deferred_envelope_guard_preserves_fifo_order_on_drop() {
        let queue = Arc::new(SharedNodeStdoutQueue::new());
        queue
            .push(SharedNodeStdoutEvent::Envelope(json!({ "seq": 3 })))
            .await;

        {
            let mut guard = DeferredEnvelopeGuard {
                queue: Arc::clone(&queue),
                deferred: Vec::new(),
            };
            guard
                .deferred
                .push(SharedNodeStdoutEvent::Envelope(json!({ "seq": 1 })));
            guard
                .deferred
                .push(SharedNodeStdoutEvent::Envelope(json!({ "seq": 2 })));
        }

        for expected in [1, 2, 3] {
            match queue.recv().await {
                SharedNodeStdoutEvent::Envelope(env) => assert_eq!(env["seq"], json!(expected)),
                SharedNodeStdoutEvent::Error(err) => panic!("unexpected error: {err}"),
            }
        }
    }
}
