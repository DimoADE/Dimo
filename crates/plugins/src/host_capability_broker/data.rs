use serde_json::{Value, json};

use super::{
    HostCapabilityBroker, PluginToastNotification, broker_error, capability_matches,
    plugin_toast_sender,
};

impl HostCapabilityBroker {
    pub(super) async fn call_plugin_data(
        &self,
        plugin_id: &str,
        _generation: u64,
        capability: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        let key = format!("{capability}.{operation}");
        match key.as_str() {
            "storage.kv.get" => {
                let name = input
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| broker_error("kv_key_missing", "key is required"))?;
                let value = self
                    .plugins
                    .kv_get(plugin_id, name)
                    .await
                    .map_err(|error| broker_error("kv_storage_failed", error))?;
                Ok(value.unwrap_or(Value::Null))
            }
            "storage.kv.put" => {
                let name = input
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or_else(|| broker_error("kv_key_missing", "key is required"))?;
                let value = input.get("value").cloned().unwrap_or(Value::Null);
                self.plugins
                    .kv_put(plugin_id, name, &value)
                    .await
                    .map_err(|error| broker_error("kv_storage_failed", error))?;
                Ok(value)
            }
            "storage.kv.delete" => {
                if let Some(name) = input.get("key").and_then(Value::as_str) {
                    self.plugins
                        .kv_delete(plugin_id, name)
                        .await
                        .map_err(|error| broker_error("kv_storage_failed", error))?;
                }
                Ok(json!({}))
            }
            "storage.kv.list" => {
                let prefix = input.get("prefix").and_then(Value::as_str);
                let keys = self
                    .plugins
                    .kv_list_keys(plugin_id, prefix)
                    .await
                    .map_err(|error| broker_error("kv_storage_failed", error))?;
                Ok(Value::Array(keys.into_iter().map(Value::String).collect()))
            }
            "storage.kv.clear" => {
                let removed = self
                    .plugins
                    .kv_clear(plugin_id)
                    .await
                    .map_err(|error| broker_error("kv_storage_failed", error))?;
                Ok(json!({ "removed": removed }))
            }
            "storage.settings.get" => {
                let plugin = self
                    .plugins
                    .plugin(plugin_id)
                    .await
                    .map_err(|error| broker_error("config_schema_invalid", error))?
                    .ok_or_else(|| {
                        broker_error("config_schema_invalid", "plugin is not installed")
                    })?;
                let refreshed =
                    crate::PluginPackage::inspect(&plugin.source.path, plugin.source.kind)
                        .map_err(|error| broker_error("config_schema_invalid", error))?;
                Ok(refreshed.config)
            }
            "storage.settings.put" => {
                let plugin = self
                    .plugins
                    .plugin(plugin_id)
                    .await
                    .map_err(|error| broker_error("config_schema_invalid", error))?
                    .ok_or_else(|| {
                        broker_error("config_schema_invalid", "plugin is not installed")
                    })?;
                plugin
                    .write_config(input.clone())
                    .map_err(|error| broker_error("config_schema_invalid", error))?;
                let refreshed =
                    crate::PluginPackage::inspect(&plugin.source.path, plugin.source.kind)
                        .map(|pkg| pkg.config)
                        .unwrap_or_else(|_| input.clone());
                let _ = self
                    .plugins
                    .notify_config_updated(plugin_id, refreshed)
                    .await;
                let hook = self
                    .settings_saved
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                if let Some(hook) = hook {
                    hook();
                }
                Ok(input)
            }
            "secrets.get" | "secret.get" | "secret.keep.get" => {
                self.call_secrets(plugin_id, "secrets.get", input).await
            }
            "secrets.put" | "secret.put" | "secret.keep" | "secret.keep.put" => {
                self.call_secrets(plugin_id, "secrets.put", input).await
            }
            "secrets.delete" | "secret.delete" | "secret.keep.delete" => {
                self.call_secrets(plugin_id, "secrets.delete", input).await
            }
            "network.fetch" | "net.fetch" | "net.fetch.request" => {
                self.call_network_fetch(plugin_id, input).await
            }
            "network.websocket" | "net.websocket" | "net.websocket.connect" => {
                self.call_network_websocket(plugin_id, input).await
            }
            "files.read" | "fs.read" | "fs.read.file" => {
                self.call_files(plugin_id, "files.read", input).await
            }
            "files.write" | "fs.write" | "fs.write.file" => {
                self.call_files(plugin_id, "files.write", input).await
            }
            "files.stat" | "fs.stat" | "fs.read.stat" => {
                self.call_files(plugin_id, "files.stat", input).await
            }
            "files.list" | "fs.list" | "fs.read.list" => {
                self.call_files(plugin_id, "files.list", input).await
            }
            "env.read" | "env.get" | "env.snapshot" | "env.read.get" | "env.read.snapshot" => {
                self.call_env(plugin_id, operation, input).await
            }
            "events.subscribe" | "events.ack" | "events.publish" => {
                self.call_events(plugin_id, &key, input).await
            }
            "agent.invoke" => self.call_agent_invoke(plugin_id, input).await,
            "app.notify.toast" => {
                let title = input
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let message = input
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let variant = input
                    .get("variant")
                    .and_then(Value::as_str)
                    .unwrap_or("info")
                    .to_owned();
                let duration_ms = input
                    .get("durationMs")
                    .and_then(Value::as_u64)
                    .unwrap_or(4_000);
                self.audit(
                    plugin_id,
                    "plugin_toast_notified",
                    json!({
                        "title": title,
                        "message": message,
                        "variant": variant,
                        "durationMs": duration_ms,
                    }),
                )
                .await;
                let _ = plugin_toast_sender().send(PluginToastNotification {
                    plugin_id: plugin_id.to_owned(),
                    title: title.clone(),
                    message: message.clone(),
                    variant: variant.clone(),
                    duration_ms,
                });
                Ok(json!({
                    "notified": true,
                    "title": title,
                    "message": message,
                    "variant": variant,
                    "durationMs": duration_ms,
                }))
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("{key} is not implemented"),
            )),
        }
    }

    async fn call_secrets(
        &self,
        plugin_id: &str,
        key: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        let grants = self.effective_grants_for_plugin(plugin_id).await;
        let max_request_bytes = grants
            .iter()
            .filter(|grant| capability_matches(&grant.capability, key, "secrets"))
            .map(|grant| grant.effective_limits().max_request_bytes)
            .min()
            .unwrap_or_else(|| crate::GrantLimits::default().max_request_bytes);
        let request_bytes = serde_json::to_vec(&input)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        if request_bytes > max_request_bytes {
            return Err(broker_error(
                "secrets_limit_exceeded",
                format!(
                    "Secret request size ({request_bytes} bytes) exceeds limit ({max_request_bytes} bytes)"
                ),
            ));
        }

        let secret_key = input
            .get("key")
            .or_else(|| input.get("secretKey"))
            .or_else(|| input.get("secret_key"))
            .or_else(|| input.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| broker_error("secret_key_missing", "secret key is required"))?;

        match key {
            "secrets.get" => {
                let value = self
                    .plugins
                    .secret_get(plugin_id, secret_key)
                    .await
                    .map_err(|error| broker_error("secrets_storage_failed", error))?;
                let present = value.is_some();
                // NEVER write the secret plaintext value into HostAuditEntry!
                self.audit(
                    plugin_id,
                    "plugin_secret_get",
                    json!({
                        "secretKey": secret_key,
                        "present": present,
                        "status": "ok",
                    }),
                )
                .await;
                Ok(json!({
                    "present": present,
                    "value": value,
                }))
            }
            "secrets.put" => {
                let secret_value = input
                    .get("value")
                    .or_else(|| input.get("secret"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        broker_error("secret_value_missing", "secret value string is required")
                    })?;
                if secret_value.len() > max_request_bytes {
                    return Err(broker_error(
                        "secrets_limit_exceeded",
                        format!(
                            "Secret value size ({} bytes) exceeds limit ({max_request_bytes} bytes)",
                            secret_value.len()
                        ),
                    ));
                }
                self.plugins
                    .secret_put(plugin_id, secret_key, secret_value)
                    .await
                    .map_err(|error| broker_error("secrets_storage_failed", error))?;
                // NEVER write the secret plaintext value into HostAuditEntry!
                self.audit(
                    plugin_id,
                    "plugin_secret_put",
                    json!({
                        "secretKey": secret_key,
                        "present": true,
                        "status": "ok",
                    }),
                )
                .await;
                Ok(json!({
                    "present": true,
                }))
            }
            "secrets.delete" => {
                let deleted = self
                    .plugins
                    .secret_delete(plugin_id, secret_key)
                    .await
                    .map_err(|error| broker_error("secrets_storage_failed", error))?;
                self.audit(
                    plugin_id,
                    "plugin_secret_delete",
                    json!({
                        "secretKey": secret_key,
                        "deleted": deleted,
                        "status": "ok",
                    }),
                )
                .await;
                Ok(json!({
                    "present": false,
                    "deleted": deleted,
                }))
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("{key} is not implemented"),
            )),
        }
    }

    async fn call_events(
        &self,
        plugin_id: &str,
        key: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        match key {
            "events.subscribe" => {
                let topic = input
                    .get("topic")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty());
                let event_type = input
                    .get("eventType")
                    .or_else(|| input.get("event_type"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty());
                let since_cursor = input
                    .get("cursor")
                    .or_else(|| input.get("sinceCursor"))
                    .or_else(|| input.get("since_cursor"))
                    .and_then(Value::as_u64);
                let limit = input
                    .get("limit")
                    .and_then(Value::as_u64)
                    .and_then(|value| usize::try_from(value).ok())
                    .unwrap_or(100);
                let batch = self
                    .plugins
                    .events_subscribe(plugin_id, topic, event_type, since_cursor, limit)
                    .await
                    .map_err(|error| broker_error("events_subscribe_failed", error))?;
                Ok(json!({
                    "cursor": batch.cursor,
                    "ackedCursor": batch.acked_cursor,
                    "acked_cursor": batch.acked_cursor,
                    "events": batch.events,
                }))
            }
            "events.ack" => {
                let cursor = input
                    .get("cursor")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| broker_error("events_cursor_missing", "cursor is required"))?;
                let subscription_key = input
                    .get("subscriptionKey")
                    .or_else(|| input.get("subscription_key"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        let topic = input.get("topic").and_then(Value::as_str);
                        let event_type = input
                            .get("eventType")
                            .or_else(|| input.get("event_type"))
                            .and_then(Value::as_str);
                        crate::control_plane::event_subscription_key(topic, event_type)
                    });
                let acked = self
                    .plugins
                    .events_ack(plugin_id, &subscription_key, cursor)
                    .await
                    .map_err(|error| broker_error("events_ack_failed", error))?;
                Ok(json!({
                    "cursor": acked,
                    "ackedCursor": acked,
                    "acked_cursor": acked,
                }))
            }
            "events.publish" => {
                let topic = input
                    .get("topic")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("default");
                let event_type = input
                    .get("eventType")
                    .or_else(|| input.get("event_type"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or("message");
                let payload = input.get("payload").cloned().unwrap_or(Value::Null);
                let cursor = self.publish_event(topic, event_type, &payload).await?;
                Ok(json!({
                    "cursor": cursor,
                }))
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("{key} is not implemented"),
            )),
        }
    }

    async fn call_env(
        &self,
        plugin_id: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        let grants = self.effective_grants_for_plugin(plugin_id).await;
        let allowed_vars = crate::grants::collect_allowed_env_vars(&grants);
        if allowed_vars.is_empty() {
            return Err(broker_error(
                "env_denied",
                format!("Plugin `{plugin_id}` has no `env.read` capability grant"),
            ));
        }

        let current_env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
        let snapshot = crate::grants::build_isolated_env_snapshot(&grants, &current_env);

        if let Some(requested_key) = input
            .get("key")
            .or_else(|| input.get("name"))
            .or_else(|| input.get("variable"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let is_allowed = allowed_vars.contains("*")
                || allowed_vars.contains(requested_key)
                || (cfg!(windows)
                    && allowed_vars
                        .iter()
                        .any(|item| item.eq_ignore_ascii_case(requested_key)));
            if !is_allowed {
                return Err(broker_error(
                    "env_denied",
                    format!(
                        "Environment variable `{requested_key}` is not in plugin `{plugin_id}` `env.read` allowlist"
                    ),
                ));
            }
            let value = snapshot.get(requested_key).cloned().or_else(|| {
                if cfg!(windows) {
                    snapshot
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case(requested_key))
                        .map(|(_, v)| v.clone())
                } else {
                    None
                }
            });
            return Ok(json!({
                "key": requested_key,
                "present": value.is_some(),
                "value": value,
            }));
        }

        let _ = operation;
        Ok(json!({
            "env": snapshot,
        }))
    }
}
