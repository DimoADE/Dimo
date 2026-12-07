use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};
use ts_rs::TS;
use uuid::Uuid;

use super::repo::{Repo, normalize_repo_path_for_display};

#[derive(Debug, Clone, FromRow, Serialize, Deserialize, TS)]
pub struct WorkspaceRepo {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub repo_id: Uuid,
    pub target_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_dir_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_project_id: Option<Uuid>,
    #[serde(default)]
    pub is_primary: bool,
    #[ts(type = "Date")]
    pub created_at: DateTime<Utc>,
    #[ts(type = "Date")]
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct CreateWorkspaceRepoMember {
    pub repo_id: Uuid,
    pub target_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_dir_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_project_id: Option<Uuid>,
    #[serde(default)]
    pub is_primary: bool,
}

impl CreateWorkspaceRepoMember {
    pub fn simple(repo_id: Uuid, target_branch: impl Into<String>, is_primary: bool) -> Self {
        Self {
            repo_id,
            target_branch: target_branch.into(),
            member_dir_name: None,
            source_project_id: None,
            is_primary,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RepoWithTargetBranch {
    #[serde(flatten)]
    pub repo: Repo,
    pub target_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_dir_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_project_id: Option<Uuid>,
    #[serde(default)]
    pub is_primary: bool,
}

impl RepoWithTargetBranch {
    pub fn effective_dir_name(&self) -> &str {
        self.member_dir_name
            .as_deref()
            .map(str::trim)
            .filter(|dir| !dir.is_empty())
            .unwrap_or(&self.repo.name)
    }
}

/// Repo info with copy_files configuration.
#[derive(Debug, Clone)]
pub struct RepoWithCopyFiles {
    pub id: Uuid,
    pub path: PathBuf,
    pub name: String,
    pub copy_files: Option<String>,
}

#[derive(Debug, FromRow)]
struct RepoRow {
    id: Uuid,
    path: String,
    name: String,
    display_name: String,
    setup_script: Option<String>,
    cleanup_script: Option<String>,
    archive_script: Option<String>,
    copy_files: Option<String>,
    parallel_setup_script: bool,
    dev_server_script: Option<String>,
    default_target_branch: Option<String>,
    default_working_dir: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<RepoRow> for Repo {
    fn from(row: RepoRow) -> Self {
        Self {
            id: row.id,
            path: PathBuf::from(row.path),
            name: row.name,
            display_name: row.display_name,
            setup_script: row.setup_script,
            cleanup_script: row.cleanup_script,
            archive_script: row.archive_script,
            copy_files: row.copy_files,
            parallel_setup_script: row.parallel_setup_script,
            dev_server_script: row.dev_server_script,
            default_target_branch: row.default_target_branch,
            default_working_dir: row.default_working_dir,
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
        .normalize_windows_path()
    }
}

#[derive(Debug, FromRow)]
struct RepoWithTargetBranchRow {
    id: Uuid,
    path: String,
    name: String,
    display_name: String,
    setup_script: Option<String>,
    cleanup_script: Option<String>,
    archive_script: Option<String>,
    copy_files: Option<String>,
    parallel_setup_script: bool,
    dev_server_script: Option<String>,
    default_target_branch: Option<String>,
    default_working_dir: Option<String>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    target_branch: String,
    member_dir_name: Option<String>,
    source_project_id: Option<Uuid>,
    is_primary: bool,
}

impl From<RepoWithTargetBranchRow> for RepoWithTargetBranch {
    fn from(row: RepoWithTargetBranchRow) -> Self {
        Self {
            repo: Repo {
                id: row.id,
                path: PathBuf::from(row.path),
                name: row.name,
                display_name: row.display_name,
                setup_script: row.setup_script,
                cleanup_script: row.cleanup_script,
                archive_script: row.archive_script,
                copy_files: row.copy_files,
                parallel_setup_script: row.parallel_setup_script,
                dev_server_script: row.dev_server_script,
                default_target_branch: row.default_target_branch,
                default_working_dir: row.default_working_dir,
                created_at: row.created_at,
                updated_at: row.updated_at,
            }
            .normalize_windows_path(),
            target_branch: row.target_branch,
            member_dir_name: row.member_dir_name,
            source_project_id: row.source_project_id,
            is_primary: row.is_primary,
        }
    }
}

const WORKSPACE_REPO_COLUMNS: &str = r#"
    id,
    workspace_id,
    repo_id,
    target_branch,
    member_dir_name,
    source_project_id,
    is_primary,
    created_at,
    updated_at
"#;

impl WorkspaceRepo {
    pub async fn create_many_members(
        pool: &SqlitePool,
        workspace_id: Uuid,
        members: &[CreateWorkspaceRepoMember],
    ) -> Result<Vec<Self>, sqlx::Error> {
        if members.is_empty() {
            return Ok(Vec::new());
        }

        // SQLite doesn't have great support for bulk inserts with RETURNING,
        // so we use a transaction to batch the inserts atomically.
        let mut tx = pool.begin().await?;
        let mut results = Vec::with_capacity(members.len());
        let sql = format!(
            "INSERT INTO workspace_repos (
                 id, workspace_id, repo_id, target_branch, member_dir_name, source_project_id, is_primary
             )
             VALUES (?, ?, ?, ?, ?, ?, ?)
             RETURNING {WORKSPACE_REPO_COLUMNS}"
        );

        for member in members {
            let id = Uuid::new_v4();
            let workspace_repo = sqlx::query_as::<_, Self>(&sql)
                .bind(id)
                .bind(workspace_id)
                .bind(member.repo_id)
                .bind(&member.target_branch)
                .bind(member.member_dir_name.as_deref())
                .bind(member.source_project_id)
                .bind(member.is_primary)
                .fetch_one(&mut *tx)
                .await?;
            results.push(workspace_repo);
        }

        tx.commit().await?;
        Ok(results)
    }

    pub async fn insert_member(
        pool: &SqlitePool,
        workspace_id: Uuid,
        member: &CreateWorkspaceRepoMember,
    ) -> Result<Self, sqlx::Error> {
        let id = Uuid::new_v4();
        sqlx::query_as::<_, Self>(&format!(
            "INSERT INTO workspace_repos (
                 id, workspace_id, repo_id, target_branch, member_dir_name, source_project_id, is_primary
             )
             VALUES (?, ?, ?, ?, ?, ?, ?)
             RETURNING {WORKSPACE_REPO_COLUMNS}"
        ))
        .bind(id)
        .bind(workspace_id)
        .bind(member.repo_id)
        .bind(&member.target_branch)
        .bind(member.member_dir_name.as_deref())
        .bind(member.source_project_id)
        .bind(member.is_primary)
        .fetch_one(pool)
        .await
    }

    pub async fn delete_member(
        pool: &SqlitePool,
        workspace_id: Uuid,
        repo_id: Uuid,
    ) -> Result<u64, sqlx::Error> {
        let result =
            sqlx::query("DELETE FROM workspace_repos WHERE workspace_id = ? AND repo_id = ?")
                .bind(workspace_id)
                .bind(repo_id)
                .execute(pool)
                .await?;
        Ok(result.rows_affected())
    }

    pub async fn find_by_workspace_id(
        pool: &SqlitePool,
        workspace_id: Uuid,
    ) -> Result<Vec<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "SELECT {WORKSPACE_REPO_COLUMNS}
             FROM workspace_repos
             WHERE workspace_id = ?
             ORDER BY is_primary DESC, created_at ASC"
        ))
        .bind(workspace_id)
        .fetch_all(pool)
        .await
    }

    pub async fn find_repos_for_workspace(
        pool: &SqlitePool,
        workspace_id: Uuid,
    ) -> Result<Vec<Repo>, sqlx::Error> {
        let rows = sqlx::query_as::<_, RepoRow>(
            r#"SELECT r.id,
                      r.path,
                      r.name,
                      r.display_name,
                      r.setup_script,
                      r.cleanup_script,
                      r.archive_script,
                      r.copy_files,
                      r.parallel_setup_script,
                      r.dev_server_script,
                      r.default_target_branch,
                      r.default_working_dir,
                      r.created_at,
                      r.updated_at
               FROM repos r
               JOIN workspace_repos wr ON r.id = wr.repo_id
               WHERE wr.workspace_id = ?
               ORDER BY wr.is_primary DESC, r.display_name ASC"#,
        )
        .bind(workspace_id)
        .fetch_all(pool)
        .await?;

        Ok(rows.into_iter().map(Repo::from).collect())
    }

    pub async fn find_repos_with_target_branch_for_workspace(
        pool: &SqlitePool,
        workspace_id: Uuid,
    ) -> Result<Vec<RepoWithTargetBranch>, sqlx::Error> {
        let rows = sqlx::query_as::<_, RepoWithTargetBranchRow>(
            r#"SELECT r.id,
                      r.path,
                      r.name,
                      r.display_name,
                      r.setup_script,
                      r.cleanup_script,
                      r.archive_script,
                      r.copy_files,
                      r.parallel_setup_script,
                      r.dev_server_script,
                      r.default_target_branch,
                      r.default_working_dir,
                      r.created_at,
                      r.updated_at,
                      wr.target_branch,
                      wr.member_dir_name,
                      wr.source_project_id,
                      wr.is_primary
               FROM repos r
               JOIN workspace_repos wr ON r.id = wr.repo_id
               WHERE wr.workspace_id = ?
               ORDER BY wr.is_primary DESC, r.display_name ASC"#,
        )
        .bind(workspace_id)
        .fetch_all(pool)
        .await?;

        Ok(rows.into_iter().map(RepoWithTargetBranch::from).collect())
    }

    pub async fn find_reusable_non_worktree_workspace_id(
        pool: &SqlitePool,
        project_id: Uuid,
        repos: &[CreateWorkspaceRepoMember],
    ) -> Result<Option<Uuid>, sqlx::Error> {
        if !repos.is_empty() {
            let mut query = String::from(
                r#"SELECT w.id
               FROM workspaces w
               JOIN tasks t ON t.id = w.task_id
               JOIN workspace_repos wr ON wr.workspace_id = w.id
               WHERE w.use_worktree = FALSE
                 AND w.archived = FALSE
                 AND t.project_id = ?
               GROUP BY w.id
               HAVING COUNT(*) = ?
                  AND SUM(CASE WHEN "#,
            );

            for (index, _) in repos.iter().enumerate() {
                if index > 0 {
                    query.push_str(" OR ");
                }
                query.push_str("(wr.repo_id = ? AND wr.target_branch = ?)");
            }

            query.push_str(
                r#" THEN 1 ELSE 0 END) = ?
               ORDER BY w.created_at ASC
               LIMIT 1"#,
            );

            let mut sql = sqlx::query_scalar::<_, Uuid>(&query)
                .bind(project_id)
                .bind(repos.len() as i64);

            for repo in repos {
                sql = sql.bind(repo.repo_id).bind(repo.target_branch.clone());
            }

            if let Some(workspace_id) = sql.bind(repos.len() as i64).fetch_optional(pool).await? {
                return Ok(Some(workspace_id));
            }
        }

        // A project has one project-root workspace (the folder itself). Older
        // directory-root rows may have no workspace_repos, and a later ensure
        // for another branch used to create a second use_worktree=false row.
        sqlx::query_scalar::<_, Uuid>(
            r#"SELECT id
               FROM workspaces
               WHERE use_worktree = FALSE
                 AND archived = FALSE
                 AND project_id = ?
               ORDER BY created_at ASC
               LIMIT 1"#,
        )
        .bind(project_id)
        .fetch_optional(pool)
        .await
    }

    pub async fn find_by_workspace_and_repo_id(
        pool: &SqlitePool,
        workspace_id: Uuid,
        repo_id: Uuid,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "SELECT {WORKSPACE_REPO_COLUMNS}
             FROM workspace_repos
             WHERE workspace_id = ? AND repo_id = ?"
        ))
        .bind(workspace_id)
        .bind(repo_id)
        .fetch_optional(pool)
        .await
    }

    pub async fn update_target_branch(
        pool: &SqlitePool,
        workspace_id: Uuid,
        repo_id: Uuid,
        new_target_branch: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query!(
            "UPDATE workspace_repos SET target_branch = $1, updated_at = datetime('now') WHERE workspace_id = $2 AND repo_id = $3",
            new_target_branch,
            workspace_id,
            repo_id
        )
        .execute(pool)
        .await?;
        Ok(())
    }

    /// Find repos for a workspace with their copy_files configuration.
    pub async fn find_repos_with_copy_files(
        pool: &SqlitePool,
        workspace_id: Uuid,
    ) -> Result<Vec<RepoWithCopyFiles>, sqlx::Error> {
        let rows = sqlx::query!(
            r#"SELECT r.id as "id!: Uuid", r.path, r.name, r.copy_files
               FROM repos r
               JOIN workspace_repos wr ON r.id = wr.repo_id
               WHERE wr.workspace_id = $1
               ORDER BY wr.is_primary DESC, r.display_name ASC"#,
            workspace_id
        )
        .fetch_all(pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|row| RepoWithCopyFiles {
                id: row.id,
                path: normalize_repo_path_for_display(PathBuf::from(row.path).as_path()),
                name: row.name,
                copy_files: row.copy_files,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use sqlx::{
        SqlitePool,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    };
    use uuid::Uuid;

    use super::{CreateWorkspaceRepoMember, WorkspaceRepo};

    async fn setup_test_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory db");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("run migrations");
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&pool)
            .await
            .expect("enable foreign_keys");
        pool
    }

    async fn insert_project(pool: &SqlitePool, name: &str, root_path: &str) -> Uuid {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, ?, ?, 0)")
            .bind(id)
            .bind(name)
            .bind(root_path)
            .execute(pool)
            .await
            .expect("insert project");
        id
    }

    async fn insert_repo(pool: &SqlitePool, name: &str, display_name: &str, path: &str) -> Uuid {
        let id = Uuid::new_v4();
        sqlx::query("INSERT INTO repos (id, path, name, display_name) VALUES (?, ?, ?, ?)")
            .bind(id)
            .bind(path)
            .bind(name)
            .bind(display_name)
            .execute(pool)
            .await
            .expect("insert repo");
        id
    }

    async fn insert_workspace(pool: &SqlitePool, project_id: Uuid) -> Uuid {
        let task_id = Uuid::new_v4();
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'task')")
            .bind(task_id)
            .bind(project_id)
            .execute(pool)
            .await
            .expect("insert task");

        let workspace_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO workspaces (id, task_id, project_id, branch, use_worktree) VALUES (?, ?, ?, 'feat/bundle', 1)",
        )
        .bind(workspace_id)
        .bind(task_id)
        .bind(project_id)
        .execute(pool)
        .await
        .expect("insert workspace");

        workspace_id
    }

    #[tokio::test]
    async fn bundle_members_store_metadata_and_sort_primary_first() {
        let pool = setup_test_pool().await;
        let primary_project = insert_project(&pool, "zeta-app", "/repos/zeta-app").await;
        let linked_project_a = insert_project(&pool, "alpha-lib", "/repos/alpha-lib").await;
        let linked_project_b = insert_project(&pool, "beta-api", "/repos/team-b/api").await;

        let ws = insert_workspace(&pool, primary_project).await;
        let repo_primary = insert_repo(&pool, "zeta-app", "Zeta App", "/repos/zeta-app").await;
        let repo_alpha = insert_repo(&pool, "alpha-lib", "Alpha Lib", "/repos/alpha-lib").await;
        let repo_beta = insert_repo(&pool, "api", "Beta API", "/repos/team-b/api").await;

        let created = WorkspaceRepo::create_many_members(
            &pool,
            ws,
            &[
                CreateWorkspaceRepoMember {
                    repo_id: repo_alpha,
                    target_branch: "main".to_string(),
                    member_dir_name: Some("alpha-lib".to_string()),
                    source_project_id: Some(linked_project_a),
                    is_primary: false,
                },
                CreateWorkspaceRepoMember {
                    repo_id: repo_primary,
                    target_branch: "main".to_string(),
                    member_dir_name: Some("zeta-app".to_string()),
                    source_project_id: Some(primary_project),
                    is_primary: true,
                },
            ],
        )
        .await
        .expect("create_many_members");
        assert_eq!(created.len(), 2);

        let inserted = WorkspaceRepo::insert_member(
            &pool,
            ws,
            &CreateWorkspaceRepoMember {
                repo_id: repo_beta,
                target_branch: "develop".to_string(),
                member_dir_name: Some("team-b-api".to_string()),
                source_project_id: Some(linked_project_b),
                is_primary: false,
            },
        )
        .await
        .expect("insert_member");
        assert_eq!(inserted.member_dir_name.as_deref(), Some("team-b-api"));
        assert_eq!(inserted.source_project_id, Some(linked_project_b));
        assert!(!inserted.is_primary);

        // Primary repo must appear first even though its display_name ("Zeta App") sorts last.
        let with_branches = WorkspaceRepo::find_repos_with_target_branch_for_workspace(&pool, ws)
            .await
            .expect("find_repos_with_target_branch_for_workspace");
        assert_eq!(with_branches.len(), 3);
        assert_eq!(with_branches[0].repo.id, repo_primary);
        assert!(with_branches[0].is_primary);
        assert_eq!(with_branches[0].effective_dir_name(), "zeta-app");
        assert_eq!(with_branches[0].source_project_id, Some(primary_project));

        assert_eq!(with_branches[1].repo.id, repo_alpha);
        assert!(!with_branches[1].is_primary);
        assert_eq!(with_branches[1].effective_dir_name(), "alpha-lib");

        assert_eq!(with_branches[2].repo.id, repo_beta);
        assert!(!with_branches[2].is_primary);
        assert_eq!(
            with_branches[2].member_dir_name.as_deref(),
            Some("team-b-api")
        );
        assert_eq!(with_branches[2].effective_dir_name(), "team-b-api");
        assert_eq!(with_branches[2].target_branch, "develop");

        let repos_only = WorkspaceRepo::find_repos_for_workspace(&pool, ws)
            .await
            .expect("find_repos_for_workspace");
        assert_eq!(
            repos_only.iter().map(|r| r.id).collect::<Vec<_>>(),
            vec![repo_primary, repo_alpha, repo_beta]
        );

        let rows = WorkspaceRepo::find_by_workspace_id(&pool, ws)
            .await
            .expect("find_by_workspace_id");
        assert_eq!(rows[0].repo_id, repo_primary);
        assert!(rows[0].is_primary);

        // Deleting a linked source project sets source_project_id to NULL rather than removing the member row.
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(linked_project_b)
            .execute(&pool)
            .await
            .expect("delete linked project");
        let beta_after_project_delete =
            WorkspaceRepo::find_by_workspace_and_repo_id(&pool, ws, repo_beta)
                .await
                .expect("find beta after project delete")
                .expect("beta member row still exists");
        assert!(beta_after_project_delete.source_project_id.is_none());

        // delete_member removes only the targeted member.
        let deleted = WorkspaceRepo::delete_member(&pool, ws, repo_beta)
            .await
            .expect("delete_member");
        assert_eq!(deleted, 1);
        assert!(
            WorkspaceRepo::find_by_workspace_and_repo_id(&pool, ws, repo_beta)
                .await
                .expect("find deleted beta")
                .is_none()
        );
    }

    #[tokio::test]
    async fn simple_members_and_partial_unique_indexes_enforced() {
        let pool = setup_test_pool().await;
        let project = insert_project(&pool, "main-proj", "/repos/main-proj").await;
        let ws = insert_workspace(&pool, project).await;
        let repo_a = insert_repo(&pool, "repo-a", "Repo A", "/repos/repo-a").await;
        let repo_b = insert_repo(&pool, "repo-b", "Repo B", "/repos/repo-b").await;
        let repo_c = insert_repo(&pool, "repo-c", "Repo C", "/repos/repo-c").await;

        let created = WorkspaceRepo::create_many_members(
            &pool,
            ws,
            &[
                CreateWorkspaceRepoMember::simple(repo_a, "main", true),
                CreateWorkspaceRepoMember {
                    repo_id: repo_b,
                    target_branch: "main".to_string(),
                    member_dir_name: Some("shared-dir".to_string()),
                    source_project_id: None,
                    is_primary: false,
                },
            ],
        )
        .await
        .expect("create_many_members");

        assert_eq!(created.len(), 2);
        assert!(created[0].is_primary);
        assert!(created[0].member_dir_name.is_none());
        assert!(!created[1].is_primary);

        let with_branches = WorkspaceRepo::find_repos_with_target_branch_for_workspace(&pool, ws)
            .await
            .expect("find_repos_with_target_branch_for_workspace");
        assert_eq!(with_branches[0].effective_dir_name(), "repo-a");
        assert_eq!(with_branches[1].effective_dir_name(), "shared-dir");

        // Second primary repo in the same workspace must violate idx_workspace_repos_one_primary.
        let dup_primary = WorkspaceRepo::insert_member(
            &pool,
            ws,
            &CreateWorkspaceRepoMember::simple(repo_c, "main", true),
        )
        .await;
        assert!(
            dup_primary.is_err(),
            "second is_primary = 1 repo in the same workspace must violate partial unique index"
        );

        // Duplicate non-null member_dir_name in the same workspace must violate idx_workspace_repos_member_dir_unique.
        let dup_dir = WorkspaceRepo::insert_member(
            &pool,
            ws,
            &CreateWorkspaceRepoMember {
                repo_id: repo_c,
                target_branch: "main".to_string(),
                member_dir_name: Some("shared-dir".to_string()),
                source_project_id: None,
                is_primary: false,
            },
        )
        .await;
        assert!(
            dup_dir.is_err(),
            "duplicate non-null member_dir_name in the same workspace must violate partial unique index"
        );
    }
}
