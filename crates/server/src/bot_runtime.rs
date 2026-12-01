//! Server-side Bot v2 runtime composition, concrete `WorkerExecutionAdapter`,
//! `BotHostEvent` -> `HostEventBus` bridge, Bot Home file watcher lifecycle,
//! Worker completion/rate-limit bridge, live Bot/Group chat orchestration,
//! and Wave 3 hook attachment.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use agents::{
    AgentId, AgentSessionConfigOverride, ContentBlock, ConversationInputPayload,
    ConversationTimelineRow, TimelineRow, TurnRole,
};
use api_types::{
    AgentLifecycleState,
    bot_v2::{
        BotChatEnsureResult, BotChatSendResult, BotChatSessionSummary, BotHostEvent, BotItemStatus,
        BotMigrationStatusResult, BotRecord, BotStatus, BotWorktreeStrategy, ConnectorOwnerKind,
        GroupCharterContent, GroupChatDispatchedTurn, GroupChatMessageRecord, GroupChatSendResult,
        GroupSpaceV2Record, UpdateBotItemRequest, WorkspaceTopologyAgent, WorkspaceTopologyHost,
        WorkspaceTopologyProject, WorkspaceTopologySnapshot,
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
    group::{
        DefaultGroupSpaceV2Service, GROUP_CHARTER_FILE, GroupRoundPolicy, GroupRoundScheduler,
        GroupSpaceV2Service, default_groups_root,
    },
    home::{
        BotHomeWatcher, CONNECTORS_FILE, FsBotHomeService, atomic_write_str, default_bots_root,
    },
    items::{
        DefaultBotWorkerOrchestrator, SqliteBotItemService, WorkerExecutionAdapter,
        WorkerLaunchHandle, WorkerLaunchSpec, WorkerRespondOutcome,
    },
    memory::DefaultBotMemoryService,
    migration::{BotV2MigrationConfig, DefaultBotV2Migrator, default_legacy_spaces_root},
};
use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
use conversations::{
    AfterTurnEvent, ConversationContext, ConversationSteerInput, SubmitConversationInput,
    isolated_workspace::{IsolatedWorkspaceError, create_isolated_workspace},
};
use db::{
    bot_v2_migration::{
        MigrationEntityKind, ensure_migration_state_table, get_migration_mapping,
        list_migration_mappings_by_kind, upsert_migration_mapping,
    },
    models::{
        bot_v2::{
            BotConnectorBindingDb, BotDb, BotWorkerRunDb, GroupChatMessageV2Db,
            NewGroupChatMessageV2Row, ensure_bot_v2_schema,
        },
        project::{CreateProject, Project},
        project_repo::ProjectRepo,
        session::{CreateSession, Session},
        task::{CreateTask, Task, TaskStatus},
        workspace::{CreateWorkspace, Workspace},
    },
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
use tokio::{sync::broadcast, task::JoinHandle};
use uuid::Uuid;

use crate::{
    bot_mcp_relay::{BotMcpRelayState, BotRelayTokenRegistry},
    bot_mcp_tools::BotMcpToolsContext,
    delegation_runtime::{
        BotPreambleDeps, BotSessionIdentity, attach_bot_v2_preamble_deps, attach_bot_v2_relay,
        register_bot_coordinator_session, register_bot_worker_session, unregister_bot_session,
        with_bot_session_mcp_scope,
    },
    host::{
        events::{BOT_V2_HOST_EVENT, HostEventBus},
        remote_profiles::FileRemoteProfileHost,
    },
};

const BOT_EVENT_CHANNEL_CAPACITY: usize = 512;
const WORKER_INSPECT_RECENT_LIMIT: i64 = 12;
const GROUP_CHARTER_PROMPT_MAX_CHARS: usize = 2_000;
const COORDINATOR_CHAT_KEY_PREFIX: &str = "coordinator_chat:";
const ITEM_RECONCILE_RETRY_ATTEMPTS: usize = 4;
const LAST_MESSAGE_PREVIEW_MAX_CHARS: usize = 140;

fn short_prefix(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

fn format_single_line_preview(raw: &str, max_chars: usize) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let mut chars = collapsed.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        Some(format!("{truncated}…"))
    } else {
        Some(truncated)
    }
}

fn model_config_overrides(model_id: Option<&str>) -> Vec<AgentSessionConfigOverride> {
    let Some(model) = model_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return Vec::new();
    };
    vec![AgentSessionConfigOverride {
        key: "model".to_string(),
        value: model.to_string(),
    }]
}

/// Concrete `crates/server` [`WorkerExecutionAdapter`] binding Bot v2 worker
/// orchestration to local conversations/workspaces and paired remote profiles.
#[derive(Clone)]
pub struct ServerWorkerExecutionAdapter {
    pool: SqlitePool,
    conversations: ConversationContext,
    data_dir: PathBuf,
    local_host_label: String,
    relay_tokens: Option<Arc<BotRelayTokenRegistry>>,
    issued_worker_tokens: Arc<Mutex<HashMap<Uuid, Vec<String>>>>,
}

impl ServerWorkerExecutionAdapter {
    pub fn new(pool: SqlitePool, conversations: ConversationContext, data_dir: PathBuf) -> Self {
        Self::with_relay_tokens(pool, conversations, data_dir, None)
    }

    pub fn with_relay_tokens(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: PathBuf,
        relay_tokens: Option<Arc<BotRelayTokenRegistry>>,
    ) -> Self {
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
            relay_tokens,
            issued_worker_tokens: Arc::new(Mutex::new(HashMap::new())),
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

        let branch = spec
            .git_branch
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("bot-worker-{}", short_prefix(&spec.worker_run_id, 8)));

        let task_title = spec
            .role_label
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("Bot Worker {}", spec.worker_run_id));

        let existing_workspaces = Workspace::find_by_project_id_with_status(&self.pool, project.id)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        match spec.worktree_strategy {
            BotWorktreeStrategy::NewWorktree => {
                if let Some(parent_entry) = existing_workspaces.first() {
                    let parent_ws = &parent_entry.workspace;
                    let isolated_ws_id = Uuid::new_v4();
                    match create_isolated_workspace(
                        &self.conversations,
                        parent_ws.id,
                        isolated_ws_id,
                        branch.clone(),
                        task_title.clone(),
                        "bot_worker",
                    )
                    .await
                    {
                        Ok((ws_id, _evidence)) => {
                            let created = Workspace::find_by_id(&self.pool, ws_id)
                                .await
                                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                            let resolved_dir = spec
                                .worktree_path
                                .clone()
                                .or_else(|| {
                                    created.as_ref().and_then(|w| w.agent_working_dir.clone())
                                })
                                .or_else(|| created.as_ref().and_then(|w| w.container_ref.clone()))
                                .or_else(|| bot_home_path.map(str::to_string));
                            let task_id = created.as_ref().map(|w| w.task_id);
                            return Ok((ws_id, task_id, resolved_dir, Some(branch)));
                        }
                        Err(IsolatedWorkspaceError::NoRepositories) => {
                            tracing::debug!(
                                project_id = %project.id,
                                worker_run_id = %spec.worker_run_id,
                                "project has no git repositories for worktree checkout; creating worktree-flagged workspace record"
                            );
                        }
                        Err(err) => {
                            return Err(BotError::Internal(anyhow::anyhow!(
                                "failed to create isolated worker worktree: {err}"
                            )));
                        }
                    }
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

                let task = Task::create(
                    &self.pool,
                    &CreateTask {
                        project_id: project.id,
                        title: task_title,
                        description: Some(spec.prompt.clone()),
                        status: Some(TaskStatus::InProgress),
                        parent_workspace_id: existing_workspaces.first().map(|w| w.workspace.id),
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
                        parent_workspace_id: existing_workspaces.first().map(|w| w.workspace.id),
                        branch: branch.clone(),
                        container_ref: Some(working_dir.clone()),
                        use_worktree: true,
                        agent_working_dir: Some(working_dir.clone()),
                    },
                    Uuid::new_v4(),
                    task.id,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                Ok((workspace.id, Some(task.id), Some(working_dir), Some(branch)))
            }
            BotWorktreeStrategy::ExistingWorktree => {
                let target_path = spec
                    .worktree_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        BotError::InvalidInput(
                            "existing_worktree strategy requires a non-empty worktree_path"
                                .to_string(),
                        )
                    })?
                    .to_string();

                if let Some(matched) = existing_workspaces.iter().find(|entry| {
                    entry.workspace.container_ref.as_deref() == Some(target_path.as_str())
                        || entry.workspace.agent_working_dir.as_deref()
                            == Some(target_path.as_str())
                }) {
                    let ws = &matched.workspace;
                    return Ok((
                        ws.id,
                        Some(ws.task_id),
                        Some(target_path),
                        spec.git_branch.clone().or_else(|| Some(ws.branch.clone())),
                    ));
                }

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
                        container_ref: Some(target_path.clone()),
                        use_worktree: false,
                        agent_working_dir: Some(target_path.clone()),
                    },
                    Uuid::new_v4(),
                    task.id,
                )
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

                Ok((workspace.id, Some(task.id), Some(target_path), Some(branch)))
            }
            BotWorktreeStrategy::Root => {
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
            BotWorktreeStrategy::Scratch => {
                let scratch_dir = self
                    .data_dir
                    .join("bot-scratch")
                    .join(short_prefix(&spec.worker_run_id, 32));
                std::fs::create_dir_all(&scratch_dir).map_err(|err| {
                    BotError::Internal(anyhow::anyhow!(
                        "failed to create worker scratch directory {}: {err}",
                        scratch_dir.display()
                    ))
                })?;
                let working_dir = scratch_dir.to_string_lossy().into_owned();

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
    }

    fn revoke_worker_tokens_for_conversation(&self, conversation_id: Uuid) {
        if let Some(registry) = self.relay_tokens.as_ref() {
            if let Ok(mut guard) = self.issued_worker_tokens.lock()
                && let Some(tokens) = guard.remove(&conversation_id)
            {
                for token in tokens {
                    registry.revoke(&token);
                }
            }
            registry.prune_expired();
        }
    }
}

fn parse_worker_agent_id(raw: &str) -> BotResult<AgentId> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return AgentId::parse("claude_code").map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "built-in claude_code agent id invalid: {err}"
            ))
        });
    }
    let normalized = trimmed.to_ascii_lowercase();
    AgentId::parse(&normalized).map_err(|err| {
        BotError::InvalidInput(format!("invalid or unknown agent_id `{trimmed}`: {err}"))
    })
}

async fn find_active_turn_id(pool: &SqlitePool, conversation_id: Uuid) -> Option<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM conversation_turns
         WHERE conversation_id = ?
           AND status IN ('pending', 'queued', 'running', 'blocked')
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

        let agent_id = parse_worker_agent_id(&spec.agent_id)?;
        let config_overrides = model_config_overrides(spec.model_id.as_deref());

        let bot = BotDb::get_by_id(&self.pool, &spec.bot_id).await?;
        let bot_home_path = bot.as_ref().map(|record| PathBuf::from(&record.home_path));

        let (workspace_id, task_id, worktree_path, git_branch) = self
            .resolve_local_workspace(&spec, bot.as_ref().map(|record| record.home_path.as_str()))
            .await?;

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
                    config_overrides,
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
            unregister_bot_session(conversation_id);
            self.revoke_worker_tokens_for_conversation(conversation_id);
            return Err(BotError::Internal(anyhow::anyhow!(
                "failed to submit initial turn for bot worker `{}` (conversation `{}`): {err}",
                spec.worker_run_id,
                conversation_id
            )));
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
               AND status = 'blocked'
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
                .try_get::<Uuid, _>("id")
                .map(|id| id.to_string())
                .unwrap_or_else(|_| conversation_id.to_string());
            let status = row
                .try_get::<String, _>("status")
                .unwrap_or_else(|_| "blocked".to_string());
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
            .unwrap_or("");
        let agent_id = parse_worker_agent_id(raw_agent)?;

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
        let Some(raw_conv_id) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        let conv_uuid = Uuid::parse_str(raw_conv_id).map_err(|err| {
            BotError::InvalidInput(format!(
                "invalid worker conversation_id `{raw_conv_id}`: {err}"
            ))
        })?;

        // Always unregister the bot session and revoke/prune relay tokens before
        // returning, even if turn cancellation reports an error.
        unregister_bot_session(conv_uuid);
        self.revoke_worker_tokens_for_conversation(conv_uuid);

        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        if let Err(err) = port
            .cancel_turn(CancelConversationTurn {
                conversation_id: conv_uuid,
                reason: reason.map(str::to_string),
            })
            .await
        {
            let msg = err.to_string();
            let lower = msg.to_ascii_lowercase();
            let benign_no_active_turn = lower.contains("no active turn")
                || lower.contains("not found")
                || lower.contains("already completed")
                || lower.contains("already cancelled");
            if benign_no_active_turn {
                tracing::debug!(
                    conversation_id = %conv_uuid,
                    error = %err,
                    "worker cancel_turn reported no active turn to interrupt"
                );
            } else {
                tracing::warn!(
                    conversation_id = %conv_uuid,
                    error = %err,
                    "failed to cancel active bot worker turn"
                );
                return Err(BotError::Internal(anyhow::anyhow!(
                    "failed to cancel worker conversation `{conv_uuid}`: {err}"
                )));
            }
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
            self.revoke_worker_tokens_for_conversation(conv_uuid);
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
    pool: SqlitePool,
    conversations: ConversationContext,
    watchers: Arc<Mutex<HashMap<String, BotHomeWatcher>>>,
    event_bridge_task: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl BotRuntime {
    /// Builds the full production/server `BotRuntime` and spawns its `BotHostEvent` -> `HostEventBus` bridge.
    pub async fn build(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: &Path,
        events: Arc<HostEventBus>,
    ) -> anyhow::Result<Self> {
        if let Err(error) = ensure_bot_v2_schema(&pool).await {
            tracing::warn!(%error, "failed to ensure bot v2 sqlite schema during runtime build");
        }

        let (bots_root, groups_root, legacy_spaces_root) = resolve_bot_v2_roots(data_dir);
        let vault = open_credential_vault().await;
        let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
        let adapter: Arc<dyn WorkerExecutionAdapter> =
            Arc::new(ServerWorkerExecutionAdapter::with_relay_tokens(
                pool.clone(),
                conversations.clone(),
                data_dir.to_path_buf(),
                Some(relay_tokens.clone()),
            ));

        Self::from_parts_with_tokens(
            pool,
            conversations,
            bots_root,
            groups_root,
            legacy_spaces_root,
            data_dir.join("exports"),
            vault,
            adapter,
            relay_tokens,
            events,
        )
    }

    /// Synchronous fallible builder used by `build_sync`.
    pub fn try_build_sync(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: &Path,
        events: Arc<HostEventBus>,
    ) -> anyhow::Result<Self> {
        let (bots_root, groups_root, legacy_spaces_root) = resolve_bot_v2_roots(data_dir);
        let vault = open_credential_vault_sync();
        let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
        let adapter: Arc<dyn WorkerExecutionAdapter> =
            Arc::new(ServerWorkerExecutionAdapter::with_relay_tokens(
                pool.clone(),
                conversations.clone(),
                data_dir.to_path_buf(),
                Some(relay_tokens.clone()),
            ));

        Self::from_parts_with_tokens(
            pool,
            conversations,
            bots_root,
            groups_root,
            legacy_spaces_root,
            data_dir.join("exports"),
            vault,
            adapter,
            relay_tokens,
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
        match Self::try_build_sync(pool, conversations, data_dir, events) {
            Ok(runtime) => runtime,
            Err(error) => {
                tracing::error!(%error, "synchronous BotRuntime fallback initialization failed");
                panic!("failed to initialize synchronous BotRuntime fallback: {error}");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_parts(
        pool: SqlitePool,
        conversations: ConversationContext,
        bots_root: PathBuf,
        groups_root: PathBuf,
        legacy_spaces_root: PathBuf,
        exports_dir: PathBuf,
        vault: Arc<dyn CredentialVault>,
        adapter: Arc<dyn WorkerExecutionAdapter>,
        events: Arc<HostEventBus>,
    ) -> anyhow::Result<Self> {
        let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
        Self::from_parts_with_tokens(
            pool,
            conversations,
            bots_root,
            groups_root,
            legacy_spaces_root,
            exports_dir,
            vault,
            adapter,
            relay_tokens,
            events,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_parts_with_tokens(
        pool: SqlitePool,
        conversations: ConversationContext,
        bots_root: PathBuf,
        groups_root: PathBuf,
        legacy_spaces_root: PathBuf,
        exports_dir: PathBuf,
        vault: Arc<dyn CredentialVault>,
        adapter: Arc<dyn WorkerExecutionAdapter>,
        relay_tokens: Arc<BotRelayTokenRegistry>,
        events: Arc<HostEventBus>,
    ) -> anyhow::Result<Self> {
        let (event_tx, _) = broadcast::channel::<BotHostEvent>(BOT_EVENT_CHANNEL_CAPACITY);

        let homes = Arc::new(
            FsBotHomeService::new(pool.clone(), bots_root.clone())
                .with_event_sender(event_tx.clone()),
        );
        let items = Arc::new(SqliteBotItemService::with_event_sender(
            pool.clone(),
            event_tx.clone(),
        ));
        let workers = Arc::new(DefaultBotWorkerOrchestrator::new(items.clone(), adapter));
        let memory = Arc::new(DefaultBotMemoryService::with_rule_based_model(pool.clone()));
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
        let relay_state = BotMcpRelayState::new(
            connectors.clone() as Arc<dyn BotConnectorService>,
            pool.clone(),
            vault.clone(),
            relay_tokens.clone(),
        )
        .map_err(|err| {
            anyhow::anyhow!("failed to build loopback bot MCP relay HTTP client: {err}")
        })?;

        let bridge_handle =
            spawn_bot_event_bridge(event_tx.subscribe(), events, connectors.clone());

        Ok(Self {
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
            pool,
            conversations,
            watchers: Arc::new(Mutex::new(HashMap::new())),
            event_bridge_task: Arc::new(Mutex::new(bridge_handle)),
        })
    }

    /// Broadcasts a [`BotHostEvent`] onto the shared Bot v2 bus (bridged to `HostEventBus`).
    pub fn emit_event(&self, event: BotHostEvent) {
        let _ = self.event_tx.send(event);
    }

    /// Takes ownership of the spawned `BotHostEvent` -> `HostEventBus` bridge task handle
    /// so `HeadlessServer` can abort/await it cleanly on shutdown and `Drop`.
    pub fn take_event_bridge_task(&self) -> Option<JoinHandle<()>> {
        self.event_bridge_task
            .lock()
            .ok()
            .and_then(|mut guard| guard.take())
    }

    /// Starts watching a single Bot's `Bot Home` directory for debounced file changes.
    pub fn watch_bot_home(&self, bot_id: &str, home_path: &Path) {
        if !home_path.exists() {
            return;
        }
        match BotHomeWatcher::watch(
            bot_id.to_string(),
            home_path.to_path_buf(),
            self.event_tx.clone(),
        ) {
            Ok(watcher) => {
                if let Ok(mut guard) = self.watchers.lock() {
                    guard.insert(bot_id.to_string(), watcher);
                }
            }
            Err(error) => {
                tracing::warn!(
                    bot_id = %bot_id,
                    path = %home_path.display(),
                    %error,
                    "failed to start BotHomeWatcher"
                );
            }
        }
    }

    /// Stops watching a Bot's `Bot Home` directory (e.g. on deletion).
    pub fn unwatch_bot_home(&self, bot_id: &str) {
        if let Ok(mut guard) = self.watchers.lock() {
            guard.remove(bot_id);
        }
    }

    /// Starts `BotHomeWatcher` for every active Bot currently persisted in SQLite.
    pub async fn start_watching_all_active_bots(&self) {
        match self.homes.list_bots(Some(BotStatus::Active)).await {
            Ok(bots) => {
                for bot in bots {
                    self.watch_bot_home(&bot.id, Path::new(&bot.home_path));
                }
            }
            Err(error) => {
                tracing::warn!(%error, "failed to enumerate active bots for BotHomeWatcher boot");
            }
        }
    }

    /// Stops all active `BotHomeWatcher` instances cleanly.
    pub fn stop_all_watchers(&self) {
        if let Ok(mut guard) = self.watchers.lock() {
            guard.clear();
        }
    }

    /// Stops all watchers and aborts any internally held bridge task.
    pub fn shutdown(&self) {
        self.stop_all_watchers();
        if let Some(task) = self.take_event_bridge_task() {
            task.abort();
        }
    }

    /// Spawns the `HostEventBus` observer that bridges Worker conversation turn completion
    /// and rate-limit events back to `DefaultBotWorkerOrchestrator` and parent `BotItem`s.
    pub fn spawn_worker_event_bridge(&self, events: Arc<HostEventBus>) -> JoinHandle<()> {
        let mut rx = events.subscribe();
        let events_for_task = Arc::clone(&events);
        let pool = self.pool.clone();
        let workers = self.workers.clone();
        let items = self.items.clone();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        if event.channel == "conversation-after-turn" {
                            if let Ok(after_turn) =
                                serde_json::from_value::<AfterTurnEvent>(event.payload)
                            {
                                let conv_id = after_turn.conversation_id;
                                handle_worker_after_turn_event(&pool, &workers, &items, after_turn)
                                    .await;
                                emit_bot_changed_for_coordinator_conversation(
                                    &pool,
                                    &events_for_task,
                                    conv_id,
                                )
                                .await;
                            }
                        } else if let Some(channel_conv_id) =
                            event.channel.strip_prefix("conversation-rate-limit:")
                        {
                            handle_worker_rate_limit_event(
                                &pool,
                                &workers,
                                channel_conv_id,
                                &event.payload,
                            )
                            .await;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::debug!(
                            skipped,
                            "bot v2 worker event bridge lagged; continuing with latest events"
                        );
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        })
    }

    /// Idempotently creates or retrieves the Bot's durable Coordinator conversation rooted at
    /// `bot.home_path`, persists the link in `bot_v2_migration_state`, and registers the
    /// Coordinator session with `delegation_runtime`.
    pub async fn ensure_bot_chat(&self, bot_id: &str) -> BotResult<BotChatEnsureResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let mut resolved_conv_uuid: Option<Uuid> = None;

        if let Ok(Some(mapping)) =
            get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key).await
            && let Some(raw_cid) = mapping.primary_conversation_id.as_deref()
            && let Ok(uuid) = Uuid::parse_str(raw_cid)
            && Session::find_by_id(&self.pool, uuid)
                .await
                .ok()
                .flatten()
                .is_some()
        {
            resolved_conv_uuid = Some(uuid);
        }

        // Preserve conversation continuity for legacy Bots migrated into Bot v2.
        if resolved_conv_uuid.is_none()
            && let Ok(migrated_bots) =
                list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in migrated_bots {
                if entry.v2_id == bot.id
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                    && Session::find_by_id(&self.pool, uuid)
                        .await
                        .ok()
                        .flatten()
                        .is_some()
                {
                    resolved_conv_uuid = Some(uuid);
                    break;
                }
            }
        }

        let conv_uuid = if let Some(existing) = resolved_conv_uuid {
            existing
        } else {
            let (workspace_id, task_id) = self.ensure_bot_home_workspace(&bot).await?;
            let agent_id = parse_worker_agent_id(bot.default_agent_id.as_deref().unwrap_or(""))?;
            let conversation_id = Uuid::new_v4();
            Session::create(
                &self.pool,
                &CreateSession {
                    executor: Some(agent_id.as_str().to_string()),
                    agent_id: Some(agent_id),
                    provider_instance_id: None,
                    task_id: Some(task_id),
                    name: Some(format!("{} Coordinator", bot.name)),
                    initial_prompt: None,
                    status: None,
                },
                conversation_id,
                workspace_id,
            )
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

            conversation_id
        };

        let conv_id_str = conv_uuid.to_string();
        let metadata = json!({
            "kind": "bot_coordinator_chat",
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &coordinator_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_coordinator_session(
            conv_uuid,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
        );

        let conversation_id = conv_uuid.to_string();
        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conversation_id.clone()),
            conversation_id,
        })
    }

    async fn ensure_bot_home_workspace(
        &self,
        bot: &api_types::bot_v2::BotRecord,
    ) -> BotResult<(Uuid, Uuid)> {
        let home_path = bot.home_path.clone();
        if let Err(err) = std::fs::create_dir_all(&home_path) {
            tracing::warn!(
                bot_id = %bot.id,
                path = %home_path,
                %err,
                "failed to ensure bot home directory before creating coordinator workspace"
            );
        }

        let project = if let Some(existing) =
            Project::find_any_by_root_path(&self.pool, &home_path)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        {
            existing
        } else {
            let created = Project::create(
                &self.pool,
                &CreateProject {
                    name: format!("Bot Home: {}", bot.slug),
                    root_path: home_path.clone(),
                    parent_project_id: None,
                    repositories: Vec::new(),
                },
                Uuid::new_v4(),
            )
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
            let _ = Project::set_hidden(&self.pool, created.id, true).await;
            created
        };

        let existing_workspaces = Workspace::find_by_project_id_with_status(&self.pool, project.id)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        if let Some(existing) = existing_workspaces.first() {
            return Ok((existing.workspace.id, existing.workspace.task_id));
        }

        let task = Task::create(
            &self.pool,
            &CreateTask {
                project_id: project.id,
                title: format!("{} Coordinator", bot.name),
                description: Some(format!("Durable Coordinator chat for Bot {}", bot.name)),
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
                branch: format!("bot-home-{}", short_prefix(&bot.slug, 24)),
                container_ref: Some(home_path.clone()),
                use_worktree: false,
                agent_working_dir: Some(home_path),
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        Ok((workspace.id, task.id))
    }

    /// Sends a user (or mailbox/group) message to a Bot's durable Coordinator conversation,
    /// honoring `bot.default_agent_id` and `bot.default_model`.
    pub async fn send_bot_chat_message(
        &self,
        bot_id: &str,
        content: &str,
        principal_source: &str,
    ) -> BotResult<BotChatSendResult> {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err(BotError::InvalidInput(
                "message content cannot be empty".to_string(),
            ));
        }

        let bot = self.homes.get_bot(bot_id).await?;
        let ensured = self.ensure_bot_chat(&bot.id).await?;
        let conv_uuid = Uuid::parse_str(&ensured.conversation_id).map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "invalid ensured conversation_id `{}`: {err}",
                ensured.conversation_id
            ))
        })?;
        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| {
                BotError::NotFound(format!("conversation `{}`", ensured.conversation_id))
            })?;

        let agent_id = parse_worker_agent_id(bot.default_agent_id.as_deref().unwrap_or(""))?;
        let config_overrides = model_config_overrides(bot.default_model.as_deref());
        let bot_home_path = Some(PathBuf::from(&bot.home_path));

        register_bot_coordinator_session(conv_uuid, bot.id.clone(), bot_home_path.clone());

        let identity = BotSessionIdentity::coordinator(bot.id.clone(), bot_home_path);
        let port = ConversationSessionExecutionPort::new(self.conversations.clone());
        let submission = with_bot_session_mcp_scope(
            identity,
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
                    text: trimmed.to_string(),
                    display_text: None,
                    images: Vec::new(),
                    mode_override: None,
                    config_overrides,
                    workflow_refs: Vec::new(),
                    file_refs: Vec::new(),
                    internal_prompt_contributions: Vec::new(),
                    collaboration_origin: None,
                },
                principal: json!({
                    "source": principal_source,
                    "botId": bot.id,
                }),
            }),
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err.to_string())))?;

        let turn_id = submission
            .turn
            .as_ref()
            .map(|turn| turn.turn_id)
            .unwrap_or(submission.input.id)
            .to_string();

        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatSendResult {
            bot_id: bot.id,
            conversation_id: ensured.conversation_id,
            turn_id,
        })
    }

    /// Lists all Coordinator conversation sessions for `bot_id` (active session + historical
    /// sessions under the bot's home workspace), ordered newest activity first.
    pub async fn list_bot_chat_sessions(&self, bot_id: &str) -> BotResult<Vec<BotChatSessionSummary>> {
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let active_conv_id = get_migration_mapping(&self.pool, MigrationEntityKind::Run, &coordinator_key)
            .await
            .ok()
            .flatten()
            .and_then(|mapping| mapping.primary_conversation_id);

        let mut sessions_by_id: HashMap<Uuid, Session> = HashMap::new();
        if let Some(project) = Project::find_any_by_root_path(&self.pool, &bot.home_path)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
        {
            let workspaces = Workspace::find_by_project_id_with_status(&self.pool, project.id)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
            for ws in workspaces {
                let ws_sessions = Session::find_by_workspace_id(&self.pool, ws.workspace.id)
                    .await
                    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
                for session in ws_sessions {
                    sessions_by_id.insert(session.id, session);
                }
            }
        }

        if let Some(active_id_str) = active_conv_id.as_deref()
            && let Ok(active_uuid) = Uuid::parse_str(active_id_str)
            && !sessions_by_id.contains_key(&active_uuid)
            && let Ok(Some(session)) = Session::find_by_id(&self.pool, active_uuid).await
        {
            sessions_by_id.insert(session.id, session);
        }

        let mut sessions: Vec<Session> = sessions_by_id.into_values().collect();
        sessions.sort_by(|a, b| {
            b.updated_at
                .cmp(&a.updated_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });

        let mut summaries = Vec::with_capacity(sessions.len());
        for session in sessions {
            let conv_id = session.id.to_string();
            let message_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM conversation_turns WHERE conversation_id = ?",
            )
            .bind(session.id)
            .fetch_one(&self.pool)
            .await
            .unwrap_or(0);
            summaries.push(BotChatSessionSummary {
                is_active: active_conv_id.as_deref() == Some(conv_id.as_str()),
                conversation_id: conv_id,
                name: session.name,
                created_at: session.created_at.to_rfc3339_opts(SecondsFormat::Millis, true),
                updated_at: session.updated_at.to_rfc3339_opts(SecondsFormat::Millis, true),
                message_count: message_count.max(0) as usize,
            });
        }
        Ok(summaries)
    }

    /// Creates a brand-new Coordinator conversation session for `bot_id`, sets it as active,
    /// and emits `BotHostEvent::BotChanged`.
    pub async fn new_bot_chat_session(&self, bot_id: &str) -> BotResult<BotChatEnsureResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let (workspace_id, task_id) = self.ensure_bot_home_workspace(&bot).await?;
        let agent_id = parse_worker_agent_id(bot.default_agent_id.as_deref().unwrap_or(""))?;
        let conversation_id = Uuid::new_v4();
        Session::create(
            &self.pool,
            &CreateSession {
                executor: Some(agent_id.as_str().to_string()),
                agent_id: Some(agent_id),
                provider_instance_id: None,
                task_id: Some(task_id),
                name: Some(format!("{} Coordinator", bot.name)),
                initial_prompt: None,
                status: None,
            },
            conversation_id,
            workspace_id,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        let conv_id_str = conversation_id.to_string();
        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let metadata = json!({
            "kind": "bot_coordinator_chat",
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &coordinator_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_coordinator_session(
            conversation_id,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
        );
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conv_id_str.clone()),
            conversation_id: conv_id_str,
        })
    }

    /// Switches the active Coordinator conversation for `bot_id` to an existing session.
    pub async fn switch_bot_chat_session(
        &self,
        bot_id: &str,
        conversation_id: &str,
    ) -> BotResult<BotChatEnsureResult> {
        let bot = self.homes.get_bot(bot_id).await?;
        let conv_uuid = Uuid::parse_str(conversation_id.trim()).map_err(|err| {
            BotError::InvalidInput(format!("invalid conversation_id `{conversation_id}`: {err}"))
        })?;
        let existing = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        if existing.is_none() {
            return Err(BotError::NotFound(format!(
                "conversation `{conversation_id}`"
            )));
        }

        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let conv_id_str = conv_uuid.to_string();
        let coordinator_key = format!("{COORDINATOR_CHAT_KEY_PREFIX}{}", bot.id);
        let metadata = json!({
            "kind": "bot_coordinator_chat",
            "homePath": bot.home_path,
        });
        upsert_migration_mapping(
            &self.pool,
            MigrationEntityKind::Run,
            &coordinator_key,
            &bot.id,
            Some(conv_id_str.as_str()),
            &metadata,
        )
        .await
        .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;

        register_bot_coordinator_session(
            conv_uuid,
            bot.id.clone(),
            Some(PathBuf::from(&bot.home_path)),
        );
        self.emit_event(BotHostEvent::BotChanged {
            bot_id: bot.id.clone(),
        });

        Ok(BotChatEnsureResult {
            bot_id: bot.id,
            session_id: Some(conv_id_str.clone()),
            conversation_id: conv_id_str,
        })
    }

    /// Populates `last_message_preview` and `last_message_at` on each [`BotRecord`] from
    /// the Bot's active Coordinator conversation timeline (`conversation_timeline_rows`).
    pub async fn enrich_bots_with_last_message(&self, bots: &mut [BotRecord]) {
        if bots.is_empty() {
            return;
        }
        if ensure_migration_state_table(&self.pool).await.is_err() {
            return;
        }

        let mut active_conv_by_bot_id: HashMap<String, Uuid> = HashMap::new();
        if let Ok(run_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Run).await
        {
            for entry in run_mappings {
                if let Some(bot_id) = entry.legacy_id.strip_prefix(COORDINATOR_CHAT_KEY_PREFIX)
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                {
                    active_conv_by_bot_id.insert(bot_id.to_string(), uuid);
                }
            }
        }
        if let Ok(bot_mappings) =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot).await
        {
            for entry in bot_mappings {
                if !active_conv_by_bot_id.contains_key(&entry.v2_id)
                    && let Some(raw_cid) = entry.primary_conversation_id.as_deref()
                    && let Ok(uuid) = Uuid::parse_str(raw_cid)
                {
                    active_conv_by_bot_id.insert(entry.v2_id, uuid);
                }
            }
        }

        for bot in bots.iter_mut() {
            let Some(&conv_uuid) = active_conv_by_bot_id.get(&bot.id) else {
                continue;
            };
            if let Some((preview, timestamp)) =
                extract_latest_conversation_message_preview(&self.pool, conv_uuid).await
            {
                bot.last_message_preview = Some(preview);
                bot.last_message_at = Some(timestamp);
            }
        }
    }

    /// Populates `last_message_preview` and `last_message_at` on each [`GroupSpaceV2Record`]
    /// from the newest row in `group_chat_messages_v2`.
    pub async fn enrich_groups_with_last_message(&self, groups: &mut [GroupSpaceV2Record]) {
        if groups.is_empty() {
            return;
        }
        for group in groups.iter_mut() {
            let row = sqlx::query(
                "SELECT sender_name, content, created_at
                 FROM group_chat_messages_v2
                 WHERE group_id = ?
                 ORDER BY created_at DESC, id DESC
                 LIMIT 1",
            )
            .bind(&group.id)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten();
            let Some(row) = row else {
                continue;
            };
            let sender_name = row
                .try_get::<String, _>("sender_name")
                .unwrap_or_default();
            let content = row.try_get::<String, _>("content").unwrap_or_default();
            let created_at = row.try_get::<String, _>("created_at").ok();
            let trimmed_sender = sender_name.trim();
            let raw_preview = if trimmed_sender.is_empty()
                || trimmed_sender.eq_ignore_ascii_case("you")
                || trimmed_sender.eq_ignore_ascii_case("user")
                || trimmed_sender == "我"
            {
                content
            } else {
                format!("{trimmed_sender}: {content}")
            };
            if let Some(preview) =
                format_single_line_preview(&raw_preview, LAST_MESSAGE_PREVIEW_MAX_CHARS)
            {
                group.last_message_preview = Some(preview);
                group.last_message_at = created_at;
            }
        }
    }

    /// Returns whether legacy connector inheritance selection is required and the number
    /// of migrated Bots and Connector Accounts.
    pub async fn migration_status(&self) -> BotResult<BotMigrationStatusResult> {
        ensure_migration_state_table(&self.pool)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
        let needs_connector_inheritance_selection = self
            .migrator
            .needs_connector_inheritance_selection()
            .await?;
        let migrated_bot_count =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::Bot)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .len();
        let migrated_account_count =
            list_migration_mappings_by_kind(&self.pool, MigrationEntityKind::ConnectorAccount)
                .await
                .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
                .len();

        Ok(BotMigrationStatusResult {
            needs_connector_inheritance_selection,
            migrated_bot_count,
            migrated_account_count,
        })
    }

    /// Marks the legacy connector inheritance selection prompt as resolved.
    pub async fn migration_resolve(&self) -> BotResult<bool> {
        self.migrator.mark_connector_inheritance_resolved().await?;
        Ok(true)
    }

    /// Reads `<group.home_path>/GROUP.md` safely, returning an empty string if absent.
    pub async fn read_group_charter(&self, group_id: &str) -> BotResult<GroupCharterContent> {
        let detail = self.groups.get_group(group_id).await?;
        let path = PathBuf::from(&detail.group.home_path).join(GROUP_CHARTER_FILE);
        let content = if path.exists() {
            std::fs::read_to_string(&path).map_err(|err| {
                BotError::Internal(anyhow::anyhow!(
                    "failed to read group charter {}: {err}",
                    path.display()
                ))
            })?
        } else {
            String::new()
        };
        Ok(GroupCharterContent {
            content,
            path: path.to_string_lossy().into_owned(),
        })
    }

    /// Atomically writes `<group.home_path>/GROUP.md` and emits `BotHostEvent::GroupSpaceChanged`.
    pub async fn write_group_charter(
        &self,
        group_id: &str,
        content: &str,
    ) -> BotResult<GroupCharterContent> {
        let detail = self.groups.get_group(group_id).await?;
        let group_home = PathBuf::from(&detail.group.home_path);
        std::fs::create_dir_all(&group_home).map_err(|err| {
            BotError::Internal(anyhow::anyhow!(
                "failed to create group home {}: {err}",
                group_home.display()
            ))
        })?;
        let path = group_home.join(GROUP_CHARTER_FILE);
        atomic_write_str(&path, content)?;
        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });
        Ok(GroupCharterContent {
            content: content.to_string(),
            path: path.to_string_lossy().into_owned(),
        })
    }

    /// Lists persisted Group chat messages (and their dispatched Bot Coordinator turns) in
    /// chronological order.
    pub async fn list_group_chat_messages(
        &self,
        group_id: &str,
        limit: Option<usize>,
    ) -> BotResult<Vec<GroupChatMessageRecord>> {
        let _detail = self.groups.get_group(group_id).await?;
        GroupChatMessageV2Db::list_by_group(&self.pool, group_id, limit)
            .await
            .map_err(BotError::from)
    }

    /// Routes a Group chat message using `GroupRoundScheduler` (respecting `@mentions` and
    /// `group.governance_mode`), prepends concise Group Charter (`GROUP.md`) context,
    /// dispatches turns to each selected Bot Coordinator, persists the message record,
    /// and emits `GroupSpaceChanged`.
    pub async fn send_group_chat_message(
        &self,
        group_id: &str,
        content: &str,
        sender_name: Option<&str>,
    ) -> BotResult<GroupChatSendResult> {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err(BotError::InvalidInput(
                "group message content cannot be empty".to_string(),
            ));
        }

        let detail = self.groups.get_group(group_id).await?;
        let roster = self.groups.load_group_roster(group_id).await?;
        if roster.is_empty() {
            return Err(BotError::InvalidInput(format!(
                "group `{}` has no active member bots",
                detail.group.id
            )));
        }

        let mut scheduler = GroupRoundScheduler::new(
            detail.group.id.clone(),
            GroupRoundPolicy::new(detail.group.governance_mode),
            roster,
        );
        let plan = scheduler.on_user_message(trimmed);

        let mut seen = HashSet::new();
        let mut routed_bot_ids = Vec::new();
        for scheduled in plan.queue {
            let bot_id = scheduled.seat.bot_id().to_string();
            if seen.insert(bot_id.clone()) {
                routed_bot_ids.push(bot_id);
            }
        }
        if routed_bot_ids.is_empty()
            && let Some(active) = plan.active_turn
        {
            routed_bot_ids.push(active.seat.bot_id().to_string());
        }

        let charter = self.read_group_charter(&detail.group.id).await?;
        let charter_excerpt = {
            let trimmed_charter = charter.content.trim();
            if trimmed_charter.is_empty() {
                None
            } else if trimmed_charter.chars().count() > GROUP_CHARTER_PROMPT_MAX_CHARS {
                Some(format!(
                    "{}…",
                    short_prefix(trimmed_charter, GROUP_CHARTER_PROMPT_MAX_CHARS)
                ))
            } else {
                Some(trimmed_charter.to_string())
            }
        };

        let sender_label = sender_name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("User");
        let mut prompt_sections = vec![format!(
            "[Group Space: {} ({}) | Governance: {} | Sender: {}]",
            detail.group.name,
            detail.group.id,
            detail.group.governance_mode.as_str(),
            sender_label
        )];
        if let Some(excerpt) = charter_excerpt {
            prompt_sections.push(format!("## Group Charter (GROUP.md)\n{excerpt}"));
        }
        prompt_sections.push(format!("## Message\n{trimmed}"));
        let formatted_prompt = prompt_sections.join("\n\n");

        let mut dispatched_turns = Vec::with_capacity(routed_bot_ids.len());
        for bot_id in &routed_bot_ids {
            let sent = self
                .send_bot_chat_message(bot_id, &formatted_prompt, "group_v2_chat")
                .await?;
            dispatched_turns.push(GroupChatDispatchedTurn {
                bot_id: sent.bot_id,
                conversation_id: sent.conversation_id,
                turn_id: sent.turn_id,
            });
        }

        let persisted = GroupChatMessageV2Db::insert(
            &self.pool,
            NewGroupChatMessageV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: detail.group.id.clone(),
                sender_name: Some(sender_label.to_string()),
                content: trimmed.to_string(),
                routed_bot_ids: routed_bot_ids.clone(),
                dispatched_turns: dispatched_turns.clone(),
            },
        )
        .await
        .map_err(BotError::from)?;

        self.emit_event(BotHostEvent::GroupSpaceChanged {
            group_id: detail.group.id.clone(),
        });

        Ok(GroupChatSendResult {
            group_id: detail.group.id,
            message_id: Some(persisted.id),
            created_at: Some(persisted.created_at),
            routed_bot_ids,
            dispatched_turns,
        })
    }

    /// Deletes all polymorphic `bot_connector_bindings` owned by a Bot or GroupSpace.
    pub async fn cleanup_owner_connector_bindings(
        &self,
        owner_kind: ConnectorOwnerKind,
        owner_id: &str,
    ) -> BotResult<usize> {
        let bindings = BotConnectorBindingDb::list_by_owner(&self.pool, owner_kind, owner_id)
            .await
            .map_err(BotError::from)?;
        let mut deleted = 0usize;
        for binding in bindings {
            if BotConnectorBindingDb::delete_by_owner_and_binding_id(
                &self.pool,
                owner_kind,
                owner_id,
                &binding.binding_id,
            )
            .await
            .map_err(BotError::from)?
            {
                deleted += 1;
            }
        }
        if deleted > 0 {
            self.emit_event(BotHostEvent::BotConnectorBindingsChanged {
                owner_kind,
                owner_id: owner_id.to_string(),
            });
        }
        Ok(deleted)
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

async fn handle_worker_after_turn_event(
    pool: &SqlitePool,
    workers: &Arc<DefaultBotWorkerOrchestrator>,
    items: &Arc<SqliteBotItemService>,
    event: AfterTurnEvent,
) {
    let conv_id_str = event.conversation_id.to_string();
    let Ok(Some(worker)) = BotWorkerRunDb::get_by_conversation_id(pool, &conv_id_str).await else {
        return;
    };
    if worker.status.is_terminal() {
        return;
    }

    let normalized_status = event.status.trim().to_ascii_lowercase();
    let succeeded = match normalized_status.as_str() {
        "completed" | "done" => true,
        "failed" | "error" | "cancelled" | "canceled" => false,
        _ => return,
    };

    let summary_or_err = if succeeded {
        extract_latest_conversation_summary(pool, event.conversation_id)
            .await
            .or_else(|| event.stop_reason.clone())
    } else {
        event
            .error_message
            .clone()
            .or_else(|| event.stop_reason.clone())
            .or_else(|| Some(format!("worker turn ended with status `{}`", event.status)))
    };

    if let Err(error) = workers
        .handle_worker_completion(&worker.id, succeeded, summary_or_err.as_deref())
        .await
    {
        tracing::warn!(
            worker_run_id = %worker.id,
            conversation_id = %conv_id_str,
            %error,
            "failed to record bot worker turn completion"
        );
        return;
    }

    reconcile_parent_item_after_worker_settlement(workers, items, &worker.item_id, summary_or_err)
        .await;
}

async fn handle_worker_rate_limit_event(
    pool: &SqlitePool,
    workers: &Arc<DefaultBotWorkerOrchestrator>,
    channel_conv_id: &str,
    payload: &Value,
) {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind != "rate_limited" {
        return;
    }

    let conv_id = payload
        .get("conversationId")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(channel_conv_id);

    let Ok(Some(worker)) = BotWorkerRunDb::get_by_conversation_id(pool, conv_id).await else {
        return;
    };
    if worker.status.is_terminal() {
        return;
    }

    let reset_at = payload
        .get("rateLimit")
        .and_then(|rl| rl.get("resetAt").or_else(|| rl.get("reset_at")))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            (Utc::now() + ChronoDuration::minutes(5)).to_rfc3339_opts(SecondsFormat::Secs, true)
        });
    let engine_id = payload
        .get("rateLimit")
        .and_then(|rl| rl.get("engineId").or_else(|| rl.get("engine_id")))
        .and_then(Value::as_str)
        .unwrap_or("agent");
    let reason = format!("usage limit reached on `{engine_id}`");

    if let Err(error) = workers
        .handle_usage_limit_pause(&worker.id, &reset_at, Some(&reason))
        .await
    {
        tracing::warn!(
            worker_run_id = %worker.id,
            conversation_id = %conv_id,
            %error,
            "failed to pause bot worker on usage limit event"
        );
    }
}

async fn emit_bot_changed_for_coordinator_conversation(
    pool: &SqlitePool,
    events: &HostEventBus,
    conversation_id: Uuid,
) {
    let conv_id_str = conversation_id.to_string();
    let row = sqlx::query(
        "SELECT v2_id FROM bot_v2_migration_state
         WHERE ((entity_kind = 'run' AND legacy_id LIKE 'coordinator_chat:%')
                OR entity_kind = 'bot')
           AND primary_conversation_id = ?
         LIMIT 1",
    )
    .bind(&conv_id_str)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    if let Some(row) = row
        && let Ok(bot_id) = row.try_get::<String, _>("v2_id")
        && !bot_id.trim().is_empty()
    {
        events.emit(BOT_V2_HOST_EVENT, &BotHostEvent::BotChanged { bot_id });
    }
}

async fn extract_latest_conversation_message_preview(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Option<(String, String)> {
    extract_latest_conversation_message_preview_with_limit(
        pool,
        conversation_id,
        LAST_MESSAGE_PREVIEW_MAX_CHARS,
    )
    .await
}

async fn extract_latest_conversation_message_preview_with_limit(
    pool: &SqlitePool,
    conversation_id: Uuid,
    max_chars: usize,
) -> Option<(String, String)> {
    let rows = sqlx::query(
        "SELECT row_json FROM conversation_timeline_rows
         WHERE conversation_id = ?
           AND deleted_sequence IS NULL
         ORDER BY sort_index DESC
         LIMIT 24",
    )
    .bind(conversation_id)
    .fetch_all(pool)
    .await
    .ok()?;

    for row in rows {
        let Ok(raw) = row.try_get::<String, _>("row_json") else {
            continue;
        };
        let Ok(timeline_row) = serde_json::from_str::<TimelineRow>(&raw) else {
            continue;
        };
        let ConversationTimelineRow::MessageTurn { turn, .. } = timeline_row.row else {
            continue;
        };
        if turn.role == TurnRole::System {
            continue;
        }
        let text_parts: Vec<&str> = turn
            .blocks
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => {
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed)
                    }
                }
                _ => None,
            })
            .collect();
        if text_parts.is_empty() {
            continue;
        }
        let joined = text_parts.join(" ");
        if let Some(preview) = format_single_line_preview(&joined, max_chars) {
            let timestamp = turn
                .completed_at
                .unwrap_or(turn.timestamp)
                .to_rfc3339_opts(SecondsFormat::Millis, true);
            return Some((preview, timestamp));
        }
    }
    None
}

async fn extract_latest_conversation_summary(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Option<String> {
    extract_latest_conversation_message_preview_with_limit(pool, conversation_id, 500)
        .await
        .map(|(preview, _)| preview)
}

async fn reconcile_parent_item_after_worker_settlement(
    workers: &Arc<DefaultBotWorkerOrchestrator>,
    items: &Arc<SqliteBotItemService>,
    item_id: &str,
    last_summary_or_err: Option<String>,
) {
    let Ok(all_workers) = workers.list_item_workers(item_id).await else {
        return;
    };
    if all_workers.is_empty() || all_workers.iter().any(|w| !w.status.is_terminal()) {
        return;
    }

    let any_failed = all_workers
        .iter()
        .any(|w| w.status == api_types::bot_v2::BotWorkerStatus::Failed);

    for attempt in 0..ITEM_RECONCILE_RETRY_ATTEMPTS {
        let Ok(item) = items.get_item(item_id).await else {
            return;
        };
        if !matches!(item.status, BotItemStatus::Working | BotItemStatus::Waiting) {
            return;
        }
        let req = if any_failed {
            UpdateBotItemRequest {
                item_id: item.id.clone(),
                expected_version: item.version,
                title: None,
                summary: None,
                status: Some(BotItemStatus::NeedsYou),
                priority: None,
                needs_you_reason: Some(Some(
                    last_summary_or_err
                        .clone()
                        .unwrap_or_else(|| "worker execution failed".to_string()),
                )),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            }
        } else {
            UpdateBotItemRequest {
                item_id: item.id.clone(),
                expected_version: item.version,
                title: None,
                summary: last_summary_or_err.clone(),
                status: Some(BotItemStatus::Done),
                priority: None,
                needs_you_reason: Some(None),
                needs_you_payload: Some(None),
                waiting_until: Some(None),
                waiting_event_topic: Some(None),
            }
        };

        match items.update_item(req).await {
            Ok(_) => return,
            Err(BotError::OptimisticLockConflict { .. })
                if attempt + 1 < ITEM_RECONCILE_RETRY_ATTEMPTS =>
            {
                continue;
            }
            Err(error) => {
                tracing::warn!(
                    item_id = %item_id,
                    %error,
                    "failed to reconcile parent bot_item status after worker settlement"
                );
                return;
            }
        }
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

async fn open_credential_vault() -> Arc<dyn CredentialVault> {
    if cfg!(test) {
        return Arc::new(MemoryVault::new());
    }
    let vault_path = default_vault_path();
    match PlatformCredentialVault::open_with_path(vault_path.clone()).await {
        Ok(vault) => Arc::new(vault),
        Err(error) => {
            tracing::warn!(
                %error,
                vault_path = %vault_path.display(),
                "failed to open PlatformCredentialVault; falling back to persistent keyfile on canonical vault path"
            );
            open_canonical_vault_fallback(vault_path)
        }
    }
}

fn open_credential_vault_sync() -> Arc<dyn CredentialVault> {
    if cfg!(test) {
        return Arc::new(MemoryVault::new());
    }
    open_canonical_vault_fallback(default_vault_path())
}

fn open_canonical_vault_fallback(vault_path: PathBuf) -> Arc<dyn CredentialVault> {
    match PlatformCredentialVault::open_fallback_sync(vault_path.clone()) {
        Ok(vault) => Arc::new(vault),
        Err(error) => {
            tracing::warn!(
                %error,
                vault_path = %vault_path.display(),
                "failed to open persistent keyfile fallback; using deterministic host key on canonical vault path"
            );
            Arc::new(EncryptedFileVault::new(vault_path, derive_host_key()))
        }
    }
}

fn spawn_bot_event_bridge(
    mut rx: broadcast::Receiver<BotHostEvent>,
    events: Arc<HostEventBus>,
    connectors: Arc<DefaultBotConnectorService>,
) -> Option<JoinHandle<()>> {
    if tokio::runtime::Handle::try_current().is_err() {
        return None;
    }
    Some(tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => {
                    if let BotHostEvent::BotHomeFileChanged {
                        ref bot_id,
                        ref relative_path,
                    } = event
                        && relative_path == CONNECTORS_FILE
                        && let Err(error) = connectors
                            .sync_connectors_file_to_db(ConnectorOwnerKind::Bot, bot_id)
                            .await
                    {
                        tracing::warn!(
                            bot_id = %bot_id,
                            %error,
                            "failed to sync connectors.json to sqlite after BotHomeWatcher event"
                        );
                    }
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
    }))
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

    #[test]
    fn parse_worker_agent_id_rejects_unknown_explicit_agent_and_defaults_when_empty() {
        let default_agent = parse_worker_agent_id("").expect("empty defaults to claude_code");
        assert_eq!(default_agent.as_str(), "claude_code");

        let valid = parse_worker_agent_id("codex").expect("valid explicit agent");
        assert_eq!(valid.as_str(), "codex");

        let uppercase =
            parse_worker_agent_id("CLAUDE_CODE").expect("uppercase legacy agent id normalizes");
        assert_eq!(uppercase.as_str(), "claude_code");

        let err = parse_worker_agent_id("not a valid agent id!!!")
            .expect_err("invalid explicit agent must error");
        assert!(matches!(err, BotError::InvalidInput(_)));
    }

    #[test]
    fn short_prefix_is_utf8_safe_for_multibyte_ids() {
        let chinese = "测试机器人名称超过八个字";
        assert_eq!(short_prefix(chinese, 8), "测试机器人名称超");
    }

    #[test]
    fn format_single_line_preview_collapses_whitespace_and_truncates_utf8() {
        assert_eq!(format_single_line_preview("   \n\t  ", 20), None);
        assert_eq!(
            format_single_line_preview("第一行\n\n  第二行\t测试", 20),
            Some("第一行 第二行 测试".to_string())
        );
        assert_eq!(
            format_single_line_preview("一二三四五六七八九十", 5),
            Some("一二三四五…".to_string())
        );
    }

    #[tokio::test]
    async fn bot_v2_list_enriches_last_message_preview_and_resets_on_new_session() {
        use agents::{ContentBlock, ConversationTimelineRow, MessageTurn, TimelineRow, TurnRole};
        use application::Principal;
        use remote_protocol::OperationId;

        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();

        // Create bot with uppercase legacy defaultAgentId to verify case-insensitive session creation too
        let created = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "name": "Preview Bot",
                    "slug": "preview-bot",
                    "defaultAgentId": "CLAUDE_CODE",
                    "defaultModel": "claude-sonnet-4-5"
                }),
            )
            .await
            .expect("bot_v2.create");
        let bot_id = created.data["id"].as_str().expect("bot id").to_string();

        let ensured = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.chat_ensure",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.chat_ensure");
        let first_conv_id = Uuid::parse_str(
            ensured.data["conversationId"]
                .as_str()
                .expect("conversationId"),
        )
        .expect("valid uuid");

        let msg_ts = Utc::now();
        let row = TimelineRow {
            row_id: "turn-preview-1".to_string(),
            revision: 1,
            row: ConversationTimelineRow::MessageTurn {
                turn: MessageTurn {
                    id: "turn-preview-1".to_string(),
                    role: TurnRole::Assistant,
                    blocks: vec![ContentBlock::Text {
                        text: "最新的助手回复\n第二行内容".to_string(),
                    }],
                    timestamp: msg_ts,
                    usage: None,
                    duration_ms: None,
                    model: None,
                    completed_at: Some(msg_ts),
                    agent_message_id: None,
                },
                phase: "completed".to_string(),
                fork_point_status: None,
            },
        };
        let row_json = serde_json::to_string(&row).expect("serialize TimelineRow");
        sqlx::query(
            "INSERT INTO conversation_timeline_rows (conversation_id, sort_index, row_id, revision, row_json)
             VALUES (?, 1, ?, 1, ?)",
        )
        .bind(first_conv_id)
        .bind(&row.row_id)
        .bind(&row_json)
        .execute(&harness.bots.pool)
        .await
        .expect("insert timeline row");

        let listed = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.list",
                OperationId::new(),
                json!({}),
            )
            .await
            .expect("bot_v2.list");
        let entry = listed
            .data
            .as_array()
            .expect("bot list array")
            .iter()
            .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
            .expect("created bot present");
        assert_eq!(
            entry["lastMessagePreview"].as_str(),
            Some("最新的助手回复 第二行内容")
        );
        assert!(entry["lastMessageAt"].as_str().is_some());

        // Starting a new conversation with uppercase defaultAgentId succeeds and clears preview
        let renewed = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.chat_new_session",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.chat_new_session");
        assert_ne!(
            renewed.data["conversationId"].as_str(),
            Some(first_conv_id.to_string().as_str())
        );

        let listed_after_new = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.list",
                OperationId::new(),
                json!({}),
            )
            .await
            .expect("bot_v2.list after new session");
        let entry_after_new = listed_after_new
            .data
            .as_array()
            .expect("bot list array")
            .iter()
            .find(|item| item["id"].as_str() == Some(bot_id.as_str()))
            .expect("created bot present");
        assert!(entry_after_new["lastMessagePreview"].is_null());
    }
}
