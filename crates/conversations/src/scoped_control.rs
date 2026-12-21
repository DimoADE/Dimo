use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use agents::{AgentId, ConversationInputPayload};
use db::models::{conversation::DbConversationSummary, conversation_turn::ConversationTurnRecord};
use serde::Serialize;
use thiserror::Error;
use uuid::Uuid;

use crate::{
    ConversationContext, ConversationInputControl, ConversationInputSubmission,
    ConversationRelationControl, ConversationSessionService, SubmitConversationInput,
};

#[derive(Debug, Error)]
pub enum ScopedConversationControlError {
    #[error("invalid conversation id")]
    InvalidConversationId,
    #[error("invalid operation id")]
    InvalidOperationId,
    #[error("conversation is outside the companion scope")]
    OutOfScope,
    #[error("conversation has no configured agent")]
    MissingAgent,
    #[error("{0}")]
    Internal(String),
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedConversationWait {
    pub conversation_id: Uuid,
    pub ready: bool,
    pub timed_out: bool,
    pub last_sequence: i64,
    pub turn_id: Option<Uuid>,
    pub turn_status: Option<String>,
}

/// Capability-scoped facade used by the per-session companion. It deliberately
/// exposes only durable input and read-only wait; authority is derived from the
/// parent/descendant relation on every call rather than from a guessed UUID.
#[derive(Clone)]
pub struct ScopedConversationControl {
    context: ConversationContext,
}

impl ScopedConversationControl {
    pub fn new(context: ConversationContext) -> Self {
        Self { context }
    }

    pub fn delivery_context(&self) -> crate::collaboration::DeliveryContext {
        crate::collaboration::DeliveryContext {
            publisher: Some(self.context.event_publisher.clone()),
            dispatcher: Some(Arc::new(ServiceIdleDispatcher {
                context: self.context.clone(),
            })),
            interruptor: Some(Arc::new(ServiceTurnInterruptor {
                context: self.context.clone(),
            })),
            steerer: Some(Arc::new(ServiceTurnSteerer {
                context: self.context.clone(),
            })),
            input_edit_locks: Some(self.context.input_edit_locks.clone()),
            space_changed: None,
        }
    }

    pub async fn submit_text(
        &self,
        parent_conversation_id: Uuid,
        conversation_id: &str,
        operation_id: &str,
        text: &str,
    ) -> Result<ConversationInputSubmission, ScopedConversationControlError> {
        let conversation_id = Uuid::parse_str(conversation_id)
            .map_err(|_| ScopedConversationControlError::InvalidConversationId)?;
        let operation_id = Uuid::parse_str(operation_id)
            .map_err(|_| ScopedConversationControlError::InvalidOperationId)?;
        let summary = self
            .authorize(parent_conversation_id, conversation_id)
            .await?;
        let agent_id = summary
            .agent_id
            .ok_or(ScopedConversationControlError::MissingAgent)
            .and_then(|agent_id| {
                AgentId::parse(agent_id.as_ref())
                    .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))
            })?;
        let inputs = ConversationInputControl::with_publisher(
            self.context.deployment.db().pool.clone(),
            self.context.event_publisher.clone(),
        );
        let submitted = inputs
            .submit(SubmitConversationInput {
                conversation_id,
                operation_id,
                payload: ConversationInputPayload {
                    continuation_policy: None,
                    expected_binding_revision: None,
                    agent_id,
                    workspace_id: summary.workspace_id,
                    executor_profile_id: None,
                    text: text.to_string(),
                    display_text: None,
                    images: Vec::new(),
                    mode_override: None,
                    config_overrides: Vec::new(),
                    workflow_refs: Vec::new(),
                    file_refs: Vec::new(),
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: None,
                    provider_instance_id: None,
                    visibility: agents::ConversationInputVisibility::User,
                    internal_event_kind: None,
                },
                principal: serde_json::json!({
                    "kind": "companion",
                    "parentConversationId": parent_conversation_id,
                }),
            })
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let service = ConversationSessionService::new(self.context.clone());
        let dispatched = service
            .dispatch_next_queued_input(conversation_id)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let input = inputs
            .find(conversation_id, submitted.id)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let turn = match (dispatched, input.turn_id) {
            (Some(turn), Some(turn_id)) if turn.turn_id == turn_id => Some(turn),
            (_, Some(turn_id)) => service
                .turn_snapshot(turn_id)
                .await
                .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?,
            (_, None) => None,
        };
        Ok(ConversationInputSubmission { input, turn })
    }

    pub async fn wait(
        &self,
        parent_conversation_id: Uuid,
        conversation_id: &str,
        after_sequence: Option<i64>,
        wait_ms: Option<u64>,
    ) -> Result<ScopedConversationWait, ScopedConversationControlError> {
        let conversation_id = Uuid::parse_str(conversation_id)
            .map_err(|_| ScopedConversationControlError::InvalidConversationId)?;
        self.authorize(parent_conversation_id, conversation_id)
            .await?;
        // Subscribe before the first snapshot so an append landing in between
        // still wakes the next sleep.
        let wakes = if wait_ms.is_some() {
            self.context.event_publisher.subscribe_conversation_wakes()
        } else {
            None
        };
        wait_until_ready(conversation_id, wait_ms, wakes, WAKE_FALLBACK_POLL, || {
            self.wait_snapshot(conversation_id, after_sequence)
        })
        .await
    }

    /// Steer a turn that collaboration policy has already authorized.
    /// This never submits a queued input.
    pub async fn steer_authorized(
        &self,
        conversation_id: Uuid,
        operation_id: Uuid,
        expected_turn_id: Uuid,
        text: &str,
        principal: serde_json::Value,
    ) -> Result<crate::ConversationSteeringReceipt, crate::ConversationServiceError> {
        ConversationSessionService::new(self.context.clone())
            .steer(crate::ConversationSteerInput {
                conversation_id,
                operation_id,
                expected_turn_id,
                text: text.to_string(),
                display_text: None,
                images: Vec::new(),
                file_refs: Vec::new(),
                mode_override: None,
                config_overrides: Vec::new(),
                principal,
                promoted_input_id: None,
                promoted_input_expected_revision: None,
                allow_interrupt_restart: false,
            })
            .await
    }

    pub async fn cancel_turn(
        &self,
        parent_conversation_id: Uuid,
        conversation_id: &str,
        reason: Option<String>,
    ) -> Result<(), ScopedConversationControlError> {
        let conversation_id = Uuid::parse_str(conversation_id)
            .map_err(|_| ScopedConversationControlError::InvalidConversationId)?;
        self.authorize(parent_conversation_id, conversation_id)
            .await?;
        ConversationSessionService::new(self.context.clone())
            .cancel_turn(conversation_id, reason)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))
    }

    async fn wait_snapshot(
        &self,
        conversation_id: Uuid,
        after_sequence: Option<i64>,
    ) -> Result<ScopedConversationWait, ScopedConversationControlError> {
        let pool = &self.context.deployment.db().pool;
        let last_sequence = sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(MAX(sequence), 0) FROM conversation_events WHERE conversation_id = ?",
        )
        .bind(conversation_id)
        .fetch_one(pool)
        .await
        .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let turn = ConversationTurnRecord::latest_for_conversation(pool, conversation_id)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?;
        let turn_terminal = turn.as_ref().is_some_and(|turn| {
            !matches!(
                turn.status.as_str(),
                "pending" | "queued" | "running" | "blocked"
            )
        });
        let cursor_advanced = after_sequence.is_some_and(|cursor| last_sequence > cursor);
        Ok(ScopedConversationWait {
            conversation_id,
            ready: cursor_advanced || turn_terminal,
            timed_out: false,
            last_sequence,
            turn_id: turn.as_ref().map(|turn| turn.id),
            turn_status: turn.map(|turn| turn.status),
        })
    }

    async fn authorize(
        &self,
        parent_conversation_id: Uuid,
        conversation_id: Uuid,
    ) -> Result<DbConversationSummary, ScopedConversationControlError> {
        let pool = &self.context.deployment.db().pool;
        ConversationRelationControl::new(pool.clone())
            .companion_scope_target(parent_conversation_id, conversation_id)
            .await
            .map_err(|error| ScopedConversationControlError::Internal(error.to_string()))?
            .ok_or(ScopedConversationControlError::OutOfScope)
    }
}

/// Re-check interval while subscribed to publisher wakes. Only a safety net for
/// writes that bypass the publisher or wakes dropped by a lagged receiver.
const WAKE_FALLBACK_POLL: Duration = Duration::from_secs(1);
/// Re-check interval when the publisher offers no wake signal.
const UNSIGNALLED_POLL: Duration = Duration::from_millis(100);
const MAX_WAIT_MS: u64 = 60_000;

/// Snapshot until ready, sleeping between checks until `conversation_id` is woken,
/// the fallback interval elapses, or the deadline passes. `wait_ms: None` returns
/// the first snapshot; `Some(0)` waits without a deadline.
async fn wait_until_ready<F, Fut>(
    conversation_id: Uuid,
    wait_ms: Option<u64>,
    mut wakes: Option<tokio::sync::broadcast::Receiver<Uuid>>,
    fallback_poll: Duration,
    mut snapshot: F,
) -> Result<ScopedConversationWait, ScopedConversationControlError>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<ScopedConversationWait, ScopedConversationControlError>>,
{
    let deadline = wait_ms
        .filter(|value| *value > 0)
        .map(|value| Instant::now() + Duration::from_millis(value.min(MAX_WAIT_MS)));

    loop {
        let snapshot = snapshot().await?;
        if snapshot.ready || wait_ms.is_none() {
            return Ok(snapshot);
        }
        let now = Instant::now();
        if deadline.is_some_and(|deadline| now >= deadline) {
            return Ok(ScopedConversationWait {
                timed_out: true,
                ..snapshot
            });
        }
        let interval = if wakes.is_some() {
            fallback_poll
        } else {
            UNSIGNALLED_POLL
        };
        let nap = deadline.map_or(interval, |deadline| interval.min(deadline - now));
        let Some(receiver) = wakes.as_mut() else {
            tokio::time::sleep(nap).await;
            continue;
        };
        let woken = tokio::time::timeout(nap, async {
            loop {
                match receiver.recv().await {
                    Ok(id) if id == conversation_id => return true,
                    Ok(_) => {}
                    // Missed wakes may include ours: re-check now.
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
                }
            }
        })
        .await;
        if matches!(woken, Ok(false)) {
            // Publisher gone: fall back to plain polling.
            wakes = None;
        }
    }
}

struct ServiceIdleDispatcher {
    context: ConversationContext,
}

#[async_trait::async_trait]
impl crate::collaboration::IdleTurnDispatcher for ServiceIdleDispatcher {
    async fn start_if_idle(&self, conversation_id: Uuid) -> Result<Option<Uuid>, String> {
        match ConversationSessionService::new(self.context.clone())
            .dispatch_next_queued_input(conversation_id)
            .await
        {
            Ok(Some(turn)) => Ok(Some(turn.turn_id)),
            Ok(None) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Stops a turn the collaboration layer has already authorized. Authority comes
/// from same-group membership there, not from the companion relation, so this
/// deliberately bypasses `authorize`.
struct ServiceTurnInterruptor {
    context: ConversationContext,
}

#[async_trait::async_trait]
impl crate::collaboration::TurnInterruptor for ServiceTurnInterruptor {
    async fn interrupt_turn(
        &self,
        conversation_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), String> {
        ConversationSessionService::new(self.context.clone())
            .cancel_turn(conversation_id, reason)
            .await
            .map_err(|error| error.to_string())
    }
}

struct ServiceTurnSteerer {
    context: ConversationContext,
}

#[async_trait::async_trait]
impl crate::collaboration::TurnSteerer for ServiceTurnSteerer {
    async fn should_insert_user_messages(&self) -> bool {
        let config = self.context.deployment.config().read().await;
        config.effective_collaboration_message_send_mode()
            == services::services::config::MessageSendMode::Insert
    }

    async fn steer_turn(
        &self,
        request: crate::collaboration::CollaborationSteerRequest,
    ) -> Result<crate::collaboration::CollaborationSteerOutcome, String> {
        let receipt = ConversationSessionService::new(self.context.clone())
            .steer(crate::ConversationSteerInput {
                conversation_id: request.conversation_id,
                operation_id: request.operation_id,
                expected_turn_id: request.expected_turn_id,
                text: request.text,
                display_text: request.display_text,
                images: Vec::new(),
                file_refs: Vec::new(),
                mode_override: None,
                config_overrides: Vec::new(),
                principal: request.principal,
                promoted_input_id: request.promoted_input_id,
                promoted_input_expected_revision: request.promoted_input_expected_revision,
                allow_interrupt_restart: true,
            })
            .await
            .map_err(|error| error.to_string())?;
        if receipt.status == crate::ConversationSteeringStatus::Accepted {
            let delivery_mode = receipt
                .delivery_mode
                .unwrap_or(agents::ConversationSteeringDeliveryMode::InterruptRestart);
            let turn_id = match delivery_mode {
                agents::ConversationSteeringDeliveryMode::Native => Some(receipt.expected_turn_id),
                agents::ConversationSteeringDeliveryMode::InterruptRestart => {
                    receipt.restarted_turn_id
                }
            };
            Ok(crate::collaboration::CollaborationSteerOutcome {
                delivery_mode,
                turn_id,
            })
        } else {
            Err(receipt
                .message
                .unwrap_or_else(|| "steering was not accepted".to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

    use tokio::sync::broadcast;

    use super::*;

    fn snapshot_fn(
        conversation_id: Uuid,
        after_sequence: i64,
        sequence: Arc<AtomicI64>,
        calls: Arc<AtomicUsize>,
    ) -> impl FnMut() -> std::future::Ready<
        Result<ScopedConversationWait, ScopedConversationControlError>,
    > {
        move || {
            calls.fetch_add(1, Ordering::SeqCst);
            let last_sequence = sequence.load(Ordering::SeqCst);
            std::future::ready(Ok(ScopedConversationWait {
                conversation_id,
                ready: last_sequence > after_sequence,
                timed_out: false,
                last_sequence,
                turn_id: None,
                turn_status: Some("running".to_string()),
            }))
        }
    }

    #[tokio::test]
    async fn wait_wakes_promptly_on_conversation_signal_despite_long_fallback() {
        let conversation_id = Uuid::new_v4();
        let other_conversation_id = Uuid::new_v4();
        let sequence = Arc::new(AtomicI64::new(5));
        let calls = Arc::new(AtomicUsize::new(0));
        let (wake_tx, wake_rx) = broadcast::channel(16);

        let appender = {
            let sequence = sequence.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                // A wake for another conversation must not end the wait.
                let _ = wake_tx.send(other_conversation_id);
                tokio::time::sleep(Duration::from_millis(50)).await;
                sequence.store(6, Ordering::SeqCst);
                let _ = wake_tx.send(conversation_id);
                wake_tx
            })
        };

        let started = Instant::now();
        let result = wait_until_ready(
            conversation_id,
            Some(30_000),
            Some(wake_rx),
            Duration::from_secs(30),
            snapshot_fn(conversation_id, 5, sequence, calls.clone()),
        )
        .await
        .unwrap();
        let elapsed = started.elapsed();
        let _wake_tx = appender.await.unwrap();

        assert!(result.ready);
        assert!(!result.timed_out);
        assert_eq!(result.last_sequence, 6);
        assert!(elapsed < Duration::from_secs(5), "waited {elapsed:?}");
        // Initial snapshot plus one re-check for our wake; no busy polling.
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn wait_times_out_with_last_snapshot_when_nothing_happens() {
        let conversation_id = Uuid::new_v4();
        let (_wake_tx, wake_rx) = broadcast::channel::<Uuid>(16);
        let started = Instant::now();
        let result = wait_until_ready(
            conversation_id,
            Some(150),
            Some(wake_rx),
            Duration::from_secs(30),
            snapshot_fn(
                conversation_id,
                5,
                Arc::new(AtomicI64::new(5)),
                Arc::new(AtomicUsize::new(0)),
            ),
        )
        .await
        .unwrap();
        assert!(result.timed_out);
        assert!(!result.ready);
        assert_eq!(result.last_sequence, 5);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn wait_without_wait_ms_returns_first_snapshot() {
        let conversation_id = Uuid::new_v4();
        let calls = Arc::new(AtomicUsize::new(0));
        let result = wait_until_ready(
            conversation_id,
            None,
            None,
            WAKE_FALLBACK_POLL,
            snapshot_fn(conversation_id, 5, Arc::new(AtomicI64::new(5)), calls.clone()),
        )
        .await
        .unwrap();
        assert!(!result.ready);
        assert!(!result.timed_out);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn wait_polls_quickly_when_publisher_has_no_signal() {
        let conversation_id = Uuid::new_v4();
        let sequence = Arc::new(AtomicI64::new(5));
        let bump = {
            let sequence = sequence.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                sequence.store(7, Ordering::SeqCst);
            })
        };
        let started = Instant::now();
        let result = wait_until_ready(
            conversation_id,
            Some(5_000),
            None,
            Duration::from_secs(30),
            snapshot_fn(conversation_id, 5, sequence, Arc::new(AtomicUsize::new(0))),
        )
        .await
        .unwrap();
        bump.await.unwrap();
        assert!(result.ready);
        assert_eq!(result.last_sequence, 7);
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
