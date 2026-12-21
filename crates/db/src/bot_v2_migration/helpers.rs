use super::*;

pub(super) fn resolve_member_primary_conversation_id(
    member_id: &str,
    thread_members: &[LegacyThreadMemberRow],
    threads_by_id: &HashMap<String, String>,
    space_members: &[LegacySpaceMemberRow],
    agent_members_by_space: &HashMap<String, Vec<&LegacySpaceMemberRow>>,
) -> Option<String> {
    let direct_thread_id = format!("direct:{member_id}");

    // 1. Prefer active direct thread membership.
    if let Some(tm) = thread_members.iter().find(|tm| {
        tm.member_id == member_id
            && tm.status == "active"
            && (tm.thread_id == direct_thread_id
                || threads_by_id
                    .get(&tm.thread_id)
                    .is_some_and(|kind| kind == "direct"))
    }) {
        return Some(tm.conversation_id.clone());
    }

    // 2. Fallback to any direct thread membership regardless of status.
    if let Some(tm) = thread_members.iter().find(|tm| {
        tm.member_id == member_id
            && (tm.thread_id == direct_thread_id
                || threads_by_id
                    .get(&tm.thread_id)
                    .is_some_and(|kind| kind == "direct"))
    }) {
        return Some(tm.conversation_id.clone());
    }

    // 3. Direct / unassigned space seat in collaboration_space_members.
    if let Some(cid) = space_members
        .iter()
        .filter(|s| {
            s.kind == "agent" && s.member_id == member_id && is_direct_space_id(&s.space_id)
        })
        .find_map(|s| s.conversation_id.clone())
    {
        return Some(cid);
    }

    // 4. Single-agent non-group space seat.
    if let Some(cid) = space_members
        .iter()
        .filter(|s| {
            s.kind == "agent"
                && s.member_id == member_id
                && agent_members_by_space
                    .get(&s.space_id)
                    .is_some_and(|list| list.len() == 1)
        })
        .find_map(|s| s.conversation_id.clone())
    {
        return Some(cid);
    }

    // 5. Any conversation attached to this member.
    thread_members
        .iter()
        .find(|tm| tm.member_id == member_id)
        .map(|tm| tm.conversation_id.clone())
        .or_else(|| {
            space_members
                .iter()
                .filter(|s| s.kind == "agent" && s.member_id == member_id)
                .find_map(|s| s.conversation_id.clone())
        })
}

pub(super) fn take_chars(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

pub(super) fn normalize_legacy_avatar_json(raw: Option<String>) -> Option<String> {
    let trimmed = normalize_non_empty(raw)?;
    let parsed: Value = serde_json::from_str(&trimmed).ok()?;
    let obj = parsed.as_object()?;
    let has_color = obj.get("color").and_then(Value::as_str).is_some();
    let has_shape = obj.get("shape").and_then(Value::as_str).is_some();
    let has_expression = obj.get("expression").and_then(Value::as_str).is_some();
    if has_color && has_shape && has_expression {
        Some(trimmed)
    } else {
        None
    }
}

pub(super) fn group_role_rank(role: GroupMemberRole) -> u8 {
    match role {
        GroupMemberRole::Supervisor => 3,
        GroupMemberRole::Lead => 2,
        GroupMemberRole::Member => 1,
    }
}

pub(super) async fn transfer_bot_references_before_delete(
    pool: &SqlitePool,
    dup_bot_id: &str,
    canonical_bot_id: &str,
) -> Result<(), BotV2DbError> {
    if table_exists(pool, "group_memberships_v2").await? {
        let dup_memberships = GroupMembershipV2Db::list_by_bot(pool, dup_bot_id).await?;
        for mem in dup_memberships {
            let existing_canonical = GroupMembershipV2Db::list_by_group(pool, &mem.group_id)
                .await?
                .into_iter()
                .find(|m| m.bot_id == canonical_bot_id);
            if let Some(existing) = existing_canonical {
                if group_role_rank(mem.role) > group_role_rank(existing.role) {
                    let _ = GroupMembershipV2Db::upsert(
                        pool,
                        UpsertGroupMembershipV2Row {
                            id: existing.id,
                            group_id: existing.group_id,
                            bot_id: existing.bot_id,
                            role: mem.role,
                        },
                    )
                    .await?;
                }
                let _ = GroupMembershipV2Db::delete(pool, &mem.group_id, dup_bot_id).await?;
            } else {
                sqlx::query("UPDATE group_memberships_v2 SET bot_id = ? WHERE id = ?")
                    .bind(canonical_bot_id)
                    .bind(&mem.id)
                    .execute(pool)
                    .await?;
            }
        }
    }

    if table_exists(pool, "bot_items").await? {
        sqlx::query("UPDATE bot_items SET bot_id = ? WHERE bot_id = ?")
            .bind(canonical_bot_id)
            .bind(dup_bot_id)
            .execute(pool)
            .await?;
    }

    if table_exists(pool, "bot_worker_runs").await? {
        sqlx::query("UPDATE bot_worker_runs SET bot_id = ? WHERE bot_id = ?")
            .bind(canonical_bot_id)
            .bind(dup_bot_id)
            .execute(pool)
            .await?;
    }

    if table_exists(pool, "memory_tidy_runs").await? {
        sqlx::query("UPDATE memory_tidy_runs SET bot_id = ? WHERE bot_id = ?")
            .bind(canonical_bot_id)
            .bind(dup_bot_id)
            .execute(pool)
            .await?;
    }

    if table_exists(pool, "bot_connector_bindings").await? {
        let rows = sqlx::query(
            "SELECT id, binding_id FROM bot_connector_bindings
             WHERE owner_kind = 'bot' AND owner_id = ?",
        )
        .bind(dup_bot_id)
        .fetch_all(pool)
        .await?;
        for row in rows {
            let id: String = row.try_get("id")?;
            let binding_id: String = row.try_get("binding_id")?;
            let conflict: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM bot_connector_bindings
                 WHERE owner_kind = 'bot' AND owner_id = ? AND binding_id = ?
                 LIMIT 1",
            )
            .bind(canonical_bot_id)
            .bind(&binding_id)
            .fetch_optional(pool)
            .await?;
            if conflict.is_some() {
                sqlx::query("DELETE FROM bot_connector_bindings WHERE id = ?")
                    .bind(&id)
                    .execute(pool)
                    .await?;
            } else {
                sqlx::query("UPDATE bot_connector_bindings SET owner_id = ? WHERE id = ?")
                    .bind(canonical_bot_id)
                    .bind(&id)
                    .execute(pool)
                    .await?;
            }
        }
    }

    // Re-point single-bot runtime keys in `bot_v2_migration_state` (`entity_kind = 'run'`).
    for prefix in [
        "coordinator_chat:",
        "coordinator_primary_chat:",
        "worker_wake:",
        "connector_offers:",
    ] {
        let dup_key = format!("{prefix}{dup_bot_id}");
        let canonical_key = format!("{prefix}{canonical_bot_id}");
        if get_migration_mapping(pool, MigrationEntityKind::Run, &dup_key)
            .await?
            .is_some()
        {
            if get_migration_mapping(pool, MigrationEntityKind::Run, &canonical_key)
                .await?
                .is_none()
            {
                sqlx::query(
                    "UPDATE bot_v2_migration_state
                     SET legacy_id = ?, v2_id = ?
                     WHERE entity_kind = 'run' AND legacy_id = ?",
                )
                .bind(&canonical_key)
                .bind(canonical_bot_id)
                .bind(&dup_key)
                .execute(pool)
                .await?;
            } else {
                let _ = delete_migration_mapping(pool, MigrationEntityKind::Run, &dup_key).await?;
            }
        }
    }

    // Re-point group chat conversation keys `group_chat_conv:{group_id}:{dup_bot_id}`.
    let dup_group_suffix = format!(":{dup_bot_id}");
    let run_rows = sqlx::query(
        "SELECT legacy_id FROM bot_v2_migration_state
         WHERE entity_kind = 'run' AND legacy_id LIKE 'group_chat_conv:%'",
    )
    .fetch_all(pool)
    .await?;
    for row in run_rows {
        let legacy_id: String = row.try_get("legacy_id")?;
        if let Some(group_prefix) = legacy_id.strip_suffix(&dup_group_suffix) {
            let canonical_key = format!("{group_prefix}:{canonical_bot_id}");
            if get_migration_mapping(pool, MigrationEntityKind::Run, &canonical_key)
                .await?
                .is_none()
            {
                sqlx::query(
                    "UPDATE bot_v2_migration_state
                     SET legacy_id = ?, v2_id = ?
                     WHERE entity_kind = 'run' AND legacy_id = ?",
                )
                .bind(&canonical_key)
                .bind(canonical_bot_id)
                .bind(&legacy_id)
                .execute(pool)
                .await?;
            } else {
                let _ =
                    delete_migration_mapping(pool, MigrationEntityKind::Run, &legacy_id).await?;
            }
        }
    }

    Ok(())
}

/// One-time idempotent repair pass for databases previously migrated before legacy seat and
/// multi-workspace supervisor deduplication landed. Merges duplicate ghost/supervisor bots into
/// their canonical Bot without losing items, worker runs, memberships, connectors, or sessions.
pub(super) async fn reconcile_legacy_bot_duplicates(
    pool: &SqlitePool,
    snapshot: &LegacyDbSnapshot,
    report: &mut DbMigrationReport,
) -> Result<(), BotV2DbError> {
    if get_migration_mapping(pool, MigrationEntityKind::Run, LEGACY_DEDUP_RECONCILED_KEY)
        .await?
        .is_some()
    {
        return Ok(());
    }

    if !table_exists(pool, "bots").await? {
        return Ok(());
    }

    for bot_snap in &snapshot.bots {
        let canonical_mapping =
            get_migration_mapping(pool, MigrationEntityKind::Bot, &bot_snap.legacy_member_id)
                .await?;
        let canonical_bot = if let Some(mapping) = &canonical_mapping {
            BotDb::get_by_id(pool, &mapping.v2_id).await?
        } else {
            BotDb::get_by_id(pool, &bot_snap.legacy_member_id).await?
        };
        let Some(canonical) = canonical_bot else {
            continue;
        };

        let mut merged_agent = canonical.default_agent_id.clone();
        let mut merged_model = canonical.default_model.clone();
        let mut merged_avatar = canonical.avatar_json.clone();
        let mut promote_supervisor = false;

        for dup_legacy_id in &bot_snap.collapsed_legacy_member_ids {
            let dup_mapping =
                get_migration_mapping(pool, MigrationEntityKind::Bot, dup_legacy_id).await?;
            let dup_v2_id = dup_mapping
                .as_ref()
                .map(|m| m.v2_id.clone())
                .unwrap_or_else(|| dup_legacy_id.clone());

            if dup_v2_id != canonical.id
                && let Some(dup_bot) = BotDb::get_by_id(pool, &dup_v2_id).await?
            {
                transfer_bot_references_before_delete(pool, &dup_bot.id, &canonical.id).await?;

                if dup_bot.is_supervisor == Some(true) {
                    promote_supervisor = true;
                }
                if merged_agent.is_none() {
                    merged_agent = dup_bot.default_agent_id.clone();
                }
                if merged_model.is_none() {
                    merged_model = dup_bot.default_model.clone();
                }
                if merged_avatar.is_none() {
                    merged_avatar = dup_bot.avatar_json.clone();
                }

                // Rewrite any migration rows previously pointing at the deleted duplicate bot.
                let collapsed_meta = json!({
                    "collapsedInto": canonical.id,
                    "reason": "legacy_dedup_v1",
                })
                .to_string();
                sqlx::query(
                    "UPDATE bot_v2_migration_state
                     SET v2_id = ?, primary_conversation_id = NULL, metadata_json = ?
                     WHERE entity_kind = 'bot' AND v2_id = ?",
                )
                .bind(&canonical.id)
                .bind(&collapsed_meta)
                .bind(&dup_bot.id)
                .execute(pool)
                .await?;

                if dup_bot.home_path != canonical.home_path {
                    report
                        .merged_bot_homes
                        .push((dup_bot.home_path.clone(), canonical.home_path.clone()));
                }

                let _ = BotDb::delete(pool, &dup_bot.id).await?;
                report.deduplicated_bots += 1;
            }

            upsert_collapsed_bot_migration_mapping(
                pool,
                dup_legacy_id,
                &canonical.id,
                "legacy_dedup_v1",
            )
            .await?;
        }

        if merged_agent.is_none() {
            merged_agent = bot_snap.agent_id.clone();
        }
        if merged_model.is_none() {
            merged_model = bot_snap.model.clone();
        }
        if merged_avatar.is_none() {
            merged_avatar = bot_snap.avatar_json.clone();
        }
        if bot_snap.is_supervisor && canonical.is_supervisor != Some(true) {
            let another_supervisor_exists: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM bots WHERE is_supervisor = 1 AND id != ? LIMIT 1",
            )
            .bind(&canonical.id)
            .fetch_optional(pool)
            .await?;
            if another_supervisor_exists.is_none() {
                promote_supervisor = true;
            }
        }

        let agent_changed = merged_agent != canonical.default_agent_id;
        let model_changed = merged_model != canonical.default_model;
        let avatar_changed = merged_avatar != canonical.avatar_json;
        let supervisor_changed = promote_supervisor && canonical.is_supervisor != Some(true);

        if agent_changed || model_changed || avatar_changed || supervisor_changed {
            let _ = BotDb::update(
                pool,
                &canonical.id,
                UpdateBotRow {
                    name: None,
                    default_agent_id: agent_changed.then_some(merged_agent),
                    default_model: model_changed.then_some(merged_model),
                    avatar_json: avatar_changed.then_some(merged_avatar),
                    is_supervisor: supervisor_changed.then_some(true),
                    status: None,
                },
            )
            .await?;
        }
    }

    upsert_migration_mapping(
        pool,
        MigrationEntityKind::Run,
        LEGACY_DEDUP_RECONCILED_KEY,
        "completed",
        None,
        &json!({
            "deduplicatedBots": report.deduplicated_bots,
            "mergedBotHomes": report.merged_bot_homes.len(),
        }),
    )
    .await?;

    Ok(())
}

/// Persists the `MIGRATION_RUN_MARKER_KEY = "completed"` marker in `bot_v2_migration_state`.
///
/// Callers performing multi-phase migration (DB + filesystem + Vault) should invoke this only
/// after all phases complete so failed runs are never falsely marked completed.
pub async fn mark_migration_run_completed(
    pool: &SqlitePool,
    metadata: &Value,
) -> Result<(), BotV2DbError> {
    ensure_migration_state_table(pool).await?;
    upsert_migration_mapping(
        pool,
        MigrationEntityKind::Run,
        MIGRATION_RUN_MARKER_KEY,
        "completed",
        None,
        metadata,
    )
    .await
}

/// Idempotently migrates legacy direct Bots and multi-member GroupSpaces in SQLite into
/// `bots`, `group_spaces_v2`, and `group_memberships_v2` without mutating `conversation_events`.
///
/// When `dry_run` is `true`, no tables or rows are created or modified.
pub async fn migrate_legacy_db(
    pool: &SqlitePool,
    bots_root: &Path,
    groups_root: &Path,
    dry_run: bool,
) -> Result<DbMigrationReport, BotV2DbError> {
    migrate_legacy_db_with_options(pool, bots_root, groups_root, dry_run, !dry_run).await
}

/// Same as [`migrate_legacy_db`], allowing multi-phase callers to defer writing the
/// `MIGRATION_RUN_MARKER_KEY = "completed"` marker until filesystem and Vault migration succeed.
pub async fn migrate_legacy_db_with_options(
    pool: &SqlitePool,
    bots_root: &Path,
    groups_root: &Path,
    dry_run: bool,
    write_completion_marker: bool,
) -> Result<DbMigrationReport, BotV2DbError> {
    if !dry_run {
        ensure_bot_v2_schema(pool).await?;
        ensure_migration_state_table(pool).await?;
    }

    let snapshot = scan_legacy_snapshot(pool).await?;
    let has_bots_table = table_exists(pool, "bots").await?;
    let has_groups_table = table_exists(pool, "group_spaces_v2").await?;
    let has_memberships_table = table_exists(pool, "group_memberships_v2").await?;

    let mut report = DbMigrationReport {
        dry_run,
        warnings: snapshot.warnings.clone(),
        ..Default::default()
    };

    if !dry_run && has_bots_table {
        reconcile_legacy_bot_duplicates(pool, &snapshot, &mut report).await?;
    }

    let mut used_bot_slugs: HashSet<String> = if has_bots_table {
        sqlx::query_scalar::<_, String>("SELECT slug FROM bots")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let mut has_existing_supervisor = if has_bots_table {
        sqlx::query_scalar::<_, i64>("SELECT 1 FROM bots WHERE is_supervisor = 1 LIMIT 1")
            .fetch_optional(pool)
            .await?
            .is_some()
    } else {
        false
    };

    let mut used_group_slugs: HashSet<String> = if has_groups_table {
        sqlx::query_scalar::<_, String>("SELECT slug FROM group_spaces_v2")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    } else {
        HashSet::new()
    };

    let mut legacy_to_v2_bot_id: HashMap<String, String> = HashMap::new();

    for bot_snap in &snapshot.bots {
        let existing_mapping =
            get_migration_mapping(pool, MigrationEntityKind::Bot, &bot_snap.legacy_member_id)
                .await?;

        let existing_bot = if let Some(mapping) = &existing_mapping {
            if has_bots_table {
                BotDb::get_by_id(pool, &mapping.v2_id).await?
            } else {
                None
            }
        } else if has_bots_table {
            BotDb::get_by_id(pool, &bot_snap.legacy_member_id).await?
        } else {
            None
        };

        if let Some(existing) = existing_bot {
            if !dry_run && existing_mapping.is_none() {
                upsert_migration_mapping(
                    pool,
                    MigrationEntityKind::Bot,
                    &bot_snap.legacy_member_id,
                    &existing.id,
                    bot_snap.primary_conversation_id.as_deref(),
                    &json!({ "legacyDirectSpaceIds": bot_snap.legacy_direct_space_ids }),
                )
                .await?;
            }
            if !dry_run {
                for alias_id in &bot_snap.collapsed_legacy_member_ids {
                    upsert_collapsed_bot_migration_mapping(
                        pool,
                        alias_id,
                        &existing.id,
                        "legacy_alias",
                    )
                    .await?;
                }
            }
            let preserved_cid = existing_mapping
                .and_then(|m| m.primary_conversation_id)
                .or_else(|| bot_snap.primary_conversation_id.clone());
            if preserved_cid.is_some() {
                report.preserved_conversation_links += 1;
            }
            legacy_to_v2_bot_id.insert(bot_snap.legacy_member_id.clone(), existing.id.clone());
            for alias_id in &bot_snap.collapsed_legacy_member_ids {
                legacy_to_v2_bot_id.insert(alias_id.clone(), existing.id.clone());
            }
            report.skipped_bots += 1;
            report.bot_mappings.push(MigratedBotRecord {
                legacy_member_id: bot_snap.legacy_member_id.clone(),
                bot: existing,
                primary_conversation_id: preserved_cid,
                persona_prompt: bot_snap.persona_prompt.clone(),
                legacy_direct_space_ids: bot_snap.legacy_direct_space_ids.clone(),
                newly_migrated: false,
            });
            continue;
        }

        // If a migration mapping already exists for this legacy bot but the v2 bot row
        // is gone, the user intentionally deleted it after migration — never resurrect it.
        if existing_mapping.is_some() {
            report.skipped_bots += 1;
            continue;
        }

        let slug = allocate_unique_slug(&bot_snap.name, "bot", &mut used_bot_slugs);
        let v2_id = bot_snap.legacy_member_id.clone();
        let home_path = bots_root
            .join(crate::models::bot_v2::bot_home_dir_name(&v2_id))
            .to_string_lossy()
            .into_owned();
        let should_mark_supervisor = bot_snap.is_supervisor && !has_existing_supervisor;

        let bot_record = if dry_run {
            let now = now_rfc3339();
            BotRecord {
                id: v2_id.clone(),
                slug,
                name: bot_snap.name.clone(),
                home_path,
                default_agent_id: bot_snap.agent_id.clone(),
                default_model: bot_snap.model.clone(),
                avatar_json: bot_snap.avatar_json.clone(),
                is_supervisor: Some(should_mark_supervisor),
                status: BotStatus::Active,
                created_at: now.clone(),
                updated_at: now,
                last_message_preview: None,
                last_message_at: None,
            }
        } else {
            let inserted = BotDb::insert(
                pool,
                NewBotRow {
                    id: v2_id.clone(),
                    slug,
                    name: bot_snap.name.clone(),
                    home_path,
                    default_agent_id: bot_snap.agent_id.clone(),
                    default_model: bot_snap.model.clone(),
                    avatar_json: bot_snap.avatar_json.clone(),
                    is_supervisor: should_mark_supervisor,
                    status: BotStatus::Active,
                },
            )
            .await?;
            if should_mark_supervisor {
                has_existing_supervisor = true;
            }
            upsert_migration_mapping(
                pool,
                MigrationEntityKind::Bot,
                &bot_snap.legacy_member_id,
                &inserted.id,
                bot_snap.primary_conversation_id.as_deref(),
                &json!({ "legacyDirectSpaceIds": bot_snap.legacy_direct_space_ids }),
            )
            .await?;
            for alias_id in &bot_snap.collapsed_legacy_member_ids {
                upsert_collapsed_bot_migration_mapping(
                    pool,
                    alias_id,
                    &inserted.id,
                    "legacy_alias",
                )
                .await?;
            }
            inserted
        };

        if bot_snap.primary_conversation_id.is_some() {
            report.preserved_conversation_links += 1;
        }
        legacy_to_v2_bot_id.insert(bot_snap.legacy_member_id.clone(), bot_record.id.clone());
        for alias_id in &bot_snap.collapsed_legacy_member_ids {
            legacy_to_v2_bot_id.insert(alias_id.clone(), bot_record.id.clone());
        }
        report.migrated_bots += 1;
        report.bot_mappings.push(MigratedBotRecord {
            legacy_member_id: bot_snap.legacy_member_id.clone(),
            bot: bot_record,
            primary_conversation_id: bot_snap.primary_conversation_id.clone(),
            persona_prompt: bot_snap.persona_prompt.clone(),
            legacy_direct_space_ids: bot_snap.legacy_direct_space_ids.clone(),
            newly_migrated: true,
        });
    }

    for group_snap in &snapshot.groups {
        let existing_mapping = get_migration_mapping(
            pool,
            MigrationEntityKind::Group,
            &group_snap.legacy_space_id,
        )
        .await?;

        let existing_group = if let Some(mapping) = &existing_mapping {
            if has_groups_table {
                GroupSpaceV2Db::get_by_id(pool, &mapping.v2_id).await?
            } else {
                None
            }
        } else if has_groups_table {
            GroupSpaceV2Db::get_by_id(pool, &group_snap.legacy_space_id).await?
        } else {
            None
        };

        // If a migration mapping already exists for this legacy group but the v2 group row
        // is gone, the user intentionally deleted it after migration — never resurrect it.
        if existing_group.is_none() && existing_mapping.is_some() {
            report.skipped_groups += 1;
            continue;
        }

        let member_conversations_meta: HashMap<String, String> = group_snap
            .members
            .iter()
            .filter_map(|m| {
                let bot_id = legacy_to_v2_bot_id.get(&m.legacy_member_id)?;
                let cid = m.conversation_id.as_ref()?;
                Some((bot_id.clone(), cid.clone()))
            })
            .collect();

        let (group_record, newly_migrated) = if let Some(existing) = existing_group {
            if !dry_run && existing_mapping.is_none() {
                upsert_migration_mapping(
                    pool,
                    MigrationEntityKind::Group,
                    &group_snap.legacy_space_id,
                    &existing.id,
                    group_snap.primary_conversation_id.as_deref(),
                    &json!({
                        "legacyWorkspaceId": group_snap.workspace_id,
                        "memberConversationIds": member_conversations_meta,
                    }),
                )
                .await?;
            }
            report.skipped_groups += 1;
            (existing, false)
        } else {
            let slug = allocate_unique_slug(&group_snap.name, "group", &mut used_group_slugs);
            let home_path = groups_root.join(&slug).to_string_lossy().into_owned();
            let v2_id = group_snap.legacy_space_id.clone();

            let created = if dry_run {
                let now = now_rfc3339();
                GroupSpaceV2Record {
                    id: v2_id,
                    slug,
                    name: group_snap.name.clone(),
                    home_path,
                    governance_mode: group_snap.governance_mode,
                    tag_hue: None,
                    status: BotStatus::Active,
                    created_at: now.clone(),
                    updated_at: now,
                    last_message_preview: None,
                    last_message_at: None,
                }
            } else {
                let inserted = GroupSpaceV2Db::insert(
                    pool,
                    NewGroupSpaceV2Row {
                        id: v2_id,
                        slug,
                        name: group_snap.name.clone(),
                        home_path,
                        governance_mode: group_snap.governance_mode,
                        tag_hue: None,
                        status: BotStatus::Active,
                    },
                )
                .await?;
                upsert_migration_mapping(
                    pool,
                    MigrationEntityKind::Group,
                    &group_snap.legacy_space_id,
                    &inserted.id,
                    group_snap.primary_conversation_id.as_deref(),
                    &json!({
                        "legacyWorkspaceId": group_snap.workspace_id,
                        "memberConversationIds": member_conversations_meta,
                    }),
                )
                .await?;
                inserted
            };
            report.migrated_groups += 1;
            (created, true)
        };

        let existing_memberships_vec = if has_memberships_table {
            GroupMembershipV2Db::list_by_group(pool, &group_record.id).await?
        } else {
            Vec::new()
        };
        let existing_memberships: HashMap<String, GroupMembershipV2Record> =
            existing_memberships_vec
                .iter()
                .map(|m| (m.bot_id.clone(), m.clone()))
                .collect();

        let should_backfill_memberships =
            newly_migrated || (existing_mapping.is_none() && !snapshot.already_completed);

        let memberships = if should_backfill_memberships {
            let mut migrated = Vec::with_capacity(group_snap.members.len());
            for member in &group_snap.members {
                let Some(v2_bot_id) = legacy_to_v2_bot_id.get(&member.legacy_member_id) else {
                    report.warnings.push(format!(
                        "group `{}` member `{}` could not be resolved to a v2 bot",
                        group_snap.legacy_space_id, member.legacy_member_id
                    ));
                    continue;
                };

                if let Some(existing_mem) = existing_memberships.get(v2_bot_id) {
                    migrated.push(existing_mem.clone());
                    continue;
                }

                let membership_id = deterministic_membership_id(&group_record.id, v2_bot_id);
                let record = if dry_run {
                    let now = now_rfc3339();
                    GroupMembershipV2Record {
                        id: membership_id,
                        group_id: group_record.id.clone(),
                        bot_id: v2_bot_id.clone(),
                        role: member.role,
                        created_at: now.clone(),
                        updated_at: now,
                    }
                } else {
                    GroupMembershipV2Db::upsert(
                        pool,
                        UpsertGroupMembershipV2Row {
                            id: membership_id,
                            group_id: group_record.id.clone(),
                            bot_id: v2_bot_id.clone(),
                            role: member.role,
                        },
                    )
                    .await?
                };
                report.migrated_memberships += 1;
                migrated.push(record);
            }
            migrated
        } else {
            existing_memberships_vec
        };

        let preserved_cid = existing_mapping
            .and_then(|m| m.primary_conversation_id)
            .or_else(|| group_snap.primary_conversation_id.clone());
        if preserved_cid.is_some() {
            report.preserved_conversation_links += 1;
        }

        report.group_mappings.push(MigratedGroupRecord {
            legacy_space_id: group_snap.legacy_space_id.clone(),
            group: group_record,
            primary_conversation_id: preserved_cid,
            memberships,
            newly_migrated,
        });
    }

    super::group_chat::migrate_legacy_group_chat_history(
        pool,
        &snapshot,
        &legacy_to_v2_bot_id,
        &mut report,
        dry_run,
    )
    .await?;

    report.already_migrated = snapshot.already_completed
        && report.migrated_bots == 0
        && report.migrated_groups == 0
        && report.migrated_memberships == 0
        && report.deduplicated_bots == 0
        && report.migrated_group_chat_messages == 0
        && report.migrated_group_member_conversations == 0;

    if !dry_run && write_completion_marker {
        mark_migration_run_completed(
            pool,
            &json!({
                "totalBots": report.bot_mappings.len(),
                "totalGroups": report.group_mappings.len(),
                "lastRunMigratedBots": report.migrated_bots,
                "lastRunDeduplicatedBots": report.deduplicated_bots,
                "lastRunMigratedGroups": report.migrated_groups,
                "lastRunMigratedGroupChatMessages": report.migrated_group_chat_messages,
                "lastRunMigratedGroupMemberConversations": report.migrated_group_member_conversations,
                "preservedConversationLinks": report.preserved_conversation_links,
            }),
        )
        .await?;
    }

    Ok(report)
}
