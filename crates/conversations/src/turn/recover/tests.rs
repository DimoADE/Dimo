use std::str::FromStr;

use db::models::{
    project::{CreateProject, Project},
    project_repo::ProjectRepo,
    task::{CreateTask, Task, TaskStatus},
    workspace::{CreateWorkspace, Workspace},
    workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::*;

#[tokio::test]
async fn resolve_checkpoint_worktrees_resolves_disambiguated_bundle_members() {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("connect");
    sqlx::migrate!("../db/migrations")
        .run(&pool)
        .await
        .expect("migrate");

    let tmp = tempfile::tempdir().expect("tempdir");
    let container = tmp.path().join("bundle");
    let member_a = container.join("team-a-api");
    let member_b = container.join("team-b-api");
    let primary_a = tmp.path().join("primary-a");
    let primary_b = tmp.path().join("primary-b");
    for dir in [&member_a, &member_b, &primary_a, &primary_b] {
        std::fs::create_dir_all(dir).expect("mkdir");
    }

    let project = Project::create(
        &pool,
        &CreateProject {
            name: "Primary".into(),
            repositories: Vec::new(),
            parent_project_id: None,
            root_path: primary_a.to_string_lossy().into_owned(),
        },
        Uuid::new_v4(),
    )
    .await
    .expect("project");
    let repo_a = ProjectRepo::add_repo_to_project(
        &pool,
        project.id,
        &primary_a.to_string_lossy(),
        "api",
    )
    .await
    .expect("repo_a");
    let repo_b = ProjectRepo::add_repo_to_project(
        &pool,
        project.id,
        &primary_b.to_string_lossy(),
        "api-b",
    )
    .await
    .expect("repo_b");
    let task = Task::create(
        &pool,
        &CreateTask {
            project_id: project.id,
            title: "Bundle".into(),
            description: None,
            status: Some(TaskStatus::Todo),
            parent_workspace_id: None,
            image_ids: None,
        },
        Uuid::new_v4(),
    )
    .await
    .expect("task");
    let workspace = Workspace::create(
        &pool,
        &CreateWorkspace {
            project_id: project.id,
            parent_workspace_id: None,
            branch: "feat/bundle".into(),
            container_ref: Some(container.to_string_lossy().into_owned()),
            use_worktree: true,
            agent_working_dir: Some("team-a-api".into()),
        },
        Uuid::new_v4(),
        task.id,
    )
    .await
    .expect("workspace");
    WorkspaceRepo::create_many_members(
        &pool,
        workspace.id,
        &[
            CreateWorkspaceRepoMember {
                repo_id: repo_a.id,
                target_branch: "main".into(),
                member_dir_name: Some("team-a-api".into()),
                source_project_id: Some(project.id),
                is_primary: true,
            },
            CreateWorkspaceRepoMember {
                repo_id: repo_b.id,
                target_branch: "main".into(),
                member_dir_name: Some("team-b-api".into()),
                source_project_id: None,
                is_primary: false,
            },
        ],
    )
    .await
    .expect("members");

    let resolved = resolve_checkpoint_worktrees(&pool, Uuid::new_v4(), workspace.id)
        .await
        .expect("resolved");
    assert_eq!(resolved.len(), 2);
    assert!(resolved.contains(&(Some(repo_a.id), member_a)));
    assert!(resolved.contains(&(Some(repo_b.id), member_b)));
}

#[tokio::test]
async fn scoped_truncate_checkpoint_lookup_and_deletion_preserve_sibling_repos() {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("connect");
    sqlx::migrate!("../db/migrations")
        .run(&pool)
        .await
        .expect("migrate");

    let temp = tempfile::tempdir().expect("tempdir");
    let dir_primary = temp.path().join("primary");
    let dir_secondary = temp.path().join("secondary");
    std::fs::create_dir_all(&dir_primary).expect("mkdir primary");
    std::fs::create_dir_all(&dir_secondary).expect("mkdir secondary");

    let project = Project::create(
        &pool,
        &CreateProject {
            name: "ScopedTruncate".into(),
            root_path: temp.path().to_string_lossy().into_owned(),
            ..Default::default()
        },
        Uuid::new_v4(),
    )
    .await
    .expect("project");
    let repo_primary = ProjectRepo::add_repo_to_project(
        &pool,
        project.id,
        &dir_primary.to_string_lossy(),
        "primary",
    )
    .await
    .expect("repo primary")
    .id;
    let repo_secondary = ProjectRepo::add_repo_to_project(
        &pool,
        project.id,
        &dir_secondary.to_string_lossy(),
        "secondary",
    )
    .await
    .expect("repo secondary")
    .id;
    let task = Task::create(
        &pool,
        &CreateTask {
            project_id: project.id,
            title: "ScopedTruncate".into(),
            description: None,
            status: Some(TaskStatus::Todo),
            parent_workspace_id: None,
            image_ids: None,
        },
        Uuid::new_v4(),
    )
    .await
    .expect("task");
    let workspace = Workspace::create(
        &pool,
        &CreateWorkspace {
            project_id: project.id,
            parent_workspace_id: None,
            branch: "main".into(),
            container_ref: Some(temp.path().to_string_lossy().into_owned()),
            use_worktree: false,
            agent_working_dir: None,
        },
        Uuid::new_v4(),
        task.id,
    )
    .await
    .expect("workspace");
    let workspace_id = workspace.id;
    let session_id = Uuid::new_v4();
    sqlx::query("INSERT INTO sessions (id, workspace_id, executor) VALUES (?, ?, 'codex')")
        .bind(session_id)
        .bind(workspace_id)
        .execute(&pool)
        .await
        .expect("session");

    WorkspaceRepo::create_many_members(
        &pool,
        workspace_id,
        &[
            CreateWorkspaceRepoMember::simple(repo_secondary, "main", false),
            CreateWorkspaceRepoMember::simple(repo_primary, "main", true),
        ],
    )
    .await
    .expect("members");

    SessionCheckpoint::insert_with_ref(
        &pool,
        Uuid::new_v4(),
        session_id,
        1,
        repo_secondary,
        "sec-before-1",
        None,
        Some("sec-commit-1"),
    )
    .await
    .expect("cp sec 1");
    SessionCheckpoint::insert_with_ref(
        &pool,
        Uuid::new_v4(),
        session_id,
        1,
        repo_primary,
        "pri-before-1",
        None,
        Some("pri-commit-1"),
    )
    .await
    .expect("cp pri 1");
    SessionCheckpoint::insert_with_ref(
        &pool,
        Uuid::new_v4(),
        session_id,
        2,
        repo_secondary,
        "sec-before-2",
        None,
        Some("sec-commit-2"),
    )
    .await
    .expect("cp sec 2");

    // Unscoped lookup deterministically selects the primary repo's commit.
    let unscoped =
        resolve_truncate_checkpoint_commit(&pool, workspace_id, session_id, 1, None)
            .await
            .expect("unscoped");
    assert_eq!(unscoped.as_deref(), Some("pri-commit-1"));

    // Scoped lookup selects only the requested repo's commit.
    let scoped = resolve_truncate_checkpoint_commit(
        &pool,
        workspace_id,
        session_id,
        1,
        Some(&[repo_secondary]),
    )
    .await
    .expect("scoped");
    assert_eq!(scoped.as_deref(), Some("sec-commit-1"));

    // Scoped deletion drops repo_secondary's checkpoints >= 1 while preserving repo_primary.
    delete_checkpoints_from_ordinal(&pool, session_id, 1, Some(&[repo_secondary]))
        .await
        .expect("scoped delete");
    let remaining_ord1 = SessionCheckpoint::find_by_ordinal(&pool, session_id, 1)
        .await
        .expect("remaining 1");
    assert_eq!(remaining_ord1.len(), 1);
    assert_eq!(remaining_ord1[0].repo_id, repo_primary);
    let remaining_ord2 = SessionCheckpoint::find_by_ordinal(&pool, session_id, 2)
        .await
        .expect("remaining 2");
    assert!(remaining_ord2.is_empty());
}
