use std::collections::HashMap;

use agents::{
    HistoryPathDestination, HistoryScanEntry, LocalHistoryDestination, LocalHistoryScanPage,
    build_local_history_scan_page,
};
use db::{
    DbPool,
    models::plugin_host_store::{PluginHostStore, PluginHostStoreError},
};

/// Discover only source roots. Parsing session files starts after source selection.
pub async fn discover_local_history_sources(
    pool: &DbPool,
) -> Result<Vec<String>, application::ApplicationError> {
    let settings = PluginHostStore::from_pool(pool.clone())
        .list_agent_setting_envs()
        .await
        .map_err(crate::domains::internal_error)?;
    tokio::task::spawn_blocking(move || {
        let environments: HashMap<_, _> = settings.into_iter().collect();
        agents::AgentKind::built_in_bar_order()
            .filter(|kind| {
                let environment = environments
                    .get(kind.as_str())
                    .and_then(|raw| raw.as_deref())
                    .and_then(|raw| serde_json::from_str::<HashMap<String, String>>(raw).ok())
                    .unwrap_or_default();
                agents::configured_history_sources(*kind, &environment)
                    .iter()
                    .any(|source| source.path.exists())
            })
            .map(|kind| kind.as_str().to_owned())
            .collect()
    })
    .await
    .map_err(crate::domains::internal_error)
}

pub async fn assemble_local_history_scan_page(
    pool: &DbPool,
    sessions: Vec<HistoryScanEntry>,
) -> Result<LocalHistoryScanPage, PluginHostStoreError> {
    let store = PluginHostStore::from_pool(pool.clone());
    let imported = store.list_imported_history_session_keys().await?;
    let (path_records, project_records) = store.load_local_history_destinations().await?;
    let destinations = path_records
        .into_iter()
        .map(|record| HistoryPathDestination {
            path: record.path,
            project_id: record.project_id,
            project_name: record.project_name,
            workspace_id: record.workspace_id,
        })
        .collect::<Vec<_>>();
    let project_destinations = project_records
        .into_iter()
        .map(|record| LocalHistoryDestination {
            project_id: record.project_id,
            project_name: record.project_name,
            workspace_id: record.workspace_id,
            workspace_name: record.workspace_name,
        })
        .collect::<Vec<_>>();
    Ok(build_local_history_scan_page(
        sessions,
        &imported,
        &destinations,
        project_destinations,
    ))
}

#[cfg(test)]
mod tests {
    use agents::{AgentKind, HistoryScanEntry};
    use db::models::{
        project::{CreateProject, Project},
        project_repo::ProjectRepo,
        repo::Repo,
        task::{CreateTask, Task, TaskStatus},
        workspace::{CreateWorkspace, Workspace},
    };
    use uuid::Uuid;

    use super::*;

    async fn migrated_pool() -> DbPool {
        PluginHostStore::in_memory_migrated_pool_for_tests()
            .await
            .expect("memory db")
    }

    #[tokio::test]
    async fn discovers_configured_source_roots_without_parsing_history_or_creating_workspaces() {
        let pool = migrated_pool().await;
        let store = PluginHostStore::from_pool(pool.clone());
        let root = tempfile::tempdir().expect("history root");
        let projects = root.path().join("projects");
        std::fs::create_dir(&projects).expect("source directory");
        std::fs::write(projects.join("broken.jsonl"), "not a session").expect("invalid history");
        let environment = serde_json::json!({ "CLAUDE_CONFIG_DIR": root.path().to_str().unwrap() });
        store
            .set_agent_setting_env("claude_code", &environment.to_string())
            .await
            .expect("configured source");
        let sources = discover_local_history_sources(&pool)
            .await
            .expect("source discovery");
        assert!(sources.iter().any(|id| id == "claude_code"));
        assert!(!sources.iter().any(|id| id == "zcode"));
        let workspaces = store.count_workspaces().await.expect("workspace count");
        assert_eq!(workspaces, 0);
    }

    #[tokio::test]
    async fn directory_project_without_git_or_conversations_can_import_history() {
        let pool = migrated_pool().await;
        let project_id = Uuid::new_v4();
        Project::create(
            &pool,
            &CreateProject {
                name: "Notes".into(),
                root_path: "/Projects/Notes".into(),
                ..Default::default()
            },
            project_id,
        )
        .await
        .expect("directory project");
        let sessions = vec![HistoryScanEntry {
            source_agent: AgentKind::Codex,
            external_session_id: "notes-1".into(),
            title: Some("Notes history".into()),
            workspace_path: Some("/Projects/Notes".into()),
            message_count: 2,
            updated_at: None,
        }];
        let page = assemble_local_history_scan_page(&pool, sessions.clone())
            .await
            .expect("scan");
        assert_eq!(page.destinations.len(), 1);
        assert_eq!(page.folders[0].project_id, Some(project_id));
        let workspace_id = page.folders[0].workspace_id.expect("import workspace");
        let workspace = Workspace::find_by_id(&pool, workspace_id)
            .await
            .expect("workspace query")
            .expect("workspace");
        assert!(!workspace.use_worktree);
        assert_eq!(
            std::path::Path::new(workspace.container_ref.as_deref().expect("directory")),
            std::path::Path::new("/Projects/Notes")
        );
        assert!(workspace.branch.is_empty());
        let rescanned = assemble_local_history_scan_page(&pool, sessions)
            .await
            .expect("rescan");
        assert_eq!(rescanned.folders[0].workspace_id, Some(workspace_id));
    }

    #[tokio::test]
    async fn imported_project_without_conversations_is_an_import_destination() {
        let pool = migrated_pool().await;
        let project_id = Uuid::new_v4();
        Project::create(
            &pool,
            &CreateProject {
                name: "Dimo".into(),
                ..Default::default()
            },
            project_id,
        )
        .await
        .expect("create project");
        let repo = Repo::find_or_create(
            &pool,
            std::path::Path::new("/Users/mac/Projects/Dimo"),
            "Dimo",
        )
        .await
        .expect("create repo");
        ProjectRepo::create(&pool, project_id, repo.id)
            .await
            .expect("link repo");

        let page = assemble_local_history_scan_page(
            &pool,
            vec![HistoryScanEntry {
                source_agent: AgentKind::Codex,
                external_session_id: "codex-1".into(),
                title: Some("Local Codex".into()),
                workspace_path: Some(std::path::PathBuf::from("/Users/mac/Projects/Dimo")),
                message_count: 2,
                updated_at: None,
            }],
        )
        .await
        .expect("scan page");

        assert_eq!(page.folders.len(), 1);
        assert_eq!(page.destinations.len(), 1);
        assert_eq!(page.destinations[0].project_id, project_id);
        assert_eq!(page.folders[0].project_id, Some(project_id));
        assert!(page.folders[0].workspace_id.is_some());
        assert_eq!(
            page.folders[0].workspace_id,
            Some(page.destinations[0].workspace_id)
        );
        assert_eq!(page.importable_count, 1);
    }

    #[tokio::test]
    async fn existing_project_root_workspace_is_reused_as_the_import_destination() {
        let pool = migrated_pool().await;
        let project_id = Uuid::new_v4();
        Project::create(
            &pool,
            &CreateProject {
                name: "Dimo".into(),
                ..Default::default()
            },
            project_id,
        )
        .await
        .expect("create project");
        let repo = Repo::find_or_create(
            &pool,
            std::path::Path::new("/Users/mac/Projects/Dimo"),
            "Dimo",
        )
        .await
        .expect("create repo");
        ProjectRepo::create(&pool, project_id, repo.id)
            .await
            .expect("link repo");
        let task = Task::create(
            &pool,
            &CreateTask {
                project_id,
                title: "Existing root".into(),
                description: None,
                status: Some(TaskStatus::Todo),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .expect("create task");
        let workspace = Workspace::create(
            &pool,
            &CreateWorkspace {
                project_id,
                parent_workspace_id: None,
                branch: "main".into(),
                container_ref: Some("/Users/mac/Projects/Dimo".into()),
                use_worktree: false,
                agent_working_dir: None,
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .expect("create workspace");

        let page = assemble_local_history_scan_page(
            &pool,
            vec![HistoryScanEntry {
                source_agent: AgentKind::Codex,
                external_session_id: "codex-1".into(),
                title: Some("Local Codex".into()),
                workspace_path: Some(std::path::PathBuf::from("/private/Users/mac/Projects/Dimo")),
                message_count: 2,
                updated_at: None,
            }],
        )
        .await
        .expect("scan page");

        assert_eq!(page.destinations.len(), 1);
        assert_eq!(page.destinations[0].workspace_id, workspace.id);
        assert_eq!(page.folders[0].workspace_id, Some(workspace.id));
        assert_eq!(
            Workspace::fetch_by_project_id(&pool, project_id)
                .await
                .expect("list workspaces")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn worktree_only_project_still_gets_a_project_root_destination() {
        let pool = migrated_pool().await;
        let project_id = Uuid::new_v4();
        Project::create(
            &pool,
            &CreateProject {
                name: "Dimo".into(),
                ..Default::default()
            },
            project_id,
        )
        .await
        .expect("create project");
        let repo = Repo::find_or_create(
            &pool,
            std::path::Path::new("/Users/mac/Projects/Dimo"),
            "Dimo",
        )
        .await
        .expect("create repo");
        ProjectRepo::create(&pool, project_id, repo.id)
            .await
            .expect("link repo");
        let task = Task::create(
            &pool,
            &CreateTask {
                project_id,
                title: "Feature worktree".into(),
                description: None,
                status: Some(TaskStatus::Todo),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .expect("create task");
        let worktree = Workspace::create(
            &pool,
            &CreateWorkspace {
                project_id,
                parent_workspace_id: None,
                branch: "feature".into(),
                container_ref: Some("/Users/mac/Projects/Dimo/.worktrees/feature".into()),
                use_worktree: true,
                agent_working_dir: None,
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .expect("create worktree");

        let page = assemble_local_history_scan_page(
            &pool,
            vec![
                HistoryScanEntry {
                    source_agent: AgentKind::Codex,
                    external_session_id: "codex-root".into(),
                    title: Some("Root session".into()),
                    workspace_path: Some(std::path::PathBuf::from("/Users/mac/Projects/Dimo")),
                    message_count: 2,
                    updated_at: None,
                },
                HistoryScanEntry {
                    source_agent: AgentKind::Codex,
                    external_session_id: "codex-tree".into(),
                    title: Some("Worktree session".into()),
                    workspace_path: Some(std::path::PathBuf::from(
                        "/Users/mac/Projects/Dimo/.worktrees/feature",
                    )),
                    message_count: 1,
                    updated_at: None,
                },
            ],
        )
        .await
        .expect("scan page");

        assert_eq!(page.destinations.len(), 1);
        assert_ne!(page.destinations[0].workspace_id, worktree.id);
        let root = page
            .folders
            .iter()
            .find(|folder| folder.path == "/Users/mac/Projects/Dimo")
            .expect("root folder");
        let tree = page
            .folders
            .iter()
            .find(|folder| folder.path.ends_with("feature"))
            .expect("worktree folder");
        assert_eq!(root.workspace_id, Some(page.destinations[0].workspace_id));
        assert_eq!(tree.workspace_id, Some(worktree.id));
        assert_eq!(
            Workspace::fetch_by_project_id(&pool, project_id)
                .await
                .expect("list workspaces")
                .len(),
            2
        );
    }
}
