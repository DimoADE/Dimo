//! Unified bounded stdio JSON-RPC 2.0 transport shared by native agent engines,
//! plugin worker hosts, and MCP stdio relays.
//!
//! Guarantees:
//! - Hard bounded line reading (`DEFAULT_MAX_LINE_BYTES` = 16 MiB) using chunked
//!   `fill_buf()` reads so an unbounded single line from a misbehaving child
//!   process NEVER causes OOM (`JsonRpcStdioError::LineTooLong`).
//! - Decoupled async writer task backed by a bounded `mpsc::channel(256)` so
//!   writing large frames or server-request replies never deadlocks with stdout
//!   reading on small OS pipe buffers (4 KiB on Windows, 64 KiB on POSIX).
//! - Lock-free / short-critical-section request-ID async multiplexer supporting
//!   concurrent out-of-order responses, bounded in-flight cap, per-request
//!   timeouts, RAII pending-slot cleanup, and immediate fail-all-pending on
//!   EOF, writer failure, or oversized-line termination.

use std::{
    collections::HashMap,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{Notify, mpsc, oneshot},
    time::timeout,
};

/// Hard single-line byte cap (16 MiB) for bounded stdio JSON-RPC reading.
pub const DEFAULT_MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Bounded queue capacity for the decoupled async stdin writer task.
pub const DEFAULT_WRITER_QUEUE_CAPACITY: usize = 256;
/// Maximum concurrent in-flight JSON-RPC requests per transport instance.
pub const DEFAULT_MAX_INFLIGHT_REQUESTS: usize = 1024;
/// Bounded incoming notification / server-request channel capacity.
pub const DEFAULT_INCOMING_CHANNEL_CAPACITY: usize = 512;

/// Policy when a peer emits a single stdout line exceeding `max_line_bytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OversizedLineBehavior {
    /// Immediately stop reading, return `BoundedLineRead::LineTooLong`, fail all
    /// pending RPCs, and close the transport cleanly (prevents hangs on infinite
    /// newline-less streams).
    #[default]
    FailFast,
    /// Clear the line buffer and drain remaining bytes in O(1) memory until `\n`
    /// or EOF, returning `BoundedLineRead::LineTooLong` so the caller can log
    /// and continue reading subsequent lines.
    DiscardUntilNewline,
}

/// Outcome of reading one newline-delimited frame with a strict byte cap.
#[derive(Debug, PartialEq, Eq)]
pub enum BoundedLineRead {
    Eof,
    Line(String),
    LineTooLong { limit_bytes: usize },
}

const MAX_RETAINED_LINE_BUF_CAPACITY: usize = 64 * 1024;

enum BoundedBytesRead {
    Eof,
    Line,
    LineTooLong { limit_bytes: usize },
}

fn bytes_into_string_lossy(buf: Vec<u8>) -> String {
    match String::from_utf8(buf) {
        Ok(s) => s,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    }
}

fn maybe_shrink_scratch(buf: &mut Vec<u8>) {
    buf.clear();
    if buf.capacity() > MAX_RETAINED_LINE_BUF_CAPACITY {
        buf.shrink_to(4096);
    }
}

/// Reads a single LF-terminated line into `buf` (reusing its allocation across
/// calls) with a strict `max_bytes` cap using chunked `fill_buf()` reads.
async fn read_bounded_line_bytes<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
    behavior: OversizedLineBehavior,
    buf: &mut Vec<u8>,
) -> std::io::Result<BoundedBytesRead> {
    buf.clear();
    let mut oversized = false;
    loop {
        let (consume, saw_newline, eof, hit_limit_now) = {
            let available = reader.fill_buf().await?;
            if available.is_empty() {
                (0, false, true, false)
            } else if let Some(newline_at) = available.iter().position(|&b| b == b'\n') {
                let mut hit = false;
                if !oversized {
                    // Strip an optional trailing `\r` from the size check only if
                    // we keep the slice; counting raw pre-LF bytes is strictly safer.
                    if buf.len().saturating_add(newline_at) > max_bytes {
                        buf.clear();
                        buf.shrink_to_fit();
                        oversized = true;
                        hit = true;
                    } else {
                        buf.extend_from_slice(&available[..newline_at]);
                    }
                }
                (newline_at + 1, true, false, hit)
            } else {
                let n = available.len();
                let mut hit = false;
                if !oversized {
                    if buf.len().saturating_add(n) > max_bytes {
                        buf.clear();
                        buf.shrink_to_fit();
                        oversized = true;
                        hit = true;
                    } else {
                        buf.extend_from_slice(available);
                    }
                }
                (n, false, false, hit)
            }
        };

        if eof {
            break;
        }
        reader.consume(consume);

        if hit_limit_now && behavior == OversizedLineBehavior::FailFast {
            return Ok(BoundedBytesRead::LineTooLong {
                limit_bytes: max_bytes,
            });
        }

        if saw_newline {
            if oversized {
                return Ok(BoundedBytesRead::LineTooLong {
                    limit_bytes: max_bytes,
                });
            }
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(BoundedBytesRead::Line);
        }
    }

    if oversized {
        Ok(BoundedBytesRead::LineTooLong {
            limit_bytes: max_bytes,
        })
    } else if buf.is_empty() {
        Ok(BoundedBytesRead::Eof)
    } else {
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        Ok(BoundedBytesRead::Line)
    }
}

/// Reads a single LF-terminated line with a strict `max_bytes` cap using
/// chunked `fill_buf()` reads.
///
/// With [`OversizedLineBehavior::FailFast`], returns `LineTooLong` immediately
/// as soon as the current line exceeds `max_bytes` without waiting for `\n`.
/// With [`OversizedLineBehavior::DiscardUntilNewline`], frees the buffer and
/// discards remaining bytes until `\n` or EOF in O(1) memory.
pub async fn read_bounded_line_with_behavior<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
    behavior: OversizedLineBehavior,
) -> std::io::Result<BoundedLineRead> {
    let mut buf = Vec::new();
    match read_bounded_line_bytes(reader, max_bytes, behavior, &mut buf).await? {
        BoundedBytesRead::Eof => Ok(BoundedLineRead::Eof),
        BoundedBytesRead::Line => Ok(BoundedLineRead::Line(bytes_into_string_lossy(buf))),
        BoundedBytesRead::LineTooLong { limit_bytes } => {
            Ok(BoundedLineRead::LineTooLong { limit_bytes })
        }
    }
}

/// Fail-fast bounded line reader: immediately returns `LineTooLong` as soon as
/// a single line exceeds `max_bytes` (never waits for an unbounded `\n`).
pub async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<BoundedLineRead> {
    read_bounded_line_with_behavior(reader, max_bytes, OversizedLineBehavior::FailFast).await
}

/// Discarding bounded line reader: frees the buffer and drains until `\n`/EOF
/// in O(1) memory, returning `LineTooLong` so callers may continue reading.
pub async fn read_bounded_line_discarding<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<BoundedLineRead> {
    read_bounded_line_with_behavior(
        reader,
        max_bytes,
        OversizedLineBehavior::DiscardUntilNewline,
    )
    .await
}

/// Structured error returned by [`JsonRpcStdioTransport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonRpcStdioError {
    LineTooLong {
        limit_bytes: usize,
    },
    TooManyInflight {
        max_inflight: usize,
    },
    Timeout {
        method: String,
        timeout_ms: u64,
    },
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    TransportClosed {
        reason: String,
    },
    Io {
        message: String,
    },
    Serialization {
        message: String,
    },
}

impl fmt::Display for JsonRpcStdioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LineTooLong { limit_bytes } => {
                write!(
                    f,
                    "JSON-RPC stdio line exceeded maximum allowed size ({limit_bytes} bytes)"
                )
            }
            Self::TooManyInflight { max_inflight } => {
                write!(
                    f,
                    "JSON-RPC stdio transport reached maximum concurrent inflight requests ({max_inflight})"
                )
            }
            Self::Timeout { method, timeout_ms } => {
                write!(
                    f,
                    "JSON-RPC stdio request `{method}` timed out after {timeout_ms}ms"
                )
            }
            Self::Rpc { code, message, .. } => {
                write!(f, "JSON-RPC error ({code}): {message}")
            }
            Self::TransportClosed { reason } => write!(f, "{reason}"),
            Self::Io { message } => write!(f, "JSON-RPC stdio I/O error: {message}"),
            Self::Serialization { message } => {
                write!(f, "JSON-RPC serialization error: {message}")
            }
        }
    }
}

impl std::error::Error for JsonRpcStdioError {}

/// Configuration for [`JsonRpcStdioTransport`].
#[derive(Debug, Clone)]
pub struct JsonRpcStdioConfig {
    pub max_line_bytes: usize,
    pub writer_queue_capacity: usize,
    pub max_inflight_requests: usize,
    pub incoming_channel_capacity: usize,
    pub oversized_policy: OversizedLineBehavior,
    pub label: String,
}

impl Default for JsonRpcStdioConfig {
    fn default() -> Self {
        Self {
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
            writer_queue_capacity: DEFAULT_WRITER_QUEUE_CAPACITY,
            max_inflight_requests: DEFAULT_MAX_INFLIGHT_REQUESTS,
            incoming_channel_capacity: DEFAULT_INCOMING_CHANNEL_CAPACITY,
            oversized_policy: OversizedLineBehavior::FailFast,
            label: "jsonrpc-stdio".to_string(),
        }
    }
}

impl JsonRpcStdioConfig {
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn with_max_line_bytes(mut self, max_line_bytes: usize) -> Self {
        self.max_line_bytes = max_line_bytes.max(1);
        self
    }

    pub fn with_max_inflight_requests(mut self, max_inflight_requests: usize) -> Self {
        self.max_inflight_requests = max_inflight_requests.max(1);
        self
    }

    pub fn with_oversized_policy(mut self, policy: OversizedLineBehavior) -> Self {
        self.oversized_policy = policy;
        self
    }
}

/// Non-response frames surfaced from the subprocess stdout reader.
#[derive(Debug, Clone)]
pub enum JsonRpcIncoming {
    /// Subprocess-initiated JSON-RPC request (`id` and `method` both present).
    ServerRequest {
        id: Value,
        method: String,
        params: Value,
        /// Original JSON-RPC envelope (`params` moved into the `params` field to avoid deep cloning).
        raw: Value,
    },
    /// Subprocess-initiated notification (`method` present, no `id`).
    Notification {
        method: String,
        params: Value,
        /// Original JSON-RPC envelope (`params` moved into the `params` field to avoid deep cloning).
        raw: Value,
    },
    /// Valid JSON frame that was neither a matched response nor a request/notification.
    Unmatched(Value),
    /// Non-JSON stdout line (diagnostic noise).
    NonJsonLine(String),
    /// Peer emitted a line exceeding `max_line_bytes`.
    OversizedLine { limit_bytes: usize },
    /// Transport closed cleanly or fatally (EOF, I/O error, LineTooLong, writer failure).
    Closed { reason: String },
}

struct OutboundFrame {
    bytes: Vec<u8>,
    ack: Option<oneshot::Sender<Result<(), std::io::Error>>>,
}

type PendingMap = HashMap<u64, oneshot::Sender<Result<Value, JsonRpcStdioError>>>;

/// Bounded, deadlock-free, request-ID multiplexed stdio JSON-RPC 2.0 transport.
pub struct JsonRpcStdioTransport {
    label: String,
    max_inflight_requests: usize,
    writer_tx: mpsc::Sender<OutboundFrame>,
    writer_shutdown: Arc<Notify>,
    next_request_id: AtomicU64,
    pending: Arc<Mutex<PendingMap>>,
    alive: Arc<AtomicBool>,
    terminal_error: Arc<Mutex<Option<JsonRpcStdioError>>>,
}

impl fmt::Debug for JsonRpcStdioTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JsonRpcStdioTransport")
            .field("label", &self.label)
            .field("alive", &self.is_alive())
            .finish()
    }
}

impl Drop for JsonRpcStdioTransport {
    fn drop(&mut self) {
        self.close("JSON-RPC stdio transport dropped");
    }
}

impl JsonRpcStdioTransport {
    /// Spawns background reader and writer tasks over `(reader, writer)` and returns
    /// the shared transport handle plus a bounded receiver for server-initiated
    /// requests, notifications, and lifecycle events.
    pub fn spawn<R, W>(
        reader: R,
        writer: W,
        config: JsonRpcStdioConfig,
    ) -> (Arc<Self>, mpsc::Receiver<JsonRpcIncoming>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let writer_cap = config.writer_queue_capacity.max(1);
        let incoming_cap = config.incoming_channel_capacity.max(1);
        let max_line_bytes = config.max_line_bytes.max(1);
        let max_inflight = config.max_inflight_requests.max(1);

        let (writer_tx, writer_rx) = mpsc::channel(writer_cap);
        let (incoming_tx, incoming_rx) = mpsc::channel(incoming_cap);
        let writer_shutdown = Arc::new(Notify::new());
        let pending = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let terminal_error = Arc::new(Mutex::new(None));

        let transport = Arc::new(Self {
            label: config.label.clone(),
            max_inflight_requests: max_inflight,
            writer_tx,
            writer_shutdown: Arc::clone(&writer_shutdown),
            next_request_id: AtomicU64::new(1),
            pending: Arc::clone(&pending),
            alive: Arc::clone(&alive),
            terminal_error: Arc::clone(&terminal_error),
        });

        tokio::spawn(run_writer_loop(
            writer,
            writer_rx,
            Arc::clone(&writer_shutdown),
            Arc::clone(&alive),
            Arc::clone(&pending),
            Arc::clone(&terminal_error),
            incoming_tx.clone(),
            config.label.clone(),
        ));

        tokio::spawn(run_reader_loop(
            reader,
            max_line_bytes,
            config.oversized_policy,
            writer_shutdown,
            alive,
            pending,
            terminal_error,
            incoming_tx,
            config.label,
        ));

        (transport, incoming_rx)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn terminal_error(&self) -> Option<JsonRpcStdioError> {
        self.terminal_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn inflight_count(&self) -> usize {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Marks the transport closed, signals the writer task to abort immediately,
    /// and fails all pending in-flight requests with `TransportClosed`.
    pub fn close(&self, reason: impl Into<String>) {
        let reason = reason.into();
        fail_transport(
            &self.alive,
            &self.writer_shutdown,
            &self.pending,
            &self.terminal_error,
            JsonRpcStdioError::TransportClosed { reason },
        );
    }

    /// Sends a JSON-RPC 2.0 request with an auto-allocated numeric `id` and awaits
    /// its matching response within `request_timeout`.
    ///
    /// Multiple callers may invoke `request` concurrently; responses may arrive
    /// out-of-order and are routed by request ID with zero head-of-line blocking.
    pub async fn request(
        &self,
        method: &str,
        params: Value,
        request_timeout: Duration,
    ) -> Result<Value, JsonRpcStdioError> {
        struct PendingGuard<'a> {
            pending: &'a Mutex<PendingMap>,
            id: u64,
            armed: bool,
        }
        impl Drop for PendingGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut map = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                    map.remove(&self.id);
                }
            }
        }

        if !self.is_alive() {
            return Err(self.closed_error(format!("{} connection is closed", self.label)));
        }

        let id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if !self.is_alive() {
                return Err(self.closed_error(format!("{} connection is closed", self.label)));
            }
            if map.len() >= self.max_inflight_requests {
                return Err(JsonRpcStdioError::TooManyInflight {
                    max_inflight: self.max_inflight_requests,
                });
            }
            map.insert(id, tx);
        }

        let mut guard = PendingGuard {
            pending: &self.pending,
            id,
            armed: true,
        };

        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });

        let timeout_ms = u64::try_from(request_timeout.as_millis()).unwrap_or(u64::MAX);
        let rpc_fut = async {
            self.write_raw_frame(&payload).await?;
            match rx.await {
                Ok(result) => result,
                Err(_) => Err(self.closed_error(format!(
                    "{} closed before replying to `{method}`",
                    self.label
                ))),
            }
        };

        match timeout(request_timeout, rpc_fut).await {
            Ok(Ok(value)) => {
                guard.armed = false;
                Ok(value)
            }
            Ok(Err(err)) => Err(err),
            Err(_) => Err(JsonRpcStdioError::Timeout {
                method: method.to_string(),
                timeout_ms,
            }),
        }
    }

    /// Sends a JSON-RPC 2.0 notification (no `id`) within `write_timeout`.
    pub async fn notify(
        &self,
        method: &str,
        params: Value,
        write_timeout: Duration,
    ) -> Result<(), JsonRpcStdioError> {
        let payload = if params.is_null() {
            json!({ "jsonrpc": "2.0", "method": method })
        } else {
            json!({ "jsonrpc": "2.0", "method": method, "params": params })
        };
        self.send_raw(&payload, method, write_timeout).await
    }

    /// Serializes and writes an arbitrary JSON frame (e.g., server-request reply)
    /// through the decoupled writer task, bounded by `write_timeout`.
    pub async fn send_raw(
        &self,
        payload: &Value,
        op_name: &str,
        write_timeout: Duration,
    ) -> Result<(), JsonRpcStdioError> {
        let timeout_ms = u64::try_from(write_timeout.as_millis()).unwrap_or(u64::MAX);
        match timeout(write_timeout, self.write_raw_frame(payload)).await {
            Ok(res) => res,
            Err(_) => Err(JsonRpcStdioError::Timeout {
                method: op_name.to_string(),
                timeout_ms,
            }),
        }
    }

    /// Non-blocking fire-and-forget enqueue onto the decoupled writer queue.
    /// Safe to call from reader/event tasks without risking pipe deadlock.
    pub fn try_send_raw(&self, payload: &Value) -> Result<(), JsonRpcStdioError> {
        if !self.is_alive() {
            return Err(self.closed_error(format!("{} stdin writer closed", self.label)));
        }
        let bytes = encode_json_line(payload)?;
        self.writer_tx
            .try_send(OutboundFrame { bytes, ack: None })
            .map_err(|err| match err {
                mpsc::error::TrySendError::Full(_) => JsonRpcStdioError::Io {
                    message: format!("{} stdin writer queue full", self.label),
                },
                mpsc::error::TrySendError::Closed(_) => {
                    self.closed_error(format!("{} stdin writer closed", self.label))
                }
            })
    }

    async fn write_raw_frame(&self, payload: &Value) -> Result<(), JsonRpcStdioError> {
        if !self.is_alive() {
            return Err(self.closed_error(format!("{} stdin writer closed", self.label)));
        }
        let bytes = encode_json_line(payload)?;
        let (ack_tx, ack_rx) = oneshot::channel();
        self.writer_tx
            .send(OutboundFrame {
                bytes,
                ack: Some(ack_tx),
            })
            .await
            .map_err(|_| self.closed_error(format!("{} stdin writer closed", self.label)))?;
        match ack_rx.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(JsonRpcStdioError::Io {
                message: err.to_string(),
            }),
            Err(_) => Err(self.closed_error(format!("{} stdin writer closed", self.label))),
        }
    }

    fn closed_error(&self, fallback_reason: String) -> JsonRpcStdioError {
        self.terminal_error()
            .unwrap_or(JsonRpcStdioError::TransportClosed {
                reason: fallback_reason,
            })
    }
}

fn encode_json_line(payload: &Value) -> Result<Vec<u8>, JsonRpcStdioError> {
    let mut bytes =
        serde_json::to_vec(payload).map_err(|err| JsonRpcStdioError::Serialization {
            message: err.to_string(),
        })?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn fail_transport(
    alive: &AtomicBool,
    writer_shutdown: &Notify,
    pending: &Mutex<PendingMap>,
    terminal_error: &Mutex<Option<JsonRpcStdioError>>,
    error: JsonRpcStdioError,
) {
    alive.store(false, Ordering::Release);
    {
        let mut slot = terminal_error.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(error.clone());
        }
    }
    writer_shutdown.notify_waiters();
    let drained: Vec<oneshot::Sender<Result<Value, JsonRpcStdioError>>> = {
        let mut map = pending.lock().unwrap_or_else(|e| e.into_inner());
        map.drain().map(|(_, tx)| tx).collect()
    };
    for tx in drained {
        let _ = tx.send(Err(error.clone()));
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_writer_loop<W>(
    mut writer: W,
    mut rx: mpsc::Receiver<OutboundFrame>,
    writer_shutdown: Arc<Notify>,
    alive: Arc<AtomicBool>,
    pending: Arc<Mutex<PendingMap>>,
    terminal_error: Arc<Mutex<Option<JsonRpcStdioError>>>,
    incoming_tx: mpsc::Sender<JsonRpcIncoming>,
    label: String,
) where
    W: AsyncWrite + Unpin + Send + 'static,
{
    loop {
        let next = tokio::select! {
            biased;
            _ = writer_shutdown.notified() => None,
            item = rx.recv() => item,
        };
        let Some(frame) = next else {
            break;
        };
        if !alive.load(Ordering::Acquire) {
            if let Some(ack) = frame.ack {
                let _ = ack.send(Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    format!("{label} stdin writer closed"),
                )));
            }
            break;
        }
        let write_outcome = tokio::select! {
            biased;
            _ = writer_shutdown.notified() => None,
            res = async {
                writer.write_all(&frame.bytes).await?;
                writer.flush().await
            } => Some(res),
        };
        let Some(write_res) = write_outcome else {
            if let Some(ack) = frame.ack {
                let _ = ack.send(Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    format!("{label} stdin writer closed"),
                )));
            }
            break;
        };
        match write_res {
            Ok(()) => {
                if let Some(ack) = frame.ack {
                    let _ = ack.send(Ok(()));
                }
            }
            Err(err) => {
                let reason = format!("{label} stdin write failed: {err}");
                if let Some(ack) = frame.ack {
                    let _ = ack.send(Err(err));
                }
                fail_transport(
                    &alive,
                    &writer_shutdown,
                    &pending,
                    &terminal_error,
                    JsonRpcStdioError::TransportClosed {
                        reason: reason.clone(),
                    },
                );
                let _ = incoming_tx.try_send(JsonRpcIncoming::Closed { reason });
                break;
            }
        }
    }

    drop(writer);
    rx.close();
    while let Some(frame) = rx.recv().await {
        if let Some(ack) = frame.ack {
            let _ = ack.send(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                format!("{label} stdin writer closed"),
            )));
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_reader_loop<R>(
    reader: R,
    max_line_bytes: usize,
    oversized_policy: OversizedLineBehavior,
    writer_shutdown: Arc<Notify>,
    alive: Arc<AtomicBool>,
    pending: Arc<Mutex<PendingMap>>,
    terminal_error: Arc<Mutex<Option<JsonRpcStdioError>>>,
    incoming_tx: mpsc::Sender<JsonRpcIncoming>,
    label: String,
) where
    R: AsyncRead + Unpin + Send + 'static,
{
    let mut reader = BufReader::new(reader);
    let mut line_buf = Vec::with_capacity(4096);
    let close_error: JsonRpcStdioError = loop {
        match read_bounded_line_bytes(&mut reader, max_line_bytes, oversized_policy, &mut line_buf)
            .await
        {
            Ok(BoundedBytesRead::Line) => {
                let parsed = {
                    let line = String::from_utf8_lossy(&line_buf);
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(match serde_json::from_str::<Value>(trimmed) {
                            Ok(msg) => Ok(msg),
                            Err(_) => Err(trimmed.to_string()),
                        })
                    }
                };
                maybe_shrink_scratch(&mut line_buf);
                let Some(parsed) = parsed else {
                    continue;
                };
                let mut msg = match parsed {
                    Ok(msg) => msg,
                    Err(non_json) => {
                        let _ = incoming_tx
                            .send(JsonRpcIncoming::NonJsonLine(non_json))
                            .await;
                        continue;
                    }
                };

                let has_id = msg.get("id").is_some_and(|v| !v.is_null());
                let method_name = msg.get("method").and_then(Value::as_str).map(str::to_owned);

                if has_id && method_name.is_none() {
                    let numeric_id = msg.get("id").and_then(|id_val| {
                        id_val
                            .as_u64()
                            .or_else(|| id_val.as_str().and_then(|s| s.parse::<u64>().ok()))
                    });
                    if let Some(id) = numeric_id {
                        let waiter = {
                            let mut map = pending.lock().unwrap_or_else(|e| e.into_inner());
                            map.remove(&id)
                        };
                        if let Some(tx) = waiter {
                            if let Some(err_val) = msg.get_mut("error").filter(|v| !v.is_null()) {
                                let code = err_val
                                    .get("code")
                                    .and_then(Value::as_i64)
                                    .unwrap_or(-32000);
                                let message = err_val
                                    .get("message")
                                    .and_then(Value::as_str)
                                    .or_else(|| err_val.as_str())
                                    .unwrap_or("JSON-RPC error")
                                    .to_string();
                                let data = err_val.get_mut("data").map(Value::take);
                                let _ = tx.send(Err(JsonRpcStdioError::Rpc {
                                    code,
                                    message,
                                    data,
                                }));
                            } else {
                                let result = msg
                                    .get_mut("result")
                                    .map(Value::take)
                                    .unwrap_or(Value::Null);
                                let _ = tx.send(Ok(result));
                            }
                            continue;
                        }
                    }
                    let _ = incoming_tx.send(JsonRpcIncoming::Unmatched(msg)).await;
                    continue;
                }

                if let Some(method) = method_name {
                    let params = msg
                        .as_object_mut()
                        .and_then(|obj| obj.remove("params"))
                        .unwrap_or(Value::Null);
                    if has_id {
                        let id = msg.get("id").cloned().unwrap_or(Value::Null);
                        let _ = incoming_tx
                            .send(JsonRpcIncoming::ServerRequest {
                                id,
                                method,
                                params,
                                raw: msg,
                            })
                            .await;
                    } else {
                        let _ = incoming_tx
                            .send(JsonRpcIncoming::Notification {
                                method,
                                params,
                                raw: msg,
                            })
                            .await;
                    }
                    continue;
                }

                let _ = incoming_tx.send(JsonRpcIncoming::Unmatched(msg)).await;
            }
            Ok(BoundedBytesRead::LineTooLong { limit_bytes }) => {
                tracing::warn!(
                    transport = %label,
                    limit_bytes,
                    policy = ?oversized_policy,
                    "JSON-RPC stdio line exceeded maximum byte limit"
                );
                let _ = incoming_tx
                    .send(JsonRpcIncoming::OversizedLine { limit_bytes })
                    .await;
                if oversized_policy == OversizedLineBehavior::FailFast {
                    break JsonRpcStdioError::LineTooLong { limit_bytes };
                }
            }
            Ok(BoundedBytesRead::Eof) => {
                break JsonRpcStdioError::TransportClosed {
                    reason: format!("{label} stdout reached EOF"),
                };
            }
            Err(err) => {
                break JsonRpcStdioError::TransportClosed {
                    reason: format!("{label} stdout read failed: {err}"),
                };
            }
        }
    };

    let reason = close_error.to_string();
    fail_transport(
        &alive,
        &writer_shutdown,
        &pending,
        &terminal_error,
        close_error,
    );
    let _ = incoming_tx.send(JsonRpcIncoming::Closed { reason }).await;
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    use super::*;

    #[tokio::test]
    async fn read_bounded_line_rejects_over_16mib_single_line_without_oom() {
        // Stream 16 MiB + 4 KiB without ANY newline — must fail fast with LineTooLong
        // instead of allocating unboundedly or waiting forever for '\n'.
        let (mut writer, reader) = tokio::io::duplex(64 * 1024);
        let producer = tokio::spawn(async move {
            let chunk = vec![b'A'; 64 * 1024];
            let chunks = (DEFAULT_MAX_LINE_BYTES / chunk.len()) + 2;
            for _ in 0..chunks {
                if writer.write_all(&chunk).await.is_err() {
                    break;
                }
            }
        });

        let mut buf_reader = BufReader::new(reader);
        let outcome = timeout(
            Duration::from_secs(5),
            read_bounded_line(&mut buf_reader, DEFAULT_MAX_LINE_BYTES),
        )
        .await
        .expect("bounded read must return promptly without waiting for newline")
        .expect("bounded read io result");

        assert_eq!(
            outcome,
            BoundedLineRead::LineTooLong {
                limit_bytes: DEFAULT_MAX_LINE_BYTES
            }
        );
        drop(buf_reader);
        let _ = producer.await;
    }

    #[tokio::test]
    async fn read_bounded_line_discarding_skips_oversized_line_and_reads_next() {
        let mut payload = Vec::new();
        payload.extend_from_slice(b"{\"ok\":1}\n");
        payload.extend(std::iter::repeat_n(b'x', 128));
        payload.push(b'\n');
        payload.extend_from_slice(b"{\"ok\":2}\n");

        let mut reader = BufReader::new(Cursor::new(payload));
        assert_eq!(
            read_bounded_line_discarding(&mut reader, 32).await.unwrap(),
            BoundedLineRead::Line("{\"ok\":1}".to_string())
        );
        assert_eq!(
            read_bounded_line_discarding(&mut reader, 32).await.unwrap(),
            BoundedLineRead::LineTooLong { limit_bytes: 32 }
        );
        assert_eq!(
            read_bounded_line_discarding(&mut reader, 32).await.unwrap(),
            BoundedLineRead::Line("{\"ok\":2}".to_string())
        );
        assert_eq!(
            read_bounded_line_discarding(&mut reader, 32).await.unwrap(),
            BoundedLineRead::Eof
        );
    }

    #[tokio::test]
    async fn transport_rejects_oversized_line_and_fails_pending_requests_with_line_too_long() {
        let (mut peer_stdout_tx, client_stdout_rx) = tokio::io::duplex(64 * 1024);
        let (client_stdin_tx, peer_stdin_rx) = tokio::io::duplex(64 * 1024);

        let (transport, mut incoming_rx) = JsonRpcStdioTransport::spawn(
            client_stdout_rx,
            client_stdin_tx,
            JsonRpcStdioConfig::default().with_label("oversized-test"),
        );

        let peer = tokio::spawn(async move {
            let mut stdin_reader = BufReader::new(peer_stdin_rx);
            let mut req_line = String::new();
            let _ = stdin_reader.read_line(&mut req_line).await;

            // Emit >16 MiB on a single line with NO newline.
            let chunk = vec![b'Z'; 64 * 1024];
            let chunks = (DEFAULT_MAX_LINE_BYTES / chunk.len()) + 4;
            for _ in 0..chunks {
                if peer_stdout_tx.write_all(&chunk).await.is_err() {
                    break;
                }
            }
        });

        let err = transport
            .request("slow/method", json!({}), Duration::from_secs(5))
            .await
            .expect_err("oversized stdout line must fail pending request");
        assert_eq!(
            err,
            JsonRpcStdioError::LineTooLong {
                limit_bytes: DEFAULT_MAX_LINE_BYTES
            }
        );
        assert!(!transport.is_alive());
        assert_eq!(
            transport.terminal_error(),
            Some(JsonRpcStdioError::LineTooLong {
                limit_bytes: DEFAULT_MAX_LINE_BYTES
            })
        );

        // Incoming stream surfaces OversizedLine followed by Closed.
        let mut saw_oversized = false;
        while let Some(ev) = incoming_rx.recv().await {
            if matches!(
                ev,
                JsonRpcIncoming::OversizedLine {
                    limit_bytes: DEFAULT_MAX_LINE_BYTES
                }
            ) {
                saw_oversized = true;
            }
            if matches!(ev, JsonRpcIncoming::Closed { .. }) {
                break;
            }
        }
        assert!(saw_oversized);
        let _ = peer.await;
    }

    #[tokio::test]
    async fn transport_supports_concurrent_out_of_order_request_id_responses() {
        let (mut peer_stdout_tx, client_stdout_rx) = tokio::io::duplex(64 * 1024);
        let (client_stdin_tx, peer_stdin_rx) = tokio::io::duplex(64 * 1024);

        let (transport, _incoming_rx) = JsonRpcStdioTransport::spawn(
            client_stdout_rx,
            client_stdin_tx,
            JsonRpcStdioConfig::default().with_label("ooo-test"),
        );

        let peer = tokio::spawn(async move {
            let mut reader = BufReader::new(peer_stdin_rx);
            let mut requests = Vec::new();
            for _ in 0..3 {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let parsed: Value = serde_json::from_str(line.trim()).unwrap();
                requests.push(parsed);
            }
            // Respond strictly in REVERSE order (3rd, 2nd, 1st) to prove out-of-order muxing.
            for req in requests.into_iter().rev() {
                let id = req["id"].clone();
                let method = req["method"].as_str().unwrap().to_string();
                let reply = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "echoMethod": method, "echoId": id }
                });
                let encoded = format!("{}\n", serde_json::to_string(&reply).unwrap());
                peer_stdout_tx.write_all(encoded.as_bytes()).await.unwrap();
                peer_stdout_tx.flush().await.unwrap();
            }
        });

        let t1 = Arc::clone(&transport);
        let t2 = Arc::clone(&transport);
        let t3 = Arc::clone(&transport);

        let (r1, r2, r3) = tokio::join!(
            t1.request("op/alpha", json!({}), Duration::from_secs(5)),
            t2.request("op/beta", json!({}), Duration::from_secs(5)),
            t3.request("op/gamma", json!({}), Duration::from_secs(5)),
        );

        assert_eq!(r1.unwrap()["echoMethod"], json!("op/alpha"));
        assert_eq!(r2.unwrap()["echoMethod"], json!("op/beta"));
        assert_eq!(r3.unwrap()["echoMethod"], json!("op/gamma"));
        assert_eq!(transport.inflight_count(), 0);

        peer.await.unwrap();
    }

    #[tokio::test]
    async fn transport_enforces_max_inflight_cap() {
        let (_peer_stdout_tx, client_stdout_rx) = tokio::io::duplex(1024);
        let (client_stdin_tx, mut peer_stdin_rx) = tokio::io::duplex(4096);
        // Drain stdin so writes succeed without blocking.
        let drainer = tokio::spawn(async move {
            let mut buf = [0u8; 256];
            while let Ok(n) = tokio::io::AsyncReadExt::read(&mut peer_stdin_rx, &mut buf).await {
                if n == 0 {
                    break;
                }
            }
        });

        let (transport, _rx) = JsonRpcStdioTransport::spawn(
            client_stdout_rx,
            client_stdin_tx,
            JsonRpcStdioConfig::default()
                .with_label("inflight-cap")
                .with_max_inflight_requests(2),
        );

        let t1 = Arc::clone(&transport);
        let t2 = Arc::clone(&transport);
        let f1 =
            tokio::spawn(async move { t1.request("m1", json!({}), Duration::from_secs(5)).await });
        let f2 =
            tokio::spawn(async move { t2.request("m2", json!({}), Duration::from_secs(5)).await });

        // Wait until both requests are registered in pending map.
        for _ in 0..50 {
            if transport.inflight_count() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(transport.inflight_count(), 2);

        let err = transport
            .request("m3", json!({}), Duration::from_secs(1))
            .await
            .expect_err("3rd concurrent request must hit max_inflight=2 cap");
        assert_eq!(err, JsonRpcStdioError::TooManyInflight { max_inflight: 2 });

        transport.close("done");
        assert!(f1.await.unwrap().is_err());
        assert!(f2.await.unwrap().is_err());
        drainer.abort();
    }
}
