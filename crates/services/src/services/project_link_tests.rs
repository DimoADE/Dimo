use std::fs;

use db::DBService;
use tempfile::TempDir;

use super::*;

fn target_input(id: Uuid) -> ProjectLinkInput {
    ProjectLinkInput {
        target_project_id: Some(id),
        ..Default::default()
    }
}

fn path_input(path: impl Into<String>) -> ProjectLinkInput {
    ProjectLinkInput {
        external_path: Some(path.into()),
        ..Default::default()
    }
}

async fn setup_test_db() -> DBService {
    let db = DBService::new_in_memory_for_tests().await.expect("test db");
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&db.pool)
        .await
        .expect("fk on");
    db
}

async fn insert_project(pool: &SqlitePool, name: &str, root_path: &Path) -> Uuid {
    let id = Uuid::new_v4();
    let path_str = normalize_directory_path(&root_path.to_string_lossy());
    sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, ?, ?, 0)")
        .bind(id)
        .bind(name)
        .bind(path_str)
        .execute(pool)
        .await
        .expect("insert project");
    id
}

async fn insert_session(pool: &SqlitePool, project_id: Uuid) -> Uuid {
    let (task_id, workspace_id, session_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'test task')")
        .bind(task_id)
        .bind(project_id)
        .execute(pool)
        .await
        .expect("insert task");
    sqlx::query("INSERT INTO workspaces (id, task_id, project_id, branch) VALUES (?, ?, ?, 'main')")
        .bind(workspace_id)
        .bind(task_id)
        .bind(project_id)
        .execute(pool)
        .await
        .expect("insert workspace");
    sqlx::query("INSERT INTO sessions (id, workspace_id, task_id) VALUES (?, ?, ?)")
        .bind(session_id)
        .bind(workspace_id)
        .bind(task_id)
        .execute(pool)
        .await
        .expect("insert session");
    session_id
}

#[test]
fn path_normalization_and_helpers_handle_roots_and_extended_prefixes() {
    assert_eq!(normalize_directory_path("   "), "");
    assert_eq!(normalize_directory_path("/"), "/");
    assert_eq!(normalize_directory_path("///"), "/");
    assert_eq!(normalize_directory_path("  /tmp/demo/// "), "/tmp/demo");
    assert_eq!(
        normalize_directory_path(r"\\?\C:\Users\dev\repo\"),
        r"C:\Users\dev\repo"
    );
    assert_eq!(normalize_directory_path(r"\\?\C:\"), r"C:\");
    assert_eq!(normalize_directory_path(r"C:\\\"), r"C:\");
    assert_eq!(normalize_directory_path(r"C:/"), r"C:/");
    assert_eq!(
        normalize_directory_path(r"\\?\UNC\server\share\dir\"),
        r"\\server\share\dir"
    );

    #[cfg(windows)]
    {
        assert_eq!(
            path_dedup_key(r"\\?\C:\Users\Dev\Repo\"),
            path_dedup_key("c:/users/dev/repo")
        );
        assert_eq!(path_dedup_key(r"C:\"), path_dedup_key("c:/"));
    }
    #[cfg(not(windows))]
    {
        assert_eq!(path_dedup_key("/tmp/Repo/"), "/tmp/Repo");
        assert_ne!(path_dedup_key("/tmp/Repo"), path_dedup_key("/tmp/repo"));
    }

    assert_eq!(
        display_name_for_path(Path::new("/a/b/my-folder")),
        "my-folder"
    );
    assert_eq!(display_name_for_path(Path::new("/")), "/");
}

#[tokio::test]
async fn validate_batch_is_exhaustive_non_fail_fast() {
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let (owner_dir, valid_dir, regular_file, missing_dir) = (
        tmp.path().join("owner"),
        tmp.path().join("external"),
        tmp.path().join("notes.txt"),
        tmp.path().join("does-not-exist"),
    );
    fs::create_dir_all(&owner_dir).unwrap();
    fs::create_dir_all(&valid_dir).unwrap();
    fs::write(&regular_file, "hello").unwrap();

    let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;
    let unknown_id = Uuid::new_v4();
    let valid_str = valid_dir.to_string_lossy().into_owned();

    let items = vec![
        target_input(owner_id),
        path_input(missing_dir.to_string_lossy()),
        path_input(valid_str.clone()),
        path_input(format!("{valid_str}/")),
        path_input("relative/folder"),
        ProjectLinkInput {
            target_project_id: Some(unknown_id),
            external_path: Some(valid_str),
            ..Default::default()
        },
        ProjectLinkInput::default(),
        target_input(unknown_id),
        path_input(regular_file.to_string_lossy()),
        path_input(owner_dir.to_string_lossy()),
    ];

    let err = ProjectLinkService::validate_batch(&db.pool, owner_id, &items)
        .await
        .expect_err("batch must collect all violations");
    let ProjectLinkServiceError::ValidationFailed(violations) = err else {
        panic!("expected ValidationFailed, got {err:?}");
    };
    let summary: Vec<(Option<usize>, &str)> = violations
        .iter()
        .map(|v| (v.index, v.code.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (Some(0), "self_link"),
            (Some(1), "path_not_found"),
            (Some(3), "duplicate_link"),
            (Some(4), "invalid_path"),
            (Some(5), "ambiguous_target"),
            (Some(6), "missing_target"),
            (Some(7), "target_project_not_found"),
            (Some(8), "not_a_directory"),
            (Some(9), "self_path"),
        ]
    );
}

#[tokio::test]
async fn external_path_auto_normalizes_to_existing_project_and_catches_cross_duplicates() {
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let (frontend_dir, backend_dir) = (tmp.path().join("frontend"), tmp.path().join("backend"));
    fs::create_dir_all(&frontend_dir).unwrap();
    fs::create_dir_all(backend_dir.join(".git")).unwrap();

    let frontend_id = insert_project(&db.pool, "frontend", &frontend_dir).await;
    let backend_id = insert_project(&db.pool, "backend", &backend_dir).await;
    let backend_with_trailing = format!("{}/", backend_dir.to_string_lossy());

    let normalized = ProjectLinkService::validate_batch(
        &db.pool,
        frontend_id,
        &[ProjectLinkInput {
            target_project_id: None,
            external_path: Some(backend_with_trailing.clone()),
            label: Some("  Backend API  ".to_string()),
            access_mode: Some(LinkedDirectoryAccessMode::ReadOnly),
        }],
    )
    .await
    .expect("external path matching project should auto-normalize");
    assert_eq!(normalized[0].target_project_id, Some(backend_id));
    assert_eq!(normalized[0].external_path, None);
    assert_eq!(normalized[0].label.as_deref(), Some("Backend API"));
    assert_eq!(
        normalized[0].access_mode,
        Some(LinkedDirectoryAccessMode::ReadOnly)
    );

    let dup_err = ProjectLinkService::validate_batch(
        &db.pool,
        frontend_id,
        &[target_input(backend_id), path_input(backend_with_trailing)],
    )
    .await
    .expect_err("duplicate after auto-normalization must fail");
    let ProjectLinkServiceError::ValidationFailed(violations) = dup_err else {
        panic!("expected ValidationFailed");
    };
    assert_eq!(violations.len(), 1);
    assert_eq!(
        (violations[0].index, violations[0].code.as_str()),
        (Some(1), "duplicate_link")
    );

    let views = ProjectLinkService::set_links_batch(&db.pool, frontend_id, normalized)
        .await
        .expect("set_links_batch");
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].target_project_id, Some(backend_id));
    assert_eq!(views[0].display_name, "Backend API");
    assert!(views[0].path_exists && views[0].is_git);
}

#[tokio::test]
async fn missing_directory_on_disk_does_not_fail_list_methods() {
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let (main_dir, ephemeral_dir, session_dir) = (
        tmp.path().join("main"),
        tmp.path().join("ephemeral"),
        tmp.path().join("session-temp"),
    );
    for d in [&main_dir, &ephemeral_dir, &session_dir] {
        fs::create_dir_all(d).unwrap();
    }
    let main_id = insert_project(&db.pool, "main", &main_dir).await;
    let session_id = insert_session(&db.pool, main_id).await;

    ProjectLinkService::add_link(
        &db.pool,
        main_id,
        path_input(ephemeral_dir.to_string_lossy()),
    )
    .await
    .expect("add external link");
    ProjectLinkService::add_session_extra_directory(
        &db.pool,
        session_id,
        None,
        Some(session_dir.to_string_lossy().into_owned()),
        None,
        None,
        false,
    )
    .await
    .expect("add session extra dir");

    fs::remove_dir_all(&ephemeral_dir).unwrap();
    fs::remove_dir_all(&session_dir).unwrap();

    let project_views = ProjectLinkService::list_for_project(&db.pool, main_id)
        .await
        .expect("list_for_project must not fail for deleted dir");
    assert_eq!(project_views.len(), 1);
    assert!(!project_views[0].path_exists && !project_views[0].is_git);

    let session_views = ProjectLinkService::list_for_session(&db.pool, session_id)
        .await
        .expect("list_for_session must not fail for deleted dir");
    assert_eq!(session_views.len(), 2);
    assert!(session_views.iter().all(|v| !v.path_exists && !v.is_git));
}

#[tokio::test]
async fn session_extra_directories_lifecycle_persist_dedup_and_remove() {
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let (main_dir, peer_dir, scratch_dir) = (
        tmp.path().join("main"),
        tmp.path().join("peer"),
        tmp.path().join("scratch"),
    );
    fs::create_dir_all(&main_dir).unwrap();
    fs::create_dir_all(peer_dir.join(".git")).unwrap();
    fs::create_dir_all(&scratch_dir).unwrap();

    let main_id = insert_project(&db.pool, "main", &main_dir).await;
    let peer_id = insert_project(&db.pool, "peer", &peer_dir).await;
    let session_id = insert_session(&db.pool, main_id).await;

    let after_session = ProjectLinkService::add_session_extra_directory(
        &db.pool,
        session_id,
        None,
        Some(scratch_dir.to_string_lossy().into_owned()),
        Some("Scratch".to_string()),
        Some(LinkedDirectoryAccessMode::ReadOnly),
        false,
    )
    .await
    .expect("add session-only dir");
    assert_eq!(after_session.len(), 1);
    assert_eq!(
        after_session[0].source,
        SessionDirectorySource::SessionOverride
    );
    assert_eq!(after_session[0].display_name, "Scratch");
    assert_eq!(
        after_session[0].access_mode,
        LinkedDirectoryAccessMode::ReadOnly
    );
    assert!(
        ProjectLinkService::list_for_project(&db.pool, main_id)
            .await
            .unwrap()
            .is_empty()
    );

    let scratch_entry_id = after_session[0].id;
    let after_persist = ProjectLinkService::add_session_extra_directory(
        &db.pool,
        session_id,
        None,
        Some(peer_dir.to_string_lossy().into_owned()),
        None,
        None,
        true,
    )
    .await
    .expect("add persisted dir");
    assert_eq!(after_persist.len(), 2);
    assert_eq!(after_persist[0].source, SessionDirectorySource::ProjectLink);
    assert_eq!(after_persist[0].target_project_id, Some(peer_id));
    assert!(after_persist[0].is_git);
    assert_eq!(after_persist[1].id, scratch_entry_id);

    let after_dup = ProjectLinkService::add_session_extra_directory(
        &db.pool,
        session_id,
        Some(peer_id),
        None,
        None,
        None,
        true,
    )
    .await
    .expect("idempotent re-persist");
    assert_eq!(after_dup.len(), 2);

    let override_entry = SessionExtraDirectory::create_or_get(
        &db.pool,
        session_id,
        Some(peer_id),
        &normalize_directory_path(&peer_dir.to_string_lossy()),
        None,
        LinkedDirectoryAccessMode::ReadWrite,
    )
    .await
    .expect("insert overlapping override");
    let deduped = ProjectLinkService::list_for_session(&db.pool, session_id)
        .await
        .unwrap();
    assert_eq!(deduped.len(), 2);
    assert_eq!(deduped[0].source, SessionDirectorySource::SessionOverride);
    assert_eq!(deduped[0].id, override_entry.id);
    assert_eq!(deduped[0].session_id, session_id);
    assert_eq!(deduped[0].access_mode, LinkedDirectoryAccessMode::ReadWrite);

    let after_remove = ProjectLinkService::remove_session_extra_directory(
        &db.pool,
        session_id,
        scratch_entry_id,
    )
    .await
    .expect("remove session override");
    assert_eq!(after_remove.len(), 1);
    assert_eq!(after_remove[0].target_project_id, Some(peer_id));

    let helper_views =
        resolve_effective_session_extra_directories(&db.pool, Some(main_id), Some(session_id))
            .await
            .expect("helper views");
    assert_eq!(helper_views, after_remove);
}

#[tokio::test]
async fn enforces_max_project_links_limit() {
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let owner_dir = tmp.path().join("owner");
    fs::create_dir_all(&owner_dir).unwrap();
    let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;

    let over_limit_items: Vec<ProjectLinkInput> = (0..=MAX_PROJECT_LINKS)
        .map(|i| {
            let dir = tmp.path().join(format!("link-{i:02}"));
            fs::create_dir_all(&dir).unwrap();
            path_input(dir.to_string_lossy())
        })
        .collect();

    let err = ProjectLinkService::validate_batch(&db.pool, owner_id, &over_limit_items)
        .await
        .expect_err("33 links must exceed MAX_PROJECT_LINKS");
    let ProjectLinkServiceError::ValidationFailed(violations) = err else {
        panic!("expected ValidationFailed");
    };
    assert!(violations.iter().any(|v| v.code == "limit_exceeded"));

    let saved = ProjectLinkService::set_links_batch(
        &db.pool,
        owner_id,
        over_limit_items[..MAX_PROJECT_LINKS].to_vec(),
    )
    .await
    .expect("32 links must succeed");
    assert_eq!(saved.len(), MAX_PROJECT_LINKS);

    let add_err = ProjectLinkService::add_link(
        &db.pool,
        owner_id,
        over_limit_items[MAX_PROJECT_LINKS].clone(),
    )
    .await
    .expect_err("33rd link via add_link must fail");
    let ProjectLinkServiceError::ValidationFailed(add_violations) = add_err else {
        panic!("expected ValidationFailed");
    };
    assert!(add_violations.iter().any(|v| v.code == "limit_exceeded"));

    ProjectLinkService::remove_link(&db.pool, owner_id, saved[0].id)
        .await
        .expect("remove first link");
    let added = ProjectLinkService::add_link(
        &db.pool,
        owner_id,
        over_limit_items[MAX_PROJECT_LINKS].clone(),
    )
    .await
    .expect("adding after removal should succeed");
    assert_eq!(added.display_name, format!("link-{MAX_PROJECT_LINKS:02}"));
}

#[tokio::test]
async fn workspaceless_session_resolves_none_and_falls_back_to_session_override() {
    let db = DBService::new_in_memory_for_tests().await.expect("test db");
    let tmp = TempDir::new().expect("tempdir");
    let extra_dir = tmp.path().join("extra");
    fs::create_dir_all(&extra_dir).unwrap();

    let (session_id, missing_ws_id) = (Uuid::new_v4(), Uuid::new_v4());
    // Foreign keys reject a session whose workspace is missing, so turn them
    // off on this connection to insert one.
    let mut conn = db.pool.acquire().await.unwrap();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut *conn)
        .await
        .expect("fk off");
    sqlx::query("INSERT INTO sessions (id, workspace_id) VALUES (?, ?)")
        .bind(session_id)
        .bind(missing_ws_id)
        .execute(&mut *conn)
        .await
        .expect("insert detached session");
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&mut *conn)
        .await
        .expect("fk on");
    drop(conn);

    assert_eq!(
        ProjectLinkService::resolve_project_id_for_session(&db.pool, session_id)
            .await
            .unwrap(),
        None
    );

    let views = ProjectLinkService::add_session_extra_directory(
        &db.pool,
        session_id,
        None,
        Some(extra_dir.to_string_lossy().into_owned()),
        None,
        None,
        true,
    )
    .await
    .expect("persist_to_project on workspaceless session falls back to session override");
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].source, SessionDirectorySource::SessionOverride);
}

#[tokio::test]
async fn persisting_session_override_deletes_matching_override_preventing_zombie() {
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let (main_dir, extra_dir) = (tmp.path().join("main"), tmp.path().join("extra"));
    fs::create_dir_all(&main_dir).unwrap();
    fs::create_dir_all(&extra_dir).unwrap();

    let main_id = insert_project(&db.pool, "main", &main_dir).await;
    let session_id = insert_session(&db.pool, main_id).await;
    let extra_path = extra_dir.to_string_lossy().into_owned();

    // 1. Add as session-scoped override first.
    let after_override = ProjectLinkService::add_session_extra_directory(
        &db.pool,
        session_id,
        None,
        Some(extra_path.clone()),
        Some("Extra".to_string()),
        None,
        false,
    )
    .await
    .expect("add session override");
    assert_eq!(after_override.len(), 1);
    assert_eq!(
        after_override[0].source,
        SessionDirectorySource::SessionOverride
    );
    assert_eq!(
        SessionExtraDirectory::find_by_session_id(&db.pool, session_id)
            .await
            .unwrap()
            .len(),
        1
    );

    // 2. Promote the same path (with trailing slash) to a persistent project link.
    let after_persist = ProjectLinkService::add_session_extra_directory(
        &db.pool,
        session_id,
        None,
        Some(format!("{extra_path}/")),
        Some("Extra".to_string()),
        None,
        true,
    )
    .await
    .expect("persist override to project");
    assert_eq!(after_persist.len(), 1);
    assert_eq!(after_persist[0].source, SessionDirectorySource::ProjectLink);
    assert!(
        SessionExtraDirectory::find_by_session_id(&db.pool, session_id)
            .await
            .unwrap()
            .is_empty(),
        "persisting to project_links must delete the matching session_extra_directories row"
    );

    // 3. Removing the project link later must NOT resurrect the deleted override.
    let project_links = ProjectLinkService::list_for_project(&db.pool, main_id)
        .await
        .unwrap();
    assert_eq!(project_links.len(), 1);
    ProjectLinkService::remove_link(&db.pool, main_id, project_links[0].id)
        .await
        .expect("remove project link");

    let after_remove = ProjectLinkService::list_for_session(&db.pool, session_id)
        .await
        .unwrap();
    assert!(
        after_remove.is_empty(),
        "removing the project link must not resurrect a zombie session override"
    );
}

#[tokio::test]
async fn rejects_hidden_target_project_in_validation_and_session_add() {
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let (owner_dir, hidden_dir) = (tmp.path().join("owner"), tmp.path().join("hidden-proj"));
    fs::create_dir_all(&owner_dir).unwrap();
    fs::create_dir_all(&hidden_dir).unwrap();

    let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;
    let hidden_id = Uuid::new_v4();
    sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, ?, ?, 1)")
        .bind(hidden_id)
        .bind("hidden-proj")
        .bind(normalize_directory_path(&hidden_dir.to_string_lossy()))
        .execute(&db.pool)
        .await
        .expect("insert hidden project");
    let session_id = insert_session(&db.pool, owner_id).await;

    let batch_err =
        ProjectLinkService::validate_batch(&db.pool, owner_id, &[target_input(hidden_id)])
            .await
            .expect_err("hidden target project must be rejected in validate_batch");
    let ProjectLinkServiceError::ValidationFailed(batch_violations) = batch_err else {
        panic!("expected ValidationFailed, got {batch_err:?}");
    };
    assert_eq!(batch_violations.len(), 1);
    assert_eq!(batch_violations[0].code, "target_project_hidden");

    let session_err = ProjectLinkService::add_session_extra_directory(
        &db.pool,
        session_id,
        Some(hidden_id),
        None,
        None,
        None,
        false,
    )
    .await
    .expect_err("hidden target project must be rejected in add_session_extra_directory");
    let ProjectLinkServiceError::ValidationFailed(session_violations) = session_err else {
        panic!("expected ValidationFailed, got {session_err:?}");
    };
    assert_eq!(session_violations.len(), 1);
    assert_eq!(session_violations[0].code, "target_project_hidden");
}

#[tokio::test]
async fn resolve_effective_prioritizes_session_overrides_at_cap_and_upgrades_overlapping_project_link()
{
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let owner_dir = tmp.path().join("owner");
    fs::create_dir_all(&owner_dir).unwrap();
    let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;
    let session_id = insert_session(&db.pool, owner_id).await;

    // Fill project_links to MAX_SESSION_EXTRA_DIRECTORIES (32).
    let mut link_inputs = Vec::with_capacity(MAX_SESSION_EXTRA_DIRECTORIES);
    let mut last_project_link_path = String::new();
    for idx in 0..MAX_SESSION_EXTRA_DIRECTORIES {
        let dir = tmp.path().join(format!("proj-{idx:02}"));
        fs::create_dir_all(&dir).unwrap();
        let normalized = normalize_directory_path(&dir.to_string_lossy());
        if idx == MAX_SESSION_EXTRA_DIRECTORIES - 1 {
            last_project_link_path = normalized.clone();
        }
        link_inputs.push(path_input(normalized));
    }
    ProjectLinkService::set_links_batch(&db.pool, owner_id, link_inputs)
        .await
        .expect("seed 32 project links");

    // Add 2 distinct session overrides plus 1 override overlapping the last project link (proj-31).
    let override_a = tmp.path().join("override-a");
    let override_b = tmp.path().join("override-b");
    fs::create_dir_all(&override_a).unwrap();
    fs::create_dir_all(&override_b).unwrap();
    let override_a_norm = normalize_directory_path(&override_a.to_string_lossy());
    let override_b_norm = normalize_directory_path(&override_b.to_string_lossy());

    for path in [&override_a_norm, &override_b_norm, &last_project_link_path] {
        SessionExtraDirectory::create_or_get(
            &db.pool,
            session_id,
            None,
            path,
            None,
            LinkedDirectoryAccessMode::ReadWrite,
        )
        .await
        .expect("insert session override");
    }

    let effective =
        resolve_effective_session_extra_directories(&db.pool, Some(owner_id), Some(session_id))
            .await
            .expect("resolve effective");
    assert_eq!(effective.len(), MAX_SESSION_EXTRA_DIRECTORIES);

    // Distinct session overrides must be preserved ahead of excess project links.
    let find_by_name = |name: &str| effective.iter().find(|v| v.display_name == name);
    assert_eq!(
        find_by_name("override-a").map(|v| v.source),
        Some(SessionDirectorySource::SessionOverride)
    );
    assert_eq!(
        find_by_name("override-b").map(|v| v.source),
        Some(SessionDirectorySource::SessionOverride)
    );

    // Overlapping override for proj-31 must be retained AND upgraded to SessionOverride.
    assert_eq!(
        find_by_name("proj-31").map(|v| v.source),
        Some(SessionDirectorySource::SessionOverride)
    );

    // Earliest 29 non-overridden project links stay; proj-29 and proj-30 are truncated.
    assert!(find_by_name("proj-00").is_some());
    assert!(find_by_name("proj-28").is_some());
    assert!(find_by_name("proj-29").is_none());
    assert!(find_by_name("proj-30").is_none());
}

#[tokio::test]
async fn explicit_session_override_overlapping_project_link_upgrades_source_and_metadata() {
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let (owner_dir, shared_dir) = (tmp.path().join("owner"), tmp.path().join("shared-docs"));
    fs::create_dir_all(&owner_dir).unwrap();
    fs::create_dir_all(&shared_dir).unwrap();

    let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;
    let session_id = insert_session(&db.pool, owner_id).await;

    // 1. Add a read-only project link.
    let link_view = ProjectLinkService::add_link(
        &db.pool,
        owner_id,
        ProjectLinkInput {
            target_project_id: None,
            external_path: Some(shared_dir.to_string_lossy().into_owned()),
            label: Some("Project Shared".to_string()),
            access_mode: Some(LinkedDirectoryAccessMode::ReadOnly),
        },
    )
    .await
    .expect("add project link");

    let before = ProjectLinkService::list_for_session(&db.pool, session_id)
        .await
        .expect("list before override");
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].source, SessionDirectorySource::ProjectLink);
    assert_eq!(before[0].id, link_view.id);
    assert_eq!(before[0].access_mode, LinkedDirectoryAccessMode::ReadOnly);

    // 2. Explicitly grant the same directory at session level with ReadWrite access.
    let after = ProjectLinkService::add_session_extra_directory(
        &db.pool,
        session_id,
        None,
        Some(format!("{}/", shared_dir.to_string_lossy())),
        None,
        Some(LinkedDirectoryAccessMode::ReadWrite),
        false,
    )
    .await
    .expect("add overlapping session override");
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].source, SessionDirectorySource::SessionOverride);
    assert_eq!(after[0].session_id, session_id);
    assert_ne!(after[0].id, link_view.id);
    assert_eq!(after[0].access_mode, LinkedDirectoryAccessMode::ReadWrite);
    assert_eq!(after[0].display_name, "Project Shared");
}

#[tokio::test]
async fn external_path_canonicalizes_variants_before_db_persistence() {
    let db = setup_test_db().await;
    let tmp = TempDir::new().expect("tempdir");
    let (owner_dir, external_dir) = (tmp.path().join("owner"), tmp.path().join("MixedCaseDir"));
    fs::create_dir_all(&owner_dir).unwrap();
    fs::create_dir_all(&external_dir).unwrap();

    let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;
    let canonical_expected = canonicalize_existing_directory_path(&external_dir);

    let variant_a = format!("{}/", external_dir.to_string_lossy().replace('\\', "/"));
    let created = ProjectLinkService::add_link(&db.pool, owner_id, path_input(variant_a))
        .await
        .expect("add link with slash variant");
    assert_eq!(created.resolved_path, canonical_expected);

    let persisted = ProjectLink::find_by_project_id(&db.pool, owner_id)
        .await
        .expect("load persisted links");
    assert_eq!(persisted.len(), 1);
    assert_eq!(
        persisted[0].external_path.as_deref(),
        Some(canonical_expected.as_str())
    );

    #[cfg(windows)]
    {
        let lower_variant = canonical_expected.to_lowercase();
        let err = ProjectLinkService::add_link(&db.pool, owner_id, path_input(lower_variant))
            .await
            .expect_err("case-variant duplicate must be rejected");
        let ProjectLinkServiceError::ValidationFailed(violations) = err else {
            panic!("expected ValidationFailed, got {err:?}");
        };
        assert_eq!(violations[0].code, "duplicate_link");
    }
}
