use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use plugins::{
    PendingPluginConfirm, PluginConfirmError, PluginConfirmHost, PluginConfirmOutcome,
    PluginConfirmPrompts, PluginConfirmRequest, PluginControlPlane,
};
use serde_json::json;
use uuid::Uuid;

use super::events::HostEventBus;

pub const PLUGIN_CONFIRM_REQUEST_CHANNEL: &str = "plugin-confirm-request";
pub const PLUGIN_CONFIRM_RESOLVED_CHANNEL: &str = "plugin-confirm-resolved";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Generic Host-side interactive user confirmation prompt for plugins (`ui.confirm`).
///
/// Emits `plugin-confirm-request` on `HostEventBus` and parks until the UI
/// resolves the request via `plugin_resolve_confirm` or the request times out.
#[derive(Clone)]
pub struct HostPluginConfirmHost {
    events: Arc<HostEventBus>,
    prompts: Arc<PluginConfirmPrompts>,
    plugins: Arc<PluginControlPlane>,
}

impl HostPluginConfirmHost {
    pub fn new(
        events: Arc<HostEventBus>,
        prompts: Arc<PluginConfirmPrompts>,
        plugins: Arc<PluginControlPlane>,
    ) -> Self {
        Self {
            events,
            prompts,
            plugins,
        }
    }

    #[cfg(test)]
    pub fn resolve(&self, request_id: &str, approved: bool, choice: Option<String>) -> bool {
        if let Some(snapshot) = self.prompts.answer(request_id, approved, choice.clone()) {
            self.events.emit(
                PLUGIN_CONFIRM_RESOLVED_CHANNEL,
                json!({
                    "requestId": snapshot.request_id,
                    "pluginId": snapshot.plugin_id,
                    "conversationId": snapshot.conversation_id,
                    "approved": approved,
                    "choice": choice,
                    "timedOut": false,
                }),
            );
            true
        } else {
            false
        }
    }
}

#[async_trait]
impl PluginConfirmHost for HostPluginConfirmHost {
    async fn confirm(
        &self,
        plugin_id: &str,
        request: PluginConfirmRequest,
    ) -> Result<PluginConfirmOutcome, PluginConfirmError> {
        let plugin_name = self
            .plugins
            .installed_plugin_name(plugin_id)
            .await
            .unwrap_or_else(|| plugin_id.to_owned());
        let request_id = Uuid::new_v4().to_string();
        let timeout = request.effective_timeout();
        let created_at_ms = now_ms();
        let expires_at_ms =
            created_at_ms.saturating_add(i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX));
        let conversation_id = request
            .conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned);

        let snapshot = PendingPluginConfirm {
            request_id: request_id.clone(),
            plugin_id: plugin_id.to_owned(),
            plugin_name,
            conversation_id: conversation_id.clone(),
            title: request.title,
            description: request.description,
            detail: request.detail,
            reason: request.reason,
            confirm_label: request.confirm_label,
            cancel_label: request.cancel_label,
            options: request.options,
            metadata: request.metadata,
            timeout_secs: timeout.as_secs(),
            created_at_ms,
            expires_at_ms,
        };
        let payload = serde_json::to_value(&snapshot).unwrap_or_else(|_| {
            json!({
                "requestId": snapshot.request_id,
                "pluginId": snapshot.plugin_id,
                "pluginName": snapshot.plugin_name,
                "conversationId": snapshot.conversation_id,
                "title": snapshot.title,
                "description": snapshot.description,
            })
        });
        let waiter = self.prompts.park(snapshot);

        self.events.emit(PLUGIN_CONFIRM_REQUEST_CHANNEL, payload);

        match tokio::time::timeout(timeout, waiter).await {
            Ok(Ok(answer)) => Ok(PluginConfirmOutcome {
                approved: answer.approved,
                timed_out: false,
                choice: answer.choice,
            }),
            Ok(Err(_)) => Ok(PluginConfirmOutcome {
                approved: false,
                timed_out: false,
                choice: None,
            }),
            Err(_) => {
                let abandoned = self.prompts.abandon(&request_id);
                self.events.emit(
                    PLUGIN_CONFIRM_RESOLVED_CHANNEL,
                    json!({
                        "requestId": request_id,
                        "pluginId": plugin_id,
                        "conversationId": abandoned
                            .and_then(|item| item.conversation_id)
                            .or(conversation_id),
                        "approved": false,
                        "choice": null,
                        "timedOut": true,
                    }),
                );
                Ok(PluginConfirmOutcome {
                    approved: false,
                    timed_out: true,
                    choice: None,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use plugins::{InMemoryPluginRegistry, PluginConfirmOption};

    use super::*;

    #[tokio::test]
    async fn confirm_emits_request_and_resolved_events_with_choice_and_conversation() {
        let events = Arc::new(HostEventBus::new());
        let mut rx = events.subscribe();
        let prompts = Arc::new(PluginConfirmPrompts::default());
        let plugins = Arc::new(PluginControlPlane::new(Arc::new(
            InMemoryPluginRegistry::default(),
        )));
        let host = HostPluginConfirmHost::new(events, prompts.clone(), plugins);

        let handle = tokio::spawn({
            let host = host.clone();
            async move {
                host.confirm(
                    "sample.plugin",
                    PluginConfirmRequest {
                        title: "Allow access?".into(),
                        description: "Plugin requests window control.".into(),
                        conversation_id: Some("conv-42".into()),
                        detail: Some("Target: Terminal (w1)".into()),
                        reason: Some("Click Run button".into()),
                        confirm_label: Some("Allow".into()),
                        cancel_label: Some("Deny".into()),
                        options: vec![
                            PluginConfirmOption {
                                id: "read".into(),
                                label: "Read only".into(),
                                style: Some("secondary".into()),
                            },
                            PluginConfirmOption {
                                id: "control".into(),
                                label: "Control".into(),
                                style: Some("primary".into()),
                            },
                        ],
                        metadata: Some(json!({ "kind": "computer_access", "targetId": "w1" })),
                        timeout_secs: Some(15),
                    },
                )
                .await
            }
        });

        let emitted = rx.recv().await.expect("confirm event");
        assert_eq!(emitted.channel, PLUGIN_CONFIRM_REQUEST_CHANNEL);
        let request_id = emitted.payload["requestId"]
            .as_str()
            .expect("requestId")
            .to_owned();
        assert_eq!(emitted.payload["pluginId"], "sample.plugin");
        assert_eq!(emitted.payload["conversationId"], "conv-42");
        assert_eq!(emitted.payload["metadata"]["targetId"], "w1");
        assert_eq!(prompts.list_pending(Some("conv-42")).len(), 1);

        assert!(host.resolve(&request_id, true, Some("read".into())));

        let resolved = rx.recv().await.expect("resolved event");
        assert_eq!(resolved.channel, PLUGIN_CONFIRM_RESOLVED_CHANNEL);
        assert_eq!(resolved.payload["requestId"], request_id);
        assert_eq!(resolved.payload["approved"], true);
        assert_eq!(resolved.payload["choice"], "read");

        let outcome = handle.await.expect("join").expect("confirm ok");
        assert_eq!(
            outcome,
            PluginConfirmOutcome {
                approved: true,
                timed_out: false,
                choice: Some("read".into()),
            }
        );
    }
}
