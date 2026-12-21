use std::str::FromStr;

use api_types::bot_v2::{BotStatus, GroupGovernanceMode};
use serde_json::json;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use uuid::Uuid;

use crate::{
    bot_v2_migration::{
        MigrationEntityKind, ensure_migration_state_table, get_migration_mapping,
        mark_migration_run_completed, migrate_legacy_db, upsert_migration_mapping,
    },
    models::bot_v2::{
        BotDb, GroupChatMessageV2Db, GroupChatSessionV2Db, GroupSpaceV2Db, NewBotRow,
        NewGroupChatSessionV2Row, NewGroupSpaceV2Row, ensure_bot_v2_schema,
    },
};

async fn memory_pool() -> sqlx::SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory sqlite pool");
    crate::run_migrations(&pool)
        .await
        .expect("run full migrations");
    pool
}

async fn seed_session_with_events(pool: &sqlx::SqlitePool, session_id: Uuid, message: &str) {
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
async fn migrates_legacy_group_chat_messages_and_member_conversations_idempotently() {
    let pool = memory_pool().await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let bots_root = tmp.path().join("bots");
    let groups_root = tmp.path().join("groups");

    let conv_dm_master = Uuid::new_v4();
    let conv_dm_reviewer = Uuid::new_v4();
    let conv_grp_master = Uuid::new_v4();
    let conv_grp_reviewer = Uuid::new_v4();

    seed_session_with_events(&pool, conv_dm_master, "DM Master").await;
    seed_session_with_events(&pool, conv_dm_reviewer, "DM Reviewer").await;
    seed_session_with_events(&pool, conv_grp_master, "Group Master").await;
    seed_session_with_events(&pool, conv_grp_reviewer, "Group Reviewer").await;

    sqlx::query(
        "INSERT INTO collaboration_members
            (id, name, avatar, role_id, agent, model, mode_id, config_values, persona_prompt, is_supervisor, created_at)
         VALUES
            ('mem-master', 'Master', NULL, NULL, 'claude_code', 'claude-sonnet-4-5', NULL, NULL, NULL, 1, '2026-11-20T00:00:00Z'),
            ('mem-reviewer', 'Reviewer', NULL, NULL, 'codex', 'gpt-5', NULL, NULL, NULL, 0, '2026-11-20T00:00:01Z')",
    )
    .execute(&pool)
    .await
    .expect("insert members");

    sqlx::query(
        "INSERT INTO collaboration_spaces
            (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
         VALUES
            ('direct:mem-master', 'ws-1', 'Master', ?, NULL, '2026-11-20T00:00:00Z'),
            ('direct:mem-reviewer', 'ws-1', 'Reviewer', ?, NULL, '2026-11-20T00:00:01Z'),
            ('space-release', 'ws-1', 'Release Squad', ?, 'mem-master', '2026-11-28T09:00:00Z')",
    )
    .bind(conv_dm_master.to_string())
    .bind(conv_dm_reviewer.to_string())
    .bind(conv_grp_master.to_string())
    .execute(&pool)
    .await
    .expect("insert spaces");

    sqlx::query(
        "INSERT INTO collaboration_space_members
            (space_id, member_id, nickname, kind, conversation_id, visible_to_agents)
         VALUES
            ('direct:mem-master', 'mem-master', 'Master', 'agent', ?, 1),
            ('direct:mem-reviewer', 'mem-reviewer', 'Reviewer', 'agent', ?, 1),
            ('space-release', 'mem-master', 'Master', 'agent', ?, 1),
            ('space-release', 'mem-reviewer', 'Reviewer', 'agent', ?, 1)",
    )
    .bind(conv_dm_master.to_string())
    .bind(conv_dm_reviewer.to_string())
    .bind(conv_grp_master.to_string())
    .bind(conv_grp_reviewer.to_string())
    .execute(&pool)
    .await
    .expect("insert space members");

    let legacy_messages = vec![
        (
            "msg-1",
            1i64,
            json!({
                "id": "msg-1",
                "sender": "system",
                "content": "Group created",
                "spaceEvent": { "kind": "created" },
                "published": "2026-11-28T09:00:00Z"
            })
            .to_string(),
            "2026-11-28 09:00:00",
            "system",
            None::<&str>,
        ),
        (
            "msg-2",
            2,
            json!({
                "id": "msg-2",
                "sender": "Master",
                "content": "Welcome to Release Squad!",
                "conversation_id": conv_grp_master.to_string(),
                "published": "2026-11-28T09:05:00Z"
            })
            .to_string(),
            "2026-11-28 09:05:00",
            "agent",
            None,
        ),
        (
            "msg-3",
            3,
            json!({
                "id": "msg-3",
                "sender": "Person",
                "content": "Let's review the 0.6.0 checklist.",
            })
            .to_string(),
            "2026-11-28 10:00:00",
            "user",
            None,
        ),
        (
            "msg-4",
            4,
            json!({
                "id": "msg-4",
                "sender": "Master",
                "content": "[PASS] I'll kick off the verification.",
                "reply_to": "msg-3",
                "conversation_id": conv_grp_master.to_string(),
                "published": "2026-11-28T10:00:10Z"
            })
            .to_string(),
            "2026-11-28 10:00:10",
            "agent",
            Some("msg-3"),
        ),
        (
            "msg-5",
            5,
            json!({
                "id": "msg-5",
                "sender": "Reviewer",
                "content": "`[PASS]`",
                "reply_to": "msg-4",
                "conversation_id": conv_grp_reviewer.to_string(),
                "published": "2026-11-28T10:00:15Z"
            })
            .to_string(),
            "2026-11-28 10:00:15",
            "agent",
            Some("msg-3"),
        ),
        (
            "msg-6",
            6,
            json!({
                "id": "msg-6",
                "sender": "Reviewer",
                "content": "All diffs look solid.",
                "reply_to": "msg-4",
                "published": "2026-11-28T10:00:20Z"
            })
            .to_string(),
            "2026-11-28 10:00:20",
            "agent",
            Some("msg-3"),
        ),
        (
            "msg-7",
            7,
            json!({
                "id": "msg-7",
                "sender": "Old Analyst",
                "content": "Metrics baseline archived.",
                "reply_to": "msg-3",
                "published": "2026-11-28T10:00:30Z"
            })
            .to_string(),
            "2026-11-28 10:00:30",
            "agent",
            Some("msg-3"),
        ),
    ];

    for (id, seq, env, created_at, origin, root_id) in legacy_messages {
        sqlx::query(
            "INSERT INTO collaboration_space_messages
                (id, space_id, seq, envelope_json, created_at, origin, root_id)
             VALUES (?, 'space-release', ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(seq)
        .bind(env)
        .bind(created_at)
        .bind(origin)
        .bind(root_id)
        .execute(&pool)
        .await
        .expect("insert legacy space message");
    }

    let dry = migrate_legacy_db(&pool, &bots_root, &groups_root, true)
        .await
        .expect("dry run");
    assert_eq!(dry.migrated_group_chat_messages, 2);
    assert_eq!(dry.migrated_group_member_conversations, 2);
    assert!(
        GroupChatMessageV2Db::list_by_group(&pool, "space-release", None)
            .await
            .unwrap_or_default()
            .is_empty()
    );

    let live = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("live migration");
    assert!(!live.already_migrated);
    assert_eq!(live.migrated_group_chat_messages, 2);
    assert_eq!(live.migrated_group_member_conversations, 2);

    let msgs = GroupChatMessageV2Db::list_by_group_session(
        &pool,
        "space-release",
        "primary-placeholder",
        true,
        None,
    )
    .await
    .expect("list migrated primary group messages");
    assert_eq!(msgs.len(), 2);

    assert!(msgs[0].is_internal_event);
    assert_eq!(msgs[0].content, "");
    assert_eq!(msgs[0].created_at, "2026-11-28T09:05:00.000Z");
    assert_eq!(msgs[0].dispatched_turns.len(), 1);
    assert_eq!(msgs[0].dispatched_turns[0].bot_id, "mem-master");
    assert_eq!(
        msgs[0].dispatched_turns[0].fallback_content.as_deref(),
        Some("Welcome to Release Squad!")
    );

    assert!(!msgs[1].is_internal_event);
    assert_eq!(msgs[1].sender_name.as_deref(), Some("You"));
    assert_eq!(msgs[1].content, "Let's review the 0.6.0 checklist.");
    assert_eq!(msgs[1].created_at, "2026-11-28T10:00:00.000Z");
    assert_eq!(msgs[1].dispatched_turns.len(), 3);
    assert_eq!(msgs[1].dispatched_turns[0].bot_id, "mem-master");
    assert_eq!(
        msgs[1].dispatched_turns[0].fallback_content.as_deref(),
        Some("I'll kick off the verification.")
    );
    assert_eq!(msgs[1].dispatched_turns[1].bot_id, "mem-reviewer");
    assert_eq!(
        msgs[1].dispatched_turns[1].fallback_content.as_deref(),
        Some("All diffs look solid.")
    );
    assert!(
        msgs[1].dispatched_turns[2]
            .bot_id
            .starts_with("legacy-member:")
    );
    assert_eq!(
        msgs[1].dispatched_turns[2].fallback_sender_name.as_deref(),
        Some("Old Analyst")
    );
    assert_eq!(
        msgs[1].dispatched_turns[2].fallback_content.as_deref(),
        Some("Metrics baseline archived.")
    );

    let master_conv = get_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        "group_chat_conv:space-release:mem-master",
    )
    .await
    .expect("master group conv lookup")
    .expect("master group conv seeded");
    assert_eq!(
        master_conv.primary_conversation_id.as_deref(),
        Some(conv_grp_master.to_string().as_str())
    );
    let reviewer_conv = get_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        "group_chat_conv:space-release:mem-reviewer",
    )
    .await
    .expect("reviewer group conv lookup")
    .expect("reviewer group conv seeded");
    assert_eq!(
        reviewer_conv.primary_conversation_id.as_deref(),
        Some(conv_grp_reviewer.to_string().as_str())
    );

    let legacy_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM collaboration_space_messages WHERE space_id = 'space-release'",
    )
    .fetch_one(&pool)
    .await
    .expect("count legacy rows");
    assert_eq!(legacy_count, 7);

    let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("rerun migration");
    assert!(rerun.already_migrated);
    assert_eq!(rerun.migrated_group_chat_messages, 0);
    assert_eq!(rerun.migrated_group_member_conversations, 0);
    assert_eq!(
        GroupChatMessageV2Db::list_by_group(&pool, "space-release", None)
            .await
            .expect("list after rerun")
            .len(),
        2
    );
}

#[tokio::test]
async fn backfills_legacy_group_chat_on_already_migrated_db_preserving_new_messages_and_active_sessions()
 {
    let pool = memory_pool().await;
    let tmp = tempfile::tempdir().expect("tempdir");
    let bots_root = tmp.path().join("bots");
    let groups_root = tmp.path().join("groups");

    let conv_dm_master = Uuid::new_v4();
    let conv_dm_shared = Uuid::new_v4();
    let conv_grp_master_old = Uuid::new_v4();
    let conv_grp_master_new = Uuid::new_v4();
    let conv_grp_reviewer_old = Uuid::new_v4();

    for (cid, label) in [
        (conv_dm_master, "DM Master"),
        (conv_dm_shared, "DM Shared"),
        (conv_grp_master_old, "Old Group Master"),
        (conv_grp_master_new, "New Group Master"),
        (conv_grp_reviewer_old, "Old Group Reviewer"),
    ] {
        seed_session_with_events(&pool, cid, label).await;
    }

    sqlx::query(
        "INSERT INTO collaboration_members
            (id, name, avatar, role_id, agent, model, mode_id, config_values, persona_prompt, is_supervisor, created_at)
         VALUES
            ('mem-master', 'Master', NULL, NULL, 'claude_code', 'claude-sonnet-4-5', NULL, NULL, NULL, 1, '2026-11-20T00:00:00Z'),
            ('mem-reviewer', 'Reviewer', NULL, NULL, 'codex', 'gpt-5', NULL, NULL, NULL, 0, '2026-11-20T00:00:01Z'),
            ('mem-shared', 'SharedDM', NULL, NULL, 'codex', 'gpt-5', NULL, NULL, NULL, 0, '2026-11-20T00:00:02Z')",
    )
    .execute(&pool)
    .await
    .expect("insert members");

    sqlx::query(
        "INSERT INTO collaboration_spaces
            (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
         VALUES
            ('direct:mem-master', 'ws-1', 'Master', ?, NULL, '2026-11-20T00:00:00Z'),
            ('direct:mem-shared', 'ws-1', 'SharedDM', ?, NULL, '2026-11-20T00:00:02Z'),
            ('space-prod', 'ws-1', 'Prod Team', ?, 'mem-master', '2026-11-28T00:00:00Z'),
            ('space-deleted', 'ws-1', 'Deleted Team', ?, 'mem-master', '2026-11-29T00:00:00Z')",
    )
    .bind(conv_dm_master.to_string())
    .bind(conv_dm_shared.to_string())
    .bind(conv_grp_master_old.to_string())
    .bind(conv_grp_master_old.to_string())
    .execute(&pool)
    .await
    .expect("insert spaces");

    sqlx::query(
        "INSERT INTO collaboration_space_members
            (space_id, member_id, nickname, kind, conversation_id, visible_to_agents)
         VALUES
            ('direct:mem-master', 'mem-master', 'Master', 'agent', ?, 1),
            ('direct:mem-shared', 'mem-shared', 'SharedDM', 'agent', ?, 1),
            ('space-prod', 'mem-master', 'Master', 'agent', ?, 1),
            ('space-prod', 'mem-reviewer', 'Reviewer', 'agent', ?, 1),
            ('space-prod', 'mem-shared', 'SharedDM', 'agent', ?, 1),
            ('space-deleted', 'mem-master', 'Master', 'agent', ?, 1),
            ('space-deleted', 'mem-reviewer', 'Reviewer', 'agent', ?, 1)",
    )
    .bind(conv_dm_master.to_string())
    .bind(conv_dm_shared.to_string())
    .bind(conv_grp_master_old.to_string())
    .bind(conv_grp_reviewer_old.to_string())
    .bind(conv_dm_shared.to_string())
    .bind(conv_grp_master_old.to_string())
    .bind(conv_grp_reviewer_old.to_string())
    .execute(&pool)
    .await
    .expect("insert space members");

    for (space_id, id, seq, sender, content, ts, origin, root_id) in [
        (
            "space-prod",
            "old-1",
            1i64,
            "Person",
            "Old message from Dec 14",
            "2026-12-14 10:00:00",
            "user",
            None::<&str>,
        ),
        (
            "space-prod",
            "old-2",
            2,
            "Master",
            "Old reply from Dec 14",
            "2026-12-14 10:00:10",
            "agent",
            Some("old-1"),
        ),
        (
            "space-deleted",
            "del-1",
            1,
            "Person",
            "Message in deleted group",
            "2026-12-14 11:00:00",
            "user",
            None,
        ),
    ] {
        sqlx::query(
            "INSERT INTO collaboration_space_messages
                (id, space_id, seq, envelope_json, created_at, origin, root_id)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(space_id)
        .bind(seq)
        .bind(json!({ "id": id, "sender": sender, "content": content }).to_string())
        .bind(ts)
        .bind(origin)
        .bind(root_id)
        .execute(&pool)
        .await
        .expect("insert legacy message");
    }

    ensure_bot_v2_schema(&pool).await.expect("schema");
    ensure_migration_state_table(&pool)
        .await
        .expect("state table");
    for (id, name, dm_cid, is_sup) in [
        (
            "mem-master",
            "Master",
            Some(conv_dm_master.to_string()),
            true,
        ),
        ("mem-reviewer", "Reviewer", None, false),
        (
            "mem-shared",
            "SharedDM",
            Some(conv_dm_shared.to_string()),
            false,
        ),
    ] {
        BotDb::insert(
            &pool,
            NewBotRow {
                id: id.to_string(),
                slug: name.to_lowercase(),
                name: name.to_string(),
                home_path: bots_root.join(id).to_string_lossy().into_owned(),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: is_sup,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("seed bot");
        upsert_migration_mapping(
            &pool,
            MigrationEntityKind::Bot,
            id,
            id,
            dm_cid.as_deref(),
            &json!({}),
        )
        .await
        .expect("seed bot mapping");
    }

    GroupSpaceV2Db::insert(
        &pool,
        NewGroupSpaceV2Row {
            id: "space-prod".to_string(),
            slug: "prod-team".to_string(),
            name: "Prod Team".to_string(),
            home_path: groups_root.join("prod-team").to_string_lossy().into_owned(),
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: None,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("seed prod group");
    upsert_migration_mapping(
        &pool,
        MigrationEntityKind::Group,
        "space-prod",
        "space-prod",
        None,
        &json!({}),
    )
    .await
    .expect("seed prod group mapping");
    upsert_migration_mapping(
        &pool,
        MigrationEntityKind::Group,
        "space-deleted",
        "space-deleted",
        None,
        &json!({}),
    )
    .await
    .expect("seed deleted group mapping");

    let primary_session = GroupChatSessionV2Db::insert(
        &pool,
        NewGroupChatSessionV2Row {
            id: "sess-prod-primary".to_string(),
            group_id: "space-prod".to_string(),
            name: None,
            is_primary: true,
        },
    )
    .await
    .expect("insert primary group session");

    sqlx::query(
        "INSERT INTO group_chat_messages_v2
            (id, group_id, session_id, sender_name, content, routed_bot_ids_json, dispatched_turns_json, created_at)
         VALUES ('new-msg-today', 'space-prod', ?, 'You', 'New message from Dec 19', '[\"mem-master\"]', '[]', '2026-12-19T10:41:00.000Z')",
    )
    .bind(&primary_session.id)
    .execute(&pool)
    .await
    .expect("insert post-migration message");

    upsert_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        "group_chat_conv:space-prod:mem-master",
        "mem-master",
        Some(&conv_grp_master_new.to_string()),
        &json!({ "kind": "bot_group_chat" }),
    )
    .await
    .expect("seed active post-migration group conv");

    mark_migration_run_completed(&pool, &json!({ "totalBots": 3, "totalGroups": 1 }))
        .await
        .expect("mark cutover done");

    let repaired = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("backfill legacy group chat");
    assert!(!repaired.already_migrated);
    assert_eq!(repaired.migrated_group_chat_messages, 1);
    assert_eq!(repaired.migrated_group_member_conversations, 1);

    let msgs = GroupChatMessageV2Db::list_by_group_session(
        &pool,
        "space-prod",
        &primary_session.id,
        true,
        None,
    )
    .await
    .expect("list primary session messages");
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].content, "Old message from Dec 14");
    assert_eq!(msgs[0].created_at, "2026-12-14T10:00:00.000Z");
    assert_eq!(msgs[0].dispatched_turns.len(), 1);
    assert_eq!(
        msgs[0].dispatched_turns[0].fallback_content.as_deref(),
        Some("Old reply from Dec 14")
    );
    assert_eq!(msgs[1].id, "new-msg-today");
    assert_eq!(msgs[1].content, "New message from Dec 19");

    let master_conv = get_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        "group_chat_conv:space-prod:mem-master",
    )
    .await
    .expect("master conv")
    .expect("master conv present");
    assert_eq!(
        master_conv.primary_conversation_id.as_deref(),
        Some(conv_grp_master_new.to_string().as_str())
    );

    let reviewer_conv = get_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        "group_chat_conv:space-prod:mem-reviewer",
    )
    .await
    .expect("reviewer conv")
    .expect("reviewer conv seeded");
    assert_eq!(
        reviewer_conv.primary_conversation_id.as_deref(),
        Some(conv_grp_reviewer_old.to_string().as_str())
    );

    assert!(
        get_migration_mapping(
            &pool,
            MigrationEntityKind::Run,
            "group_chat_conv:space-prod:mem-shared",
        )
        .await
        .expect("shared conv")
        .is_none()
    );

    assert!(
        GroupSpaceV2Db::get_by_id(&pool, "space-deleted")
            .await
            .expect("deleted group lookup")
            .is_none()
    );
    assert!(
        GroupChatMessageV2Db::list_by_group(&pool, "space-deleted", None)
            .await
            .expect("deleted group msgs")
            .is_empty()
    );

    let rerun = migrate_legacy_db(&pool, &bots_root, &groups_root, false)
        .await
        .expect("rerun after backfill");
    assert!(rerun.already_migrated);
    assert_eq!(rerun.migrated_group_chat_messages, 0);
    assert_eq!(rerun.migrated_group_member_conversations, 0);
}
