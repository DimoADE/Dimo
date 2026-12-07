//! Plugin `host.call` for collaboration records and workspace navigation.
//!
//! The plugin id is never a branch. UI writes that have no agent caller
//! (create a space, add a member, post as the user) stay on this seam.
//! Agent MCP keeps its own membership checks.

use std::sync::Arc;

use agents::runtime::AgentRuntime;
use async_trait::async_trait;
use conversations::collaboration::{self, DeliveryContext};
use db::{DbPool, models::collaboration_host_store::CollaborationHostStore};
use delegation::InMemoryCompanionFeatures;
use plugins::{CollaborationHost, CollaborationHostError};
use serde_json::{Value, json};

use crate::host::events::{COLLABORATION_SPACE_CHANGED_EVENT, HostEventBus};

mod cards_and_collections;
mod helpers;
mod messages;
mod roles_and_agents;
mod spaces_and_members;
#[cfg(test)]
mod tests;

use helpers::required_text;

const SESSION_PANEL_ID: &str = "ai-chat";

pub struct HostCollaborationHost {
    store: CollaborationHostStore,
    events: Arc<HostEventBus>,
    runtime: Option<Arc<AgentRuntime>>,
    delivery: std::sync::Mutex<DeliveryContext>,
    companion: std::sync::Mutex<Option<Arc<InMemoryCompanionFeatures>>>,
    warmup: std::sync::Mutex<Option<Arc<dyn collaboration::SessionProcessWarmup>>>,
    hot_groups: std::sync::Mutex<Option<Arc<collaboration::HotGroupTracker>>>,
}

impl HostCollaborationHost {
    pub fn new(pool: DbPool, events: Arc<HostEventBus>) -> Self {
        Self::from_store(CollaborationHostStore::from_pool(pool), events)
    }

    pub fn from_store(store: CollaborationHostStore, events: Arc<HostEventBus>) -> Self {
        Self {
            store,
            events,
            runtime: None,
            delivery: std::sync::Mutex::new(DeliveryContext::default()),
            companion: std::sync::Mutex::new(None),
            warmup: std::sync::Mutex::new(None),
            hot_groups: std::sync::Mutex::new(None),
        }
    }

    pub fn with_agent_runtime(mut self, runtime: Arc<AgentRuntime>) -> Self {
        self.runtime = Some(runtime);
        self
    }

    pub fn with_delivery(self, delivery: DeliveryContext) -> Self {
        self.install_delivery(delivery);
        self
    }

    pub fn install_delivery(&self, delivery: DeliveryContext) {
        *self.delivery.lock().expect("delivery") = delivery;
    }

    pub fn install_companion_memory(&self, memory: Arc<InMemoryCompanionFeatures>) {
        *self.companion.lock().expect("companion") = Some(memory);
    }

    pub fn with_session_warmup(self, warmup: Arc<dyn collaboration::SessionProcessWarmup>) -> Self {
        self.install_session_warmup(warmup);
        self
    }

    pub fn install_session_warmup(&self, warmup: Arc<dyn collaboration::SessionProcessWarmup>) {
        *self.warmup.lock().expect("warmup") = Some(warmup);
    }

    pub fn with_hot_groups(self, tracker: Arc<collaboration::HotGroupTracker>) -> Self {
        self.install_hot_groups(tracker);
        self
    }

    pub fn install_hot_groups(&self, tracker: Arc<collaboration::HotGroupTracker>) {
        *self.hot_groups.lock().expect("hot groups") = Some(tracker);
    }

    async fn emit_space_changed(&self, space_id: &str, member_id: Option<&str>) {
        if let Ok(workspace_id) =
            collaboration::space_workspace_id(self.store.pool(), space_id).await
        {
            let evt = collaboration::latest_space_changed_event(
                self.store.pool(),
                workspace_id,
                space_id,
                member_id.map(str::to_string),
            )
            .await;
            self.events.emit(COLLABORATION_SPACE_CHANGED_EVENT, evt);
        }
    }
}

#[async_trait]
impl CollaborationHost for HostCollaborationHost {
    async fn call(
        &self,
        _plugin_id: &str,
        capability: &str,
        operation: &str,
        input: Value,
    ) -> Result<Value, CollaborationHostError> {
        match (capability, operation) {
            ("collaboration", "role.list") => self.list_roles().await,
            ("collaboration", "role.create") => self.save_role(None, &input).await,
            ("collaboration", "role.update") => {
                let id = required_text(&input, &["roleId", "role_id", "id"])?;
                self.save_role(Some(id), &input).await
            }
            ("collaboration", "role.delete") => self.delete_role(&input).await,
            ("collaboration", "role.agents") => self.enabled_agents().await,
            ("collaboration", "agent.controls") => self.agent_controls(&input).await,
            ("collaboration", "team.list") => self.list_teams().await,
            ("collaboration", "team.create") => self.save_team(None, &input).await,
            ("collaboration", "team.update") => {
                let id = required_text(&input, &["teamId", "team_id", "id"])?;
                self.save_team(Some(id), &input).await
            }
            ("collaboration", "team.delete") => self.delete_team(&input).await,
            ("collaboration", "space.list") => self.list_spaces(&input).await,
            ("collaboration", "space.create") => self.create_space(&input).await,
            ("collaboration", "space.rename" | "space.update") => self.rename_space(&input).await,
            ("collaboration", "space.addMember" | "space.add_member") => {
                self.add_member(&input).await
            }
            ("collaboration", "space.createMember" | "space.create_member") => {
                self.create_member(&input).await
            }
            ("collaboration", "space.moveMember" | "space.move_member") => {
                self.move_member(&input).await
            }
            ("collaboration", "space.batchDelete" | "space.batch_delete" | "space.delete") => {
                self.batch_delete(&input).await
            }
            ("collaboration", "space.setIdentity" | "space.set_identity") => {
                self.set_identity(&input).await
            }
            ("collaboration", "space.listMembers" | "space.list_members") => {
                self.list_members(&input).await
            }
            ("collaboration", "space.listMessages" | "space.list_messages") => {
                self.list_messages(&input).await
            }
            ("collaboration", "space.listScheduledMessages" | "space.list_scheduled_messages") => {
                self.list_scheduled_messages(&input).await
            }
            (
                "collaboration",
                "space.cancelScheduledMessage" | "space.cancel_scheduled_message",
            ) => self.cancel_scheduled_message(&input).await,
            (
                "collaboration",
                "space.updateScheduledMessage" | "space.update_scheduled_message",
            ) => self.update_scheduled_message(&input).await,
            ("collaboration", "space.post") => self.post(&input).await,
            ("collaboration", "space.react") => self.react(&input).await,
            ("collaboration", "space.submit") => self.submit(&input).await,
            ("collaboration", "card.list" | "card.list_cards") => self.list_cards(&input).await,
            ("collaboration", "card.resolve") => self.resolve_card(&input).await,
            ("collaboration", "member.memory.list" | "member.memory_list") => {
                self.space_memory_op("list", &input).await
            }
            (
                "collaboration",
                "member.memory.update"
                | "member.memory_update"
                | "space.memory.update"
                | "space.memory_update",
            ) => self.space_memory_op("update", &input).await,
            (
                "collaboration",
                "member.memory.delete"
                | "member.memory_delete"
                | "space.memory.delete"
                | "space.memory_delete",
            ) => self.space_memory_op("delete", &input).await,
            ("collaboration", "member.activity.list" | "member.activity_list") => {
                self.space_memory_op("activity_list", &input).await
            }
            (
                "collaboration",
                "space.memory.view" | "space.memory_view" | "member.memory.view"
                | "member.memory_view",
            ) => self.space_memory_op("view", &input).await,
            (
                "collaboration",
                "space.memory.add"
                | "space.memory_add"
                | "member.memory.add"
                | "member.memory_add"
                | "member.memory.create"
                | "member.memory_create",
            ) => self.space_memory_op("add", &input).await,
            (
                "collaboration",
                "space.memory.writeTopic" | "space.memory.write_topic" | "space.memory_write_topic",
            ) => self.space_memory_op("write_topic", &input).await,
            (
                "collaboration",
                "space.memory.readTopic" | "space.memory.read_topic" | "space.memory_read_topic",
            ) => self.space_memory_op("read_topic", &input).await,
            (
                "collaboration",
                "space.memory.deleteTopic"
                | "space.memory.delete_topic"
                | "space.memory_delete_topic",
            ) => self.space_memory_op("delete_topic", &input).await,
            (
                "collaboration",
                "space.memory.toggleCollectionIndex"
                | "space.memory.toggle_collection_index"
                | "space.memory_toggle_collection_index",
            ) => {
                self.space_memory_op("toggle_collection_index", &input)
                    .await
            }
            (
                "collaboration",
                "space.memory.ask" | "space.memory_ask" | "member.memory.ask" | "member.memory_ask",
            ) => self.space_memory_op("ask", &input).await,
            (
                "collaboration",
                "space.memory.distillMessage"
                | "space.memory.distill_message"
                | "space.memory_distill_message",
            ) => self.space_memory_op("distill_message", &input).await,
            ("collaboration", "member.config.get" | "member.config_get") => {
                self.member_config_get(&input).await
            }
            ("collaboration", "member.config.update" | "member.config_update") => {
                self.member_config_update(&input).await
            }
            ("collaboration", "member.session.resolve" | "member.resolve_session") => {
                self.member_session_resolve(&input).await
            }
            ("collaboration", "contactGroup.list" | "contact_group.list") => {
                self.sidebar_op("contactGroup.list", &input).await
            }
            ("collaboration", "contactGroup.create" | "contact_group.create") => {
                self.sidebar_op("contactGroup.create", &input).await
            }
            ("collaboration", "contactGroup.rename" | "contact_group.rename") => {
                self.sidebar_op("contactGroup.rename", &input).await
            }
            ("collaboration", "contactGroup.delete" | "contact_group.delete") => {
                self.sidebar_op("contactGroup.delete", &input).await
            }
            ("collaboration", "contactGroup.reorder" | "contact_group.reorder") => {
                self.sidebar_op("contactGroup.reorder", &input).await
            }
            ("collaboration", "thread.setGroup" | "thread.set_group") => {
                self.sidebar_op("thread.setGroup", &input).await
            }
            ("collaboration", "thread.listSidebar" | "thread.list_sidebar" | "sidebar.list") => {
                self.sidebar_op("thread.listSidebar", &input).await
            }
            ("collaboration", "thread.createSession" | "thread.create_session") => {
                self.sidebar_op("thread.createSession", &input).await
            }
            ("collaboration", "thread.listSessions" | "thread.list_sessions") => {
                self.sidebar_op("thread.listSessions", &input).await
            }
            ("collaboration", "thread.markRead" | "thread.mark_read") => {
                self.sidebar_op("thread.markRead", &input).await
            }
            ("collaboration", "thread.markUnread" | "thread.mark_unread") => {
                self.sidebar_op("thread.markUnread", &input).await
            }
            ("collaboration", "thread.update" | "space.setTagColor" | "space.set_tag_color") => {
                self.sidebar_op("thread.update", &input).await
            }
            ("collaboration", "member.list") => self.sidebar_op("member.list", &input).await,
            ("collaboration", "member.update") => self.update_member(&input).await,
            ("collaboration", "member.setWriteAccess" | "member.set_write_access") => {
                self.set_write_access(&input).await
            }
            (
                "collaboration",
                "member.setSupervisor"
                | "member.set_supervisor"
                | "space.setSupervisor"
                | "space.set_supervisor",
            ) => self.set_supervisor(&input).await,
            ("collaboration", "space.listEvents" | "space.list_events") => {
                self.list_events(&input).await
            }
            ("collaboration", "space.receipts" | "space.listReceipts" | "space.list_receipts") => {
                self.receipts(&input).await
            }
            ("collaboration", "space.cancelTurn" | "space.cancel_turn") => {
                self.cancel_turn(&input).await
            }
            ("collaboration", "space.wakePreview" | "space.wake_preview") => {
                self.wake_preview(&input).await
            }
            ("collaboration", "space.warmup") => self.warmup(&input).await,
            ("collaboration", "space.listCollection" | "space.list_collection") => {
                self.list_collection(&input).await
            }
            ("collaboration", "space.addCollectionItem" | "space.add_collection_item") => {
                self.add_collection_item(&input).await
            }
            ("collaboration", "space.readCollectionItem" | "space.read_collection_item") => {
                self.read_collection_item(&input).await
            }
            (
                "collaboration",
                "space.updateCollectionItem"
                | "space.update_collection_item"
                | "space.updateCollectionItemNote"
                | "space.update_collection_item_note",
            ) => self.update_collection_item(&input).await,
            (
                "collaboration",
                "space.removeCollectionItem"
                | "space.remove_collection_item"
                | "space.deleteCollectionItem"
                | "space.delete_collection_item",
            ) => self.remove_collection_item(&input).await,
            ("collaboration", "space.listConversations" | "space.list_conversations") => {
                self.list_conversations(&input).await
            }
            // Compat: the pre-redesign frontend (and stale callers) may still ask for
            // team/member templates, which no longer exist on the backend. Answer with an
            // empty list / no-op success so those screens stay parseable.
            (
                "collaboration",
                "template.list"
                | "templates.list"
                | "team.template.list"
                | "team.templates"
                | "team.listTemplates"
                | "member.template.list"
                | "member.templates",
            ) => Ok(json!({ "templates": [], "items": [] })),
            (
                "collaboration",
                "template.create"
                | "template.update"
                | "template.delete"
                | "template.apply"
                | "team.template.create"
                | "team.template.update"
                | "team.template.delete"
                | "team.template.apply"
                | "member.template.apply",
            ) => Ok(json!({ "ok": true, "noop": true })),
            ("workspace", "focusConversation" | "focus_conversation") => {
                self.focus_conversation(&input).await
            }
            _ => Err(CollaborationHostError::new(
                "capability_unimplemented",
                format!("{capability}.{operation} is not available"),
            )),
        }
    }
}
