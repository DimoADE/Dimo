//! Per-lane serial async turn queue for Bot Coordinator DM conversations and GroupSpace sessions.
//!
//! Guarantees that only one queued turn dispatches per lane at a time, enforces priority ordering
//! (`UserMessage > InteractiveCardWake > WorkerSettled > ScheduledAutomation`), coalesces rapid
//! duplicate internal wakes sharing the same `coalesce_key`, protects lanes with a watchdog
//! timeout, and surfaces dispatch errors via a failure callback (`BotHostEvent::InternalWakeFailed`).

use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant},
};

use api_types::bot_v2::BotInteractionOrigin;
use tokio::sync::oneshot;
use uuid::Uuid;

/// Default watchdog timeout guarding a single queued turn dispatch call.
pub const DEFAULT_TURN_DISPATCH_WATCHDOG: Duration = Duration::from_secs(120);

/// Partition key ensuring strict serial turn dispatch per Bot DM or GroupSpace session.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TurnLaneKey {
    BotDm(String),
    GroupSession {
        group_id: String,
        session_id: String,
    },
}

impl TurnLaneKey {
    pub fn from_origin(origin: &BotInteractionOrigin) -> Self {
        if let Some(group_id) = origin.effective_group_id() {
            return Self::GroupSession {
                group_id: group_id.to_string(),
                session_id: origin
                    .group_session_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("primary")
                    .to_string(),
            };
        }
        Self::BotDm(origin.bot_id.clone())
    }
}

/// Dispatch priority within a single lane (`UserMessage` > `InteractiveCardWake` > `WorkerSettled` > `ScheduledAutomation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TurnPriority {
    ScheduledAutomation = 0,
    WorkerSettled = 1,
    InteractiveCardWake = 2,
    UserMessage = 3,
}

/// Distinguishes visible user messages from silent protocol-level internal event wakes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuedTurnKind {
    UserMessage,
    InternalEvent,
}

/// Error returned by a queued turn dispatcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotTurnDispatchError {
    pub reason: String,
    pub retryable: bool,
}

impl BotTurnDispatchError {
    pub fn retryable(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            retryable: true,
        }
    }

    pub fn non_retryable(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            retryable: false,
        }
    }
}

/// Payload describing one turn waiting to execute on a [`TurnLaneKey`].
#[derive(Debug, Clone)]
pub struct QueuedBotTurn {
    pub id: Uuid,
    pub lane: TurnLaneKey,
    pub priority: TurnPriority,
    pub kind: QueuedTurnKind,
    pub coalesce_key: Option<String>,
    pub origin: BotInteractionOrigin,
    pub event_kind: String,
    pub prompt: String,
    pub principal_source: String,
    pub enqueued_at: Instant,
}

impl QueuedBotTurn {
    pub fn internal_event(
        origin: BotInteractionOrigin,
        priority: TurnPriority,
        coalesce_key: Option<String>,
        event_kind: impl Into<String>,
        prompt: impl Into<String>,
        principal_source: impl Into<String>,
    ) -> Self {
        let lane = TurnLaneKey::from_origin(&origin);
        Self {
            id: Uuid::new_v4(),
            lane,
            priority,
            kind: QueuedTurnKind::InternalEvent,
            coalesce_key,
            origin,
            event_kind: event_kind.into(),
            prompt: prompt.into(),
            principal_source: principal_source.into(),
            enqueued_at: Instant::now(),
        }
    }
}

pub type TurnDispatchFuture =
    Pin<Box<dyn Future<Output = Result<(), BotTurnDispatchError>> + Send>>;
pub type TurnDispatchFn = Arc<dyn Fn(QueuedBotTurn) -> TurnDispatchFuture + Send + Sync>;
pub type WakeFailedFn = Arc<dyn Fn(&QueuedBotTurn, &BotTurnDispatchError) + Send + Sync>;

struct QueueEntry {
    turn: QueuedBotTurn,
    waiters: Vec<oneshot::Sender<Result<(), BotTurnDispatchError>>>,
}

struct LaneState {
    pending: VecDeque<QueueEntry>,
    running: bool,
}

impl LaneState {
    fn new() -> Self {
        Self {
            pending: VecDeque::new(),
            running: false,
        }
    }

    fn enqueue(
        &mut self,
        turn: QueuedBotTurn,
        waiter: Option<oneshot::Sender<Result<(), BotTurnDispatchError>>>,
    ) {
        if let Some(ref key) = turn.coalesce_key
            && let Some(existing) = self
                .pending
                .iter_mut()
                .find(|entry| entry.turn.coalesce_key.as_deref() == Some(key.as_str()))
        {
            existing.turn.priority = existing.turn.priority.max(turn.priority);
            existing.turn.kind = turn.kind;
            existing.turn.origin = turn.origin;
            existing.turn.event_kind = turn.event_kind;
            existing.turn.prompt = turn.prompt;
            existing.turn.principal_source = turn.principal_source;
            existing.turn.enqueued_at = turn.enqueued_at;
            if let Some(tx) = waiter {
                existing.waiters.push(tx);
            }
            return;
        }
        let mut waiters = Vec::new();
        if let Some(tx) = waiter {
            waiters.push(tx);
        }
        self.pending.push_back(QueueEntry { turn, waiters });
    }

    fn pop_highest_priority(&mut self) -> Option<QueueEntry> {
        if self.pending.is_empty() {
            return None;
        }
        let mut best_idx = 0usize;
        for (idx, entry) in self.pending.iter().enumerate().skip(1) {
            if entry.turn.priority > self.pending[best_idx].turn.priority {
                best_idx = idx;
            }
        }
        self.pending.remove(best_idx)
    }
}

struct QueueInner {
    lanes: Mutex<HashMap<TurnLaneKey, LaneState>>,
    dispatch_fn: Mutex<Option<TurnDispatchFn>>,
    wake_failed_fn: Mutex<Option<WakeFailedFn>>,
    watchdog_timeout: Duration,
}

#[derive(Clone)]
enum QueueInnerRef {
    Strong(Arc<QueueInner>),
    Weak(Weak<QueueInner>),
}

impl QueueInnerRef {
    fn upgrade(&self) -> Option<Arc<QueueInner>> {
        match self {
            Self::Strong(arc) => Some(arc.clone()),
            Self::Weak(weak) => weak.upgrade(),
        }
    }
}

/// Process-local per-lane serial turn scheduler attached to [`crate::BotRuntime`].
#[derive(Clone)]
pub struct BotTurnQueue {
    inner: QueueInnerRef,
}

impl Default for BotTurnQueue {
    fn default() -> Self {
        Self::new(DEFAULT_TURN_DISPATCH_WATCHDOG)
    }
}

impl BotTurnQueue {
    pub fn new(watchdog_timeout: Duration) -> Self {
        Self {
            inner: QueueInnerRef::Strong(Arc::new(QueueInner {
                lanes: Mutex::new(HashMap::new()),
                dispatch_fn: Mutex::new(None),
                wake_failed_fn: Mutex::new(None),
                watchdog_timeout,
            })),
        }
    }

    /// Returns a weak-backed handle for hook closures owned by this queue, breaking `Arc` cycles.
    pub fn downgrade(&self) -> Self {
        let weak = match &self.inner {
            QueueInnerRef::Strong(arc) => Arc::downgrade(arc),
            QueueInnerRef::Weak(weak) => weak.clone(),
        };
        Self {
            inner: QueueInnerRef::Weak(weak),
        }
    }

    /// Attaches the concrete dispatch and failure callbacks once `BotRuntime` is constructed.
    pub fn attach_handlers(&self, dispatch_fn: TurnDispatchFn, wake_failed_fn: WakeFailedFn) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        *inner.dispatch_fn.lock().unwrap_or_else(|e| e.into_inner()) = Some(dispatch_fn);
        *inner
            .wake_failed_fn
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(wake_failed_fn);
    }

    /// Enqueues a turn onto its lane without blocking the caller.
    pub fn enqueue(&self, turn: QueuedBotTurn) {
        self.enqueue_internal(turn, None);
    }

    /// Enqueues a turn onto its lane and awaits completion of its serialized dispatch.
    pub async fn enqueue_and_wait(&self, turn: QueuedBotTurn) -> Result<(), BotTurnDispatchError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue_internal(turn, Some(tx));
        rx.await.unwrap_or_else(|_| {
            Err(BotTurnDispatchError::retryable(
                "turn queue lane worker exited before reporting completion",
            ))
        })
    }

    fn enqueue_internal(
        &self,
        turn: QueuedBotTurn,
        waiter: Option<oneshot::Sender<Result<(), BotTurnDispatchError>>>,
    ) {
        let Some(inner) = self.inner.upgrade() else {
            if let Some(tx) = waiter {
                let _ = tx.send(Err(BotTurnDispatchError::non_retryable(
                    "bot turn queue has been dropped",
                )));
            }
            return;
        };
        let lane_key = turn.lane.clone();
        let should_spawn = {
            let mut lanes = inner.lanes.lock().unwrap_or_else(|e| e.into_inner());
            let state = lanes.entry(lane_key.clone()).or_insert_with(LaneState::new);
            state.enqueue(turn, waiter);
            if state.running {
                false
            } else {
                state.running = true;
                true
            }
        };

        if should_spawn {
            tokio::spawn(async move {
                drain_lane(inner, lane_key).await;
            });
        }
    }
}

/// Ensures a lane never wedges permanently if its worker task panics or is aborted mid-dispatch.
struct LaneRunGuard {
    inner: Arc<QueueInner>,
    lane_key: TurnLaneKey,
    disarmed: bool,
}

impl Drop for LaneRunGuard {
    fn drop(&mut self) {
        if self.disarmed {
            return;
        }
        let respawn = {
            let mut lanes = self.inner.lanes.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = lanes.get_mut(&self.lane_key) {
                if state.pending.is_empty() {
                    lanes.remove(&self.lane_key);
                    false
                } else {
                    // Keep `running = true` and hand off to a fresh drain task.
                    true
                }
            } else {
                false
            }
        };
        if respawn {
            let inner = self.inner.clone();
            let lane_key = self.lane_key.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    drain_lane(inner, lane_key).await;
                });
            } else {
                let mut lanes = self.inner.lanes.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(state) = lanes.get_mut(&self.lane_key) {
                    state.running = false;
                }
            }
        }
    }
}

async fn drain_lane(inner: Arc<QueueInner>, lane_key: TurnLaneKey) {
    let mut guard = LaneRunGuard {
        inner: inner.clone(),
        lane_key: lane_key.clone(),
        disarmed: false,
    };
    loop {
        let next_entry = {
            let mut lanes = inner.lanes.lock().unwrap_or_else(|e| e.into_inner());
            let Some(state) = lanes.get_mut(&lane_key) else {
                guard.disarmed = true;
                return;
            };
            match state.pop_highest_priority() {
                Some(entry) => entry,
                None => {
                    lanes.remove(&lane_key);
                    guard.disarmed = true;
                    return;
                }
            }
        };

        let dispatch_fn = inner
            .dispatch_fn
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let wake_failed_fn = inner
            .wake_failed_fn
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        let turn_snapshot = next_entry.turn.clone();
        let result = match dispatch_fn {
            Some(dispatch) => {
                match tokio::time::timeout(inner.watchdog_timeout, dispatch(next_entry.turn)).await
                {
                    Ok(res) => res,
                    Err(_) => Err(BotTurnDispatchError::retryable(format!(
                        "internal wake `{}` timed out after {}s",
                        turn_snapshot.event_kind,
                        inner.watchdog_timeout.as_secs()
                    ))),
                }
            }
            None => Err(BotTurnDispatchError::retryable(
                "bot turn queue dispatcher is not attached",
            )),
        };

        if let Err(ref err) = result {
            tracing::warn!(
                bot_id = %turn_snapshot.origin.bot_id,
                group_id = ?turn_snapshot.origin.group_id,
                event_kind = %turn_snapshot.event_kind,
                reason = %err.reason,
                retryable = err.retryable,
                "queued bot turn dispatch failed"
            );
            if let Some(on_failed) = wake_failed_fn {
                on_failed(&turn_snapshot, err);
            }
        }

        for tx in next_entry.waiters {
            let _ = tx.send(result.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn serializes_concurrent_enqueues_coalesces_duplicates_and_respects_priority() {
        let queue = BotTurnQueue::new(Duration::from_secs(5));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let executed: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let first_started = Arc::new(tokio::sync::Notify::new());
        let release_first = Arc::new(tokio::sync::Notify::new());

        let in_flight_cb = in_flight.clone();
        let max_in_flight_cb = max_in_flight.clone();
        let executed_cb = executed.clone();
        let first_started_cb = first_started.clone();
        let release_first_cb = release_first.clone();
        queue.attach_handlers(
            Arc::new(move |turn: QueuedBotTurn| {
                let in_flight = in_flight_cb.clone();
                let max_in_flight = max_in_flight_cb.clone();
                let executed = executed_cb.clone();
                let first_started = first_started_cb.clone();
                let release_first = release_first_cb.clone();
                Box::pin(async move {
                    let active = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    max_in_flight.fetch_max(active, Ordering::SeqCst);
                    if turn.prompt == "first-running" {
                        first_started.notify_one();
                        release_first.notified().await;
                    } else {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    executed.lock().unwrap().push(turn.prompt.clone());
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
            }),
            Arc::new(|_, _| {}),
        );

        let conv_id = Uuid::new_v4().to_string();
        let origin = BotInteractionOrigin::bot_dm("bot_1", Some(conv_id));

        // Spawn Turn 1 and wait until it is actively running on the lane.
        let q1 = queue.clone();
        let o1 = origin.clone();
        let h1 = tokio::spawn(async move {
            q1.enqueue_and_wait(QueuedBotTurn::internal_event(
                o1,
                TurnPriority::ScheduledAutomation,
                None,
                "pulse",
                "first-running",
                "test",
            ))
            .await
        });
        first_started.notified().await;

        // While Turn 1 is actively running, enqueue 4 more turns:
        // - low priority automation
        // - two coalesced google_setup wakes (should merge to latest!)
        // - mid priority worker settlement
        let q2 = queue.clone();
        let o2 = origin.clone();
        let h2 = tokio::spawn(async move {
            q2.enqueue_and_wait(QueuedBotTurn::internal_event(
                o2,
                TurnPriority::ScheduledAutomation,
                None,
                "pulse",
                "low-priority",
                "test",
            ))
            .await
        });
        let q3a = queue.clone();
        let o3a = origin.clone();
        let h3a = tokio::spawn(async move {
            q3a.enqueue_and_wait(QueuedBotTurn::internal_event(
                o3a,
                TurnPriority::InteractiveCardWake,
                Some("google_setup:bot_1".to_string()),
                "google_setup_wake",
                "google-stale",
                "test",
            ))
            .await
        });
        tokio::task::yield_now().await;
        let q3b = queue.clone();
        let o3b = origin.clone();
        let h3b = tokio::spawn(async move {
            q3b.enqueue_and_wait(QueuedBotTurn::internal_event(
                o3b,
                TurnPriority::InteractiveCardWake,
                Some("google_setup:bot_1".to_string()),
                "google_setup_wake",
                "google-latest",
                "test",
            ))
            .await
        });
        let q4 = queue.clone();
        let o4 = origin.clone();
        let h4 = tokio::spawn(async move {
            q4.enqueue_and_wait(QueuedBotTurn::internal_event(
                o4,
                TurnPriority::WorkerSettled,
                None,
                "worker_settled",
                "worker-mid",
                "test",
            ))
            .await
        });
        // Give spawned tasks a moment to enqueue while Turn 1 holds the lane.
        tokio::time::sleep(Duration::from_millis(20)).await;
        release_first.notify_one();

        let (r1, r2, r3a, r3b, r4) = tokio::join!(h1, h2, h3a, h3b, h4);
        assert!(r1.unwrap().is_ok());
        assert!(r2.unwrap().is_ok());
        assert!(r3a.unwrap().is_ok());
        assert!(r3b.unwrap().is_ok());
        assert!(r4.unwrap().is_ok());
        assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);
        assert_eq!(
            *executed.lock().unwrap(),
            vec![
                "first-running".to_string(),
                "google-latest".to_string(),
                "worker-mid".to_string(),
                "low-priority".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn emits_failure_callback_on_dispatch_error_and_watchdog_timeout() {
        let queue = BotTurnQueue::new(Duration::from_millis(40));
        let failures: Arc<Mutex<Vec<(String, String, bool)>>> = Arc::new(Mutex::new(Vec::new()));
        let failures_cb = failures.clone();

        queue.attach_handlers(
            Arc::new(|turn: QueuedBotTurn| {
                Box::pin(async move {
                    if turn.event_kind == "slow_hang" {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        Ok(())
                    } else {
                        Err(BotTurnDispatchError::retryable("agent offline"))
                    }
                })
            }),
            Arc::new(move |turn, err| {
                failures_cb.lock().unwrap().push((
                    turn.event_kind.clone(),
                    err.reason.clone(),
                    err.retryable,
                ));
            }),
        );

        let origin = BotInteractionOrigin::group_chat("bot_1", "grp_1", None, None);
        let err1 = queue
            .enqueue_and_wait(QueuedBotTurn::internal_event(
                origin.clone(),
                TurnPriority::InteractiveCardWake,
                None,
                "needs_you_resolved",
                "wake",
                "test",
            ))
            .await
            .expect_err("expected dispatch failure");
        assert_eq!(err1.reason, "agent offline");

        let err2 = queue
            .enqueue_and_wait(QueuedBotTurn::internal_event(
                origin,
                TurnPriority::InteractiveCardWake,
                None,
                "slow_hang",
                "wake",
                "test",
            ))
            .await
            .expect_err("expected watchdog timeout");
        assert!(err2.reason.contains("timed out"));
        assert!(err2.retryable);

        let recorded = failures.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[0].0, "needs_you_resolved");
        assert_eq!(recorded[1].0, "slow_hang");
    }

    #[tokio::test]
    async fn recovers_lane_after_dispatch_panic_and_unifies_dm_lane_keys() {
        let with_conv = BotInteractionOrigin::bot_dm("bot_1", Some(Uuid::new_v4().to_string()));
        let without_conv = BotInteractionOrigin::bot_dm("bot_1", None);
        assert_eq!(
            TurnLaneKey::from_origin(&with_conv),
            TurnLaneKey::from_origin(&without_conv)
        );

        let queue = BotTurnQueue::new(Duration::from_secs(2));
        queue.attach_handlers(
            Arc::new(|turn: QueuedBotTurn| {
                Box::pin(async move {
                    if turn.prompt == "boom" {
                        panic!("simulated dispatch panic");
                    }
                    Ok(())
                })
            }),
            Arc::new(|_, _| {}),
        );

        let first = queue
            .enqueue_and_wait(QueuedBotTurn::internal_event(
                with_conv,
                TurnPriority::InteractiveCardWake,
                None,
                "panic_case",
                "boom",
                "test",
            ))
            .await;
        assert!(first.is_err());

        let second = queue
            .enqueue_and_wait(QueuedBotTurn::internal_event(
                without_conv,
                TurnPriority::InteractiveCardWake,
                None,
                "after_panic",
                "ok",
                "test",
            ))
            .await;
        assert!(second.is_ok(), "lane must recover cleanly after panic");
    }
}
