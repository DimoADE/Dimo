use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex as StdMutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use dimo_plugin_sdk::protocol::{
    FrameCodec, FrameDecode, FrameReassembler, MAX_LOGICAL_MESSAGE_BYTES,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncWrite, BufReader},
    process::Command,
    sync::{Mutex, Notify, mpsc, oneshot},
    task::JoinHandle,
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

const SHARED_NODE_WRITER_QUEUE_CAP: usize = 256;
const SHARED_NODE_MAX_INFLIGHT_RPCS: usize = 1024;

type SlotKey = (String, u64);
type RpcWaiterKey = (String, u64, String);
type ControlWaiterKey = (String, u64, &'static str);

struct MuxOutboundFrame {
    payload: Value,
    ack: Option<oneshot::Sender<Result<(), WorkerHostError>>>,
}

struct SlotMuxState {
    broker: Arc<ScopedCapabilityBroker>,
    codec: FrameCodec,
    reassembler: FrameReassembler,
    /// Non-zero ONLY while an operation holding `SharedNodeWorkerHost::inner`
    /// (`mount`/`activate`/`dispose`) is executing an RPC on this slot.
    /// Lock-free `invoke`/`update_config` leave this `0` so sibling plugins can
    /// be called via `host.call` without false `worker_reentrant_invoke`.
    held_host_lock_id: usize,
}

#[derive(Default)]
struct SharedNodeMuxTables {
    slots: HashMap<SlotKey, SlotMuxState>,
    pending_rpc: HashMap<RpcWaiterKey, oneshot::Sender<Result<Value, WorkerHostError>>>,
    pending_control: HashMap<ControlWaiterKey, oneshot::Sender<Result<Value, WorkerHostError>>>,
    terminal_error: Option<(&'static str, String)>,
}

/// Request-ID async multiplexed transport for the shared Tier-2 Node.js runner.
///
/// Decouples stdin writing onto a bounded `mpsc::channel(256)` task and routes
/// stdout responses by `(plugin_id, generation, request_id)` directly to each
/// caller's `oneshot::Sender`. Worker-initiated `host.call` requests are
/// dispatched concurrently on spawned tasks so a slow or hung plugin call NEVER
/// holds a global mutex or blocks sibling plugins.
pub(super) struct SharedNodeMux {
    writer_tx: mpsc::Sender<MuxOutboundFrame>,
    writer_shutdown: Arc<Notify>,
    sequence: AtomicU64,
    tables: Arc<StdMutex<SharedNodeMuxTables>>,
    reader_task: StdMutex<Option<JoinHandle<()>>>,
    writer_task: StdMutex<Option<JoinHandle<()>>>,
}

impl Drop for SharedNodeMux {
    fn drop(&mut self) {
        self.close_transport(WorkerHostError::new(
            "worker_closed",
            "Shared Node worker transport dropped",
        ));
        if let Ok(mut guard) = self.reader_task.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
        if let Ok(mut guard) = self.writer_task.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

impl SharedNodeMux {
    pub(super) fn new(
        stdin: Box<dyn AsyncWrite + Unpin + Send>,
        stdout: Box<dyn AsyncRead + Unpin + Send>,
    ) -> Arc<Self> {
        let (writer_tx, writer_rx) = mpsc::channel(SHARED_NODE_WRITER_QUEUE_CAP);
        let writer_shutdown = Arc::new(Notify::new());
        let tables = Arc::new(StdMutex::new(SharedNodeMuxTables::default()));

        let mux = Arc::new(Self {
            writer_tx: writer_tx.clone(),
            writer_shutdown: Arc::clone(&writer_shutdown),
            sequence: AtomicU64::new(0),
            tables: Arc::clone(&tables),
            reader_task: StdMutex::new(None),
            writer_task: StdMutex::new(None),
        });

        let writer_handle = tokio::spawn(run_mux_writer_loop(
            stdin,
            writer_rx,
            Arc::clone(&writer_shutdown),
            Arc::clone(&tables),
        ));

        // Pass a `Weak<SharedNodeMux>` so `reader_task` does NOT create a strong
        // Arc cycle with `SharedNodeMux`; dropping `SharedNodeProcess` immediately
        // drops `SharedNodeMux` and aborts both I/O tasks.
        let reader_handle = tokio::spawn(run_mux_stdout_reader(
            stdout,
            Arc::downgrade(&mux),
            Arc::clone(&tables),
            Arc::clone(&writer_shutdown),
        ));

        if let Ok(mut guard) = mux.writer_task.lock() {
            *guard = Some(writer_handle);
        }
        if let Ok(mut guard) = mux.reader_task.lock() {
            *guard = Some(reader_handle);
        }
        mux
    }

    pub(super) fn register_slot(
        &self,
        plugin_id: &str,
        generation: u64,
        broker: Arc<ScopedCapabilityBroker>,
        codec: FrameCodec,
    ) {
        let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
        tables.slots.insert(
            (plugin_id.to_owned(), generation),
            SlotMuxState {
                broker,
                codec,
                reassembler: FrameReassembler::new(codec),
                held_host_lock_id: 0,
            },
        );
    }

    pub(super) fn unregister_slot(&self, plugin_id: &str, generation: u64) {
        let failed: Vec<oneshot::Sender<Result<Value, WorkerHostError>>> = {
            let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
            tables.slots.remove(&(plugin_id.to_owned(), generation));
            let matching_keys: Vec<RpcWaiterKey> = tables
                .pending_rpc
                .keys()
                .filter(|(pid, slot_gen, _)| pid == plugin_id && *slot_gen == generation)
                .cloned()
                .collect();
            let mut out = Vec::with_capacity(matching_keys.len());
            for key in matching_keys {
                if let Some(tx) = tables.pending_rpc.remove(&key) {
                    out.push(tx);
                }
            }
            out
        };
        for tx in failed {
            let _ = tx.send(Err(WorkerHostError::new(
                "worker_terminal",
                "Shared Node worker slot was unmounted",
            )));
        }
    }

    #[cfg(test)]
    pub(super) fn close_stdin(&self) {
        self.writer_shutdown.notify_waiters();
    }

    fn close_transport(&self, error: WorkerHostError) {
        fail_all_mux_waiters(&self.tables, &self.writer_shutdown, error);
    }

    fn terminal_error_cloned(&self) -> Option<WorkerHostError> {
        let tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
        tables
            .terminal_error
            .as_ref()
            .map(|(code, msg)| WorkerHostError::new(code, msg.clone()))
    }

    async fn write_raw_json_line(&self, value: &Value) -> Result<(), WorkerHostError> {
        if let Some(err) = self.terminal_error_cloned() {
            return Err(err);
        }
        let (ack_tx, ack_rx) = oneshot::channel();
        self.writer_tx
            .send(MuxOutboundFrame {
                payload: value.clone(),
                ack: Some(ack_tx),
            })
            .await
            .map_err(|_| {
                self.terminal_error_cloned().unwrap_or_else(|| {
                    WorkerHostError::new("worker_closed", "Shared Node stdin writer closed")
                })
            })?;
        match ack_rx.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(self.terminal_error_cloned().unwrap_or_else(|| {
                WorkerHostError::new("worker_closed", "Shared Node stdin writer closed")
            })),
        }
    }

    async fn write_message_muxed(
        &self,
        plugin_id: &str,
        generation: u64,
        message: &Value,
        codec: FrameCodec,
    ) -> Result<(), WorkerHostError> {
        let frames = codec.encode(message).map_err(|error| {
            WorkerHostError::new(host_frame_error_code(error.code), error.message)
        })?;
        for frame in frames {
            let frame_str = String::from_utf8(frame).map_err(|error| {
                WorkerHostError::new("worker_transport_failed", error.to_string())
            })?;
            self.write_raw_json_line(&json!({
                "__mux": 1,
                "pluginId": plugin_id,
                "generation": generation,
                "line": frame_str,
            }))
            .await?;
        }
        Ok(())
    }

    pub(super) async fn send_control_and_wait(
        &self,
        plugin_id: &str,
        generation: u64,
        expected_control: &'static str,
        payload: Value,
        deadline: Duration,
        timeout_message: &'static str,
    ) -> Result<Value, WorkerHostError> {
        struct ControlGuard<'a> {
            tables: &'a StdMutex<SharedNodeMuxTables>,
            key: ControlWaiterKey,
            armed: bool,
        }
        impl Drop for ControlGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
                    tables.pending_control.remove(&self.key);
                }
            }
        }

        let key = (plugin_id.to_owned(), generation, expected_control);
        let (tx, rx) = oneshot::channel();
        {
            let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((code, ref message)) = tables.terminal_error {
                return Err(WorkerHostError::new(code, message.clone()));
            }
            tables.pending_control.insert(key.clone(), tx);
        }
        let mut guard = ControlGuard {
            tables: &self.tables,
            key,
            armed: true,
        };

        let fut = async {
            self.write_raw_json_line(&payload).await?;
            match rx.await {
                Ok(result) => result,
                Err(_) => Err(self.terminal_error_cloned().unwrap_or_else(|| {
                    WorkerHostError::new("worker_closed", "Worker closed stdout")
                })),
            }
        };

        match timeout(deadline, fut).await {
            Ok(Ok(val)) => {
                guard.armed = false;
                Ok(val)
            }
            Ok(Err(err)) => Err(err),
            Err(_) => Err(WorkerHostError::new("worker_timeout", timeout_message)),
        }
    }

    /// Sends a multiplexed slot RPC and awaits its matching response by
    /// `(plugin_id, generation, request_id)` without holding any global mutex.
    pub(super) async fn exchange(
        &self,
        broker: &Arc<ScopedCapabilityBroker>,
        codec: FrameCodec,
        method: &str,
        params: Value,
        deadline: Duration,
        lock_id: usize,
    ) -> Result<Value, WorkerHostError> {
        struct RpcGuard<'a> {
            tables: &'a StdMutex<SharedNodeMuxTables>,
            key: RpcWaiterKey,
            armed: bool,
        }
        impl Drop for RpcGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
                    tables.pending_rpc.remove(&self.key);
                }
            }
        }

        struct SlotHostLockGuard<'a> {
            tables: &'a StdMutex<SharedNodeMuxTables>,
            slot_key: SlotKey,
            prev_lock_id: usize,
            active: bool,
        }
        impl Drop for SlotHostLockGuard<'_> {
            fn drop(&mut self) {
                if self.active {
                    let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(slot) = tables.slots.get_mut(&self.slot_key) {
                        slot.held_host_lock_id = self.prev_lock_id;
                    }
                }
            }
        }

        let plugin_id = broker.plugin_id.as_str();
        let generation = broker.generation;
        let slot_key = (plugin_id.to_owned(), generation);

        // Ensure the slot's broker/codec is registered for concurrent `host.call`
        // dispatch even if the caller invoked `exchange` directly (e.g. initialize/activate).
        // Only record a non-zero `lock_id` (operations holding `host.inner.lock().await`)
        // for the exact duration of this RPC.
        let prev_lock_id = {
            let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
            let slot = tables
                .slots
                .entry(slot_key.clone())
                .or_insert_with(|| SlotMuxState {
                    broker: Arc::clone(broker),
                    codec,
                    reassembler: FrameReassembler::new(codec),
                    held_host_lock_id: 0,
                });
            let prev = slot.held_host_lock_id;
            if lock_id != 0 {
                slot.held_host_lock_id = lock_id;
            }
            prev
        };
        let _host_lock_guard = SlotHostLockGuard {
            tables: &self.tables,
            slot_key,
            prev_lock_id,
            active: lock_id != 0,
        };

        let seq = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        let request_id = format!("host:{seq}");
        let waiter_key = (plugin_id.to_owned(), generation, request_id.clone());
        let (tx, rx) = oneshot::channel();
        {
            let mut tables = self.tables.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((code, ref message)) = tables.terminal_error {
                return Err(WorkerHostError::new(code, message.clone()));
            }
            if tables.pending_rpc.len() >= SHARED_NODE_MAX_INFLIGHT_RPCS {
                return Err(WorkerHostError::new(
                    "worker_overloaded",
                    "Shared Node worker reached maximum concurrent inflight RPC limit",
                ));
            }
            tables.pending_rpc.insert(waiter_key.clone(), tx);
        }

        let mut guard = RpcGuard {
            tables: &self.tables,
            key: waiter_key,
            armed: true,
        };

        let request_payload = json!({ "id": request_id, "method": method, "params": params });
        let fut = async {
            self.write_message_muxed(plugin_id, generation, &request_payload, codec)
                .await?;
            match rx.await {
                Ok(result) => result,
                Err(_) => Err(self.terminal_error_cloned().unwrap_or_else(|| {
                    WorkerHostError::new("worker_closed", "Worker closed stdout")
                })),
            }
        };

        match timeout(deadline, fut).await {
            Ok(Ok(val)) => {
                guard.armed = false;
                Ok(val)
            }
            Ok(Err(err)) => Err(err),
            Err(_) => Err(WorkerHostError::new(
                "worker_timeout",
                "Worker request timed out",
            )),
        }
    }
}

fn fail_all_mux_waiters(
    tables: &StdMutex<SharedNodeMuxTables>,
    writer_shutdown: &Notify,
    error: WorkerHostError,
) {
    let (rpcs, controls) = {
        let mut guard = tables.lock().unwrap_or_else(|e| e.into_inner());
        if guard.terminal_error.is_none() {
            guard.terminal_error = Some((error.code(), error.message().to_owned()));
        }
        let rpcs: Vec<_> = guard.pending_rpc.drain().map(|(_, tx)| tx).collect();
        let controls: Vec<_> = guard.pending_control.drain().map(|(_, tx)| tx).collect();
        (rpcs, controls)
    };
    writer_shutdown.notify_waiters();
    for tx in rpcs {
        let _ = tx.send(Err(WorkerHostError::new(
            error.code(),
            error.message().to_owned(),
        )));
    }
    for tx in controls {
        let _ = tx.send(Err(WorkerHostError::new(
            error.code(),
            error.message().to_owned(),
        )));
    }
}

async fn run_mux_writer_loop(
    mut stdin: Box<dyn AsyncWrite + Unpin + Send>,
    mut rx: mpsc::Receiver<MuxOutboundFrame>,
    writer_shutdown: Arc<Notify>,
    tables: Arc<StdMutex<SharedNodeMuxTables>>,
) {
    loop {
        let next = tokio::select! {
            biased;
            _ = writer_shutdown.notified() => None,
            item = rx.recv() => item,
        };
        let Some(frame) = next else {
            break;
        };
        let write_outcome = tokio::select! {
            biased;
            _ = writer_shutdown.notified() => None,
            res = write_raw_json_line(&mut *stdin, &frame.payload) => Some(res),
        };
        let Some(write_res) = write_outcome else {
            if let Some(ack) = frame.ack {
                let _ = ack.send(Err(WorkerHostError::new("worker_closed", "Shared Node stdin writer closed")));
            }
            break;
        };
        match write_res {
            Ok(()) => {
                if let Some(ack) = frame.ack {
                    let _ = ack.send(Ok(()));
                }
            }
            Err(error) => {
                if let Some(ack) = frame.ack {
                    let _ = ack.send(Err(WorkerHostError::new(error.code(), error.message().to_owned())));
                }
                fail_all_mux_waiters(&tables, &writer_shutdown, error);
                break;
            }
        }
    }

    drop(stdin);
    rx.close();
    while let Some(frame) = rx.recv().await {
        if let Some(ack) = frame.ack {
            let _ = ack.send(Err(WorkerHostError::new("worker_closed", "Shared Node stdin writer closed")));
        }
    }
}

async fn run_mux_stdout_reader(
    stdout: Box<dyn AsyncRead + Unpin + Send>,
    mux_weak: Weak<SharedNodeMux>,
    tables: Arc<StdMutex<SharedNodeMuxTables>>,
    writer_shutdown: Arc<Notify>,
) {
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

                if let Some(control) = envelope.get("control").and_then(Value::as_str) {
                    if let (Some(plugin_id), Some(generation)) = (
                        envelope.get("pluginId").and_then(Value::as_str),
                        envelope.get("generation").and_then(Value::as_u64),
                    ) {
                        let control_key: Option<&'static str> = match control {
                            "mounted" => Some("mounted"),
                            "unmounted" => Some("unmounted"),
                            _ => None,
                        };
                        if let Some(ctrl_kind) = control_key {
                            let waiter = {
                                let mut guard = tables.lock().unwrap_or_else(|e| e.into_inner());
                                guard.pending_control.remove(&(
                                    plugin_id.to_owned(),
                                    generation,
                                    ctrl_kind,
                                ))
                            };
                            if let Some(tx) = waiter {
                                let _ = tx.send(Ok(envelope));
                            }
                        }
                    }
                    continue;
                }

                let Some(inner_line) = envelope.get("line").and_then(Value::as_str) else {
                    continue;
                };
                let Some(plugin_id) = envelope.get("pluginId").and_then(Value::as_str) else {
                    continue;
                };
                let Some(generation) = envelope.get("generation").and_then(Value::as_u64) else {
                    continue;
                };

                let decoded = {
                    let mut guard = tables.lock().unwrap_or_else(|e| e.into_inner());
                    let slot_key = (plugin_id.to_owned(), generation);
                    let Some(slot) = guard.slots.get_mut(&slot_key) else {
                        // Slot not registered (or already unmounted); log non-JSON or ignore.
                        if serde_json::from_str::<Value>(inner_line).is_err() {
                            record_plugin_log(plugin_id, "stdout", inner_line);
                        }
                        continue;
                    };
                    if inner_line.len() > stdout_line_max_bytes(slot.codec.max_frame_bytes()) {
                        Err(WorkerHostError::new(
                            "worker_frame_too_large",
                            "Worker stdout line exceeded the bounded read limit",
                        ))
                    } else {
                        match slot.reassembler.push_line(inner_line) {
                            Ok(FrameDecode::NeedMore) => continue,
                            Ok(FrameDecode::Message(msg)) => Ok((
                                msg,
                                Arc::clone(&slot.broker),
                                slot.codec,
                                slot.held_host_lock_id,
                            )),
                            Err(_) if serde_json::from_str::<Value>(inner_line).is_err() => {
                                // Plain console.log stdout line from a plugin worker.
                                record_plugin_log(plugin_id, "stdout", inner_line);
                                tracing::debug!(
                                    plugin_id = %plugin_id,
                                    "shared node worker stdout: {inner_line}"
                                );
                                continue;
                            }
                            Err(error) => Err(WorkerHostError::new(
                                worker_frame_error_code(error.code),
                                error.message,
                            )),
                        }
                    }
                };

                let (message, broker, codec, host_lock_id) = match decoded {
                    Ok(tuple) => tuple,
                    Err(error) => {
                        // Fail all in-flight RPCs belonging to the offending slot only,
                        // leaving sibling plugins untouched.
                        let failed: Vec<_> = {
                            let mut guard = tables.lock().unwrap_or_else(|e| e.into_inner());
                            let keys: Vec<RpcWaiterKey> = guard
                                .pending_rpc
                                .keys()
                                .filter(|(pid, slot_gen, _)| pid == plugin_id && *slot_gen == generation)
                                .cloned()
                                .collect();
                            keys.into_iter()
                                .filter_map(|k| guard.pending_rpc.remove(&k))
                                .collect()
                        };
                        for tx in failed {
                            let _ = tx.send(Err(WorkerHostError::new(
                                error.code(),
                                error.message().to_owned(),
                            )));
                        }
                        continue;
                    }
                };

                if let Some(msg_method) = message.get("method").and_then(Value::as_str) {
                    if msg_method == "worker.log" {
                        if let Some(text) =
                            message.pointer("/params/message").and_then(Value::as_str)
                        {
                            record_plugin_log(plugin_id, "stdout", text);
                            tracing::debug!(
                                plugin_id = %plugin_id,
                                "shared node worker log: {text}"
                            );
                        }
                        continue;
                    }
                    if msg_method == "host.call" {
                        // Dispatch worker-initiated host.call concurrently on its own task
                        // so slow capability calls never block the stdout reader or sibling plugins.
                        let Some(mux_for_call) = mux_weak.upgrade() else {
                            break;
                        };
                        tokio::spawn(async move {
                            dispatch_host_call_async(
                                &mux_for_call,
                                &broker,
                                codec,
                                &message,
                                HOST_CALL_MAX_TIMEOUT,
                                host_lock_id,
                            )
                            .await;
                        });
                        continue;
                    }
                    if message.get("id").is_none() {
                        continue;
                    }
                }

                let Some(resp_id) = message.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let waiter = {
                    let mut guard = tables.lock().unwrap_or_else(|e| e.into_inner());
                    guard
                        .pending_rpc
                        .remove(&(plugin_id.to_owned(), generation, resp_id.to_owned()))
                };
                if let Some(tx) = waiter {
                    if message.get("ok").and_then(Value::as_bool) == Some(true) {
                        let _ = tx.send(Ok(message.get("result").cloned().unwrap_or(Value::Null)));
                    } else {
                        let code = message
                            .pointer("/error/code")
                            .and_then(Value::as_str)
                            .unwrap_or("worker_failed");
                        let detail = message
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("Worker request failed");
                        let _ = tx.send(Err(WorkerHostError::new(
                            "worker_request_failed",
                            format!("{code}: {detail}"),
                        )));
                    }
                }
            }
            Err(error) => {
                let fatal = error.code() != "worker_frame_too_large";
                if fatal {
                    fail_all_mux_waiters(&tables, &writer_shutdown, error);
                    break;
                }
                // Oversized outer envelope: fail current pending RPCs AND control waiters so
                // callers don't hang until timeout, while keeping the stream alive if the reader
                // drained to `\n`.
                let (pending_rpcs, pending_controls): (Vec<_>, Vec<_>) = {
                    let mut guard = tables.lock().unwrap_or_else(|e| e.into_inner());
                    (
                        guard.pending_rpc.drain().map(|(_, tx)| tx).collect(),
                        guard.pending_control.drain().map(|(_, tx)| tx).collect(),
                    )
                };
                for tx in pending_rpcs.into_iter().chain(pending_controls) {
                    let _ = tx.send(Err(WorkerHostError::new(
                        error.code(),
                        error.message().to_owned(),
                    )));
                }
            }
        }
    }
}

async fn dispatch_host_call_async(
    mux: &SharedNodeMux,
    broker: &Arc<ScopedCapabilityBroker>,
    codec: FrameCodec,
    message: &Value,
    host_call_timeout: Duration,
    host_lock_id: usize,
) {
    let Some(id) = message.get("id").and_then(Value::as_str) else {
        return;
    };
    let (Some(capability), Some(operation)) = (
        message.pointer("/params/capability").and_then(Value::as_str),
        message.pointer("/params/operation").and_then(Value::as_str),
    ) else {
        let error_resp = json!({
            "id": id,
            "ok": false,
            "error": {
                "code": "invalid_host_call",
                "message": "host.call requires string params.capability and params.operation",
            }
        });
        let _ = timeout(
            host_call_timeout,
            mux.write_message_muxed(&broker.plugin_id, broker.generation, &error_resp, codec),
        )
        .await;
        return;
    };
    let input = message
        .pointer("/params/input")
        .cloned()
        .unwrap_or(Value::Null);

    let slot_lock_id = Arc::as_ptr(broker) as usize;
    let response = match with_worker_lock_scope(
        host_lock_id,
        with_worker_lock_scope(
            slot_lock_id,
            timeout(host_call_timeout, broker.call(capability, operation, input)),
        ),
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

    let _ = timeout(
        host_call_timeout,
        mux.write_message_muxed(&broker.plugin_id, broker.generation, &response, codec),
    )
    .await;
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
    pub(super) mux: Arc<SharedNodeMux>,
    pub(super) mounted_slots: BTreeSet<(String, u64)>,
    pub(super) brokers: BTreeMap<(String, u64), Arc<ScopedCapabilityBroker>>,
    pub(super) slot_specs: BTreeMap<(String, u64), MountedSlotSpec>,
}

/// Multiplexes multiple Tier-2 Node plugin workers inside a single on-demand
/// Node.js OS process with lock-free request-ID async multiplexing.
/// When zero plugin slots are mounted, zero OS processes are running.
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

    /// Snapshots the active multiplexed transport for a mounted slot without
    /// holding `self.inner` across network/IPC awaits.
    pub(super) async fn snapshot_slot_mux(
        &self,
        plugin_id: &str,
        generation: u64,
    ) -> Result<(Arc<SharedNodeMux>, MountedSlotSpec), WorkerHostError> {
        let guard = self.inner.lock().await;
        let Some(process) = guard.as_ref() else {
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
        Ok((Arc::clone(&process.mux), spec))
    }

    /// Invokes a handler on a mounted slot concurrently via request-ID async
    /// multiplexing. Never holds `self.inner` across the awaited RPC, eliminating
    /// head-of-line blocking between sibling plugins.
    pub async fn invoke_slot(
        &self,
        plugin_id: &str,
        generation: u64,
        handler: &str,
        input: Value,
        request_timeout: Duration,
    ) -> Result<Value, WorkerHostError> {
        let host_lock_id = self.lock_id();
        if lock_id_held(host_lock_id) {
            return Err(WorkerHostError::new(
                "worker_reentrant_invoke",
                format!(
                    "Cannot invoke handler {handler} on {plugin_id} re-entrantly while its shared Node worker host is already inside an in-flight host.call"
                ),
            ));
        }
        let (mux, spec) = self.snapshot_slot_mux(plugin_id, generation).await?;
        if lock_id_held(Arc::as_ptr(&spec.broker) as usize) {
            return Err(WorkerHostError::new(
                "worker_reentrant_invoke",
                format!(
                    "Cannot invoke handler {handler} on {plugin_id} re-entrantly while this plugin is already inside an in-flight host.call"
                ),
            ));
        }
        // Pass `lock_id = 0` because `self.inner` is NOT held across this RPC;
        // sibling plugins remain freely callable via `host.call`.
        mux.exchange(
            &spec.broker,
            spec.frame_codec,
            "invoke",
            json!({ "handler": handler, "input": input }),
            request_timeout,
            0,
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
    let mux = SharedNodeMux::new(stdin, stdout);
    Ok(SharedNodeProcess {
        node_executable: node_executable.to_path_buf(),
        child,
        pid,
        mux,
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
    process.mux.register_slot(
        &spec.plugin_id,
        spec.generation,
        Arc::clone(&spec.broker),
        spec.frame_codec,
    );

    let mount_res = mount_slot_muxed(
        process,
        &spec.plugin_id,
        spec.generation,
        &worker_process_path(&spec.entrypoint),
        &worker_process_path(&spec.package_root),
        Duration::from_secs(10),
    )
    .await;
    if let Err(err) = mount_res {
        process.mux.unregister_slot(&spec.plugin_id, spec.generation);
        return Err(err);
    }

    let initialized = process
        .mux
        .exchange(
            &spec.broker,
            spec.frame_codec,
            "initialize",
            json!({
                "protocolRange": ["1.1"],
                "hostVersion": runtime_host_version(),
                "pluginIdentity": { "publisher": spec.publisher, "id": spec.plugin_id },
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
                    "digest": "sha256:host"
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
    let response = process
        .mux
        .exchange(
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
    process.brokers.insert(slot_key.clone(), spec.broker.clone());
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
    // Keep the shared Node OS cwd off plugin snapshot dirs so Windows never locks uninstall.
    let temp = std::env::temp_dir();
    if temp.is_dir() { worker_process_path(&temp) } else { PathBuf::from(".") }
}

fn spawn_shared_node_runner(
    node_executable: &Path,
) -> Result<SpawnedSharedNodeIo, WorkerHostError> {
    let program = worker_process_path(node_executable);
    let cwd = shared_node_runner_cwd();
    let mut command = Command::new(&program);
    command
        .args(["--max-old-space-size=256", "--input-type=module", "-e", SHARED_NODE_RUNNER_SCRIPT])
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
    let mut hosted = HostedChild::spawn_managed(&mut command)
        .map_err(|error| WorkerHostError::new("worker_spawn_failed", error.to_string()))?;
    let pid = hosted.id();
    let (stdin, stdout, stderr) = hosted.take_stdio();
    let stdin = stdin.ok_or_else(|| WorkerHostError::new("worker_transport_failed", "Shared Node stdin is unavailable"))?;
    let stdout = stdout.ok_or_else(|| WorkerHostError::new("worker_transport_failed", "Shared Node stdout is unavailable"))?;
    Ok((hosted, pid, Box::new(stdin), Box::new(stdout), stderr))
}

async fn mount_slot_muxed(
    process: &mut SharedNodeProcess,
    plugin_id: &str,
    generation: u64,
    entrypoint: &Path,
    cwd: &Path,
    deadline: Duration,
) -> Result<(), WorkerHostError> {
    let envelope = process
        .mux
        .send_control_and_wait(
            plugin_id,
            generation,
            "mounted",
            json!({
                "__mux": 1, "action": "mount", "pluginId": plugin_id, "generation": generation,
                "entrypoint": entrypoint.to_string_lossy(), "cwd": cwd.to_string_lossy(),
            }),
            deadline,
            "Worker mount timed out",
        )
        .await?;
    if envelope.get("ok").and_then(Value::as_bool) == Some(true) {
        return Ok(());
    }
    let detail = envelope
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("Failed to mount plugin worker in shared Node runner");
    Err(WorkerHostError::new("worker_spawn_failed", detail))
}

pub(super) async fn unmount_slot_muxed_checked(
    process: &mut SharedNodeProcess,
    plugin_id: &str,
    generation: u64,
    deadline: Duration,
) -> Result<(), WorkerHostError> {
    let result = process
        .mux
        .send_control_and_wait(
            plugin_id,
            generation,
            "unmounted",
            json!({ "__mux": 1, "action": "plugin.unload", "pluginId": plugin_id, "generation": generation }),
            deadline,
            "Worker unmount timed out",
        )
        .await
        .map(|_| ());
    process.mux.unregister_slot(plugin_id, generation);
    result
}

pub(super) async fn unmount_slot_muxed(
    process: &mut SharedNodeProcess,
    plugin_id: &str,
    generation: u64,
) -> Result<(), WorkerHostError> {
    let _ = unmount_slot_muxed_checked(process, plugin_id, generation, Duration::from_secs(2)).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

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

    fn make_test_slot_spec(
        plugin_id: &str,
        generation: u64,
        entry: &Path,
        root: &Path,
    ) -> MountedSlotSpec {
        let package = crate::PluginPackage::for_test(
            plugin_id,
            plugin_id,
            "1.0.0",
            crate::PluginSourceKind::Snapshot,
            root,
        );
        let broker = Arc::new(
            ScopedCapabilityBroker::new(&package, generation, &[], Arc::new(NoopBroker))
                .expect("create scoped broker"),
        );
        MountedSlotSpec {
            plugin_id: plugin_id.to_string(),
            generation,
            publisher: "test".to_string(),
            plugin_version: "1.0.0".to_string(),
            package_digest: format!("sha256:{plugin_id}"),
            package_class: "full-trust".to_string(),
            worker_runtime: "node".to_string(),
            entrypoint: entry.to_path_buf(),
            package_root: root.to_path_buf(),
            frame_codec: FrameCodec::protocol(),
            broker,
            initial_config: json!({}),
        }
    }

    #[tokio::test]
    async fn shared_node_concurrent_plugins_zero_head_of_line_blocking() {
        // Plugin A stalls for 500ms while Plugin B completes concurrently in <50ms
        // on the SAME SharedNodeWorkerHost OS process — proving zero head-of-line blocking.
        let temp_dir = std::env::temp_dir().join(format!(
            "dimo-shared-node-concurrent-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).expect("create temp plugin dir");
        let slow_entry = temp_dir.join("slow.mjs");
        let fast_entry = temp_dir.join("fast.mjs");

        std::fs::write(
            &slow_entry,
            r#"export default { setup(r) { r.handle("stall", async (i) => { await new Promise((res) => setTimeout(res, i?.delayMs ?? 500)); return { plugin: "slow", done: true }; }); } };"#,
        )
        .expect("write slow plugin");
        std::fs::write(
            &fast_entry,
            r#"export default { setup(r) { r.handle("ping", async (i) => ({ plugin: "fast", echo: i?.tag ?? "ok" })); } };"#,
        )
        .expect("write fast plugin");

        let host = Arc::new(SharedNodeWorkerHost::new());
        let lock_id = host.lock_id();
        let mut process =
            spawn_fresh_shared_node_process(&node_executable()).expect("spawn shared node");

        for (plugin_id, entry) in [("test.slow", &slow_entry), ("test.fast", &fast_entry)] {
            let spec = make_test_slot_spec(plugin_id, 1, entry, &temp_dir);
            let slot_key = (plugin_id.to_string(), 1u64);
            process.brokers.insert(slot_key.clone(), Arc::clone(&spec.broker));
            mount_and_activate_slot_muxed(&mut process, &spec, lock_id)
                .await
                .expect("mount plugin slot");
            process.mounted_slots.insert(slot_key.clone());
            process.slot_specs.insert(slot_key, spec);
        }
        *host.inner.lock().await = Some(process);

        let host_a = Arc::clone(&host);
        let slow_task = tokio::spawn(async move {
            host_a
                .invoke_slot(
                    "test.slow",
                    1,
                    "stall",
                    json!({ "delayMs": 500 }),
                    Duration::from_secs(5),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(40)).await;

        let fast_started = Instant::now();
        let fast_res = host
            .invoke_slot(
                "test.fast",
                1,
                "ping",
                json!({ "tag": "concurrent" }),
                Duration::from_secs(5),
            )
            .await
            .expect("fast sibling plugin must complete concurrently");
        let fast_elapsed = fast_started.elapsed();

        assert_eq!(fast_res["plugin"], json!("fast"));
        assert_eq!(fast_res["echo"], json!("concurrent"));
        assert!(
            fast_elapsed < Duration::from_millis(200),
            "Plugin B took {fast_elapsed:?} — blocked behind Plugin A's 500ms stall!"
        );

        let slow_res = slow_task
            .await
            .expect("join slow task")
            .expect("slow plugin must also complete cleanly");
        assert_eq!(slow_res["plugin"], json!("slow"));
        assert_eq!(slow_res["done"], json!(true));

        if let Some(mut proc) = host.inner.lock().await.take() {
            let _ = proc.child.kill().await;
            let _ = proc.child.wait().await;
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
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
        let spec = make_test_slot_spec(plugin_id, generation, &entry, &temp_dir);
        let lock_id = host.lock_id();
        let mut process =
            spawn_fresh_shared_node_process(&node_executable()).expect("spawn shared node");
        let slot_key = (plugin_id.to_string(), generation);
        process.brokers.insert(slot_key.clone(), Arc::clone(&spec.broker));
        let handlers = mount_and_activate_slot_muxed(&mut process, &spec, lock_id)
            .await
            .expect("mount and activate slot");
        assert!(handlers.iter().any(|h| h == "schedule_logs"));
        assert!(handlers.iter().any(|h| h == "status"));
        process.mounted_slots.insert(slot_key.clone());
        process.slot_specs.insert(slot_key, spec);
        *host.inner.lock().await = Some(process);

        let scheduled = host
            .invoke_slot(plugin_id, generation, "schedule_logs", json!({}), Duration::from_secs(5))
            .await
            .expect("schedule_logs RPC");
        assert_eq!(scheduled["scheduled"], json!(true));
        tokio::time::sleep(Duration::from_millis(300)).await;

        let status = host
            .invoke_slot(plugin_id, generation, "status", json!({}), Duration::from_secs(5))
            .await
            .expect("status RPC after idle log burst must not block or time out");
        assert_eq!(status["emitted"], json!(64));
        assert!(
            recent_plugin_logs(plugin_id, 0)
                .iter()
                .any(|entry| entry.text.contains("idle-log-63")),
            "expected drained idle logs in diagnostics buffer"
        );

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
            r#"export default { setup(r) { setInterval(() => {}, 60_000); r.handle("ping", async () => ({ pong: true })); } };"#,
        )
        .expect("write timer worker script");

        let spec = make_test_slot_spec("test.eof-exit", 1, &entry, &temp_dir);
        let mut process =
            spawn_fresh_shared_node_process(&node_executable()).expect("spawn shared node");
        mount_and_activate_slot_muxed(&mut process, &spec, 0)
            .await
            .expect("mount timer worker");

        process.mux.close_stdin();
        timeout(Duration::from_secs(5), process.child.wait())
            .await
            .expect("shared node runner must exit promptly on stdin EOF")
            .expect("wait on shared node child");
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
