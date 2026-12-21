use super::*;

/// Concrete `crates/server` [`WorkerExecutionAdapter`] binding Bot v2 worker
/// orchestration to local conversations/workspaces and paired remote profiles.
#[derive(Clone)]
pub(super) struct CachedRemoteHostProbe {
    pub(super) probed_at: Instant,
    pub(super) online: bool,
    pub(super) remote_projects: Vec<Value>,
    pub(super) remote_agents: Vec<Value>,
}

#[derive(Clone)]
pub struct ServerWorkerExecutionAdapter {
    pub(super) pool: SqlitePool,
    pub(super) conversations: ConversationContext,
    pub(super) data_dir: PathBuf,
    pub(super) local_host_label: String,
    pub(super) remote_forwarder: Arc<PairedHostMcpForwarder>,
    pub(super) remote_topology_cache: Arc<Mutex<HashMap<String, CachedRemoteHostProbe>>>,
    pub(super) relay_tokens: Option<Arc<BotRelayTokenRegistry>>,
    pub(super) issued_worker_tokens: Arc<Mutex<HashMap<Uuid, Vec<String>>>>,
    pub(super) worker_runs_by_conversation: Arc<Mutex<HashMap<Uuid, String>>>,
    pub(super) global_default_agent: Arc<StdRwLock<Option<AgentId>>>,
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
        Self::with_relay_tokens_and_default_agent(
            pool,
            conversations,
            data_dir,
            relay_tokens,
            Arc::new(StdRwLock::new(None)),
        )
    }

    pub fn with_relay_tokens_and_default_agent(
        pool: SqlitePool,
        conversations: ConversationContext,
        data_dir: PathBuf,
        relay_tokens: Option<Arc<BotRelayTokenRegistry>>,
        global_default_agent: Arc<StdRwLock<Option<AgentId>>>,
    ) -> Self {
        let local_host_label = std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "Local Host".to_string());
        let remote_forwarder = Arc::new(PairedHostMcpForwarder::new(data_dir.clone()));
        Self {
            pool,
            conversations,
            data_dir,
            local_host_label,
            remote_forwarder,
            remote_topology_cache: Arc::new(Mutex::new(HashMap::new())),
            relay_tokens,
            issued_worker_tokens: Arc::new(Mutex::new(HashMap::new())),
            worker_runs_by_conversation: Arc::new(Mutex::new(HashMap::new())),
            global_default_agent,
        }
    }

    pub(super) async fn resolve_remote_project_target(
        &self,
        env_id: &str,
        requested_project: Option<&str>,
        strategy: BotWorktreeStrategy,
        mode_limit: OrchestrationModeLimit,
    ) -> BotResult<(Option<String>, bool)> {
        let trimmed = requested_project
            .map(str::trim)
            .filter(|value| !value.is_empty());

        if strategy == BotWorktreeStrategy::Scratch && trimmed.is_none() {
            return Ok((None, true));
        }

        if let Some(raw) = trimmed
            && Uuid::parse_str(raw).is_ok()
        {
            return Ok((
                Some(raw.to_string()),
                strategy == BotWorktreeStrategy::Scratch,
            ));
        }

        let listed = self
            .remote_forwarder
            .forward_tool_call_with_timeout(
                env_id,
                "project_list",
                json!({}),
                mode_limit,
                Some(REMOTE_WORKER_POLL_TIMEOUT),
            )
            .await
            .map_err(|err| map_orchestration_error_to_bot_error(env_id, err))?;

        let projects = listed
            .get("projects")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        if let Some(needle) = trimmed {
            let matched = projects.iter().find(|entry| {
                let id_match = entry
                    .get("project_id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.eq_ignore_ascii_case(needle));
                let name_match = entry
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.eq_ignore_ascii_case(needle));
                let path_match = entry
                    .get("root_path")
                    .and_then(Value::as_str)
                    .is_some_and(|path| path.eq_ignore_ascii_case(needle));
                id_match || name_match || path_match
            });
            let Some(project) = matched else {
                return Err(BotError::NotFound(format!(
                    "project `{needle}` was not found on remote host `{env_id}`"
                )));
            };
            let project_id = project
                .get("project_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    BotError::Internal(anyhow::anyhow!(
                        "remote host `{env_id}` returned project `{needle}` without a valid project_id"
                    ))
                })?
                .to_string();
            return Ok((Some(project_id), strategy == BotWorktreeStrategy::Scratch));
        }

        if let Some(first_id) = projects.first().and_then(|entry| {
            entry
                .get("project_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }) {
            return Ok((Some(first_id), false));
        }

        match strategy {
            BotWorktreeStrategy::Root | BotWorktreeStrategy::Scratch => Ok((None, true)),
            BotWorktreeStrategy::NewWorktree | BotWorktreeStrategy::ExistingWorktree => {
                Err(BotError::InvalidInput(format!(
                    "no registered project is available on remote host `{env_id}` for `{}` strategy; specify target_project_id or use scratch strategy",
                    strategy.as_str()
                )))
            }
        }
    }

    pub(super) async fn resolve_local_workspace(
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

    pub(super) fn resolve_agent_id(&self, explicit: &str) -> BotResult<AgentId> {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return parse_worker_agent_id(trimmed);
        }
        if let Ok(guard) = self.global_default_agent.read()
            && let Some(default_agent) = guard.as_ref()
        {
            return Ok(default_agent.clone());
        }
        parse_worker_agent_id("")
    }

    pub(super) fn revoke_worker_tokens_for_conversation(&self, conversation_id: Uuid) {
        if let Some(registry) = self.relay_tokens.as_ref() {
            if let Ok(mut runs) = self.worker_runs_by_conversation.lock()
                && let Some(worker_run_id) = runs.remove(&conversation_id)
            {
                registry.revoke_by_worker_run_id(&worker_run_id);
            }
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

    pub(super) async fn revoke_worker_tokens_for_conversation_async(&self, conversation_id: Uuid) {
        self.revoke_worker_tokens_for_conversation(conversation_id);
        if let Some(registry) = self.relay_tokens.as_ref() {
            let conv_id_str = conversation_id.to_string();
            if let Ok(Some(worker)) =
                BotWorkerRunDb::get_by_conversation_id(&self.pool, &conv_id_str).await
            {
                registry.revoke_by_worker_run_id(&worker.id);
            }
        }
    }
}

pub(super) fn parse_worker_agent_id(raw: &str) -> BotResult<AgentId> {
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

pub(super) async fn find_active_turn_id(pool: &SqlitePool, conversation_id: Uuid) -> Option<Uuid> {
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
