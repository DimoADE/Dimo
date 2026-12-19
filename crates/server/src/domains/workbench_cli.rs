//! Native Host commands for the unified `dimo` Workbench CLI surface:
//! - `workspace_ps`
//! - `worktree_create`
//! - `ui.open_file`
//! - `ui.open_diff`
//! - `ui.open_changed_files`
//! - `terminal_list`
//! - `terminal_send`
//! - `terminal_wait`

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use agents::{AgentTerminalId, HostTerminalSnapshot, terminal::agent_terminal_registry};
use application::ApplicationError;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use db::models::{
    project::Project,
    project_repo::ProjectRepo,
    session::{Session, SessionStatus},
    task::{CreateTask, Task, TaskStatus},
    workspace::{CreateWorkspace, Workspace},
    workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
};
use deployment::Deployment;
use local_deployment::pty::PtyError;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::FromRow;
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;

use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

/// `HostEventBus` channel used to broadcast Workbench UI open intents
/// (`ui.open_file`, `ui.open_diff`, `ui.open_changed_files`) to Desktop/Web clients.
pub const WORKBENCH_UI_INTENT_EVENT: &str = "workbench-ui-intent";

const DEFAULT_PS_LIMIT: usize = 50;
const MAX_PS_LIMIT: usize = 200;
const TERMINAL_IDLE_WINDOW: Duration = Duration::from_millis(1_500);
const TERMINAL_POLL_INTERVAL: Duration = Duration::from_millis(100);
const MAX_EXCERPT_CHARS: usize = 8_192;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspacePsArgs {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default, alias = "project_id")]
    project_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeCreateArgs {
    #[serde(alias = "project_id")]
    project_id: Uuid,
    branch: String,
    #[serde(default, alias = "base_ref")]
    base_ref: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalListArgs {
    #[serde(default, alias = "workspace_id")]
    workspace_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiOpenFileArgs {
    path: String,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    column: Option<u32>,
    #[serde(default, alias = "workspace_id")]
    workspace_id: Option<String>,
    #[serde(default, alias = "project_id")]
    project_id: Option<String>,
    #[serde(default)]
    focus: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiOpenDiffArgs {
    path: String,
    #[serde(default)]
    staged: Option<bool>,
    #[serde(default, alias = "workspace_id")]
    workspace_id: Option<String>,
    #[serde(default, alias = "project_id")]
    project_id: Option<String>,
    #[serde(default)]
    focus: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiOpenChangedFilesArgs {
    #[serde(default)]
    mode: Option<String>,
    #[serde(default, alias = "workspace_id")]
    workspace_id: Option<String>,
    #[serde(default, alias = "project_id")]
    project_id: Option<String>,
    #[serde(default)]
    focus: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalSendArgs {
    #[serde(alias = "terminal_id", alias = "sessionId", alias = "session_id")]
    terminal_id: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    enter: Option<bool>,
    #[serde(default)]
    interrupt: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TerminalWaitArgs {
    #[serde(alias = "terminal_id", alias = "sessionId", alias = "session_id")]
    terminal_id: String,
    #[serde(alias = "wait_for", alias = "for")]
    wait_for: String,
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default, alias = "timeout_secs", alias = "timeout")]
    timeout_secs: Option<u64>,
}

#[derive(Debug, FromRow)]
struct RunningWorkerRow {
    id: String,
    item_id: String,
    bot_id: String,
    target_project_id: Option<String>,
    worktree_path: Option<String>,
    git_branch: Option<String>,
    agent_id: String,
    status: String,
}

impl ServerApplicationDomains {
    /// `workspace_ps`: Compact orchestration overview across active workspaces,
    /// active sessions, running Bot v2 workers, and live terminals.
    pub(crate) async fn workspace_ps(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorkspacePsArgs = parse(args).unwrap_or_default();
        let limit = args
            .limit
            .unwrap_or(DEFAULT_PS_LIMIT)
            .clamp(1, MAX_PS_LIMIT);

        let workspaces = match args
            .project_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw_project_id) => {
                let project_id = Uuid::parse_str(raw_project_id).map_err(|_| {
                    ApplicationError::bad_request(format!("invalid projectId `{raw_project_id}`"))
                })?;
                Workspace::fetch_by_project_id(&self.pool, project_id)
                    .await
                    .map_err(internal_error)?
            }
            None => Workspace::fetch_all(&self.pool, None)
                .await
                .map_err(internal_error)?,
        };

        let active_workspaces: Vec<Workspace> = workspaces
            .into_iter()
            .filter(|ws| !ws.archived)
            .take(limit)
            .collect();

        let running_workers: Vec<RunningWorkerRow> = sqlx::query_as::<_, RunningWorkerRow>(
            "SELECT id, item_id, bot_id, target_project_id, worktree_path, git_branch, agent_id, status
             FROM bot_worker_runs
             WHERE status IN ('preparing', 'running', 'waiting_for_input', 'usage_limit_paused')
             ORDER BY updated_at DESC, id ASC",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default();

        let live_agent_terminals = agent_terminal_registry().list_live().await;
        let live_pty_sessions = self.deployment.pty().list_sessions();

        let mut items = Vec::with_capacity(active_workspaces.len());
        for ws in active_workspaces {
            let ws_path = ws.container_ref.clone().unwrap_or_default();
            let norm_ws_path = normalize_path_for_match(&ws_path);

            let sessions = Session::find_by_workspace_id(&self.pool, ws.id)
                .await
                .unwrap_or_default();
            let active_sessions: Vec<Value> = sessions
                .into_iter()
                .filter(|s| !matches!(s.status, SessionStatus::Archived | SessionStatus::Done))
                .map(|s| {
                    json!({
                        "sessionId": s.id.to_string(),
                        "name": s.name,
                        "status": s.status.to_string(),
                        "agentId": s.agent_id.map(|id| id.as_str().to_owned()),
                    })
                })
                .collect();

            let ws_project_id = ws.project_id.to_string();
            let matched_workers: Vec<Value> = running_workers
                .iter()
                .filter(|worker| {
                    let path_match = !norm_ws_path.is_empty()
                        && worker
                            .worktree_path
                            .as_deref()
                            .map(normalize_path_for_match)
                            .is_some_and(|wp| !wp.is_empty() && wp == norm_ws_path);
                    let branch_match = worker
                        .target_project_id
                        .as_deref()
                        .is_some_and(|pid| pid == ws_project_id)
                        && worker
                            .git_branch
                            .as_deref()
                            .is_some_and(|b| !b.is_empty() && b == ws.branch);
                    path_match || branch_match
                })
                .map(|worker| {
                    json!({
                        "workerRunId": worker.id,
                        "botId": worker.bot_id,
                        "itemId": worker.item_id,
                        "agentId": worker.agent_id,
                        "status": worker.status,
                        "branch": worker.git_branch,
                    })
                })
                .collect();

            let mut matched_terminals: Vec<Value> = live_agent_terminals
                .iter()
                .filter(|term| {
                    !norm_ws_path.is_empty()
                        && term
                            .cwd
                            .as_ref()
                            .map(|p| normalize_path_for_match(&p.to_string_lossy()))
                            .is_some_and(|cwd| {
                                !cwd.is_empty()
                                    && (cwd == norm_ws_path
                                        || cwd.starts_with(&format!("{norm_ws_path}/")))
                            })
                })
                .map(|term| {
                    json!({
                        "terminalId": term.terminal_id.to_string(),
                        "agentSessionId": term.agent_session_id.to_string(),
                        "command": term.command,
                        "cwd": term.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
                    })
                })
                .collect();

            for pty in &live_pty_sessions {
                let cwd = normalize_path_for_match(&pty.working_dir.to_string_lossy());
                if !norm_ws_path.is_empty()
                    && !cwd.is_empty()
                    && (cwd == norm_ws_path || cwd.starts_with(&format!("{norm_ws_path}/")))
                {
                    matched_terminals.push(json!({
                        "terminalId": pty.session_id.to_string(),
                        "kind": "pty",
                        "cwd": pty.working_dir.to_string_lossy().into_owned(),
                        "running": pty.running,
                    }));
                }
            }

            items.push(json!({
                "workspaceId": ws.id.to_string(),
                "projectId": ws_project_id,
                "name": ws.name,
                "branch": ws.branch,
                "path": ws_path,
                "activeSessions": active_sessions,
                "runningWorkers": matched_workers,
                "liveTerminals": matched_terminals,
            }));
        }

        Ok(json!({
            "workspaces": items,
        }))
    }

    /// `worktree_create`: CLI-friendly single-round-trip creation of an isolated git worktree
    /// workspace for a project and explicit branch name.
    pub(crate) async fn worktree_create(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WorktreeCreateArgs = parse(args)?;
        let branch = args.branch.trim();
        if branch.is_empty() {
            return Err(ApplicationError::bad_request(
                "worktree_create requires a non-empty `branch`",
            ));
        }

        let project = Project::find_by_id(&self.pool, args.project_id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found(format!("project {}", args.project_id)))?;
        let repos = ProjectRepo::find_repos_for_project(&self.pool, args.project_id)
            .await
            .map_err(internal_error)?;
        if repos.is_empty() {
            return Err(ApplicationError::bad_request(format!(
                "project `{}` has no registered git repositories",
                project.name
            )));
        }

        let display_title = args
            .title
            .as_deref()
            .or(args.name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(branch)
            .to_owned();

        let owner_task = Task::create(
            &self.pool,
            &CreateTask {
                project_id: args.project_id,
                title: display_title.clone(),
                description: None,
                status: Some(TaskStatus::InProgress),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .map_err(internal_error)?;

        let dir_names = if repos.len() > 1 {
            let inputs: Vec<(Uuid, PathBuf, String)> = repos
                .iter()
                .map(|r| (r.id, r.path.clone(), r.name.clone()))
                .collect();
            Some(services::services::workspace_bundle::disambiguate_member_dir_names(&inputs))
        } else {
            None
        };
        let primary_repo = &repos[0];
        let primary_dir_name = dir_names
            .as_ref()
            .and_then(|map| map.get(&primary_repo.id))
            .cloned()
            .unwrap_or_else(|| primary_repo.name.clone());
        let agent_working_dir = Some(match primary_repo.default_working_dir.as_deref() {
            Some(subdir) if !subdir.trim().is_empty() => PathBuf::from(&primary_dir_name)
                .join(subdir)
                .to_string_lossy()
                .into_owned(),
            _ => primary_dir_name,
        });

        let workspace_id = Uuid::new_v4();
        let mut workspace = Workspace::create(
            &self.pool,
            &CreateWorkspace {
                project_id: args.project_id,
                parent_workspace_id: None,
                branch: branch.to_owned(),
                container_ref: None,
                use_worktree: true,
                agent_working_dir,
            },
            workspace_id,
            owner_task.id,
        )
        .await
        .map_err(internal_error)?;

        let _ = Workspace::update(
            &self.pool,
            workspace.id,
            None,
            None,
            Some(display_title.as_str()),
        )
        .await;

        let base_override = args
            .base_ref
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let members: Vec<CreateWorkspaceRepoMember> = repos
            .iter()
            .enumerate()
            .map(|(idx, repo)| {
                let target_branch = base_override
                    .map(str::to_owned)
                    .or_else(|| {
                        repo.default_target_branch
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "main".to_owned());
                CreateWorkspaceRepoMember {
                    repo_id: repo.id,
                    target_branch,
                    member_dir_name: dir_names
                        .as_ref()
                        .and_then(|map| map.get(&repo.id))
                        .cloned(),
                    source_project_id: Some(args.project_id),
                    is_primary: idx == 0,
                }
            })
            .collect();
        WorkspaceRepo::create_many_members(&self.pool, workspace.id, &members)
            .await
            .map_err(internal_error)?;

        let container_ref = self
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await
            .map_err(internal_error)?;
        workspace.container_ref = Some(container_ref);
        workspace.name = Some(display_title);

        serialize(workspace)
    }

    /// `terminal_list`: Lists both interactive PTY sessions and live read-only Agent terminals,
    /// optionally filtered to a single workspace directory.
    pub(crate) async fn terminal_list(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: TerminalListArgs = parse(args).unwrap_or_default();
        let workspace_filter = match args
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw_ws) => {
                let ws_id = Uuid::parse_str(raw_ws).map_err(|_| {
                    ApplicationError::bad_request(format!("invalid workspaceId `{raw_ws}`"))
                })?;
                let ws = self.require_workspace(ws_id).await?;
                ws.container_ref
                    .as_deref()
                    .map(normalize_path_for_match)
                    .filter(|s| !s.is_empty())
            }
            None => None,
        };

        let matches_filter = |cwd: Option<&Path>| -> bool {
            let Some(ref root) = workspace_filter else {
                return true;
            };
            let Some(cwd_path) = cwd else {
                return false;
            };
            let norm = normalize_path_for_match(&cwd_path.to_string_lossy());
            !norm.is_empty() && (norm == *root || norm.starts_with(&format!("{root}/")))
        };

        let mut terminals: Vec<Value> = Vec::new();
        for pty in self.deployment.pty().list_sessions() {
            if !matches_filter(Some(&pty.working_dir)) {
                continue;
            }
            terminals.push(json!({
                "terminalId": pty.session_id.to_string(),
                "kind": "pty",
                "interactive": true,
                "running": pty.running,
                "cwd": pty.working_dir.to_string_lossy().into_owned(),
            }));
        }
        for item in agent_terminal_registry().list_live().await {
            if !matches_filter(item.cwd.as_deref()) {
                continue;
            }
            terminals.push(json!({
                "terminalId": item.terminal_id.to_string(),
                "kind": "agent",
                "interactive": false,
                "running": true,
                "agentSessionId": item.agent_session_id.to_string(),
                "command": item.command,
                "args": item.args,
                "cwd": item.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
            }));
        }

        Ok(json!({
            "count": terminals.len(),
            "terminals": terminals,
        }))
    }

    async fn resolve_intent_project_id(
        &self,
        explicit_project_id: Option<&str>,
        workspace_id: Option<&str>,
    ) -> Option<String> {
        if let Some(project_id) = explicit_project_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(project_id.to_owned());
        }
        let ws_uuid = workspace_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .and_then(|value| Uuid::parse_str(value).ok())?;
        Workspace::find_by_id(&self.pool, ws_uuid)
            .await
            .ok()
            .flatten()
            .map(|workspace| workspace.project_id.to_string())
    }

    /// `ui.open_file`: Broadcasts a Workbench UI intent event to open a file tab.
    pub(crate) async fn ui_open_file(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: UiOpenFileArgs = parse(args)?;
        let path = args.path.trim().to_owned();
        if path.is_empty() {
            return Err(ApplicationError::bad_request(
                "ui.open_file requires a non-empty `path`",
            ));
        }
        let workspace_id = args
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let project_id = self
            .resolve_intent_project_id(args.project_id.as_deref(), workspace_id.as_deref())
            .await;
        let focus = args.focus.unwrap_or(false);

        let intent = json!({
            "kind": "open_file",
            "path": path,
            "line": args.line,
            "column": args.column,
            "workspaceId": workspace_id,
            "projectId": project_id,
            "focus": focus,
        });
        self.events.emit(WORKBENCH_UI_INTENT_EVENT, intent);

        Ok(json!({
            "opened": true,
            "path": path,
            "line": args.line,
            "column": args.column,
            "workspaceId": workspace_id,
            "projectId": project_id,
            "focus": focus,
        }))
    }

    /// `ui.open_diff`: Broadcasts a Workbench UI intent event to open a file diff tab.
    pub(crate) async fn ui_open_diff(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: UiOpenDiffArgs = parse(args)?;
        let path = args.path.trim().to_owned();
        if path.is_empty() {
            return Err(ApplicationError::bad_request(
                "ui.open_diff requires a non-empty `path`",
            ));
        }
        let staged = args.staged.unwrap_or(false);
        let workspace_id = args
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let project_id = self
            .resolve_intent_project_id(args.project_id.as_deref(), workspace_id.as_deref())
            .await;
        let focus = args.focus.unwrap_or(false);

        let intent = json!({
            "kind": "open_diff",
            "path": path,
            "staged": staged,
            "workspaceId": workspace_id,
            "projectId": project_id,
            "focus": focus,
        });
        self.events.emit(WORKBENCH_UI_INTENT_EVENT, intent);

        Ok(json!({
            "opened": true,
            "path": path,
            "staged": staged,
            "workspaceId": workspace_id,
            "projectId": project_id,
            "focus": focus,
        }))
    }

    /// `ui.open_changed_files`: Resolves changed files in the target (or active) workspace
    /// via git status and broadcasts a Workbench UI intent event.
    pub(crate) async fn ui_open_changed_files(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: UiOpenChangedFilesArgs = parse(args).unwrap_or_default();
        let mode = args
            .mode
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "diff".to_owned());
        if !matches!(mode.as_str(), "edit" | "diff" | "both") {
            return Err(ApplicationError::bad_request(format!(
                "ui.open_changed_files `mode` must be \"edit\", \"diff\", or \"both\", got {mode:?}"
            )));
        }
        let focus = args.focus.unwrap_or(false);

        let resolved_ws_id = match args
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(raw_id) => Some(Uuid::parse_str(raw_id).map_err(|_| {
                ApplicationError::bad_request(format!("invalid workspaceId `{raw_id}`"))
            })?),
            None => Workspace::fetch_all(&self.pool, None)
                .await
                .unwrap_or_default()
                .into_iter()
                .find(|ws| !ws.archived)
                .map(|ws| ws.id),
        };

        let files = if let Some(ws_id) = resolved_ws_id {
            let worktree_root = self
                .resolve_changed_files_root(ws_id)
                .await
                .unwrap_or(None);
            if let Some(root) = worktree_root {
                tokio::task::spawn_blocking(move || collect_changed_file_paths(&root))
                    .await
                    .map_err(internal_error)?
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        let workspace_id_str = resolved_ws_id.map(|id| id.to_string());
        let project_id = self
            .resolve_intent_project_id(args.project_id.as_deref(), workspace_id_str.as_deref())
            .await;
        let intent = json!({
            "kind": "open_changed_files",
            "mode": mode,
            "files": files,
            "workspaceId": workspace_id_str,
            "projectId": project_id,
            "focus": focus,
        });
        self.events.emit(WORKBENCH_UI_INTENT_EVENT, intent);

        Ok(json!({
            "opened": true,
            "mode": mode,
            "files": files,
            "workspaceId": workspace_id_str,
            "projectId": project_id,
            "focus": focus,
        }))
    }

    async fn resolve_changed_files_root(
        &self,
        workspace_id: Uuid,
    ) -> Result<Option<PathBuf>, ApplicationError> {
        if let Ok(path) = self.primary_worktree(workspace_id, None).await {
            return Ok(Some(path));
        }
        let ws = Workspace::find_by_id(&self.pool, workspace_id)
            .await
            .map_err(internal_error)?;
        Ok(ws
            .and_then(|w| w.container_ref)
            .map(PathBuf::from)
            .filter(|p| p.exists()))
    }

    /// `terminal_send`: Sends literal text and/or Enter (`\r`) or Ctrl+C (`\x03`) to a managed PTY.
    pub(crate) async fn terminal_send(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: TerminalSendArgs = parse(args)?;
        let session_id = parse_terminal_uuid(&args.terminal_id)?;
        let enter = args.enter.unwrap_or(false);
        let interrupt = args.interrupt.unwrap_or(false);

        if agent_terminal_registry()
            .exists(AgentTerminalId(session_id))
            .await
        {
            return Err(ApplicationError::bad_request(
                "Agent terminal is read-only and does not accept interactive input",
            ));
        }

        if !self.deployment.pty().session_exists(&session_id) {
            return Err(ApplicationError::not_found(format!(
                "terminal `{session_id}` not found or already closed"
            )));
        }

        let bytes = build_terminal_send_bytes(args.text.as_deref(), enter, interrupt)?;

        self.deployment
            .pty()
            .write(session_id, &bytes)
            .await
            .map_err(|err| match err {
                PtyError::SessionNotFound(_) | PtyError::SessionClosed => {
                    ApplicationError::not_found(err.to_string())
                }
                other => internal_error(other),
            })?;

        Ok(json!({
            "terminalId": session_id.to_string(),
            "sentBytes": bytes.len(),
            "enter": enter,
            "interrupt": interrupt,
        }))
    }

    /// `terminal_wait`: Polls a terminal until it exits, goes idle, or matches a regex pattern.
    /// Redacts returned output excerpts with `SecretScanner`.
    pub(crate) async fn terminal_wait(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: TerminalWaitArgs = parse(args)?;
        let session_id = parse_terminal_uuid(&args.terminal_id)?;
        let wait_for = args.wait_for.trim().to_ascii_lowercase();
        if !matches!(wait_for.as_str(), "exit" | "idle" | "pattern") {
            return Err(ApplicationError::bad_request(format!(
                "terminal_wait `waitFor` must be \"exit\", \"idle\", or \"pattern\", got {wait_for:?}"
            )));
        }

        let compiled_regex = if wait_for == "pattern" {
            let raw_pattern = args
                .pattern
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ApplicationError::bad_request(
                        "terminal_wait with waitFor=\"pattern\" requires a non-empty `pattern`",
                    )
                })?;
            Some(regex::Regex::new(raw_pattern).map_err(|err| {
                ApplicationError::bad_request(format!("invalid regex pattern `{raw_pattern}`: {err}"))
            })?)
        } else {
            None
        };

        let timeout_secs = args.timeout_secs.unwrap_or(60).clamp(1, 300);
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);

        let initial = self.read_terminal_snapshot(session_id).await;
        let mut last_seq = initial.seq;
        let mut last_len = initial.data.len();
        let mut last_change_at = Instant::now();

        loop {
            let snapshot = self.read_terminal_snapshot(session_id).await;
            let decoded = decode_snapshot_text(&snapshot);
            let now = Instant::now();

            if snapshot.seq != last_seq || snapshot.data.len() != last_len {
                last_seq = snapshot.seq;
                last_len = snapshot.data.len();
                last_change_at = now;
            }

            match wait_for.as_str() {
                "exit" => {
                    if !snapshot.alive {
                        return Ok(format_terminal_wait_response(
                            session_id,
                            &wait_for,
                            true,
                            false,
                            snapshot.alive,
                            snapshot.seq,
                            None,
                            &decoded,
                        ));
                    }
                }
                "idle" => {
                    if !snapshot.alive || now.duration_since(last_change_at) >= TERMINAL_IDLE_WINDOW
                    {
                        return Ok(format_terminal_wait_response(
                            session_id,
                            &wait_for,
                            true,
                            false,
                            snapshot.alive,
                            snapshot.seq,
                            None,
                            &decoded,
                        ));
                    }
                }
                "pattern" => {
                    if let Some(re) = compiled_regex.as_ref()
                        && let Some(m) = re.find(&decoded)
                    {
                        return Ok(format_terminal_wait_response(
                            session_id,
                            &wait_for,
                            true,
                            false,
                            snapshot.alive,
                            snapshot.seq,
                            Some(m.as_str()),
                            &decoded,
                        ));
                    }
                    if !snapshot.alive {
                        return Ok(format_terminal_wait_response(
                            session_id,
                            &wait_for,
                            false,
                            false,
                            false,
                            snapshot.seq,
                            None,
                            &decoded,
                        ));
                    }
                }
                _ => unreachable!(),
            }

            if now >= deadline {
                return Ok(format_terminal_wait_response(
                    session_id,
                    &wait_for,
                    false,
                    true,
                    snapshot.alive,
                    snapshot.seq,
                    None,
                    &decoded,
                ));
            }

            let remaining = deadline.saturating_duration_since(now);
            tokio::time::sleep(remaining.min(TERMINAL_POLL_INTERVAL)).await;
        }
    }

    async fn read_terminal_snapshot(&self, session_id: Uuid) -> HostTerminalSnapshot {
        if self.deployment.pty().session_exists(&session_id) {
            return self.deployment.pty().snapshot(session_id);
        }
        if let Some(snapshot) = agent_terminal_registry()
            .host_snapshot(AgentTerminalId(session_id))
            .await
        {
            return snapshot;
        }
        HostTerminalSnapshot::missing()
    }
}

fn parse_terminal_uuid(raw: &str) -> Result<Uuid, ApplicationError> {
    let trimmed = raw.trim();
    Uuid::parse_str(trimmed)
        .map_err(|_| ApplicationError::bad_request(format!("invalid terminalId `{trimmed}`")))
}

fn build_terminal_send_bytes(
    text: Option<&str>,
    enter: bool,
    interrupt: bool,
) -> Result<Vec<u8>, ApplicationError> {
    let mut bytes = Vec::new();
    if let Some(text) = text {
        bytes.extend_from_slice(text.as_bytes());
    }
    if enter {
        bytes.push(b'\r');
    }
    if interrupt {
        bytes.push(0x03);
    }
    if bytes.is_empty() {
        return Err(ApplicationError::bad_request(
            "terminal_send requires at least one of `text`, `enter: true`, or `interrupt: true`",
        ));
    }
    Ok(bytes)
}

fn decode_snapshot_text(snapshot: &HostTerminalSnapshot) -> String {
    if snapshot.data.is_empty() {
        return String::new();
    }
    match BASE64.decode(snapshot.data.as_bytes()) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => snapshot.data.clone(),
    }
}

fn redact_excerpt(text: &str) -> String {
    let tail: String = if text.chars().count() > MAX_EXCERPT_CHARS {
        let skip = text.chars().count() - MAX_EXCERPT_CHARS;
        text.chars().skip(skip).collect()
    } else {
        text.to_owned()
    };
    SecretScanner::redact_text(&tail, &[])
}

#[allow(clippy::too_many_arguments)]
fn format_terminal_wait_response(
    terminal_id: Uuid,
    wait_for: &str,
    matched: bool,
    timed_out: bool,
    alive: bool,
    seq: u64,
    matched_text: Option<&str>,
    decoded_output: &str,
) -> Value {
    let redacted_match = matched_text.map(|m| SecretScanner::redact_text(m, &[]));
    let redacted_excerpt = redact_excerpt(decoded_output);
    json!({
        "terminalId": terminal_id.to_string(),
        "waitFor": wait_for,
        "matched": matched,
        "timedOut": timed_out,
        "alive": alive,
        "seq": seq,
        "matchedText": redacted_match,
        "excerpt": redacted_excerpt,
    })
}

fn normalize_path_for_match(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let stripped = trimmed
        .strip_prefix("//?/")
        .unwrap_or(trimmed.as_str())
        .trim_end_matches('/');
    #[cfg(windows)]
    {
        stripped.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        stripped.to_owned()
    }
}

fn collect_changed_file_paths(worktree_path: &Path) -> Vec<String> {
    let Ok(status) =
        git::GitCli::new().get_worktree_status_with(worktree_path, git::UntrackedFiles::All)
    else {
        return Vec::new();
    };
    let mut paths = BTreeSet::new();
    for entry in status.entries {
        let path = String::from_utf8_lossy(&entry.path).into_owned();
        if !path.trim().is_empty() {
            paths.insert(path);
        }
    }
    paths.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_terminal_send_bytes_formats_text_enter_and_ctrl_c() {
        assert_eq!(
            build_terminal_send_bytes(Some("echo hi"), true, false).unwrap(),
            b"echo hi\r"
        );
        assert_eq!(
            build_terminal_send_bytes(None, false, true).unwrap(),
            vec![0x03]
        );
        assert_eq!(
            build_terminal_send_bytes(Some("ls"), false, false).unwrap(),
            b"ls"
        );
        assert!(build_terminal_send_bytes(None, false, false).is_err());
    }

    #[test]
    fn terminal_wait_response_redacts_secrets_in_excerpt_and_match() {
        let secret = "ghp_1234567890abcdef1234567890abcdef1234";
        let output = format!("deployed with token={secret}\nREADY\n");
        let resp = format_terminal_wait_response(
            Uuid::nil(),
            "pattern",
            true,
            false,
            true,
            7,
            Some(secret),
            &output,
        );
        assert_eq!(resp["matched"], true);
        assert_eq!(resp["timedOut"], false);
        assert!(!resp["excerpt"].as_str().unwrap().contains(secret));
        assert!(!resp["matchedText"].as_str().unwrap().contains(secret));
    }

    #[test]
    fn decode_snapshot_text_decodes_base64_payload() {
        let snap = HostTerminalSnapshot::from_bytes(b"hello terminal\n", 3);
        assert_eq!(decode_snapshot_text(&snap), "hello terminal\n");
        assert_eq!(decode_snapshot_text(&HostTerminalSnapshot::missing()), "");
    }

    #[test]
    fn collect_changed_file_paths_detects_modified_and_untracked_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let git = git::GitCli::new();
        git.git(dir.path(), ["init"]).expect("git init");
        git.git(dir.path(), ["config", "user.email", "test@example.com"])
            .expect("email");
        git.git(dir.path(), ["config", "user.name", "Test"])
            .expect("name");
        std::fs::write(dir.path().join("tracked.txt"), "v1\n").expect("write");
        git.git(dir.path(), ["add", "tracked.txt"]).expect("add");
        git.git(dir.path(), ["commit", "-m", "init"])
            .expect("commit");

        std::fs::write(dir.path().join("tracked.txt"), "v2\n").expect("modify");
        std::fs::write(dir.path().join("untracked.txt"), "new\n").expect("untracked");

        let changed = collect_changed_file_paths(dir.path());
        assert_eq!(changed, vec!["tracked.txt", "untracked.txt"]);
    }
}
