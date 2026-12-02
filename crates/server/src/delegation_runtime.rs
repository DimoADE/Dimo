use std::{collections::HashMap, path::PathBuf, sync::Arc};

use agents::{
    AgentConnectionStatus, AgentEvent, AgentId, AgentRuntime, AgentSessionConfigOverride,
    CompanionInjection, CompanionInjectionContext, CompanionInjectionList, DelegationInjector,
    InjectedMcpServer, InjectedRemoteMcpServer, InjectedRemoteMcpTransport,
    events::DelegationResultSummary,
    ids::{AgentConnectionId, AgentSessionId},
};
use async_trait::async_trait;
use conversations::{
    ConversationContext, ConversationSessionService, CreateDelegatedConversation,
    ScopedConversationControl, create_delegated_conversation,
};
use db::models::session::Session;
use delegation::{
    AssistantReplyAccumulator, ChildStatusLookup, ChildStatusRecord, ConnectionSpawner,
    DelegationBroker, DelegationCompletedEvent, DelegationConfig, DelegationError,
    DelegationEventEmitter, DelegationLink, DelegationListener, DelegationMetaWriter,
    DelegationOutcome, DelegationService, DelegationStartedEvent, DepthLookup,
    InMemoryCompanionFeatures, ParentSessionLookup, ResolverEntry, SpawnerError, TaskStatus,
    TokenEntry, TokenPermissions, TokenRegistry, process_resolver_event,
};
use plugins::{
    OfficialMcpRuntime, SESSION_FEAT_ASK, SESSION_FEAT_FEEDBACK, SESSION_FEAT_SESSION_CONTROL,
    SESSION_FEAT_SESSIONS,
};
use sqlx::SqlitePool;
use tokio::{
    sync::{Mutex, broadcast::error::RecvError},
    task::JoinHandle,
};
use uuid::Uuid;

type ResolverMap = Arc<Mutex<HashMap<Uuid, ResolverEntry>>>;

static ACTIVE_ORCHESTRATION: std::sync::RwLock<
    Option<Arc<delegation::orchestration::OrchestrationService>>,
> = std::sync::RwLock::new(None);

pub(crate) fn active_orchestration_service()
-> Option<Arc<delegation::orchestration::OrchestrationService>> {
    ACTIVE_ORCHESTRATION.read().ok().and_then(|g| g.clone())
}

pub(crate) struct HeadlessDelegationRuntime {
    tasks: Vec<JoinHandle<()>>,
    _reactors: delegation::orchestration::DelegationReactors,
    service: Arc<DelegationService>,
}

impl HeadlessDelegationRuntime {
    pub(crate) async fn start(
        runtime: Arc<AgentRuntime>,
        pool: SqlitePool,
        conversation_context: ConversationContext,
        official_mcp: Arc<OfficialMcpRuntime>,
        events: Arc<crate::HostEventBus>,
        command_host: crate::ProductMcpCommandHost,
        data_dir: PathBuf,
    ) -> (Self, Arc<InMemoryCompanionFeatures>, Arc<DelegationBroker>) {
        let map = Arc::new(Mutex::new(HashMap::new()));
        let broker = Arc::new(DelegationBroker::new(
            Arc::new(RuntimeSpawner {
                runtime: runtime.clone(),
                pool: pool.clone(),
                context: conversation_context.clone(),
                map: map.clone(),
            }),
            Arc::new(DbDepthLookup { pool: pool.clone() }),
            Arc::new(DbChildStatusLookup { pool: pool.clone() }),
            Arc::new(NoopMetaWriter),
            Arc::new(RuntimeEventEmitter {
                runtime: runtime.clone(),
            }),
            DelegationConfig::default(),
        ));
        let tokens = Arc::new(TokenRegistry::new());
        {
            let official_mcp = official_mcp.clone();
            tokens.set_product_gate(move |product| match product {
                "delegation" => official_mcp.allow_delegation_mcp(),
                "session" => official_mcp.allow_session_mcp(),
                "workflow" | "pulse" | "superagent" => true,
                _ => false,
            });
        }
        let features = Arc::new(InMemoryCompanionFeatures::new());
        let socket_path = process_socket_path();
        runtime.install_delegation_injector(Arc::new(DimoDelegationInjector {
            tokens: tokens.clone(),
            socket_path: socket_path.clone(),
            official_mcp: official_mcp.clone(),
            locate_binary: utils::host_bin::locate_runnable_host_family_binary,
            space_session: DimoDelegationInjector::space_session_lookup(pool.clone()),
        }));
        let runtime_features = Arc::new(
            delegation::HostCompanionFeatures::new(
                features.clone(),
                pool.clone(),
                runtime.clone(),
                ScopedConversationControl::new(conversation_context.clone()),
            )
            .with_secret_vault(broker.secret_vault()),
        );
        runtime_features.set_collaboration_limits({
            let broker = broker.clone();
            move || {
                let config = broker.config_snapshot();
                delegation::CollaborationLimits {
                    since_days: config.conversation_list_default_days as i64,
                    delay_cap_hours: config.delay_max_hours as i64,
                    depth_limit: config.depth_limit,
                    max_active_children: config.max_active_children,
                }
            }
        });
        runtime_features.set_space_changed_listener({
            let events = events.clone();
            move |event| {
                events.emit(
                    crate::host::events::COLLABORATION_SPACE_CHANGED_EVENT,
                    event,
                );
            }
        });

        // Build unified SQLite Single-Authority OrchestrationService & reactors.
        let preparations = delegation::orchestration::ActivePreparations::default();
        let pending_permissions = delegation::orchestration::PendingPermissionStore::default();
        let orchestration_config = delegation::orchestration::OrchestrationConfig::default();
        let max_result_bytes = orchestration_config.max_result_bytes;
        let orchestration = Arc::new(delegation::orchestration::OrchestrationService::new(
            conversation_context.clone(),
            runtime.clone(),
            preparations.clone(),
            pending_permissions.clone(),
            features.clone(),
            orchestration_config,
        ));
        let remote_forwarder: delegation::SharedRemoteForwarder = Arc::new(
            crate::remote_mcp_forwarder::PairedHostMcpForwarder::new(data_dir),
        );
        orchestration.set_remote_forwarder(remote_forwarder.clone());
        if let Ok(mut slot) = ACTIVE_ORCHESTRATION.write() {
            *slot = Some(orchestration.clone());
        }
        static ORCHESTRATION_BEFORE_TURN_INSTALLED: std::sync::Once = std::sync::Once::new();
        ORCHESTRATION_BEFORE_TURN_INSTALLED.call_once(|| {
            let official_mcp_for_hook = official_mcp.clone();
            delegation::install_orchestration_before_turn_hook(pool.clone(), move || {
                official_mcp_for_hook.allow_delegation_mcp()
            });
        });
        let reactors = delegation::orchestration::spawn_orchestration_reactors(
            conversation_context.clone(),
            runtime.clone(),
            preparations.clone(),
            pending_permissions,
            max_result_bytes,
        );
        let reconciler_task = tokio::spawn(
            delegation::orchestration::run_startup_reconciler_with_remote(
                conversation_context,
                Some(runtime.clone()),
                Some(preparations),
                Some(remote_forwarder),
                max_result_bytes,
            ),
        );

        let listener = Arc::new(DelegationListener::new_with_features(
            broker.clone(),
            tokens.clone(),
            Arc::new(RuntimeParentLookup {
                runtime: runtime.clone(),
            }),
            runtime_features,
        ));
        let listen_path = socket_path.clone();
        // Bind the loopback MCP HTTP gateway synchronously before returning so
        // `official_mcp.http_base()` is always populated before any Agent session
        // starts or native MCP sync runs.
        if let Err(error) = crate::start_product_mcp_gateway_with_orchestration_and_secrets(
            listener.clone(),
            tokens.clone(),
            official_mcp.clone(),
            Arc::new(RuntimeConversationLookup {
                runtime: runtime.clone(),
                pool: pool.clone(),
            }),
            command_host,
            Some(orchestration),
            broker.secret_vault(),
        )
        .await
        {
            tracing::warn!(%error, "product MCP HTTP gateway failed to bind");
        }
        let service = DelegationService::new(listener.clone(), listen_path);
        DelegationService::install(service.clone());
        let start_service = service.clone();
        let listener_task = tokio::spawn(async move {
            if let Err(error) = start_service.start().await {
                tracing::warn!(%error, "headless delegation listener failed to start");
            }
            std::future::pending::<()>().await;
        });
        let resolver_task = spawn_resolver(broker.clone(), runtime.clone(), map);
        let teardown_task =
            spawn_parent_teardown(broker.clone(), tokens.clone(), features.clone(), runtime);

        (
            Self {
                tasks: vec![listener_task, resolver_task, teardown_task, reconciler_task],
                _reactors: reactors,
                service,
            },
            features,
            broker,
        )
    }
}

impl Drop for HeadlessDelegationRuntime {
    fn drop(&mut self) {
        self.service.abort();
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct RuntimeConversationLookup {
    runtime: Arc<AgentRuntime>,
    pool: SqlitePool,
}

#[async_trait]
impl crate::ProductMcpSessionLookup for RuntimeConversationLookup {
    async fn resolve(&self, conversation_id: Uuid) -> Option<(String, PathBuf)> {
        let snapshot = self.runtime.snapshot().await;
        if let Some(session) = snapshot
            .sessions
            .iter()
            .find(|session| session.id.0 == conversation_id)
            && let Some(connection) = snapshot
                .connections
                .iter()
                .find(|connection| connection.id == session.connection_id)
        {
            return Some((
                connection.id.0.to_string(),
                PathBuf::from(&connection.working_dir),
            ));
        }

        // Fall back to SQLite when the parent is temporarily disconnected or
        // absent from the live AgentRuntime snapshot so delegation never falls
        // back to the server process's `.` directory.
        resolve_conversation_working_dir_from_db(&self.pool, conversation_id)
            .await
            .map(|working_dir| (String::new(), working_dir))
    }

    async fn is_space_session(&self, conversation_id: Uuid) -> bool {
        conversations::collaboration::conversation_is_space_session(&self.pool, conversation_id)
            .await
            .unwrap_or(false)
    }
}

async fn resolve_conversation_working_dir_from_db(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Option<PathBuf> {
    if let Ok(Some(binding)) =
        db::models::conversation::ConversationAgentBindingRecord::active_for_conversation(
            pool,
            conversation_id,
        )
        .await
    {
        let trimmed = binding.working_dir.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }

    let session = db::models::session::Session::find_by_id(pool, conversation_id)
        .await
        .ok()??;
    if session.workspace_id.is_nil() {
        return None;
    }
    let workspace = db::models::workspace::Workspace::find_by_id(pool, session.workspace_id)
        .await
        .ok()??;
    if let Some(container_ref) = workspace
        .container_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let base = PathBuf::from(container_ref);
        if let Some(sub) = workspace
            .agent_working_dir
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let candidate = base.join(sub);
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        return Some(base);
    }
    let repos = db::models::workspace_repo::WorkspaceRepo::find_repos_for_workspace(
        pool,
        workspace.id,
    )
    .await
    .ok()?;
    repos.into_iter().next().map(|repo| repo.path)
}

struct RuntimeSpawner {
    runtime: Arc<AgentRuntime>,
    pool: SqlitePool,
    context: ConversationContext,
    map: ResolverMap,
}

#[async_trait]
impl ConnectionSpawner for RuntimeSpawner {
    async fn spawn(
        &self,
        parent_connection_id: &str,
        _agent_type: AgentId,
        working_dir: Option<String>,
        child_session_id: Uuid,
    ) -> Result<String, SpawnerError> {
        let parent_id = parse_connection(parent_connection_id)
            .ok_or_else(|| SpawnerError::Spawn("invalid parent connection".to_string()))?;
        let snapshot = self.runtime.snapshot().await;
        if !snapshot
            .connections
            .iter()
            .any(|connection| connection.id == parent_id)
        {
            return Err(SpawnerError::Spawn(
                "parent connection not found".to_string(),
            ));
        }
        let service = ConversationSessionService::new(self.context.clone());
        service
            .ensure_session_controls_with_working_dir(
                child_session_id,
                working_dir.map(PathBuf::from),
            )
            .await
            .map_err(|error| SpawnerError::Spawn(error.to_string()))?;
        self.runtime
            .live_connection_id(AgentSessionId::from(child_session_id))
            .await
            .map(|id| id.to_string())
            .ok_or_else(|| SpawnerError::Spawn("child ACP session is not bound".to_string()))
    }

    async fn create_child_conversation(
        &self,
        child_session_id: Uuid,
        task: &str,
        link: &DelegationLink,
    ) -> Result<Uuid, SpawnerError> {
        let child_id = child_session_id;
        create_delegated_conversation(
            &self.pool,
            CreateDelegatedConversation {
                id: child_id,
                parent_conversation_id: link.parent_session_id,
                parent_tool_call_id: link.parent_tool_use_id.clone(),
                delegation_id: link.delegation_call_id.clone(),
                agent_id: link.agent_type.clone(),
                prompt: task.to_string(),
                policy: serde_json::to_value(&link.policy)
                    .map_err(|error| SpawnerError::SendPrompt(error.to_string()))?,
            },
        )
        .await
        .map_err(|error| SpawnerError::SendPrompt(error.to_string()))?;
        Ok(child_id)
    }

    async fn send_prompt_linked(
        &self,
        child_connection_id: &str,
        child_session_id: Uuid,
        task: String,
        link: DelegationLink,
    ) -> Result<Uuid, SpawnerError> {
        let child_id = child_session_id;
        let config_overrides = link
            .preferred_config_values
            .into_iter()
            .map(|(key, value)| AgentSessionConfigOverride { key, value })
            .collect();
        self.map.lock().await.insert(
            child_id,
            ResolverEntry {
                call_id: link.delegation_call_id.clone(),
                agent_type: link.agent_type.clone(),
                connection_id: child_connection_id.to_string(),
            },
        );
        let service = ConversationSessionService::new(self.context.clone());
        if let Err(error) = service
            .start_delegated_turn(child_id, task, link.preferred_mode_id, config_overrides)
            .await
        {
            self.map.lock().await.remove(&child_id);
            return Err(SpawnerError::SendPromptAfterLink {
                child_session_id: child_id,
                message: error.to_string(),
            });
        }
        Ok(child_id)
    }

    async fn cancel(&self, child_connection_id: &str) -> Result<(), SpawnerError> {
        let connection_id = parse_connection(child_connection_id)
            .ok_or_else(|| SpawnerError::Other("invalid child connection".to_string()))?;
        let snapshot = self.runtime.snapshot().await;
        if let Some(session) = snapshot
            .sessions
            .iter()
            .find(|session| session.connection_id == connection_id)
        {
            let service = ConversationSessionService::new(self.context.clone());
            let _ = service
                .cancel_turn(session.id.0, Some("canceled by MCP client".to_string()))
                .await;
        }
        Ok(())
    }

    async fn release_child(&self, child_session_id: Uuid) -> Result<(), SpawnerError> {
        self.map.lock().await.remove(&child_session_id);
        Ok(())
    }

    async fn disconnect(&self, child_connection_id: &str) -> Result<(), SpawnerError> {
        let connection_id = parse_connection(child_connection_id)
            .ok_or_else(|| SpawnerError::Other("invalid child connection".to_string()))?;
        let _ = self.runtime.disconnect(connection_id).await;
        Ok(())
    }
}

struct DbDepthLookup {
    pool: SqlitePool,
}

#[async_trait]
impl DepthLookup for DbDepthLookup {
    async fn parent_session_id(&self, id: Uuid) -> Result<Option<Uuid>, DelegationError> {
        Session::find_by_id(&self.pool, id)
            .await
            .map(|session| session.and_then(|session| session.parent_session_id))
            .map_err(|error| DelegationError::SubagentRuntimeError(error.to_string()))
    }

    async fn active_durable_children(&self, session_id: Uuid) -> Result<u32, DelegationError> {
        conversations::collaboration::active_collaboration_children(&self.pool, session_id)
            .await
            .map_err(|error| DelegationError::SubagentRuntimeError(error.to_string()))
    }
}

struct DbChildStatusLookup {
    pool: SqlitePool,
}

#[async_trait]
impl ChildStatusLookup for DbChildStatusLookup {
    async fn status_by_call_id(&self, call_id: &str) -> Option<ChildStatusRecord> {
        let session = Session::find_by_delegation_call_id(&self.pool, call_id)
            .await
            .ok()??;
        let status = sqlx::query_scalar::<_, String>(
            r#"SELECT event_kind FROM conversation_events
               WHERE conversation_id = ? AND event_kind IN
                 ('turn_completed','turn_failed','turn_cancelled','turn_interrupted')
               ORDER BY sequence DESC LIMIT 1"#,
        )
        .bind(session.id)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()
        .map(|kind| match kind.as_str() {
            "turn_completed" => TaskStatus::Completed,
            "turn_cancelled" => TaskStatus::Canceled,
            "turn_failed" | "turn_interrupted" => TaskStatus::Failed,
            _ => TaskStatus::Running,
        })
        .unwrap_or(TaskStatus::Running);
        Some(ChildStatusRecord {
            child_session_id: session.id,
            parent_conversation_id: session.parent_session_id,
            status,
            agent_type: session.agent_id,
        })
    }
}

struct RuntimeParentLookup {
    runtime: Arc<AgentRuntime>,
}

#[async_trait]
impl ParentSessionLookup for RuntimeParentLookup {
    async fn contains_session(&self, parent_connection_id: &str, conversation_id: Uuid) -> bool {
        let Some(connection_id) = parse_connection(parent_connection_id) else {
            return false;
        };
        self.runtime
            .snapshot()
            .await
            .sessions
            .iter()
            .any(|session| {
                session.connection_id == connection_id && session.id.0 == conversation_id
            })
    }
}

struct RuntimeEventEmitter {
    runtime: Arc<AgentRuntime>,
}

#[async_trait]
impl DelegationEventEmitter for RuntimeEventEmitter {
    async fn emit_started(&self, event: DelegationStartedEvent) {
        let Some(connection_id) = parse_connection(&event.parent_connection_id) else {
            return;
        };
        self.runtime
            .emit_external(
                connection_id,
                Some(AgentSessionId::from(event.parent_conversation_id)),
                AgentEvent::DelegationStarted {
                    delegation_id: event.delegation_id,
                    parent_tool_use_id: event.parent_tool_use_id,
                    child_session_id: event.child_session_id,
                    agent_id: event.agent_type,
                    task_preview: event.task_preview,
                },
            )
            .await;
    }

    async fn emit_completed(&self, event: DelegationCompletedEvent) {
        let Some(connection_id) = parse_connection(&event.parent_connection_id) else {
            return;
        };
        let result = match event.outcome {
            DelegationOutcome::Ok(success) => DelegationResultSummary::Ok {
                duration_ms: Some(success.duration_ms),
                text_preview: Some(success.text.clone()),
            },
            DelegationOutcome::Err { code, .. } => {
                DelegationResultSummary::Err { error_code: code }
            }
        };
        self.runtime
            .emit_external(
                connection_id,
                Some(AgentSessionId::from(event.parent_conversation_id)),
                AgentEvent::DelegationCompleted {
                    delegation_id: event.delegation_id,
                    parent_tool_use_id: event.parent_tool_use_id,
                    child_session_id: event.child_session_id,
                    agent_id: event.agent_type,
                    result,
                },
            )
            .await;
    }
}

struct NoopMetaWriter;

#[async_trait]
impl DelegationMetaWriter for NoopMetaWriter {
    async fn write_meta(
        &self,
        _parent_connection_id: &str,
        _parent_tool_use_id: &str,
        _meta: serde_json::Value,
    ) {
    }
}

#[derive(Clone)]
pub enum SpaceSessionLookup {
    Sync(Arc<dyn Fn(Uuid) -> bool + Send + Sync>),
    Pool(SqlitePool),
}

impl SpaceSessionLookup {
    pub fn sync<F>(lookup: F) -> Self
    where
        F: Fn(Uuid) -> bool + Send + Sync + 'static,
    {
        Self::Sync(Arc::new(lookup))
    }

    pub async fn is_space_session(&self, conversation_id: Uuid) -> bool {
        match self {
            Self::Sync(lookup) => lookup(conversation_id),
            Self::Pool(pool) => {
                conversations::collaboration::conversation_is_space_session(pool, conversation_id)
                    .await
                    .unwrap_or(false)
            }
        }
    }

    pub async fn delegation_depth(&self, conversation_id: Uuid) -> u32 {
        match self {
            Self::Sync(_) => 0,
            Self::Pool(pool) => compute_conversation_delegation_depth(pool, conversation_id).await,
        }
    }

    fn is_space_session_sync(&self, conversation_id: Uuid) -> bool {
        match self {
            Self::Sync(lookup) => lookup(conversation_id),
            Self::Pool(_) => false,
        }
    }
}

async fn compute_conversation_delegation_depth(pool: &SqlitePool, conversation_id: Uuid) -> u32 {
    let mut depth = 0u32;
    let mut cursor = conversation_id;
    let mut visited = std::collections::HashSet::new();
    while visited.insert(cursor) && depth < 16 {
        let parent: Option<Uuid> =
            sqlx::query_scalar("SELECT parent_session_id FROM sessions WHERE id = ?")
                .bind(cursor)
                .fetch_optional(pool)
                .await
                .ok()
                .flatten()
                .flatten();
        let Some(parent_id) = parent else {
            break;
        };
        depth += 1;
        cursor = parent_id;
    }
    depth
}

pub struct DimoDelegationInjector {
    pub tokens: Arc<TokenRegistry>,
    pub socket_path: PathBuf,
    pub official_mcp: Arc<OfficialMcpRuntime>,
    pub locate_binary: fn(&str) -> Option<PathBuf>,
    pub space_session: SpaceSessionLookup,
}

impl std::fmt::Debug for DimoDelegationInjector {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DimoDelegationInjector")
            .field("socket_path", &self.socket_path)
            .finish_non_exhaustive()
    }
}

impl DelegationInjector for DimoDelegationInjector {
    fn companion(&self, context: CompanionInjectionContext<'_>) -> CompanionInjection {
        match self.injected_stdio_servers(context) {
            CompanionInjectionList::Injected(mut servers) if !servers.is_empty() => {
                CompanionInjection::Injected(servers.remove(0))
            }
            CompanionInjectionList::Injected(_) => CompanionInjection::Unsupported {
                code: "companion_features_disabled",
            },
            CompanionInjectionList::Unsupported { code } => {
                CompanionInjection::Unsupported { code }
            }
        }
    }

    fn injected_stdio_servers(
        &self,
        context: CompanionInjectionContext<'_>,
    ) -> CompanionInjectionList {
        if !context.capabilities.accepts_session_mcp_servers {
            return CompanionInjectionList::Unsupported {
                code: "delegation_parent_unsupported",
            };
        }
        let delegation_on = self.official_mcp.allow_delegation_mcp();
        let space = delegation_on
            && self
                .space_session
                .is_space_session_sync(context.parent_conversation_id);
        self.build_injected_stdio_servers(context, delegation_on, space)
    }

    fn injected_stdio_servers_async<'a>(
        &'a self,
        context: CompanionInjectionContext<'a>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = CompanionInjectionList> + Send + 'a>>
    {
        Box::pin(async move {
            if !context.capabilities.accepts_session_mcp_servers {
                return CompanionInjectionList::Unsupported {
                    code: "delegation_parent_unsupported",
                };
            }
            let depth = self
                .space_session
                .delegation_depth(context.parent_conversation_id)
                .await;
            let depth_limit = self
                .official_mcp
                .host_delegation_limits()
                .map(|limits| limits.depth_limit)
                .unwrap_or(1);
            if depth > 0 && depth >= depth_limit {
                tracing::debug!(
                    conversation_id = %context.parent_conversation_id,
                    agent_id = %context.agent_id,
                    depth,
                    depth_limit,
                    "omitting Dimo-superagent-mcp for leaf delegated conversation at depth limit"
                );
                return CompanionInjectionList::Injected(Vec::new());
            }
            let delegation_on = self.official_mcp.allow_delegation_mcp();
            let space = if delegation_on {
                self.space_session
                    .is_space_session(context.parent_conversation_id)
                    .await
            } else {
                false
            };
            self.build_injected_stdio_servers(context, delegation_on, space)
        })
    }

    fn remote_servers(&self) -> Vec<InjectedRemoteMcpServer> {
        services::services::mcp::scan_local_sync()
            .unwrap_or_default()
            .into_iter()
            .filter(|server| server.global && !plugins::is_product_mcp_name(&server.id))
            .filter_map(|server| {
                let object = server.spec.as_object()?;
                let transport = match object.get("type")?.as_str()? {
                    "http" => InjectedRemoteMcpTransport::Http,
                    "sse" => InjectedRemoteMcpTransport::Sse,
                    _ => return None,
                };
                let url = object.get("url")?.as_str()?.trim();
                if url.is_empty() {
                    return None;
                }
                let headers = object
                    .get("headers")
                    .and_then(serde_json::Value::as_object)
                    .into_iter()
                    .flatten()
                    .filter_map(|(name, value)| {
                        value
                            .as_str()
                            .map(|value| (name.clone(), value.to_string()))
                    })
                    .collect();
                Some(InjectedRemoteMcpServer {
                    name: server.id,
                    transport,
                    url: url.to_string(),
                    headers,
                })
            })
            .collect()
    }

    fn forwarded_stdio_servers(
        &self,
        agent_id: &AgentId,
    ) -> Vec<(InjectedMcpServer, Vec<(String, String)>)> {
        services::services::mcp::read_session_forwarded_servers_sync(agent_id.as_str())
            .into_iter()
            .filter(|(id, _)| !plugins::is_product_mcp_name(id))
            .filter_map(|(id, spec)| {
                let object = spec.as_object()?;
                if object.get("type").and_then(serde_json::Value::as_str) != Some("stdio") {
                    return None;
                }
                let command = object
                    .get("command")
                    .and_then(serde_json::Value::as_str)?
                    .trim();
                if command.is_empty() {
                    return None;
                }
                let args = object
                    .get("args")
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect();
                let env = object
                    .get("env")
                    .and_then(serde_json::Value::as_object)
                    .into_iter()
                    .flatten()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect();
                Some((
                    InjectedMcpServer {
                        name: id,
                        command: PathBuf::from(command),
                        args,
                    },
                    env,
                ))
            })
            .collect()
    }
}

impl DimoDelegationInjector {
    pub fn space_session_lookup(pool: SqlitePool) -> SpaceSessionLookup {
        SpaceSessionLookup::Pool(pool)
    }

    fn build_injected_stdio_servers(
        &self,
        context: CompanionInjectionContext<'_>,
        delegation_on: bool,
        space: bool,
    ) -> CompanionInjectionList {
        let session_bits = if self.official_mcp.allow_session_mcp() {
            self.official_mcp.session_features()
        } else {
            0
        };
        let features = plugins::superagent_mcp_features(delegation_on, space, session_bits);
        let permissions = TokenPermissions {
            delegation: delegation_on,
            feedback: session_bits & SESSION_FEAT_FEEDBACK != 0,
            ask: session_bits & SESSION_FEAT_ASK != 0,
            session_info: delegation_on || (session_bits & SESSION_FEAT_SESSIONS != 0),
            session_control: session_bits & SESSION_FEAT_SESSION_CONTROL != 0,
            workspace_write: delegation_on,
            collaboration: delegation_on,
            space_session: space,
        };
        let Some(server) = self.product_server(
            context,
            plugins::SUPERAGENT_MCP_NAME,
            "dimo-mcp",
            &features,
            permissions,
            "superagent",
        ) else {
            return CompanionInjectionList::Unsupported {
                code: "companion_binary_missing",
            };
        };
        CompanionInjectionList::Injected(vec![server])
    }

    fn product_server(
        &self,
        context: CompanionInjectionContext<'_>,
        name: &str,
        binary_id: &str,
        features: &str,
        permissions: TokenPermissions,
        product: &str,
    ) -> Option<InjectedMcpServer> {
        let command = (self.locate_binary)(binary_id)?;
        let token = Uuid::new_v4().to_string();
        self.tokens.register_product_token(
            token.clone(),
            TokenEntry {
                parent_connection_id: context.parent_connection_id.to_string(),
                parent_conversation_id: context.parent_conversation_id,
                working_root: context.working_root.to_path_buf(),
            },
            permissions,
            product,
        );
        let mut args = vec![
            "--parent-connection-id".to_string(),
            context.parent_connection_id.to_string(),
            "--socket-path".to_string(),
            self.socket_path.to_string_lossy().into_owned(),
            "--token".to_string(),
            token,
            "--features".to_string(),
            features.to_string(),
            "--conversation-id".to_string(),
            context.parent_conversation_id.to_string(),
            "--workspace-root".to_string(),
            context.working_root.to_string_lossy().into_owned(),
            "--parent-pid".to_string(),
            std::process::id().to_string(),
            "--product".to_string(),
            product.to_string(),
        ];
        if let Some(url) = self.official_mcp.http_base() {
            args.push("--server-url".to_string());
            args.push(url);
            if let Some(plugin_token) = self.official_mcp.token_for_product(product) {
                args.push("--server-token".to_string());
                args.push(plugin_token);
            }
        }
        let exposure_mode = plugins::resolve_mcp_exposure_mode(
            self.official_mcp.mcp_exposure_mode_str(),
            context.agent_id.as_str(),
        );
        args.push("--exposure-mode".to_string());
        args.push(exposure_mode.to_string());
        Some(InjectedMcpServer {
            name: name.to_string(),
            command,
            args,
        })
    }
}

fn spawn_resolver(
    broker: Arc<DelegationBroker>,
    runtime: Arc<AgentRuntime>,
    map: ResolverMap,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut receiver = runtime.subscribe_events();
        let mut replies = HashMap::<Uuid, AssistantReplyAccumulator>::new();
        loop {
            let envelope = match receiver.recv().await {
                Ok(envelope) => envelope,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            };
            let completed = {
                let mut guard = map.lock().await;
                process_resolver_event(&envelope, &mut guard, &mut replies)
            };
            for (call_id, outcome) in completed {
                broker.complete_call(&call_id, outcome).await;
            }
        }
    })
}

fn spawn_parent_teardown(
    broker: Arc<DelegationBroker>,
    tokens: Arc<TokenRegistry>,
    features: Arc<InMemoryCompanionFeatures>,
    runtime: Arc<AgentRuntime>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut receiver = runtime.subscribe_events();
        loop {
            let envelope = match receiver.recv().await {
                Ok(envelope) => envelope,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            };
            let AgentEvent::ConnectionStatusChanged { snapshot } = envelope.event else {
                continue;
            };
            if matches!(
                snapshot.status,
                AgentConnectionStatus::Disconnected | AgentConnectionStatus::Failed
            ) {
                let parent = snapshot.id.to_string();
                tokens.revoke_by_parent(&parent);
                features.close_parent_connection(&parent).await;
                broker.parent_closed(&parent).await;
            }
        }
    })
}

fn parse_connection(id: &str) -> Option<AgentConnectionId> {
    Uuid::parse_str(id).ok().map(AgentConnectionId::from)
}

#[cfg(unix)]
fn process_socket_path() -> PathBuf {
    utils::path::get_dimo_temp_dir().join(format!(
        "dimo-delegation-{}-{}.sock",
        std::process::id(),
        Uuid::new_v4()
    ))
}

#[cfg(windows)]
fn process_socket_path() -> PathBuf {
    PathBuf::from(format!(
        r"\\.\pipe\dimo-delegation-{}-{}",
        std::process::id(),
        Uuid::new_v4()
    ))
}

#[cfg(test)]
mod official_mcp_tests {
    use std::path::Path;

    use agents::{CompanionCapabilities, CompanionInjection, CompanionInjectionContext};
    use plugins::{OfficialMcpBinding, OfficialMcpRuntime, SESSION_FEAT_ALL};

    use super::*;

    fn binding(product: &str) -> OfficialMcpBinding {
        OfficialMcpBinding {
            plugin_id: format!("dimo.{product}"),
            binary_id: "dimo-mcp".into(),
            product: product.into(),
            features: SESSION_FEAT_ALL,
            token: "test-token".into(),
        }
    }

    #[test]
    fn headless_companion_injects_unified_superagent_mcp() {
        let gate = Arc::new(OfficialMcpRuntime::default());
        let injector = DimoDelegationInjector {
            tokens: Arc::new(TokenRegistry::new()),
            socket_path: PathBuf::from("/tmp/dimo-delegation-test.sock"),
            official_mcp: gate.clone(),
            locate_binary: utils::host_bin::locate_runnable_host_family_binary,
            space_session: SpaceSessionLookup::sync(|_| false),
        };
        let agent_id = AgentId::parse("vendor.capable-agent").unwrap();
        let context = CompanionInjectionContext {
            parent_connection_id: "parent-1",
            parent_conversation_id: Uuid::new_v4(),
            agent_id: &agent_id,
            working_root: Path::new("/workspace"),
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
        };

        if utils::host_bin::locate_runnable_host_family_binary("dimo-mcp").is_none() {
            assert_eq!(
                injector.companion(context),
                CompanionInjection::Unsupported {
                    code: "companion_binary_missing"
                }
            );
            return;
        }
        assert!(matches!(
            injector.companion(context),
            CompanionInjection::Injected(_)
        ));

        gate.publish_binding(binding("delegation"));
        gate.publish_binding(binding("session"));
        let agents::CompanionInjectionList::Injected(servers) =
            injector.injected_stdio_servers(context)
        else {
            panic!("expected unified superagent server");
        };
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, plugins::SUPERAGENT_MCP_NAME);
        assert!(servers[0].args.windows(2).any(|w| {
            w == [
                "--features",
                "delegation,sessions,collaboration,feedback,ask,session-control,pulse,workflow",
            ]
        }));
    }

    #[tokio::test]
    async fn leaf_delegated_child_at_depth_limit_omits_superagent_mcp() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::query(
            "CREATE TABLE sessions (id BLOB PRIMARY KEY, parent_session_id BLOB NULL)",
        )
        .execute(&pool)
        .await
        .expect("create sessions table");

        let root_id = Uuid::new_v4();
        let child_id = Uuid::new_v4();
        sqlx::query("INSERT INTO sessions (id, parent_session_id) VALUES (?, NULL)")
            .bind(root_id)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO sessions (id, parent_session_id) VALUES (?, ?)")
            .bind(child_id)
            .bind(root_id)
            .execute(&pool)
            .await
            .unwrap();

        let gate = Arc::new(OfficialMcpRuntime::default());
        gate.publish_binding(binding("delegation"));
        gate.set_host_delegation(
            true,
            plugins::HostDelegationLimits {
                depth_limit: 1,
                ..Default::default()
            },
        );
        let injector = DimoDelegationInjector {
            tokens: Arc::new(TokenRegistry::new()),
            socket_path: PathBuf::from("/tmp/dimo-delegation-test.sock"),
            official_mcp: gate.clone(),
            locate_binary: |_| Some(PathBuf::from("/fake/dimo-mcp")),
            space_session: SpaceSessionLookup::Pool(pool),
        };
        let agent_id = AgentId::parse("antigravity").unwrap();

        let root_result = injector
            .injected_stdio_servers_async(CompanionInjectionContext {
                parent_connection_id: "conn-root",
                parent_conversation_id: root_id,
                agent_id: &agent_id,
                working_root: Path::new("/workspace"),
                capabilities: CompanionCapabilities {
                    accepts_session_mcp_servers: true,
                },
            })
            .await;
        match root_result {
            agents::CompanionInjectionList::Injected(servers) => {
                assert_eq!(servers.len(), 1);
                assert_eq!(servers[0].name, plugins::SUPERAGENT_MCP_NAME);
            }
            other => panic!("expected root session to receive superagent MCP, got {other:?}"),
        }

        let child_result = injector
            .injected_stdio_servers_async(CompanionInjectionContext {
                parent_connection_id: "conn-child",
                parent_conversation_id: child_id,
                agent_id: &agent_id,
                working_root: Path::new("/workspace"),
                capabilities: CompanionCapabilities {
                    accepts_session_mcp_servers: true,
                },
            })
            .await;
        assert_eq!(
            child_result,
            agents::CompanionInjectionList::Injected(Vec::new()),
            "leaf delegated child at depth >= depth_limit must omit Dimo-superagent-mcp"
        );
    }

    #[test]
    fn exposure_mode_injection_respects_config_and_agent_auto_negotiation() {
        let gate = Arc::new(OfficialMcpRuntime::default());
        gate.publish_binding(binding("delegation"));
        let injector = DimoDelegationInjector {
            tokens: Arc::new(TokenRegistry::new()),
            socket_path: PathBuf::from("/tmp/dimo-delegation-test.sock"),
            official_mcp: gate.clone(),
            locate_binary: |_| Some(PathBuf::from("/fake/dimo-mcp")),
            space_session: SpaceSessionLookup::sync(|_| false),
        };
        let extract_mode = |agent: &str| -> String {
            let agent_id = AgentId::parse(agent).unwrap();
            let context = CompanionInjectionContext {
                parent_connection_id: "conn-1",
                parent_conversation_id: Uuid::new_v4(),
                agent_id: &agent_id,
                working_root: Path::new("/workspace"),
                capabilities: CompanionCapabilities {
                    accepts_session_mcp_servers: true,
                },
            };
            let agents::CompanionInjectionList::Injected(servers) =
                injector.injected_stdio_servers(context)
            else {
                panic!("expected injected server");
            };
            let idx = servers[0]
                .args
                .iter()
                .position(|a| a == "--exposure-mode")
                .expect("--exposure-mode flag present");
            servers[0].args[idx + 1].clone()
        };

        // Default is Auto: claude_code -> full, all others -> deferred_proxy
        assert_eq!(extract_mode("claude_code"), "full");
        assert_eq!(extract_mode("antigravity"), "deferred_proxy");
        assert_eq!(extract_mode("codex"), "deferred_proxy");
        assert_eq!(extract_mode("copilot"), "deferred_proxy");

        // Full overrides all agents
        gate.set_mcp_exposure_mode_str("full");
        assert_eq!(extract_mode("claude_code"), "full");
        assert_eq!(extract_mode("antigravity"), "full");
        assert_eq!(extract_mode("codex"), "full");

        // DeferredProxy overrides all agents including claude_code
        gate.set_mcp_exposure_mode_str("deferred_proxy");
        assert_eq!(extract_mode("claude_code"), "deferred_proxy");
        assert_eq!(extract_mode("antigravity"), "deferred_proxy");
        assert_eq!(extract_mode("codex"), "deferred_proxy");
    }
}
