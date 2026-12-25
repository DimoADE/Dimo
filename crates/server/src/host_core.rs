use std::sync::Arc;

use application::{
    ApplicationCore, ApplicationError, CancelConversationTurn, ConversationExecutionPort,
    ConversationSessionExecutionPort, RespondConversationPermission, RespondConversationQuestion,
    SqliteConversationRepository, StartConversationTurn, WorkflowStoreExecutionPort,
};
use async_trait::async_trait;
use conversations::ConversationContext;
use deployment::Deployment;
use plugins::PluginControlPlane;
use services::services::agent_management_runtime::AgentManagementRuntimeState;
use sqlx::SqlitePool;

use crate::{
    ServerApplicationDomains,
    automation_runtime::HeadlessAutomationRuntime,
    host::events::{HostEventBus, TerminalBridgeRegistry},
    host_runtime::AutomationOwnership,
};

struct PluginAwareConversationExecution {
    inner: ConversationSessionExecutionPort,
    plugin_control_plane: Arc<PluginControlPlane>,
    rate_limit_recovery: Arc<agents::rate_limit_recovery::UsageLimitRecovery>,
}

#[async_trait]
impl ConversationExecutionPort for PluginAwareConversationExecution {
    async fn start_turn(
        &self,
        mut request: StartConversationTurn,
    ) -> Result<conversations::ConversationTurnSnapshot, ApplicationError> {
        let mut action_prompts = Vec::new();
        for invocation in &request.workflow_refs {
            let action = self
                .plugin_control_plane
                .resolve_action(&invocation.plugin_id, &invocation.workflow_id)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
            action_prompts.extend(action.prompt_blocks.into_iter().map(|block| match block {
                plugins::PromptBlock::Text { text } => text,
            }));
        }
        if !action_prompts.is_empty() {
            let mut prompt = Vec::with_capacity(action_prompts.len() + 1);
            if !request.text.trim().is_empty() {
                prompt.push(request.text);
            }
            prompt.extend(action_prompts);
            request.text = prompt.join("\n");
        }
        self.inner.start_turn(request).await
    }

    async fn respond_permission(
        &self,
        request: RespondConversationPermission,
    ) -> Result<(), ApplicationError> {
        self.inner.respond_permission(request).await
    }

    async fn respond_question(
        &self,
        request: RespondConversationQuestion,
    ) -> Result<(), ApplicationError> {
        self.inner.respond_question(request).await
    }

    async fn cancel_turn(&self, request: CancelConversationTurn) -> Result<(), ApplicationError> {
        self.inner.cancel_turn(request).await
    }

    async fn close_conversation(
        &self,
        conversation_id: uuid::Uuid,
        reason: Option<String>,
    ) -> Result<(), ApplicationError> {
        self.rate_limit_recovery.cancel_wait(conversation_id);
        self.inner.close_conversation(conversation_id, reason).await
    }

    async fn steer(
        &self,
        request: conversations::ConversationSteerInput,
    ) -> Result<conversations::ConversationSteeringReceipt, ApplicationError> {
        self.inner.steer(request).await
    }

    async fn submit_input(
        &self,
        request: conversations::SubmitConversationInput,
    ) -> Result<conversations::ConversationInputSubmission, ApplicationError> {
        for invocation in &request.payload.workflow_refs {
            self.plugin_control_plane
                .resolve_action(&invocation.plugin_id, &invocation.workflow_id)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        }
        self.inner.submit_input(request).await
    }

    async fn list_inputs(
        &self,
        conversation_id: uuid::Uuid,
    ) -> Result<Vec<conversations::ConversationInputView>, ApplicationError> {
        self.inner.list_inputs(conversation_id).await
    }

    async fn update_input(
        &self,
        request: conversations::UpdateConversationInput,
    ) -> Result<conversations::ConversationInputView, ApplicationError> {
        self.inner.update_input(request).await
    }

    async fn reorder_input(
        &self,
        request: conversations::ReorderConversationInput,
    ) -> Result<conversations::ConversationInputView, ApplicationError> {
        self.inner.reorder_input(request).await
    }

    async fn cancel_input(
        &self,
        request: conversations::CancelConversationInput,
    ) -> Result<conversations::ConversationInputView, ApplicationError> {
        self.inner.cancel_input(request).await
    }

    async fn set_input_editing(
        &self,
        request: application::SetConversationInputEditingRequest,
    ) -> Result<conversations::ConversationInputView, ApplicationError> {
        self.inner.set_input_editing(request).await
    }

    async fn list_relations(
        &self,
        conversation_id: uuid::Uuid,
    ) -> Result<Vec<conversations::ConversationRelationView>, ApplicationError> {
        self.inner.list_relations(conversation_id).await
    }

    async fn submit_feedback(
        &self,
        request: application::SubmitConversationFeedback,
    ) -> Result<application::ConversationLiveFeedbackNote, ApplicationError> {
        self.inner.submit_feedback(request).await
    }

    async fn list_feedback(
        &self,
        conversation_id: uuid::Uuid,
    ) -> Result<Vec<application::ConversationLiveFeedbackNote>, ApplicationError> {
        self.inner.list_feedback(conversation_id).await
    }

    async fn salvage_feedback(
        &self,
        conversation_id: uuid::Uuid,
        note_id: &str,
    ) -> Result<application::ConversationLiveFeedbackNote, ApplicationError> {
        self.inner.salvage_feedback(conversation_id, note_id).await
    }

    async fn dismiss_feedback(
        &self,
        conversation_id: uuid::Uuid,
        note_id: &str,
    ) -> Result<application::ConversationLiveFeedbackNote, ApplicationError> {
        self.inner.dismiss_feedback(conversation_id, note_id).await
    }

    async fn set_session_mode(
        &self,
        conversation_id: uuid::Uuid,
        mode_id: String,
    ) -> Result<(), ApplicationError> {
        self.inner.set_session_mode(conversation_id, mode_id).await
    }

    async fn set_session_config_option(
        &self,
        conversation_id: uuid::Uuid,
        key: String,
        value: serde_json::Value,
    ) -> Result<(), ApplicationError> {
        self.inner
            .set_session_config_option(conversation_id, key, value)
            .await
    }
}

/// Shared Application Core used by `dimo-server` and the desktop remote listener.
#[allow(clippy::too_many_arguments)]
pub fn host_application_core(
    pool: SqlitePool,
    conversations: ConversationContext,
    plugin_control_plane: Arc<PluginControlPlane>,
    companion_memory: Option<std::sync::Arc<delegation::InMemoryCompanionFeatures>>,
    preview_host: Arc<dyn plugins::PluginPreviewHost>,
    capability_broker: Arc<plugins::HostCapabilityBroker>,
    host_call: Arc<plugins::PluginHostCall>,
    app_surfaces: Arc<plugins::PluginAppSurfaceHost>,
    preview_proxy: crate::PreviewProxyRegistry,
    automation: HeadlessAutomationRuntime,
    automation_ownership: AutomationOwnership,
    deployment: Arc<local_deployment::LocalDeployment>,
    runtime_root: std::path::PathBuf,
    worker_runtime: Arc<plugins::PluginWorkerRuntimeProvider>,
    events: Arc<HostEventBus>,
    terminal_bridges: Arc<TerminalBridgeRegistry>,
    agent_management_runtime: Arc<AgentManagementRuntimeState>,
    delegation_broker: Option<Arc<delegation::DelegationBroker>>,
) -> ApplicationCore<SqliteConversationRepository> {
    host_application_core_with_outbox_policy(
        pool,
        conversations,
        plugin_control_plane,
        companion_memory,
        preview_host,
        capability_broker,
        host_call,
        app_surfaces,
        preview_proxy,
        automation,
        automation_ownership,
        deployment,
        runtime_root,
        worker_runtime,
        events,
        terminal_bridges,
        agent_management_runtime,
        delegation_broker,
        None,
        None,
        false,
    )
    .0
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn host_application_core_with_outbox_policy(
    pool: SqlitePool,
    conversations: ConversationContext,
    plugin_control_plane: Arc<PluginControlPlane>,
    companion_memory: Option<std::sync::Arc<delegation::InMemoryCompanionFeatures>>,
    preview_host: Arc<dyn plugins::PluginPreviewHost>,
    capability_broker: Arc<plugins::HostCapabilityBroker>,
    host_call: Arc<plugins::PluginHostCall>,
    app_surfaces: Arc<plugins::PluginAppSurfaceHost>,
    preview_proxy: crate::PreviewProxyRegistry,
    automation: HeadlessAutomationRuntime,
    automation_ownership: AutomationOwnership,
    deployment: Arc<local_deployment::LocalDeployment>,
    runtime_root: std::path::PathBuf,
    worker_runtime: Arc<plugins::PluginWorkerRuntimeProvider>,
    events: Arc<HostEventBus>,
    terminal_bridges: Arc<TerminalBridgeRegistry>,
    agent_management_runtime: Arc<AgentManagementRuntimeState>,
    delegation_broker: Option<Arc<delegation::DelegationBroker>>,
    browser_service: Option<Arc<browser_host::BrowserService>>,
    bots: Option<crate::bot_runtime::BotRuntime>,
    allow_loopback_outbox: bool,
) -> (
    ApplicationCore<SqliteConversationRepository>,
    Arc<ServerApplicationDomains>,
    Vec<tokio::task::JoinHandle<()>>,
) {
    let events_for_recovery = events.clone();
    let conversations_for_recovery = conversations.clone();
    let pool_for_recovery = pool.clone();
    let rate_limit_recovery = Arc::new(
        agents::rate_limit_recovery::UsageLimitRecovery::with_resume_callback(
            move |session_id, continuation_prompt| {
                events_for_recovery.emit(
                    format!("conversation-rate-limit:{session_id}"),
                    serde_json::json!({
                        "conversationId": session_id,
                        "kind": "rate_limit_auto_resume",
                        "continuationPrompt": continuation_prompt,
                    }),
                );
                let conv_ctx = conversations_for_recovery.clone();
                let resume_pool = pool_for_recovery.clone();
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        dispatch_rate_limit_auto_resume(
                            &resume_pool,
                            &conv_ctx,
                            session_id,
                            continuation_prompt,
                            None,
                        )
                        .await;
                    });
                }
            },
        ),
    );
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        spawn_rate_limit_observer(
            &handle,
            &conversations,
            pool.clone(),
            rate_limit_recovery.clone(),
            events.clone(),
        );
    }
    let bot_data_dir = runtime_root
        .parent()
        .and_then(|p| p.parent())
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| runtime_root.clone());
    let bots = bots.unwrap_or_else(|| {
        crate::bot_runtime::BotRuntime::build_sync(
            pool.clone(),
            conversations.clone(),
            &bot_data_dir,
            events.clone(),
        )
    });
    if bots.global_default_agent().is_none()
        && let Ok(cfg) = deployment.config().try_read()
    {
        bots.set_global_default_agent(Some(cfg.executor_profile.executor.clone()));
    }
    let domains = Arc::new(ServerApplicationDomains {
        pool: pool.clone(),
        plugin_updates: Arc::new(crate::host::plugin_updates::PluginUpdates::load(
            &runtime_root,
        )),
        plugin_control_plane: plugin_control_plane.clone(),
        preview_host,
        capability_broker,
        host_call,
        app_surfaces,
        preview_proxy,
        automation,
        automation_ownership: automation_ownership.clone(),
        pulse_engine: Arc::new(
            pulse::PulseEngine::with_pools(deployment.db().read_pool().clone(), pool.clone())
                .with_engine_active(automation_ownership.current()),
        ),
        conversations: conversations.clone(),
        deployment,
        data_dir: bot_data_dir,
        runtime_root,
        browser_service: browser_service
            .unwrap_or_else(|| Arc::new(browser_host::BrowserService::unavailable())),
        worker_runtime,
        events,
        terminal_bridges,
        agent_management_runtime,
        delegation_broker,
        prompt_enhancement: Arc::new(tokio::sync::Mutex::new(None)),
        rate_limit_recovery: rate_limit_recovery.clone(),
        side_chats: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
        allow_loopback_outbox,
        bots,
    });
    crate::pulse_connectors::register_pulse_domain_host(&domains);
    let background_tasks = vec![
        domains.spawn_plugin_updates(),
        domains.spawn_pulse_temporal_worker(),
    ];
    let companion = companion_memory.map(|memory| {
        std::sync::Arc::new(crate::companion_session::CompanionSessionAdapter::new(
            memory,
            conversations.clone(),
            plugin_control_plane.official_product_mcp_gate(),
        )) as std::sync::Arc<dyn application::CompanionSessionPort>
    });
    let execution = Arc::new(PluginAwareConversationExecution {
        inner: ConversationSessionExecutionPort::with_companion(conversations.clone(), companion),
        plugin_control_plane,
        rate_limit_recovery,
    });
    let workflows = Arc::new(WorkflowStoreExecutionPort::with_conversations(
        pool.clone(),
        conversations,
    ));
    let read_pool = domains.deployment.db().reader().as_pool().clone();
    let core = ApplicationCore::with_all_ports(
        SqliteConversationRepository::new(pool).with_read_pool(read_pool),
        execution,
        Arc::clone(&domains),
        workflows,
    );
    (core, domains, background_tasks)
}

async fn dispatch_rate_limit_auto_resume(
    pool: &SqlitePool,
    conv_ctx: &ConversationContext,
    conversation_id: uuid::Uuid,
    continuation_prompt: String,
    override_provider_instance_id: Option<Option<String>>,
) {
    let Ok(Some(conversation)) =
        db::models::conversation::ConversationRecord::find_by_id(pool, conversation_id).await
    else {
        return;
    };
    if conversation.deleted_at.is_some()
        || matches!(
            conversation.status,
            db::models::session::SessionStatus::Archived | db::models::session::SessionStatus::Done
        )
    {
        return;
    }
    let Ok(Some(session)) = db::models::session::Session::find_by_id(pool, conversation_id).await
    else {
        return;
    };
    let raw_agent =
        match db::models::conversation::ConversationAgentBindingRecord::latest_for_conversation(
            pool,
            conversation_id,
        )
        .await
        {
            Ok(Some(binding)) => Some(binding.agent_id.as_str().to_string()),
            _ => session.executor.clone(),
        };
    let Some(raw_agent) = raw_agent else {
        return;
    };
    let Ok(agent_id) = agents::AgentId::parse(&raw_agent) else {
        return;
    };
    let effective_provider_instance_id = override_provider_instance_id
        .unwrap_or_else(|| session.provider_instance_id.clone());
    let _ = conversations::ConversationSessionService::new(conv_ctx.clone())
        .start_turn(conversations::ConversationStartTurnInput {
            continuation_policy: None,
            expected_binding_revision: None,
            agent_id,
            workspace_id: session.workspace_id,
            conversation_id,
            executor_profile_id: None,
            text: continuation_prompt,
            display_text: None,
            images: Vec::new(),
            mode_override: None,
            config_overrides: Vec::new(),
            workflow_refs: Vec::new(),
            file_refs: Vec::new(),
            internal_prompt_contributions: Vec::new(),
            queued_input_claim: None,
            operation_id: Some(uuid::Uuid::new_v4()),
            collaboration_origin: None,
            provider_instance_id: effective_provider_instance_id,
            visibility: agents::ConversationInputVisibility::User,
            internal_event_kind: None,
        })
        .await;
}

async fn resolve_rate_limit_engine_id(
    runtime: Option<&agents::AgentRuntime>,
    pool: &SqlitePool,
    connection_id: agents::AgentConnectionId,
    conversation_id: uuid::Uuid,
) -> String {
    if let Some(runtime) = runtime
        && let Some(agent_id) = runtime.connection_agent_id(connection_id).await
    {
        return agent_id.into_string();
    }
    if let Ok(Some(binding)) =
        db::models::conversation::ConversationAgentBindingRecord::latest_for_conversation(
            pool,
            conversation_id,
        )
        .await
    {
        return binding.agent_id.into_string();
    }
    if let Ok(Some(session)) = db::models::session::Session::find_by_id(pool, conversation_id).await
        && let Some(executor) = session.executor
        && !executor.trim().is_empty()
    {
        return executor;
    }
    "unknown".to_string()
}

/// Spawns a background observer that feeds live `AgentEvent::SessionInfoUpdated`
/// rate-limit patches into `UsageLimitRecovery` and broadcasts lifecycle updates on
/// `conversation-rate-limit:{conversation_id}`.
fn spawn_rate_limit_observer(
    handle: &tokio::runtime::Handle,
    conversations: &ConversationContext,
    pool: SqlitePool,
    rate_limit_recovery: Arc<agents::rate_limit_recovery::UsageLimitRecovery>,
    events: Arc<HostEventBus>,
) {
    let mut rx = conversations.agent_runtime.subscribe_events();
    let weak_runtime = Arc::downgrade(&conversations.agent_runtime);
    let conv_ctx = conversations.clone();
    handle.spawn(async move {
        loop {
            let envelope = match rx.recv().await {
                Ok(envelope) => envelope,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            let agents::AgentEvent::SessionInfoUpdated { ref patch } = envelope.event else {
                continue;
            };
            let Some(session_id) = envelope.session_id else {
                continue;
            };
            if agents::transcript_target::is_retired(envelope.connection_id) {
                continue;
            }
            let Some((decision, _)) =
                crate::host::rewind_and_recovery::classify_rate_limit_patch(patch)
            else {
                continue;
            };
            let conversation_id = session_id.0;
            let engine_id = resolve_rate_limit_engine_id(
                weak_runtime.upgrade().as_deref(),
                &pool,
                envelope.connection_id,
                conversation_id,
            )
            .await;
            if let Some(failover) =
                crate::rate_limit_failover::attempt_rate_limit_account_failover(
                    &pool,
                    &rate_limit_recovery,
                    &events,
                    conversation_id,
                    &engine_id,
                    patch,
                )
                .await
            {
                let next_instance = db::models::session::normalize_provider_instance_id(Some(
                    &failover.to_instance_id,
                ));
                let resume_pool = pool.clone();
                let resume_ctx = conv_ctx.clone();
                tokio::spawn(async move {
                    dispatch_rate_limit_auto_resume(
                        &resume_pool,
                        &resume_ctx,
                        conversation_id,
                        failover.continuation_prompt,
                        Some(next_instance),
                    )
                    .await;
                });
                continue;
            }
            let _ = decision;
            crate::host::rewind_and_recovery::process_rate_limit_patch(
                &rate_limit_recovery,
                &events,
                conversation_id,
                &engine_id,
                patch,
            );
        }
    });
}
