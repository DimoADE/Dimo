use std::{collections::VecDeque, sync::Arc};

use tokio::sync::mpsc;

use crate::{AgentEvent, AgentEventEnvelope};

pub trait RuntimeEventSink: Send + Sync + 'static {
    fn emit(&self, envelope: AgentEventEnvelope);
}

#[derive(Default)]
pub struct NoopEventSink;

impl RuntimeEventSink for NoopEventSink {
    fn emit(&self, _envelope: AgentEventEnvelope) {}
}

pub(super) const PERSIST_EVENT_CHANNEL_CAPACITY: usize = 8192;
pub(super) const SOFT_OVERFLOW_QUEUE_CAP: usize = 8_192;
pub(super) const HARD_OVERFLOW_QUEUE_CAP: usize = 32_768;

fn is_ephemeral_telemetry_event(event: &AgentEvent) -> bool {
    matches!(
        event,
        AgentEvent::RawAcpDiagnostic { .. }
            | AgentEvent::RequestActivity { .. }
            | AgentEvent::TerminalOutput { .. }
            | AgentEvent::ThoughtChunk { .. }
            | AgentEvent::Usage { .. }
    )
}

fn is_high_volume_delta_event(event: &AgentEvent) -> bool {
    matches!(
        event,
        AgentEvent::MessageChunk { .. } | AgentEvent::ToolCallUpdate { .. }
    )
}

#[derive(Default)]
pub(super) struct OverflowQueueState {
    pub(super) queue: VecDeque<AgentEventEnvelope>,
    pub(super) draining: bool,
    pub(super) dropped_ephemeral: u64,
}

pub(super) struct BoundedRuntimeEventSink {
    sender: mpsc::Sender<AgentEventEnvelope>,
    pub(super) overflow: Arc<std::sync::Mutex<OverflowQueueState>>,
    #[cfg(test)]
    pub(super) drain_task_spawns: Arc<std::sync::atomic::AtomicUsize>,
}

impl BoundedRuntimeEventSink {
    pub(super) fn new(sender: mpsc::Sender<AgentEventEnvelope>) -> Self {
        Self {
            sender,
            overflow: Arc::new(std::sync::Mutex::new(OverflowQueueState::default())),
            #[cfg(test)]
            drain_task_spawns: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    fn spawn_drain_worker(&self) {
        #[cfg(test)]
        self.drain_task_spawns
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

        let sender = self.sender.clone();
        let overflow = Arc::clone(&self.overflow);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                Self::drain_overflow_loop(sender, overflow).await;
            });
        } else {
            loop {
                let next = {
                    let mut guard = overflow.lock().expect("overflow queue lock poisoned");
                    let Some(front) = guard.queue.pop_front() else {
                        guard.draining = false;
                        break;
                    };
                    front
                };
                if sender.blocking_send(next).is_err() {
                    let mut guard = overflow.lock().expect("overflow queue lock poisoned");
                    guard.queue.clear();
                    guard.draining = false;
                    break;
                }
            }
        }
    }

    async fn drain_overflow_loop(
        sender: mpsc::Sender<AgentEventEnvelope>,
        overflow: Arc<std::sync::Mutex<OverflowQueueState>>,
    ) {
        loop {
            let next_to_await = {
                let mut guard = overflow.lock().expect("overflow queue lock poisoned");
                loop {
                    let Some(front) = guard.queue.pop_front() else {
                        guard.draining = false;
                        return;
                    };
                    match sender.try_send(front) {
                        Ok(()) => continue,
                        Err(mpsc::error::TrySendError::Closed(_)) => {
                            guard.queue.clear();
                            guard.draining = false;
                            return;
                        }
                        Err(mpsc::error::TrySendError::Full(front)) => {
                            break front;
                        }
                    }
                }
            };

            if sender.send(next_to_await).await.is_err() {
                let mut guard = overflow.lock().expect("overflow queue lock poisoned");
                guard.queue.clear();
                guard.draining = false;
                return;
            }
        }
    }
}

impl RuntimeEventSink for BoundedRuntimeEventSink {
    fn emit(&self, envelope: AgentEventEnvelope) {
        let should_spawn = {
            let mut guard = self.overflow.lock().expect("overflow queue lock poisoned");
            if !guard.draining && guard.queue.is_empty() {
                match self.sender.try_send(envelope) {
                    Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => false,
                    Err(mpsc::error::TrySendError::Full(envelope)) => {
                        guard.queue.push_back(envelope);
                        guard.draining = true;
                        true
                    }
                }
            } else {
                let len = guard.queue.len();
                let should_drop = (len >= SOFT_OVERFLOW_QUEUE_CAP
                    && is_ephemeral_telemetry_event(&envelope.event))
                    || (len >= HARD_OVERFLOW_QUEUE_CAP
                        && is_high_volume_delta_event(&envelope.event));
                if should_drop {
                    guard.dropped_ephemeral = guard.dropped_ephemeral.saturating_add(1);
                    if guard.dropped_ephemeral == 1 || guard.dropped_ephemeral.is_power_of_two() {
                        tracing::warn!(
                            queue_len = len,
                            dropped_ephemeral = guard.dropped_ephemeral,
                            "runtime event overflow queue saturated; shedding ephemeral telemetry event"
                        );
                    }
                } else {
                    guard.queue.push_back(envelope);
                }
                false
            }
        };

        if should_spawn {
            self.spawn_drain_worker();
        }
    }
}

/// A lossless persist path for Conversation events. The channel is bounded so a
/// fast Agent cannot grow Host RAM without bound; overflow events are queued into
/// a single-consumer FIFO drain worker rather than spawning blocking OS threads.
/// Live observers continue to use the bounded broadcast channel.
pub fn runtime_event_channel() -> (
    Arc<dyn RuntimeEventSink>,
    mpsc::Receiver<AgentEventEnvelope>,
) {
    let (sender, receiver) = mpsc::channel(PERSIST_EVENT_CHANNEL_CAPACITY);
    (Arc::new(BoundedRuntimeEventSink::new(sender)), receiver)
}
