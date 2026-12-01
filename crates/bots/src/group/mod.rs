//! Global multi-Bot `GroupSpace` contract and service trait (ADR-0093, docs/specs/dimo-bot-v2.md §6).

use api_types::bot_v2::{
    BotItemRecord, BotItemStatus, BotStatus, GroupGovernanceMode, GroupMemberRole,
    GroupMembershipV2Record, GroupSpaceV2Record, deserialize_double_option,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::BotResult;

pub mod fs;
pub mod mentions;
pub mod rounds;
pub mod service;
#[cfg(test)]
mod tests;

pub use fs::{
    GROUP_ARTIFACTS_DIR, GROUP_COLLECTION_DIR, GROUP_CONNECTORS_FILE,
    GROUP_MANIFEST_SCHEMA_VERSION, GROUP_MEMORY_ARCHIVE_FILE, GROUP_MEMORY_FILE,
    GROUP_MEMORY_TOPICS_DIR, GroupManifest, default_groups_root,
};
pub use mentions::{
    MentionCandidate, MentionMatch, ParsedMentions, parse_markdown_mentions,
    resolve_mentioned_bot_ids, strip_ignored_markdown_regions,
};
pub use rounds::{
    ActiveRound, DEFAULT_CHAIN_LIMIT, DEFAULT_MAX_ROUNDS, GroupRoundPolicy, GroupRoundScheduler,
    GroupSeatMember, RemoteBotSeat, RoundAdvance, RoundPlan, RoundState, ScheduledTurn,
    TurnSlotStatus, is_skip_turn_declaration, role_priority,
};
pub use service::DefaultGroupSpaceV2Service;

pub const GROUP_MANIFEST_FILE: &str = "group.json";
pub const GROUP_CHARTER_FILE: &str = "GROUP.md";

/// Initial member assignment when creating a global `GroupSpace`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupMemberAssignment {
    pub bot_id: String,
    pub role: GroupMemberRole,
}

/// Request to create a global `GroupSpace` and scaffold `~/.dimo/groups/<slug>/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateGroupSpaceV2Input {
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub governance_mode: GroupGovernanceMode,
    #[serde(default)]
    pub tag_hue: Option<String>,
    #[serde(default)]
    pub charter_markdown: Option<String>,
    #[serde(default)]
    pub members: Vec<GroupMemberAssignment>,
}

/// Request to update mutable `GroupSpace` properties or memberships.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateGroupSpaceV2Input {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub governance_mode: Option<GroupGovernanceMode>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub tag_hue: Option<Option<String>>,
    #[serde(default)]
    pub status: Option<BotStatus>,
    #[serde(default)]
    pub members: Option<Vec<GroupMemberAssignment>>,
}

/// Hydrated GroupSpace view combining registry metadata and member Bot roles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupSpaceV2Detail {
    pub group: GroupSpaceV2Record,
    pub memberships: Vec<GroupMembershipV2Record>,
}

/// Manages global workspace-independent multi-Bot `GroupSpace` lifecycle, memberships,
/// and cross-Bot projected `BotItem` views.
#[async_trait]
pub trait GroupSpaceV2Service: Send + Sync {
    async fn list_groups(&self, status: Option<BotStatus>) -> BotResult<Vec<GroupSpaceV2Record>>;

    async fn get_group(&self, group_id: &str) -> BotResult<GroupSpaceV2Detail>;

    async fn create_group(&self, input: CreateGroupSpaceV2Input) -> BotResult<GroupSpaceV2Detail>;

    async fn update_group(
        &self,
        group_id: &str,
        input: UpdateGroupSpaceV2Input,
    ) -> BotResult<GroupSpaceV2Detail>;

    async fn delete_group(&self, group_id: &str, delete_home_dir: bool) -> BotResult<bool>;

    async fn upsert_membership(
        &self,
        group_id: &str,
        bot_id: &str,
        role: GroupMemberRole,
    ) -> BotResult<GroupMembershipV2Record>;

    async fn remove_membership(&self, group_id: &str, bot_id: &str) -> BotResult<bool>;

    async fn list_group_items(
        &self,
        group_id: &str,
        status: Option<BotItemStatus>,
    ) -> BotResult<Vec<BotItemRecord>>;
}
