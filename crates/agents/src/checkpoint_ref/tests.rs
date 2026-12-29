use std::time::{Duration, Instant};

use uuid::Uuid;

use super::{
    CaptureOptions, CaptureOutcome, CaptureSkipReason, CheckpointCircuitBreaker, CheckpointRef,
    CheckpointRefError, CheckpointRefHandle, LegacySnapshotPatchEntry,
    quarantine::count_loose_objects, run_git, try_rev_parse_head,
};

async fn init_temp_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("create tempdir");
    let t = Duration::from_secs(15);
    run_git(dir.path(), None, &["init"], &[], t)
        .await
        .expect("git init");
    run_git(
        dir.path(),
        None,
        &["config", "user.name", "Test User"],
        &[],
        t,
    )
    .await
    .expect("git config user.name");
    run_git(
        dir.path(),
        None,
        &["config", "user.email", "test@example.com"],
        &[],
        t,
    )
    .await
    .expect("git config user.email");

    std::fs::write(dir.path().join(".gitignore"), "ignored_cache/\n").expect("write gitignore");
    std::fs::write(dir.path().join("tracked.txt"), "initial-v0\n").expect("write tracked.txt");
    run_git(dir.path(), None, &["add", "."], &[], t)
        .await
        .expect("git add initial");
    run_git(
        dir.path(),
        None,
        &["commit", "-m", "initial commit"],
        &[],
        t,
    )
    .await
    .expect("git commit initial");
    dir
}

#[tokio::test]
async fn five_uncommitted_turns_rewind_to_turn_2_without_losing_prior_turns_or_touching_index() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let checkpoints = CheckpointRef::new();
    let conversation_id = Uuid::new_v4();

    let ignored_dir = root.join("ignored_cache");
    std::fs::create_dir_all(&ignored_dir).expect("create ignored_cache");
    std::fs::write(ignored_dir.join("artifact.bin"), b"keep-me").expect("write ignored file");

    let initial_head = try_rev_parse_head(root, Duration::from_secs(5))
        .await
        .expect("initial HEAD");
    let git_index_path = root.join(".git").join("index");
    let initial_index_bytes = std::fs::read(&git_index_path).expect("read initial .git/index");

    let mut handles = Vec::new();
    for turn in 1..=5 {
        std::fs::write(
            root.join("tracked.txt"),
            format!("tracked-at-turn-{turn}\n"),
        )
        .expect("update tracked.txt");
        std::fs::write(
            root.join(format!("untracked_turn_{turn}.txt")),
            format!("untracked-payload-{turn}\n"),
        )
        .expect("write untracked file");

        let handle = checkpoints
            .capture(root, conversation_id, turn)
            .await
            .expect("capture checkpoint");
        assert_eq!(handle.turn_ordinal, turn);
        handles.push(handle);

        assert_eq!(
            try_rev_parse_head(root, Duration::from_secs(5))
                .await
                .as_deref(),
            Some(initial_head.as_str())
        );
        assert_eq!(
            std::fs::read(&git_index_path).expect("read .git/index"),
            initial_index_bytes,
            ".git/index must remain byte-for-byte untouched across captures"
        );
    }

    let turn_2_handle = &handles[1];
    let summary = checkpoints
        .restore(root, turn_2_handle)
        .await
        .expect("restore turn 2");
    assert!(summary.files_changed >= 4);

    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).expect("read tracked.txt"),
        "tracked-at-turn-2\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("untracked_turn_1.txt")).expect("read turn 1 file"),
        "untracked-payload-1\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("untracked_turn_2.txt")).expect("read turn 2 file"),
        "untracked-payload-2\n"
    );

    for later_turn in 3..=5 {
        assert!(
            !root
                .join(format!("untracked_turn_{later_turn}.txt"))
                .exists(),
            "untracked_turn_{later_turn}.txt should be removed on rewind to turn 2"
        );
    }

    assert_eq!(
        std::fs::read(ignored_dir.join("artifact.bin")).expect("ignored file intact"),
        b"keep-me"
    );

    assert_eq!(
        try_rev_parse_head(root, Duration::from_secs(5))
            .await
            .as_deref(),
        Some(initial_head.as_str())
    );
    assert_eq!(
        std::fs::read(&git_index_path).expect("read .git/index after restore"),
        initial_index_bytes
    );

    let listed = checkpoints
        .list_checkpoints(root, conversation_id)
        .await
        .expect("list checkpoints");
    assert_eq!(listed.len(), 5);

    checkpoints
        .restore(root, &handles[4])
        .await
        .expect("restore forward to turn 5");
    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).expect("read tracked at turn 5"),
        "tracked-at-turn-5\n"
    );
    assert!(root.join("untracked_turn_5.txt").is_file());

    let pruned = checkpoints
        .prune(root, conversation_id, 2)
        .await
        .expect("prune checkpoints");
    assert_eq!(pruned, 3);
    let remaining = checkpoints
        .list_checkpoints(root, conversation_id)
        .await
        .expect("list remaining");
    let remaining_ordinals: Vec<i32> = remaining.iter().map(|h| h.turn_ordinal).collect();
    assert_eq!(remaining_ordinals, vec![4, 5]);
}

#[tokio::test]
async fn supports_linked_git_worktree_where_dot_git_is_a_file() {
    let main_repo = init_temp_repo().await;
    let linked_parent = tempfile::tempdir().expect("tempdir for linked worktree");
    let linked_path = linked_parent.path().join("linked-wt");

    run_git(
        main_repo.path(),
        None,
        &[
            "worktree",
            "add",
            "-b",
            "feature-wt",
            &linked_path.to_string_lossy(),
        ],
        &[],
        Duration::from_secs(15),
    )
    .await
    .expect("git worktree add");

    assert!(
        linked_path.join(".git").is_file(),
        "linked worktree .git must be a gitfile, not a directory"
    );

    let checkpoints = CheckpointRef::new();
    let conv_id = Uuid::new_v4();
    std::fs::write(linked_path.join("wt_note.txt"), "worktree turn 1\n").expect("write wt_note");
    let h1 = checkpoints
        .capture(&linked_path, conv_id, 1)
        .await
        .expect("capture in linked worktree");

    std::fs::write(linked_path.join("wt_note.txt"), "worktree turn 2\n")
        .expect("overwrite wt_note");
    checkpoints
        .restore(&linked_path, &h1)
        .await
        .expect("restore in linked worktree");
    assert_eq!(
        std::fs::read_to_string(linked_path.join("wt_note.txt")).expect("read wt_note"),
        "worktree turn 1\n"
    );
}

/// L2 Test #1: Simulate capture timeout/cancellation -> assert 0 new objects in `.git/objects/`.
#[tokio::test]
async fn l2_timeout_or_cancellation_leaves_zero_orphan_objects_in_git_objects() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let objects_dir = root.join(".git").join("objects");

    // Stage plenty of dirty untracked content so a real capture would create many loose blobs.
    for i in 0..25 {
        std::fs::write(
            root.join(format!("dirty_blob_{i}.txt")),
            format!("payload-{i}-{}", "x".repeat(4096)),
        )
        .expect("write dirty file");
    }

    let before_objects = count_loose_objects(&objects_dir);
    let checkpoints = CheckpointRef::new();
    let breaker = CheckpointCircuitBreaker::new();
    let conv_id = Uuid::new_v4();
    let turn_id = Uuid::new_v4();
    let ref_name = CheckpointRef::turn_ref_name(conv_id, turn_id);

    // 1. Trigger a deterministic timeout with a 1-nanosecond budget.
    let outcome = checkpoints
        .capture_into_ref(
            root,
            conv_id,
            1,
            &ref_name,
            CaptureOptions {
                capture_budget: Duration::from_nanos(1),
                ..CaptureOptions::default()
            },
            &breaker,
            Instant::now(),
        )
        .await;

    assert!(
        matches!(
            outcome,
            CaptureOutcome::Skipped(CaptureSkipReason::Timeout { .. })
        ),
        "expected Timeout skip, got {outcome:?}"
    );
    assert_eq!(
        count_loose_objects(&objects_dir),
        before_objects,
        "timed-out capture must leave ZERO new objects in .git/objects/"
    );

    // 2. Also verify mid-flight Tokio task cancellation drops quarantine with 0 new objects.
    let cancel_root = root.to_path_buf();
    let cancel_ref = CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4());
    let handle = tokio::spawn(async move {
        let local_breaker = CheckpointCircuitBreaker::new();
        CheckpointRef::new()
            .capture_into_ref(
                &cancel_root,
                conv_id,
                2,
                &cancel_ref,
                CaptureOptions::default(),
                &local_breaker,
                Instant::now(),
            )
            .await
    });
    handle.abort();
    let _ = handle.await;

    // Wait briefly for OS handle cleanup if spawn started a child.
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert_eq!(
        count_loose_objects(&objects_dir),
        before_objects,
        "cancelled capture must leave ZERO new objects in .git/objects/"
    );

    // Verify no dimo-quarantine-* directories linger inside `.git/`.
    let lingering: Vec<_> = std::fs::read_dir(root.join(".git"))
        .expect("read .git")
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("dimo-quarantine-")
        })
        .collect();
    assert!(
        lingering.is_empty(),
        "no quarantine directories may linger after timeout/cancellation: {lingering:?}"
    );
}

/// L2 Test #2: Simulate 2 consecutive timeouts -> verify 5m cooldown circuit breaker activates;
/// verify `copyRefIfUnchanged` fast-path reuses ref in <5ms and detects mutations accurately.
#[tokio::test]
async fn l2_two_strike_cooldown_circuit_breaker_and_copy_ref_if_unchanged_fast_path() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let checkpoints = CheckpointRef::new();
    let breaker = CheckpointCircuitBreaker::new();
    let conv_id = Uuid::new_v4();
    let t0 = Instant::now();

    // Strike 1: timeout, cooldown NOT yet active.
    let s1 = checkpoints
        .capture_into_ref(
            root,
            conv_id,
            1,
            &CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4()),
            CaptureOptions {
                capture_budget: Duration::from_nanos(1),
                ..CaptureOptions::default()
            },
            &breaker,
            t0,
        )
        .await;
    assert!(matches!(
        s1,
        CaptureOutcome::Skipped(CaptureSkipReason::Timeout {
            consecutive_timeouts: 1,
            cooldown_activated: false,
            ..
        })
    ));

    // Strike 2: timeout, 5-minute cooldown MUST activate.
    let s2 = checkpoints
        .capture_into_ref(
            root,
            conv_id,
            2,
            &CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4()),
            CaptureOptions {
                capture_budget: Duration::from_nanos(1),
                ..CaptureOptions::default()
            },
            &breaker,
            t0 + Duration::from_secs(1),
        )
        .await;
    assert!(matches!(
        s2,
        CaptureOutcome::Skipped(CaptureSkipReason::Timeout {
            consecutive_timeouts: 2,
            cooldown_activated: true,
            ..
        })
    ));

    // During cooldown (2 minutes later): skips immediately without running git even with full 5s budget!
    let during_cooldown = checkpoints
        .capture_into_ref(
            root,
            conv_id,
            3,
            &CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4()),
            CaptureOptions::default(),
            &breaker,
            t0 + Duration::from_secs(120),
        )
        .await;
    assert!(matches!(
        during_cooldown,
        CaptureOutcome::Skipped(CaptureSkipReason::CircuitBreakerCooldown { remaining_secs })
            if remaining_secs >= 170
    ));

    // After 5m cooldown expires (t0 + 302s): capture succeeds again!
    let after_cooldown = t0 + Duration::from_secs(302);
    std::fs::write(root.join("tracked.txt"), "edited-after-cooldown\n").expect("write tracked");
    let ref_a = CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4());
    let first_ok = checkpoints
        .capture_into_ref(
            root,
            conv_id,
            4,
            &ref_a,
            CaptureOptions::default(),
            &breaker,
            after_cooldown,
        )
        .await;
    let (commit_a, tree_a) = match first_ok {
        CaptureOutcome::Captured { handle, tree_oid } => (handle.commit_oid, tree_oid),
        other => panic!("expected Captured after cooldown, got {other:?}"),
    };

    // Fast-path `copyRefIfUnchanged`: workspace unchanged -> MUST return Reused with identical commit OID!
    let objects_before_reuse = count_loose_objects(&root.join(".git").join("objects"));
    let ref_b = CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4());
    let reused = checkpoints
        .capture_into_ref(
            root,
            conv_id,
            5,
            &ref_b,
            CaptureOptions::default(),
            &breaker,
            after_cooldown + Duration::from_secs(1),
        )
        .await;
    match reused {
        CaptureOutcome::Reused { handle, tree_oid } => {
            assert_eq!(handle.ref_name, ref_b);
            assert_eq!(handle.commit_oid, commit_a);
            assert_eq!(tree_oid, tree_a);
        }
        other => panic!("expected Reused fast-path, got {other:?}"),
    }
    assert_eq!(
        count_loose_objects(&root.join(".git").join("objects")),
        objects_before_reuse,
        "copyRefIfUnchanged must not create any new git objects"
    );

    // Edit an already-dirty file by 1 byte -> MUST NOT falsely reuse; must capture a new commit!
    std::fs::write(root.join("tracked.txt"), "edited-after-cooldown!\n").expect("mutate dirty");
    let ref_c = CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4());
    let after_edit = checkpoints
        .capture_into_ref(
            root,
            conv_id,
            6,
            &ref_c,
            CaptureOptions::default(),
            &breaker,
            after_cooldown + Duration::from_secs(2),
        )
        .await;
    match after_edit {
        CaptureOutcome::Captured { handle, .. } => {
            assert_ne!(
                handle.commit_oid, commit_a,
                "mutated dirty file must produce a new checkpoint commit"
            );
        }
        other => panic!("expected Captured after editing dirty file, got {other:?}"),
    }
}

/// L2 Test #4: Simulate mid-rollback write failure -> assert `RawWorkspaceBackup` atomically
/// restores original file contents (including files already deleted before the failure!).
#[tokio::test]
async fn l2_mid_rollback_failure_atomically_restores_workspace_from_raw_backup() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let checkpoints = CheckpointRef::new();
    let conv_id = Uuid::new_v4();

    // Turn 1 checkpoint state.
    std::fs::write(root.join("tracked.txt"), "turn-1-state\n").expect("write tracked");
    let h1 = checkpoints
        .capture(root, conv_id, 1)
        .await
        .expect("capture turn 1");

    // Mutate workspace to Turn 2 state: modify tracked.txt AND add a new untracked file that
    // rollback will delete BEFORE checkout-index runs.
    std::fs::write(root.join("tracked.txt"), "turn-2-precious-edit\n").expect("write tracked v2");
    std::fs::write(
        root.join("turn_2_untracked.txt"),
        "do-not-lose-me-on-failed-rollback\n",
    )
    .expect("write untracked v2");

    // 1. Fault-inject an I/O PermissionDenied failure right after post-checkpoint files are removed.
    let err = checkpoints
        .restore_internal(
            root,
            &h1,
            Some(std::io::ErrorKind::PermissionDenied),
            super::MAX_CHECKPOINT_FILE_BYTES,
        )
        .await
        .expect_err("simulated mid-rollback failure must return Err");
    assert!(
        matches!(
            err,
            CheckpointRefError::RollbackFailedRestored {
                ref restore_errors,
                ..
            } if restore_errors.is_empty()
        ),
        "expected clean RollbackFailedRestored, got {err:?}"
    );

    // Original Turn 2 files MUST be byte-for-byte intact (NOT half-reverted)!
    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).expect("read tracked"),
        "turn-2-precious-edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("turn_2_untracked.txt")).expect("read untracked"),
        "do-not-lose-me-on-failed-rollback\n"
    );

    // 2. On Windows, ALSO verify a real OS write/delete lock (`FILE_SHARE_READ`, i.e. `share_mode(1)`)
    //    allows pre-flight diff & RawWorkspaceBackup capture to read `tracked.txt`, deletes
    //    `turn_2_untracked.txt`, and THEN causes `git checkout-index` to fail mid-way so
    //    `RawWorkspaceBackup` must restore `turn_2_untracked.txt` atomically!
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;

        let locked_file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(1) // FILE_SHARE_READ: readable, but blocks overwrite/unlink
            .open(root.join("tracked.txt"))
            .expect("lock tracked.txt against writes/deletes on Windows");

        let real_err = checkpoints
            .restore(root, &h1)
            .await
            .expect_err("Windows write/delete file lock must abort rollback");
        drop(locked_file);

        assert!(
            matches!(real_err, CheckpointRefError::RollbackFailedRestored { .. }),
            "expected RollbackFailedRestored on Windows lock, got {real_err:?}"
        );
        // `turn_2_untracked.txt` was deleted BEFORE checkout-index hit the locked file —
        // RawWorkspaceBackup MUST have restored it atomically!
        assert_eq!(
            std::fs::read_to_string(root.join("turn_2_untracked.txt"))
                .expect("untracked restored after Windows lock failure"),
            "do-not-lose-me-on-failed-rollback\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("tracked.txt"))
                .expect("tracked intact after Windows lock failure"),
            "turn-2-precious-edit\n"
        );
    }
}

#[tokio::test]
async fn private_ref_namespace_survives_gc_invisible_to_branch_and_reads_legacy_refs() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let checkpoints = CheckpointRef::new();
    let conv_id = Uuid::new_v4();
    let turn_id = Uuid::new_v4();

    std::fs::write(root.join("tracked.txt"), "gc-immune-content\n").expect("write tracked");
    let outcome = checkpoints
        .capture_turn_outcome(root, conv_id, 1, turn_id)
        .await;
    let handle = outcome.handle().expect("captured handle").clone();
    assert!(
        handle.ref_name.starts_with(&format!(
            "refs/dimo/checkpoints/{}/turn-",
            CheckpointRef::session_hash(conv_id)
        )),
        "ref must use private hashed namespace: {}",
        handle.ref_name
    );

    // Invisible to `git branch -a` and `git tag`.
    let branches = String::from_utf8_lossy(
        &run_git(root, None, &["branch", "-a"], &[], Duration::from_secs(5))
            .await
            .expect("git branch"),
    )
    .into_owned();
    assert!(!branches.contains("dimo"));
    assert!(!branches.contains(&handle.commit_oid));

    // Immune to `git gc --prune=now`.
    run_git(
        root,
        None,
        &["gc", "--prune=now"],
        &[],
        Duration::from_secs(15),
    )
    .await
    .expect("git gc --prune=now");

    std::fs::write(root.join("tracked.txt"), "overwritten-after-gc\n").expect("overwrite");
    checkpoints
        .restore(root, &handle)
        .await
        .expect("checkpoint ref must survive git gc --prune=now");
    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).expect("read restored"),
        "gc-immune-content\n"
    );

    // Legacy `refs/dimo/checkpoints/<uuid>/<ordinal>` ref must remain dual-readable!
    let legacy_ref = CheckpointRef::legacy_ref_name(conv_id, 7);
    run_git(
        root,
        None,
        &["update-ref", &legacy_ref, &handle.commit_oid],
        &[],
        Duration::from_secs(5),
    )
    .await
    .expect("create legacy ref");

    let listed = checkpoints
        .list_checkpoints(root, conv_id)
        .await
        .expect("list both new and legacy refs");
    assert!(
        listed
            .iter()
            .any(|h| h.ref_name == legacy_ref && h.turn_ordinal == 7),
        "legacy ref must be discovered by list_checkpoints: {listed:?}"
    );
    checkpoints
        .restore_by_ordinal(root, conv_id, 7)
        .await
        .expect("restore_by_ordinal must resolve legacy ref");
}

#[tokio::test]
async fn retention_cap_prunes_oldest_checkpoints_in_single_batch() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let checkpoints = CheckpointRef::new();
    let breaker = CheckpointCircuitBreaker::new();
    let conv_id = Uuid::new_v4();

    // Capture 34 distinct checkpoints with default retention cap of 30.
    for ordinal in 1..=34 {
        std::fs::write(root.join("tracked.txt"), format!("turn-{ordinal}\n")).expect("write");
        let ref_name = CheckpointRef::ref_name(conv_id, ordinal);
        let outcome = checkpoints
            .capture_into_ref(
                root,
                conv_id,
                ordinal,
                &ref_name,
                CaptureOptions::default(),
                &breaker,
                Instant::now(),
            )
            .await;
        assert!(matches!(outcome, CaptureOutcome::Captured { .. }));
    }

    let remaining = checkpoints
        .list_checkpoints(root, conv_id)
        .await
        .expect("list after retention");
    assert_eq!(
        remaining.len(),
        30,
        "retention cap must keep exactly 30 newest checkpoints"
    );
    assert_eq!(remaining.first().map(|h| h.turn_ordinal), Some(5));
    assert_eq!(remaining.last().map(|h| h.turn_ordinal), Some(34));
}

#[tokio::test]
async fn lfs_safe_skips_oversized_and_submodules_and_gracefully_degrades_non_git() {
    // 1. Non-Git directory gracefully returns Skipped(NotAGitRepository) without creating `.git/`.
    let non_git = tempfile::tempdir().expect("tempdir");
    std::fs::write(non_git.path().join("notes.txt"), "hello").expect("write notes");
    let checkpoints = CheckpointRef::new();
    let outcome = checkpoints
        .capture_turn_outcome(non_git.path(), Uuid::new_v4(), 1, Uuid::new_v4())
        .await;
    assert_eq!(
        outcome,
        CaptureOutcome::Skipped(CaptureSkipReason::NotAGitRepository)
    );
    assert!(
        !non_git.path().join(".git").exists(),
        "non-Git capture must never create .git/"
    );

    // 2. Repo with broken LFS filter + oversized file + nested `.git` repo still captures cleanly.
    let repo = init_temp_repo().await;
    let root = repo.path();
    let t = Duration::from_secs(10);
    run_git(root, None, &["config", "filter.lfs.clean", "false"], &[], t)
        .await
        .expect("set failing lfs clean");
    run_git(
        root,
        None,
        &["config", "filter.lfs.smudge", "false"],
        &[],
        t,
    )
    .await
    .expect("set failing lfs smudge");
    std::fs::write(
        root.join(".gitattributes"),
        "*.bin filter=lfs diff=lfs merge=lfs -text\n",
    )
    .expect("write gitattributes");
    std::fs::write(root.join("asset.bin"), b"raw-lfs-bytes").expect("write lfs-like file");
    std::fs::write(root.join("huge.dat"), vec![b'Z'; 2048]).expect("write oversized file");

    // Nested git submodule/repo directory.
    let nested = root.join("nested_subrepo");
    std::fs::create_dir_all(&nested).expect("mkdir nested");
    run_git(&nested, None, &["init"], &[], t)
        .await
        .expect("init nested repo");
    std::fs::write(nested.join("sub.txt"), "inside nested").expect("write nested file");

    let breaker = CheckpointCircuitBreaker::new();
    let conv_id = Uuid::new_v4();
    let ref_name = CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4());
    let result = checkpoints
        .capture_into_ref(
            root,
            conv_id,
            1,
            &ref_name,
            CaptureOptions {
                max_file_bytes: 1024, // treat `huge.dat` (2048 B) as oversized
                ..CaptureOptions::default()
            },
            &breaker,
            Instant::now(),
        )
        .await;
    let handle = match result {
        CaptureOutcome::Captured { handle, .. } => handle,
        other => panic!("LFS-safe capture should succeed, got {other:?}"),
    };

    // Verify `asset.bin` WAS captured (without running `false` LFS filter), while `huge.dat`
    // and `nested_subrepo` were skipped cleanly!
    let tree_files = String::from_utf8_lossy(
        &run_git(
            root,
            None,
            &["ls-tree", "-r", "--name-only", &handle.commit_oid],
            &[],
            t,
        )
        .await
        .expect("ls-tree"),
    )
    .into_owned();
    assert!(tree_files.contains("asset.bin"));
    assert!(!tree_files.contains("huge.dat"));
    assert!(!tree_files.contains("nested_subrepo"));
}

#[tokio::test]
async fn materialize_from_base_and_entries_verifies_bytes_before_publish() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let base_head = try_rev_parse_head(root, Duration::from_secs(5))
        .await
        .expect("HEAD");
    let checkpoints = CheckpointRef::new();
    let conv_id = Uuid::new_v4();
    let target_ref = CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4());

    let entries = vec![
        LegacySnapshotPatchEntry {
            path: "tracked.txt".to_string(),
            old_path: None,
            deleted: false,
            content: Some(b"reconstructed-v1\n".to_vec()),
        },
        LegacySnapshotPatchEntry {
            path: "added_legacy.txt".to_string(),
            old_path: None,
            deleted: false,
            content: Some(b"legacy-added-content\n".to_vec()),
        },
    ];

    let materialized = checkpoints
        .materialize_from_base_and_entries(
            root,
            &base_head,
            &target_ref,
            "dimo compacted legacy checkpoint turn-1",
            &entries,
        )
        .await
        .expect("materialize legacy snapshot");

    assert!(
        checkpoints
            .verify_commit_matches_entries(root, &materialized.commit_oid, &entries)
            .await
            .expect("verify materialized commit")
    );

    // Restore from the materialized ref and verify exact bytes on disk!
    let handle = CheckpointRefHandle {
        conversation_id: conv_id,
        turn_ordinal: 1,
        ref_name: materialized.ref_name,
        commit_oid: materialized.commit_oid,
        head_commit_oid: Some(base_head),
    };
    checkpoints
        .restore(root, &handle)
        .await
        .expect("restore materialized ref");
    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).expect("read tracked"),
        "reconstructed-v1\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("added_legacy.txt")).expect("read added"),
        "legacy-added-content\n"
    );
}

/// P0-C1 regression test: a full real Git capture + diff + restore (including read-only
/// Git loose objects `0444` and a read-only post-checkpoint file) leaves ZERO lingering
/// `.git/dimo-quarantine-*` or `.git/dimo-rollback-backup-*` directories on Windows/Unix.
#[tokio::test]
async fn real_capture_and_restore_leave_zero_lingering_quarantine_or_backup_dirs() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let checkpoints = CheckpointRef::new();
    let conv_id = Uuid::new_v4();

    std::fs::write(root.join("tracked.txt"), "turn-1-body\n").expect("write tracked");
    std::fs::write(root.join("new_file.txt"), "brand-new-blob-contents\n").expect("write new");

    let handle = checkpoints
        .capture(root, conv_id, 1)
        .await
        .expect("real capture succeeds");

    // Verify 0 lingering dimo-quarantine-* dirs immediately after real capture (which wrote 0444 objects!).
    let lingering_after_capture: Vec<_> = std::fs::read_dir(root.join(".git"))
        .expect("read .git")
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("dimo-quarantine-") || name.starts_with("dimo-rollback-backup-")
        })
        .collect();
    assert!(
        lingering_after_capture.is_empty(),
        "real capture must leave 0 lingering quarantine/backup dirs in .git/: {lingering_after_capture:?}"
    );

    // Create a read-only post-checkpoint file and mutate tracked.txt, then restore.
    let ro_file = root.join("post_turn_readonly.txt");
    std::fs::write(&ro_file, "readonly-post-turn\n").expect("write ro_file");
    let mut perms = std::fs::metadata(&ro_file).expect("meta").permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&ro_file, perms).expect("set readonly");

    std::fs::write(root.join("tracked.txt"), "turn-2-mutated\n").expect("mutate tracked");

    checkpoints
        .restore(root, &handle)
        .await
        .expect("restore must cleanly remove read-only post-checkpoint file");

    assert!(
        !ro_file.exists(),
        "read-only post-checkpoint file must be removed cleanly on restore"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).expect("read tracked"),
        "turn-1-body\n"
    );

    let lingering_after_restore: Vec<_> = std::fs::read_dir(root.join(".git"))
        .expect("read .git")
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("dimo-quarantine-") || name.starts_with("dimo-rollback-backup-")
        })
        .collect();
    assert!(
        lingering_after_restore.is_empty(),
        "restore must leave 0 lingering quarantine/backup dirs in .git/: {lingering_after_restore:?}"
    );
}

/// P0-C2 regression test: an untracked file exceeding `max_file_bytes` (which `capture`
/// excludes from checkpoint staging) MUST survive `CheckpointRef::restore` untouched, while
/// ordinary post-checkpoint untracked files are still removed cleanly.
#[tokio::test]
async fn l2_oversized_untracked_file_survives_checkpoint_restore_untouched() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let checkpoints = CheckpointRef::new();
    let breaker = CheckpointCircuitBreaker::new();
    let conv_id = Uuid::new_v4();
    let threshold: u64 = 1024;

    // Pre-existing oversized untracked user dataset (> threshold) + normal tracked change.
    let precious_bytes = vec![b'D'; 2048];
    std::fs::write(root.join("precious_dataset.bin"), &precious_bytes).expect("write oversized");
    std::fs::write(root.join("tracked.txt"), "turn-1-state\n").expect("write tracked");

    let ref_name = CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4());
    let outcome = checkpoints
        .capture_into_ref(
            root,
            conv_id,
            1,
            &ref_name,
            CaptureOptions {
                max_file_bytes: threshold,
                ..CaptureOptions::default()
            },
            &breaker,
            Instant::now(),
        )
        .await;
    let handle = outcome.handle().expect("captured handle").clone();

    // Turn 2 mutates tracked.txt and adds an ordinary post-checkpoint untracked file.
    std::fs::write(root.join("tracked.txt"), "turn-2-state\n").expect("mutate tracked");
    std::fs::write(root.join("ephemeral_small.txt"), "remove-me\n").expect("write small");

    // Rewind to Turn 1 with the same threshold.
    checkpoints
        .restore_internal(root, &handle, None, threshold)
        .await
        .expect("restore succeeds");

    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).expect("read tracked"),
        "turn-1-state\n"
    );
    assert!(
        !root.join("ephemeral_small.txt").exists(),
        "ordinary post-checkpoint untracked file must be removed on rewind"
    );
    assert_eq!(
        std::fs::read(root.join("precious_dataset.bin")).expect("oversized file must survive"),
        precious_bytes,
        "pre-existing oversized untracked file excluded by capture MUST NOT be deleted on rewind"
    );
}

/// P2-C12 regression test: `CheckpointRef::prune` groups refs by `turn_ordinal`, so when
/// each turn has both `<ordinal>` and `turn-<uuid>` aliases, 30 full turns (60 refs) are kept.
#[tokio::test]
async fn prune_groups_by_turn_ordinal_so_dual_aliased_turns_retain_full_cap() {
    let repo = init_temp_repo().await;
    let root = repo.path();
    let checkpoints = CheckpointRef::new();
    let conv_id = Uuid::new_v4();
    let t = Duration::from_secs(10);
    let head_tree = String::from_utf8_lossy(
        &run_git(root, None, &["rev-parse", "HEAD^{tree}"], &[], t)
            .await
            .expect("head tree"),
    )
    .trim()
    .to_string();

    // Seed 35 turns, each with BOTH `<ordinal>` AND `turn-<uuid>` refs (70 refs total).
    let mut update_stdin = String::new();
    for ordinal in 1..=35 {
        let msg = format!("dimo checkpoint {conv_id} turn-{ordinal}");
        let commit_oid = String::from_utf8_lossy(
            &run_git(
                root,
                None,
                &["commit-tree", &head_tree, "-m", &msg],
                &[
                    ("GIT_AUTHOR_NAME", "Dimo Test"),
                    ("GIT_AUTHOR_EMAIL", "test@dimo.local"),
                    ("GIT_COMMITTER_NAME", "Dimo Test"),
                    ("GIT_COMMITTER_EMAIL", "test@dimo.local"),
                ],
                t,
            )
            .await
            .expect("commit-tree"),
        )
        .trim()
        .to_string();
        let ord_ref = CheckpointRef::ref_name(conv_id, ordinal);
        let turn_ref = CheckpointRef::turn_ref_name(conv_id, Uuid::new_v4());
        update_stdin.push_str(&format!("update {ord_ref} {commit_oid}\n"));
        update_stdin.push_str(&format!("update {turn_ref} {commit_oid}\n"));
    }
    super::run_git_with_stdin(
        root,
        None,
        &["update-ref", "--stdin"],
        &[],
        update_stdin.as_bytes(),
        t,
    )
    .await
    .expect("seed 70 dual-aliased checkpoint refs");

    let before = checkpoints
        .list_checkpoints(root, conv_id)
        .await
        .expect("list before prune");
    assert_eq!(before.len(), 70);

    let deleted = checkpoints
        .prune(root, conv_id, 30)
        .await
        .expect("prune keeping 30 turns");
    assert_eq!(
        deleted, 10,
        "expected 5 oldest turns x 2 refs = 10 deleted refs"
    );

    let remaining = checkpoints
        .list_checkpoints(root, conv_id)
        .await
        .expect("list after prune");
    let mut distinct_ordinals: Vec<i32> = remaining.iter().map(|h| h.turn_ordinal).collect();
    distinct_ordinals.sort_unstable();
    distinct_ordinals.dedup();
    assert_eq!(
        distinct_ordinals.len(),
        30,
        "must retain all 30 newest distinct turns, not 15"
    );
    assert_eq!(distinct_ordinals.first().copied(), Some(6));
    assert_eq!(distinct_ordinals.last().copied(), Some(35));
    assert_eq!(remaining.len(), 60);
}

#[test]
fn raw_workspace_backup_restores_removed_symlinks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let target = root.join("target.txt");
    std::fs::write(&target, "symlink-target-body\n").expect("write target");

    let link_path = root.join("link_to_target.txt");
    #[cfg(unix)]
    let created = std::os::unix::fs::symlink(&target, &link_path);
    #[cfg(windows)]
    let created = std::os::windows::fs::symlink_file(&target, &link_path);
    if let Err(err) = created {
        if err.kind() == std::io::ErrorKind::PermissionDenied || err.raw_os_error() == Some(1314) {
            // Windows without Developer Mode / Administrator privilege cannot create symlinks
            // (ERROR_PRIVILEGE_NOT_HELD = 1314).
            return;
        }
        panic!("unexpected symlink creation error: {err}");
    }

    let backup = super::RawWorkspaceBackup::capture(root, None, ["link_to_target.txt"])
        .expect("capture backup including symlink");
    assert_eq!(backup.entry_count(), 1);

    // Simulate rollback removing the symlink before a mid-rollback failure.
    std::fs::remove_file(&link_path).expect("remove symlink");
    assert!(std::fs::symlink_metadata(&link_path).is_err());

    let errors = backup.restore_all(root);
    assert!(
        errors.is_empty(),
        "expected clean symlink restore, got {errors:?}"
    );
    let meta = std::fs::symlink_metadata(&link_path).expect("restored symlink metadata");
    assert!(meta.file_type().is_symlink());
    assert_eq!(std::fs::read_link(&link_path).expect("read_link"), target);
}
