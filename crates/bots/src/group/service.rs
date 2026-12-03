//! Concrete SQLite + filesystem implementation of [`GroupSpaceV2Service`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use api_types::bot_v2::{
    BotHostEvent, BotItemRecord, BotItemStatus, BotStatus, GroupGovernanceMode, GroupMemberRole,
    GroupMembershipV2Record, GroupSpaceV2Record,
};
use async_trait::async_trait;
use db::models::bot_v2::{
    BotDb, BotItemDb, GroupMembershipV2Db, GroupSpaceV2Db, NewGroupSpaceV2Row,
    UpdateGroupSpaceV2Row, UpsertGroupMembershipV2Row,
};
use sqlx::SqlitePool;
use tokio::sync::broadcast;
use uuid::Uuid;

use super::{
    CreateGroupSpaceV2Input, GroupMemberAssignment, GroupSpaceV2Detail, GroupSpaceV2Service,
    UpdateGroupSpaceV2Input,
    fs::{
        GROUP_MANIFEST_SCHEMA_VERSION, GroupManifest, default_groups_root, delete_group_home,
        normalize_and_validate_slug, scaffold_group_home, sync_group_manifest,
    },
    rounds::GroupSeatMember,
};
use crate::error::{BotError, BotResult};

/// Default concrete implementation of [`GroupSpaceV2Service`] backed by SQLite
/// (`group_spaces_v2`, `group_memberships_v2`, `bot_items`) and canonical Group Home
/// directories (`~/.dimo/groups/<slug>/`).
#[derive(Clone)]
pub struct DefaultGroupSpaceV2Service {
    pool: SqlitePool,
    groups_root: PathBuf,
    event_tx: Option<broadcast::Sender<BotHostEvent>>,
}

impl std::fmt::Debug for DefaultGroupSpaceV2Service {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DefaultGroupSpaceV2Service")
            .field("groups_root", &self.groups_root)
            .field("has_event_broadcaster", &self.event_tx.is_some())
            .finish_non_exhaustive()
    }
}

impl DefaultGroupSpaceV2Service {
    /// Construct a service using the default `~/.dimo/groups` root and no event broadcaster.
    pub fn new(pool: SqlitePool) -> Self {
        Self {
            pool,
            groups_root: default_groups_root(),
            event_tx: None,
        }
    }

    /// Construct a service with an explicit `groups_root` (ideal for tests and custom data dirs).
    pub fn with_groups_root(pool: SqlitePool, groups_root: PathBuf) -> Self {
        Self {
            pool,
            groups_root,
            event_tx: None,
        }
    }

    /// Attach an optional [`BotHostEvent`] broadcaster to publish `GroupSpaceChanged` updates.
    pub fn with_event_broadcaster(mut self, event_tx: broadcast::Sender<BotHostEvent>) -> Self {
        self.event_tx = Some(event_tx);
        self
    }

    pub fn groups_root(&self) -> &Path {
        &self.groups_root
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Load the active/inactive roster of member Bots for `group_id` hydrated with their
    /// Bot `slug`, `name`, `status`, and `GroupMemberRole`, ready for mention routing and
    /// [`super::rounds::GroupRoundScheduler`].
    pub async fn load_group_roster(&self, group_id: &str) -> BotResult<Vec<GroupSeatMember>> {
        let detail = self.get_group(group_id).await?;
        let mut roster = Vec::with_capacity(detail.memberships.len());
        for membership in detail.memberships {
            if let Some(bot) = BotDb::get_by_id(&self.pool, &membership.bot_id).await? {
                roster.push(
                    GroupSeatMember::local(bot.id, bot.slug, bot.name, membership.role)
                        .with_active(bot.status == BotStatus::Active),
                );
            }
        }
        Ok(roster)
    }

    fn emit_group_changed(&self, group_id: &str) {
        if let Some(tx) = &self.event_tx {
            let _ = tx.send(BotHostEvent::GroupSpaceChanged {
                group_id: group_id.to_string(),
            });
        }
    }

    async fn validate_and_dedup_members(
        &self,
        members: Vec<GroupMemberAssignment>,
        existing_member_ids: Option<&std::collections::HashSet<String>>,
    ) -> BotResult<Vec<GroupMemberAssignment>> {
        let mut deduped: Vec<GroupMemberAssignment> = Vec::with_capacity(members.len());
        for assignment in members {
            let bot_id = assignment.bot_id.trim();
            if bot_id.is_empty() {
                return Err(BotError::InvalidInput(
                    "member bot_id cannot be empty".to_string(),
                ));
            }
            let bot = BotDb::get_by_id(&self.pool, bot_id)
                .await?
                .ok_or_else(|| BotError::NotFound(format!("bot `{bot_id}`")))?;
            let already_member = existing_member_ids.is_some_and(|set| set.contains(bot_id));
            if bot.status == BotStatus::Archived && !already_member {
                return Err(BotError::InvalidInput(format!(
                    "bot `{bot_id}` is archived and cannot be added to a group"
                )));
            }
            if let Some(existing) = deduped.iter_mut().find(|entry| entry.bot_id == bot_id) {
                existing.role = assignment.role;
            } else {
                deduped.push(GroupMemberAssignment {
                    bot_id: bot_id.to_string(),
                    role: assignment.role,
                });
            }
        }
        Ok(deduped)
    }

    fn build_manifest(
        group: &GroupSpaceV2Record,
        memberships: &[GroupMembershipV2Record],
    ) -> GroupManifest {
        GroupManifest {
            id: group.id.clone(),
            slug: group.slug.clone(),
            name: group.name.clone(),
            governance_mode: group.governance_mode,
            status: group.status,
            members: memberships
                .iter()
                .map(|m| GroupMemberAssignment {
                    bot_id: m.bot_id.clone(),
                    role: m.role,
                })
                .collect(),
            schema_version: GROUP_MANIFEST_SCHEMA_VERSION,
        }
    }
}

#[async_trait]
impl GroupSpaceV2Service for DefaultGroupSpaceV2Service {
    async fn list_groups(&self, status: Option<BotStatus>) -> BotResult<Vec<GroupSpaceV2Record>> {
        Ok(GroupSpaceV2Db::list(&self.pool, status).await?)
    }

    async fn get_group(&self, group_id: &str) -> BotResult<GroupSpaceV2Detail> {
        let group = GroupSpaceV2Db::get_by_id(&self.pool, group_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("group_space_v2 `{group_id}`")))?;
        let memberships = GroupMembershipV2Db::list_by_group(&self.pool, &group.id).await?;
        Ok(GroupSpaceV2Detail { group, memberships })
    }

    async fn create_group(&self, input: CreateGroupSpaceV2Input) -> BotResult<GroupSpaceV2Detail> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(BotError::InvalidInput(
                "group name cannot be empty".to_string(),
            ));
        }

        let slug = normalize_and_validate_slug(input.slug.as_deref(), &name)?;
        if GroupSpaceV2Db::get_by_slug(&self.pool, &slug)
            .await?
            .is_some()
        {
            return Err(BotError::InvalidInput(format!(
                "group slug `{slug}` already exists"
            )));
        }

        let members = self.validate_and_dedup_members(input.members, None).await?;
        let group_id = Uuid::new_v4().to_string();

        let initial_manifest = GroupManifest {
            id: group_id.clone(),
            slug: slug.clone(),
            name: name.clone(),
            governance_mode: input.governance_mode,
            status: BotStatus::Active,
            members: members.clone(),
            schema_version: GROUP_MANIFEST_SCHEMA_VERSION,
        };

        let home_dir = scaffold_group_home(
            &self.groups_root,
            &initial_manifest,
            input.charter_markdown.as_deref(),
        )?;
        let home_path = home_dir.to_string_lossy().into_owned();

        let tag_hue = input
            .tag_hue
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        let group_result = GroupSpaceV2Db::insert(
            &self.pool,
            NewGroupSpaceV2Row {
                id: group_id.clone(),
                slug,
                name,
                home_path,
                governance_mode: input.governance_mode,
                tag_hue,
                status: BotStatus::Active,
            },
        )
        .await;

        let group = match group_result {
            Ok(group) => group,
            Err(err) => {
                let _ = delete_group_home(&self.groups_root, &home_dir);
                return Err(BotError::from(err));
            }
        };

        for assignment in &members {
            let upsert_result = GroupMembershipV2Db::upsert(
                &self.pool,
                UpsertGroupMembershipV2Row {
                    id: Uuid::new_v4().to_string(),
                    group_id: group.id.clone(),
                    bot_id: assignment.bot_id.clone(),
                    role: assignment.role,
                },
            )
            .await;
            if let Err(err) = upsert_result {
                let _ = GroupSpaceV2Db::delete(&self.pool, &group.id).await;
                let _ = delete_group_home(&self.groups_root, &home_dir);
                return Err(BotError::from(err));
            }
        }

        let memberships = GroupMembershipV2Db::list_by_group(&self.pool, &group.id).await?;
        let final_manifest = Self::build_manifest(&group, &memberships);
        sync_group_manifest(
            &self.groups_root,
            Path::new(&group.home_path),
            &final_manifest,
        )?;

        self.emit_group_changed(&group.id);
        Ok(GroupSpaceV2Detail { group, memberships })
    }

    async fn update_group(
        &self,
        group_id: &str,
        input: UpdateGroupSpaceV2Input,
    ) -> BotResult<GroupSpaceV2Detail> {
        let name = match input.name {
            Some(raw) => {
                let trimmed = raw.trim().to_string();
                if trimmed.is_empty() {
                    return Err(BotError::InvalidInput(
                        "group name cannot be empty".to_string(),
                    ));
                }
                Some(trimmed)
            }
            None => None,
        };

        let existing = GroupSpaceV2Db::get_by_id(&self.pool, group_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("group_space_v2 `{group_id}`")))?;

        let desired_members = match input.members {
            Some(members) => {
                let existing_member_ids: HashSet<String> =
                    GroupMembershipV2Db::list_by_group(&self.pool, &existing.id)
                        .await?
                        .into_iter()
                        .map(|m| m.bot_id)
                        .collect();
                Some(
                    self.validate_and_dedup_members(members, Some(&existing_member_ids))
                        .await?,
                )
            }
            None => None,
        };

        let tag_hue = input.tag_hue.map(|inner| {
            inner.and_then(|raw| {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            })
        });

        let updated = GroupSpaceV2Db::update(
            &self.pool,
            group_id,
            UpdateGroupSpaceV2Row {
                name,
                governance_mode: input.governance_mode,
                tag_hue,
                status: input.status,
            },
        )
        .await?;

        if let Some(desired_members) = desired_members {
            let current_memberships =
                GroupMembershipV2Db::list_by_group(&self.pool, &updated.id).await?;
            for existing_member in current_memberships {
                if !desired_members
                    .iter()
                    .any(|desired| desired.bot_id == existing_member.bot_id)
                {
                    GroupMembershipV2Db::delete(&self.pool, &updated.id, &existing_member.bot_id)
                        .await?;
                }
            }
            for assignment in desired_members {
                GroupMembershipV2Db::upsert(
                    &self.pool,
                    UpsertGroupMembershipV2Row {
                        id: Uuid::new_v4().to_string(),
                        group_id: updated.id.clone(),
                        bot_id: assignment.bot_id,
                        role: assignment.role,
                    },
                )
                .await?;
            }
        }

        let memberships = GroupMembershipV2Db::list_by_group(&self.pool, &updated.id).await?;
        let manifest = Self::build_manifest(&updated, &memberships);
        sync_group_manifest(&self.groups_root, Path::new(&updated.home_path), &manifest)?;

        self.emit_group_changed(&updated.id);
        Ok(GroupSpaceV2Detail {
            group: updated,
            memberships,
        })
    }

    async fn delete_group(&self, group_id: &str, delete_home_dir: bool) -> BotResult<bool> {
        let Some(existing) = GroupSpaceV2Db::get_by_id(&self.pool, group_id).await? else {
            return Ok(false);
        };

        let deleted = GroupSpaceV2Db::delete(&self.pool, group_id).await?;
        if deleted && delete_home_dir {
            delete_group_home(&self.groups_root, Path::new(&existing.home_path))?;
        }
        if deleted {
            self.emit_group_changed(group_id);
        }
        Ok(deleted)
    }

    async fn upsert_membership(
        &self,
        group_id: &str,
        bot_id: &str,
        role: GroupMemberRole,
    ) -> BotResult<GroupMembershipV2Record> {
        let group = GroupSpaceV2Db::get_by_id(&self.pool, group_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("group_space_v2 `{group_id}`")))?;
        let bot = BotDb::get_by_id(&self.pool, bot_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("bot `{bot_id}`")))?;
        if bot.status == BotStatus::Archived {
            let already_member = GroupMembershipV2Db::list_by_group(&self.pool, &group.id)
                .await?
                .iter()
                .any(|m| m.bot_id == bot_id);
            if !already_member {
                return Err(BotError::InvalidInput(format!(
                    "bot `{bot_id}` is archived and cannot be added to a group"
                )));
            }
        }

        let record = GroupMembershipV2Db::upsert(
            &self.pool,
            UpsertGroupMembershipV2Row {
                id: Uuid::new_v4().to_string(),
                group_id: group.id.clone(),
                bot_id: bot_id.to_string(),
                role,
            },
        )
        .await?;

        let memberships = GroupMembershipV2Db::list_by_group(&self.pool, &group.id).await?;
        let manifest = Self::build_manifest(&group, &memberships);
        sync_group_manifest(&self.groups_root, Path::new(&group.home_path), &manifest)?;

        self.emit_group_changed(&group.id);
        Ok(record)
    }

    async fn remove_membership(&self, group_id: &str, bot_id: &str) -> BotResult<bool> {
        let group = GroupSpaceV2Db::get_by_id(&self.pool, group_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("group_space_v2 `{group_id}`")))?;

        let removed = GroupMembershipV2Db::delete(&self.pool, &group.id, bot_id).await?;
        if removed {
            let mut memberships = GroupMembershipV2Db::list_by_group(&self.pool, &group.id).await?;
            let needs_primary = matches!(
                group.governance_mode,
                GroupGovernanceMode::LeadCoordinated | GroupGovernanceMode::SupervisorLed
            ) && !memberships.is_empty()
                && !memberships
                    .iter()
                    .any(|m| matches!(m.role, GroupMemberRole::Lead | GroupMemberRole::Supervisor));
            if needs_primary {
                let promoted_role = match group.governance_mode {
                    GroupGovernanceMode::SupervisorLed => GroupMemberRole::Supervisor,
                    _ => GroupMemberRole::Lead,
                };
                let mut candidate_bot_id = memberships[0].bot_id.clone();
                for member in &memberships {
                    if let Some(bot) = BotDb::get_by_id(&self.pool, &member.bot_id).await?
                        && bot.status == BotStatus::Active
                    {
                        candidate_bot_id = member.bot_id.clone();
                        break;
                    }
                }
                GroupMembershipV2Db::upsert(
                    &self.pool,
                    UpsertGroupMembershipV2Row {
                        id: Uuid::new_v4().to_string(),
                        group_id: group.id.clone(),
                        bot_id: candidate_bot_id,
                        role: promoted_role,
                    },
                )
                .await?;
                memberships = GroupMembershipV2Db::list_by_group(&self.pool, &group.id).await?;
            }
            let manifest = Self::build_manifest(&group, &memberships);
            sync_group_manifest(&self.groups_root, Path::new(&group.home_path), &manifest)?;
            self.emit_group_changed(&group.id);
        }
        Ok(removed)
    }

    async fn list_group_items(
        &self,
        group_id: &str,
        status: Option<BotItemStatus>,
    ) -> BotResult<Vec<BotItemRecord>> {
        if GroupSpaceV2Db::get_by_id(&self.pool, group_id)
            .await?
            .is_none()
        {
            return Err(BotError::NotFound(format!("group_space_v2 `{group_id}`")));
        }
        Ok(BotItemDb::list_by_group(&self.pool, group_id, status).await?)
    }
}
