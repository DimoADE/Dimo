use std::str::FromStr;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use uuid::Uuid;

use super::*;

async fn memory_pool(run_full_migrations: bool) -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory sqlite pool");
    if run_full_migrations {
        crate::run_migrations(&pool)
            .await
            .expect("run full migrations");
    } else {
        ensure_bot_v2_schema(&pool)
            .await
            .expect("ensure bot v2 schema");
    }
    pool
}

async fn seed_session_with_events(pool: &SqlitePool, session_id: Uuid, message: &str) {
    let workspace_id = Uuid::new_v4();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(pool)
        .await
        .expect("disable fk for mock session seed");
    sqlx::query(
        "INSERT INTO sessions (id, workspace_id, created_at, updated_at)
         VALUES (?, ?, '2026-10-01 00:00:00', '2026-10-01 00:00:00')",
    )
    .bind(session_id)
    .bind(workspace_id)
    .execute(pool)
    .await
    .expect("insert session");
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(pool)
        .await
        .expect("re-enable fk");

    sqlx::query(
        "INSERT INTO conversation_events
            (id, conversation_id, sequence, source, event_kind, normalized_json, created_at)
         VALUES (?, ?, 1, 'user', 'user_message', ?, '2026-10-01 00:00:01')",
    )
    .bind(Uuid::new_v4())
    .bind(session_id)
    .bind(json!({ "text": message }).to_string())
    .execute(pool)
    .await
    .expect("insert conversation event");
}

#[tokio::test]
async fn fresh_db_without_legacy_tables_is_clean_noop() {
    let pool = memory_pool(false).await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let bots_root = tmp.path().join("bots");
    let groups_root = tmp.path().join("groups");

    let dry = migrate_legacy_db(&pool, &bots_root, &groups_root, true)
        .await
        .expect("dry run");
    assert!(dry.dry_run);
    assert_eq!(dry.migrated_bots, 0);
    assert_eq!(dry.migrated_groups, 0);
    assert!(!dry.already_migrated);

    let first = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("first live run");
    assert!(!first.dry_run);
    assert_eq!(first.migrated_bots, 0);
    assert_eq!(first.migrated_groups, 0);
    assert!(!first.already_migrated);

    let second = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("second live run");
    assert!(second.already_migrated);
    assert_eq!(second.migrated_bots, 0);
    assert_eq!(second.migrated_groups, 0);
}

#[tokio::test]
async fn migrates_legacy_bots_groups_and_preserves_conversation_events_idempotently() {
    let pool = memory_pool(true).await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let bots_root = tmp.path().join("bots");
    let groups_root = tmp.path().join("groups");

    let conv_master = Uuid::new_v4();
    let conv_reviewer = Uuid::new_v4();
    let conv_group_master = Uuid::new_v4();
    let conv_group_reviewer = Uuid::new_v4();

    seed_session_with_events(&pool, conv_master, "Hello Master Bot").await;
    seed_session_with_events(&pool, conv_reviewer, "Review PR #42").await;
    seed_session_with_events(&pool, conv_group_master, "Release kickoff").await;
    seed_session_with_events(&pool, conv_group_reviewer, "Checklist verified").await;

    // Legacy collaboration_members
    sqlx::query(
        "INSERT INTO collaboration_members
            (id, name, avatar, role_id, agent, model, mode_id, config_values, persona_prompt, is_supervisor, created_at)
         VALUES
            ('mem-master', 'Master Ops', NULL, NULL, 'claude_code', 'claude-sonnet-4-5', NULL, NULL, 'Coordinate releases safely.', 1, '2026-10-01T00:00:00Z'),
            ('mem-reviewer', 'Code Reviewer', NULL, NULL, 'codex', 'gpt-5', NULL, NULL, 'Audit diffs for regressions.', 0, '2026-10-02T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("insert legacy members");

    // Direct threads preserving primary conversation IDs
    sqlx::query(
        "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at)
         VALUES
            ('direct:mem-master', 'direct', 'Master Ops', 'ws-1', '2026-10-01T00:00:00Z'),
            ('direct:mem-reviewer', 'direct', 'Code Reviewer', 'ws-1', '2026-10-02T00:00:00Z'),
            ('space-release-squad', 'group', 'Release Squad', 'ws-1', '2026-10-03T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("insert legacy threads");

    sqlx::query(
        "INSERT INTO collaboration_thread_members
            (thread_id, member_id, conversation_id, status, joined_at)
         VALUES
            ('direct:mem-master', 'mem-master', ?, 'active', '2026-10-01T00:00:00Z'),
            ('direct:mem-reviewer', 'mem-reviewer', ?, 'active', '2026-10-02T00:00:00Z'),
            ('space-release-squad', 'mem-master', ?, 'active', '2026-10-03T00:00:00Z'),
            ('space-release-squad', 'mem-reviewer', ?, 'active', '2026-10-03T00:00:00Z')",
    )
    .bind(conv_master.to_string())
    .bind(conv_reviewer.to_string())
    .bind(conv_group_master.to_string())
    .bind(conv_group_reviewer.to_string())
    .execute(&pool)
    .await
    .expect("insert thread members");

    // Legacy spaces: one direct/unassigned space + one multi-member group space
    sqlx::query(
        "INSERT INTO collaboration_spaces
            (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
         VALUES
            ('unassigned:ws-1', 'ws-1', 'Direct', ?, NULL, '2026-10-01T00:00:00Z'),
            ('space-release-squad', 'ws-1', 'Release Squad', ?, 'mem-reviewer', '2026-10-03T00:00:00Z')",
    )
    .bind(conv_master.to_string())
    .bind(conv_group_master.to_string())
    .execute(&pool)
    .await
    .expect("insert legacy spaces");

    sqlx::query(
        "INSERT INTO collaboration_space_members
            (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
         VALUES
            ('unassigned:ws-1', 'mem-master', ?, 'Master Ops', 'agent', 1),
            ('space-release-squad', 'mem-master', ?, 'Master Ops', 'agent', 1),
            ('space-release-squad', 'mem-reviewer', ?, 'Code Reviewer', 'agent', 1),
            ('space-release-squad', 'user-1', NULL, 'Owner', 'user', 1)",
    )
    .bind(conv_master.to_string())
    .bind(conv_group_master.to_string())
    .bind(conv_group_reviewer.to_string())
    .execute(&pool)
    .await
    .expect("insert space members");

    // 1. Dry-run must preview exact counts without mutating DB tables.
    let dry = migrate_legacy_db(&pool, &bots_root, &groups_root, true)
        .await
        .expect("dry run");
    assert!(dry.dry_run);
    assert_eq!(dry.migrated_bots, 2);
    assert_eq!(dry.migrated_groups, 1);
    assert_eq!(dry.migrated_memberships, 2);
    assert!(
        BotDb::list(&pool, None)
            .await
            .expect("list bots")
            .is_empty()
    );
    assert!(
        GroupSpaceV2Db::list(&pool, None)
            .await
            .expect("list groups")
            .is_empty()
    );

    // 2. First live migration.
    let first = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("first migration");
    assert!(!first.dry_run);
    assert!(!first.already_migrated);
    assert_eq!(first.migrated_bots, 2);
    assert_eq!(first.skipped_bots, 0);
    assert_eq!(first.migrated_groups, 1);
    assert_eq!(first.skipped_groups, 0);
    assert_eq!(first.migrated_memberships, 2);
    assert_eq!(first.preserved_conversation_links, 3);

    let bots = BotDb::list(&pool, None).await.expect("list bots");
    assert_eq!(bots.len(), 2);
    let master = BotDb::get_by_id(&pool, "mem-master")
        .await
        .expect("get master")
        .expect("master exists");
    assert_eq!(master.slug, "master-ops");
    assert_eq!(master.default_agent_id.as_deref(), Some("claude_code"));
    assert_eq!(master.default_model.as_deref(), Some("claude-sonnet-4-5"));

    let groups = GroupSpaceV2Db::list(&pool, None)
        .await
        .expect("list groups");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].id, "space-release-squad");
    assert_eq!(groups[0].slug, "release-squad");
    assert_eq!(
        groups[0].governance_mode,
        GroupGovernanceMode::SupervisorLed
    );

    let memberships = GroupMembershipV2Db::list_by_group(&pool, "space-release-squad")
        .await
        .expect("memberships");
    assert_eq!(memberships.len(), 2);
    let master_role = memberships
        .iter()
        .find(|m| m.bot_id == "mem-master")
        .expect("master member")
        .role;
    let reviewer_role = memberships
        .iter()
        .find(|m| m.bot_id == "mem-reviewer")
        .expect("reviewer member")
        .role;
    assert_eq!(master_role, GroupMemberRole::Supervisor);
    assert_eq!(reviewer_role, GroupMemberRole::Lead);

    // Preserved primary conversation links + zero loss of conversation_events.
    assert_eq!(
        get_migrated_primary_conversation_id(&pool, MigrationEntityKind::Bot, "mem-master")
            .await
            .expect("master cid")
            .as_deref(),
        Some(conv_master.to_string().as_str())
    );
    assert_eq!(
        get_migrated_primary_conversation_id(&pool, MigrationEntityKind::Bot, "mem-reviewer")
            .await
            .expect("reviewer cid")
            .as_deref(),
        Some(conv_reviewer.to_string().as_str())
    );
    assert_eq!(
        get_migrated_primary_conversation_id(
            &pool,
            MigrationEntityKind::Group,
            "space-release-squad"
        )
        .await
        .expect("group cid")
        .as_deref(),
        Some(conv_group_master.to_string().as_str())
    );

    let event_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_events")
        .fetch_one(&pool)
        .await
        .expect("event count");
    assert_eq!(event_count, 4, "zero conversation_events may be lost");

    // 3. Repeated runs must be strictly idempotent with zero duplicates.
    for _ in 0..3 {
        let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
            .await
            .expect("idempotent rerun");
        assert!(rerun.already_migrated);
        assert_eq!(rerun.migrated_bots, 0);
        assert_eq!(rerun.skipped_bots, 2);
        assert_eq!(rerun.migrated_groups, 0);
        assert_eq!(rerun.skipped_groups, 1);
        assert_eq!(rerun.migrated_memberships, 0);
    }

    assert_eq!(BotDb::list(&pool, None).await.expect("bots").len(), 2);
    assert_eq!(
        GroupSpaceV2Db::list(&pool, None)
            .await
            .expect("groups")
            .len(),
        1
    );
    assert_eq!(
        GroupMembershipV2Db::list_by_group(&pool, "space-release-squad")
            .await
            .expect("memberships")
            .len(),
        2
    );
    let event_count_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversation_events")
        .fetch_one(&pool)
        .await
        .expect("event count after reruns");
    assert_eq!(event_count_after, 4);
}

#[tokio::test]
async fn legacy_space_members_only_without_members_table_still_migrates_cleanly() {
    let pool = memory_pool(false).await;
    let tmp = tempfile::tempdir().expect("tempdir");

    // Minimal pre-identity legacy schema without collaboration_members / collaboration_threads.
    sqlx::query(
        "CREATE TABLE collaboration_spaces (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            name TEXT NOT NULL,
            created_by_conversation_id TEXT,
            created_at TEXT NOT NULL
        );
        CREATE TABLE collaboration_space_members (
            space_id TEXT NOT NULL,
            member_id TEXT NOT NULL,
            conversation_id TEXT,
            nickname TEXT NOT NULL,
            kind TEXT NOT NULL,
            visible_to_agents INTEGER NOT NULL
        );",
    )
    .execute(&pool)
    .await
    .expect("create minimal legacy tables");

    sqlx::query(
        "INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, created_at)
         VALUES ('direct_alpha', 'ws-1', 'Alpha Direct', 'conv-alpha', '2026-09-01T00:00:00Z'),
                ('space-team', 'ws-1', 'Team Room', 'conv-team', '2026-09-02T00:00:00Z');
         INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
         VALUES ('direct_alpha', 'alpha', 'conv-alpha', 'Alpha', 'agent', 1),
                ('space-team', 'alpha', 'conv-alpha-team', 'Alpha', 'agent', 1),
                ('space-team', 'beta', 'conv-beta-team', 'Beta', 'agent', 1);",
    )
    .execute(&pool)
    .await
    .expect("seed minimal legacy rows");

    let report = migrate_legacy_db(
        &pool,
        &tmp.path().join("bots"),
        &tmp.path().join("groups"),
        false,
    )
    .await
    .expect("migrate minimal legacy schema");
    assert_eq!(report.migrated_bots, 2);
    assert_eq!(report.migrated_groups, 1);
    assert_eq!(report.migrated_memberships, 2);

    let rerun = migrate_legacy_db(
        &pool,
        &tmp.path().join("bots"),
        &tmp.path().join("groups"),
        false,
    )
    .await
    .expect("rerun minimal legacy schema");
    assert!(rerun.already_migrated);
    assert_eq!(rerun.migrated_bots, 0);
    assert_eq!(rerun.migrated_groups, 0);
    assert_eq!(rerun.skipped_bots, 2);
    assert_eq!(rerun.skipped_groups, 1);
}

#[tokio::test]
async fn handles_multibyte_utf8_ids_without_panicking() {
    let pool = memory_pool(false).await;
    let tmp = tempfile::tempdir().expect("tempdir");

    sqlx::query(
        "CREATE TABLE collaboration_members (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL
        );
        CREATE TABLE collaboration_spaces (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            name TEXT NOT NULL,
            created_by_conversation_id TEXT,
            created_at TEXT NOT NULL
        );
        CREATE TABLE collaboration_space_members (
            space_id TEXT NOT NULL,
            member_id TEXT NOT NULL,
            conversation_id TEXT,
            nickname TEXT NOT NULL,
            kind TEXT NOT NULL,
            visible_to_agents INTEGER NOT NULL DEFAULT 1
        );
        INSERT INTO collaboration_members (id, name) VALUES ('中文成员甲乙丙丁戊', '');
        INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, created_at)
        VALUES ('中文空间甲乙丙丁戊', 'ws-utf8', '', 'conv-utf8', '2026-09-01T00:00:00Z');
        INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
        VALUES ('中文空间甲乙丙丁戊', '中文成员甲乙丙丁戊', 'conv-m1', '', 'agent', 1),
               ('中文空间甲乙丙丁戊', '日本語メンバー一二三四', 'conv-m2', '', 'agent', 1);",
    )
    .execute(&pool)
    .await
    .expect("seed utf8 legacy rows");

    let report = migrate_legacy_db(
        &pool,
        &tmp.path().join("bots"),
        &tmp.path().join("groups"),
        false,
    )
    .await
    .expect("migrate multibyte utf8 ids without panic");
    assert_eq!(report.migrated_bots, 2);
    assert_eq!(report.migrated_groups, 1);
    assert!(
        report
            .bot_mappings
            .iter()
            .any(|b| b.bot.name == "Bot 中文成员甲乙丙丁")
    );
    assert_eq!(
        report.group_mappings[0].group.name,
        "Group 中文空间甲乙丙丁"
    );
}

#[tokio::test]
async fn deleted_migrated_bot_and_removed_membership_are_not_resurrected_on_rerun() {
    let pool = memory_pool(false).await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let bots_root = tmp.path().join("bots");
    let groups_root = tmp.path().join("groups");

    sqlx::query(
        "CREATE TABLE collaboration_spaces (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            name TEXT NOT NULL,
            created_by_conversation_id TEXT,
            created_at TEXT NOT NULL
        );
        CREATE TABLE collaboration_space_members (
            space_id TEXT NOT NULL,
            member_id TEXT NOT NULL,
            conversation_id TEXT,
            nickname TEXT NOT NULL,
            kind TEXT NOT NULL,
            visible_to_agents INTEGER NOT NULL
        );
        INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, created_at)
        VALUES ('direct_alpha', 'ws-1', 'Alpha Direct', 'conv-alpha', '2026-09-01T00:00:00Z'),
               ('space-team', 'ws-1', 'Team Room', 'conv-team', '2026-09-02T00:00:00Z');
        INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
        VALUES ('direct_alpha', 'alpha', 'conv-alpha', 'Alpha', 'agent', 1),
               ('space-team', 'alpha', 'conv-alpha-team', 'Alpha', 'agent', 1),
               ('space-team', 'beta', 'conv-beta-team', 'Beta', 'agent', 1);",
    )
    .execute(&pool)
    .await
    .expect("seed legacy rows");

    let first = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("initial migration");
    assert_eq!(first.migrated_bots, 2);
    assert_eq!(first.migrated_groups, 1);
    assert_eq!(first.migrated_memberships, 2);

    // User deletes migrated bot `alpha` (which also cleans its group_memberships_v2 rows).
    assert!(BotDb::delete(&pool, "alpha").await.expect("delete alpha"));
    assert!(
        BotDb::get_by_id(&pool, "alpha")
            .await
            .expect("get alpha")
            .is_none()
    );
    let memberships_after_delete = GroupMembershipV2Db::list_by_group(&pool, "space-team")
        .await
        .expect("memberships after delete");
    assert_eq!(memberships_after_delete.len(), 1);
    assert_eq!(memberships_after_delete[0].bot_id, "beta");

    // User also removes `beta` from `space-team` (without deleting `beta`).
    assert!(
        GroupMembershipV2Db::delete(&pool, "space-team", "beta")
            .await
            .expect("remove beta membership")
    );

    // Subsequent server startup runs migrate_legacy_db again: neither the deleted bot
    // nor the removed membership may be resurrected.
    let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("rerun migration after deletion");
    assert!(rerun.already_migrated);
    assert_eq!(rerun.migrated_bots, 0);
    assert_eq!(rerun.migrated_groups, 0);
    assert_eq!(rerun.migrated_memberships, 0);
    assert!(
        BotDb::get_by_id(&pool, "alpha")
            .await
            .expect("alpha still deleted")
            .is_none(),
        "deleted migrated bot must not be resurrected by startup migration"
    );
    assert!(
        GroupMembershipV2Db::list_by_group(&pool, "space-team")
            .await
            .expect("memberships after rerun")
            .is_empty(),
        "removed memberships must not be re-added by startup migration"
    );
}

#[tokio::test]
async fn deduplicates_space_member_seat_uuids_and_collapses_multi_workspace_masters() {
    let pool = memory_pool(true).await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let bots_root = tmp.path().join("bots");
    let groups_root = tmp.path().join("groups");

    let conv_master_1 = Uuid::new_v4().to_string();
    let conv_master_2 = Uuid::new_v4().to_string();
    let conv_push = Uuid::new_v4().to_string();
    let conv_ui = Uuid::new_v4().to_string();
    let conv_group_master = Uuid::new_v4().to_string();
    let conv_group_push = Uuid::new_v4().to_string();

    // Two per-workspace Master supervisors + two regular Bots in `collaboration_members`.
    sqlx::query(
        "INSERT INTO collaboration_members
            (id, name, avatar, agent, model, persona_prompt, is_supervisor, created_at)
         VALUES
            ('mem-master-ws1', 'Master', '{\"color\":\"#000000\",\"shape\":\"circle\",\"expression\":\"neutral\"}', 'claude_code', NULL, 'Main supervisor', 1, '2026-11-17T08:00:00Z'),
            ('mem-master-ws2', 'Master', '{\"color\":\"#000000\",\"shape\":\"circle\",\"expression\":\"neutral\"}', 'antigravity', NULL, 'Secondary workspace supervisor', 1, '2026-11-27T03:00:00Z'),
            ('mem-push', '推送专家', '{\"color\":\"#8c8c8c\",\"shape\":\"triangle\",\"expression\":\"neutral\"}', 'antigravity', NULL, 'Daily digest', 0, '2026-11-19T13:00:00Z'),
            ('mem-ui', 'UI大师', '{\"color\":\"#0db49b\",\"shape\":\"droplet\",\"expression\":\"neutral\"}', 'antigravity', NULL, 'UI design', 0, '2026-11-30T10:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("insert collaboration_members");

    sqlx::query(
        "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at)
         VALUES
            ('direct:mem-master-ws1', 'direct', 'Master', 'ws-1', '2026-11-17T08:00:00Z'),
            ('direct:mem-master-ws2', 'direct', 'Master', 'ws-2', '2026-11-27T03:00:00Z'),
            ('direct:mem-push', 'direct', '推送专家', 'ws-1', '2026-11-19T13:00:00Z'),
            ('direct:mem-ui', 'direct', 'UI大师', 'ws-1', '2026-11-30T10:00:00Z'),
            ('group-research', 'group', '调研与复刻组', 'ws-1', '2026-11-27T13:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("insert collaboration_threads");

    sqlx::query(
        "INSERT INTO collaboration_thread_members (thread_id, member_id, conversation_id, status, joined_at)
         VALUES
            ('direct:mem-master-ws1', 'mem-master-ws1', ?, 'active', '2026-11-17T08:00:00Z'),
            ('direct:mem-master-ws2', 'mem-master-ws2', ?, 'active', '2026-11-27T03:00:00Z'),
            ('direct:mem-push', 'mem-push', ?, 'active', '2026-11-19T13:00:00Z'),
            ('direct:mem-ui', 'mem-ui', ?, 'active', '2026-11-30T10:00:00Z'),
            ('group-research', 'mem-master-ws1', ?, 'active', '2026-11-27T13:00:00Z'),
            ('group-research', 'mem-push', ?, 'active', '2026-11-27T13:00:00Z')",
    )
    .bind(&conv_master_1)
    .bind(&conv_master_2)
    .bind(&conv_push)
    .bind(&conv_ui)
    .bind(&conv_group_master)
    .bind(&conv_group_push)
    .execute(&pool)
    .await
    .expect("insert collaboration_thread_members");

    sqlx::query(
        "INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
         VALUES ('group-research', 'ws-1', '调研与复刻组', NULL, 'seat-group-master', '2026-11-27T13:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("insert collaboration_spaces");

    // Legacy per-space seat UUIDs in `collaboration_space_members` (distinct from `collaboration_members.id`,
    // sharing the exact same `conversation_id`s as `collaboration_thread_members`).
    sqlx::query(
        "INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
         VALUES
            ('unassigned:ws-1', 'seat-master-ws1', ?, 'Master', 'agent', 1),
            ('unassigned:ws-2', 'seat-master-ws2', ?, 'Master', 'agent', 1),
            ('unassigned:ws-1', 'seat-push-dm', ?, '推送专家', 'agent', 1),
            ('unassigned:ws-1', 'seat-ui-dm', ?, 'UI大师', 'agent', 1),
            ('group-research', 'seat-group-master', ?, 'Master', 'agent', 1),
            ('group-research', 'seat-group-push', ?, '推送专家', 'agent', 1)",
    )
    .bind(&conv_master_1)
    .bind(&conv_master_2)
    .bind(&conv_push)
    .bind(&conv_ui)
    .bind(&conv_group_master)
    .bind(&conv_group_push)
    .execute(&pool)
    .await
    .expect("insert collaboration_space_members");

    let report = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("fresh migration");
    assert_eq!(report.migrated_bots, 3);
    assert_eq!(report.migrated_groups, 1);
    assert_eq!(report.migrated_memberships, 2);

    let bots = BotDb::list(&pool, None).await.expect("list bots");
    assert_eq!(bots.len(), 3, "must have exactly 1 Master + 2 user bots");

    let master = BotDb::get_by_id(&pool, "mem-master-ws1")
        .await
        .expect("get master")
        .expect("canonical ws1 master chosen");
    assert_eq!(master.is_supervisor, Some(true));
    assert_eq!(master.default_agent_id.as_deref(), Some("claude_code"));
    assert!(master.avatar_json.is_some());

    let push = BotDb::get_by_id(&pool, "mem-push")
        .await
        .expect("get push")
        .expect("push exists");
    assert_eq!(push.is_supervisor, Some(false));
    assert_eq!(push.default_agent_id.as_deref(), Some("antigravity"));
    assert!(push.avatar_json.is_some());

    // Primary conversation lookup must return the DM conversation, never the group seat conversation.
    assert_eq!(
        get_migrated_primary_conversation_id(&pool, MigrationEntityKind::Bot, "mem-push")
            .await
            .expect("push primary conv")
            .as_deref(),
        Some(conv_push.as_str())
    );

    let memberships = GroupMembershipV2Db::list_by_group(&pool, "group-research")
        .await
        .expect("group memberships");
    assert_eq!(
        memberships.len(),
        2,
        "group must have 2 canonical members, not 4"
    );
    assert!(
        memberships
            .iter()
            .any(|m| m.bot_id == "mem-master-ws1" && m.role == GroupMemberRole::Supervisor)
    );
    assert!(
        memberships
            .iter()
            .any(|m| m.bot_id == "mem-push" && m.role == GroupMemberRole::Member)
    );

    let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("idempotent rerun");
    assert!(rerun.already_migrated);
    assert_eq!(rerun.migrated_bots, 0);
    assert_eq!(rerun.deduplicated_bots, 0);
    assert_eq!(
        BotDb::list(&pool, None)
            .await
            .expect("bots after rerun")
            .len(),
        3
    );
}

#[tokio::test]
async fn reconciles_already_migrated_duplicate_bots_without_losing_references() {
    let pool = memory_pool(true).await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let bots_root = tmp.path().join("bots");
    let groups_root = tmp.path().join("groups");

    let conv_master_1 = Uuid::new_v4().to_string();
    let conv_master_2 = Uuid::new_v4().to_string();
    let conv_push = Uuid::new_v4().to_string();
    let conv_group_master = Uuid::new_v4().to_string();
    let conv_group_push = Uuid::new_v4().to_string();
    let conv_v2_coord = Uuid::new_v4().to_string();

    // Seed legacy tables matching a real v1 multi-workspace DB.
    sqlx::query(
        "INSERT INTO collaboration_members (id, name, avatar, agent, is_supervisor, created_at)
         VALUES
            ('mem-master-ws1', 'Master', '{\"color\":\"#000000\",\"shape\":\"circle\",\"expression\":\"neutral\"}', 'claude_code', 1, '2026-11-17T08:00:00Z'),
            ('mem-master-ws2', 'Master', '{\"color\":\"#000000\",\"shape\":\"circle\",\"expression\":\"neutral\"}', 'antigravity', 1, '2026-11-27T03:00:00Z'),
            ('mem-push', '推送专家', '{\"color\":\"#8c8c8c\",\"shape\":\"triangle\",\"expression\":\"neutral\"}', 'antigravity', 0, '2026-11-19T13:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("seed members");

    sqlx::query(
        "INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at)
         VALUES
            ('direct:mem-master-ws1', 'direct', 'Master', 'ws-1', '2026-11-17T08:00:00Z'),
            ('direct:mem-master-ws2', 'direct', 'Master', 'ws-2', '2026-11-27T03:00:00Z'),
            ('direct:mem-push', 'direct', '推送专家', 'ws-1', '2026-11-19T13:00:00Z'),
            ('group-research', 'group', '调研与复刻组', 'ws-1', '2026-11-27T13:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("seed threads");

    sqlx::query(
        "INSERT INTO collaboration_thread_members (thread_id, member_id, conversation_id, status, joined_at)
         VALUES
            ('direct:mem-master-ws1', 'mem-master-ws1', ?, 'active', '2026-11-17T08:00:00Z'),
            ('direct:mem-master-ws2', 'mem-master-ws2', ?, 'active', '2026-11-27T03:00:00Z'),
            ('direct:mem-push', 'mem-push', ?, 'active', '2026-11-19T13:00:00Z'),
            ('group-research', 'mem-master-ws1', ?, 'active', '2026-11-27T13:00:00Z'),
            ('group-research', 'mem-push', ?, 'active', '2026-11-27T13:00:00Z')",
    )
    .bind(&conv_master_1)
    .bind(&conv_master_2)
    .bind(&conv_push)
    .bind(&conv_group_master)
    .bind(&conv_group_push)
    .execute(&pool)
    .await
    .expect("seed thread members");

    sqlx::query(
        "INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
         VALUES ('group-research', 'ws-1', '调研与复刻组', NULL, 'seat-group-master', '2026-11-27T13:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("seed spaces");

    sqlx::query(
        "INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
         VALUES
            ('unassigned:ws-2', 'seat-master-ws2', ?, 'Master', 'agent', 1),
            ('unassigned:ws-1', 'seat-push-dm', ?, '推送专家', 'agent', 1),
            ('group-research', 'seat-group-master', ?, 'Master', 'agent', 1),
            ('group-research', 'seat-group-push', ?, '推送专家', 'agent', 1)",
    )
    .bind(&conv_master_2)
    .bind(&conv_push)
    .bind(&conv_group_master)
    .bind(&conv_group_push)
    .execute(&pool)
    .await
    .expect("seed space members");

    // Simulate the buggy pre-fix migration output: 6 duplicate rows in `bots`, ghost seat
    // `seat-master-ws2` marked as supervisor, 4 duplicate rows in `group_memberships_v2`,
    // plus user data (bot_items + coordinator_chat) attached to a duplicate ghost bot.
    ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");
    ensure_migration_state_table(&pool)
        .await
        .expect("migration state");

    for (id, slug, name, agent, is_sup) in [
        (
            "mem-master-ws1",
            "master",
            "Master",
            Some("claude_code"),
            false,
        ),
        (
            "mem-master-ws2",
            "master-2",
            "Master",
            Some("antigravity"),
            false,
        ),
        ("seat-master-ws2", "master-3", "Master", None, true),
        ("seat-group-master", "master-4", "Master", None, false),
        ("mem-push", "bot", "推送专家", Some("antigravity"), false),
        ("seat-push-dm", "bot-2", "推送专家", None, false),
        ("seat-group-push", "bot-3", "推送专家", None, false),
    ] {
        BotDb::insert(
            &pool,
            NewBotRow {
                id: id.to_string(),
                slug: slug.to_string(),
                name: name.to_string(),
                home_path: bots_root.join(id).to_string_lossy().into_owned(),
                default_agent_id: agent.map(str::to_string),
                default_model: None,
                avatar_json: None,
                is_supervisor: is_sup,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("insert pre-existing bot");
    }

    for (legacy_id, cid) in [
        ("mem-master-ws1", &conv_master_1),
        ("mem-master-ws2", &conv_master_2),
        ("seat-master-ws2", &conv_master_2),
        ("seat-group-master", &conv_group_master),
        ("mem-push", &conv_push),
        ("seat-push-dm", &conv_push),
        ("seat-group-push", &conv_group_push),
    ] {
        upsert_migration_mapping(
            &pool,
            MigrationEntityKind::Bot,
            legacy_id,
            legacy_id,
            Some(cid),
            &json!({}),
        )
        .await
        .expect("seed bot mapping");
    }

    // Attach a V2 item & coordinator chat to the duplicate ghost bot `seat-push-dm`.
    sqlx::query(
        "INSERT INTO bot_items (id, bot_id, title, summary)
         VALUES ('item-from-dup', 'seat-push-dm', 'Follow up', 'Saved on ghost bot')",
    )
    .execute(&pool)
    .await
    .expect("seed bot_items on dup");
    upsert_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        "coordinator_chat:seat-push-dm",
        "seat-push-dm",
        Some(&conv_v2_coord),
        &json!({}),
    )
    .await
    .expect("seed coordinator_chat on dup");

    GroupSpaceV2Db::insert(
        &pool,
        NewGroupSpaceV2Row {
            id: "group-research".to_string(),
            slug: "group".to_string(),
            name: "调研与复刻组".to_string(),
            home_path: groups_root.join("group").to_string_lossy().into_owned(),
            governance_mode: GroupGovernanceMode::SupervisorLed,
            tag_hue: None,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("seed group");
    for (bot_id, role) in [
        ("mem-master-ws1", GroupMemberRole::Supervisor),
        ("seat-group-master", GroupMemberRole::Lead),
        ("mem-push", GroupMemberRole::Member),
        ("seat-group-push", GroupMemberRole::Member),
    ] {
        GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: deterministic_membership_id("group-research", bot_id),
                group_id: "group-research".to_string(),
                bot_id: bot_id.to_string(),
                role,
            },
        )
        .await
        .expect("seed group membership");
    }
    mark_migration_run_completed(&pool, &json!({"totalBots": 7}))
        .await
        .expect("mark legacy cutover already done");

    // Running migration on the already-upgraded DB must self-heal cleanly.
    let repaired = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("reconcile duplicates");
    assert!(!repaired.already_migrated);
    assert_eq!(repaired.deduplicated_bots, 5);
    assert_eq!(repaired.merged_bot_homes.len(), 5);

    let bots = BotDb::list(&pool, None).await.expect("list bots");
    assert_eq!(
        bots.len(),
        2,
        "only canonical Master and 推送专家 should remain"
    );

    let master = BotDb::get_by_id(&pool, "mem-master-ws1")
        .await
        .expect("get master")
        .expect("canonical master");
    assert_eq!(
        master.is_supervisor,
        Some(true),
        "supervisor flag must transfer from deleted ghost master seat"
    );
    assert!(
        master.avatar_json.is_some(),
        "avatar_json must be backfilled"
    );

    let push = BotDb::get_by_id(&pool, "mem-push")
        .await
        .expect("get push")
        .expect("canonical push");
    assert!(push.avatar_json.is_some());

    // User item and coordinator chat from the ghost bot must survive on the canonical bot.
    let item_bot_id: String =
        sqlx::query_scalar("SELECT bot_id FROM bot_items WHERE id = 'item-from-dup'")
            .fetch_one(&pool)
            .await
            .expect("item still exists");
    assert_eq!(item_bot_id, "mem-push");
    let transferred_coord =
        get_migration_mapping(&pool, MigrationEntityKind::Run, "coordinator_chat:mem-push")
            .await
            .expect("coord lookup")
            .expect("coord transferred");
    assert_eq!(
        transferred_coord.primary_conversation_id.as_deref(),
        Some(conv_v2_coord.as_str())
    );

    let memberships = GroupMembershipV2Db::list_by_group(&pool, "group-research")
        .await
        .expect("memberships after repair");
    assert_eq!(memberships.len(), 2);
    assert!(
        memberships
            .iter()
            .any(|m| m.bot_id == "mem-master-ws1" && m.role == GroupMemberRole::Supervisor)
    );
    assert!(
        memberships
            .iter()
            .any(|m| m.bot_id == "mem-push" && m.role == GroupMemberRole::Member)
    );

    // Subsequent startup must be a clean no-op.
    let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("rerun after repair");
    assert!(rerun.already_migrated);
    assert_eq!(rerun.deduplicated_bots, 0);
    assert_eq!(BotDb::list(&pool, None).await.expect("bots").len(), 2);
}
