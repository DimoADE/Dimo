use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{Executor, FromRow, Sqlite, SqlitePool, Type};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS, Type)]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum LinkedDirectoryAccessMode {
    #[default]
    ReadWrite,
    ReadOnly,
}

impl LinkedDirectoryAccessMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ReadWrite => "read_write",
            Self::ReadOnly => "read_only",
        }
    }

    pub fn from_str_lossy(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "read_only" => Self::ReadOnly,
            _ => Self::ReadWrite,
        }
    }
}

impl fmt::Display for LinkedDirectoryAccessMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SessionDirectorySource {
    ProjectLink,
    SessionOverride,
}

#[derive(Debug, Clone, PartialEq, Eq, FromRow, Serialize, Deserialize, TS)]
pub struct ProjectLink {
    pub id: Uuid,
    pub project_id: Uuid,
    pub target_project_id: Option<Uuid>,
    pub external_path: Option<String>,
    pub label: Option<String>,
    pub access_mode: LinkedDirectoryAccessMode,
    pub sort_order: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ProjectLinkView {
    pub id: Uuid,
    pub project_id: Uuid,
    pub target_project_id: Option<Uuid>,
    pub resolved_path: String,
    pub display_name: String,
    pub is_git: bool,
    pub path_exists: bool,
    pub access_mode: LinkedDirectoryAccessMode,
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, FromRow, Serialize, Deserialize, TS)]
pub struct SessionExtraDirectory {
    pub id: Uuid,
    pub session_id: Uuid,
    pub target_project_id: Option<Uuid>,
    pub path: String,
    pub label: Option<String>,
    pub access_mode: LinkedDirectoryAccessMode,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SessionExtraDirectoryView {
    pub id: Uuid,
    pub session_id: Uuid,
    pub target_project_id: Option<Uuid>,
    pub path: String,
    pub display_name: String,
    pub is_git: bool,
    pub path_exists: bool,
    pub access_mode: LinkedDirectoryAccessMode,
    /// `project_link` comes from the project's persistent links; `session_override` comes from a session-scoped mount.
    pub source: SessionDirectorySource,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ProjectLinkInput {
    #[serde(default)]
    pub target_project_id: Option<Uuid>,
    #[serde(default)]
    pub external_path: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub access_mode: Option<LinkedDirectoryAccessMode>,
}

const PROJECT_LINK_COLUMNS: &str = r#"
    id,
    project_id,
    target_project_id,
    external_path,
    label,
    access_mode,
    sort_order,
    created_at,
    updated_at
"#;

const SESSION_EXTRA_DIR_COLUMNS: &str = r#"
    id,
    session_id,
    target_project_id,
    path,
    label,
    access_mode,
    created_at
"#;

impl ProjectLink {
    pub async fn find_by_project_id(
        pool: &SqlitePool,
        project_id: Uuid,
    ) -> Result<Vec<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "SELECT {PROJECT_LINK_COLUMNS}
             FROM project_links
             WHERE project_id = ?
             ORDER BY sort_order ASC, created_at ASC, rowid ASC"
        ))
        .bind(project_id)
        .fetch_all(pool)
        .await
    }

    pub async fn find_by_id(pool: &SqlitePool, id: Uuid) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "SELECT {PROJECT_LINK_COLUMNS}
             FROM project_links
             WHERE id = ?"
        ))
        .bind(id)
        .fetch_optional(pool)
        .await
    }

    pub async fn create(
        executor: impl Executor<'_, Database = Sqlite>,
        project_id: Uuid,
        input: &ProjectLinkInput,
        sort_order: i64,
    ) -> Result<Self, sqlx::Error> {
        let id = Uuid::new_v4();
        let access_mode = input.access_mode.unwrap_or_default();
        sqlx::query_as::<_, Self>(&format!(
            "INSERT INTO project_links (
                 id, project_id, target_project_id, external_path, label, access_mode, sort_order
             )
             VALUES (?, ?, ?, ?, ?, ?, ?)
             RETURNING {PROJECT_LINK_COLUMNS}"
        ))
        .bind(id)
        .bind(project_id)
        .bind(input.target_project_id)
        .bind(input.external_path.as_deref())
        .bind(input.label.as_deref())
        .bind(access_mode)
        .bind(sort_order)
        .fetch_one(executor)
        .await
    }

    pub async fn update_access_mode(
        pool: &SqlitePool,
        id: Uuid,
        access_mode: LinkedDirectoryAccessMode,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "UPDATE project_links
             SET access_mode = ?, updated_at = datetime('now', 'subsec')
             WHERE id = ?
             RETURNING {PROJECT_LINK_COLUMNS}"
        ))
        .bind(access_mode)
        .bind(id)
        .fetch_optional(pool)
        .await
    }

    pub async fn delete(pool: &SqlitePool, id: Uuid) -> Result<u64, sqlx::Error> {
        let result = sqlx::query("DELETE FROM project_links WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected())
    }

    pub async fn delete_for_project(
        pool: &SqlitePool,
        project_id: Uuid,
        id: Uuid,
    ) -> Result<u64, sqlx::Error> {
        let result = sqlx::query("DELETE FROM project_links WHERE id = ? AND project_id = ?")
            .bind(id)
            .bind(project_id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected())
    }

    /// Atomically replaces all persistent links for `project_id` inside a single SQLite transaction.
    /// Any constraint violation rolls back the entire batch, preserving existing rows.
    pub async fn replace_all_for_project(
        pool: &SqlitePool,
        project_id: Uuid,
        items: &[ProjectLinkInput],
    ) -> Result<Vec<Self>, sqlx::Error> {
        let mut tx = pool.begin().await?;
        sqlx::query("DELETE FROM project_links WHERE project_id = ?")
            .bind(project_id)
            .execute(&mut *tx)
            .await?;

        let mut created = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            let link = Self::create(&mut *tx, project_id, item, idx as i64).await?;
            created.push(link);
        }

        tx.commit().await?;
        Ok(created)
    }
}

impl SessionExtraDirectory {
    pub async fn find_by_session_id(
        pool: &SqlitePool,
        session_id: Uuid,
    ) -> Result<Vec<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "SELECT {SESSION_EXTRA_DIR_COLUMNS}
             FROM session_extra_directories
             WHERE session_id = ?
             ORDER BY created_at ASC, rowid ASC"
        ))
        .bind(session_id)
        .fetch_all(pool)
        .await
    }

    pub async fn find_by_id(pool: &SqlitePool, id: Uuid) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "SELECT {SESSION_EXTRA_DIR_COLUMNS}
             FROM session_extra_directories
             WHERE id = ?"
        ))
        .bind(id)
        .fetch_optional(pool)
        .await
    }

    /// Inserts a session-scoped extra directory or returns the existing row when `(session_id, path)` already exists.
    pub async fn create_or_get(
        pool: &SqlitePool,
        session_id: Uuid,
        target_project_id: Option<Uuid>,
        path: &str,
        label: Option<&str>,
        access_mode: LinkedDirectoryAccessMode,
    ) -> Result<Self, sqlx::Error> {
        let id = Uuid::new_v4();
        let inserted = sqlx::query_as::<_, Self>(&format!(
            "INSERT INTO session_extra_directories (
                 id, session_id, target_project_id, path, label, access_mode
             )
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(session_id, path) DO NOTHING
             RETURNING {SESSION_EXTRA_DIR_COLUMNS}"
        ))
        .bind(id)
        .bind(session_id)
        .bind(target_project_id)
        .bind(path)
        .bind(label)
        .bind(access_mode)
        .fetch_optional(pool)
        .await?;

        if let Some(row) = inserted {
            return Ok(row);
        }

        sqlx::query_as::<_, Self>(&format!(
            "SELECT {SESSION_EXTRA_DIR_COLUMNS}
             FROM session_extra_directories
             WHERE session_id = ? AND path = ?"
        ))
        .bind(session_id)
        .bind(path)
        .fetch_one(pool)
        .await
    }

    pub async fn delete(pool: &SqlitePool, id: Uuid) -> Result<u64, sqlx::Error> {
        let result = sqlx::query("DELETE FROM session_extra_directories WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected())
    }

    pub async fn delete_for_session(
        pool: &SqlitePool,
        session_id: Uuid,
        id: Uuid,
    ) -> Result<u64, sqlx::Error> {
        let result = sqlx::query(
            "DELETE FROM session_extra_directories WHERE id = ? AND session_id = ?",
        )
        .bind(id)
        .bind(session_id)
        .execute(pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn delete_by_session_and_path(
        pool: &SqlitePool,
        session_id: Uuid,
        path: &str,
    ) -> Result<u64, sqlx::Error> {
        let result = sqlx::query(
            "DELETE FROM session_extra_directories WHERE session_id = ? AND path = ?",
        )
        .bind(session_id)
        .bind(path)
        .execute(pool)
        .await?;
        Ok(result.rows_affected())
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

    use super::{
        LinkedDirectoryAccessMode, ProjectLink, ProjectLinkInput, SessionDirectorySource,
        SessionExtraDirectory,
    };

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
        sqlx::query(
            "INSERT INTO projects (id, name, root_path, hidden) VALUES (?, ?, ?, 0)",
        )
        .bind(id)
        .bind(name)
        .bind(root_path)
        .execute(pool)
        .await
        .expect("insert project");
        id
    }

    async fn insert_session(pool: &SqlitePool, project_id: Uuid) -> Uuid {
        let task_id = Uuid::new_v4();
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'test task')")
            .bind(task_id)
            .bind(project_id)
            .execute(pool)
            .await
            .expect("insert task");

        let workspace_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO workspaces (id, task_id, project_id, branch) VALUES (?, ?, ?, 'main')",
        )
        .bind(workspace_id)
        .bind(task_id)
        .bind(project_id)
        .execute(pool)
        .await
        .expect("insert workspace");

        let session_id = Uuid::new_v4();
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
    fn access_mode_string_helpers_and_serde() {
        assert_eq!(LinkedDirectoryAccessMode::ReadWrite.as_str(), "read_write");
        assert_eq!(LinkedDirectoryAccessMode::ReadOnly.as_str(), "read_only");
        assert_eq!(
            LinkedDirectoryAccessMode::from_str_lossy("read_only"),
            LinkedDirectoryAccessMode::ReadOnly
        );
        assert_eq!(
            LinkedDirectoryAccessMode::from_str_lossy(" READ_ONLY "),
            LinkedDirectoryAccessMode::ReadOnly
        );
        assert_eq!(
            LinkedDirectoryAccessMode::from_str_lossy("read_write"),
            LinkedDirectoryAccessMode::ReadWrite
        );
        assert_eq!(
            LinkedDirectoryAccessMode::from_str_lossy("unknown"),
            LinkedDirectoryAccessMode::ReadWrite
        );
        assert_eq!(
            serde_json::to_string(&LinkedDirectoryAccessMode::ReadWrite).unwrap(),
            "\"read_write\""
        );
        assert_eq!(
            serde_json::to_string(&SessionDirectorySource::ProjectLink).unwrap(),
            "\"project_link\""
        );
        assert_eq!(
            serde_json::to_string(&SessionDirectorySource::SessionOverride).unwrap(),
            "\"session_override\""
        );
    }

    #[tokio::test]
    async fn project_link_crud_lifecycle() {
        let pool = setup_test_pool().await;
        let project_a = insert_project(&pool, "frontend", "/repo/frontend").await;
        let project_b = insert_project(&pool, "backend", "/repo/backend").await;

        let link_proj = ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: Some(project_b),
                external_path: None,
                label: Some("Backend API".to_string()),
                access_mode: Some(LinkedDirectoryAccessMode::ReadWrite),
            },
            0,
        )
        .await
        .expect("create target_project link");

        let link_ext = ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: None,
                external_path: Some("/shared/docs".to_string()),
                label: None,
                access_mode: None,
            },
            1,
        )
        .await
        .expect("create external_path link");

        assert_eq!(link_ext.access_mode, LinkedDirectoryAccessMode::ReadWrite);

        let found = ProjectLink::find_by_id(&pool, link_proj.id)
            .await
            .expect("find_by_id")
            .expect("link exists");
        assert_eq!(found.target_project_id, Some(project_b));
        assert_eq!(found.label.as_deref(), Some("Backend API"));

        let listed = ProjectLink::find_by_project_id(&pool, project_a)
            .await
            .expect("find_by_project_id");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, link_proj.id);
        assert_eq!(listed[1].id, link_ext.id);

        let updated = ProjectLink::update_access_mode(
            &pool,
            link_proj.id,
            LinkedDirectoryAccessMode::ReadOnly,
        )
        .await
        .expect("update_access_mode")
        .expect("updated row");
        assert_eq!(updated.access_mode, LinkedDirectoryAccessMode::ReadOnly);

        let missing_update = ProjectLink::update_access_mode(
            &pool,
            Uuid::new_v4(),
            LinkedDirectoryAccessMode::ReadOnly,
        )
        .await
        .expect("update missing");
        assert!(missing_update.is_none());

        assert_eq!(
            ProjectLink::delete(&pool, link_proj.id)
                .await
                .expect("delete"),
            1
        );
        assert!(
            ProjectLink::find_by_id(&pool, link_proj.id)
                .await
                .expect("find after delete")
                .is_none()
        );
        assert_eq!(
            ProjectLink::find_by_project_id(&pool, project_a)
                .await
                .expect("list remaining")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn project_link_check_and_unique_constraints() {
        let pool = setup_test_pool().await;
        let project_a = insert_project(&pool, "alpha", "/repo/alpha").await;
        let project_b = insert_project(&pool, "beta", "/repo/beta").await;

        // Self-link CHECK constraint rejection
        let self_link = ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: Some(project_a),
                external_path: None,
                label: None,
                access_mode: None,
            },
            0,
        )
        .await;
        assert!(self_link.is_err(), "self-link must violate CHECK constraint");

        // Neither target_project_id nor external_path set
        let neither = ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: None,
                external_path: None,
                label: None,
                access_mode: None,
            },
            0,
        )
        .await;
        assert!(neither.is_err(), "both NULL must violate CHECK constraint");

        // Both target_project_id and external_path set
        let both = ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: Some(project_b),
                external_path: Some("/repo/beta".to_string()),
                label: None,
                access_mode: None,
            },
            0,
        )
        .await;
        assert!(both.is_err(), "both non-NULL must violate CHECK constraint");

        // Duplicate target_project_id unique partial index rejection
        ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: Some(project_b),
                external_path: None,
                label: None,
                access_mode: None,
            },
            0,
        )
        .await
        .expect("first target link");

        let dup_target = ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: Some(project_b),
                external_path: None,
                label: None,
                access_mode: None,
            },
            1,
        )
        .await;
        assert!(
            dup_target.is_err(),
            "duplicate (project_id, target_project_id) must violate partial unique index"
        );

        // Duplicate external_path unique partial index rejection
        ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: None,
                external_path: Some("/ext/shared".to_string()),
                label: None,
                access_mode: None,
            },
            2,
        )
        .await
        .expect("first external link");

        let dup_ext = ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: None,
                external_path: Some("/ext/shared".to_string()),
                label: None,
                access_mode: None,
            },
            3,
        )
        .await;
        assert!(
            dup_ext.is_err(),
            "duplicate (project_id, external_path) must violate partial unique index"
        );
    }

    #[tokio::test]
    async fn replace_all_for_project_is_atomic() {
        let pool = setup_test_pool().await;
        let project_a = insert_project(&pool, "alpha", "/repo/alpha").await;
        let project_b = insert_project(&pool, "beta", "/repo/beta").await;
        let project_c = insert_project(&pool, "gamma", "/repo/gamma").await;

        let initial = ProjectLink::replace_all_for_project(
            &pool,
            project_a,
            &[
                ProjectLinkInput {
                    target_project_id: Some(project_b),
                    external_path: None,
                    label: Some("Beta".to_string()),
                    access_mode: Some(LinkedDirectoryAccessMode::ReadWrite),
                },
                ProjectLinkInput {
                    target_project_id: None,
                    external_path: Some("/ext/initial".to_string()),
                    label: None,
                    access_mode: Some(LinkedDirectoryAccessMode::ReadOnly),
                },
            ],
        )
        .await
        .expect("initial replace_all_for_project");
        assert_eq!(initial.len(), 2);
        assert_eq!(initial[0].sort_order, 0);
        assert_eq!(initial[1].sort_order, 1);

        // Attempt a batch whose second item violates self-link CHECK constraint; transaction must roll back.
        let failed = ProjectLink::replace_all_for_project(
            &pool,
            project_a,
            &[
                ProjectLinkInput {
                    target_project_id: Some(project_c),
                    external_path: None,
                    label: None,
                    access_mode: None,
                },
                ProjectLinkInput {
                    target_project_id: Some(project_a),
                    external_path: None,
                    label: None,
                    access_mode: None,
                },
            ],
        )
        .await;
        assert!(failed.is_err(), "invalid batch must fail");

        let preserved = ProjectLink::find_by_project_id(&pool, project_a)
            .await
            .expect("find after rollback");
        assert_eq!(preserved.len(), 2);
        assert_eq!(preserved[0].target_project_id, Some(project_b));
        assert_eq!(preserved[1].external_path.as_deref(), Some("/ext/initial"));

        // Valid replacement commits cleanly.
        let replaced = ProjectLink::replace_all_for_project(
            &pool,
            project_a,
            &[ProjectLinkInput {
                target_project_id: Some(project_c),
                external_path: None,
                label: Some("Gamma".to_string()),
                access_mode: Some(LinkedDirectoryAccessMode::ReadOnly),
            }],
        )
        .await
        .expect("valid replacement");
        assert_eq!(replaced.len(), 1);
        assert_eq!(replaced[0].target_project_id, Some(project_c));
        assert_eq!(replaced[0].sort_order, 0);
    }

    #[tokio::test]
    async fn project_links_cascade_on_owner_or_target_project_delete() {
        let pool = setup_test_pool().await;
        let project_a = insert_project(&pool, "alpha", "/repo/alpha").await;
        let project_b = insert_project(&pool, "beta", "/repo/beta").await;
        let project_c = insert_project(&pool, "gamma", "/repo/gamma").await;

        ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: Some(project_b),
                external_path: None,
                label: None,
                access_mode: None,
            },
            0,
        )
        .await
        .expect("a -> b");

        ProjectLink::create(
            &pool,
            project_a,
            &ProjectLinkInput {
                target_project_id: Some(project_c),
                external_path: None,
                label: None,
                access_mode: None,
            },
            1,
        )
        .await
        .expect("a -> c");

        // Deleting target project B cascades only the link targeting B
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(project_b)
            .execute(&pool)
            .await
            .expect("delete project_b");

        let remaining = ProjectLink::find_by_project_id(&pool, project_a)
            .await
            .expect("remaining after target delete");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].target_project_id, Some(project_c));

        // Deleting owner project A cascades all links owned by A
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(project_a)
            .execute(&pool)
            .await
            .expect("delete project_a");

        let after_owner_delete = ProjectLink::find_by_project_id(&pool, project_a)
            .await
            .expect("remaining after owner delete");
        assert!(after_owner_delete.is_empty());
    }

    #[tokio::test]
    async fn session_extra_directory_crud_idempotency_and_cascades() {
        let pool = setup_test_pool().await;
        let project_a = insert_project(&pool, "alpha", "/repo/alpha").await;
        let project_b = insert_project(&pool, "beta", "/repo/beta").await;
        let session_id = insert_session(&pool, project_a).await;

        let first = SessionExtraDirectory::create_or_get(
            &pool,
            session_id,
            Some(project_b),
            "/repo/beta",
            Some("Beta"),
            LinkedDirectoryAccessMode::ReadWrite,
        )
        .await
        .expect("create_or_get first");

        // Duplicate (session_id, path) returns the existing row without duplicating
        let dup = SessionExtraDirectory::create_or_get(
            &pool,
            session_id,
            Some(project_b),
            "/repo/beta",
            Some("Ignored Label"),
            LinkedDirectoryAccessMode::ReadOnly,
        )
        .await
        .expect("create_or_get duplicate");
        assert_eq!(dup.id, first.id);
        assert_eq!(dup.label.as_deref(), Some("Beta"));
        assert_eq!(dup.access_mode, LinkedDirectoryAccessMode::ReadWrite);

        let second = SessionExtraDirectory::create_or_get(
            &pool,
            session_id,
            None,
            "/ext/tools",
            None,
            LinkedDirectoryAccessMode::ReadOnly,
        )
        .await
        .expect("create_or_get second");

        let listed = SessionExtraDirectory::find_by_session_id(&pool, session_id)
            .await
            .expect("find_by_session_id");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, first.id);
        assert_eq!(listed[1].id, second.id);

        // Direct duplicate INSERT violates UNIQUE(session_id, path)
        let raw_dup = sqlx::query(
            "INSERT INTO session_extra_directories (id, session_id, path) VALUES (?, ?, ?)",
        )
        .bind(Uuid::new_v4())
        .bind(session_id)
        .bind("/ext/tools")
        .execute(&pool)
        .await;
        assert!(
            raw_dup.is_err(),
            "duplicate (session_id, path) must violate UNIQUE constraint"
        );

        // Deleting target project sets target_project_id to NULL (ON DELETE SET NULL)
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(project_b)
            .execute(&pool)
            .await
            .expect("delete target project");

        let refreshed = SessionExtraDirectory::find_by_id(&pool, first.id)
            .await
            .expect("find_by_id")
            .expect("row still exists with NULL target_project_id");
        assert!(refreshed.target_project_id.is_none());

        // delete_by_session_and_path removes matching row
        assert_eq!(
            SessionExtraDirectory::delete_by_session_and_path(&pool, session_id, "/ext/tools")
                .await
                .expect("delete_by_session_and_path"),
            1
        );
        assert_eq!(
            SessionExtraDirectory::find_by_session_id(&pool, session_id)
                .await
                .expect("list after path delete")
                .len(),
            1
        );

        // Add another entry then test delete by id and session cascade
        let third = SessionExtraDirectory::create_or_get(
            &pool,
            session_id,
            None,
            "/ext/other",
            None,
            LinkedDirectoryAccessMode::ReadWrite,
        )
        .await
        .expect("create third");
        assert_eq!(
            SessionExtraDirectory::delete(&pool, third.id)
                .await
                .expect("delete by id"),
            1
        );

        // Deleting the session cascades remaining session_extra_directories rows
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(session_id)
            .execute(&pool)
            .await
            .expect("delete session");

        let after_session_delete = SessionExtraDirectory::find_by_session_id(&pool, session_id)
            .await
            .expect("list after session delete");
        assert!(after_session_delete.is_empty());
    }
}
