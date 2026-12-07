use std::{
    fs,
    path::{Path, PathBuf},
    str::FromStr,
};

use chrono::Utc;
use db::models::{
    repo::Repo,
    workspace::Workspace,
    workspace_bundle_intent::{BundleIntentOperation, BundleIntentStatus, WorkspaceBundleIntent},
    workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
};
use git::{GitCli, GitService};
use git2::Repository;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::TempDir;
use uuid::Uuid;

use super::{helpers::write_ownership_manifest, types::BundleIntentManifest, *};

async fn setup_test_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .unwrap()
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();
    sqlx::query("PRAGMA foreign_keys = ON")
        .execute(&pool)
        .await
        .unwrap();
    pool
}

fn init_git_repo(git: &GitService, repo_path: &Path) {
    git.initialize_repo_with_main_branch(repo_path).unwrap();
    let repo = Repository::open(repo_path).unwrap();
    let mut cfg = repo.config().unwrap();
    cfg.set_str("user.name", "Test User").unwrap();
    cfg.set_str("user.email", "test@example.com").unwrap();
    fs::write(repo_path.join("README.md"), "# repo\n").unwrap();
    git.commit(repo_path, "initial commit").unwrap();
}

async fn seed_repo(
    pool: &SqlitePool,
    git: &GitService,
    path: &Path,
    name: &str,
    display_name: &str,
) -> (Uuid, Repo) {
    init_git_repo(git, path);
    let project_id = Uuid::new_v4();
    let repo_id = Uuid::new_v4();
    let path_str = path.to_string_lossy().to_string();
    sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, ?, ?, 0)")
        .bind(project_id)
        .bind(display_name)
        .bind(&path_str)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO repos (id, path, name, display_name) VALUES (?, ?, ?, ?)")
        .bind(repo_id)
        .bind(&path_str)
        .bind(name)
        .bind(display_name)
        .execute(pool)
        .await
        .unwrap();
    let now = Utc::now();
    let repo = Repo {
        id: repo_id,
        path: path.to_path_buf(),
        name: name.to_string(),
        display_name: display_name.to_string(),
        setup_script: None,
        cleanup_script: None,
        archive_script: None,
        copy_files: None,
        parallel_setup_script: false,
        dev_server_script: None,
        default_target_branch: Some("main".to_string()),
        default_working_dir: None,
        created_at: now,
        updated_at: now,
    };
    (project_id, repo)
}

async fn insert_workspace(pool: &SqlitePool, project_id: Uuid, branch: &str) -> Workspace {
    let (task_id, ws_id) = (Uuid::new_v4(), Uuid::new_v4());
    sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'Bundle task')")
        .bind(task_id)
        .bind(project_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO workspaces (id, task_id, project_id, branch, use_worktree) VALUES (?, ?, ?, ?, 1)",
    )
    .bind(ws_id)
    .bind(task_id)
    .bind(project_id)
    .bind(branch)
    .execute(pool)
    .await
    .unwrap();
    Workspace::find_by_id(pool, ws_id).await.unwrap().unwrap()
}

fn member_spec(repo: &Repo, proj: Option<Uuid>, dir: &str, is_primary: bool) -> BundleMemberSpec {
    BundleMemberSpec {
        repo: repo.clone(),
        source_project_id: proj,
        member_dir_name: dir.to_string(),
        base_branch: "main".to_string(),
        include_uncommitted: false,
        is_primary,
    }
}

#[test]
fn disambiguate_member_dir_names_handles_collisions_and_sanitization() {
    let (id_a, id_b, id_c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let map = disambiguate_member_dir_names(&[
        (id_a, PathBuf::from("/repos/team-a/api"), "api".into()),
        (id_b, PathBuf::from("/repos/team-b/API"), "API".into()),
        (id_c, PathBuf::from("/repos/frontend"), "frontend".into()),
    ]);
    assert_eq!(map[&id_a], "team-a-api");
    assert_eq!(map[&id_b], "team-b-API");
    assert_eq!(map[&id_c], "frontend");
    assert_eq!(
        disambiguate_new_member_dir_name(
            &["team-a-api".into(), "team-b-API".into()],
            Path::new("/repos/team-c/api"),
            "api",
        ),
        "api"
    );
    assert_eq!(
        disambiguate_new_member_dir_name(
            &["api".into(), "team-a-api".into()],
            Path::new("/repos/team-a/api"),
            "api",
        ),
        "repos-team-a-api"
    );
}

#[tokio::test]
async fn create_bundle_three_repos_with_disambiguation_and_real_worktrees() {
    let (pool, git, temp) = (
        setup_test_pool().await,
        GitService::new(),
        TempDir::new().unwrap(),
    );
    let (proj_a, repo_a) = seed_repo(
        &pool,
        &git,
        &temp.path().join("team-a/api"),
        "api",
        "Main App",
    )
    .await;
    let (proj_b, repo_b) = seed_repo(
        &pool,
        &git,
        &temp.path().join("team-b/api"),
        "api",
        "Partner API",
    )
    .await;
    let (proj_c, repo_c) = seed_repo(&pool, &git, &temp.path().join("web"), "web", "Web").await;

    let workspace = insert_workspace(&pool, proj_a, "feat/shared-bundle").await;
    let base_dir = temp.path().join(".dimo-workspaces");
    let container_dir = compute_bundle_container_dir(&base_dir, "Main App", workspace.id);
    assert!(container_dir.starts_with(base_dir.join("main-app")));

    let names = disambiguate_member_dir_names(&[
        (repo_a.id, repo_a.path.clone(), repo_a.name.clone()),
        (repo_b.id, repo_b.path.clone(), repo_b.name.clone()),
        (repo_c.id, repo_c.path.clone(), repo_c.name.clone()),
    ]);
    let members = vec![
        member_spec(&repo_a, Some(proj_a), &names[&repo_a.id], true),
        member_spec(&repo_b, Some(proj_b), &names[&repo_b.id], false),
        member_spec(&repo_c, Some(proj_c), &names[&repo_c.id], false),
    ];

    let created = WorkspaceBundleOrchestrator::create_bundle(
        &pool,
        &git,
        &workspace,
        &container_dir,
        &members,
    )
    .await
    .expect("create_bundle");
    assert_eq!(created.manifest.members.len(), 3);
    assert!(container_dir.join(BUNDLE_OWNERSHIP_FILE).is_file());

    for dir in [&names[&repo_a.id], &names[&repo_b.id], &names[&repo_c.id]] {
        let member_path = container_dir.join(dir);
        let meta = fs::symlink_metadata(&member_path).unwrap();
        assert!(meta.file_type().is_dir() && !meta.file_type().is_symlink());
        assert!(member_path.join(".git").is_file());
        assert_eq!(
            git.get_head_info(&member_path).unwrap().branch,
            "feat/shared-bundle"
        );
    }
    let intents = WorkspaceBundleIntent::find_by_workspace_id(&pool, workspace.id)
        .await
        .unwrap();
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].status, BundleIntentStatus::Completed);
}

#[tokio::test]
async fn preflight_bundle_is_non_fail_fast_and_returns_all_errors() {
    let (git, temp) = (GitService::new(), TempDir::new().unwrap());
    let valid_repo = temp.path().join("valid");
    init_git_repo(&git, &valid_repo);
    let non_git = temp.path().join("plain");
    fs::create_dir_all(&non_git).unwrap();

    let spec = |name: &str, path: PathBuf, base: &str, is_primary: bool| BundlePreflightRepoSpec {
        project_id: Some(Uuid::new_v4()),
        repo_id: Some(Uuid::new_v4()),
        display_name: name.into(),
        repo_path: path,
        base_branch: base.into(),
        include_uncommitted: false,
        is_primary,
    };
    let result = WorkspaceBundleOrchestrator::preflight_bundle(
        &git,
        "feat/check-all",
        &[
            spec("Missing Repo", temp.path().join("missing"), "main", true),
            spec("Plain Dir", non_git, "main", false),
            spec("Missing Base", valid_repo, "nonexistent-base", false),
        ],
    )
    .await
    .unwrap();

    assert!(!result.ok);
    let codes: Vec<_> = result.issues.iter().map(|i| i.code).collect();
    assert_eq!(result.issues.len(), 3);
    assert!(codes.contains(&BundlePreflightIssueCode::DirectoryMissing));
    assert!(codes.contains(&BundlePreflightIssueCode::NotAGitRepo));
    assert!(codes.contains(&BundlePreflightIssueCode::BaseBranchMissing));
}

#[tokio::test]
async fn create_bundle_rolls_back_first_repo_and_preserves_preexisting_branch() {
    let (pool, git, temp) = (
        setup_test_pool().await,
        GitService::new(),
        TempDir::new().unwrap(),
    );
    let (proj, repo_1) = seed_repo(
        &pool,
        &git,
        &temp.path().join("repo-new"),
        "repo-new",
        "Repo New",
    )
    .await;
    let (_, repo_2) = seed_repo(
        &pool,
        &git,
        &temp.path().join("repo-preexisting"),
        "repo-preexisting",
        "Repo Preexisting",
    )
    .await;
    let (_, repo_3) = seed_repo(
        &pool,
        &git,
        &temp.path().join("repo-failing"),
        "repo-failing",
        "Repo Failing",
    )
    .await;

    GitCli::new()
        .git(&repo_2.path, ["branch", "feat/rollback", "main"])
        .unwrap();

    let workspace = insert_workspace(&pool, proj, "feat/rollback").await;
    let container_dir = compute_bundle_container_dir(
        &temp.path().join(".dimo-workspaces"),
        "Rollback Proj",
        workspace.id,
    );
    let members = vec![
        member_spec(&repo_1, Some(proj), "shared-dir", true),
        member_spec(&repo_2, None, "repo-preexisting", false),
        member_spec(&repo_3, None, "shared-dir", false),
    ];

    let err = WorkspaceBundleOrchestrator::create_bundle(
        &pool,
        &git,
        &workspace,
        &container_dir,
        &members,
    )
    .await
    .expect_err("should fail on colliding 3rd member");
    assert!(matches!(
        err,
        WorkspaceBundleError::CreateFailed {
            rolled_back: true,
            ..
        }
    ));
    assert!(!container_dir.exists());
    assert!(
        !git.local_branch_exists(&repo_1.path, "feat/rollback")
            .unwrap()
    );
    assert!(
        git.local_branch_exists(&repo_2.path, "feat/rollback")
            .unwrap()
    );

    let intents = WorkspaceBundleIntent::find_by_workspace_id(&pool, workspace.id)
        .await
        .unwrap();
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].status, BundleIntentStatus::RolledBack);
}

#[tokio::test]
async fn recover_in_progress_intents_cleans_up_crashed_create() {
    let (pool, git, temp) = (
        setup_test_pool().await,
        GitService::new(),
        TempDir::new().unwrap(),
    );
    let (proj, repo) = seed_repo(
        &pool,
        &git,
        &temp.path().join("crashed-repo"),
        "crashed-repo",
        "Crash",
    )
    .await;
    let workspace = insert_workspace(&pool, proj, "feat/crashed").await;
    let container_dir = compute_bundle_container_dir(
        &temp.path().join(".dimo-workspaces"),
        "Crash Proj",
        workspace.id,
    );
    fs::create_dir_all(&container_dir).unwrap();
    git.add_worktree_from_ref(
        &repo.path,
        &container_dir.join("crashed-repo"),
        "feat/crashed",
        "main",
    )
    .unwrap();

    let member = BundleOwnershipMember {
        repo_id: repo.id,
        source_project_id: Some(proj),
        repo_path: repo.path.clone(),
        member_dir_name: "crashed-repo".into(),
        base_branch: "main".into(),
        is_primary: true,
        created_branch: true,
    };
    write_ownership_manifest(
        &container_dir,
        &BundleOwnershipManifest {
            version: BUNDLE_MANIFEST_VERSION,
            workspace_id: workspace.id,
            branch: "feat/crashed".into(),
            created_at: Utc::now().to_rfc3339(),
            members: vec![member.clone()],
        },
    )
    .await
    .unwrap();

    let intent_manifest = BundleIntentManifest::new(
        &workspace,
        Some(container_dir.clone()),
        vec![member],
        None,
        false,
        false,
    );
    let intent = WorkspaceBundleIntent::create(
        &pool,
        workspace.id,
        BundleIntentOperation::Create,
        &serde_json::to_string(&intent_manifest).unwrap(),
    )
    .await
    .unwrap();

    let report = WorkspaceBundleOrchestrator::recover_in_progress_intents(&pool, &git)
        .await
        .unwrap();
    assert_eq!(report.rolled_back_creates, 1);
    assert!(!container_dir.exists());
    assert!(!git.local_branch_exists(&repo.path, "feat/crashed").unwrap());
    assert_eq!(
        WorkspaceBundleIntent::find_by_id(&pool, intent.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        BundleIntentStatus::RolledBack
    );
}

#[tokio::test]
async fn add_linked_repo_member_and_delete_bundle_branch_policy() {
    let (pool, git, temp) = (
        setup_test_pool().await,
        GitService::new(),
        TempDir::new().unwrap(),
    );
    let (proj_a, repo_a) = seed_repo(&pool, &git, &temp.path().join("svc-a"), "svc-a", "A").await;
    let (proj_b, repo_b) = seed_repo(&pool, &git, &temp.path().join("svc-b"), "svc-b", "B").await;
    let (proj_c, repo_c) = seed_repo(&pool, &git, &temp.path().join("svc-c"), "svc-c", "C").await;

    let mut workspace = insert_workspace(&pool, proj_a, "feat/expand").await;
    let container_dir = compute_bundle_container_dir(
        &temp.path().join(".dimo-workspaces"),
        "Service A",
        workspace.id,
    );
    WorkspaceBundleOrchestrator::create_bundle(
        &pool,
        &git,
        &workspace,
        &container_dir,
        &[
            member_spec(&repo_a, Some(proj_a), "svc-a", true),
            member_spec(&repo_b, Some(proj_b), "svc-b", false),
        ],
    )
    .await
    .unwrap();

    let container_str = container_dir.to_string_lossy().to_string();
    Workspace::update_container_ref(&pool, workspace.id, &container_str)
        .await
        .unwrap();
    workspace.container_ref = Some(container_str);
    WorkspaceRepo::create_many_members(
        &pool,
        workspace.id,
        &[
            CreateWorkspaceRepoMember {
                repo_id: repo_a.id,
                target_branch: "main".into(),
                member_dir_name: Some("svc-a".into()),
                source_project_id: Some(proj_a),
                is_primary: true,
            },
            CreateWorkspaceRepoMember {
                repo_id: repo_b.id,
                target_branch: "main".into(),
                member_dir_name: Some("svc-b".into()),
                source_project_id: Some(proj_b),
                is_primary: false,
            },
        ],
    )
    .await
    .unwrap();

    let added = WorkspaceBundleOrchestrator::add_linked_repo_member(
        &pool,
        &git,
        &workspace,
        AddBundleMemberInput {
            repo: repo_c.clone(),
            source_project_id: Some(proj_c),
            base_branch: "main".into(),
            include_uncommitted: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(added.member_dir_name, "svc-c");
    assert!(added.worktree_path.join(".git").is_file());
    assert_eq!(
        git.get_head_info(&added.worktree_path).unwrap().branch,
        "feat/expand"
    );

    let disk: BundleOwnershipManifest = serde_json::from_str(
        &fs::read_to_string(container_dir.join(BUNDLE_OWNERSHIP_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(disk.members.len(), 3);

    let wt_a = container_dir.join("svc-a");
    fs::write(wt_a.join("feature.txt"), "unmerged work\n").unwrap();
    git.commit(&wt_a, "unmerged feature commit").unwrap();

    let statuses =
        WorkspaceBundleOrchestrator::get_workspace_repo_statuses(&pool, &git, &workspace)
            .await
            .unwrap();
    assert_eq!(statuses.len(), 3);
    let status_a = statuses.iter().find(|s| s.repo_id == repo_a.id).unwrap();
    assert_eq!(status_a.ahead, 1);
    assert!(status_a.has_unmerged_commits);

    let del =
        WorkspaceBundleOrchestrator::delete_bundle(&pool, &git, &workspace, false, true, true)
            .await
            .unwrap();
    assert!(!container_dir.exists());
    assert_eq!(del.kept_unmerged_branches, vec![repo_a.id]);
    assert!(del.deleted_branches.contains(&repo_b.id));
    assert!(del.deleted_branches.contains(&repo_c.id));
    assert!(
        git.local_branch_exists(&repo_a.path, "feat/expand")
            .unwrap()
    );
    assert!(
        !git.local_branch_exists(&repo_b.path, "feat/expand")
            .unwrap()
    );
    assert!(
        !git.local_branch_exists(&repo_c.path, "feat/expand")
            .unwrap()
    );

    // Once the container and `.dimo-workspace.json` are gone, a follow-up delete_bundle
    // must never guess branch ownership and delete `feat/expand`.
    let del_without_manifest =
        WorkspaceBundleOrchestrator::delete_bundle(&pool, &git, &workspace, true, false, true)
            .await
            .unwrap();
    assert!(del_without_manifest.deleted_branches.is_empty());
    assert!(
        git.local_branch_exists(&repo_a.path, "feat/expand")
            .unwrap()
    );

    // With an intact `.dimo-workspace.json` proving branch ownership, `keep_unmerged_branches = false`
    // deletes the newly created branch even when it has unmerged commits.
    let mut ws_force = insert_workspace(&pool, proj_a, "feat/force-delete").await;
    let container_force = compute_bundle_container_dir(
        &temp.path().join(".dimo-workspaces"),
        "Service A",
        ws_force.id,
    );
    WorkspaceBundleOrchestrator::create_bundle(
        &pool,
        &git,
        &ws_force,
        &container_force,
        &[member_spec(&repo_a, Some(proj_a), "svc-a", true)],
    )
    .await
    .unwrap();
    let container_force_str = container_force.to_string_lossy().to_string();
    Workspace::update_container_ref(&pool, ws_force.id, &container_force_str)
        .await
        .unwrap();
    ws_force.container_ref = Some(container_force_str);
    WorkspaceRepo::create_many_members(
        &pool,
        ws_force.id,
        &[CreateWorkspaceRepoMember {
            repo_id: repo_a.id,
            target_branch: "main".into(),
            member_dir_name: Some("svc-a".into()),
            source_project_id: Some(proj_a),
            is_primary: true,
        }],
    )
    .await
    .unwrap();
    let wt_force = container_force.join("svc-a");
    fs::write(wt_force.join("unmerged.txt"), "force delete me\n").unwrap();
    git.commit(&wt_force, "unmerged commit for force delete")
        .unwrap();

    let del_force =
        WorkspaceBundleOrchestrator::delete_bundle(&pool, &git, &ws_force, true, false, true)
            .await
            .unwrap();
    assert!(del_force.deleted_branches.contains(&repo_a.id));
    assert!(
        !git.local_branch_exists(&repo_a.path, "feat/force-delete")
            .unwrap()
    );
}

#[tokio::test]
async fn recover_in_progress_intents_refuses_outside_container_even_with_valid_manifest() {
    let (pool, git, temp) = (
        setup_test_pool().await,
        GitService::new(),
        TempDir::new().unwrap(),
    );
    let (proj, repo) = seed_repo(
        &pool,
        &git,
        &temp.path().join("src-repo"),
        "src-repo",
        "Src Repo",
    )
    .await;
    let workspace = insert_workspace(&pool, proj, "feat/outside-recovery").await;

    // Directory outside any Dimo-owned workspace storage, even with a matching ownership manifest.
    let outside_dir = temp.path().join("victim-user-dir");
    fs::create_dir_all(&outside_dir).unwrap();
    fs::write(outside_dir.join("keep.txt"), "do not delete").unwrap();

    let member = BundleOwnershipMember {
        repo_id: repo.id,
        source_project_id: Some(proj),
        repo_path: repo.path.clone(),
        member_dir_name: "src-repo".into(),
        base_branch: "main".into(),
        is_primary: true,
        created_branch: false,
    };
    write_ownership_manifest(
        &outside_dir,
        &BundleOwnershipManifest {
            version: BUNDLE_MANIFEST_VERSION,
            workspace_id: workspace.id,
            branch: "feat/outside-recovery".into(),
            created_at: Utc::now().to_rfc3339(),
            members: vec![member.clone()],
        },
    )
    .await
    .unwrap();

    let intent_manifest = BundleIntentManifest::new(
        &workspace,
        Some(outside_dir.clone()),
        vec![member],
        None,
        false,
        false,
    );
    let create_intent = WorkspaceBundleIntent::create(
        &pool,
        workspace.id,
        BundleIntentOperation::Create,
        &serde_json::to_string(&intent_manifest).unwrap(),
    )
    .await
    .unwrap();
    let delete_intent = WorkspaceBundleIntent::create(
        &pool,
        workspace.id,
        BundleIntentOperation::Delete,
        &serde_json::to_string(&intent_manifest).unwrap(),
    )
    .await
    .unwrap();

    let report = WorkspaceBundleOrchestrator::recover_in_progress_intents(&pool, &git)
        .await
        .unwrap();
    assert_eq!(report.rolled_back_creates, 0);
    assert_eq!(report.completed_deletes, 0);
    assert_eq!(report.failed_recoveries, 2);
    assert!(outside_dir.exists());
    assert_eq!(
        fs::read_to_string(outside_dir.join("keep.txt")).unwrap(),
        "do not delete"
    );
    assert_eq!(
        WorkspaceBundleIntent::find_by_id(&pool, create_intent.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        BundleIntentStatus::Failed
    );
    assert_eq!(
        WorkspaceBundleIntent::find_by_id(&pool, delete_intent.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        BundleIntentStatus::Failed
    );
}

#[tokio::test]
async fn tampered_ownership_manifest_path_traversal_is_rejected_and_never_deletes_outside() {
    let (pool, git, temp) = (
        setup_test_pool().await,
        GitService::new(),
        TempDir::new().unwrap(),
    );
    let (proj, repo) = seed_repo(
        &pool,
        &git,
        &temp.path().join("trav-repo"),
        "trav-repo",
        "Trav Repo",
    )
    .await;
    let mut workspace = insert_workspace(&pool, proj, "feat/traversal").await;

    let base_dir = temp.path().join(".dimo-workspaces");
    let slug_dir = base_dir.join("trav-proj");
    let container_dir = slug_dir.join("ws-target");
    let outside_dir = slug_dir.join("outside");
    fs::create_dir_all(&container_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();
    fs::write(outside_dir.join("precious.txt"), "must survive").unwrap();

    let container_str = container_dir.to_string_lossy().to_string();
    Workspace::update_container_ref(&pool, workspace.id, &container_str)
        .await
        .unwrap();
    workspace.container_ref = Some(container_str);
    WorkspaceRepo::create_many_members(
        &pool,
        workspace.id,
        &[CreateWorkspaceRepoMember {
            repo_id: repo.id,
            target_branch: "main".into(),
            member_dir_name: Some("trav-repo".into()),
            source_project_id: Some(proj),
            is_primary: true,
        }],
    )
    .await
    .unwrap();

    let tampered_member = BundleOwnershipMember {
        repo_id: repo.id,
        source_project_id: Some(proj),
        repo_path: repo.path.clone(),
        member_dir_name: "../outside".into(),
        base_branch: "main".into(),
        is_primary: true,
        created_branch: false,
    };
    write_ownership_manifest(
        &container_dir,
        &BundleOwnershipManifest {
            version: BUNDLE_MANIFEST_VERSION,
            workspace_id: workspace.id,
            branch: "feat/traversal".into(),
            created_at: Utc::now().to_rfc3339(),
            members: vec![tampered_member.clone()],
        },
    )
    .await
    .unwrap();

    // 1. delete_bundle must reject tampered `.dimo-workspace.json` and preserve `../outside`.
    let del_err =
        WorkspaceBundleOrchestrator::delete_bundle(&pool, &git, &workspace, true, false, false)
            .await
            .expect_err("tampered manifest must fail delete_bundle");
    assert!(matches!(del_err, WorkspaceBundleError::DeleteFailed(_)));
    assert!(outside_dir.exists());
    assert_eq!(
        fs::read_to_string(outside_dir.join("precious.txt")).unwrap(),
        "must survive"
    );

    // 2. Startup recovery must also reject the tampered manifest and preserve `../outside`.
    let intent_manifest = BundleIntentManifest::new(
        &workspace,
        Some(container_dir.clone()),
        vec![tampered_member.clone()],
        None,
        false,
        false,
    );
    WorkspaceBundleIntent::create(
        &pool,
        workspace.id,
        BundleIntentOperation::Create,
        &serde_json::to_string(&intent_manifest).unwrap(),
    )
    .await
    .unwrap();
    let report = WorkspaceBundleOrchestrator::recover_in_progress_intents(&pool, &git)
        .await
        .unwrap();
    assert_eq!(report.failed_recoveries, 1);
    assert!(outside_dir.exists());
    assert_eq!(
        fs::read_to_string(outside_dir.join("precious.txt")).unwrap(),
        "must survive"
    );

    // 3. Direct rollback helper must also refuse to delete `../outside`.
    helpers::rollback_created_members(&git, &container_dir, "feat/traversal", &[tampered_member])
        .await;
    assert!(outside_dir.exists());
    assert_eq!(
        fs::read_to_string(outside_dir.join("precious.txt")).unwrap(),
        "must survive"
    );
}

#[tokio::test]
async fn delete_bundle_preserves_preexisting_branch_even_with_delete_branches_and_no_keep_unmerged() {
    let (pool, git, temp) = (
        setup_test_pool().await,
        GitService::new(),
        TempDir::new().unwrap(),
    );
    let (proj_pre, repo_pre) = seed_repo(
        &pool,
        &git,
        &temp.path().join("repo-preexisting"),
        "repo-preexisting",
        "Repo Preexisting",
    )
    .await;
    let (proj_new, repo_new) = seed_repo(
        &pool,
        &git,
        &temp.path().join("repo-new"),
        "repo-new",
        "Repo New",
    )
    .await;

    // Pre-create `feat/shared-keep` in `repo_pre` so create_bundle records `created_branch: false`.
    GitCli::new()
        .git(&repo_pre.path, ["branch", "feat/shared-keep", "main"])
        .unwrap();

    let mut workspace = insert_workspace(&pool, proj_pre, "feat/shared-keep").await;
    let container_dir = compute_bundle_container_dir(
        &temp.path().join(".dimo-workspaces"),
        "Repo Preexisting",
        workspace.id,
    );
    let created = WorkspaceBundleOrchestrator::create_bundle(
        &pool,
        &git,
        &workspace,
        &container_dir,
        &[
            member_spec(&repo_pre, Some(proj_pre), "repo-preexisting", true),
            member_spec(&repo_new, Some(proj_new), "repo-new", false),
        ],
    )
    .await
    .unwrap();
    assert!(
        !created
            .manifest
            .members
            .iter()
            .find(|m| m.repo_id == repo_pre.id)
            .unwrap()
            .created_branch
    );
    assert!(
        created
            .manifest
            .members
            .iter()
            .find(|m| m.repo_id == repo_new.id)
            .unwrap()
            .created_branch
    );

    let container_str = container_dir.to_string_lossy().to_string();
    Workspace::update_container_ref(&pool, workspace.id, &container_str)
        .await
        .unwrap();
    workspace.container_ref = Some(container_str);
    WorkspaceRepo::create_many_members(
        &pool,
        workspace.id,
        &[
            CreateWorkspaceRepoMember {
                repo_id: repo_pre.id,
                target_branch: "main".into(),
                member_dir_name: Some("repo-preexisting".into()),
                source_project_id: Some(proj_pre),
                is_primary: true,
            },
            CreateWorkspaceRepoMember {
                repo_id: repo_new.id,
                target_branch: "main".into(),
                member_dir_name: Some("repo-new".into()),
                source_project_id: Some(proj_new),
                is_primary: false,
            },
        ],
    )
    .await
    .unwrap();

    let del =
        WorkspaceBundleOrchestrator::delete_bundle(&pool, &git, &workspace, true, false, true)
            .await
            .unwrap();
    assert!(!container_dir.exists());
    assert!(del.removed_worktrees.contains(&repo_pre.id));
    assert!(del.removed_worktrees.contains(&repo_new.id));
    assert!(
        !del.deleted_branches.contains(&repo_pre.id),
        "pre-existing branch must NOT be deleted"
    );
    assert!(
        git.local_branch_exists(&repo_pre.path, "feat/shared-keep")
            .unwrap(),
        "pre-existing branch must remain in source repo"
    );
    assert!(
        del.deleted_branches.contains(&repo_new.id),
        "bundle-created branch should be deleted"
    );
    assert!(
        !git.local_branch_exists(&repo_new.path, "feat/shared-keep")
            .unwrap()
    );
}

#[tokio::test]
async fn delete_bundle_removes_direct_single_repo_worktree_container() {
    let (pool, git, temp) = (
        setup_test_pool().await,
        GitService::new(),
        TempDir::new().unwrap(),
    );
    let (proj, repo) = seed_repo(
        &pool,
        &git,
        &temp.path().join("single-repo"),
        "single-repo",
        "Single Repo",
    )
    .await;

    let mut workspace = insert_workspace(&pool, proj, "feat/direct-wt").await;
    let container_dir = temp
        .path()
        .join(".dimo-workspaces")
        .join("direct-single-wt");
    fs::create_dir_all(container_dir.parent().unwrap()).unwrap();
    git.add_worktree_from_ref(&repo.path, &container_dir, "feat/direct-wt", "main")
        .unwrap();
    assert!(container_dir.join(".git").is_file());

    let container_str = container_dir.to_string_lossy().to_string();
    Workspace::update_container_ref(&pool, workspace.id, &container_str)
        .await
        .unwrap();
    workspace.container_ref = Some(container_str);
    WorkspaceRepo::create_many_members(
        &pool,
        workspace.id,
        &[CreateWorkspaceRepoMember {
            repo_id: repo.id,
            target_branch: "main".into(),
            member_dir_name: None,
            source_project_id: Some(proj),
            is_primary: true,
        }],
    )
    .await
    .unwrap();

    let del =
        WorkspaceBundleOrchestrator::delete_bundle(&pool, &git, &workspace, true, false, true)
            .await
            .unwrap();
    assert!(!container_dir.exists());
    assert_eq!(del.removed_worktrees, vec![repo.id]);
    assert!(
        del.deleted_branches.is_empty(),
        "deleting without .dimo-workspace.json must NEVER delete local branch even with delete_branches=true"
    );
    assert!(
        git.find_worktree_path_for_branch(&repo.path, "feat/direct-wt")
            .unwrap()
            .is_none()
    );
    assert!(
        git.local_branch_exists(&repo.path, "feat/direct-wt")
            .unwrap(),
        "local branch must remain intact when ownership manifest is missing"
    );
}

#[tokio::test]
async fn startup_recovery_cleans_up_in_progress_intent_even_after_workspace_row_deleted() {
    let (pool, git, temp) = (
        setup_test_pool().await,
        GitService::new(),
        TempDir::new().unwrap(),
    );
    let (proj, repo) = seed_repo(
        &pool,
        &git,
        &temp.path().join("orphan-repo"),
        "orphan-repo",
        "Orphan Repo",
    )
    .await;

    let workspace = insert_workspace(&pool, proj, "feat/deleted-ws-recovery").await;
    let container_dir = compute_bundle_container_dir(
        &temp.path().join(".dimo-workspaces"),
        "Orphan Repo",
        workspace.id,
    );
    fs::create_dir_all(&container_dir).unwrap();
    let member_path = container_dir.join("orphan-repo");
    git.add_worktree_from_ref(&repo.path, &member_path, "feat/deleted-ws-recovery", "main")
        .unwrap();

    let member = BundleOwnershipMember {
        repo_id: repo.id,
        source_project_id: Some(proj),
        repo_path: repo.path.clone(),
        member_dir_name: "orphan-repo".into(),
        base_branch: "main".into(),
        is_primary: true,
        created_branch: true,
    };
    write_ownership_manifest(
        &container_dir,
        &BundleOwnershipManifest {
            version: BUNDLE_MANIFEST_VERSION,
            workspace_id: workspace.id,
            branch: "feat/deleted-ws-recovery".into(),
            created_at: Utc::now().to_rfc3339(),
            members: vec![member.clone()],
        },
    )
    .await
    .unwrap();

    let intent_manifest = BundleIntentManifest::new(
        &workspace,
        Some(container_dir.clone()),
        vec![member],
        None,
        false,
        false,
    );
    let intent = WorkspaceBundleIntent::create(
        &pool,
        workspace.id,
        BundleIntentOperation::Create,
        &serde_json::to_string(&intent_manifest).unwrap(),
    )
    .await
    .unwrap();

    // Delete the workspace row while the intent is still in_progress; ON DELETE SET NULL keeps it.
    sqlx::query("DELETE FROM workspaces WHERE id = ?")
        .bind(workspace.id)
        .execute(&pool)
        .await
        .unwrap();
    let surviving = WorkspaceBundleIntent::find_by_id(&pool, intent.id)
        .await
        .unwrap()
        .expect("intent must survive workspace deletion");
    assert_eq!(surviving.workspace_id, None);

    let report = WorkspaceBundleOrchestrator::recover_in_progress_intents(&pool, &git)
        .await
        .unwrap();
    assert_eq!(report.rolled_back_creates, 1);
    assert_eq!(report.failed_recoveries, 0);
    assert!(!container_dir.exists());
    assert!(
        !git.local_branch_exists(&repo.path, "feat/deleted-ws-recovery")
            .unwrap()
    );
    assert_eq!(
        WorkspaceBundleIntent::find_by_id(&pool, intent.id)
            .await
            .unwrap()
            .unwrap()
            .status,
        BundleIntentStatus::RolledBack
    );
}
