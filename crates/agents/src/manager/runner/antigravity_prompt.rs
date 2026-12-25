//! Antigravity-specific prompt recovery (stale model process recycle & poisoned
//! session invalidation) and concurrent `session/prompt` steering.

use super::*;
use crate::antigravity_recovery::{
    AntigravityFailureKind, classify_antigravity_failure, format_antigravity_failure_message,
};

impl AgentConnectionRunner {
    /// Inspects a failed Antigravity override or turn error and applies Orca-aligned
    /// recovery:
    /// - `StaleModel`: retires the stale `agy` process while preserving the saved
    ///   `external_session_id` so the next turn reopens the same thread in a fresh process.
    /// - `PoisonedSession`: emits `SessionInvalidated` so portable continuation starts
    ///   a clean thread carrying text history without the poisoned media/thought signature.
    ///
    /// Returns `Some(RunPromptOutcome::Closed)` when recovery handled the failure.
    pub(super) async fn maybe_handle_antigravity_recovery_failure(
        &self,
        session_id: AgentSessionId,
        prompt_id: AgentPromptId,
        raw_message: &str,
    ) -> Option<RunPromptOutcome> {
        if self.agent_kind() != Some(AgentKind::Antigravity) {
            return None;
        }
        let kind = classify_antigravity_failure(raw_message)?;
        let (code, invalidate_reason) = match &kind {
            AntigravityFailureKind::StaleModel { .. } => ("antigravity_stale_model", None),
            AntigravityFailureKind::PoisonedSession { reason, .. } => {
                ("antigravity_poisoned_session", Some(*reason))
            }
            AntigravityFailureKind::ProviderNotice { .. } => return None,
        };
        let message = format_antigravity_failure_message(&kind);
        self.session_map.write().await.remove(&session_id);
        self.session_controls.write().await.remove(&session_id);
        if let Some(reason) = invalidate_reason {
            self.emit(
                Some(session_id),
                Some(prompt_id),
                AgentEvent::SessionInvalidated {
                    reason: reason.to_string(),
                },
            );
        }
        self.emit_connection_status(
            AgentConnectionStatus::Failed,
            Some(message.clone()),
            Some(session_id),
        );
        self.emit(
            Some(session_id),
            Some(prompt_id),
            AgentEvent::Error {
                error: AgentErrorEvent {
                    message,
                    code: Some(code.to_string()),
                    raw: Some(serde_json::json!({
                        "detail": raw_message,
                        "recovery": code,
                    })),
                },
            },
        );
        *self.active_prompt.lock().await = None;
        Some(RunPromptOutcome::Closed)
    }

    /// Dispatches a concurrent `session/prompt` steer on `agy acp`, which yields
    /// the active turn without cancelling background subagents (`promptSteers: true`).
    pub(super) fn spawn_concurrent_prompt_steer(
        &self,
        conn: &ConnectionTo<Agent>,
        acp_session_id: String,
        steer_blocks: Vec<ContentBlock>,
        recorded_steer_blocks: Vec<ContentBlock>,
        result_tx: oneshot::Sender<AgentResult<AgentSteerReceipt>>,
    ) {
        let request = PromptRequest::new(SessionId::new(acp_session_id.clone()), steer_blocks);
        let response_fut = conn.send_request(request);
        let steer_runner = self.clone();
        tokio::spawn(async move {
            *steer_runner
                .last_activity
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Instant::now();
            steer_runner
                .record_steer(&acp_session_id, &recorded_steer_blocks)
                .await;
            let _ = result_tx.send(Ok(AgentSteerReceipt {
                outcome: AgentSteerOutcome::Injected,
                reason: None,
            }));
            if let Err(err) = response_fut.block_task().await {
                tracing::debug!(
                    acp_session_id = %acp_session_id,
                    %err,
                    "concurrent Antigravity steer prompt ended with error"
                );
            } else {
                *steer_runner
                    .last_activity
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Instant::now();
            }
        });
    }
}
