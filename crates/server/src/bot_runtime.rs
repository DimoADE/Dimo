//! Server-side Bot v2 runtime composition, concrete `WorkerExecutionAdapter`,
//! `BotHostEvent` -> `HostEventBus` bridge, and Wave 3 hook attachment.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use agents::{AgentId, ConversationInputPayload};
use api_types::{
    AgentLifecycleState,
    bot_v2::{
        BotHostEvent, WorkspaceTopologyAgent, WorkspaceTopologyHost, WorkspaceTopologyProject,
        WorkspaceTopologySnapshot,
    },
};
use application::{
    CancelConversationTurn, ConversationExecutionPort, ConversationSessionExecutionPort,
    RespondConversationPermission, RespondConversationQuestion,
};
use async_trait::async_trait;
use bots::{
    BotConnectorService, BotError, BotHomeService, BotItemService, BotMemoryService, BotResult,
    BotWorkerOrchestrator,
    connectors::DefaultBotConnectorService,
    group::{DefaultGroupSpaceV2Service, default_groups_root},
    home::{FsBotHomeService, default_bots_root},
    items::{
        DefaultBotWorkerOrchestrator, SqliteBotItemService, WorkerExecutionAdapter,
        WorkerLaunchHandle, WorkerLaunchSpec, WorkerRespondOutcome,
    },
    memory::DefaultBotMemoryService,
    migration::{BotV2MigrationConfig, DefaultBotV2Migrator, default_legacy_spaces_root},
};
use chrono::{SecondsFormat, Utc};
use conversations::{ConversationContext, ConversationSteerInput, SubmitConversationInput};
use db::models::{
    bot_v2::{BotDb, ensure_bot_v2_schema},
    project::Project,
    project_repo::ProjectRepo,
    session::{CreateSession, Session},
    task::{CreateTask, Task, TaskStatus},
    workspace::{CreateWorkspace, Workspace},
};
use plugins::RemoteProfileHost;
use serde_json::{Value, json};
use services::{
    services::agent_management::AgentManagementApplicationService,
    vault::{
        CredentialVault, EncryptedFileVault, MemoryVault, PlatformCredentialVault,
        default_vault_path, derive_host_key,
    },
};
use sqlx::{Row, SqlitePool};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::{
    bot_mcp_relay::{BotMcpRelayState, BotRelayTokenRegistry},
    bot_mcp_tools::BotMcpToolsContext,
    delegation_runtime::{
        BotPreambleDeps, BotSessionIdentity, attach_bot_v2_preamble_deps, attach_bot_v2_relay,
        register_bot_worker_session, unregister_bot_session, with_bot_session_mcp_scope,
    },
    host::{
        events::{BOT_V2_HOST_EVENT, HostEventBus},
        remote_profiles::FileRemoteProfileHost,
    },
};

const BOT_EVENT_CHANNEL_CAPACITY: usize = 512;
const WORKER_INSPECT_RECENT_LIMIT: i64 = 12;

/// Concrete `crates/server` [`WorkerExecutionAdapter`] binding Bot v2 worker
/// orchestration to local conversations/workspaces and paired remote profiles.
#[derive(Clone)]
pub struct ServerWorkerExecutionAdapter {
    pool: SqlitePool,
    conversations: ConversationContext,
    data_dir: PathBuf,
    local_host_label: String,
}

impl ServerWorkerExecutionAdapter {
    pub fn new(pool: SqlitePool, conversations: ConversationContext, data_dir: PathBuf) -> Self {
        let local_host_label = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "Local Host".to_string());
        Self {
            pool,
            conversations,
            data_dir,
            local_host_label,
        }
    }

    async fn resolve_local_workspace(
        &self,
        spec: &WorkerLaunchSpec,
        bot_home_path: Option<&str>,
    ) -> BotResult<(Uuid, Option<Uuid>, Option<String>, Option<String>)> {
        let requested_project = if let Some(raw) = spec.target_project_id.as_deref() {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else if let Ok(project_uuid) = Uuid::parse_str(trimmed) {
                Project::find_by_id(&self.pool, project_uuid)
                    .await
                    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            } else {
                let all_projects = Project::find_all(&self.pool)
                    .await
                    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                all_projects
                    .into_iter()
                    .find(|project| project.name.eq_ignore_ascii_case(trimmed))
            }
        } else {
            Project::find_all(&self.pool)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .into_iter()
                .next()
        };

        let Some(project) = requested_project else {
            return Err(BotError::InvalidInput(
                "no local project is available to host this worker; create or select a target project first"
                    .to_string(),
            ));
        };

        let existing_workspaces = Workspace::find_by_project_id_with_status(&self.pool, project.id)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        if let Some(existing) = existing_workspaces.first() {
            let ws = &existing.workspace;
            let working_dir = spec
                .worktree_path
                .clone()
                .or_else(|| ws.agent_working_dir.clone())
                .or_else(|| ws.container_ref.clone())
                .or_else(|| bot_home_path.map(str::to_string));
            return Ok((
                ws.id,
                Some(ws.task_id),
                working_dir,
                spec.git_branch.clone().or_else(|| Some(ws.branch.clone())),
            ));
        }

        let repos = ProjectRepo::find_repos_for_project(&self.pool, project.id)
            .await
            .unwrap_or_default();
        let working_dir = spec
            .worktree_path
            .clone()
            .or_else(|| {
                repos
                    .first()
                    .map(|repo| repo.path.to_string_lossy().into_owned())
            })
            .or_else(|| bot_home_path.map(str::to_string))
            .unwrap_or_else(|| self.data_dir.to_string_lossy().into_owned());
        let branch = spec.git_branch.clone().unwrap_or_else(|| {
            format!(
                "bot-worker-{}",
                &spec.worker_run_id[..8.min(spec.worker_run_id.len())]
            )
        });

        let task_title = spec
            .role_label
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("Bot Worker {}", spec.worker_run_id));
        let task = Task::create(
            &self.pool,
            &CreateTask {
                project_id: project.id,
                title: task_title,
                description: Some(spec.prompt.clone()),
                status: Some(TaskStatus::InProgress),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let workspace = Workspace::create(
            &self.pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: branch.clone(),
                container_ref: Some(working_dir.clone()),
                use_worktree: false,
                agent_working_dir: Some(working_dir.clone()),
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        Ok((workspace.id, Some(task.id), Some(working_dir), Some(branch)))
    }
}

fn parse_worker_agent_id(raw: &str) -> AgentId {
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && let Ok(parsed) = AgentId::parse(trimmed)
    {
        return parsed;
    }
    AgentId::parse("claude_code").expect("claude_code is a valid built-in AgentId")
}

async fn find_active_turn_id(pool: &SqlitePool, conversation_id: Uuid) -> Option<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM conversation_turns
         WHERE conversation_id = ?
           AND status IN ('queued', 'running', 'waiting_approval', 'waiting_input')
         ORDER BY created_at DESC
         LIMIT 1",
    )
    .bind(conversation_id)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

#[async_trait]
impl WorkerExecutionAdapter for ServerWorkerExecutionAdapter {
    async fn launch_worker(&self, spec: WorkerLaunchSpec) -> BotResult<WorkerLaunchHandle> {
        if let Some(env_id) = spec
            .target_environment_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("local"))
        {
            let profiles = FileRemoteProfileHost::load(&self.data_dir)
                .list()
                .await
                .unwrap_or_default();
            let matched = profiles
                .iter()
                .find(|profile| profile.id == env_id || profile.host_id.as_deref() == Some(env_id));
            return match matched {
                None => Err(BotError::NotFound(format!(
                    "paired remote host `{env_id}` is not configured"
                ))),
                Some(profile) => Err(BotError::GuardRejected {
                    guard: "remote_host_dispatch".to_string(),
                    reason: format!(
                        "remote worker dispatch to `{}` ({}) requires an active paired remote tunnel session",
                        profile.name, profile.origin
                    ),
                }),
            };
        }

        let bot = BotDb::get_by_id(&self.pool, &spec.bot_id).await?;
        let bot_home_path = bot.as_ref().map(|record| PathBuf::from(&record.home_path));

        let (workspace_id, task_id, worktree_path, git_branch) = self
            .resolve_local_workspace(&spec, bot.as_ref().map(|record| record.home_path.as_str()))
            .await?;

        let agent_id = parse_worker_agent_id(&spec.agent_id);
        let conversation_id = Uuid::new_v4();
        let session_label = spec
            .role_label
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("Bot Worker ({})", spec.bot_id));

        Session::create(
            &self.pool,
            &CreateSession {
                executor: Some(agent_id.as_str().to_string()),
                agent_id: Some(agent_id.clone()),
                provider_instance_id: None,
                task_id,
                name: Some(session_label),
                initial_prompt: Some(spec.prompt.clone()),
                status: None,
            },
            conversation_id,
            workspace_id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_worker_session(
            conversation_id,
            spec.bot_id.clone(),
            spec.worker_run_id.clone(),
            spec.connector_grants.clone(),
            bot_home_path.clone(),
        );

        let identity = BotSessionIdentity::worker(
            spec.bot_id.clone(),
            spec.worker_run_id.clone(),
            spec.connector_grants.clone(),
            bot_home_path,
        );
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let submit_result = with_bot_session_mcp_scope(
            identity,
            port.submit_input(SubmitConversationInput {
                conversation_id,
                operation_id: Uuid::new_v4(),
                payload: ConversationInputPayload {
                    continuation_policy: None,
                    expected_binding_revision: None,
                    agent_id,
                    workspace_id,
                    executor_profile_id: None,
                    provider_instance_id: None,
                    text: spec.prompt.clone(),
                    display_text: None,
                    images: Vec::new(),
                    mode_override: None,
                    config_overrides: Vec::new(),
                    workflow_refs: Vec::new(),
                    file_refs: Vec::new(),
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: None,
                },
                principal: json!({
                    "source": "bot_v2_worker_dispatch",
                    "botId": spec.bot_id,
                    "itemId": spec.item_id,
                    "workerRunId": spec.worker_run_id,
                }),
            }),
        )
        .await;

        if let Err(err) = submit_result {
            tracing::warn!(
                bot_id = %spec.bot_id,
                worker_run_id = %spec.worker_run_id,
                conversation_id = %conversation_id,
                error = %err,
                "bot worker conversation created but initial turn submission deferred"
            );
        }

        Ok(WorkerLaunchHandle {
            conversation_id: conversation_id.to_string(),
            delegation_run_id: None,
            worktree_path,
            git_branch,
        })
    }

    async fn inspect_conversation(
        &self,
        conversation_id: &str,
        _target_env_id: Option<&str>,
    ) -> BotResult<(Vec<String>, Option<Value>)> {
        let Ok(conv_uuid) = Uuid::parse_str(conversation_id) else {
            return Ok((Vec::new(), None));
        };

        let rows = sqlx::query(
            "SELECT payload_json FROM conversation_timeline_rows
             WHERE conversation_id = ?
             ORDER BY row_seq DESC
             LIMIT ?",
        )
        .bind(conv_uuid)
        .bind(WORKER_INSPECT_RECENT_LIMIT)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let mut messages: Vec<String> = rows
            .into_iter()
            .filter_map(|row| row.try_get::<String, _>("payload_json").ok())
            .filter_map(|raw| {
                let parsed: Value = serde_json::from_str(&raw).ok()?;
                parsed
                    .get("text")
                    .or_else(|| parsed.get("content"))
                    .or_else(|| parsed.get("summary"))
                    .and_then(Value::as_str)
                    .map(|text| text.trim().to_string())
                    .filter(|text| !text.is_empty())
            })
            .collect();
        messages.reverse();

        let pending_turn = sqlx::query(
            "SELECT id, status FROM conversation_turns
             WHERE conversation_id = ?
               AND status IN ('waiting_approval', 'waiting_input')
             ORDER BY created_at DESC
             LIMIT 1",
        )
        .bind(conv_uuid)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten();

        let pending_request = pending_turn.map(|row| {
            let turn_id = row
                .try_get::<String, _>("id")
                .unwrap_or_else(|_| conversation_id.to_string());
            let status = row
                .try_get::<String, _>("status")
                .unwrap_or_else(|_| "waiting_input".to_string());
            json!({
                "turnId": turn_id,
                "status": status,
                "conversationId": conversation_id,
            })
        });

        Ok((messages, pending_request))
    }

    async fn steer_conversation(
        &self,
        conversation_id: &str,
        _target_env_id: Option<&str>,
        instruction: &str,
    ) -> BotResult<()> {
        let conv_uuid = Uuid::parse_str(conversation_id).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid worker conversation_id `{conversation_id}`: {err}"
            ))
        })?;
        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| BotError::NotFound(format!("conversation `{conversation_id}`")))?;

        let raw_agent = session
            .agent_id
            .as_ref()
            .map(|id| id.as_str())
            .or(session.executor.as_deref())
            .unwrap_or("claude_code");
        let agent_id = parse_worker_agent_id(raw_agent);

        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        if let Some(expected_turn_id) = find_active_turn_id(&self.pool, conv_uuid).await
            && port
                .steer(ConversationSteerInput {
                    conversation_id: conv_uuid,
                    expected_turn_id,
                    operation_id: Uuid::new_v4(),
                    text: instruction.to_string(),
                    display_text: None,
                    images: Vec::new(),
                    file_refs: Vec::new(),
                    mode_override: None,
                    config_overrides: Vec::new(),
                    principal: json!({ "source": "bot_v2_worker_steer" }),
                    promoted_input_id: None,
                    promoted_input_expected_revision: None,
                    allow_interrupt_restart: false,
                })
                .await
                .is_ok()
        {
            return Ok(());
        }

        port.submit_input(SubmitConversationInput {
            conversation_id: conv_uuid,
            operation_id: Uuid::new_v4(),
            payload: ConversationInputPayload {
                continuation_policy: None,
                expected_binding_revision: None,
                agent_id,
                workspace_id: session.workspace_id,
                executor_profile_id: None,
                provider_instance_id: session.provider_instance_id,
                text: instruction.to_string(),
                display_text: None,
                images: Vec::new(),
                mode_override: None,
                config_overrides: Vec::new(),
                workflow_refs: Vec::new(),
                file_refs: Vec::new(),
                internal_prompt_contributions: Vec::new(),
                collaboration_origin: None,
            },
            principal: json!({ "source": "bot_v2_worker_steer" }),
        })
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;
        Ok(())
    }

    async fn respond_pending_request(
        &self,
        conversation_id: &str,
        _target_env_id: Option<&str>,
        response: Value,
    ) -> BotResult<WorkerRespondOutcome> {
        if response
            .get("escalateToHuman")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            let reason = response
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("explicitly escalated for human sign-off")
                .to_string();
            return Ok(WorkerRespondOutcome::EscalateToHuman {
                reason,
                payload: Some(response),
            });
        }

        let conv_uuid = Uuid::parse_str(conversation_id).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid worker conversation_id `{conversation_id}`: {err}"
            ))
        })?;
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());

        if let Some(permission_id) = response
            .get("permissionId")
            .or_else(|| response.get("permission_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let answer = response
                .get("response")
                .cloned()
                .unwrap_or_else(|| response.clone());
            port.respond_permission(RespondConversationPermission {
                conversation_id: conv_uuid,
                permission_id: permission_id.to_string(),
                response: answer,
            })
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;
            return Ok(WorkerRespondOutcome::Resolved);
        }

        if let Some(question_id) = response
            .get("questionId")
            .or_else(|| response.get("question_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let answer = response
                .get("response")
                .cloned()
                .unwrap_or_else(|| response.clone());
            port.respond_question(RespondConversationQuestion {
                conversation_id: conv_uuid,
                question_id: question_id.to_string(),
                response: answer,
            })
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;
            return Ok(WorkerRespondOutcome::Resolved);
        }

        Ok(WorkerRespondOutcome::EscalateToHuman {
            reason: "pending worker request requires human confirmation".to_string(),
            payload: Some(response),
        })
    }

    async fn cancel_execution(
        &self,
        conversation_id: Option<&str>,
        _delegation_run_id: Option<&str>,
        _target_env_id: Option<&str>,
        reason: Option<&str>,
    ) -> BotResult<()> {
        if let Some(raw_conv_id) = conversation_id
            && let Ok(conv_uuid) = Uuid::parse_str(raw_conv_id)
        {
            let port = ConversationSessionExecutionPort::new(self.conversations.clone());
            let _ = port
                .cancel_turn(CancelConversationTurn {
                    conversation_id: conv_uuid,
                    reason: reason.map(str::to_string),
                })
                .await;
            unregister_bot_session(conv_uuid);
        }
        Ok(())
    }

    async fn promote_to_user_thread(
        &self,
        conversation_id: &str,
        _worktree_path: Option<&str>,
    ) -> BotResult<String> {
        if let Ok(conv_uuid) = Uuid::parse_str(conversation_id) {
            unregister_bot_session(conv_uuid);
        }
        Ok(conversation_id.to_string())
    }

    async fn query_topology(&self) -> BotResult<WorkspaceTopologySnapshot> {
        let mut hosts = vec![WorkspaceTopologyHost {
            environment_id: "local".to_string(),
            label: self.local_host_label.clone(),
            is_local: true,
            online: true,
        }];

        if let Ok(profiles) = FileRemoteProfileHost::load(&self.data_dir).list().await {
            for profile in profiles {
                let env_id = profile.host_id.unwrap_or(profile.id);
                let label = if profile.name.trim().is_empty() {
                    profile.origin
                } else {
                    profile.name
                };
                hosts.push(WorkspaceTopologyHost {
                    environment_id: env_id,
                    label,
                    is_local: false,
                    online: true,
                });
            }
        }

        let mut projects = Vec::new();
        if let Ok(all_projects) = Project::find_all(&self.pool).await {
            for project in all_projects {
                let repos = ProjectRepo::find_repos_for_project(&self.pool, project.id)
                    .await
                    .unwrap_or_default();
                let root_path = repos
                    .first()
                    .map(|repo| repo.path.to_string_lossy().into_owned());
                let default_branch = repos
                    .first()
                    .and_then(|repo| repo.default_target_branch.clone());
                projects.push(WorkspaceTopologyProject {
                    project_id: project.id.to_string(),
                    name: project.name,
                    environment_id: "local".to_string(),
                    root_path,
                    default_branch,
                });
            }
        }

        let mut agents = Vec::new();
        if let Ok(views) = AgentManagementApplicationService::new(self.pool.clone())
            .list()
            .await
        {
            for view in views {
                if !view.enabled || view.retired {
                    continue;
                }
                agents.push(WorkspaceTopologyAgent {
                    agent_id: view.agent_id.as_str().to_string(),
                    display_name: view.display_name,
                    available: view.lifecycle == AgentLifecycleState::Ready,
                    default_model: None,
                });
            }
        }

        Ok(WorkspaceTopologySnapshot {
            generated_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            hosts,
            projects,
            agents,
        })
    }
}

/// Composed Bot v2 service container owned by `HostRuntime` and `ServerApplicationDomains`.
#[derive(Clone)]
pub struct BotRuntime {
    pub homes: Arc<FsBotHomeService>,
    pub items: Arc<SqliteBotItemService>,
    pub workers: Arc<DefaultBotWorkerOrchestrator>,
    pub memory: Arc<DefaultBotMemoryService>,
    pub connectors: Arc<DefaultBotConnectorService>,
    pub groups: Arc<DefaultGroupSpaceV2Service>,
    pub migrator: Arc<DefaultBotV2Migrator>,
    pub relay_tokens: Arc<BotRelayTokenRegistry>,
    pub relay_state: BotMcpRelayState,
    pub vault: Arc<dyn CredentialVault>,
    pub event_tx: broadcast::Sender<BotHostEvent>,
    pub exports_dir: PathBuf,
    pub bots_root: PathBuf,
    pub groups_root: PathBuf,
}

impl BotRuntime {
    /// Builds the full production/server `BotRuntime` and spawns its `BotHostEvent` -> `HostEventBus` bridge.
    pub async fn build(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: &Path,
        events: Arc<HostEventBus>,
    ) -> Self {
        if let Err(error) = ensure_bot_v2_schema(&pool).await {
            tracing::warn!(%error, "failed to ensure bot v2 sqlite schema during runtime build");
        }

        let (bots_root, groups_root, legacy_spaces_root) = resolve_bot_v2_roots(data_dir);
        let vault = open_credential_vault(data_dir).await;
        let adapter: Arc<dyn WorkerExecutionAdapter> = Arc::new(ServerWorkerExecutionAdapter::new(
            pool.clone(),
            conversations,
            data_dir.to_path_buf(),
        ));

        Self::from_parts(
            pool,
            bots_root,
            groups_root,
            legacy_spaces_root,
            data_dir.join("exports"),
            vault,
            adapter,
            events,
        )
    }

    /// Synchronous fallback used when `HostRuntime::build` is invoked without a pre-built `BotRuntime`.
    pub fn build_sync(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: &Path,
        events: Arc<HostEventBus>,
    ) -> Self {
        let (bots_root, groups_root, legacy_spaces_root) = resolve_bot_v2_roots(data_dir);
        let vault: Arc<dyn CredentialVault> = if cfg!(test) {
            Arc::new(MemoryVault::new())
        } else {
            Arc::new(EncryptedFileVault::new(
                data_dir.join("credentials.vault.enc"),
                derive_host_key(),
            ))
        };
        let adapter: Arc<dyn WorkerExecutionAdapter> = Arc::new(ServerWorkerExecutionAdapter::new(
            pool.clone(),
            conversations,
            data_dir.to_path_buf(),
        ));

        Self::from_parts(
            pool,
            bots_root,
            groups_root,
            legacy_spaces_root,
            data_dir.join("exports"),
            vault,
            adapter,
            events,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        pool: SqlitePool,
        bots_root: PathBuf,
        groups_root: PathBuf,
        legacy_spaces_root: PathBuf,
        exports_dir: PathBuf,
        vault: Arc<dyn CredentialVault>,
        adapter: Arc<dyn WorkerExecutionAdapter>,
        events: Arc<HostEventBus>,
    ) -> Self {
        let (event_tx, _) = broadcast::channel::<BotHostEvent>(BOT_EVENT_CHANNEL_CAPACITY);
        spawn_bot_event_bridge(event_tx.subscribe(), events);

        let homes = Arc::new(
            FsBotHomeService::new(pool.clone(), bots_root.clone())
                .with_event_sender(event_tx.clone()),
        );
        let items = Arc::new(SqliteBotItemService::with_event_sender(
            pool.clone(),
            event_tx.clone(),
        ));
        let workers = Arc::new(DefaultBotWorkerOrchestrator::new(items.clone(), adapter));
        let memory = Arc::new(DefaultBotMemoryService::with_noop_model(pool.clone()));
        let connectors = Arc::new(DefaultBotConnectorService::with_event_sender(
            pool.clone(),
            vault.clone(),
            event_tx.clone(),
        ));
        let groups = Arc::new(
            DefaultGroupSpaceV2Service::with_groups_root(pool.clone(), groups_root.clone())
                .with_event_broadcaster(event_tx.clone()),
        );
        let migration_config =
            BotV2MigrationConfig::new(legacy_spaces_root, bots_root.clone(), groups_root.clone());
        let migrator = Arc::new(DefaultBotV2Migrator::new(
            pool.clone(),
            vault.clone(),
            migration_config,
        ));
        let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
        let relay_state = BotMcpRelayState::new(
            connectors.clone() as Arc<dyn BotConnectorService>,
            pool,
            vault.clone(),
            relay_tokens.clone(),
        )
        .expect("build loopback bot MCP relay HTTP client");

        Self {
            homes,
            items,
            workers,
            memory,
            connectors,
            groups,
            migrator,
            relay_tokens,
            relay_state,
            vault,
            event_tx,
            exports_dir,
            bots_root,
            groups_root,
        }
    }

    /// Broadcasts a [`BotHostEvent`] onto the shared Bot v2 bus (bridged to `HostEventBus`).
    pub fn emit_event(&self, event: BotHostEvent) {
        let _ = self.event_tx.send(event);
    }

    /// Wires all Wave 3 integration hooks (product MCP Bot tools, Coordinator preamble deps,
    /// IM outbound credential vault, and optional loopback relay base URL).
    pub async fn attach_wave3_hooks(
        &self,
        events: Arc<HostEventBus>,
        relay_base_url: Option<String>,
    ) {
        let mcp_context = Arc::new(
            BotMcpToolsContext::new(
                self.homes.clone() as Arc<dyn BotHomeService>,
                self.items.clone() as Arc<dyn BotItemService>,
                self.workers.clone() as Arc<dyn BotWorkerOrchestrator>,
                self.memory.clone() as Arc<dyn BotMemoryService>,
                self.connectors.clone() as Arc<dyn BotConnectorService>,
            )
            .with_events(events),
        );
        crate::product_mcp::attach_product_mcp_bot_tools(mcp_context).await;

        let preamble_deps = Arc::new(BotPreambleDeps {
            homes: self.homes.clone() as Arc<dyn BotHomeService>,
            items: self.items.clone() as Arc<dyn BotItemService>,
            workers: self.workers.clone() as Arc<dyn BotWorkerOrchestrator>,
            connectors: self.connectors.clone() as Arc<dyn BotConnectorService>,
        });
        attach_bot_v2_preamble_deps(preamble_deps).await;

        crate::chat_notify::set_im_credential_vault(self.vault.clone()).await;

        if let Some(base_url) = relay_base_url {
            attach_bot_v2_relay(base_url, self.relay_tokens.clone());
        }
    }

    /// Updates the loopback relay base URL after the server socket binds an ephemeral port.
    pub fn attach_relay_base_url(&self, base_url: impl Into<String>) {
        attach_bot_v2_relay(base_url, self.relay_tokens.clone());
    }
}

fn resolve_bot_v2_roots(data_dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    if cfg!(test) {
        return (
            data_dir.join("bots"),
            data_dir.join("groups"),
            data_dir.join("spaces"),
        );
    }
    let bots_root = default_bots_root().unwrap_or_else(|_| data_dir.join("bots"));
    let groups_root = default_groups_root();
    let legacy_spaces_root =
        default_legacy_spaces_root().unwrap_or_else(|_| data_dir.join("spaces"));
    (bots_root, groups_root, legacy_spaces_root)
}

async fn open_credential_vault(data_dir: &Path) -> Arc<dyn CredentialVault> {
    if cfg!(test) {
        return Arc::new(MemoryVault::new());
    }
    let vault_path = default_vault_path();
    match PlatformCredentialVault::open_with_path(vault_path).await {
        Ok(vault) => Arc::new(vault),
        Err(error) => {
            tracing::warn!(
                %error,
                "failed to open PlatformCredentialVault; falling back to host-derived EncryptedFileVault"
            );
            Arc::new(EncryptedFileVault::new(
                data_dir.join("credentials.vault.enc"),
                derive_host_key(),
            ))
        }
    }
}

fn spawn_bot_event_bridge(mut rx: broadcast::Receiver<BotHostEvent>, events: Arc<HostEventBus>) {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    events.emit(BOT_V2_HOST_EVENT, &event);
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::debug!(
                        skipped,
                        "bot v2 host event bridge lagged; continuing with latest events"
                    );
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Arc;

    use application::{CommandRegistry, SqliteConversationRepository};
    use bots::items::InMemoryWorkerExecutionAdapter;
    use tempfile::TempDir;

    use super::*;
    use crate::{HeadlessServer, ServerBootstrapConfig, ServerToken};

    pub struct BotHostTestHarness {
        pub _temp: TempDir,
        pub commands: CommandRegistry<SqliteConversationRepository>,
        pub events: Arc<HostEventBus>,
        pub bots: BotRuntime,
        pub token: ServerToken,
        pub server: HeadlessServer,
    }

    pub async fn build_bot_host_test_harness() -> BotHostTestHarness {
        let temp = TempDir::new().expect("create temp dir for bot host tests");
        let data_dir = temp.path().to_path_buf();
        let token = crate::issue_host_token();
        let mut config = ServerBootstrapConfig::new(data_dir).with_token(token.clone());
        config.server.listen_addr = "127.0.0.1:0".parse().expect("parse loopback addr");
        config.bot_worker_adapter_override = Some(Arc::new(InMemoryWorkerExecutionAdapter::new()));
        let server = HeadlessServer::bootstrap(config)
            .await
            .expect("bootstrap headless server for bot host tests");

        let commands = server.runtime().commands().clone();
        let events = server.runtime().events().clone();
        let bots = server.bots().clone();

        BotHostTestHarness {
            _temp: temp,
            commands,
            events,
            bots,
            token,
            server,
        }
    }
}
