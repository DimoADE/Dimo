use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

use agents::{
    AgentConnectionId, AgentContentBlock, AgentId, AgentPermissionId, AgentPermissionResponse,
    AgentPromptId, AgentSessionControlsSnapshot, AgentSessionId, AgentTerminalId,
    CancelAgentPromptInput, ConnectAgentInput, EnsureAgentSessionInput,
    RespondAgentPermissionInput, ResumeAgentSessionInput, SendAgentPromptInput,
    terminal::agent_terminal_registry,
};
use application::ApplicationError;
use db::models::{
    agent_management::SessionDefaultRecord,
    session::{CreateSession, SessionStatus},
};
use deployment::Deployment;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{AgentIdArgs, parse_payload, parse_uuid};
use crate::domains::{
    ServerApplicationDomains, conversation_error, internal_error, parse, serialize,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentConnectArgs {
    agent_id: AgentId,
    workspace_id: String,
    working_dir: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentNewSessionArgs {
    connection_id: String,
    acp_session_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentPrepareSessionArgs {
    agent_id: AgentId,
    workspace_id: String,
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentSendPromptArgs {
    connection_id: String,
    session_id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentCancelPromptArgs {
    connection_id: String,
    session_id: String,
    prompt_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentRespondPermissionArgs {
    connection_id: String,
    permission_id: String,
    response: AgentPermissionResponse,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentConnectionArgs {
    connection_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentSessionArgs {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentResumeSessionArgs {
    agent_id: AgentId,
    workspace_id: String,
    session_id: String,
    external_session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentPreparedModeArgs {
    session_id: String,
    mode_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentPreparedConfigArgs {
    session_id: String,
    key: String,
    value: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentListSessionsArgs {
    agent_id: AgentId,
    workspace_id: String,
    cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentDeleteRemoteSessionArgs {
    agent_id: AgentId,
    workspace_id: String,
    acp_session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentResetCheckpointArgs {
    session_id: String,
    ordinal: i64,
    perform_git_reset: Option<bool>,
    force_when_dirty: Option<bool>,
    #[serde(default)]
    repo_ids: Option<Vec<Uuid>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionDefaultsArgs {
    agent_id: AgentId,
    defaults: Option<HashMap<String, Value>>,
    #[serde(default, alias = "provider_instance_id")]
    provider_instance_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AgentSessionDefaultsView {
    pub(super) values: BTreeMap<String, Value>,
    pub(super) stale_ids: Vec<String>,
}

fn parse_connection_id(value: &str) -> Result<AgentConnectionId, ApplicationError> {
    parse_uuid("connection_id", value).map(AgentConnectionId)
}

fn parse_session_id(value: &str) -> Result<AgentSessionId, ApplicationError> {
    parse_uuid("session_id", value).map(AgentSessionId)
}

fn parse_prompt_id(value: &str) -> Result<AgentPromptId, ApplicationError> {
    parse_uuid("prompt_id", value).map(AgentPromptId)
}

fn parse_permission_id(value: &str) -> Result<AgentPermissionId, ApplicationError> {
    parse_uuid("permission_id", value).map(AgentPermissionId)
}

fn text_blocks(text: String) -> Vec<AgentContentBlock> {
    vec![AgentContentBlock::Text { text }]
}

impl ServerApplicationDomains {
    pub(super) async fn agent_connect(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: AgentConnectArgs = parse(args)?;
        let workspace_id = parse_uuid("workspace_id", &args.workspace_id)?;
        let workspace = self.require_workspace(workspace_id).await?;
        let _ = self
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await
            .map_err(internal_error)?;
        let working_dir = PathBuf::from(&args.working_dir);
        let additional_directories = self
            .workspace_additional_directories(&workspace, &working_dir, None)
            .await?;
        let store = self.surface_host_store();
        let launch = self
            .conversations
            .host
            .launch_settings(store.pool(), &args.agent_id)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(
            self.conversations
                .agent_runtime
                .connect(ConnectAgentInput {
                    agent_id: args.agent_id,
                    launch_lock: launch.launch_lock,
                    workspace_id,
                    working_dir,
                    additional_directories,
                    auto_approve_mode: launch.auto_approve_mode,
                    env: launch.env,
                })
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn agent_prepare_session(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentPrepareSessionArgs = parse(args)?;
        let workspace_id = parse_uuid("workspace_id", &args.workspace_id)?;
        let session_id = parse_session_id(&args.session_id)?;
        let workspace = self.require_workspace(workspace_id).await?;
        let working_dir = self.workspace_working_dir(&workspace).await?;
        let additional_directories = self
            .workspace_additional_directories(&workspace, &working_dir, Some(session_id.0))
            .await?;
        let store = self.surface_host_store();
        let launch = self
            .conversations
            .host
            .launch_settings(store.pool(), &args.agent_id)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        let saved_defaults = store
            .list_session_defaults(&args.agent_id)
            .await
            .unwrap_or_default();
        let mut mode = None;
        let mut config = Vec::new();
        for record in saved_defaults {
            let Ok(parsed) = serde_json::from_str::<Value>(&record.value_json) else {
                continue;
            };
            if record.option_id == "mode" {
                if let Some(m) = parsed.as_str().map(str::trim).filter(|m| !m.is_empty()) {
                    mode = Some(m.to_string());
                }
            } else {
                let val = parsed
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| parsed.to_string());
                if !val.trim().is_empty() {
                    config.push(agents::AgentSessionConfigOverride {
                        key: record.option_id,
                        value: val,
                    });
                }
            }
        }
        serialize(
            self.conversations
                .agent_runtime
                .prepare_session(EnsureAgentSessionInput {
                    agent_id: args.agent_id,
                    launch_lock: launch.launch_lock,
                    workspace_id,
                    working_dir,
                    additional_directories,
                    session_id,
                    acp_session_id: format!("pending-{session_id}"),
                    auto_approve_mode: launch.auto_approve_mode,
                    env: launch.env,
                    preferences: agents::SessionControlPreferences {
                        mode,
                        config,
                        wants_prompt_suggestions: true,
                    },
                })
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn agent_new_session(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: AgentNewSessionArgs = parse(args)?;
        let connection_id = parse_connection_id(&args.connection_id)?;
        let acp_session_id = args
            .acp_session_id
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        serialize(
            self.conversations
                .agent_runtime
                .new_session(connection_id, acp_session_id)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn agent_resume_session(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentResumeSessionArgs = parse(args)?;
        let workspace_id = parse_uuid("workspace_id", &args.workspace_id)?;
        let session_id = parse_session_id(&args.session_id)?;
        let workspace = self.require_workspace(workspace_id).await?;
        let working_dir = self.workspace_working_dir(&workspace).await?;
        let additional_directories = self
            .workspace_additional_directories(&workspace, &working_dir, Some(session_id.0))
            .await?;
        let store = self.surface_host_store();
        let launch = self
            .conversations
            .host
            .launch_settings(store.pool(), &args.agent_id)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(
            self.conversations
                .agent_runtime
                .resume_session(ResumeAgentSessionInput {
                    agent_id: args.agent_id,
                    launch_lock: launch.launch_lock,
                    workspace_id,
                    working_dir,
                    additional_directories,
                    session_id,
                    external_session_id: args.external_session_id,
                    auto_approve_mode: launch.auto_approve_mode,
                    env: launch.env,
                    preferences: agents::SessionControlPreferences {
                        wants_prompt_suggestions: true,
                        ..Default::default()
                    },
                })
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn agent_send_prompt(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: AgentSendPromptArgs = parse(args)?;
        serialize(
            self.conversations
                .agent_runtime
                .send_prompt(SendAgentPromptInput {
                    connection_id: parse_connection_id(&args.connection_id)?,
                    session_id: parse_session_id(&args.session_id)?,
                    blocks: text_blocks(args.text),
                    mode_override: None,
                    config_overrides: Vec::new(),
                })
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn agent_cancel_prompt(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: AgentCancelPromptArgs = parse(args)?;
        self.conversations
            .agent_runtime
            .cancel_prompt(CancelAgentPromptInput {
                connection_id: parse_connection_id(&args.connection_id)?,
                session_id: parse_session_id(&args.session_id)?,
                prompt_id: parse_prompt_id(&args.prompt_id)?,
            })
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        Ok(Value::Null)
    }

    pub(super) async fn agent_disconnect(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: AgentConnectionArgs = parse(args)?;
        self.conversations
            .agent_runtime
            .disconnect(parse_connection_id(&args.connection_id)?)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        Ok(Value::Null)
    }

    pub(super) async fn agent_respond_permission(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentRespondPermissionArgs = parse(args)?;
        let connection_id = parse_connection_id(&args.connection_id)?;
        let permission_id = parse_permission_id(&args.permission_id)?;
        let persist_for_agent = args.response.should_persist_agent_auto_approve()
            && self
                .conversations
                .agent_runtime
                .permission_allows_auto_approve_persistence(connection_id, permission_id)
                .await;
        let agent_id = if persist_for_agent {
            self.conversations
                .agent_runtime
                .connection_agent_id(connection_id)
                .await
        } else {
            None
        };
        self.conversations
            .agent_runtime
            .respond_permission(RespondAgentPermissionInput {
                connection_id,
                permission_id,
                response: args.response,
            })
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        if let Some(agent_id) = agent_id {
            self.conversations
                .persist_and_apply_agent_auto_approve_mode(
                    &agent_id,
                    agents::AgentAutoApproveMode::AllowAlways,
                )
                .await
                .map_err(|error| ApplicationError::internal(error.to_string()))?;
        }
        Ok(Value::Null)
    }

    pub(super) async fn agent_connection_snapshot(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentConnectionArgs = parse(args)?;
        let connection_id = parse_connection_id(&args.connection_id)?;
        let snapshot = self
            .conversations
            .agent_runtime
            .snapshot()
            .await
            .connections
            .into_iter()
            .find(|connection| connection.id == connection_id)
            .ok_or_else(|| ApplicationError::not_found("connection not found"))?;
        serialize(snapshot)
    }

    pub(super) async fn agent_load_session(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: AgentSessionArgs = parse(args)?;
        let session_id = parse_session_id(&args.session_id)?;
        let snapshot = self
            .conversations
            .agent_runtime
            .snapshot()
            .await
            .sessions
            .into_iter()
            .find(|session| session.id == session_id)
            .ok_or_else(|| ApplicationError::not_found("agent session not found"))?;
        serialize(snapshot)
    }

    pub(super) async fn agent_list_session_commands(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentSessionArgs = parse(args)?;
        let session_id = parse_session_id(&args.session_id)?;
        let snapshot = self.conversations.agent_runtime.snapshot().await;
        let commands = snapshot
            .events
            .iter()
            .rev()
            .find_map(|envelope| {
                if envelope.session_id != Some(session_id) {
                    return None;
                }
                match &envelope.event {
                    agents::AgentEvent::AvailableCommands { commands } => Some(commands.clone()),
                    _ => None,
                }
            })
            .unwrap_or_default();
        serialize(commands)
    }

    pub(super) async fn agent_discard_prepared_session(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentSessionArgs = parse(args)?;
        self.conversations
            .agent_runtime
            .discard_prepared_session(parse_session_id(&args.session_id)?)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        Ok(Value::Null)
    }

    pub(super) async fn agent_set_prepared_session_mode(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentPreparedModeArgs = parse(args)?;
        serialize(
            self.conversations
                .agent_runtime
                .set_session_mode(parse_session_id(&args.session_id)?, args.mode_id)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn agent_set_prepared_session_config(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentPreparedConfigArgs = parse(args)?;
        serialize(
            self.conversations
                .agent_runtime
                .set_session_config_option(
                    parse_session_id(&args.session_id)?,
                    args.key,
                    args.value,
                )
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    async fn connect_for_workspace(
        &self,
        agent_id: &AgentId,
        workspace_id: &str,
    ) -> Result<(AgentConnectionId, PathBuf), ApplicationError> {
        let workspace_id = parse_uuid("workspace_id", workspace_id)?;
        let workspace = self.require_workspace(workspace_id).await?;
        let working_dir = self.workspace_working_dir(&workspace).await?;
        let additional_directories = self
            .workspace_additional_directories(&workspace, &working_dir, None)
            .await?;
        let store = self.surface_host_store();
        let launch = self
            .conversations
            .host
            .launch_settings(store.pool(), agent_id)
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        let connection = self
            .conversations
            .agent_runtime
            .connect(ConnectAgentInput {
                agent_id: agent_id.clone(),
                launch_lock: launch.launch_lock,
                workspace_id,
                working_dir: working_dir.clone(),
                additional_directories,
                auto_approve_mode: launch.auto_approve_mode,
                env: launch.env,
            })
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        Ok((connection.id, working_dir))
    }

    pub(super) async fn agent_list_remote_sessions(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentListSessionsArgs = parse(args)?;
        let (connection_id, cwd) = self
            .connect_for_workspace(&args.agent_id, &args.workspace_id)
            .await?;
        let result = self
            .conversations
            .agent_runtime
            .list_agent_sessions(connection_id, Some(cwd), args.cursor)
            .await;
        let cleanup = self
            .conversations
            .agent_runtime
            .discard_connection(connection_id)
            .await;
        match (result, cleanup) {
            (Ok(page), Ok(())) => serialize(page),
            (Err(error), _) | (_, Err(error)) => {
                Err(ApplicationError::bad_request(error.to_string()))
            }
        }
    }

    pub(super) async fn agent_delete_remote_session(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentDeleteRemoteSessionArgs = parse(args)?;
        let (connection_id, _cwd) = self
            .connect_for_workspace(&args.agent_id, &args.workspace_id)
            .await?;
        let result = self
            .conversations
            .agent_runtime
            .delete_agent_session(connection_id, args.acp_session_id)
            .await;
        let cleanup = self
            .conversations
            .agent_runtime
            .discard_connection(connection_id)
            .await;
        result
            .and(cleanup)
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        Ok(Value::Null)
    }

    pub(super) async fn agent_import_remote_session(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ImportArgs {
            agent_id: AgentId,
            workspace_id: String,
            acp_session_id: String,
            title: Option<String>,
        }
        let args: ImportArgs = parse(args)?;
        let workspace_id = parse_uuid("workspace_id", &args.workspace_id)?;
        let workspace = self.require_workspace(workspace_id).await?;
        let store = self.surface_host_store();
        if let Some(existing) = store
            .find_conversation_by_external_id(&args.acp_session_id, &args.agent_id)
            .await
            .map_err(internal_error)?
        {
            return serialize(self.require_session(existing.id).await?);
        }
        let session = store
            .create_session(
                &CreateSession {
                    executor: Some(args.agent_id.to_string()),
                    agent_id: Some(args.agent_id.clone()),
                    provider_instance_id: None,
                    task_id: Some(workspace.task_id),
                    name: args.title,
                    initial_prompt: None,
                    status: Some(SessionStatus::Todo),
                },
                Uuid::new_v4(),
                workspace_id,
            )
            .await
            .map_err(internal_error)?;
        store
            .update_session_agent_metadata(
                session.id,
                Some(&args.acp_session_id),
                Some(&args.agent_id),
            )
            .await
            .map_err(internal_error)?;
        serialize(self.require_session(session.id).await?)
    }

    pub(super) async fn agent_reset_to_checkpoint(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentResetCheckpointArgs = parse(args)?;
        let session_id = parse_uuid("session_id", &args.session_id)?;
        self.deployment
            .container()
            .reset_agent_session_to_checkpoint(
                session_id,
                args.ordinal,
                args.perform_git_reset.unwrap_or(true),
                args.force_when_dirty.unwrap_or(false),
                args.repo_ids.as_deref(),
            )
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn agent_terminal_snapshot(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct TerminalArgs {
            #[serde(alias = "terminal_id")]
            terminal_id: String,
        }
        let args: TerminalArgs = parse(args)?;
        let terminal_id = parse_uuid("terminal_id", &args.terminal_id).map(AgentTerminalId)?;
        let snapshot = agent_terminal_registry()
            .snapshot_output(terminal_id)
            .await
            .ok_or_else(|| ApplicationError::not_found("terminal not found"))?;
        serialize(snapshot)
    }

    pub(super) async fn agent_session_defaults(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentIdArgs = parse(args)?;
        let rows = self
            .surface_host_store()
            .list_session_defaults(&args.agent_id)
            .await
            .map_err(internal_error)?;
        let mut requested = BTreeMap::new();
        let mut stale_ids = Vec::new();
        for row in rows {
            match serde_json::from_str(&row.value_json) {
                Ok(value) => {
                    requested.insert(row.option_id, value);
                }
                Err(_) => stale_ids.push(row.option_id),
            }
        }
        let catalog = self
            .agent_capability_catalog(json!({
                "agentId": args.agent_id,
                "providerInstanceId": args.provider_instance_id,
            }))
            .await?;
        let options = serde_json::from_value::<AgentSessionControlsSnapshot>(catalog)
            .ok()
            .map(|snapshot| snapshot.config_options);
        let validation = agents::resolve_session_defaults(requested, stale_ids, options.as_deref());
        serialize(AgentSessionDefaultsView {
            values: validation.valid,
            stale_ids: validation.stale_ids,
        })
    }

    pub(super) async fn agent_set_session_defaults(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: SessionDefaultsArgs = parse_payload(args)?;
        let store = self.surface_host_store();
        let requested = args
            .defaults
            .unwrap_or_default()
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let valid = if requested.is_empty() {
            BTreeMap::new()
        } else {
            let instant = conversations::resolve_instant_capability_catalog_for_provider_instance(
                store.pool(),
                &args.agent_id,
                args.provider_instance_id.as_deref(),
            )
            .await
            .map_err(conversation_error)?;
            let snapshot = match instant.snapshot {
                Some(snapshot) => snapshot,
                None => {
                    conversations::load_capability_catalog_for_session_defaults_for_provider_instance(
                        store.pool(),
                        &self.conversations.agent_runtime,
                        &args.agent_id,
                        args.provider_instance_id.as_deref(),
                    )
                    .await
                    .map_err(conversation_error)?
                }
            };
            let validation = agents::validate_session_defaults(requested, &snapshot.config_options);
            if !validation.stale_ids.is_empty() {
                return Err(ApplicationError::conflict(format!(
                    "Agent session defaults are no longer advertised: {}",
                    validation.stale_ids.join(", ")
                )));
            }
            validation.valid
        };
        let updated_at = chrono::Utc::now().to_rfc3339();
        let defaults = valid
            .into_iter()
            .map(|(option_id, value)| {
                Ok(SessionDefaultRecord {
                    option_id,
                    value_json: serde_json::to_string(&value)
                        .map_err(|error| ApplicationError::internal(error.to_string()))?,
                    updated_at: updated_at.clone(),
                })
            })
            .collect::<Result<Vec<_>, ApplicationError>>()?;
        store
            .replace_session_defaults(&args.agent_id, &defaults)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    async fn workspace_additional_directories(
        &self,
        workspace: &db::models::workspace::Workspace,
        working_dir: &Path,
        session_id: Option<Uuid>,
    ) -> Result<Vec<PathBuf>, ApplicationError> {
        let container = self
            .deployment
            .container()
            .ensure_container_exists(workspace)
            .await
            .map_err(internal_error)?;
        let members = self
            .surface_host_store()
            .find_repos_with_target_branch_for_workspace(workspace.id)
            .await
            .map_err(internal_error)?;
        let working_dir_str = working_dir.to_string_lossy();
        if let Some(conversation_id) = session_id {
            let (sandbox_roots, _) = self
                .conversations
                .resolve_session_linked_directories_for_members(
                    Some(workspace),
                    Some(&container),
                    &members,
                    &working_dir_str,
                    conversation_id,
                )
                .await;
            Ok(sandbox_roots)
        } else {
            Ok(self
                .conversations
                .host
                .resolve_additional_directories_for_members(
                    workspace,
                    &container,
                    &members,
                    &working_dir_str,
                ))
        }
    }

    async fn workspace_working_dir(
        &self,
        workspace: &db::models::workspace::Workspace,
    ) -> Result<PathBuf, ApplicationError> {
        let container = self
            .deployment
            .container()
            .ensure_container_exists(workspace)
            .await
            .map_err(internal_error)?;
        let members = self
            .surface_host_store()
            .find_repos_with_target_branch_for_workspace(workspace.id)
            .await
            .map_err(internal_error)?;
        let resolved = conversations::resolve_absolute_workspace_agent_working_dir_for_members(
            workspace, &container, &members,
        );
        if resolved.trim().is_empty() {
            Ok(PathBuf::from(&container))
        } else {
            Ok(PathBuf::from(resolved))
        }
    }
}
