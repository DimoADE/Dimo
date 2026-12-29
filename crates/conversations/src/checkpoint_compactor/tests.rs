use std::path::Path;

use agents::checkpoint_ref::{CheckpointRef, CheckpointRefHandle};
use db::{
    DBService,
    models::{
        conversation_turn::{ConversationTurnRecord, CreateConversationTurn},
        repo::Repo,
        session::{CreateSession, Session},
        session_checkpoint::SessionCheckpoint,
        task::{CreateTask, Task},
        workspace::{CreateWorkspace, Workspace},
        workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
    },
};
use deployment::Deployment;
use git::{Commit, DiffTarget, GitService};
use local_deployment::LocalDeployment;
use uuid::Uuid;

use super::{
    CheckpointCompactorOptions, DatabaseMaintenanceError, collect_database_maintenance_stats,
    compact_database_now, compact_legacy_checkpoints,
};
use crate::preview_checkpoint_file_changes;

fn init_git_repo(repo_path: &Path) -> String {
    std::fs::create_dir_all(repo_path).expect("mkdir repo");
    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(repo_path)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run(&["init"]);
    run(&["config", "user.name", "Dimo Test"]);
    run(&["config", "user.email", "test@dimo.local"]);
    std::fs::write(
        repo_path.join("app.rs"),
        "fn main() {\n    println!(\"v0\");\n}\n",
    )
    .expect("write app.rs");
    std::fs::write(repo_path.join("keep.txt"), "keep-v0\n").expect("write keep.txt");
    run(&["add", "."]);
    run(&["commit", "-m", "initial"]);
    run(&["rev-parse", "HEAD"])
}

async fn seed_workspace_repo_and_session(
    pool: &sqlx::SqlitePool,
    repo_path: &Path,
) -> (Uuid, Uuid, Uuid) {
    let project_id = Uuid::new_v4();
    sqlx::query("INSERT INTO projects (id, name, root_path) VALUES (?, 'TestProj', ?)")
        .bind(project_id)
        .bind(repo_path.to_string_lossy().as_ref())
        .execute(pool)
        .await
        .expect("insert project");

    let repo = Repo::find_or_create(pool, repo_path, "test-repo")
        .await
        .expect("create repo");
    let task = Task::create(
        pool,
        &CreateTask {
            project_id,
            title: "Checkpoint Test".into(),
            description: None,
            status: None,
            parent_workspace_id: None,
            image_ids: None,
        },
        Uuid::new_v4(),
    )
    .await
    .expect("create task");
    let workspace = Workspace::create(
        pool,
        &CreateWorkspace {
            project_id,
            parent_workspace_id: None,
            branch: "main".into(),
            container_ref: Some(repo_path.to_string_lossy().into_owned()),
            use_worktree: false,
            agent_working_dir: None,
        },
        Uuid::new_v4(),
        task.id,
    )
    .await
    .expect("create workspace");
    WorkspaceRepo::create_many_members(
        pool,
        workspace.id,
        &[CreateWorkspaceRepoMember::simple(repo.id, "main", true)],
    )
    .await
    .expect("link workspace repo");
    let session = Session::create(
        pool,
        &CreateSession {
            executor: None,
            agent_id: None,
            provider_instance_id: None,
            task_id: Some(task.id),
            name: Some("Dual Read Test".into()),
            initial_prompt: None,
            status: None,
        },
        Uuid::new_v4(),
        workspace.id,
    )
    .await
    .expect("create session");

    (workspace.id, repo.id, session.id)
}

/// L2 Test #3: Verify dual-read — legacy inline `before_snapshot_json` AND new v3 Git-ref
/// checkpoint BOTH produce identical diff previews AND byte-for-byte identical rollbacks.
#[tokio::test]
async fn l2_dual_read_legacy_inline_and_git_ref_checkpoints_diff_and_rollback_identically() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo_path = temp.path().join("repo");
    let base_head = init_git_repo(&repo_path);

    let deployment = LocalDeployment::new_at(&temp.path().join("data"))
        .await
        .expect("local deployment");
    let write_pool = deployment.db().writer().as_pool();
    let (_ws_id, repo_id, session_id) =
        seed_workspace_repo_and_session(write_pool, &repo_path).await;

    // Pre-turn dirty state (before turn starts).
    let pre_turn_app = "fn main() {\n    println!(\"v1-before-turn\");\n}\n";
    std::fs::write(repo_path.join("app.rs"), pre_turn_app).expect("write pre-turn app.rs");

    // 1. Capture LEGACY v2 inline `before_snapshot_json` at ordinal 1.
    let git_svc = GitService::new();
    let base_commit = Commit::new(git2::Oid::from_str(&base_head).expect("oid"));
    let before_diffs = git_svc
        .get_tracked_diffs(
            DiffTarget::Worktree {
                worktree_path: &repo_path,
                base_commit: &base_commit,
            },
            None,
        )
        .expect("before diffs");
    let legacy_before_json = serde_json::json!({
        "ordinal": 1,
        "repos": [{
            "repoId": repo_id,
            "beforeHeadCommit": base_head,
            "files": before_diffs,
        }],
    })
    .to_string();
    SessionCheckpoint::insert(
        write_pool,
        Uuid::new_v4(),
        session_id,
        1,
        repo_id,
        &base_head,
    )
    .await
    .expect("insert legacy session_checkpoint");
    let legacy_turn_id = Uuid::new_v4();
    ConversationTurnRecord::create_pending(
        write_pool,
        legacy_turn_id,
        CreateConversationTurn {
            conversation_id: session_id,
            prompt_id: None,
            text_preview: Some("legacy turn"),
            input_blocks_json: "[]",
        },
    )
    .await
    .expect("create legacy turn");
    sqlx::query(
        "INSERT INTO conversation_checkpoints (id, conversation_id, turn_id, ordinal, before_snapshot_json) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(Uuid::new_v4())
    .bind(session_id)
    .bind(legacy_turn_id)
    .bind(1i64)
    .bind(&legacy_before_json)
    .execute(write_pool)
    .await
    .expect("insert legacy conversation_checkpoint");

    // 2. Capture NEW v3 Git-ref checkpoint at ordinal 2 for the EXACT same pre-turn workspace state.
    let new_turn_id = Uuid::new_v4();
    ConversationTurnRecord::create_pending(
        write_pool,
        new_turn_id,
        CreateConversationTurn {
            conversation_id: session_id,
            prompt_id: None,
            text_preview: Some("v3 turn"),
            input_blocks_json: "[]",
        },
    )
    .await
    .expect("create v3 turn");
    let cp = CheckpointRef::new();
    let captured = cp
        .capture_turn_outcome(&repo_path, session_id, 2, new_turn_id)
        .await;
    let handle = captured.handle().expect("captured v3 handle").clone();
    let tree_oid = captured.tree_oid().expect("tree oid").to_string();
    SessionCheckpoint::insert_with_ref(
        write_pool,
        Uuid::new_v4(),
        session_id,
        2,
        repo_id,
        &base_head,
        Some(&handle.ref_name),
        Some(&handle.commit_oid),
    )
    .await
    .expect("insert v3 session_checkpoint");
    let compact_before_json = serde_json::json!({
        "version": 3,
        "ordinal": 2,
        "repos": [{
            "repoId": repo_id,
            "beforeHeadCommit": base_head,
            "gitRef": handle.ref_name,
            "commitOid": handle.commit_oid,
            "treeOid": tree_oid,
            "captureStatus": "captured",
        }],
    })
    .to_string();
    assert!(
        compact_before_json.len() < 500,
        "v3 compact before_snapshot_json must be < 500 bytes, got {}",
        compact_before_json.len()
    );
    sqlx::query(
        "INSERT INTO conversation_checkpoints (id, conversation_id, turn_id, ordinal, before_snapshot_json) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(Uuid::new_v4())
    .bind(session_id)
    .bind(new_turn_id)
    .bind(2i64)
    .bind(&compact_before_json)
    .execute(write_pool)
    .await
    .expect("insert v3 conversation_checkpoint");

    // 3. Simulate agent edits during the turn.
    let post_turn_app =
        "fn main() {\n    println!(\"v2-after-turn\");\n    println!(\"extra-line\");\n}\n";
    std::fs::write(repo_path.join("app.rs"), post_turn_app).expect("write post-turn app.rs");
    std::fs::write(repo_path.join("keep.txt"), "keep-v1-modified\n").expect("modify keep.txt");

    // 4. Preview file changes from BOTH legacy inline (ordinal 1) and new Git-ref (ordinal 2).
    let legacy_preview = preview_checkpoint_file_changes(&deployment, session_id, 1)
        .await
        .expect("legacy preview");
    let v3_preview = preview_checkpoint_file_changes(&deployment, session_id, 2)
        .await
        .expect("v3 preview");

    assert_eq!(
        legacy_preview.files, v3_preview.files,
        "legacy inline and v3 Git-ref checkpoints must compute identical ConversationFileChange diffs"
    );
    assert_eq!(legacy_preview.summary, v3_preview.summary);
    assert_eq!(v3_preview.files.len(), 2);

    // 5. Compact the legacy inline row into a Git ref and verify BOTH preview AND byte-for-byte
    //    rollback match the native v3 checkpoint identically!
    let compact_report = compact_legacy_checkpoints(
        deployment.db().reader().as_pool(),
        write_pool,
        CheckpointCompactorOptions::default(),
    )
    .await
    .expect("compact legacy checkpoints");
    assert_eq!(compact_report.rows_compacted, 1);
    assert!(compact_report.bytes_reclaimed_estimate > 0);

    let post_compact_preview = preview_checkpoint_file_changes(&deployment, session_id, 1)
        .await
        .expect("preview after compaction");
    assert_eq!(
        post_compact_preview.files, v3_preview.files,
        "compacted legacy row must still produce identical diff preview"
    );

    // Rollback using compacted legacy ref, capture bytes, then re-dirty and rollback using v3 ref.
    let legacy_ref = CheckpointRef::turn_ref_name(session_id, legacy_turn_id);
    let legacy_handle = CheckpointRefHandle {
        conversation_id: session_id,
        turn_ordinal: 1,
        ref_name: legacy_ref,
        commit_oid: String::new(),
        head_commit_oid: Some(base_head.clone()),
    };
    cp.restore(&repo_path, &legacy_handle)
        .await
        .expect("restore compacted legacy checkpoint");
    let bytes_from_legacy_app = std::fs::read(repo_path.join("app.rs")).expect("read app.rs");
    let bytes_from_legacy_keep = std::fs::read(repo_path.join("keep.txt")).expect("read keep.txt");

    // Re-apply turn edits and restore using native v3 handle.
    std::fs::write(repo_path.join("app.rs"), post_turn_app).expect("re-dirty app.rs");
    std::fs::write(repo_path.join("keep.txt"), "keep-v1-modified\n").expect("re-dirty keep.txt");
    cp.restore(&repo_path, &handle)
        .await
        .expect("restore native v3 checkpoint");
    let bytes_from_v3_app = std::fs::read(repo_path.join("app.rs")).expect("read app.rs v3");
    let bytes_from_v3_keep = std::fs::read(repo_path.join("keep.txt")).expect("read keep.txt v3");

    assert_eq!(bytes_from_legacy_app, pre_turn_app.as_bytes());
    assert_eq!(bytes_from_legacy_app, bytes_from_v3_app);
    assert_eq!(bytes_from_legacy_keep, bytes_from_v3_keep);
}

#[tokio::test]
async fn compactor_is_idempotent_preserves_missing_workspaces_and_prunes_duplicate_events() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo_path = temp.path().join("repo");
    let base_head = init_git_repo(&repo_path);
    let db = DBService::new_in_memory_for_tests()
        .await
        .expect("in-memory db");
    let read_pool = db.reader().as_pool();
    let write_pool = db.writer().as_pool();

    let (_ws_id, repo_id, session_id) =
        seed_workspace_repo_and_session(write_pool, &repo_path).await;

    // 1. Valid legacy row with oversized inline payload AND double-embedded `diff_summary_json.before`.
    let big_body = format!("{}\n", "line-payload-for-compaction".repeat(200));
    std::fs::write(repo_path.join("app.rs"), &big_body).expect("write big body");
    let diffs = GitService::new()
        .get_tracked_diffs(
            DiffTarget::Worktree {
                worktree_path: &repo_path,
                base_commit: &Commit::new(git2::Oid::from_str(&base_head).expect("oid")),
            },
            None,
        )
        .expect("diffs");
    let legacy_before = serde_json::json!({
        "ordinal": 1,
        "repos": [{
            "repoId": repo_id,
            "beforeHeadCommit": base_head,
            "files": diffs,
        }]
    })
    .to_string();
    let legacy_diff_summary = serde_json::json!({
        "fileCount": 1,
        "summary": "1 file changed",
        "before": legacy_before,
    })
    .to_string();
    let cp_id = Uuid::new_v4();
    let cp_turn_id = Uuid::new_v4();
    ConversationTurnRecord::create_pending(
        write_pool,
        cp_turn_id,
        CreateConversationTurn {
            conversation_id: session_id,
            prompt_id: None,
            text_preview: Some("compact turn"),
            input_blocks_json: "[]",
        },
    )
    .await
    .expect("create compact turn");
    sqlx::query(
        "INSERT INTO conversation_checkpoints (id, conversation_id, turn_id, ordinal, before_snapshot_json, diff_summary_json) \
         VALUES (?, ?, ?, 1, ?, ?)",
    )
    .bind(cp_id)
    .bind(session_id)
    .bind(cp_turn_id)
    .bind(&legacy_before)
    .bind(&legacy_diff_summary)
    .execute(write_pool)
    .await
    .expect("insert legacy checkpoint");

    // 2. Legacy row whose workspace directory no longer exists -> MUST stay untouched!
    let missing_session_id = Uuid::new_v4();
    let missing_ws_id = Uuid::new_v4();
    let missing_project_id = Uuid::new_v4();
    let missing_task_id = Uuid::new_v4();
    sqlx::query("INSERT INTO projects (id, name, root_path) VALUES (?, 'Missing', '/nonexistent/path/dimo-gone')")
        .bind(missing_project_id)
        .execute(write_pool)
        .await
        .expect("insert missing project");
    sqlx::query("INSERT INTO tasks (id, project_id, title, status) VALUES (?, ?, 'Gone', 'todo')")
        .bind(missing_task_id)
        .bind(missing_project_id)
        .execute(write_pool)
        .await
        .expect("insert missing task");
    sqlx::query(
        "INSERT INTO workspaces (id, task_id, project_id, container_ref, branch, archived, pinned) \
         VALUES (?, ?, ?, '/nonexistent/path/dimo-gone', 'main', 0, 0)",
    )
    .bind(missing_ws_id)
    .bind(missing_task_id)
    .bind(missing_project_id)
    .execute(write_pool)
    .await
    .expect("insert missing ws");
    sqlx::query("INSERT INTO sessions (id, workspace_id, task_id, name, status) VALUES (?, ?, ?, 'Gone', 'todo')")
        .bind(missing_session_id)
        .bind(missing_ws_id)
        .bind(missing_task_id)
        .execute(write_pool)
        .await
        .expect("insert missing session");
    let missing_cp_id = Uuid::new_v4();
    let missing_turn_id = Uuid::new_v4();
    ConversationTurnRecord::create_pending(
        write_pool,
        missing_turn_id,
        CreateConversationTurn {
            conversation_id: missing_session_id,
            prompt_id: None,
            text_preview: Some("missing ws turn"),
            input_blocks_json: "[]",
        },
    )
    .await
    .expect("create missing ws turn");
    sqlx::query(
        "INSERT INTO conversation_checkpoints (id, conversation_id, turn_id, ordinal, before_snapshot_json) \
         VALUES (?, ?, ?, 1, ?)",
    )
    .bind(missing_cp_id)
    .bind(missing_session_id)
    .bind(missing_turn_id)
    .bind(&legacy_before)
    .execute(write_pool)
    .await
    .expect("insert missing ws checkpoint");

    // 3. Duplicate `available_commands_updated` + oversized `raw_diagnostic_recorded`.
    for seq in 1..=3i64 {
        sqlx::query(
            "INSERT INTO conversation_events (id, conversation_id, sequence, source, event_kind, normalized_json, raw_json) \
             VALUES (?, ?, ?, 'acp', 'available_commands_updated', '{\"kind\":\"available_commands_updated\"}', NULL)",
        )
        .bind(Uuid::new_v4())
        .bind(session_id)
        .bind(seq)
        .execute(write_pool)
        .await
        .expect("insert dup available_commands");
    }
    let huge_diag = "d".repeat(80 * 1024);
    sqlx::query(
        "INSERT INTO conversation_events (id, conversation_id, sequence, source, event_kind, normalized_json, raw_json) \
         VALUES (?, ?, 4, 'system', 'raw_diagnostic_recorded', '{\"kind\":\"raw_diagnostic_recorded\"}', ?)",
    )
    .bind(Uuid::new_v4())
    .bind(session_id)
    .bind(&huge_diag)
    .execute(write_pool)
    .await
    .expect("insert huge raw_diagnostic");

    // First run compacts the live Git row, skips the missing workspace row, prunes 2 duplicate events, trims 1 diagnostic.
    let first =
        compact_legacy_checkpoints(read_pool, write_pool, CheckpointCompactorOptions::default())
            .await
            .expect("first compaction");
    assert_eq!(first.rows_scanned, 2);
    assert_eq!(first.rows_compacted, 1);
    assert_eq!(first.duplicate_events_pruned, 2);
    assert_eq!(first.diagnostics_trimmed, 1);
    assert_eq!(first.skipped_reasons.get("workspace_missing"), Some(&1));
    assert!(first.bytes_reclaimed_estimate > 80 * 1024);

    // Missing workspace row MUST remain 100% intact!
    let preserved: String = sqlx::query_scalar(
        "SELECT before_snapshot_json FROM conversation_checkpoints WHERE id = ?",
    )
    .bind(missing_cp_id)
    .fetch_one(read_pool)
    .await
    .expect("fetch missing row");
    assert_eq!(preserved, legacy_before);

    // Compacted row must now be compact v3 (< 500 bytes) with no embedded `diff_summary_json.before`.
    let (new_before, new_diff): (String, String) = sqlx::query_as(
        "SELECT before_snapshot_json, diff_summary_json FROM conversation_checkpoints WHERE id = ?",
    )
    .bind(cp_id)
    .fetch_one(read_pool)
    .await
    .expect("fetch compacted row");
    assert!(
        new_before.len() < 500,
        "compacted row too large: {}",
        new_before.len()
    );
    assert!(!new_diff.contains("\"before\""));

    // Second run MUST be idempotent (0 rows compacted, 0 duplicate events pruned, 0 diagnostics trimmed).
    let second =
        compact_legacy_checkpoints(read_pool, write_pool, CheckpointCompactorOptions::default())
            .await
            .expect("second compaction");
    assert_eq!(second.rows_compacted, 0);
    assert_eq!(second.duplicate_events_pruned, 0);
    assert_eq!(second.diagnostics_trimmed, 0);
}

/// L2 Test #5: Verify `compact_database_now` rejects compaction when simulated free disk <= 2x DB size
/// and succeeds + sets `PRAGMA auto_vacuum = INCREMENTAL` when disk space is sufficient.
#[tokio::test]
async fn l2_database_compact_now_enforces_2x_disk_guard_and_enables_incremental_auto_vacuum() {
    let temp = tempfile::tempdir().expect("tempdir");
    let db = DBService::new_at(temp.path())
        .await
        .expect("file-backed db");

    // Seed and delete a sizable payload to create genuine SQLite freelist pages.
    let write_pool = db.writer().as_pool();
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS _compact_test_junk (id INTEGER PRIMARY KEY, blob TEXT)",
    )
    .execute(write_pool)
    .await
    .expect("create junk table");
    let chunk = "X".repeat(16 * 1024);
    for i in 0..40 {
        sqlx::query("INSERT INTO _compact_test_junk (id, blob) VALUES (?, ?)")
            .bind(i)
            .bind(&chunk)
            .execute(write_pool)
            .await
            .expect("insert junk");
    }
    let _: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(write_pool)
        .await
        .expect("checkpoint");
    sqlx::query("DELETE FROM _compact_test_junk")
        .execute(write_pool)
        .await
        .expect("delete junk");
    let _: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(write_pool)
        .await
        .expect("checkpoint after delete");

    let stats_before = collect_database_maintenance_stats(&db, Some(temp.path()), None)
        .await
        .expect("collect stats");
    assert!(stats_before.db_size_bytes > 0);
    assert_eq!(
        stats_before.required_disk_bytes,
        stats_before.db_size_bytes * 2
    );

    // 1. Boundary check: free disk == 2 * db_size_bytes MUST be REJECTED (must be strictly > 2x).
    let exact_2x = stats_before.db_size_bytes * 2;
    let err = compact_database_now(&db, Some(temp.path()), Some(exact_2x))
        .await
        .expect_err("free disk == 2x DB size must reject compaction");
    match err {
        DatabaseMaintenanceError::InsufficientDiskSpace {
            available_bytes,
            required_bytes,
            db_size_bytes,
        } => {
            assert_eq!(available_bytes, exact_2x);
            assert_eq!(required_bytes, exact_2x);
            assert_eq!(db_size_bytes, stats_before.db_size_bytes);
        }
        other => panic!("expected InsufficientDiskSpace, got {other:?}"),
    }

    // Also verify stats reports `can_compact = false` when free <= 2x.
    let low_disk_stats = collect_database_maintenance_stats(&db, Some(temp.path()), Some(exact_2x))
        .await
        .expect("low disk stats");
    assert!(!low_disk_stats.can_compact);

    // 2. Sufficient disk space (> 2x DB size): MUST succeed, switch to INCREMENTAL, and reclaim bytes!
    let plenty_disk = stats_before.db_size_bytes * 4 + 1024 * 1024;
    let result = compact_database_now(&db, Some(temp.path()), Some(plenty_disk))
        .await
        .expect("compaction should succeed when free disk > 2x DB size");
    assert_eq!(result.auto_vacuum_mode, "INCREMENTAL");
    assert!(
        result.after_db_size_bytes < result.before_db_size_bytes,
        "VACUUM must shrink DB file (before={}, after={})",
        result.before_db_size_bytes,
        result.after_db_size_bytes
    );
    assert!(result.bytes_reclaimed > 0);

    // Verify PRAGMA auto_vacuum persists as INCREMENTAL (2) on subsequent stats reads.
    let stats_after = collect_database_maintenance_stats(&db, Some(temp.path()), Some(plenty_disk))
        .await
        .expect("stats after compaction");
    assert_eq!(stats_after.auto_vacuum_mode, "INCREMENTAL");
    assert_eq!(stats_after.freelist_count, 0);
    assert!(stats_after.can_compact);
}
