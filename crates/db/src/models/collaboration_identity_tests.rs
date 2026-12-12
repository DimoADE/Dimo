use std::str::FromStr;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::*;

#[test]
fn extra_direct_thread_ids_parse_member_and_stay_direct() {
    let member = "1529ccd9-27d7-5bae-b407-bc58c3624e54";
    let session = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let extra = extra_direct_thread_id(member, session);
    assert_eq!(extra, format!("direct:{member}/{session}"));
    assert!(extra.starts_with(DIRECT_PREFIX));
    assert_eq!(parse_direct_member_id(&extra), Some(member));
    assert_eq!(
        parse_direct_member_id(&direct_thread_id(member)),
        Some(member)
    );
    assert!(is_primary_direct_thread(&direct_thread_id(member)));
    assert!(!is_primary_direct_thread(&extra));
    assert!(is_extra_direct_thread(&extra));
    assert!(!is_extra_direct_thread(&direct_thread_id(member)));
    assert!(is_pulse_thread(&format!("pulse:{member}:topic")));
    assert!(!is_pulse_thread(&extra));
    assert_eq!(parse_direct_member_id("pulse:x:y"), None);
    assert_eq!(parse_direct_member_id("direct:"), None);
}

async fn setup_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("connect memory db");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .expect("disable foreign keys");
    pool
}

async fn session(pool: &SqlitePool, id: Uuid, workspace: Uuid, name: &str) {
    sqlx::query(
        "INSERT INTO sessions (id, workspace_id, name, executor, agent_id) VALUES (?, ?, ?, 'ACP', 'codex')",
    )
    .bind(id)
    .bind(workspace)
    .bind(name)
    .execute(pool)
    .await
    .expect("insert session");
}

async fn space(pool: &SqlitePool, id: &str, workspace: Uuid) {
    sqlx::query(
        "INSERT INTO collaboration_spaces (id, workspace_id, name, created_at) VALUES (?, ?, ?, '2026-01-01T00:00:00Z')",
    )
    .bind(id)
    .bind(workspace.to_string())
    .bind(id)
    .execute(pool)
    .await
    .expect("insert space");
}

async fn seat(pool: &SqlitePool, space_id: &str, conversation: Uuid, nickname: &str) {
    sqlx::query(
        "INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents) VALUES (?, ?, ?, ?, 'agent', 1)",
    )
    .bind(space_id)
    .bind(Uuid::new_v4().to_string())
    .bind(conversation.to_string())
    .bind(nickname)
    .execute(pool)
    .await
    .expect("insert seat");
}

async fn message(pool: &SqlitePool, space_id: &str) -> String {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO collaboration_space_messages (id, space_id, seq, envelope_json, created_at) VALUES (?, ?, 1, '{}', '2026-01-01T00:00:00Z')",
    )
    .bind(&id)
    .bind(space_id)
    .execute(pool)
    .await
    .expect("insert message");
    id
}

async fn seat_conversation(pool: &SqlitePool, space_id: &str, nickname: &str) -> Uuid {
    let raw: String = sqlx::query_scalar(
        "SELECT conversation_id FROM collaboration_space_members WHERE space_id = ? AND nickname = ?",
    )
    .bind(space_id)
    .bind(nickname)
    .fetch_one(pool)
    .await
    .expect("seat");
    Uuid::parse_str(&raw).unwrap()
}

async fn count(pool: &SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn migration_keeps_earliest_space_and_forks_the_rest() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let conv = Uuid::new_v4();
    session(&pool, conv, workspace, "小A").await;
    space(&pool, "space-a", workspace).await;
    space(&pool, "space-b", workspace).await;
    let kept_message = message(&pool, "space-a").await;
    seat(&pool, "space-a", conv, "小A").await;
    seat(&pool, "space-b", conv, "小A").await;

    let report = MemberIdentityMigration::run(&pool).await.unwrap();
    assert_eq!(report.seats_bound, 2);
    assert_eq!(report.conversations_created, 1);

    let member = member_id_for_conversation(conv);
    assert_eq!(seat_conversation(&pool, "space-a", "小A").await, conv);
    let forked = seat_conversation(&pool, "space-b", "小A").await;
    assert_ne!(forked, conv);
    let binding = binding_of_conversation(&pool, forked)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(binding.member_id, member);
    assert_eq!(binding.thread_id, "space-b");
    let forked_workspace: Uuid =
        sqlx::query_scalar("SELECT workspace_id FROM sessions WHERE id = ?")
            .bind(forked)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(forked_workspace, workspace);
    // The group thread is the space, so its messages stay addressable.
    let thread = load_thread(&pool, "space-a").await.unwrap().unwrap();
    assert_eq!(thread.kind, "group");
    let space_of_message: String =
        sqlx::query_scalar("SELECT space_id FROM collaboration_space_messages WHERE id = ?")
            .bind(&kept_message)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(space_of_message, thread.id);

    // Idempotent: a second run changes nothing.
    let again = MemberIdentityMigration::run(&pool).await.unwrap();
    assert_eq!(again.conversations_created, 0);
    assert_eq!(count(&pool, "collaboration_members").await, 1);
    assert_eq!(count(&pool, "collaboration_thread_members").await, 2);
    assert_eq!(seat_conversation(&pool, "space-b", "小A").await, forked);
}

#[tokio::test]
async fn migration_turns_undecided_seats_into_direct_threads() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let conv = Uuid::new_v4();
    session(&pool, conv, workspace, "小B").await;
    sqlx::query(
        "INSERT INTO conversation_personas (conversation_id, role_id, name, agent_id, snapshotted_at) VALUES (?, 'role-1', '评审', 'codex', '2026-01-01T00:00:00Z')",
    )
    .bind(conv.to_string())
    .execute(&pool)
    .await
    .unwrap();
    let undecided = format!("{UNASSIGNED_PREFIX}{workspace}");
    seat(&pool, &undecided, conv, "小B").await;

    MemberIdentityMigration::run(&pool).await.unwrap();

    let member_id = member_id_for_conversation(conv);
    let member = load_member(&pool, &member_id).await.unwrap().unwrap();
    assert_eq!(member.role_id.as_deref(), Some("role-1"));
    assert_eq!(member.name, "评审");
    let binding = binding_of_conversation(&pool, conv).await.unwrap().unwrap();
    assert_eq!(binding.thread_id, direct_thread_id(&member_id));
    let thread = load_thread(&pool, &binding.thread_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(thread.kind, "direct");
    assert_eq!(thread.workspace_id, Some(workspace.to_string()));
    assert_eq!(seat_conversation(&pool, &undecided, "小B").await, conv);
}

#[tokio::test]
async fn resolving_a_dangling_seat_restores_its_original_conversation() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let original = Uuid::new_v4();
    session(&pool, original, workspace, "assistant").await;
    space(&pool, "space-a", workspace).await;
    let (member, thread, _) = bind_seat(&pool, "space-a", original, None).await.unwrap();
    sqlx::query("DELETE FROM sessions WHERE id = ?")
        .bind(original)
        .execute(&pool)
        .await
        .unwrap();
    let restored = resolve_session(&pool, &member, &thread).await.unwrap();
    assert_eq!(restored.conversation_id, original);
    assert!(restored.created);
    let again = resolve_session(&pool, &member, &thread).await.unwrap();
    assert!(!again.created);
}

#[tokio::test]
async fn resolve_session_creates_once_per_thread() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let conv = Uuid::new_v4();
    session(&pool, conv, workspace, "小C").await;
    space(&pool, "space-a", workspace).await;
    space(&pool, "space-b", workspace).await;
    let (member, thread, first) = bind_seat(&pool, "space-a", conv, None).await.unwrap();
    assert_eq!(thread, "space-a");
    assert_eq!(first.conversation_id, conv);
    assert!(!first.created);

    // Same member, same thread: always the same conversation.
    let same = resolve_session(&pool, &member, "space-a").await.unwrap();
    assert_eq!(same.conversation_id, conv);
    assert!(!same.created);

    // Same member, another thread: a distinct conversation, created once.
    ensure_thread_for_seat(&pool, "space-b", &member)
        .await
        .unwrap();
    let other = resolve_session(&pool, &member, "space-b").await.unwrap();
    assert!(other.created);
    assert_ne!(other.conversation_id, conv);
    assert_eq!(other.template_conversation_id, Some(conv));
    let repeat = resolve_session(&pool, &member, "space-b").await.unwrap();
    assert!(!repeat.created);
    assert_eq!(repeat.conversation_id, other.conversation_id);

    let other_name: Option<String> = sqlx::query_scalar("SELECT name FROM sessions WHERE id = ?")
        .bind(other.conversation_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(
        other_name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
    );

    let missing = resolve_session(&pool, &member, "no-such-thread").await;
    assert!(matches!(missing, Err(IdentityError::NotFound(_))));

    let map = bindings_for_workspace(&pool, workspace).await.unwrap();
    assert_eq!(map.len(), 2);
    assert_eq!(map.get(&conv).unwrap().thread_id, "space-a");
    assert_eq!(map.get(&conv).unwrap().thread_kind, "group");
    let other_binding = map.get(&other.conversation_id).unwrap();
    assert_eq!(other_binding.thread_id, "space-b");
    assert_eq!(other_binding.member_id, map.get(&conv).unwrap().member_id);
    assert_eq!(
        other_binding.thread_members,
        vec![ThreadMemberRef {
            member_id: member.clone(),
            name: other_binding.member_name.clone(),
            conversation_id: other.conversation_id.to_string(),
        }]
    );
    assert_eq!(
        other_binding.session_title(),
        format!(
            "{} → {}",
            other_binding.thread_title, other_binding.member_name
        )
    );
    let direct = WorkspaceSessionBinding {
        thread_kind: "direct".into(),
        thread_members: Vec::new(),
        ..other_binding.clone()
    };
    assert_eq!(
        direct.session_title(),
        format!("User → {}", direct.member_name)
    );
}

#[tokio::test]
async fn deleting_member_or_thread_leaves_no_orphans() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let conv = Uuid::new_v4();
    session(&pool, conv, workspace, "小D").await;
    space(&pool, "space-a", workspace).await;
    space(&pool, "space-b", workspace).await;
    seat(&pool, "space-a", conv, "小D").await;
    seat(&pool, "space-b", conv, "小D").await;
    MemberIdentityMigration::run(&pool).await.unwrap();
    // Sessions reference workspaces that this fixture does not create, so
    // enforce foreign keys only for the identity tables under test.
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&pool)
        .await
        .unwrap();
    let member = member_id_for_conversation(conv);
    for thread in ["space-a", "space-b"] {
        sqlx::query("INSERT INTO member_activity (member_id, thread_id, summary, created_at) VALUES (?, ?, 's', 'now')")
            .bind(&member).bind(thread).execute(&pool).await.unwrap();
    }
    sqlx::query("INSERT INTO member_facts (member_id, content, scope, source_thread_id, updated_at) VALUES (?, 'f', 'thread:space-a', 'space-a', 'now')")
        .bind(&member).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO member_facts (member_id, content, scope, source_thread_id, updated_at) VALUES (?, 'g', 'global', NULL, 'now')")
        .bind(&member).execute(&pool).await.unwrap();

    sqlx::query("DELETE FROM collaboration_threads WHERE id = 'space-a'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(count(&pool, "collaboration_thread_members").await, 1);
    assert_eq!(count(&pool, "member_activity").await, 1);
    assert_eq!(count(&pool, "member_facts").await, 1);

    sqlx::query("DELETE FROM collaboration_members WHERE id = ?")
        .bind(&member)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(count(&pool, "collaboration_thread_members").await, 0);
    assert_eq!(count(&pool, "member_activity").await, 0);
    assert_eq!(count(&pool, "member_facts").await, 0);

    let orphan = sqlx::query("INSERT INTO collaboration_thread_members (thread_id, member_id, conversation_id, joined_at) VALUES ('space-b', 'ghost', 'x', 'now')")
        .execute(&pool).await;
    assert!(
        orphan.is_err(),
        "binding to a missing member must be rejected"
    );
}

#[tokio::test]
async fn failed_backfill_rolls_back_everything() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let good = Uuid::new_v4();
    let bad = Uuid::new_v4();
    session(&pool, good, workspace, "好").await;
    session(&pool, bad, workspace, "坏").await;
    space(&pool, "space-a", workspace).await;
    space(&pool, "space-b", workspace).await;
    seat(&pool, "space-a", good, "好").await;
    seat(&pool, "space-a", bad, "坏").await;
    seat(&pool, "space-b", bad, "坏").await;
    // Make forking the second seat of `bad` fail half-way through.
    sqlx::query(
        "CREATE TRIGGER boom BEFORE INSERT ON sessions BEGIN SELECT RAISE(ABORT, 'boom'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(MemberIdentityMigration::run(&pool).await.is_err());
    assert_eq!(count(&pool, "collaboration_members").await, 0);
    assert_eq!(count(&pool, "collaboration_threads").await, 0);
    assert_eq!(count(&pool, "collaboration_thread_members").await, 0);
    assert_eq!(seat_conversation(&pool, "space-b", "坏").await, bad);

    sqlx::query("DROP TRIGGER boom")
        .execute(&pool)
        .await
        .unwrap();
    let report = MemberIdentityMigration::run(&pool).await.unwrap();
    assert_eq!(report.seats_bound, 3);
    assert_eq!(report.conversations_created, 1);
}

#[tokio::test]
async fn resolve_session_heals_soft_deleted_and_archived_seat_sessions() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let original = Uuid::new_v4();
    session(&pool, original, workspace, "审查员").await;
    space(&pool, "space-heal", workspace).await;
    seat(&pool, "space-heal", original, "审查员").await;
    MemberIdentityMigration::run(&pool).await.unwrap();
    let member = member_id_for_conversation(original);

    // 1. Soft-delete the seat's session row -> resolve_session must heal with a live session.
    sqlx::query("UPDATE sessions SET deleted_at = datetime('now') WHERE id = ?")
        .bind(original)
        .execute(&pool)
        .await
        .unwrap();
    let healed_after_delete = resolve_session(&pool, &member, "space-heal")
        .await
        .expect("heal soft-deleted seat");
    assert!(healed_after_delete.created);
    assert_ne!(healed_after_delete.conversation_id, original);
    assert_eq!(
        seat_conversation(&pool, "space-heal", "审查员").await,
        healed_after_delete.conversation_id
    );
    let live_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sessions WHERE id = ? AND deleted_at IS NULL AND status != 'archived'",
    )
    .bind(healed_after_delete.conversation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(live_count, 1);

    // 2. Archive the newly healed session -> resolve_session must heal again.
    sqlx::query("UPDATE sessions SET status = 'archived' WHERE id = ?")
        .bind(healed_after_delete.conversation_id)
        .execute(&pool)
        .await
        .unwrap();
    let healed_after_archive = resolve_session(&pool, &member, "space-heal")
        .await
        .expect("heal archived seat");
    assert!(healed_after_archive.created);
    assert_ne!(
        healed_after_archive.conversation_id,
        healed_after_delete.conversation_id
    );
    assert_eq!(
        seat_conversation(&pool, "space-heal", "审查员").await,
        healed_after_archive.conversation_id
    );
    let live_after_archive: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sessions WHERE id = ? AND deleted_at IS NULL AND status != 'archived'",
    )
    .bind(healed_after_archive.conversation_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(live_after_archive, 1);
}
