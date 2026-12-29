//! Agent-initiated workspace/worktree inspection and switching for the calling
//! conversation (`worktree_status` and `worktree_switch`).
//!
//! Unlike eager mid-turn session kills, `worktree_switch` prepares the target
//! workspace synchronously and commits the switch cleanly when the active turn
//! settles (or immediately if idle), then optionally dispatches a continuation
//! prompt in the new workspace.

use std::path::PathBuf;

use conversations::{
    ConversationServiceError, ConversationSessionService, WorkspaceLaunchStrategy,
    WorkspaceSwitchOutcome, pending_workspace_switch, prepare_project_workspace_with_options,
    resolve_workspace_display_working_dir, rollback_prepared_workspace,
};
use db::models::{
    project::Project, project_repo::ProjectRepo, session::Session, task::Task, workspace::Workspace,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{McpInvocationContext, OrchestrationError, service::OrchestrationService};

impl OrchestrationService {
    pub(super) async fn worktree_status(
        &self,
        ctx: &McpInvocationContext,
    ) -> Result<Value, OrchestrationError> {
        if ctx.caller_conversation_id.is_nil() {
            return Err(OrchestrationError::Unauthorized(
                "worktree_status requires an active Dimo conversation credential".into(),
            ));
        }

        let pool = &self.context.deployment.db().pool;
        let session = Session::find_by_id(pool, ctx.caller_conversation_id)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            .ok_or_else(|| {
                OrchestrationError::NotFound(format!(
                    "conversation {} not found",
                    ctx.caller_conversation_id
                ))
            })?;
        let current_workspace = Workspace::find_by_id(pool, session.workspace_id)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            .ok_or_else(|| {
                OrchestrationError::NotFound(format!(
                    "workspace {} not found",
                    session.workspace_id
                ))
            })?;
        let project = Project::find_by_id(pool, current_workspace.project_id)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            .ok_or_else(|| {
                OrchestrationError::NotFound(format!(
                    "project {} not found",
                    current_workspace.project_id
                ))
            })?;
        let project_repos = ProjectRepo::find_repos_for_project(pool, project.id)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
        let is_git_project = project.is_git || !project_repos.is_empty();

        let current_working_dir =
            resolve_workspace_display_working_dir(pool, &current_workspace).await;
        let project_workspaces = Workspace::fetch_by_project_id(pool, project.id)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?;

        let mut available_workspaces = Vec::new();
        for workspace in project_workspaces.into_iter().filter(|ws| !ws.archived) {
            let working_dir = resolve_workspace_display_working_dir(pool, &workspace).await;
            available_workspaces.push(json!({
                "workspace_id": workspace.id,
                "name": workspace.name,
                "use_worktree": workspace.use_worktree,
                "branch": (!workspace.branch.trim().is_empty()).then_some(workspace.branch),
                "working_dir": working_dir,
                "is_current": workspace.id == current_workspace.id,
            }));
        }

        let pending = pending_workspace_switch(ctx.caller_conversation_id).map(|switch| {
            json!({
                "from_workspace_id": switch.from_workspace_id,
                "to_workspace_id": switch.target_workspace_id,
                "branch": switch.branch,
                "use_worktree": switch.use_worktree,
                "working_dir": switch.working_dir,
                "continuation_scheduled": switch.continuation_prompt.is_some(),
            })
        });

        Ok(json!({
            "conversation_id": ctx.caller_conversation_id,
            "project_id": project.id,
            "project_name": project.name,
            "is_git_project": is_git_project,
            "current_workspace": {
                "workspace_id": current_workspace.id,
                "name": current_workspace.name,
                "use_worktree": current_workspace.use_worktree,
                "branch": (!current_workspace.branch.trim().is_empty()).then_some(current_workspace.branch),
                "working_dir": current_working_dir,
            },
            "pending_switch": pending,
            "available_workspaces": available_workspaces,
        }))
    }

    pub(super) async fn worktree_switch(
        &self,
        ctx: &McpInvocationContext,
        args: Value,
    ) -> Result<Value, OrchestrationError> {
        if ctx.caller_conversation_id.is_nil() {
            return Err(OrchestrationError::Unauthorized(
                "worktree_switch requires an active Dimo conversation credential".into(),
            ));
        }

        let service = ConversationSessionService::new(self.context.clone());
        service
            .validate_self_workspace_switch_allowed(ctx.caller_conversation_id)
            .await
            .map_err(map_conversation_switch_error)?;

        let pool = &self.context.deployment.db().pool;
        let session = Session::find_by_id(pool, ctx.caller_conversation_id)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            .ok_or_else(|| {
                OrchestrationError::NotFound(format!(
                    "conversation {} not found",
                    ctx.caller_conversation_id
                ))
            })?;
        let current_workspace = Workspace::find_by_id(pool, session.workspace_id)
            .await
            .map_err(|e| OrchestrationError::Internal(e.to_string()))?
            .ok_or_else(|| {
                OrchestrationError::NotFound(format!(
                    "workspace {} not found",
                    session.workspace_id
                ))
            })?;
        let project_id = current_workspace.project_id;

        let strategy_kind = trimmed_str(&args, "strategy").ok_or_else(|| {
            OrchestrationError::BadRequest(
                "strategy is required ('new_worktree', 'existing_worktree', or 'root')".into(),
            )
        })?;
        let continuation_prompt = trimmed_str(&args, "continuation_prompt").map(ToOwned::to_owned);

        let (target_workspace_id, created_worktree, created_task_id) = match strategy_kind {
            "root" => {
                let prepared = prepare_project_workspace_with_options(
                    &self.context,
                    project_id,
                    None,
                    WorkspaceLaunchStrategy::Root,
                    session
                        .name
                        .clone()
                        .unwrap_or_else(|| "Project root".to_string()),
                    false,
                )
                .await
                .map_err(|e| OrchestrationError::BadRequest(e.to_string()))?;
                (prepared.workspace_id, false, None)
            }
            "existing_worktree" => {
                if let Some(raw_workspace_id) = trimmed_str(&args, "workspace_id") {
                    let target_id = Uuid::parse_str(raw_workspace_id).map_err(|_| {
                        OrchestrationError::BadRequest("invalid UUID for workspace_id".into())
                    })?;
                    let target = Workspace::find_by_id(pool, target_id)
                        .await
                        .map_err(|e| OrchestrationError::Internal(e.to_string()))?
                        .ok_or_else(|| {
                            OrchestrationError::NotFound(format!("workspace {target_id} not found"))
                        })?;
                    if target.archived {
                        return Err(OrchestrationError::BadRequest(
                            "Cannot switch session to an archived workspace".into(),
                        ));
                    }
                    if target.project_id != project_id {
                        return Err(OrchestrationError::BadRequest(
                            "Target workspace does not belong to the same project".into(),
                        ));
                    }
                    (target.id, false, None)
                } else if let Some(raw_path) = trimmed_str(&args, "worktree_path") {
                    let prepared = prepare_project_workspace_with_options(
                        &self.context,
                        project_id,
                        Some(current_workspace.id),
                        WorkspaceLaunchStrategy::ExistingWorktree {
                            worktree_path: PathBuf::from(raw_path),
                        },
                        session
                            .name
                            .clone()
                            .unwrap_or_else(|| "Existing worktree".to_string()),
                        false,
                    )
                    .await
                    .map_err(|e| OrchestrationError::BadRequest(e.to_string()))?;
                    (prepared.workspace_id, false, None)
                } else {
                    return Err(OrchestrationError::BadRequest(
                        "existing_worktree requires either workspace_id or worktree_path".into(),
                    ));
                }
            }
            "new_worktree" => {
                let project_repos = ProjectRepo::find_repos_for_project(pool, project_id)
                    .await
                    .map_err(|e| OrchestrationError::Internal(e.to_string()))?;
                if project_repos.is_empty() {
                    return Err(OrchestrationError::BadRequest(
                        "Current project has no Git repository; cannot create a worktree".into(),
                    ));
                }
                let branch = trimmed_str(&args, "branch").map(ToOwned::to_owned);
                let base_ref = trimmed_str(&args, "base_ref").map(ToOwned::to_owned);
                let start_from_origin = args
                    .get("start_from_origin")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let include_uncommitted = args
                    .get("include_uncommitted")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let title = trimmed_str(&args, "title")
                    .map(ToOwned::to_owned)
                    .or_else(|| branch.clone())
                    .or_else(|| session.name.clone())
                    .unwrap_or_else(|| "Worktree".to_string());

                let prepared = prepare_project_workspace_with_options(
                    &self.context,
                    project_id,
                    Some(current_workspace.id),
                    WorkspaceLaunchStrategy::Worktree {
                        base_ref,
                        branch,
                        start_from_origin,
                    },
                    title.clone(),
                    include_uncommitted,
                )
                .await
                .map_err(|e| OrchestrationError::BadRequest(e.to_string()))?;

                let created_task_id = Workspace::find_by_id(pool, prepared.workspace_id)
                    .await
                    .ok()
                    .flatten()
                    .map(|ws| ws.task_id);
                if let Some(custom_title) = trimmed_str(&args, "title") {
                    let _ = Workspace::update(
                        pool,
                        prepared.workspace_id,
                        None,
                        None,
                        Some(custom_title),
                    )
                    .await;
                }
                (
                    prepared.workspace_id,
                    prepared.created_worktree,
                    created_task_id,
                )
            }
            other => {
                return Err(OrchestrationError::BadRequest(format!(
                    "unsupported worktree_switch strategy '{other}' (expected 'new_worktree', 'existing_worktree', or 'root')"
                )));
            }
        };

        let outcome = match service
            .schedule_or_apply_workspace_switch(
                ctx.caller_conversation_id,
                target_workspace_id,
                continuation_prompt,
            )
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                if created_worktree {
                    let _ = rollback_prepared_workspace(&self.context, target_workspace_id).await;
                    let _ = Workspace::delete(pool, target_workspace_id).await;
                    if let Some(task_id) = created_task_id {
                        let _ = Task::delete(pool, task_id).await;
                    }
                }
                return Err(map_conversation_switch_error(error));
            }
        };

        Ok(match outcome {
            WorkspaceSwitchOutcome::Unchanged {
                workspace_id,
                project_id,
                working_dir,
                branch,
                use_worktree,
            } => json!({
                "status": "unchanged",
                "conversation_id": ctx.caller_conversation_id,
                "project_id": project_id,
                "from_workspace_id": workspace_id,
                "to_workspace_id": workspace_id,
                "branch": branch,
                "use_worktree": use_worktree,
                "working_dir": working_dir,
                "created_worktree": false,
                "continuation_scheduled": false,
                "next": "This conversation is already bound to the target workspace.",
            }),
            WorkspaceSwitchOutcome::Scheduled {
                from_workspace_id,
                to_workspace_id,
                project_id,
                working_dir,
                branch,
                use_worktree,
                continuation_scheduled,
            } => {
                let next = if continuation_scheduled {
                    "The target workspace is ready. End your current turn now without making further edits in the previous directory. Dimo will switch this conversation to the new workspace and automatically run your continuation_prompt as soon as this turn finishes."
                } else {
                    "The target workspace is ready. End your current turn now without making further edits in the previous directory. Dimo will switch this conversation to the new workspace as soon as this turn finishes."
                };
                json!({
                    "status": "scheduled",
                    "conversation_id": ctx.caller_conversation_id,
                    "project_id": project_id,
                    "from_workspace_id": from_workspace_id,
                    "to_workspace_id": to_workspace_id,
                    "branch": branch,
                    "use_worktree": use_worktree,
                    "working_dir": working_dir,
                    "created_worktree": created_worktree,
                    "continuation_scheduled": continuation_scheduled,
                    "next": next,
                })
            }
            WorkspaceSwitchOutcome::Switched {
                from_workspace_id,
                to_workspace_id,
                project_id,
                working_dir,
                branch,
                use_worktree,
                continuation_scheduled,
            } => json!({
                "status": "switched",
                "conversation_id": ctx.caller_conversation_id,
                "project_id": project_id,
                "from_workspace_id": from_workspace_id,
                "to_workspace_id": to_workspace_id,
                "branch": branch,
                "use_worktree": use_worktree,
                "working_dir": working_dir,
                "created_worktree": created_worktree,
                "continuation_scheduled": continuation_scheduled,
                "next": "Conversation workspace switched immediately.",
            }),
        })
    }
}

fn trimmed_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn map_conversation_switch_error(error: ConversationServiceError) -> OrchestrationError {
    match error {
        ConversationServiceError::NotFound(msg) => OrchestrationError::NotFound(msg),
        ConversationServiceError::BadRequest(msg) => OrchestrationError::BadRequest(msg),
        ConversationServiceError::Conflict(msg) => OrchestrationError::Conflict(msg),
        ConversationServiceError::SessionUnavailable { message, .. } => {
            OrchestrationError::Forbidden(message)
        }
        other => OrchestrationError::Internal(other.to_string()),
    }
}
