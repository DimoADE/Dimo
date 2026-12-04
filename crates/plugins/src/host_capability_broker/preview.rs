use std::{collections::HashMap, sync::Arc, time::Duration};

use serde_json::{Value, json};
use tokio::{sync::Mutex, time::Instant};

use super::{HostCapabilityBroker, broker_error};

const ARTIFACT_HANDLE_TTL: Duration = Duration::from_secs(30);

pub(super) struct ArtifactAuthorization {
    plugin_id: String,
    generation: u64,
    request: crate::PluginPreviewRequest,
    expires_at: Instant,
}

pub(super) struct PreviewLeaseEntry {
    _lease: crate::ActivationLease,
    expiry_abort: Option<tokio::task::AbortHandle>,
}

impl HostCapabilityBroker {
    /// Issues a short-lived, one-shot authorization for one concrete Artifact.
    /// The Worker never receives the underlying path and cannot mint a handle.
    pub async fn issue_artifact_handle(
        &self,
        plugin_id: &str,
        generation: u64,
        request: crate::PluginPreviewRequest,
    ) -> Result<String, crate::WorkerHostError> {
        if request.plugin_id != plugin_id {
            return Err(broker_error(
                "artifact_identity_mismatch",
                "Artifact request does not belong to the activated plugin",
            ));
        }
        let handle = uuid::Uuid::new_v4().to_string();
        let now = Instant::now();
        let mut artifacts = self.artifacts.lock().await;
        artifacts.retain(|_, authorization| authorization.expires_at > now);
        artifacts.insert(
            handle.clone(),
            ArtifactAuthorization {
                plugin_id: plugin_id.to_owned(),
                generation,
                request,
                expires_at: now + ARTIFACT_HANDLE_TTL,
            },
        );
        Ok(handle)
    }

    pub async fn revoke_artifact_handle(&self, handle: &str) {
        self.artifacts.lock().await.remove(handle);
    }

    pub async fn close_preview(
        &self,
        file_path: &str,
        lease_id: Option<&str>,
    ) -> Result<(), crate::PluginPreviewHostError> {
        let result = self.previews.close_preview(file_path, lease_id).await;
        if let Some(lease_id) = lease_id
            && let Some(entry) = self.preview_leases.lock().await.remove(lease_id)
            && let Some(abort) = entry.expiry_abort
        {
            abort.abort();
        }
        result
    }

    pub async fn renew_preview(
        &self,
        lease_id: &str,
    ) -> Result<crate::PluginPreviewSession, crate::PluginPreviewHostError> {
        let lease = self.previews.renew_preview(lease_id).await?;
        let mut preview_leases = self.preview_leases.lock().await;
        if let Some(entry) = preview_leases.get_mut(&lease.lease_id) {
            let abort = schedule_preview_lease_drop(
                self.preview_leases.clone(),
                lease.lease_id.clone(),
                lease.expires_at_unix_ms,
            );
            if let Some(prev) = entry.expiry_abort.replace(abort) {
                prev.abort();
            }
        }
        Ok(lease)
    }

    pub(super) async fn open_preview(
        &self,
        plugin_id: &str,
        generation: u64,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        let handle = input
            .get("artifactHandle")
            .and_then(Value::as_str)
            .ok_or_else(|| broker_error("artifact_handle_missing", "artifactHandle is required"))?;
        let provider_id = input
            .get("providerId")
            .and_then(Value::as_str)
            .ok_or_else(|| broker_error("provider_missing", "providerId is required"))?;
        // Consume before validation so a guessed or replayed handle never gets a
        // second chance after crossing the Worker boundary.
        let authorization =
            self.artifacts.lock().await.remove(handle).ok_or_else(|| {
                broker_error("artifact_handle_invalid", "Artifact handle is invalid")
            })?;
        if authorization.expires_at <= Instant::now() {
            return Err(broker_error(
                "artifact_handle_expired",
                "Artifact handle has expired",
            ));
        }
        if authorization.plugin_id != plugin_id || authorization.generation != generation {
            return Err(broker_error(
                "artifact_handle_scope_mismatch",
                "Artifact handle does not belong to this activation generation",
            ));
        }
        if authorization.request.provider_id != provider_id {
            return Err(broker_error(
                "artifact_provider_mismatch",
                "Artifact handle does not authorize this preview provider",
            ));
        }
        let lease = self
            .previews
            .open_preview(authorization.request)
            .await
            .map_err(|error| broker_error("preview_failed", error))?;
        let activation_lease = self
            .plugins
            .activation_lease(plugin_id)
            .await
            .filter(|active| active.activation().generation == generation)
            .ok_or_else(|| {
                broker_error("generation_stale", "Preview generation is no longer active")
            })?;
        let abort = schedule_preview_lease_drop(
            self.preview_leases.clone(),
            lease.lease_id.clone(),
            lease.expires_at_unix_ms,
        );
        if let Some(prev) = self.preview_leases.lock().await.insert(
            lease.lease_id.clone(),
            PreviewLeaseEntry {
                _lease: activation_lease,
                expiry_abort: Some(abort),
            },
        ) && let Some(prev_abort) = prev.expiry_abort
        {
            prev_abort.abort();
        }
        Ok(json!({
            "leaseId": lease.lease_id,
            "port": lease.loopback_port,
            "capabilityToken": lease.capability_token,
            "expiresAtUnixMs": lease.expires_at_unix_ms,
        }))
    }
}

fn schedule_preview_lease_drop(
    preview_leases: Arc<Mutex<HashMap<String, PreviewLeaseEntry>>>,
    lease_id: String,
    expires_at_unix_ms: u64,
) -> tokio::task::AbortHandle {
    let delay = Duration::from_millis(expires_at_unix_ms.saturating_sub(unix_time_millis()));
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        preview_leases.lock().await.remove(&lease_id);
    })
    .abort_handle()
}

fn unix_time_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
