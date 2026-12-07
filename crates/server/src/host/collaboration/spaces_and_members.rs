use conversations::{
    collaboration::{self, CollaborationSpaceChangedEvent, MessageAudience},
    collaboration_sidebar as sidebar,
};
use plugins::CollaborationHostError;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    HostCollaborationHost,
    helpers::{host_error, optional_text, required_text, required_uuid, text, truthy},
};
use crate::host::events::COLLABORATION_SPACE_CHANGED_EVENT;

impl HostCollaborationHost {
    pub(super) async fn list_spaces(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let workspace_id = required_uuid(input, &["workspaceId", "workspace_id"])?;
        let spaces = collaboration::list_workspace_spaces(self.store.pool(), workspace_id)
            .await
            .map_err(host_error)?;
        Ok(json!({ "spaces": spaces }))
    }

    pub(super) async fn create_space(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let workspace_id = required_uuid(input, &["workspaceId", "workspace_id"])?;
        let operation_id = required_uuid(input, &["operationId", "operation_id"])?;
        let space = collaboration::create_workspace_space(
            self.store.pool(),
            workspace_id,
            &text(input, &["name"]),
            operation_id,
        )
        .await
        .map_err(host_error)?;
        let evt = collaboration::latest_space_changed_event(
            self.store.pool(),
            workspace_id,
            &space.space_id,
            None,
        )
        .await;
        self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, evt);
        serde_json::to_value(space).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn rename_space(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id", "id"])?;
        let name = optional_text(input, &["name"]);
        let lead_present = ["leadMemberId", "lead_member_id"]
            .iter()
            .any(|key| input.get(*key).is_some());
        if name.is_none() && !lead_present {
            required_text(input, &["name"])?;
        }
        let lead = if lead_present {
            optional_text(input, &["leadMemberId", "lead_member_id"])
        } else {
            None
        };
        let mut space = if let Some(name) = name.as_deref() {
            collaboration::rename_workspace_space(self.store.pool(), &space_id, name)
                .await
                .map_err(host_error)?
        } else {
            collaboration::set_space_lead(self.store.pool(), &space_id, lead.as_deref())
                .await
                .map_err(host_error)?
        };
        if lead_present && name.is_some() {
            space = collaboration::set_space_lead(self.store.pool(), &space_id, lead.as_deref())
                .await
                .map_err(host_error)?;
        }
        let evt = collaboration::latest_space_changed_event(
            self.store.pool(),
            space.workspace_id,
            &space.space_id,
            None,
        )
        .await;
        self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, evt);
        serde_json::to_value(space).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn add_member(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let operation_id = required_uuid(input, &["operationId", "operation_id"])?;
        let conversation_id = required_uuid(input, &["conversationId", "conversation_id"])?;
        let nickname = text(input, &["nickname"]);
        let during_create = truthy(input, &["duringCreate", "during_create"]);
        let member = collaboration::host_add_space_member_with_options(
            self.store.pool(),
            &space_id,
            conversation_id,
            &nickname,
            operation_id,
            during_create,
        )
        .await
        .map_err(host_error)?;
        let seat_conversation_id = member
            .conversation_id
            .as_deref()
            .and_then(|raw| Uuid::parse_str(raw).ok())
            .unwrap_or(conversation_id);
        if input.get("teamId").is_some() || input.get("team_id").is_some() {
            let team_id = optional_text(input, &["teamId", "team_id"]);
            let _ = collaboration::set_conversation_persona_team(
                self.store.pool(),
                seat_conversation_id,
                &member.nickname,
                team_id.as_deref(),
            )
            .await
            .map_err(host_error)?;
        }
        let identity_member_id = collaboration::identity_member_id_for_conversation(
            self.store.pool(),
            member.conversation_id.as_deref(),
        )
        .await
        .map_err(host_error)?;
        if let Some(persona_prompt) = optional_text(input, &["personaPrompt", "persona_prompt"])
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            && let Some(ref mid) = identity_member_id
        {
            let existing_cfg = collaboration::load_member_session_config(self.store.pool(), mid)
                .await
                .ok()
                .flatten();
            let _ = collaboration::set_member_session_config(
                self.store.pool(),
                mid,
                collaboration::MemberSessionConfig {
                    agent_id: existing_cfg.as_ref().and_then(|c| c.agent_id.clone()),
                    mode_id: existing_cfg.as_ref().and_then(|c| c.mode_id.clone()),
                    config_values: existing_cfg
                        .map(|c| c.config_values)
                        .unwrap_or_else(|| json!({})),
                    persona_prompt: Some(persona_prompt),
                },
            )
            .await;
        }
        let is_supervisor = if let Some(ref mid) = identity_member_id {
            collaboration::is_member_supervisor(self.store.pool(), mid)
                .await
                .unwrap_or(false)
        } else {
            false
        };
        let workspace_id = collaboration::space_workspace_id(self.store.pool(), &space_id)
            .await
            .map_err(host_error)?;
        let evt = collaboration::latest_space_changed_event(
            self.store.pool(),
            workspace_id,
            &space_id,
            Some(member.member_id.clone()),
        )
        .await;
        self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, evt);
        let mut value = serde_json::to_value(member).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })?;
        if let Some(object) = value.as_object_mut() {
            object.insert("identity_member_id".into(), json!(identity_member_id));
            object.insert("is_supervisor".into(), json!(is_supervisor));
        }
        Ok(value)
    }

    pub(super) async fn create_member(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let workspace_id = required_uuid(input, &["workspaceId", "workspace_id"])?;
        // Compat: older callers may omit operationId; mint one (no replay dedupe then).
        let operation_id = match optional_text(input, &["operationId", "operation_id"]) {
            Some(_) => required_uuid(input, &["operationId", "operation_id"])?,
            None => Uuid::new_v4(),
        };
        // Member = session family: creation always yields the identity plus ONE hidden
        // direct-chat session; the requested space is ignored (join groups later via
        // space.addMember with the returned conversation_id).
        let _requested_space_id = optional_text(input, &["spaceId", "space_id"]);
        let space_id: Option<String> = None;
        let role_id = optional_text(input, &["roleId", "role_id"]);
        // Compat: without a role or an agent, fall back to the first enabled agent
        // (then `codex`) so a bare createMember still succeeds with defaults.
        let agent_id = match optional_text(input, &["agentId", "agent_id"]) {
            Some(agent) => Some(agent),
            None if role_id.is_none() => Some(self.default_member_agent().await),
            None => None,
        };
        let target_space_id = space_id
            .clone()
            .unwrap_or_else(|| collaboration::unassigned_space_id(workspace_id));
        let mut config_values = input
            .get("configValues")
            .or_else(|| input.get("config_values"))
            .cloned();
        if let Some(is_sup) = input
            .get("isSupervisor")
            .or_else(|| input.get("is_supervisor"))
            .and_then(Value::as_bool)
        {
            match &mut config_values {
                Some(Value::Object(map)) => {
                    map.insert("is_supervisor".to_string(), json!(is_sup));
                }
                _ => {
                    config_values = Some(json!({ "is_supervisor": is_sup }));
                }
            }
        }
        let member = collaboration::host_create_space_member(
            self.store.pool(),
            collaboration::HostCreateSpaceMember {
                workspace_id,
                space_id,
                nickname: text(input, &["nickname", "name"]),
                role_id: role_id.clone(),
                agent_id: agent_id.clone(),
                team_id: optional_text(input, &["teamId", "team_id"]),
                persona_prompt: optional_text(input, &["personaPrompt", "persona_prompt"]),
                mode_id: optional_text(input, &["modeId", "mode_id"]),
                config_values,
                operation_id,
            },
        )
        .await
        .map_err(host_error)?;
        let evt = collaboration::latest_space_changed_event(
            self.store.pool(),
            workspace_id,
            &target_space_id,
            Some(member.member_id.clone()),
        )
        .await;
        self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, evt);
        let mut value = serde_json::to_value(member).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })?;
        // Compat: the pre-redesign frontend types the result as
        // `{ space_id, member_id, conversation_id, nickname }`.
        if let Some(object) = value.as_object_mut() {
            object
                .entry("space_id")
                .or_insert_with(|| json!(target_space_id));
        }
        // Member identity: expose the identity id (for `member.*`) and apply
        // optional avatar / color.
        let conversation = value
            .get("conversation_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        if let Some(conversation) = conversation
            && let Some(identity_id) =
                sidebar::identity_member_of_conversation(self.store.pool(), &conversation)
                    .await
                    .map_err(host_error)?
        {
            let avatar = input.get("avatar").and_then(|v| match v {
                Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                Value::Object(_) => Some(v.to_string()),
                _ => None,
            });
            let color = optional_text(input, &["color"]);
            if avatar.is_some() || color.is_some() {
                sidebar::update_member_profile(
                    self.store.pool(),
                    &identity_id,
                    None,
                    avatar.as_deref(),
                    color.as_deref(),
                )
                .await
                .map_err(host_error)?;
            }
            let is_supervisor =
                collaboration::is_member_supervisor(self.store.pool(), &identity_id)
                    .await
                    .unwrap_or(false);
            if let Some(object) = value.as_object_mut() {
                object.insert("identity_member_id".into(), json!(identity_id));
                object.insert(
                    "direct_thread_id".into(),
                    json!(format!("direct:{identity_id}")),
                );
                object.insert("is_supervisor".into(), json!(is_supervisor));
            }
        }
        Ok(value)
    }

    pub(super) async fn move_member(&self, input: &Value) -> Result<Value, CollaborationHostError> {
        let from_space_id = required_text(input, &["fromSpaceId", "from_space_id"])?;
        let to_space_id = required_text(input, &["toSpaceId", "to_space_id"])?;
        let conversation_id = required_uuid(input, &["conversationId", "conversation_id"])?;
        let operation_id = required_uuid(input, &["operationId", "operation_id"])?;
        let nickname = optional_text(input, &["nickname"]);
        let member = collaboration::host_move_space_member(
            self.store.pool(),
            &from_space_id,
            &to_space_id,
            conversation_id,
            nickname.as_deref(),
            operation_id,
        )
        .await
        .map_err(host_error)?;
        let workspace_id = collaboration::space_workspace_id(self.store.pool(), &to_space_id)
            .await
            .map_err(host_error)?;
        let from_evt = collaboration::latest_space_changed_event(
            self.store.pool(),
            workspace_id,
            &from_space_id,
            Some(member.member_id.clone()),
        )
        .await;
        self.events
            .emit(COLLABORATION_SPACE_CHANGED_EVENT, from_evt);
        let to_evt = collaboration::latest_space_changed_event(
            self.store.pool(),
            workspace_id,
            &to_space_id,
            Some(member.member_id.clone()),
        )
        .await;
        self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, to_evt);
        serde_json::to_value(member).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn batch_delete(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let workspace_id = required_uuid(input, &["workspaceId", "workspace_id"])?;
        let operation_id = required_uuid(input, &["operationId", "operation_id"])?;
        let space_ids: Vec<String> = input
            .get("spaceIds")
            .or_else(|| input.get("space_ids"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let member_targets: Vec<collaboration::BatchDeleteMemberTarget> = input
            .get("memberTargets")
            .or_else(|| input.get("member_targets"))
            .or_else(|| input.get("members"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        let space_id = item
                            .get("spaceId")
                            .or_else(|| item.get("space_id"))
                            .and_then(Value::as_str)
                            .map(|value| value.trim().to_string())?;
                        let conversation_id = item
                            .get("conversationId")
                            .or_else(|| item.get("conversation_id"))
                            .and_then(Value::as_str)
                            .and_then(|raw| Uuid::parse_str(raw.trim()).ok())?;
                        Some(collaboration::BatchDeleteMemberTarget {
                            space_id,
                            conversation_id,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let result = collaboration::host_batch_delete_space_items(
            self.store.pool(),
            workspace_id,
            space_ids,
            member_targets,
            operation_id,
        )
        .await
        .map_err(host_error)?;
        self.events.emit(
            COLLABORATION_SPACE_CHANGED_EVENT,
            CollaborationSpaceChangedEvent {
                workspace_id,
                space_id: format!("unassigned:{workspace_id}"),
                seq: None,
                member_id: Some("batch_delete".to_string()),
                kind: None,
                generation: None,
            },
        );
        for deleted_space_id in &result.deleted_space_ids {
            let evt = collaboration::latest_space_changed_event(
                self.store.pool(),
                workspace_id,
                deleted_space_id,
                Some("batch_delete".to_string()),
            )
            .await;
            self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, evt);
        }
        serde_json::to_value(result).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn set_identity(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let operation_id = required_uuid(input, &["operationId", "operation_id"])?;
        let caller_id = required_uuid(
            input,
            &["conversationId", "conversation_id", "callerId", "caller_id"],
        )?;
        let member = collaboration::set_space_identity(
            self.store.pool(),
            caller_id,
            &space_id,
            &text(input, &["nickname"]),
            operation_id,
        )
        .await
        .map_err(host_error)?;
        let workspace_id = collaboration::space_workspace_id(self.store.pool(), &space_id)
            .await
            .map_err(host_error)?;
        let evt = collaboration::latest_space_changed_event(
            self.store.pool(),
            workspace_id,
            &space_id,
            Some(member.member_id.clone()),
        )
        .await;
        self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, evt);
        serde_json::to_value(member).map_err(|error| {
            CollaborationHostError::new("conversation_control_failed", error.to_string())
        })
    }

    pub(super) async fn list_members(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let space_id = required_text(input, &["spaceId", "space_id"])?;
        let members =
            collaboration::list_space_members(self.store.pool(), &space_id, MessageAudience::User)
                .await
                .map_err(host_error)?;
        // Seats are per-space projections; the bot identity is what owns the
        // name/avatar and is stable across DM and group seats.
        let listed = sidebar::enrich_space_members_batch(self.store.pool(), &space_id, members)
            .await
            .map_err(host_error)?;
        Ok(json!({ "members": listed }))
    }

    pub(super) async fn member_config_get(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let member_id = required_text(input, &["memberId", "member_id"])?;
        let config = collaboration::load_member_session_config(self.store.pool(), &member_id)
            .await
            .map_err(host_error)?;
        Ok(json!({ "memberId": member_id, "config": config }))
    }

    pub(super) async fn member_config_update(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let member_id = required_text(input, &["memberId", "member_id"])?;
        let config = collaboration::set_member_session_config(
            self.store.pool(),
            &member_id,
            collaboration::MemberSessionConfig {
                agent_id: optional_text(input, &["agentId", "agent_id"]),
                mode_id: optional_text(input, &["modeId", "mode_id"]),
                config_values: input
                    .get("configValues")
                    .or_else(|| input.get("config_values"))
                    .cloned()
                    .unwrap_or_else(|| json!({})),
                persona_prompt: optional_text(input, &["personaPrompt", "persona_prompt"]),
            },
        )
        .await
        .map_err(host_error)?;
        Ok(json!({ "memberId": member_id, "config": config }))
    }

    pub(super) async fn member_session_resolve(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let member_id = required_text(input, &["memberId", "member_id"])?;
        let thread_id = required_text(input, &["threadId", "thread_id"])?;
        let conversation_id =
            collaboration::resolve_thread_session(self.store.pool(), &member_id, &thread_id)
                .await
                .map_err(host_error)?;
        Ok(json!({
            "memberId": member_id,
            "threadId": thread_id,
            "conversationId": conversation_id,
        }))
    }

    pub(super) async fn update_member(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let member_id = required_text(input, &["memberId", "member_id"])?;
        let field = |key: &str| {
            input.get(key).map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            })
        };
        sidebar::update_member_profile(
            self.store.pool(),
            &member_id,
            field("name").as_deref(),
            field("avatar").as_deref(),
            field("color").as_deref(),
        )
        .await
        .map_err(host_error)?;
        self.emit_space_changed(&format!("direct:{member_id}"), Some(&member_id))
            .await;
        let group_threads = self
            .store
            .list_active_group_thread_ids_for_member(&member_id)
            .await
            .unwrap_or_default();
        for tid in group_threads {
            self.emit_space_changed(&tid, Some(&member_id)).await;
        }
        Ok(json!({ "memberId": member_id, "updated": true }))
    }

    /// `writeAccess`: `write_isolated` (default) or `write_serialized`.
    pub(super) async fn set_write_access(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let member_id = required_text(input, &["memberId", "member_id"])?;
        let raw = required_text(input, &["writeAccess", "write_access"])?;
        let access = collaboration::MemberWriteAccess::parse(&raw).ok_or_else(|| {
            CollaborationHostError::new(
                "conversation_control_failed",
                "writeAccess must be write_isolated or write_serialized",
            )
        })?;
        collaboration::set_member_write_access(self.store.pool(), &member_id, access)
            .await
            .map_err(host_error)?;
        Ok(json!({ "memberId": member_id, "writeAccess": access.as_str() }))
    }

    pub(super) async fn set_supervisor(
        &self,
        input: &Value,
    ) -> Result<Value, CollaborationHostError> {
        let workspace_id = required_uuid(input, &["workspaceId", "workspace_id"])?;
        let member_ref = optional_text(
            input,
            &[
                "memberId",
                "member_id",
                "identityMemberId",
                "identity_member_id",
                "conversationId",
                "conversation_id",
            ],
        );
        let supervisor_member_id = sidebar::set_workspace_supervisor(
            self.store.pool(),
            workspace_id,
            member_ref.as_deref(),
        )
        .await
        .map_err(host_error)?;
        let unassigned_id = collaboration::unassigned_space_id(workspace_id);
        let evt = collaboration::latest_space_changed_event(
            self.store.pool(),
            workspace_id,
            &unassigned_id,
            supervisor_member_id.clone(),
        )
        .await;
        self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, evt);
        Ok(json!({
            "workspaceId": workspace_id,
            "supervisorMemberId": supervisor_member_id,
            "supervisor_member_id": supervisor_member_id,
        }))
    }
}
