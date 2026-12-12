use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::*;

fn write_db(dir: &Path, bytes: usize) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("db.sqlite"), vec![0u8; bytes]).unwrap();
}

async fn create_test_sqlite(dir: &Path, conversations: &[&str], pad_wal_bytes: usize) {
    std::fs::create_dir_all(dir).unwrap();
    let db_path = dir.join("db.sqlite");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&db_path)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::query("CREATE TABLE conversations (id TEXT PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE projects (id TEXT PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    for id in conversations {
        sqlx::query("INSERT INTO conversations (id) VALUES (?1)")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    pool.close().await;
    if pad_wal_bytes > 0 {
        std::fs::write(dir.join("db.sqlite-wal"), vec![0u8; pad_wal_bytes]).unwrap();
    }
}

fn adoption(root: &Path) -> LegacyDataDirAdoption {
    LegacyDataDirAdoption {
        legacy_dir: root.join("roaming").join("data"),
        target_dir: root.join("install").join("data"),
    }
}

#[test]
fn legacy_data_moves_into_an_empty_install_dir() {
    let root = tempfile::tempdir().unwrap();
    let dirs = adoption(root.path());
    write_db(&dirs.legacy_dir, 64);
    std::fs::write(dirs.legacy_dir.join("settings.json"), b"{}").unwrap();
    std::fs::create_dir_all(&dirs.target_dir).unwrap();

    let MoveResult::Moved { superseded } =
        move_into_target(&dirs.legacy_dir, &dirs.target_dir).unwrap()
    else {
        panic!("legacy data should move");
    };
    assert_eq!(superseded, None);
    assert!(!dirs.legacy_dir.exists());
    assert_eq!(database_size(&dirs.target_dir), 64);
    assert!(dirs.target_dir.join("settings.json").is_file());
}

#[test]
fn a_smaller_install_dir_database_is_set_aside_not_deleted() {
    let root = tempfile::tempdir().unwrap();
    let dirs = adoption(root.path());
    write_db(&dirs.legacy_dir, 4096);
    write_db(&dirs.target_dir, 16);

    let MoveResult::Moved { superseded } =
        move_into_target(&dirs.legacy_dir, &dirs.target_dir).unwrap()
    else {
        panic!("larger legacy database should win");
    };
    let superseded = superseded.expect("existing target kept aside");
    assert_eq!(database_size(&superseded), 16);
    assert_eq!(database_size(&dirs.target_dir), 4096);
    assert!(!dirs.legacy_dir.exists());
}

#[test]
fn a_larger_install_dir_database_stays_and_legacy_is_set_aside() {
    let root = tempfile::tempdir().unwrap();
    let dirs = adoption(root.path());
    write_db(&dirs.legacy_dir, 16);
    write_db(&dirs.target_dir, 4096);

    let MoveResult::KeptTarget { superseded } =
        move_into_target(&dirs.legacy_dir, &dirs.target_dir).unwrap()
    else {
        panic!("larger target database should stay");
    };
    assert_eq!(database_size(&superseded), 16);
    assert_eq!(database_size(&dirs.target_dir), 4096);
    assert!(!dirs.legacy_dir.exists());
}

#[tokio::test]
async fn populated_vibex_db_beats_larger_empty_target_and_preserves_onboarding() {
    let root = tempfile::tempdir().unwrap();
    let dirs = adoption(root.path());
    create_test_sqlite(&dirs.legacy_dir, &["conv-1", "conv-2"], 0).await;
    create_test_sqlite(&dirs.target_dir, &[], 512 * 1024).await;
    std::fs::write(
        dirs.target_dir.join("settings.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "application": {
                "disclaimer_acknowledged": false,
                "onboarding_acknowledged": false,
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let outcome = adopt(&dirs).await;
    let DataDirAdoptionOutcome::Moved {
        target_dir,
        superseded,
        ..
    } = outcome
    else {
        panic!("populated legacy database should beat empty target: {outcome:?}");
    };
    assert!(superseded.is_some());
    let summary = db::inspect_sqlite_content_summary(&target_dir.join("db.sqlite"))
        .await
        .unwrap();
    assert_eq!(summary.conversation_count, 2);

    let migrated_config =
        services::services::config::load_config_from_file(&target_dir.join("settings.json")).await;
    assert!(migrated_config.disclaimer_acknowledged);
    assert!(migrated_config.onboarding_acknowledged);
}

#[tokio::test]
async fn select_best_adoption_prefers_populated_candidate_over_empty_larger_candidate() {
    let root = tempfile::tempdir().unwrap();
    let target_dir = root.path().join("dimo").join("data");
    let empty_candidate = root.path().join("vibex-roaming").join("data");
    let active_candidate = root.path().join("vibex-install").join("data");

    create_test_sqlite(&empty_candidate, &[], 256 * 1024).await;
    create_test_sqlite(&active_candidate, &["conv-a"], 0).await;

    let chosen = select_best_adoption(vec![
        LegacyDataDirAdoption {
            legacy_dir: empty_candidate,
            target_dir: target_dir.clone(),
        },
        LegacyDataDirAdoption {
            legacy_dir: active_candidate.clone(),
            target_dir,
        },
    ])
    .await
    .expect("chosen adoption");

    assert_eq!(chosen.legacy_dir, active_candidate);
}

#[test]
fn worktrees_are_found_one_and_two_levels_deep() {
    let root = tempfile::tempdir().unwrap();
    let flat = root.path().join("ws-a");
    let nested = root.path().join("ws-b").join("Repo");
    for dir in [&flat, &nested] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(".git"), b"gitdir: x").unwrap();
    }
    let mut found = linked_worktrees(root.path());
    found.sort();
    assert_eq!(found, vec![flat, nested]);
}

#[tokio::test]
async fn adopt_ranked_moves_every_candidate_and_keeps_the_active_database() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("stable");
    let weak = root.path().join("empty-large");
    let strong = root.path().join("populated");
    create_test_sqlite(&weak, &[], 256 * 1024).await;
    create_test_sqlite(&strong, &["conv-a"], 0).await;

    let outcomes = adopt_ranked(vec![
        LegacyDataDirAdoption {
            legacy_dir: weak.clone(),
            target_dir: target.clone(),
        },
        LegacyDataDirAdoption {
            legacy_dir: strong.clone(),
            target_dir: target.clone(),
        },
    ])
    .await;

    assert_eq!(outcomes.len(), 2);
    assert!(!strong.exists());
    assert!(!weak.exists());
    let summary = db::inspect_sqlite_content_summary(&target.join("db.sqlite"))
        .await
        .expect("stable database");
    assert_eq!(summary.conversation_count, 1);
}

#[tokio::test]
async fn weaker_install_copies_are_preserved_beside_the_stable_directory() {
    let root = tempfile::tempdir().unwrap();
    let exe_dir = root.path().join("Dimo.app").join("Contents").join("MacOS");
    std::fs::create_dir_all(&exe_dir).unwrap();
    let data = exe_dir.join("data");
    let aside = exe_dir.join("data.superseded-20261118-120000");
    create_test_sqlite(&data, &["older-copy"], 64).await;
    create_test_sqlite(&aside, &[], 32).await;
    let stable = root.path().join("AppSupport").join("app.dimo.dimo");
    create_test_sqlite(&stable, &["kept-1", "kept-2"], 0).await;

    let outcomes = preserve_weaker_install_copies(&exe_dir, &stable, &[]).await;

    assert_eq!(outcomes.len(), 1);
    assert!(matches!(
        outcomes.as_slice(),
        [DataDirAdoptionOutcome::PreservedInstallCopy { .. }]
    ));
    assert!(!data.exists());
    // Already-superseded siblings must never be re-preserved into
    // `.superseded-*.preserved-*`.
    assert!(aside.exists());
    let summary = db::inspect_sqlite_content_summary(&stable.join("db.sqlite"))
        .await
        .expect("live database");
    assert_eq!(summary.conversation_count, 2);
    let preserved: Vec<_> = std::fs::read_dir(stable.parent().unwrap())
        .unwrap()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(".preserved-"))
        })
        .collect();
    assert_eq!(preserved.len(), 1);
    assert!(preserved.iter().all(|dir| {
        dir.join("db.sqlite").is_file()
            && !dir
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains(".superseded-")
    }));
}

#[tokio::test]
async fn a_more_active_install_database_is_not_parked_away_from_its_path() {
    let root = tempfile::tempdir().unwrap();
    let exe_dir = root.path().join("MacOS");
    std::fs::create_dir_all(&exe_dir).unwrap();
    let data = exe_dir.join("data");
    create_test_sqlite(&data, &["real-session"], 0).await;
    let stable = root.path().join("AppSupport").join("app.dimo.dimo");
    create_test_sqlite(&stable, &[], 4096).await;

    let outcomes = preserve_weaker_install_copies(&exe_dir, &stable, &[]).await;

    assert!(matches!(
        outcomes.as_slice(),
        [DataDirAdoptionOutcome::InstallCopyRemains { .. }]
    ));
    assert!(data.join("db.sqlite").is_file());
    assert_eq!(
        std::fs::read_dir(stable.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|entry| { entry.file_name().to_string_lossy().contains(".preserved-") })
            .count(),
        0
    );
}

#[tokio::test]
async fn the_only_database_is_not_moved_into_a_preserved_folder() {
    let root = tempfile::tempdir().unwrap();
    let exe_dir = root.path().join("MacOS");
    std::fs::create_dir_all(&exe_dir).unwrap();
    let data = exe_dir.join("data");
    create_test_sqlite(&data, &["only-copy"], 0).await;
    let stable = root.path().join("AppSupport").join("app.dimo.dimo");
    std::fs::create_dir_all(&stable).unwrap();

    let outcomes = preserve_weaker_install_copies(&exe_dir, &stable, &[]).await;

    assert!(matches!(
        outcomes.as_slice(),
        [DataDirAdoptionOutcome::InstallCopyRemains { .. }]
    ));
    assert!(data.join("db.sqlite").is_file());
    assert!(!stable.join("db.sqlite").is_file());
}

#[tokio::test]
async fn an_install_copy_is_preserved_when_the_live_directory_is_explicit() {
    let root = tempfile::tempdir().unwrap();
    let exe_dir = root.path().join("MacOS");
    std::fs::create_dir_all(&exe_dir).unwrap();
    let data = exe_dir.join("data");
    create_test_sqlite(&data, &["old"], 0).await;
    let stable = root.path().join("AppSupport").join("app.dimo.dimo");
    std::fs::create_dir_all(&stable).unwrap();
    let custom = root.path().join("custom");
    create_test_sqlite(&custom, &["live"], 0).await;

    let outcomes =
        preserve_weaker_install_copies(&exe_dir, &stable, std::slice::from_ref(&custom)).await;

    assert!(matches!(
        outcomes.as_slice(),
        [DataDirAdoptionOutcome::PreservedInstallCopy { .. }]
    ));
    assert!(!data.exists());
    assert!(custom.join("db.sqlite").is_file());
    let summary = db::inspect_sqlite_content_summary(&custom.join("db.sqlite"))
        .await
        .expect("custom database");
    assert_eq!(summary.conversation_count, 1);
}

#[tokio::test]
async fn an_explicit_data_directory_inside_the_install_tree_is_not_moved() {
    let root = tempfile::tempdir().unwrap();
    let exe_dir = root.path().join("MacOS");
    std::fs::create_dir_all(&exe_dir).unwrap();
    let data = exe_dir.join("data");
    create_test_sqlite(&data, &["live"], 0).await;
    let stable = root.path().join("AppSupport").join("app.dimo.dimo");
    std::fs::create_dir_all(&stable).unwrap();

    let outcomes =
        preserve_weaker_install_copies(&exe_dir, &stable, std::slice::from_ref(&data)).await;

    assert!(outcomes.is_empty());
    assert!(data.join("db.sqlite").is_file());
}

#[test]
fn macos_bundle_update_would_delete_a_database_left_beside_the_executable() {
    let root = tempfile::tempdir().unwrap();
    let exe_dir = root.path().join("Dimo.app").join("Contents").join("MacOS");
    std::fs::create_dir_all(&exe_dir).unwrap();
    let data = exe_dir.join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("db.sqlite"), b"x").unwrap();
    let exe = exe_dir.join("dimo");

    assert_eq!(
        database_update_would_delete(true, &exe).as_deref(),
        Some(data.as_path())
    );
    assert!(database_update_would_delete(false, &exe).is_none());
}

#[tokio::test]
async fn evacuate_does_not_touch_the_machine_from_a_test_build() {
    assert!(evacuate_user_data_before_app_update().await.is_ok());
}

#[cfg(windows)]
#[tokio::test]
async fn locked_sqlite_in_legacy_dir_is_opened_in_place_instead_of_raw_copied() {
    let root = tempfile::tempdir().unwrap();
    let dirs = adoption(root.path());
    create_test_sqlite(&dirs.legacy_dir, &["conv-1", "conv-2"], 1024).await;
    create_test_sqlite(&dirs.target_dir, &[], 64).await;

    // Hold an open SQLite handle on legacy_dir/db.sqlite simulating a still-exiting
    // predecessor/companion process during Windows update restart.
    let held_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dirs.legacy_dir.join("db.sqlite"))
        .unwrap();

    assert!(sqlite_files_have_open_handles(&dirs.legacy_dir));

    let outcome = adopt(&dirs).await;
    assert!(
        matches!(outcome, DataDirAdoptionOutcome::OpenedInPlace { .. }),
        "expected OpenedInPlace when SQLite files have open handles, got {outcome:?}"
    );
    assert!(dirs.legacy_dir.join("db.sqlite").is_file());
    // Target directory must be restored intact rather than replaced with a torn copy.
    let target_summary = db::inspect_sqlite_content_summary(&dirs.target_dir.join("db.sqlite"))
        .await
        .expect("restored target db");
    assert_eq!(target_summary.conversation_count, 0);

    drop(held_file);
    assert!(!sqlite_files_have_open_handles(&dirs.legacy_dir));
}

#[tokio::test]
async fn adopt_rewrites_plugin_v4_verbatim_paths_and_reconcile_heals_already_adopted_data() {
    let root = tempfile::tempdir().unwrap();
    let dirs = adoption(root.path());
    std::fs::create_dir_all(
        dirs.legacy_dir
            .join("plugins")
            .join("runtimes")
            .join("plugins")
            .join("snapshots")
            .join("dimo.browser"),
    )
    .unwrap();

    let legacy_db = dirs.legacy_dir.join("db.sqlite");
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&legacy_db)
                .create_if_missing(true),
        )
        .await
        .unwrap();
    sqlx::query("CREATE TABLE conversations (id TEXT PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE projects (id TEXT PRIMARY KEY, root_path TEXT NOT NULL DEFAULT '')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO conversations (id) VALUES ('c1')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "CREATE TABLE plugin_packages_v4 (
            publisher TEXT NOT NULL,
            plugin_id TEXT NOT NULL,
            version TEXT NOT NULL,
            package_digest TEXT NOT NULL,
            source_kind TEXT NOT NULL,
            source_path TEXT NOT NULL,
            manifest_json TEXT NOT NULL,
            package_json TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY (publisher, plugin_id, package_digest)
        )",
    )
    .execute(&pool)
    .await
    .unwrap();

    let verbatim_legacy = format!(
        r"\\?\{}\plugins\runtimes\plugins\snapshots\dimo.browser",
        dirs.legacy_dir.to_string_lossy()
    );
    let package_json = serde_json::json!({
        "id": "dimo.browser",
        "source": {
            "kind": "marketplace",
            "path": verbatim_legacy,
        }
    })
    .to_string();
    sqlx::query(
        "INSERT INTO plugin_packages_v4
         (publisher, plugin_id, version, package_digest, source_kind, source_path, manifest_json, package_json, created_at)
         VALUES ('dimo', 'dimo.browser', '1.0.0', 'd1', 'marketplace', ?1, '{}', ?2, '2026-01-01')",
    )
    .bind(&verbatim_legacy)
    .bind(&package_json)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;

    let outcome = adopt(&dirs).await;
    assert!(matches!(outcome, DataDirAdoptionOutcome::Moved { .. }));

    let target_snapshot = dirs
        .target_dir
        .join("plugins")
        .join("runtimes")
        .join("plugins")
        .join("snapshots")
        .join("dimo.browser");
    let check_pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(dirs.target_dir.join("db.sqlite")))
        .await
        .unwrap();
    let (source_path, raw_json): (String, String) = sqlx::query_as(
        "SELECT source_path, package_json FROM plugin_packages_v4 WHERE plugin_id = 'dimo.browser'",
    )
    .fetch_one(&check_pool)
    .await
    .unwrap();
    assert_eq!(Path::new(&source_path), target_snapshot.as_path());
    let parsed: Value = serde_json::from_str(&raw_json).unwrap();
    assert_eq!(
        Path::new(parsed["source"]["path"].as_str().unwrap()),
        target_snapshot.as_path()
    );

    // Simulate an already-adopted DB/settings from an older build where a stale
    // workspace_dir and plugin path remain while .adopted-legacy-source is recorded.
    let stale_again = format!(
        r"\\?\{}\plugins\runtimes\plugins\snapshots\dimo.browser",
        dirs.legacy_dir.to_string_lossy()
    );
    sqlx::query("UPDATE plugin_packages_v4 SET source_path = ?1, package_json = ?2")
        .bind(&stale_again)
        .bind(&package_json)
        .execute(&check_pool)
        .await
        .unwrap();
    std::fs::write(
        dirs.target_dir.join("settings.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "workspace_dir": format!("{}/worktrees", dirs.legacy_dir.to_string_lossy()),
        }))
        .unwrap(),
    )
    .unwrap();

    reconcile_migrated_data_dir_paths(&check_pool, &dirs.target_dir)
        .await
        .unwrap();

    let healed_path: String = sqlx::query_scalar(
        "SELECT source_path FROM plugin_packages_v4 WHERE plugin_id = 'dimo.browser'",
    )
    .fetch_one(&check_pool)
    .await
    .unwrap();
    assert_eq!(Path::new(&healed_path), target_snapshot.as_path());
    let settings: Value = serde_json::from_str(
        &std::fs::read_to_string(dirs.target_dir.join("settings.json")).unwrap(),
    )
    .unwrap();
    assert!(
        !settings["workspace_dir"]
            .as_str()
            .unwrap()
            .contains("roaming")
    );

    check_pool.close().await;
}

#[test]
fn opened_in_place_never_pins_a_macos_app_bundle_directory() {
    let root = tempfile::tempdir().unwrap();
    let stable = root.path().join("AppSupport").join("app.dimo.dimo");
    let bundle_data = root
        .path()
        .join("Dimo.app")
        .join("Contents")
        .join("MacOS")
        .join("data");
    write_db(&bundle_data, 64);

    let outcomes = [DataDirAdoptionOutcome::OpenedInPlace {
        legacy_dir: bundle_data,
        error: "locked".to_string(),
    }];
    assert_eq!(opened_in_place_dir_to_pin(&outcomes, &stable), None);

    let external_data = root.path().join("Dimo").join("data");
    write_db(&external_data, 64);
    let external_outcomes = [DataDirAdoptionOutcome::OpenedInPlace {
        legacy_dir: external_data.clone(),
        error: "locked".to_string(),
    }];
    assert_eq!(
        opened_in_place_dir_to_pin(&external_outcomes, &stable),
        Some(external_data.as_path())
    );
}

#[test]
fn weaker_bundle_data_is_evacuated_outside_app_instead_of_superseded_inside() {
    let root = tempfile::tempdir().unwrap();
    let macos_dir = root.path().join("Dimo.app").join("Contents").join("MacOS");
    let bundle_data = macos_dir.join("data");
    let stable = root.path().join("AppSupport").join("app.dimo.dimo");
    write_db(&bundle_data, 16);
    write_db(&stable, 4096);

    let MoveResult::KeptTarget { superseded } =
        move_into_target_with_decision(&bundle_data, &stable, true).unwrap()
    else {
        panic!("larger stable directory should stay active");
    };
    assert!(!bundle_data.exists());
    assert!(!utils::assets::is_inside_macos_app_bundle(&superseded));
    assert!(superseded.join("db.sqlite").is_file());
    assert_eq!(std::fs::read_dir(&macos_dir).unwrap().count(), 0);
}

#[test]
fn electron_macos_resources_bin_detects_legacy_contents_macos_database_before_update() {
    let root = tempfile::tempdir().unwrap();
    let contents = root.path().join("Dimo.app").join("Contents");
    let legacy_data = contents.join("MacOS").join("data");
    std::fs::create_dir_all(&legacy_data).unwrap();
    std::fs::write(legacy_data.join("db.sqlite"), b"legacy").unwrap();
    let exe = contents.join("Resources").join("bin").join("dimo-server");

    assert_eq!(
        database_update_would_delete(true, &exe).as_deref(),
        Some(legacy_data.as_path())
    );
    assert!(database_update_would_delete(false, &exe).is_none());
}

#[test]
fn electron_windows_and_linux_resources_bin_scan_install_root_legacy_data() {
    let root = tempfile::tempdir().unwrap();
    let win_install = root.path().join("DimoWin");
    let win_data = win_install.join("data");
    std::fs::create_dir_all(&win_data).unwrap();
    std::fs::write(win_data.join("db.sqlite"), b"legacy").unwrap();
    let win_exe = win_install
        .join("resources")
        .join("bin")
        .join("dimo-server.exe");

    let win_dirs: Vec<PathBuf> = utils::assets::packaged_install_scan_dirs_for(&win_exe)
        .into_iter()
        .flat_map(|scan_dir| sqlite_dirs_directly_under(&scan_dir))
        .collect();
    assert_eq!(win_dirs, vec![win_data]);
    assert!(database_update_would_delete(false, &win_exe).is_none());

    let linux_install = root.path().join("opt").join("Dimo");
    let linux_data = linux_install.join("data");
    std::fs::create_dir_all(&linux_data).unwrap();
    std::fs::write(linux_data.join("db.sqlite"), b"legacy").unwrap();
    let linux_exe = linux_install
        .join("resources")
        .join("bin")
        .join("dimo-server");

    let linux_dirs: Vec<PathBuf> = utils::assets::packaged_install_scan_dirs_for(&linux_exe)
        .into_iter()
        .flat_map(|scan_dir| sqlite_dirs_directly_under(&scan_dir))
        .collect();
    assert_eq!(linux_dirs, vec![linux_data]);
    assert!(database_update_would_delete(false, &linux_exe).is_none());
}

#[tokio::test]
async fn repeated_adoption_and_preserve_cycles_never_chain_backup_suffixes() {
    let root = tempfile::tempdir().unwrap();
    let install_dir = root.path().join("Programs").join("Dimo");
    let legacy_data = install_dir.join("data");
    let roaming = root.path().join("Roaming");
    let stable = roaming.join("app.dimo.dimo");

    create_test_sqlite(&legacy_data, &["old-1"], 0).await;
    create_test_sqlite(&stable, &["live-1", "live-2"], 0).await;

    // Simulate multiple consecutive startup cycles (adopt_ranked + preserve_weaker_install_copies).
    for _ in 0..4 {
        let mut candidates = vec![legacy_data.clone()];
        candidates.extend(utils::assets::superseded_data_dirs_beside(&legacy_data));
        candidates.extend(utils::assets::superseded_data_dirs_beside(&stable));
        let pending: Vec<_> = candidates
            .into_iter()
            .filter_map(|dir| utils::assets::legacy_data_dir_adoption(dir, stable.clone()))
            .collect();
        let _ = adopt_ranked(pending).await;
        let _ = preserve_weaker_install_copies(&install_dir, &stable, &[]).await;
        prune_migration_backups_beside(&stable, None, MAX_MIGRATION_BACKUPS);
    }

    // Active DB stays intact.
    let summary = db::inspect_sqlite_content_summary(&stable.join("db.sqlite"))
        .await
        .expect("active db");
    assert_eq!(summary.conversation_count, 2);

    // Inspect all directories under both install_dir and roaming: zero chained names.
    let install_entries: Vec<String> = std::fs::read_dir(&install_dir)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(install_entries.len(), 1);
    assert!(install_entries[0].starts_with("data.superseded-"));
    assert!(!is_chained_migration_backup(&install_entries[0]));

    let roaming_entries: Vec<String> = std::fs::read_dir(&roaming)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(roaming_entries, vec!["app.dimo.dimo"]);

    // Even calling set_aside or move_into_target_with_decision directly on
    // the already-superseded directory never chains another suffix.
    let aside_path = install_dir.join(&install_entries[0]);
    assert_eq!(set_aside(&aside_path).unwrap(), aside_path);
    let MoveResult::KeptTarget { superseded } =
        move_into_target_with_decision(&aside_path, &stable, true).unwrap()
    else {
        panic!("expected KeptTarget");
    };
    assert_eq!(superseded, aside_path);
    assert!(!is_chained_migration_backup(
        &superseded.file_name().unwrap().to_string_lossy()
    ));
}

#[tokio::test]
async fn empty_and_duplicate_install_copies_are_skipped_without_creating_backups() {
    let root = tempfile::tempdir().unwrap();
    let exe_dir = root.path().join("Dimo");
    let stable = root.path().join("Roaming").join("app.dimo.dimo");
    create_test_sqlite(&stable, &["live-1", "live-2"], 0).await;

    // 1. Empty install copy should not create a `.preserved-*` backup beside stable.
    let empty_copy = exe_dir.join("data");
    create_test_sqlite(&empty_copy, &[], 64).await;
    let outcomes = preserve_weaker_install_copies(&exe_dir, &stable, &[]).await;
    assert!(outcomes.is_empty());
    assert!(!empty_copy.exists());
    assert!(migration_backup_siblings_of(&stable).is_empty());

    // 2. First populated weaker copy is preserved once.
    let populated_copy = exe_dir.join("data");
    create_test_sqlite(&populated_copy, &["older"], 0).await;
    let original_bytes = std::fs::read(populated_copy.join("db.sqlite")).unwrap();
    let outcomes = preserve_weaker_install_copies(&exe_dir, &stable, &[]).await;
    assert_eq!(outcomes.len(), 1);
    assert_eq!(migration_backup_siblings_of(&stable).len(), 1);

    // 3. An identical copy placed back in exe_dir is deduplicated against the
    // already-preserved backup instead of creating a second backup.
    std::fs::create_dir_all(&populated_copy).unwrap();
    std::fs::write(populated_copy.join("db.sqlite"), &original_bytes).unwrap();
    let outcomes = preserve_weaker_install_copies(&exe_dir, &stable, &[]).await;
    assert!(outcomes.is_empty());
    assert!(!populated_copy.exists());
    assert_eq!(migration_backup_siblings_of(&stable).len(), 1);
}

#[tokio::test]
async fn bounded_retention_prunes_older_and_chained_backups_keeping_active_and_latest() {
    let root = tempfile::tempdir().unwrap();
    let roaming = root.path().join("Roaming");
    let stable = roaming.join("app.dimo.dimo");
    create_test_sqlite(&stable, &["live-1", "live-2"], 0).await;

    let older = roaming.join("app.dimo.dimo.superseded-20261115-100000");
    let chained =
        roaming.join("app.dimo.dimo.superseded-20261116-100000.superseded-20261117-100000");
    let chained_preserved =
        roaming.join("data.superseded-20261118-100000.preserved-20261118-100001");
    let latest = roaming.join("app.dimo.dimo.superseded-20261120-120000");
    let unrelated = roaming.join("other-app");

    for dir in [&older, &chained, &chained_preserved, &latest] {
        create_test_sqlite(dir, &["backup"], 0).await;
    }
    create_test_sqlite(&unrelated, &["other"], 0).await;

    // Chained backups are ignored by superseded_data_dirs_beside and legacy_data_dir_adoption.
    let discovered = utils::assets::superseded_data_dirs_beside(&stable);
    assert!(discovered.contains(&older));
    assert!(discovered.contains(&latest));
    assert!(!discovered.contains(&chained));
    assert!(!discovered.contains(&chained_preserved));
    assert!(utils::assets::legacy_data_dir_adoption(chained.clone(), stable.clone()).is_none());
    assert!(
        utils::assets::legacy_data_dir_adoption(chained_preserved.clone(), stable.clone())
            .is_none()
    );

    prune_migration_backups_beside(&stable, None, MAX_MIGRATION_BACKUPS);

    assert!(stable.join("db.sqlite").is_file());
    assert!(latest.join("db.sqlite").is_file());
    assert!(unrelated.join("db.sqlite").is_file());
    assert!(!older.exists());
    assert!(!chained.exists());
    assert!(!chained_preserved.exists());
}
