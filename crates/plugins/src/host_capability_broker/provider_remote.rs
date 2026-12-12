use serde_json::{Value, json};

use super::{HostCapabilityBroker, broker_error};

impl HostCapabilityBroker {
    /// `list` and `save` touch only Dimo's own preset store. `bind` changes
    /// which endpoint an agent actually talks to, so it goes through the Host
    /// confirmation the seam contract requires and lands in the plugin audit
    /// either way — a decline is evidence too.
    pub(super) async fn call_provider_presets(
        &self,
        plugin_id: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        match operation {
            "list" => {
                let agent_id = input.get("agentId").and_then(Value::as_str);
                let presets = self
                    .provider_presets
                    .list(agent_id)
                    .await
                    .map_err(preset_error)?;
                Ok(json!({ "presets": presets }))
            }
            "save" => {
                let draft: crate::ProviderPresetDraft = serde_json::from_value(input)
                    .map_err(|error| broker_error("provider_preset_invalid", error))?;
                if draft.name.trim().is_empty() {
                    return Err(broker_error(
                        "provider_preset_invalid",
                        "name must not be empty",
                    ));
                }
                if draft.agent_id.trim().is_empty() {
                    return Err(broker_error(
                        "provider_preset_invalid",
                        "agentId must not be empty",
                    ));
                }
                let saved = self
                    .provider_presets
                    .save(plugin_id, draft)
                    .await
                    .map_err(preset_error)?;
                self.audit(
                    plugin_id,
                    "provider_preset_saved",
                    json!({ "presetId": saved.id, "agentId": saved.agent_id }),
                )
                .await;
                Ok(serde_json::to_value(saved)
                    .map_err(|error| broker_error("provider_preset_invalid", error))?)
            }
            "bind" => {
                let request: crate::ProviderBindRequest = serde_json::from_value(input)
                    .map_err(|error| broker_error("provider_bind_invalid", error))?;
                if request.agent_id.trim().is_empty() {
                    return Err(broker_error(
                        "provider_bind_invalid",
                        "agentId must not be empty",
                    ));
                }
                let agent_id = request.agent_id.clone();
                let preset_id = request.preset_id.clone();
                let decision = self
                    .provider_presets
                    .bind(plugin_id, request)
                    .await
                    .map_err(preset_error)?;
                let confirmed = decision == crate::ProviderBindDecision::Applied;
                self.audit(
                    plugin_id,
                    "provider_preset_bind",
                    json!({
                        "agentId": agent_id,
                        "presetId": preset_id,
                        "confirmed": confirmed,
                    }),
                )
                .await;
                Ok(json!({ "confirmed": confirmed }))
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("provider.presets.{operation} is not implemented"),
            )),
        }
    }

    pub(super) async fn call_ui(
        &self,
        plugin_id: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        match operation {
            "confirm" => {
                let request: crate::PluginConfirmRequest = serde_json::from_value(input)
                    .map_err(|error| broker_error("ui_confirm_invalid", error))?;
                if request.title.trim().is_empty() {
                    return Err(broker_error(
                        "ui_confirm_invalid",
                        "title must not be empty",
                    ));
                }
                if request.description.trim().is_empty() {
                    return Err(broker_error(
                        "ui_confirm_invalid",
                        "description must not be empty",
                    ));
                }
                let title = request.title.clone();
                let outcome = self
                    .user_confirm
                    .confirm(plugin_id, request)
                    .await
                    .map_err(|error| broker_error(error.code, error.message))?;
                self.audit(
                    plugin_id,
                    "plugin_user_confirm",
                    json!({
                        "title": title,
                        "approved": outcome.approved,
                        "timedOut": outcome.timed_out,
                        "choice": outcome.choice,
                    }),
                )
                .await;
                Ok(json!({
                    "approved": outcome.approved,
                    "timedOut": outcome.timed_out,
                    "choice": outcome.choice,
                }))
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("ui.{operation} is not implemented"),
            )),
        }
    }

    pub(super) async fn call_remote(
        &self,
        plugin_id: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        match operation {
            "profile.list" => {
                let profiles = self.remote_profiles.list().await.map_err(remote_error)?;
                Ok(json!({ "profiles": profiles }))
            }
            "profile.upsert" => {
                let draft: crate::RemoteHostProfileDraft = serde_json::from_value(input)
                    .map_err(|error| broker_error("remote_profile_invalid", error))?;
                if draft.origin.trim().is_empty() {
                    return Err(broker_error(
                        "remote_profile_invalid",
                        "origin must not be empty",
                    ));
                }
                if draft.provision_kind.trim().is_empty() {
                    return Err(broker_error(
                        "remote_profile_invalid",
                        "provisionKind must not be empty",
                    ));
                }
                let saved = self
                    .remote_profiles
                    .upsert(plugin_id, draft)
                    .await
                    .map_err(remote_error)?;
                self.audit(
                    plugin_id,
                    "remote_profile_upserted",
                    json!({ "profileId": saved.id, "provisionKind": saved.provision_kind }),
                )
                .await;
                Ok(serde_json::to_value(saved)
                    .map_err(|error| broker_error("remote_profile_invalid", error))?)
            }
            "profile.forget" => {
                let profile_id = input
                    .get("profileId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        broker_error("remote_profile_invalid", "profileId is required")
                    })?;
                self.remote_profiles
                    .forget(plugin_id, profile_id)
                    .await
                    .map_err(remote_error)?;
                self.audit(
                    plugin_id,
                    "remote_profile_forgotten",
                    json!({ "profileId": profile_id }),
                )
                .await;
                Ok(json!({ "forgotten": true }))
            }
            "connect" => {
                let request: crate::RemoteConnectRequest = serde_json::from_value(input)
                    .map_err(|error| broker_error("remote_connect_failed", error))?;
                let result = self
                    .remote_profiles
                    .connect(plugin_id, request)
                    .await
                    .map_err(remote_error)?;
                self.audit(
                    plugin_id,
                    "remote_connected",
                    json!({ "profileId": result.profile.id, "stoppedHost": result.stopped_host }),
                )
                .await;
                Ok(serde_json::to_value(result)
                    .map_err(|error| broker_error("remote_connect_failed", error))?)
            }
            "disconnect" => {
                self.remote_profiles
                    .disconnect(plugin_id)
                    .await
                    .map_err(remote_error)?;
                self.audit(plugin_id, "remote_disconnected", json!({}))
                    .await;
                Ok(json!({ "disconnected": true }))
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("remote.{operation} is not implemented"),
            )),
        }
    }
}

/// Keeps the seam's own code instead of flattening every failure into one
/// broker code, so a plugin can tell a missing preset from a broken store.
fn preset_error(error: crate::ProviderPresetError) -> crate::WorkerHostError {
    crate::WorkerHostError::broker(error.code().as_str(), error)
}

fn remote_error(error: crate::RemoteProfileError) -> crate::WorkerHostError {
    crate::WorkerHostError::broker(error.code().as_str(), error)
}
