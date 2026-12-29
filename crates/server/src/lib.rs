//! Headless Dimo server composition and transport adapters.

mod account_link;
mod agent_install;
mod auth;
mod automation_runtime;
pub mod automation_store;
pub mod bot_reply_router;
pub mod bot_runtime;
pub mod bot_turn_queue;
pub mod browser_mcp_tools;
mod chat_inbound;
mod chat_notify;
mod cli;
mod companion_session;
mod composition;
mod config;
pub mod connector_oauth;
pub mod connector_providers;
pub mod connector_quick_connect;
mod data_dir_adoption;
mod delegation_runtime;
pub mod desktop;
mod domains;
pub mod dto;
pub mod e2ee;
pub mod google_setup_run;
mod host;
mod host_core;
mod host_ops;
mod host_runtime;
mod host_token;
pub mod http_client;
#[cfg(test)]
#[path = "../tests/support/locale.rs"]
mod locale_test_support;
pub mod mcp_oauth;
mod pairing_cli;
mod plugin_artifact;
mod preview_proxy;
mod product_mcp;
mod pulse_connectors;
mod pulse_dispatch;
mod pulse_http;
mod pulse_outbox;
mod pulse_runtime;
mod rate_limit_failover;
mod remote_mcp_forwarder;
mod remote_screen;
mod runtime;
mod secret_routes;
pub mod tls_dual_mode;
mod token_store;
mod transport_session;
mod update;
mod weixin_ilink;
mod ws;
pub mod ws_ticket;

pub use agent_install::{
    AgentCatalogEntry, AgentCatalogGroup, install_agent_unattended, install_resolved_plan,
    plan_host_agent_install, plan_host_agent_install_with_overlay, run_agents_command,
};
pub use auth::{
    AuthClock, AuthStoreError, AuthenticatedCredential, CredentialKind, PairedDeviceRecord,
    ServerAuth, ServerCredentials, ServerToken, ServerTokenError, SqliteServerAuth,
    SystemAuthClock, TrustWebRtcDeviceRequest, compute_sas_code, verify_peer_dtls_fingerprint,
};
pub use automation_runtime::HeadlessAutomationRuntime;
pub use chat_inbound::{
    chat_channel_connection_states, connect_chat_channel, disconnect_chat_channel,
    post_event_webhooks,
};
pub use chat_notify::{ChatDeliveryPublisher, notify_conversation_event};
pub use cli::{
    AgentsCommand, ConnectivityCommand, LaunchCommand, PairingCommand, ParseError, ParsedArgs,
    ServerLaunch, format_host_console, parse_args, usage,
};

pub async fn run_connectivity_command(command: ConnectivityCommand) -> std::process::ExitCode {
    match command {
        ConnectivityCommand::Login => host::connectivity::account_daemon::run_login_command().await,
        ConnectivityCommand::Logout => {
            host::connectivity::account_daemon::run_logout_command().await
        }
        ConnectivityCommand::Status | ConnectivityCommand::TunnelList => {
            host::connectivity::account_daemon::run_status_command().await
        }
        ConnectivityCommand::TunnelAddUrl {
            url,
            label,
            skip_probe,
        } => {
            host::connectivity::account_daemon::run_tunnel_add_url_command(url, label, skip_probe)
                .await
        }
        ConnectivityCommand::TunnelRemoveUrl { id_or_url } => {
            host::connectivity::account_daemon::run_tunnel_remove_url_command(id_or_url).await
        }
    }
}
pub use bot_runtime::BotRuntime;
pub use companion_session::CompanionSessionAdapter;
pub use composition::{
    HeadlessServer, ReadyServerInfo, ServerBootstrapConfig, ServerBootstrapError,
};
pub use config::{EmbeddedAsset, ListenPolicyError, ServerConfig, StaticAssetResolver};
pub use conversations as dimo_conversations;
pub use data_dir_adoption::{
    DataDirAdoptionOutcome, adopt_legacy_data_dir, evacuate_user_data_before_app_update,
    log_data_dir_adoption, reconcile_migrated_data_dir_paths,
};
pub use delegation_runtime::{
    BotPreambleDeps, BotRelayInjectionConfig, BotSessionIdentity, BotSessionLookup,
    BotSessionRegistry, DimoDelegationInjector, SpaceSessionLookup,
    build_bot_coordinator_turn_blocks, with_bot_session_mcp_scope,
};
pub use domains::ServerApplicationDomains;
pub use host::{
    HostEvent, HostEventBus, account_flow,
    catalog::system::init_system_proxy,
    collaboration::HostCollaborationHost,
    connectivity::host_identity,
    events::{
        BOT_V2_HOST_EVENT, COLLABORATION_SPACE_CHANGED_EVENT, DurableWakeTarget,
        HOST_EVENT_CHANNELS, PROJECT_LINKS_CHANGED_EVENT, ProjectLinksChanged,
        SESSION_EXTRA_DIRECTORIES_CHANGED_EVENT, SessionExtraDirectoriesChanged,
        TerminalBridgeRegistry, WORKSPACE_REPOS_CHANGED_EVENT, WorkspaceReposChanged,
        current_host_events,
    },
    local_history::assemble_local_history_scan_page,
    native, patch_stream_channel, patch_stream_subscribe_command, patch_stream_task_key,
    plugin_conversation::HostPluginConversationHost,
    project_summary_stream::{
        PROJECT_SUMMARIES_CHANNEL, ProjectSummariesEvent, ProjectSummariesSnapshot,
        ProjectSummaryEntry,
    },
    provider_bind::HostProviderPresetHost,
    remote_profiles::FileRemoteProfileHost,
};
pub use host_core::host_application_core;
pub use host_runtime::{AutomationOwnership, HostRuntime, HostRuntimeParts};
pub use host_token::{
    HOST_TOKEN_FILE, host_token_path, issue_host_token, read_host_token, resolve_console_token,
    write_host_token,
};
pub use pairing_cli::{
    PairingCliError, format_pairing_console, issue_host_pairing, run_pairing_command,
};
pub use preview_proxy::{
    PreviewProxyRegistry, PreviewRegistrationError, start_loopback_preview_proxy,
};
pub use product_mcp::{
    ProductMcpCommandHost, ProductMcpSessionLookup, bot_coordinator_scopes,
    bot_coordinator_token_permissions, bot_worker_scopes, bot_worker_token_permissions,
    register_product_mcp_gateway, start_product_mcp_gateway,
    start_product_mcp_gateway_with_orchestration,
    start_product_mcp_gateway_with_orchestration_and_secrets,
};
pub use pulse_connectors::{bridge_feishu_inbound_to_pulse, trigger_pulse_poll_for_source};
pub use pulse_runtime::PULSE_DECK_CHANGED_EVENT;

pub fn start_chat_inbound(
    pool: sqlx::SqlitePool,
    conversations: conversations::ConversationContext,
) -> tokio::task::JoinHandle<()> {
    dimo_conversations::member_memory::spawn_memory_distiller(
        pool.clone(),
        std::time::Duration::from_secs(120),
    );
    chat_inbound::start_chat_inbound(pool, conversations)
}

pub async fn refresh_official_product_runtime(
    plane: &plugins::PluginControlPlane,
    broker: &delegation::DelegationBroker,
    config: &services::services::config::Config,
) -> Result<(), application::ApplicationError> {
    host::plugin_projections::refresh_official_product_runtime_with(plane, broker, config).await
}

pub async fn reconcile_disabled_and_uninstalled_plugin_projections(
    plane: &plugins::PluginControlPlane,
) {
    host::plugin_projections::reconcile_disabled_and_uninstalled_plugin_projections(plane).await;
}

pub fn apply_host_multi_agent_setting(
    gate: &plugins::OfficialMcpRuntime,
    broker: Option<&delegation::DelegationBroker>,
    config: &services::services::config::Config,
) {
    host::plugin_projections::apply_host_multi_agent(gate, broker, config);
}
pub use runtime::{ServerRuntime, set_extra_browser_origins, set_published_reachability};
pub use token_store::{ProvisionedToken, SqliteTokenHashStore};
pub use transport_session::{
    IDEMPOTENCY_TTL_SECONDS, RtcPeerEngine, SqliteIdempotencyLedger, TransportSession,
    TransportSessionTelemetry,
};
pub use update::{HostUpgradeError, HostUpgradePlan, apply_host_upgrade, plan_host_upgrade};
pub use weixin_ilink::{
    WeixinQrcodeInfo, WeixinQrcodeStatus, weixin_check_qrcode, weixin_get_qrcode,
};
pub mod bot_mcp_relay;
pub mod bot_mcp_tools;
