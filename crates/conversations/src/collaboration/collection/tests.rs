use super::*;
use crate::collaboration::test_support::*;

#[tokio::test]
async fn space_collection_stores_address_only_for_agents_and_tracks_read_receipts() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO workspaces (id, task_id, branch, created_at, updated_at, archived, pinned) \
         VALUES (?, ?, 'main', datetime('now'), datetime('now'), 0, 0)",
    )
    .bind(workspace)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("小A")).await;
    create_session(&pool, b, workspace, Some("小B")).await;
    let space = space_of(&pool, a).await;
    add_space_member(&pool, a, &space, b, "小B", Uuid::new_v4())
        .await
        .unwrap();

    // Agent cannot pass raw binary base64_data directly
    let forbidden = add_to_space_collection(
        &pool,
        AddSpaceCollectionItem {
            caller_id: Some(a),
            space_id: space.clone(),
            content: None,
            source_path: None,
            base64_data: Some("YWJj".to_string()),
            file_name: Some("raw.bin".to_string()),
            note: None,
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(forbidden.code, "invalid_argument");

    // Agent adds text item to collection
    let added = add_to_space_collection(
        &pool,
        AddSpaceCollectionItem {
            caller_id: Some(a),
            space_id: space.clone(),
            content: Some("# Shared API Contract\nGET /v1/health".to_string()),
            source_path: None,
            base64_data: None,
            file_name: Some("api-contract.md".to_string()),
            note: Some("核心接口契约".to_string()),
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .unwrap();

    assert_eq!(added.creator_nickname, "小A");
    assert_eq!(added.note, "核心接口契约");
    assert!(added.text_content.is_none());
    let saved_path = std::path::PathBuf::from(&added.file_path);
    assert!(saved_path.exists());
    assert!(is_team_space_collection_file(&saved_path));
    let path_posix = saved_path.to_string_lossy().replace('\\', "/");
    assert!(path_posix.contains("/spaces/"));
    assert!(path_posix.contains("/collection/"));

    // Member B reads the collection item -> records read receipt, returns address only
    let read_by_b =
        read_space_collection_item(&pool, &space, &added.id, Some(b), MessageAudience::Agent)
            .await
            .unwrap();
    assert!(read_by_b.text_content.is_none());
    assert_eq!(read_by_b.read_receipts.len(), 1);
    assert_eq!(read_by_b.read_receipts[0].reader_nickname, "小B");
    assert_eq!(read_by_b.read_receipts[0].read_count, 1);

    // User audience sees text_content and read receipts
    let user_list = list_space_collection(&pool, &space, None, None, MessageAudience::User)
        .await
        .unwrap();
    assert_eq!(user_list.len(), 1);
    assert_eq!(
        user_list[0].text_content.as_deref(),
        Some("# Shared API Contract\nGET /v1/health")
    );
    assert_eq!(user_list[0].read_receipts.len(), 1);
    assert_eq!(user_list[0].read_receipts[0].reader_nickname, "小B");

    // User can update collection item note
    let updated = update_space_collection_item_note(
        &pool,
        &space,
        &added.id,
        "更新后的备注",
        MessageAudience::User,
    )
    .await
    .unwrap();
    assert_eq!(updated.note, "更新后的备注");

    let _ = std::fs::remove_file(saved_path);
}

#[tokio::test]
async fn space_collection_item_can_be_removed() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO workspaces (id, task_id, branch, created_at, updated_at, archived, pinned) \
         VALUES (?, ?, 'main', datetime('now'), datetime('now'), 0, 0)",
    )
    .bind(workspace)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("小A")).await;
    let space = space_of(&pool, a).await;

    let added = add_to_space_collection(
        &pool,
        AddSpaceCollectionItem {
            caller_id: Some(a),
            space_id: space.clone(),
            content: Some("temporary note".to_string()),
            source_path: None,
            base64_data: None,
            file_name: Some("temp.md".to_string()),
            note: Some("to delete".to_string()),
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .unwrap();
    let saved_path = std::path::PathBuf::from(&added.file_path);
    assert!(saved_path.exists());

    remove_space_collection_item(&pool, &space, &added.id)
        .await
        .unwrap();

    let remaining = list_space_collection(&pool, &space, None, None, MessageAudience::User)
        .await
        .unwrap();
    assert!(remaining.is_empty());
    assert!(!saved_path.exists());
}

#[tokio::test]
async fn list_space_collection_scans_files_written_directly_to_disk() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO workspaces (id, task_id, branch, created_at, updated_at, archived, pinned) \
         VALUES (?, ?, 'main', datetime('now'), datetime('now'), 0, 0)",
    )
    .bind(workspace)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("小A")).await;
    let space = space_of(&pool, a).await;
    let dir = ensure_space_collection_dir(&space).unwrap();
    let file_path = dir.join("bot-drop.md");
    tokio::fs::write(&file_path, "# dropped by bot")
        .await
        .unwrap();

    let listed = list_space_collection(&pool, &space, None, None, MessageAudience::User)
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].file_name, "bot-drop.md");
    assert_eq!(listed[0].item_kind, "text");
    assert_eq!(listed[0].text_content.as_deref(), Some("# dropped by bot"));
    let path_posix = listed[0].file_path.replace('\\', "/");
    assert!(path_posix.contains("/spaces/"));
    assert!(path_posix.contains("/collection/"));

    remove_space_collection_item(&pool, &space, &listed[0].id)
        .await
        .unwrap();
    assert!(!file_path.exists());
    let remaining = list_space_collection(&pool, &space, None, None, MessageAudience::User)
        .await
        .unwrap();
    assert!(remaining.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn read_paths_create_zero_directories_and_unassigned_is_forbidden() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO workspaces (id, task_id, branch, created_at, updated_at, archived, pinned) \
         VALUES (?, ?, 'main', datetime('now'), datetime('now'), 0, 0)",
    )
    .bind(workspace)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .unwrap();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, Some("小A")).await;
    let space = space_of(&pool, a).await;
    let unassigned = unassigned_space_id(workspace);
    let direct_id = format!("direct:{}", Uuid::new_v4());
    sqlx::query(
        "INSERT INTO collaboration_threads (id, kind, workspace_id, created_at) VALUES (?, 'direct', ?, ?)",
    )
    .bind(&direct_id)
    .bind(workspace.to_string())
    .bind(now_stamp())
    .execute(&pool)
    .await
    .unwrap();

    let space_root = space_collection_dir(&space).parent().unwrap().to_path_buf();
    let unassigned_root = space_collection_dir(&unassigned)
        .parent()
        .unwrap()
        .to_path_buf();
    let direct_root = space_collection_dir(&direct_id)
        .parent()
        .unwrap()
        .to_path_buf();

    assert!(!space_root.exists());
    assert!(!unassigned_root.exists());
    assert!(!direct_root.exists());

    // Read/validation paths must create 0 directories on disk.
    let _ = load_space_or_unassigned(&pool, &space).await.unwrap();
    let _ = load_space_or_unassigned(&pool, &unassigned).await.unwrap();
    let _ = load_space_or_unassigned(&pool, &direct_id).await.unwrap();
    let spaces = list_workspace_spaces(&pool, workspace).await.unwrap();
    assert!(!spaces.is_empty());
    let _ = list_space_collection(&pool, &space, None, None, MessageAudience::User)
        .await
        .unwrap();
    let _ = list_space_collection(&pool, &unassigned, None, None, MessageAudience::User)
        .await
        .unwrap();
    let _ = list_space_collection(&pool, &direct_id, None, None, MessageAudience::User)
        .await
        .unwrap();

    assert!(
        !space_root.exists(),
        "read/list paths must not create group space dir"
    );
    assert!(
        !unassigned_root.exists(),
        "read/list paths must not create unassigned space dir"
    );
    assert!(
        !direct_root.exists(),
        "read/list paths must not create direct space dir"
    );

    // Synthetic unassigned:* spaces must be forbidden from creating directories on write.
    let err = ensure_space_collection_dir(&unassigned).unwrap_err();
    assert_eq!(err.code, "invalid_argument");
    let add_err = add_to_space_collection(
        &pool,
        AddSpaceCollectionItem {
            caller_id: None,
            space_id: unassigned.clone(),
            content: Some("should fail".to_string()),
            source_path: None,
            base64_data: None,
            file_name: Some("note.md".to_string()),
            note: None,
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(add_err.code, "invalid_argument");
    assert!(!unassigned_root.exists());
}

#[test]
fn prune_empty_legacy_space_dirs_only_removes_strictly_empty_dirs() {
    let temp_root = std::env::temp_dir().join(format!(
        "dimo-prune-legacy-test-{}",
        Uuid::new_v4().simple()
    ));
    let spaces_root = temp_root.join("spaces");
    std::fs::create_dir_all(spaces_root.join("unassigned_ws1").join("collection")).unwrap();
    std::fs::create_dir_all(spaces_root.join("direct_m1").join("collection")).unwrap();
    std::fs::create_dir_all(spaces_root.join("empty_group")).unwrap();

    // Non-empty directories that must NEVER be removed:
    let with_collection_file = spaces_root.join("group_with_file").join("collection");
    std::fs::create_dir_all(&with_collection_file).unwrap();
    std::fs::write(with_collection_file.join("doc.md"), "keep me").unwrap();

    let with_hidden_file = spaces_root.join("group_with_hidden").join("collection");
    std::fs::create_dir_all(&with_hidden_file).unwrap();
    std::fs::write(with_hidden_file.join(".dimo-collection-notes.json"), "{}").unwrap();

    let with_memory_file = spaces_root.join("direct_with_memory");
    std::fs::create_dir_all(with_memory_file.join("collection")).unwrap();
    std::fs::write(with_memory_file.join("MEMORY.md"), "# facts").unwrap();

    let pruned = prune_empty_legacy_space_dirs_in(&spaces_root);
    assert_eq!(pruned, 3);

    assert!(!spaces_root.join("unassigned_ws1").exists());
    assert!(!spaces_root.join("direct_m1").exists());
    assert!(!spaces_root.join("empty_group").exists());

    assert!(with_collection_file.join("doc.md").exists());
    assert!(
        with_hidden_file
            .join(".dimo-collection-notes.json")
            .exists()
    );
    assert!(with_memory_file.join("MEMORY.md").exists());

    let _ = std::fs::remove_dir_all(&temp_root);
}
