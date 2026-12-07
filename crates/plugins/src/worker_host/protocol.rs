use std::{
    future::Future,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use dimo_plugin_sdk::protocol::{FrameCodec, FrameDecode, FrameReassembler};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    time::timeout,
};

use super::{
    capability::{ScopedCapabilityBroker, WorkerHostError},
    process::{WorkerProcess, read_worker_stdout_line, stdout_line_max_bytes},
};

/// Upper bound for a single nested `host.call` dispatched from a plugin worker
/// back to the Host (must accommodate interactive user-confirmation flows such
/// as `provider.presets.bind`, which allow up to 180s).
pub(super) const HOST_CALL_MAX_TIMEOUT: Duration = Duration::from_secs(240);

tokio::task_local! {
    static ACTIVE_WORKER_LOCKS: Vec<usize>;
}

pub(super) fn lock_id_held(lock_id: usize) -> bool {
    if lock_id == 0 {
        return false;
    }
    ACTIVE_WORKER_LOCKS
        .try_with(|locks| locks.contains(&lock_id))
        .unwrap_or(false)
}

pub(super) async fn with_worker_lock_scope<F, T>(lock_id: usize, future: F) -> T
where
    F: Future<Output = T>,
{
    if lock_id == 0 {
        return future.await;
    }
    let mut locks = ACTIVE_WORKER_LOCKS
        .try_with(Clone::clone)
        .unwrap_or_default();
    if !locks.contains(&lock_id) {
        locks.push(lock_id);
    }
    ACTIVE_WORKER_LOCKS.scope(locks, future).await
}

pub(super) fn runtime_host_version() -> String {
    std::env::var("DIMO_APP_VERSION")
        .ok()
        .map(|version| version.trim().to_owned())
        .filter(|version| !version.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

/// A rejected frame is one consumed line. An image that does not fit, and a
/// chunk sequence the host refuses, fail that call only. Unloading here is
/// what made a split image payload kill the worker.
pub(super) fn activity_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub(super) fn is_fatal_exchange_error(error: &WorkerHostError) -> bool {
    matches!(
        error.code(),
        "worker_timeout" | "worker_transport_failed" | "worker_closed"
    )
}

pub(super) fn worker_frame_error_code(code: &str) -> &'static str {
    match code {
        "frame_too_large" => "worker_frame_too_large",
        "frame_chunk_invalid" => "worker_frame_chunk_invalid",
        "message_too_large" => "worker_message_too_large",
        _ => "worker_protocol_invalid",
    }
}

pub(super) fn host_frame_error_code(code: &str) -> &'static str {
    match code {
        "message_too_large" => "host_message_too_large",
        _ => "host_frame_too_large",
    }
}

pub(super) async fn write_raw_json_line(
    stdin: &mut (dyn AsyncWrite + Unpin + Send),
    value: &Value,
) -> Result<(), WorkerHostError> {
    let mut bytes = serde_json::to_vec(value)
        .map_err(|error| WorkerHostError::new("worker_transport_failed", error.to_string()))?;
    bytes.push(b'\n');
    stdin
        .write_all(&bytes)
        .await
        .map_err(|error| WorkerHostError::new("worker_transport_failed", error.to_string()))?;
    stdin
        .flush()
        .await
        .map_err(|error| WorkerHostError::new("worker_transport_failed", error.to_string()))
}

pub(super) async fn exchange(
    process: &mut WorkerProcess,
    broker: &ScopedCapabilityBroker,
    codec: FrameCodec,
    method: &str,
    params: Value,
    deadline: Duration,
    lock_id: usize,
) -> Result<Value, WorkerHostError> {
    process.sequence = process.sequence.saturating_add(1);
    let request_id = format!("host:{}", process.sequence);
    write_message(
        &mut process.stdin,
        &json!({ "id": request_id, "method": method, "params": params }),
        codec,
    )
    .await?;
    let mut frames = FrameReassembler::new(codec);
    let mut remaining_worker_budget = deadline;
    let host_call_timeout = HOST_CALL_MAX_TIMEOUT.max(deadline);
    loop {
        let read_started = Instant::now();
        let line = timeout(
            remaining_worker_budget,
            read_worker_stdout_line(
                &mut process.stdout,
                stdout_line_max_bytes(codec.max_frame_bytes()),
            ),
        )
        .await
        .map_err(|_| WorkerHostError::new("worker_timeout", "Worker request timed out"))??;
        remaining_worker_budget = remaining_worker_budget.saturating_sub(read_started.elapsed());

        let message = match frames.push_line(&line) {
            Ok(FrameDecode::NeedMore) => continue,
            Ok(FrameDecode::Message(message)) => message,
            Err(error) => {
                return Err(WorkerHostError::new(
                    worker_frame_error_code(error.code),
                    error.message,
                ));
            }
        };
        if message.get("method").and_then(Value::as_str) == Some("host.call") {
            dispatch_host_call(process, broker, codec, &message, host_call_timeout, lock_id)
                .await?;
            continue;
        }
        if message.get("method").and_then(Value::as_str) == Some("worker.log") {
            continue;
        }
        if message.get("id").and_then(Value::as_str) != Some(&request_id) {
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

async fn dispatch_host_call(
    process: &mut WorkerProcess,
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
            "error": { "code": "host_call_timeout", "message": "Host capability call timed out" }
        }),
    };
    write_message(&mut process.stdin, &response, codec).await
}

pub(super) async fn write_message(
    stdin: &mut (dyn AsyncWrite + Unpin + Send),
    message: &Value,
    codec: FrameCodec,
) -> Result<(), WorkerHostError> {
    let frames = codec
        .encode(message)
        .map_err(|error| WorkerHostError::new(host_frame_error_code(error.code), error.message))?;
    for mut frame in frames {
        frame.push(b'\n');
        stdin
            .write_all(&frame)
            .await
            .map_err(|error| WorkerHostError::new("worker_transport_failed", error.to_string()))?;
    }
    stdin
        .flush()
        .await
        .map_err(|error| WorkerHostError::new("worker_transport_failed", error.to_string()))
}
