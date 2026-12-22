use std::sync::Arc;

use application::{
    AdapterCapabilities, ApplicationCore, CommandRegistry, SqliteConversationRepository,
};
use conversations::ConversationContext;
use deployment::Deployment;
use plugins::PluginControlPlane;
use services::services::agent_management_runtime::AgentManagementRuntimeState;
use sqlx::SqlitePool;

use crate::{
    HeadlessAutomationRuntime, PreviewProxyRegistry,
    host::events::{HostEventBus, TerminalBridgeRegistry},
    host_core::host_application_core_with_outbox_policy,
};

/// Live Automation Engine ownership. Desktop reads the process lease registry;
/// headless Server snapshots the acquire result.
#[derive(Clone)]
pub struct AutomationOwnership {
    check: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl AutomationOwnership {
    pub fn fixed(value: bool) -> Self {
        Self {
            check: Arc::new(move || value),
        }
    }

    pub fn from_fn(check: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self {
            check: Arc::new(check),
        }
    }

    pub fn current(&self) -> bool {
        (self.check)()
    }
}

/// Long-lived Host seam shared by desktop AppState and Headless Server.
#[derive(Clone)]
pub struct HostRuntime {
    pub core: Arc<ApplicationCore<SqliteConversationRepository>>,
    pub commands: CommandRegistry<SqliteConversationRepository>,
    pub events: Arc<HostEventBus>,
    pub terminal_bridges: Arc<TerminalBridgeRegistry>,
    pub preview_proxy: PreviewProxyRegistry,
    pub adapter: AdapterCapabilities,
    pub automation_ownership: AutomationOwnership,
    pub agent_management_runtime: Arc<AgentManagementRuntimeState>,
    pub plugin_control_plane: Arc<PluginControlPlane>,
    pub bots: crate::bot_runtime::BotRuntime,
    pub(crate) domains: Arc<crate::ServerApplicationDomains>,
    pub secret_vault: Arc<delegation::SecretVault>,
    background_tasks: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

pub struct HostRuntimeParts {
    pub pool: SqlitePool,
    pub conversations: ConversationContext,
    pub plugin_control_plane: Arc<PluginControlPlane>,
    pub companion_memory: Option<Arc<delegation::InMemoryCompanionFeatures>>,
    pub preview_host: Arc<dyn plugins::PluginPreviewHost>,
    pub capability_broker: Arc<plugins::HostCapabilityBroker>,
    pub host_call: Arc<plugins::PluginHostCall>,
    pub app_surfaces: Arc<plugins::PluginAppSurfaceHost>,
    pub preview_proxy: PreviewProxyRegistry,
    pub automation: HeadlessAutomationRuntime,
    pub automation_ownership: AutomationOwnership,
    pub deployment: Arc<local_deployment::LocalDeployment>,
    pub runtime_root: std::path::PathBuf,
    pub worker_runtime: Arc<plugins::PluginWorkerRuntimeProvider>,
    pub adapter: AdapterCapabilities,
    pub events: Option<Arc<HostEventBus>>,
    pub terminal_bridges: Option<Arc<TerminalBridgeRegistry>>,
    pub agent_management_runtime: Option<Arc<AgentManagementRuntimeState>>,
    pub conversation_host: Option<Arc<crate::HostPluginConversationHost>>,
    pub delegation_broker: Option<Arc<delegation::DelegationBroker>>,
    pub browser_service: Option<Arc<browser_host::BrowserService>>,
    pub bots: Option<crate::bot_runtime::BotRuntime>,
    pub shutdown_notify: Option<Arc<tokio::sync::Notify>>,
}

impl HostRuntime {
    pub fn build(parts: HostRuntimeParts) -> Self {
        Self::build_with_outbox_policy(parts, false)
    }

    pub(crate) fn build_with_outbox_policy(
        parts: HostRuntimeParts,
        allow_loopback_outbox: bool,
    ) -> Self {
        let events = parts
            .events
            .unwrap_or_else(|| Arc::new(HostEventBus::new()));
        let terminal_bridges = parts
            .terminal_bridges
            .unwrap_or_else(|| Arc::new(TerminalBridgeRegistry::new()));
        let plugin_control_plane = parts.plugin_control_plane.clone();
        let agent_management_runtime = parts
            .agent_management_runtime
            .unwrap_or_else(|| Arc::new(AgentManagementRuntimeState::default()));
        let shutdown = parts
            .shutdown_notify
            .unwrap_or_else(|| Arc::new(tokio::sync::Notify::new()));
        let mut background_tasks = Vec::new();
        {
            let db_service = parts.deployment.db();
            conversations::register_acp_replay_history_probe(db_service.reader().clone());
            conversations::register_projection_repair_hook(db_service.writer().clone());
            if tokio::runtime::Handle::try_current().is_ok() {
                let backfill_handle = conversations::spawn_legacy_jsonl_backfill_worker(
                    db_service.reader().clone(),
                    db_service.writer().clone(),
                );
                let backfill_abort = backfill_handle.abort_handle();
                let backfill_shutdown = Arc::clone(&shutdown);
                let backfill_shutdown_watcher = tokio::spawn(async move {
                    backfill_shutdown.notified().await;
                    backfill_abort.abort();
                });
                background_tasks.push(backfill_handle);
                background_tasks.push(backfill_shutdown_watcher);
                background_tasks.push(conversations::spawn_periodic_event_folding_worker(
                    db_service.reader().clone(),
                    db_service.writer().clone(),
                    Arc::clone(&shutdown),
                ));
            }
        }
        let secret_vault = parts
            .delegation_broker
            .as_ref()
            .map(|broker| broker.secret_vault())
            .unwrap_or_else(|| Arc::new(delegation::SecretVault::new()));
        let (core, domains, domain_tasks) = host_application_core_with_outbox_policy(
            parts.pool,
            parts.conversations,
            parts.plugin_control_plane,
            parts.companion_memory,
            parts.preview_host,
            parts.capability_broker,
            parts.host_call,
            parts.app_surfaces,
            parts.preview_proxy.clone(),
            parts.automation,
            parts.automation_ownership.clone(),
            parts.deployment,
            parts.runtime_root,
            parts.worker_runtime,
            events.clone(),
            terminal_bridges.clone(),
            agent_management_runtime.clone(),
            parts.delegation_broker,
            parts.browser_service,
            parts.bots,
            allow_loopback_outbox,
        );
        background_tasks.extend(domain_tasks);
        let bots = domains.bots.clone();
        let core = Arc::new(core);
        if let Some(conversation_host) = parts.conversation_host {
            conversation_host.attach_core(core.clone());
        }
        background_tasks.extend(spawn_plugin_contribution_bridge(
            plugin_control_plane.clone(),
            events.clone(),
        ));
        Self {
            commands: CommandRegistry::from_core(core.clone()),
            core,
            events,
            terminal_bridges,
            preview_proxy: parts.preview_proxy,
            adapter: parts.adapter,
            automation_ownership: parts.automation_ownership,
            agent_management_runtime,
            plugin_control_plane,
            bots,
            domains,
            secret_vault,
            background_tasks: Arc::new(std::sync::Mutex::new(background_tasks)),
        }
    }

    pub(crate) fn take_background_tasks(&self) -> Vec<tokio::task::JoinHandle<()>> {
        self.background_tasks
            .lock()
            .map(|mut tasks| std::mem::take(&mut *tasks))
            .unwrap_or_default()
    }

    pub fn capability_scopes(&self) -> Vec<&'static str> {
        application::DomainCommand::derived_capability_scopes(self.adapter)
    }

    /// Capabilities advertised to paired clients. Desktop-shell bits never leave
    /// the local App process (ADR-0007 / ADR-0078).
    pub fn remote_capability_scopes(&self) -> Vec<&'static str> {
        self.capability_scopes()
            .into_iter()
            .filter(|scope| *scope != "desktop.tauri")
            .collect()
    }
}

fn spawn_plugin_contribution_bridge(
    control_plane: Arc<PluginControlPlane>,
    events: Arc<HostEventBus>,
) -> Vec<tokio::task::JoinHandle<()>> {
    let internal_events = events.clone();
    let t1 = tokio::spawn(async move {
        let mut rx = conversations::subscribe_internal_messages();
        loop {
            match rx.recv().await {
                Ok(message) => internal_events.emit("plugin-internal-message", message),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let after_turn_events = events.clone();
    let t2 = tokio::spawn(async move {
        let mut rx = conversations::subscribe_after_turn_events();
        loop {
            match rx.recv().await {
                Ok(after_turn) => after_turn_events.emit("conversation-after-turn", after_turn),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let runtime_events = events.clone();
    let t3 = tokio::spawn(async move {
        let mut rx = conversations::subscribe_runtime_events();
        loop {
            match rx.recv().await {
                Ok(runtime_event) => {
                    runtime_events.emit("conversation-runtime-event", runtime_event)
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let plugin_toast_events = events.clone();
    let t4 = tokio::spawn(async move {
        let mut rx = plugins::subscribe_plugin_toasts();
        loop {
            match rx.recv().await {
                Ok(toast) => plugin_toast_events.emit("plugin-notify-toast", toast),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    let t6 = crate::host::plugin_session_mcp::watch_shared_copies(control_plane.clone());
    let t5 = tokio::spawn(async move {
        let mut changes = control_plane.subscribe_catalog_changes();
        loop {
            match changes.recv().await {
                Ok(generation) => events.emit("plugin-contributions-changed", generation),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    vec![t1, t2, t3, t4, t5, t6]
}
