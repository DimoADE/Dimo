use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{HostCapabilityBroker, broker_error, capability_matches};

#[async_trait]
pub trait AgentInvocationHandler: Send + Sync {
    fn is_visible_to(&self, caller_plugin_id: &str) -> bool {
        let _ = caller_plugin_id;
        true
    }

    async fn invoke(
        &self,
        caller_plugin_id: &str,
        handler_id: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError>;
}

struct FnAgentInvocationHandler<F> {
    visible_to: Option<std::collections::HashSet<String>>,
    callback: F,
}

#[async_trait]
impl<F, Fut> AgentInvocationHandler for FnAgentInvocationHandler<F>
where
    F: Fn(String, String, Value) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Value, crate::WorkerHostError>> + Send + 'static,
{
    fn is_visible_to(&self, caller_plugin_id: &str) -> bool {
        self.visible_to
            .as_ref()
            .is_none_or(|allowed| allowed.contains(caller_plugin_id) || allowed.contains("*"))
    }

    async fn invoke(
        &self,
        caller_plugin_id: &str,
        handler_id: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        (self.callback)(caller_plugin_id.to_owned(), handler_id.to_owned(), input).await
    }
}

pub(super) struct RegisteredAgentHandler {
    handler: Arc<dyn AgentInvocationHandler>,
    allowed_plugins: Option<std::collections::HashSet<String>>,
}

impl HostCapabilityBroker {
    pub async fn register_agent_handler(
        &self,
        handler_id: impl Into<String>,
        handler: Arc<dyn AgentInvocationHandler>,
    ) {
        self.agent_handlers.lock().await.insert(
            handler_id.into(),
            RegisteredAgentHandler {
                handler,
                allowed_plugins: None,
            },
        );
    }

    pub async fn register_scoped_agent_handler<I, S>(
        &self,
        handler_id: impl Into<String>,
        allowed_plugins: I,
        handler: Arc<dyn AgentInvocationHandler>,
    ) where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.agent_handlers.lock().await.insert(
            handler_id.into(),
            RegisteredAgentHandler {
                handler,
                allowed_plugins: Some(allowed_plugins.into_iter().map(Into::into).collect()),
            },
        );
    }

    pub async fn register_agent_handler_fn<F, Fut>(
        &self,
        handler_id: impl Into<String>,
        visible_to: Option<Vec<String>>,
        callback: F,
    ) where
        F: Fn(String, String, Value) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<Value, crate::WorkerHostError>> + Send + 'static,
    {
        let visible_set = visible_to.map(|items| items.into_iter().collect());
        self.agent_handlers.lock().await.insert(
            handler_id.into(),
            RegisteredAgentHandler {
                handler: Arc::new(FnAgentInvocationHandler {
                    visible_to: visible_set.clone(),
                    callback,
                }),
                allowed_plugins: visible_set,
            },
        );
    }

    pub async fn unregister_agent_handler(&self, handler_id: &str) {
        self.agent_handlers.lock().await.remove(handler_id);
    }

    pub(super) async fn call_agent_invoke(
        &self,
        plugin_id: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        let grants = self.effective_grants_for_plugin(plugin_id).await;
        let agent_grants: Vec<&crate::HostCapabilityGrant> = grants
            .iter()
            .filter(|grant| capability_matches(&grant.capability, "agent.invoke", "agent"))
            .collect();
        if agent_grants.is_empty() {
            return Err(broker_error(
                "permission_denied",
                format!("Plugin `{plugin_id}` is not granted `agent.invoke` capability"),
            ));
        }

        let max_request_bytes = agent_grants
            .iter()
            .map(|grant| grant.effective_limits().max_request_bytes)
            .min()
            .unwrap_or_else(|| crate::GrantLimits::default().max_request_bytes);
        let raw_request_len = serde_json::to_vec(&input)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        if raw_request_len > max_request_bytes {
            return Err(broker_error(
                "agent_invoke_limit_exceeded",
                format!(
                    "agent.invoke payload ({raw_request_len} bytes) exceeds limit ({max_request_bytes} bytes)"
                ),
            ));
        }

        let handler_id = input
            .get("handler")
            .or_else(|| input.get("handlerId"))
            .or_else(|| input.get("handler_id"))
            .or_else(|| input.get("command"))
            .or_else(|| input.get("target"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| broker_error("handler_not_visible", "handler is required"))?
            .to_owned();

        if !agent_grants
            .iter()
            .any(|grant| grant_allows_agent_handler(&grant.scope, &handler_id))
        {
            return Err(broker_error(
                "permission_denied",
                format!("Plugin `{plugin_id}` is not authorized to invoke handler `{handler_id}`"),
            ));
        }

        let payload = input
            .get("input")
            .or_else(|| input.get("params"))
            .or_else(|| input.get("payload"))
            .or_else(|| input.get("args"))
            .cloned()
            .unwrap_or_else(|| input.clone());

        let registered = {
            let handlers = self.agent_handlers.lock().await;
            handlers.get(&handler_id).map(|entry| {
                let allowed_by_scope = entry
                    .allowed_plugins
                    .as_ref()
                    .is_none_or(|allowed| allowed.contains(plugin_id) || allowed.contains("*"));
                let visible = allowed_by_scope && entry.handler.is_visible_to(plugin_id);
                (entry.handler.clone(), visible)
            })
        };

        if let Some((handler, visible)) = registered {
            if !visible {
                return Err(broker_error(
                    "handler_not_visible",
                    format!("Handler `{handler_id}` is not visible to `{plugin_id}`"),
                ));
            }
            let output = handler.invoke(plugin_id, &handler_id, payload).await?;
            self.audit(
                plugin_id,
                "plugin_agent_invoke",
                json!({
                    "handler": handler_id,
                    "status": "ok",
                }),
            )
            .await;
            return Ok(output);
        }

        if let Ok(Some((target_plugin_id, command_name))) = self
            .plugins
            .resolve_dynamic_command_target(&handler_id)
            .await
            && (target_plugin_id == plugin_id
                || self
                    .plugins
                    .has_command_handler(&target_plugin_id, &command_name))
        {
            let output = self
                .plugins
                .invoke_plugin_command(&target_plugin_id, &command_name, payload)
                .await?;
            self.audit(
                plugin_id,
                "plugin_agent_invoke",
                json!({
                    "handler": handler_id,
                    "targetPluginId": target_plugin_id,
                    "command": command_name,
                    "status": "ok",
                }),
            )
            .await;
            return Ok(output);
        }

        Err(broker_error(
            "handler_not_visible",
            format!("Cross-plugin handler `{handler_id}` is not registered or not visible"),
        ))
    }
}

fn grant_allows_agent_handler(scope: &Value, handler_id: &str) -> bool {
    let Some(obj) = scope.as_object() else {
        return true;
    };
    if let Some(single) = obj.get("handler").and_then(Value::as_str) {
        return single == "*" || single == handler_id;
    }
    if let Some(list) = obj
        .get("handlers")
        .or_else(|| obj.get("allowed_handlers"))
        .or_else(|| obj.get("allowedHandlers"))
        .and_then(Value::as_array)
    {
        return list.iter().filter_map(Value::as_str).any(|pattern| {
            pattern == "*"
                || pattern == handler_id
                || pattern
                    .strip_suffix(".*")
                    .is_some_and(|prefix| handler_id.starts_with(&format!("{prefix}.")))
        });
    }
    true
}
