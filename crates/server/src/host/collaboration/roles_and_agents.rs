use agents::AgentId;
use conversations::collaboration::{self, SaveRole, SaveTeam};
use plugins::CollaborationHostError;
use serde_json::{Value, json};

use super::{
    HostCollaborationHost, SESSION_PANEL_ID,
    helpers::{host_error, optional_text, required_text, required_uuid, text},
};

impl HostCollaborationHost {
    pub(super) async fn list_roles(&self) -> Result<Value, CollaborationHostError> {
        let roles = collaboration::list_roles(self.store.pool())
            .await
            .map_err(host_error)?;
        Ok(json!({ "roles": roles }))
    }

    pub(super) async fn save_role(
        &self,
        id: Option<String>,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let saved = SaveRole {
            id: None,
            name: text(input, &["name"]),
            team_id: optional_text(input, &["teamId", "team_id"]),
            summary: text(input, &["summary"]),
            persona_prompt: text(input, &["personaPrompt", "persona_prompt"]),
            agent_id: text(input, &["agentId", "agent_id"]),
            mode_id: optional_text(input, &["modeId", "mode_id"]),
            config_values: input
                .get("configValues")
                .or_else(|| input.get("config_values"))
                .cloned()
                .unwrap_or_else(|| json!({})),
        };
        let role = match id {
            Some(id) => collaboration::update_role(self.store.pool(), &id, saved).await,
            None => collaboration::create_role(self.store.pool(), saved).await,
        }
        .map_err(host_error)?;
        serde_json::to_value(role).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn delete_role(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let id = required_text(input, &["roleId", "role_id", "id"])?;
        collaboration::delete_role(self.store.pool(), &id)
            .await
            .map_err(host_error)?;
        Ok(json!({ "deleted": true }))
    }

    pub(super) async fn list_teams(&self) -> Result<Value, CollaborationHostError> {
        let teams = collaboration::list_teams(self.store.pool())
            .await
            .map_err(host_error)?;
        Ok(json!({ "teams": teams }))
    }

    pub(super) async fn save_team(
        &self,
        id: Option<String>,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let saved = SaveTeam {
            id: None,
            name: text(input, &["name"]),
            summary: optional_text(input, &["summary"]),
        };
        let team = match id {
            Some(id) => collaboration::update_team(self.store.pool(), &id, saved).await,
            None => collaboration::create_team(self.store.pool(), saved).await,
        }
        .map_err(host_error)?;
        serde_json::to_value(team).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn delete_team(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let id = required_text(input, &["teamId", "team_id", "id"])?;
        collaboration::delete_team(self.store.pool(), &id)
            .await
            .map_err(host_error)?;
        Ok(json!({ "deleted": true }))
    }

    pub(super) async fn list_conversations(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let workspace_id = required_uuid(input, &["workspaceId", "workspace_id"])?;
        let conversations =
            collaboration::list_workspace_conversations(self.store.pool(), workspace_id)
                .await
                .map_err(host_error)?;
        Ok(json!({ "conversations": conversations }))
    }

    pub(super) async fn focus_conversation(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let conversation_id = required_uuid(input, &["conversationId", "conversation_id"])?;
        let located = self
            .store
            .locate_conversation(conversation_id)
            .await
            .map_err(|error| {
                CollaborationHostError::new("conversation_control_failed", error.to_string())
            })?;
        let Some(located) = located else {
            return Err(CollaborationHostError::new(
                "not_found",
                "conversation was not found",
            ));
        };
        let Some(window_label) = optional_text(input, &["windowLabel", "window_label"]) else {
            return Err(CollaborationHostError::new(
                "conversation_control_failed",
                "window_label is required",
            ));
        };
        self.events.emit(
            "workspace-focus-conversation",
            json!({
                "project_id": located.project_id,
                "workspace_id": located.workspace_id,
                "conversation_id": conversation_id,
                "panel_id": SESSION_PANEL_ID,
                "window_label": window_label,
            }),
        );
        Ok(json!({ "focused": true, "panel_id": SESSION_PANEL_ID }))
    }

    /// Default agent for a member created without role or agent (compat path).
    pub(super) async fn default_member_agent(&self) -> String {
        self.store
            .first_enabled_agent_id()
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "codex".to_string())
    }

    pub(super) async fn enabled_agents(&self) -> Result<Value, CollaborationHostError> {
        let agent_ids = self.store.list_enabled_agent_ids().await.map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })?;
        let agents: Vec<Value> = agent_ids
            .into_iter()
            .map(|agent_id| json!({ "agent_id": agent_id, "name": agent_id }))
            .collect();
        Ok(json!({ "agents": agents }))
    }

    pub(super) async fn agent_controls(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let Some(runtime) = &self.runtime else {
            return Ok(json!({ "available": false }));
        };
        let raw = text(input, &["agentId", "agent_id"]);
        let Ok(agent_id) = AgentId::parse(&raw) else {
            return Ok(json!({ "available": false }));
        };
        let raw_instance_id = text(input, &["providerInstanceId", "provider_instance_id"]);
        let provider_instance_id =
            (!raw_instance_id.is_empty()).then_some(raw_instance_id.as_str());
        let pool = self.store.pool();
        let instant = match conversations::resolve_instant_capability_catalog_for_provider_instance(
            pool,
            &agent_id,
            provider_instance_id,
        )
        .await
        {
            Ok(resolved) => resolved,
            Err(_) => return Ok(json!({ "available": false })),
        };
        let snapshot = match instant.snapshot {
            Some(snapshot) => snapshot,
            None if instant.refresh_policy == agents::CatalogRefreshPolicy::BackgroundNativeProbe => {
                match conversations::load_capability_catalog_for_session_defaults_for_provider_instance(
                    pool,
                    runtime,
                    &agent_id,
                    provider_instance_id,
                )
                .await
                {
                    Ok(snapshot) => snapshot,
                    Err(_) => return Ok(json!({ "available": false })),
                }
            }
            None => return Ok(json!({ "available": false })),
        };
        let modes: Vec<Value> = snapshot
            .modes
            .iter()
            .map(|mode| json!({ "id": mode.id, "label": mode.label }))
            .collect();
        let config_options: Vec<Value> = snapshot
            .config_options
            .iter()
            .filter(|option| !option.choices.is_empty())
            .map(|option| {
                json!({
                    "key": option.key,
                    "label": option.label,
                    "choices": option.choices.iter().map(|choice| json!({
                        "value": choice.value,
                        "label": choice.label,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        if modes.is_empty() && config_options.is_empty() {
            return Ok(json!({ "available": false }));
        }
        Ok(json!({
            "available": true,
            "modes": modes,
            "config_options": config_options,
        }))
    }
}
