use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast};

mod agent;
mod conversation;
mod data;
mod exec;
mod files;
mod network;
mod preview;
mod provider_remote;
mod runtime;
#[cfg(test)]
mod tests;

pub use agent::AgentInvocationHandler;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginToastNotification {
    pub plugin_id: String,
    pub title: String,
    pub message: String,
    pub variant: String,
    pub duration_ms: u64,
}

static PLUGIN_TOAST_TX: OnceLock<broadcast::Sender<PluginToastNotification>> = OnceLock::new();

pub(super) fn plugin_toast_sender() -> &'static broadcast::Sender<PluginToastNotification> {
    PLUGIN_TOAST_TX.get_or_init(|| {
        let (tx, _) = broadcast::channel(128);
        tx
    })
}

pub fn subscribe_plugin_toasts() -> broadcast::Receiver<PluginToastNotification> {
    plugin_toast_sender().subscribe()
}

pub struct HostCapabilityBroker {
    plugins: Arc<crate::PluginControlPlane>,
    previews: Arc<dyn crate::PluginPreviewHost>,
    provider_presets: Arc<dyn crate::ProviderPresetHost>,
    remote_profiles: Arc<dyn crate::RemoteProfileHost>,
    bind_prompts: Arc<crate::ProviderBindPrompts>,
    user_confirm: Arc<dyn crate::PluginConfirmHost>,
    confirm_prompts: Arc<crate::PluginConfirmPrompts>,
    conversations: Arc<dyn crate::PluginConversationHost>,
    collaboration: Arc<dyn crate::CollaborationHost>,
    http_client: reqwest::Client,
    settings_saved: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    artifacts: Mutex<HashMap<String, preview::ArtifactAuthorization>>,
    preview_leases: Arc<Mutex<HashMap<String, preview::PreviewLeaseEntry>>>,
    spawned_processes: Mutex<HashMap<String, exec::SpawnedPluginProcess>>,
    capability_grants: Mutex<HashMap<String, Vec<crate::HostCapabilityGrant>>>,
    agent_handlers: Mutex<HashMap<String, agent::RegisteredAgentHandler>>,
    workspace_root: std::sync::RwLock<Option<std::path::PathBuf>>,
    plugin_data_root: std::sync::RwLock<Option<std::path::PathBuf>>,
}

impl HostCapabilityBroker {
    pub fn new(
        plugins: Arc<crate::PluginControlPlane>,
        previews: Arc<dyn crate::PluginPreviewHost>,
    ) -> Self {
        Self::with_provider_presets(
            plugins,
            previews,
            Arc::new(crate::UnavailableProviderPresetHost),
        )
    }

    pub fn with_provider_presets(
        plugins: Arc<crate::PluginControlPlane>,
        previews: Arc<dyn crate::PluginPreviewHost>,
        provider_presets: Arc<dyn crate::ProviderPresetHost>,
    ) -> Self {
        Self::with_hosts(
            plugins,
            previews,
            provider_presets,
            Arc::new(crate::UnavailableRemoteProfileHost),
        )
    }

    pub fn with_hosts(
        plugins: Arc<crate::PluginControlPlane>,
        previews: Arc<dyn crate::PluginPreviewHost>,
        provider_presets: Arc<dyn crate::ProviderPresetHost>,
        remote_profiles: Arc<dyn crate::RemoteProfileHost>,
    ) -> Self {
        Self::with_hosts_and_prompts(
            plugins,
            previews,
            provider_presets,
            remote_profiles,
            Arc::new(crate::ProviderBindPrompts::default()),
        )
    }

    pub fn with_hosts_and_prompts(
        plugins: Arc<crate::PluginControlPlane>,
        previews: Arc<dyn crate::PluginPreviewHost>,
        provider_presets: Arc<dyn crate::ProviderPresetHost>,
        remote_profiles: Arc<dyn crate::RemoteProfileHost>,
        bind_prompts: Arc<crate::ProviderBindPrompts>,
    ) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let http_client = reqwest::Client::builder()
            .redirect(network::build_network_fetch_redirect_policy(
                String::new(),
                Vec::new(),
            ))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            plugins,
            previews,
            provider_presets,
            remote_profiles,
            bind_prompts,
            user_confirm: Arc::new(crate::UnavailablePluginConfirmHost),
            confirm_prompts: Arc::new(crate::PluginConfirmPrompts::default()),
            conversations: Arc::new(crate::UnavailablePluginConversationHost),
            collaboration: Arc::new(crate::UnavailableCollaborationHost),
            http_client,
            settings_saved: std::sync::Mutex::new(None),
            artifacts: Mutex::new(HashMap::new()),
            preview_leases: Arc::new(Mutex::new(HashMap::new())),
            spawned_processes: Mutex::new(HashMap::new()),
            capability_grants: Mutex::new(HashMap::new()),
            agent_handlers: Mutex::new(HashMap::new()),
            workspace_root: std::sync::RwLock::new(None),
            plugin_data_root: std::sync::RwLock::new(None),
        }
    }

    pub fn set_plugin_data_root(&self, root: impl Into<std::path::PathBuf>) {
        if let Ok(mut guard) = self.plugin_data_root.write() {
            *guard = Some(root.into());
        }
    }

    pub async fn grant_capability(
        &self,
        plugin_id: impl Into<String>,
        grant: crate::HostCapabilityGrant,
    ) {
        self.capability_grants
            .lock()
            .await
            .entry(plugin_id.into())
            .or_default()
            .push(grant);
    }

    pub async fn publish_event(
        &self,
        topic: &str,
        event_type: &str,
        payload: &Value,
    ) -> Result<u64, crate::WorkerHostError> {
        self.plugins
            .publish_event(topic, event_type, payload)
            .await
            .map_err(|error| broker_error("events_publish_failed", error))
    }

    pub fn with_conversation_host(
        mut self,
        conversations: Arc<dyn crate::PluginConversationHost>,
    ) -> Self {
        self.conversations = conversations;
        self
    }

    pub fn with_collaboration_host(
        mut self,
        collaboration: Arc<dyn crate::CollaborationHost>,
    ) -> Self {
        self.collaboration = collaboration;
        self
    }

    pub fn with_user_confirm_host(
        mut self,
        user_confirm: Arc<dyn crate::PluginConfirmHost>,
        confirm_prompts: Arc<crate::PluginConfirmPrompts>,
    ) -> Self {
        self.user_confirm = user_confirm;
        self.confirm_prompts = confirm_prompts;
        self
    }

    pub fn set_settings_saved_hook(&self, hook: impl Fn() + Send + Sync + 'static) {
        *self
            .settings_saved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Arc::new(hook));
    }

    pub fn bind_prompts(&self) -> Arc<crate::ProviderBindPrompts> {
        Arc::clone(&self.bind_prompts)
    }

    pub fn resolve_provider_bind(&self, request_id: &str, approved: bool) -> bool {
        self.bind_prompts.answer(request_id, approved)
    }

    pub fn confirm_prompts(&self) -> Arc<crate::PluginConfirmPrompts> {
        Arc::clone(&self.confirm_prompts)
    }

    pub fn resolve_user_confirm(
        &self,
        request_id: &str,
        approved: bool,
        choice: Option<String>,
    ) -> Option<crate::PendingPluginConfirm> {
        self.confirm_prompts.answer(request_id, approved, choice)
    }

    pub fn list_pending_user_confirms(
        &self,
        conversation_id: Option<&str>,
    ) -> Vec<crate::PendingPluginConfirm> {
        self.confirm_prompts.list_pending(conversation_id)
    }

    pub(super) async fn audit(&self, plugin_id: &str, event: &str, evidence: Value) {
        if let Err(error) = self.plugins.record_audit(plugin_id, event, &evidence).await {
            tracing::warn!(%plugin_id, %event, %error, "plugin audit write failed");
        }
    }

    pub(super) async fn effective_grants_for_plugin(
        &self,
        plugin_id: &str,
    ) -> Vec<crate::HostCapabilityGrant> {
        let mut grants = self
            .capability_grants
            .lock()
            .await
            .get(plugin_id)
            .cloned()
            .unwrap_or_default();
        if let Ok(persisted) = self.plugins.capability_grants(plugin_id).await {
            grants.extend(persisted.into_iter().map(crate::HostCapabilityGrant::from));
        }
        if let Ok(Some(installed)) = self.plugins.plugin(plugin_id).await {
            for permission in &installed.package.permissions {
                grants.push(
                    crate::HostCapabilityGrant::new(
                        permission.capability.clone(),
                        permission.scope.clone(),
                    )
                    .with_trust_tier(permission.trust_tier.clone()),
                );
            }
        }
        grants
    }
}

#[async_trait]
impl crate::CapabilityBroker for HostCapabilityBroker {
    fn supports(&self, capability: &str) -> bool {
        matches!(
            capability,
            "runtime.execute"
                | "runtime.lock"
                | "exec"
                | "artifact.preview"
                | "artifact"
                | "storage"
                | "storage.kv"
                | "secrets"
                | "secret"
                | "secret.keep"
                | "files"
                | "fs"
                | "fs.read"
                | "fs.write"
                | "network"
                | "net"
                | "net.fetch"
                | "net.websocket"
                | "env"
                | "env.read"
                | "log"
                | "events"
                | "agent"
                | "conversation"
                | "collaboration"
                | "workspace"
                | "blob"
                | "app"
                | "ui"
                | "plugin.self"
                | "provider.presets"
                | "remote"
        )
    }

    async fn call(
        &self,
        plugin_id: &str,
        generation: u64,
        capability: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        match capability {
            "runtime.execute" => {
                self.execute_runtime(plugin_id, generation, operation, input)
                    .await
            }
            "runtime.lock" => {
                self.get_runtime_lock(plugin_id, generation, operation, input)
                    .await
            }
            "exec" => self.call_exec(plugin_id, operation, input).await,
            "artifact.preview" => self.open_preview(plugin_id, generation, input).await,
            "provider.presets" => {
                self.call_provider_presets(plugin_id, operation, input)
                    .await
            }
            "ui" => self.call_ui(plugin_id, operation, input).await,
            "remote" => self.call_remote(plugin_id, operation, input).await,
            "conversation" => self.call_conversation(plugin_id, operation, input).await,
            "collaboration" | "workspace" => self
                .collaboration
                .call(plugin_id, capability, operation, input)
                .await
                .map_err(|error| broker_error(error.code(), error)),
            "artifact" if operation == "readText" || operation == "writeText" => Err(broker_error(
                "artifact_not_found",
                "Artifact text is only available on an editor surface session",
            )),
            "blob" => crate::blob_store::dispatch_plugin_blob(plugin_id, operation, &input),
            "log" => Ok(json!({})),
            "plugin.self" => {
                self.call_plugin_self(plugin_id, generation, operation, input)
                    .await
            }
            "storage" | "storage.kv" | "secrets" | "secret" | "secret.keep" | "files" | "fs"
            | "fs.read" | "fs.write" | "network" | "net" | "net.fetch" | "net.websocket"
            | "env" | "env.read" | "events" | "agent" | "app" => {
                self.call_plugin_data(plugin_id, generation, capability, operation, input)
                    .await
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("{capability}.{operation} is not exposed by the Host capability broker"),
            )),
        }
    }
}

pub(super) fn capability_matches(granted: &str, requested_key: &str, domain: &str) -> bool {
    let granted = granted.trim();
    granted == "*"
        || granted == domain
        || granted == format!("{domain}.*")
        || granted == requested_key
        || (domain == "files"
            && matches!(
                granted,
                "fs.*" | "files.rw" | "files.readwrite" | "workspace.files" | "storage.files"
            ))
        || (domain == "files"
            && requested_key == "files.write"
            && matches!(granted, "fs.write" | "files.write"))
        || (domain == "files"
            && requested_key != "files.write"
            && matches!(
                granted,
                "fs.read"
                    | "files.read"
                    | "files.ro"
                    | "files.readonly"
                    | "fs.write"
                    | "files.write"
            ))
        || (domain == "network"
            && requested_key == "network.fetch"
            && matches!(granted, "net.*" | "net" | "net.fetch" | "network.fetch"))
        || (domain == "network"
            && requested_key == "network.websocket"
            && matches!(
                granted,
                "net.*" | "net" | "net.websocket" | "network.websocket"
            ))
        || (domain == "secrets"
            && matches!(
                granted,
                "secret.*" | "secret" | "secret.keep" | "secrets.keep"
            ))
        || (domain == "storage"
            && requested_key.starts_with("storage.kv")
            && matches!(granted, "storage.kv" | "storage.kv.*"))
        || (domain == "env" && matches!(granted, "env.read" | "env.*" | "env"))
}

pub(super) fn broker_error(
    code: &'static str,
    message: impl std::fmt::Display,
) -> crate::WorkerHostError {
    crate::WorkerHostError::broker(code, message)
}
