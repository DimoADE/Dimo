use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{Executor, FromRow, Sqlite, SqlitePool};
use thiserror::Error;
use ts_rs::TS;
use uuid::Uuid;

use super::project_repo::CreateProjectRepo;

#[derive(Debug, Error)]
pub enum ProjectError {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("Project not found")]
    ProjectNotFound,
    #[error("Failed to create project: {0}")]
    CreateFailed(String),
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize, TS)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub root_path: String,
    pub parent_project_id: Option<Uuid>,
    pub hidden: bool,
    pub is_git: bool,
    pub default_agent_working_dir: Option<String>,
    pub default_main_branch: Option<String>,
    #[ts(type = "Date")]
    pub created_at: DateTime<Utc>,
    #[ts(type = "Date")]
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    #[sqlx(skip)]
    pub is_home: bool,
}

#[derive(Debug, Clone, Default, Deserialize, TS)]
pub struct CreateProject {
    pub name: String,
    #[serde(default)]
    pub root_path: String,
    #[serde(default)]
    pub parent_project_id: Option<Uuid>,
    #[serde(default)]
    pub repositories: Vec<CreateProjectRepo>,
}

#[derive(Debug, Deserialize, TS)]
pub struct UpdateProject {
    pub name: Option<String>,
    pub default_main_branch: Option<String>,
}

#[derive(Debug, Serialize, TS)]
pub struct SearchResult {
    pub path: String,
    pub is_file: bool,
    pub match_type: SearchMatchType,
    /// Ranking score based on git history (higher = more recently/frequently edited)
    #[serde(default)]
    pub score: i64,
}

#[derive(Debug, Clone, Serialize, TS)]
pub enum SearchMatchType {
    FileName,
    DirectoryName,
    FullPath,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct ProjectImportPreview {
    pub path: String,
    pub is_git: bool,
    pub children: Vec<ProjectImportChild>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct ProjectImportChild {
    pub name: String,
    pub path: String,
    pub existing_project_id: Option<Uuid>,
}

const PROJECT_SELECT: &str = r#"
    SELECT
        id,
        name,
        root_path,
        parent_project_id,
        hidden,
        EXISTS(SELECT 1 FROM project_repos pr WHERE pr.project_id = projects.id) AS is_git,
        default_agent_working_dir,
        default_main_branch,
        created_at,
        updated_at
    FROM projects
"#;

impl Project {
    pub fn with_home_flag(mut self) -> Self {
        self.is_home = utils::path::is_user_home_directory(std::path::Path::new(&self.root_path));
        self
    }

    fn with_home_flags(projects: Vec<Self>) -> Vec<Self> {
        projects.into_iter().map(Self::with_home_flag).collect()
    }

    pub async fn count(pool: &SqlitePool) -> Result<i64, sqlx::Error> {
        Ok(Self::find_all(pool).await?.len() as i64)
    }

    pub async fn find_all_including_hidden(pool: &SqlitePool) -> Result<Vec<Self>, sqlx::Error> {
        sqlx::query_as::<_, Project>(&format!("{PROJECT_SELECT} ORDER BY created_at DESC"))
            .fetch_all(pool)
            .await
            .map(Self::with_home_flags)
    }

    pub async fn find_all(pool: &SqlitePool) -> Result<Vec<Self>, sqlx::Error> {
        let projects = sqlx::query_as::<_, Project>(&format!(
            "{PROJECT_SELECT} WHERE hidden = 0 ORDER BY created_at DESC"
        ))
        .fetch_all(pool)
        .await?;
        Ok(Self::with_home_flags(
            exclude_internal_projects(pool, projects).await?,
        ))
    }

    pub async fn find_by_id(pool: &SqlitePool, id: Uuid) -> Result<Option<Self>, sqlx::Error> {
        Ok(
            sqlx::query_as::<_, Project>(&format!("{PROJECT_SELECT} WHERE id = ?"))
                .bind(id)
                .fetch_optional(pool)
                .await?
                .map(Self::with_home_flag),
        )
    }

    pub async fn is_project_ui_visible(
        pool: &SqlitePool,
        project: &Self,
    ) -> Result<bool, sqlx::Error> {
        if project.hidden || is_bot_home_project_name(&project.name) {
            return Ok(false);
        }
        let scratch_ids = plugin_scratch_project_ids(pool).await?;
        if scratch_ids.contains(&project.id) {
            return Ok(false);
        }
        if !project.root_path.is_empty() {
            let bot_home_keys = bot_and_group_home_path_keys(pool).await?;
            if bot_home_keys.contains(&normalize_project_path_key(&project.root_path)) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub async fn is_ui_visible(pool: &SqlitePool, id: Uuid) -> Result<bool, sqlx::Error> {
        let Some(project) = Self::find_by_id(pool, id).await? else {
            return Ok(false);
        };
        Self::is_project_ui_visible(pool, &project).await
    }

    pub async fn find_by_rowid(pool: &SqlitePool, rowid: i64) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as::<_, Project>(&format!("{PROJECT_SELECT} WHERE rowid = ?"))
            .bind(rowid)
            .fetch_optional(pool)
            .await
    }

    pub async fn find_git_children(
        pool: &SqlitePool,
        parent_id: Uuid,
    ) -> Result<Vec<Self>, sqlx::Error> {
        let children = sqlx::query_as::<_, Project>(&format!(
            "{PROJECT_SELECT}
             WHERE parent_project_id = ?
               AND hidden = 0
               AND EXISTS(SELECT 1 FROM project_repos pr WHERE pr.project_id = projects.id)
             ORDER BY name COLLATE NOCASE"
        ))
        .bind(parent_id)
        .fetch_all(pool)
        .await?;
        exclude_internal_projects(pool, children).await
    }

    pub async fn has_multi_repo_project(pool: &SqlitePool) -> Result<bool, sqlx::Error> {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM project_repos GROUP BY project_id HAVING COUNT(*) > 1 LIMIT 1",
        )
        .fetch_optional(pool)
        .await?;
        Ok(found.is_some())
    }

    pub async fn find_any_by_root_path(
        pool: &SqlitePool,
        root_path: &str,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as::<_, Project>(&format!(
            "{PROJECT_SELECT} WHERE root_path = ? ORDER BY hidden ASC, updated_at DESC LIMIT 1"
        ))
        .bind(root_path)
        .fetch_optional(pool)
        .await
    }

    pub async fn create(
        executor: impl Executor<'_, Database = Sqlite>,
        data: &CreateProject,
        project_id: Uuid,
    ) -> Result<Self, sqlx::Error> {
        Self::create_with_hidden(executor, data, project_id, false).await
    }

    pub async fn create_hidden(
        executor: impl Executor<'_, Database = Sqlite>,
        data: &CreateProject,
        project_id: Uuid,
    ) -> Result<Self, sqlx::Error> {
        Self::create_with_hidden(executor, data, project_id, true).await
    }

    async fn create_with_hidden(
        executor: impl Executor<'_, Database = Sqlite>,
        data: &CreateProject,
        project_id: Uuid,
        hidden: bool,
    ) -> Result<Self, sqlx::Error> {
        let parent_project_id = data.parent_project_id;
        sqlx::query_as::<_, Project>(
            r#"INSERT INTO projects (id, name, root_path, parent_project_id, hidden)
               VALUES (?, ?, ?, ?, ?)
               RETURNING
                    id,
                    name,
                    root_path,
                    parent_project_id,
                    hidden,
                    0 AS is_git,
                    default_agent_working_dir,
                    default_main_branch,
                    created_at,
                    updated_at"#,
        )
        .bind(project_id)
        .bind(&data.name)
        .bind(&data.root_path)
        .bind(parent_project_id)
        .bind(hidden)
        .fetch_one(executor)
        .await
    }

    pub async fn update(
        pool: &SqlitePool,
        id: Uuid,
        payload: &UpdateProject,
    ) -> Result<Self, sqlx::Error> {
        let existing = Self::find_by_id(pool, id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)?;

        let name = payload.name.clone().unwrap_or(existing.name);
        let default_main_branch = if payload.default_main_branch.is_some() {
            payload.default_main_branch.clone()
        } else {
            existing.default_main_branch
        };

        sqlx::query("UPDATE projects SET name = ?, default_main_branch = ? WHERE id = ?")
            .bind(&name)
            .bind(&default_main_branch)
            .bind(id)
            .execute(pool)
            .await?;
        Self::find_by_id(pool, id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn set_hidden(
        pool: &SqlitePool,
        id: Uuid,
        hidden: bool,
    ) -> Result<Self, sqlx::Error> {
        sqlx::query(
            "UPDATE projects SET hidden = ?, updated_at = datetime('now', 'subsec') WHERE id = ?",
        )
        .bind(hidden)
        .bind(id)
        .execute(pool)
        .await?;
        Self::find_by_id(pool, id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn set_parent(
        pool: &SqlitePool,
        id: Uuid,
        parent_project_id: Option<Uuid>,
    ) -> Result<Self, sqlx::Error> {
        sqlx::query(
            "UPDATE projects SET parent_project_id = ?, updated_at = datetime('now', 'subsec') WHERE id = ?",
        )
        .bind(parent_project_id)
        .bind(id)
        .execute(pool)
        .await?;
        Self::find_by_id(pool, id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn clear_parent_for_children(
        pool: &SqlitePool,
        parent_id: Uuid,
    ) -> Result<u64, sqlx::Error> {
        let result = sqlx::query(
            r#"UPDATE projects
               SET parent_project_id = NULL, updated_at = datetime('now', 'subsec')
               WHERE parent_project_id = ?"#,
        )
        .bind(parent_id)
        .execute(pool)
        .await?;
        Ok(result.rows_affected())
    }

    pub async fn delete(pool: &SqlitePool, id: Uuid) -> Result<u64, sqlx::Error> {
        let result = sqlx::query!("DELETE FROM projects WHERE id = $1", id)
            .execute(pool)
            .await?;
        Ok(result.rows_affected())
    }
}

fn is_bot_home_project_name(name: &str) -> bool {
    name.starts_with("Bot Home: ")
}

fn normalize_project_path_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix("//?/"))
        .unwrap_or(trimmed);
    let normalized = stripped.replace('\\', "/");
    let without_trailing = if normalized.len() > 1 {
        normalized.trim_end_matches('/')
    } else {
        normalized.as_str()
    };
    #[cfg(windows)]
    {
        without_trailing.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        without_trailing.to_string()
    }
}

async fn plugin_scratch_project_ids(pool: &SqlitePool) -> Result<HashSet<Uuid>, sqlx::Error> {
    match sqlx::query_scalar::<_, Uuid>("SELECT project_id FROM plugin_scratch_workspaces")
        .fetch_all(pool)
        .await
    {
        Ok(ids) => Ok(ids.into_iter().collect()),
        Err(sqlx::Error::Database(error)) if error.message().contains("no such table") => {
            Ok(HashSet::new())
        }
        Err(error) => Err(error),
    }
}

async fn bot_and_group_home_path_keys(pool: &SqlitePool) -> Result<HashSet<String>, sqlx::Error> {
    let mut keys = HashSet::new();
    for query in [
        "SELECT home_path FROM bots",
        "SELECT home_path FROM group_spaces_v2",
    ] {
        match sqlx::query_scalar::<_, String>(query).fetch_all(pool).await {
            Ok(paths) => {
                for path in paths {
                    let key = normalize_project_path_key(&path);
                    if !key.is_empty() {
                        keys.insert(key);
                    }
                }
            }
            Err(sqlx::Error::Database(error)) if error.message().contains("no such table") => {}
            Err(error) => return Err(error),
        }
    }
    Ok(keys)
}

async fn exclude_internal_projects(
    pool: &SqlitePool,
    projects: Vec<Project>,
) -> Result<Vec<Project>, sqlx::Error> {
    if projects.is_empty() {
        return Ok(projects);
    }
    let scratch_ids = plugin_scratch_project_ids(pool).await?;
    let bot_home_keys = bot_and_group_home_path_keys(pool).await?;
    Ok(projects
        .into_iter()
        .filter(|project| {
            if scratch_ids.contains(&project.id) || is_bot_home_project_name(&project.name) {
                return false;
            }
            if !project.root_path.is_empty()
                && bot_home_keys.contains(&normalize_project_path_key(&project.root_path))
            {
                return false;
            }
            true
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use sqlx::sqlite::SqlitePoolOptions;

    use super::*;

    async fn setup_test_pool() -> SqlitePool {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite");
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("run migrations");
        pool
    }

    #[tokio::test]
    async fn excludes_bot_home_and_group_home_projects_from_visible_lists() {
        let pool = setup_test_pool().await;

        let normal = Project::create(
            &pool,
            &CreateProject {
                name: "Dimo".into(),
                root_path: "/projects/Dimo".into(),
                ..Default::default()
            },
            Uuid::new_v4(),
        )
        .await
        .expect("normal project");

        // Legacy unhidden synthetic Bot Home project (even if bot record was deleted)
        let orphan_bot_home = Project::create(
            &pool,
            &CreateProject {
                name: "Bot Home: wechat-mp-ops".into(),
                root_path: "/data/bots/c0c281f0-ad20-49a5-a57b-bfd5be04a2ac".into(),
                ..Default::default()
            },
            Uuid::new_v4(),
        )
        .await
        .expect("orphan bot home project");

        // Project whose root_path matches a registered Bot's home_path
        let bot_home_path = "/data/bots/bot-1";
        sqlx::query(
            "INSERT INTO bots (id, slug, name, home_path) VALUES ('bot-1', 'ops', 'Ops', ?)",
        )
        .bind(bot_home_path)
        .execute(&pool)
        .await
        .expect("insert bot");
        let linked_bot_project = Project::create(
            &pool,
            &CreateProject {
                name: "Custom Name".into(),
                root_path: bot_home_path.into(),
                ..Default::default()
            },
            Uuid::new_v4(),
        )
        .await
        .expect("linked bot home project");

        // Project created via create_hidden is hidden atomically on insert
        let atomic_hidden = Project::create_hidden(
            &pool,
            &CreateProject {
                name: "Bot Home: release".into(),
                root_path: "/data/bots/bot-2".into(),
                ..Default::default()
            },
            Uuid::new_v4(),
        )
        .await
        .expect("atomic hidden project");
        assert!(atomic_hidden.hidden);

        let visible = Project::find_all(&pool).await.expect("find_all");
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, normal.id);
        assert_eq!(Project::count(&pool).await.expect("count"), 1);

        assert!(Project::is_ui_visible(&pool, normal.id).await.unwrap());
        assert!(
            !Project::is_ui_visible(&pool, orphan_bot_home.id)
                .await
                .unwrap()
        );
        assert!(
            !Project::is_ui_visible(&pool, linked_bot_project.id)
                .await
                .unwrap()
        );
        assert!(
            !Project::is_ui_visible(&pool, atomic_hidden.id)
                .await
                .unwrap()
        );
    }
}
