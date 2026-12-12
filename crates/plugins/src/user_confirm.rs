use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

/// Default wait before an unanswered confirmation dialog is treated as a decline.
pub const DEFAULT_PLUGIN_CONFIRM_TIMEOUT_SECS: u64 = 120;
pub const MIN_PLUGIN_CONFIRM_TIMEOUT_SECS: u64 = 10;
pub const MAX_PLUGIN_CONFIRM_TIMEOUT_SECS: u64 = 180;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Optional explicit approval action offered on a `ui.confirm` card/dialog.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfirmOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

/// Snapshot of an in-flight `ui.confirm` prompt for UI hydration and live rendering.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPluginConfirm {
    pub request_id: String,
    pub plugin_id: String,
    pub plugin_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    pub title: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<PluginConfirmOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    pub timeout_secs: u64,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PluginConfirmAnswer {
    pub approved: bool,
    pub choice: Option<String>,
}

struct ParkedConfirm {
    snapshot: PendingPluginConfirm,
    sender: oneshot::Sender<PluginConfirmAnswer>,
}

/// Shared parking lot for generic `ui.confirm` prompts issued by plugins.
/// Desktop and headless Hosts share the same map so any connected UI surface
/// (in-conversation authorization card or fallback modal) can hydrate and answer
/// a prompt that a plugin Worker parked on.
#[derive(Default)]
pub struct PluginConfirmPrompts {
    waiting: Mutex<HashMap<String, ParkedConfirm>>,
}

impl PluginConfirmPrompts {
    pub fn park(&self, snapshot: PendingPluginConfirm) -> oneshot::Receiver<PluginConfirmAnswer> {
        let (tx, rx) = oneshot::channel();
        let request_id = snapshot.request_id.clone();
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                request_id,
                ParkedConfirm {
                    snapshot,
                    sender: tx,
                },
            );
        rx
    }

    pub fn answer(
        &self,
        request_id: &str,
        approved: bool,
        choice: Option<String>,
    ) -> Option<PendingPluginConfirm> {
        let parked = self
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(request_id)?;
        let snapshot = parked.snapshot;
        if parked
            .sender
            .send(PluginConfirmAnswer { approved, choice })
            .is_ok()
        {
            Some(snapshot)
        } else {
            None
        }
    }

    pub fn abandon(&self, request_id: &str) -> Option<PendingPluginConfirm> {
        self.waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(request_id)
            .map(|parked| parked.snapshot)
    }

    pub fn list_pending(&self, conversation_id: Option<&str>) -> Vec<PendingPluginConfirm> {
        let now = now_ms();
        let filter = conversation_id
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let mut items: Vec<PendingPluginConfirm> = self
            .waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|parked| parked.snapshot.expires_at_ms > now)
            .filter(|parked| match filter {
                Some(target) => parked.snapshot.conversation_id.as_deref() == Some(target),
                None => true,
            })
            .map(|parked| parked.snapshot.clone())
            .collect();
        items.sort_by_key(|item| item.created_at_ms);
        items
    }
}

/// Generic user confirmation request submitted by a plugin via `host.call("ui", "confirm", ...)`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfirmRequest {
    pub title: String,
    pub description: String,
    /// Optional calling conversation ID so the Host UI can display the prompt
    /// directly inside the active conversation instead of a detached global modal.
    #[serde(default)]
    pub conversation_id: Option<String>,
    /// Optional structured detail lines shown in a highlighted info box.
    #[serde(default)]
    pub detail: Option<String>,
    /// Plugin-supplied justification rendered as plain untrusted text.
    #[serde(default)]
    pub reason: Option<String>,
    /// Optional custom label for the approve button.
    #[serde(default)]
    pub confirm_label: Option<String>,
    /// Optional custom label for the cancel/deny button.
    #[serde(default)]
    pub cancel_label: Option<String>,
    /// Optional explicit approval choices (e.g. `read` vs `control`).
    #[serde(default)]
    pub options: Vec<PluginConfirmOption>,
    /// Optional structured preview metadata rendered by the UI card.
    #[serde(default)]
    pub metadata: Option<Value>,
    /// Optional timeout in seconds (clamped to 10..=180; defaults to 120).
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

impl PluginConfirmRequest {
    pub fn effective_timeout(&self) -> Duration {
        let secs = self
            .timeout_secs
            .unwrap_or(DEFAULT_PLUGIN_CONFIRM_TIMEOUT_SECS)
            .clamp(
                MIN_PLUGIN_CONFIRM_TIMEOUT_SECS,
                MAX_PLUGIN_CONFIRM_TIMEOUT_SECS,
            );
        Duration::from_secs(secs)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConfirmOutcome {
    pub approved: bool,
    pub timed_out: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct PluginConfirmError {
    pub code: &'static str,
    pub message: String,
}

impl PluginConfirmError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new("ui_confirm_unavailable", message)
    }
}

#[async_trait]
pub trait PluginConfirmHost: Send + Sync {
    async fn confirm(
        &self,
        plugin_id: &str,
        request: PluginConfirmRequest,
    ) -> Result<PluginConfirmOutcome, PluginConfirmError>;
}

/// Safe default when a Host has no interactive confirmation UI wired.
pub struct UnavailablePluginConfirmHost;

#[async_trait]
impl PluginConfirmHost for UnavailablePluginConfirmHost {
    async fn confirm(
        &self,
        _plugin_id: &str,
        _request: PluginConfirmRequest,
    ) -> Result<PluginConfirmOutcome, PluginConfirmError> {
        Err(PluginConfirmError::unavailable(
            "User confirmation UI is not available on this Host",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot(request_id: &str, conversation_id: Option<&str>) -> PendingPluginConfirm {
        let now = now_ms();
        PendingPluginConfirm {
            request_id: request_id.into(),
            plugin_id: "sample.plugin".into(),
            plugin_name: "Sample".into(),
            conversation_id: conversation_id.map(str::to_owned),
            title: "Allow?".into(),
            description: "Confirm action".into(),
            detail: None,
            reason: None,
            confirm_label: None,
            cancel_label: None,
            options: Vec::new(),
            metadata: None,
            timeout_secs: 60,
            created_at_ms: now,
            expires_at_ms: now + 60_000,
        }
    }

    #[tokio::test]
    async fn prompts_park_list_answer_with_choice_and_abandon() {
        let prompts = PluginConfirmPrompts::default();
        let rx1 = prompts.park(sample_snapshot("req-1", Some("conv-a")));
        let rx2 = prompts.park(sample_snapshot("req-2", Some("conv-b")));

        assert_eq!(prompts.list_pending(None).len(), 2);
        assert_eq!(prompts.list_pending(Some("conv-a")).len(), 1);
        assert_eq!(prompts.list_pending(Some("conv-a"))[0].request_id, "req-1");

        let resolved = prompts
            .answer("req-1", true, Some("read".into()))
            .expect("req-1 resolved");
        assert_eq!(resolved.conversation_id.as_deref(), Some("conv-a"));
        assert!(prompts.answer("req-1", false, None).is_none());
        assert_eq!(
            rx1.await,
            Ok(PluginConfirmAnswer {
                approved: true,
                choice: Some("read".into()),
            })
        );

        assert!(prompts.abandon("req-2").is_some());
        assert!(prompts.answer("req-2", true, None).is_none());
        assert!(rx2.await.is_err());
        assert!(prompts.list_pending(None).is_empty());
    }

    #[test]
    fn request_clamps_timeout_within_bounds() {
        let low = PluginConfirmRequest {
            timeout_secs: Some(1),
            ..Default::default()
        };
        assert_eq!(
            low.effective_timeout(),
            Duration::from_secs(MIN_PLUGIN_CONFIRM_TIMEOUT_SECS)
        );
        let high = PluginConfirmRequest {
            timeout_secs: Some(9999),
            ..Default::default()
        };
        assert_eq!(
            high.effective_timeout(),
            Duration::from_secs(MAX_PLUGIN_CONFIRM_TIMEOUT_SECS)
        );
        let default = PluginConfirmRequest::default();
        assert_eq!(
            default.effective_timeout(),
            Duration::from_secs(DEFAULT_PLUGIN_CONFIRM_TIMEOUT_SECS)
        );
    }
}
