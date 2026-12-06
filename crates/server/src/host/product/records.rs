use application::ApplicationError;
use db::models::{
    attention as attention_model,
    scratch::{CreateScratch, ScratchType, UpdateScratch},
    tag::{CreateTag, UpdateTag},
    task::{CreateTask, TaskStatus},
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::parse_payload_or_value;
use crate::{
    domains::{ServerApplicationDomains, internal_error, parse, serialize},
    dto::AttentionDismissArgs,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagListArgs {
    #[serde(default)]
    search: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdArgs {
    #[serde(alias = "taskId", alias = "tagId")]
    id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScratchArgs {
    scratch_type: ScratchType,
    id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScratchWriteArgs<T> {
    pub(super) scratch_type: ScratchType,
    pub(super) id: Uuid,
    pub(super) payload: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateTagArgs {
    #[serde(alias = "tag_name")]
    tag_name: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateTagArgs {
    #[serde(alias = "tagId")]
    id: Uuid,
    #[serde(default, alias = "tag_name")]
    tag_name: Option<String>,
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateTaskArgs {
    #[serde(alias = "taskId")]
    id: Uuid,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    status: Option<TaskStatus>,
    #[serde(default, alias = "parent_workspace_id")]
    parent_workspace_id: Option<Uuid>,
    #[serde(default, alias = "image_ids")]
    image_ids: Option<Vec<Uuid>>,
}

impl ServerApplicationDomains {
    pub(super) async fn attention_inbox(&self) -> Result<Value, ApplicationError> {
        let pending: Vec<(Uuid, &'static str)> = {
            let runtime_states = self.conversations.runtime_states.lock().await;
            runtime_states
                .iter()
                .filter_map(|(session_id, runtime)| {
                    if runtime.pending_permission_id.is_some() {
                        Some((*session_id, "PENDING_PERMISSION"))
                    } else if runtime.pending_question_id.is_some() {
                        Some((*session_id, "PENDING_QUESTION"))
                    } else {
                        None
                    }
                })
                .collect()
        };
        let pending_ids: Vec<Uuid> = pending.iter().map(|(id, _)| *id).collect();
        let sources = self
            .workspace_host_store()
            .load_attention_inbox_sources(&pending_ids, attention_model::AttentionScope::Inbox)
            .await
            .map_err(internal_error)?;
        let pending_contexts = sources.pending_contexts;
        let failed = sources.failed_last_turns;
        let in_review = sources.sessions_in_review;
        let mut items = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let contexts: std::collections::HashMap<_, _> = pending_contexts
            .into_iter()
            .map(|row| (row.session_id, row))
            .collect();
        for (session_id, kind) in pending {
            if let Some(row) = contexts.get(&session_id)
                && seen.insert(session_id)
            {
                items.push(attention_item(kind, row));
            }
        }
        for row in failed {
            if !seen.insert(row.session_id) {
                continue;
            }
            let kind = if row.turn_status.as_deref() == Some("interrupted") {
                "TURN_INTERRUPTED"
            } else {
                "TURN_FAILED"
            };
            items.push(attention_item(kind, &row));
        }
        for row in in_review {
            if seen.insert(row.session_id) {
                items.push(attention_item("IN_REVIEW", &row));
            }
        }
        let blocking_count = items
            .iter()
            .filter(|item| {
                matches!(
                    item.get("kind").and_then(Value::as_str),
                    Some("PENDING_PERMISSION" | "PENDING_QUESTION")
                )
            })
            .count();
        Ok(json!({
            "items": items,
            "blockingCount": blocking_count,
        }))
    }

    pub(super) async fn attention_inbox_dismiss(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AttentionDismissArgs = parse(args)?;
        if self
            .workspace_host_store()
            .dismiss_attention_items(&args.items)
            .await
            .map_err(internal_error)?
        {
            self.events.emit("attention-inbox-changed", ());
        }
        Ok(Value::Null)
    }

    pub(super) async fn scratch_get(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ScratchArgs = parse(args)?;
        serialize(
            self.workspace_host_store()
                .find_scratch(args.id, &args.scratch_type)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found("scratch not found"))?,
        )
    }

    pub(super) async fn scratch_create(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ScratchWriteArgs<CreateScratch> = parse(args)?;
        args.payload
            .payload
            .validate_type(args.scratch_type)
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(
            self.workspace_host_store()
                .create_scratch(args.id, &args.payload)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn scratch_update(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ScratchWriteArgs<UpdateScratch> = parse(args)?;
        args.payload
            .payload
            .validate_type(args.scratch_type)
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        serialize(
            self.workspace_host_store()
                .update_scratch(args.id, &args.scratch_type, &args.payload)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn scratch_delete(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ScratchArgs = parse(args)?;
        self.workspace_host_store()
            .delete_scratch(args.id, &args.scratch_type)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn tag_list(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: TagListArgs = parse(args).unwrap_or(TagListArgs { search: None });
        let tags = self
            .workspace_host_store()
            .list_tags()
            .await
            .map_err(internal_error)?;
        let Some(search) = args.search.filter(|value| !value.trim().is_empty()) else {
            return serialize(tags);
        };
        let needle = search.to_lowercase();
        serialize(
            tags.into_iter()
                .filter(|tag| {
                    tag.tag_name.to_lowercase().contains(&needle)
                        || tag.content.to_lowercase().contains(&needle)
                })
                .collect::<Vec<_>>(),
        )
    }

    pub(super) async fn tag_create(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: CreateTagArgs = parse(args)?;
        serialize(
            self.workspace_host_store()
                .create_tag(&CreateTag {
                    tag_name: args.tag_name,
                    content: args.content,
                })
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn tag_update(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: UpdateTagArgs = parse(args)?;
        serialize(
            self.workspace_host_store()
                .update_tag(
                    args.id,
                    &UpdateTag {
                        tag_name: args.tag_name,
                        content: args.content,
                    },
                )
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn tag_delete(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: IdArgs = parse(args)?;
        self.workspace_host_store()
            .delete_tag(args.id)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn task_get(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: IdArgs = parse(args)?;
        serialize(
            self.workspace_host_store()
                .find_task_by_id(args.id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found("task not found"))?,
        )
    }

    pub(super) async fn task_create(&self, args: Value) -> Result<Value, ApplicationError> {
        let payload: CreateTask = parse_payload_or_value(args)?;
        let task = self
            .workspace_host_store()
            .create_task(&payload, Uuid::new_v4())
            .await
            .map_err(internal_error)?;
        serialize(task)
    }

    pub(super) async fn task_update(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: UpdateTaskArgs = parse(args)?;
        let store = self.workspace_host_store();
        let existing = store
            .find_task_by_id(args.id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found("task not found"))?;
        let updated = store
            .update_task(
                args.id,
                existing.project_id,
                args.title.unwrap_or(existing.title),
                args.description.or(existing.description),
                args.status.unwrap_or(existing.status),
                args.parent_workspace_id.or(existing.parent_workspace_id),
            )
            .await
            .map_err(internal_error)?;
        if let Some(image_ids) = args.image_ids.as_deref() {
            store
                .replace_task_images(args.id, image_ids)
                .await
                .map_err(internal_error)?;
        }
        serialize(updated)
    }

    pub(super) async fn task_delete(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: IdArgs = parse(args)?;
        self.workspace_host_store()
            .delete_task(args.id)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }
}

fn attention_item(kind: &str, row: &attention_model::AttentionSessionRow) -> Value {
    json!({
        "kind": kind,
        "sessionId": row.session_id,
        "workspaceId": row.workspace_id,
        "taskId": row.task_id,
        "projectId": row.project_id,
        "projectName": row.project_name,
        "sessionName": row.session_name,
        "agentType": row.agent_type,
        "detail": row.detail,
        "happenedAtMs": row.happened_at.map(|at| at.timestamp_millis()),
    })
}
