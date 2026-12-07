use std::fmt;

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool, Type};
use ts_rs::TS;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Type)]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum BundleIntentOperation {
    Create,
    AddMember,
    Delete,
}

impl BundleIntentOperation {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::AddMember => "add_member",
            Self::Delete => "delete",
        }
    }
}

impl fmt::Display for BundleIntentOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, Type)]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum BundleIntentStatus {
    InProgress,
    Completed,
    Failed,
    RolledBack,
}

impl BundleIntentStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::RolledBack => "rolled_back",
        }
    }
}

impl fmt::Display for BundleIntentStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, FromRow, Serialize, Deserialize, TS)]
pub struct WorkspaceBundleIntent {
    pub id: Uuid,
    pub workspace_id: Option<Uuid>,
    pub operation: BundleIntentOperation,
    pub status: BundleIntentStatus,
    pub manifest_json: String,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

const BUNDLE_INTENT_COLUMNS: &str = r#"
    id,
    workspace_id,
    operation,
    status,
    manifest_json,
    last_error,
    created_at,
    updated_at
"#;

impl WorkspaceBundleIntent {
    pub async fn create(
        pool: &SqlitePool,
        workspace_id: Uuid,
        operation: BundleIntentOperation,
        manifest_json: &str,
    ) -> Result<Self, sqlx::Error> {
        let id = Uuid::new_v4();
        sqlx::query_as::<_, Self>(&format!(
            "INSERT INTO workspace_bundle_intents (
                 id, workspace_id, operation, status, manifest_json
             )
             VALUES (?, ?, ?, ?, ?)
             RETURNING {BUNDLE_INTENT_COLUMNS}"
        ))
        .bind(id)
        .bind(workspace_id)
        .bind(operation)
        .bind(BundleIntentStatus::InProgress)
        .bind(manifest_json)
        .fetch_one(pool)
        .await
    }

    pub async fn update_status(
        pool: &SqlitePool,
        id: Uuid,
        status: BundleIntentStatus,
        last_error: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE workspace_bundle_intents
             SET status = ?,
                 last_error = ?,
                 updated_at = datetime('now')
             WHERE id = ?",
        )
        .bind(status)
        .bind(last_error)
        .bind(id)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn update_manifest(
        pool: &SqlitePool,
        id: Uuid,
        manifest_json: &str,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE workspace_bundle_intents
             SET manifest_json = ?,
                 updated_at = datetime('now')
             WHERE id = ?",
        )
        .bind(manifest_json)
        .bind(id)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn find_by_id(pool: &SqlitePool, id: Uuid) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "SELECT {BUNDLE_INTENT_COLUMNS}
             FROM workspace_bundle_intents
             WHERE id = ?"
        ))
        .bind(id)
        .fetch_optional(pool)
        .await
    }

    pub async fn find_in_progress(pool: &SqlitePool) -> Result<Vec<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "SELECT {BUNDLE_INTENT_COLUMNS}
             FROM workspace_bundle_intents
             WHERE status = ?
             ORDER BY updated_at ASC, created_at ASC, rowid ASC"
        ))
        .bind(BundleIntentStatus::InProgress)
        .fetch_all(pool)
        .await
    }

    pub async fn find_by_workspace_id(
        pool: &SqlitePool,
        workspace_id: Uuid,
    ) -> Result<Vec<Self>, sqlx::Error> {
        sqlx::query_as::<_, Self>(&format!(
            "SELECT {BUNDLE_INTENT_COLUMNS}
             FROM workspace_bundle_intents
             WHERE workspace_id = ?
             ORDER BY created_at ASC, rowid ASC"
        ))
        .bind(workspace_id)
        .fetch_all(pool)
        .await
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

    use super::{BundleIntentOperation, BundleIntentStatus, WorkspaceBundleIntent};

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

    async fn insert_workspace(pool: &SqlitePool) -> Uuid {
        let project_id = Uuid::new_v4();
        sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, 'proj', ?, 0)")
            .bind(project_id)
            .bind(format!("/repo/{project_id}"))
            .execute(pool)
            .await
            .expect("insert project");

        let task_id = Uuid::new_v4();
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'task')")
            .bind(task_id)
            .bind(project_id)
            .execute(pool)
            .await
            .expect("insert task");

        let workspace_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO workspaces (id, task_id, project_id, branch) VALUES (?, ?, ?, 'feat/test')",
        )
        .bind(workspace_id)
        .bind(task_id)
        .bind(project_id)
        .execute(pool)
        .await
        .expect("insert workspace");

        workspace_id
    }

    #[test]
    fn enum_serde_and_display_use_snake_case() {
        assert_eq!(BundleIntentOperation::Create.as_str(), "create");
        assert_eq!(BundleIntentOperation::AddMember.as_str(), "add_member");
        assert_eq!(BundleIntentOperation::Delete.as_str(), "delete");
        assert_eq!(
            serde_json::to_string(&BundleIntentOperation::AddMember).unwrap(),
            "\"add_member\""
        );

        assert_eq!(BundleIntentStatus::InProgress.as_str(), "in_progress");
        assert_eq!(BundleIntentStatus::Completed.as_str(), "completed");
        assert_eq!(BundleIntentStatus::Failed.as_str(), "failed");
        assert_eq!(BundleIntentStatus::RolledBack.as_str(), "rolled_back");
        assert_eq!(
            serde_json::to_string(&BundleIntentStatus::RolledBack).unwrap(),
            "\"rolled_back\""
        );
    }

    #[tokio::test]
    async fn bundle_intent_crud_lifecycle() {
        let pool = setup_test_pool().await;
        let ws_a = insert_workspace(&pool).await;
        let ws_b = insert_workspace(&pool).await;

        let create_intent = WorkspaceBundleIntent::create(
            &pool,
            ws_a,
            BundleIntentOperation::Create,
            r#"{"members":["app","lib"]}"#,
        )
        .await
        .expect("create intent");

        assert_eq!(create_intent.workspace_id, Some(ws_a));
        assert_eq!(create_intent.operation, BundleIntentOperation::Create);
        assert_eq!(create_intent.status, BundleIntentStatus::InProgress);
        assert_eq!(create_intent.manifest_json, r#"{"members":["app","lib"]}"#);
        assert!(create_intent.last_error.is_none());

        let add_intent = WorkspaceBundleIntent::create(
            &pool,
            ws_b,
            BundleIntentOperation::AddMember,
            r#"{"member":"docs"}"#,
        )
        .await
        .expect("create second intent");

        let in_progress = WorkspaceBundleIntent::find_in_progress(&pool)
            .await
            .expect("find_in_progress");
        assert_eq!(in_progress.len(), 2);

        WorkspaceBundleIntent::update_manifest(
            &pool,
            create_intent.id,
            r#"{"members":["app","lib"],"created":["app"]}"#,
        )
        .await
        .expect("update_manifest");

        WorkspaceBundleIntent::update_status(
            &pool,
            create_intent.id,
            BundleIntentStatus::RolledBack,
            Some("branch already checked out"),
        )
        .await
        .expect("update_status");

        let reloaded = WorkspaceBundleIntent::find_by_id(&pool, create_intent.id)
            .await
            .expect("find_by_id")
            .expect("intent exists");
        assert_eq!(reloaded.status, BundleIntentStatus::RolledBack);
        assert_eq!(
            reloaded.last_error.as_deref(),
            Some("branch already checked out")
        );
        assert_eq!(
            reloaded.manifest_json,
            r#"{"members":["app","lib"],"created":["app"]}"#
        );

        let remaining_in_progress = WorkspaceBundleIntent::find_in_progress(&pool)
            .await
            .expect("find_in_progress after update");
        assert_eq!(remaining_in_progress.len(), 1);
        assert_eq!(remaining_in_progress[0].id, add_intent.id);

        let delete_intent = WorkspaceBundleIntent::create(
            &pool,
            ws_a,
            BundleIntentOperation::Delete,
            r#"{"force":false}"#,
        )
        .await
        .expect("create delete intent");
        WorkspaceBundleIntent::update_status(
            &pool,
            delete_intent.id,
            BundleIntentStatus::Completed,
            None,
        )
        .await
        .expect("mark completed");

        let by_ws_a = WorkspaceBundleIntent::find_by_workspace_id(&pool, ws_a)
            .await
            .expect("find_by_workspace_id");
        assert_eq!(by_ws_a.len(), 2);
        assert_eq!(by_ws_a[0].id, create_intent.id);
        assert_eq!(by_ws_a[1].id, delete_intent.id);
        assert_eq!(by_ws_a[1].status, BundleIntentStatus::Completed);
    }

    #[tokio::test]
    async fn bundle_intent_check_constraints_reject_invalid_values() {
        let pool = setup_test_pool().await;
        let ws = insert_workspace(&pool).await;

        let bad_op = sqlx::query(
            "INSERT INTO workspace_bundle_intents (id, workspace_id, operation, status, manifest_json)
             VALUES (?, ?, 'invalid_op', 'in_progress', '{}')",
        )
        .bind(Uuid::new_v4())
        .bind(ws)
        .execute(&pool)
        .await;
        assert!(bad_op.is_err(), "invalid operation must violate CHECK");

        let bad_status = sqlx::query(
            "INSERT INTO workspace_bundle_intents (id, workspace_id, operation, status, manifest_json)
             VALUES (?, ?, 'create', 'unknown_status', '{}')",
        )
        .bind(Uuid::new_v4())
        .bind(ws)
        .execute(&pool)
        .await;
        assert!(bad_status.is_err(), "invalid status must violate CHECK");
    }

    #[tokio::test]
    async fn bundle_intents_preserve_in_progress_with_null_workspace_id_on_workspace_delete() {
        let pool = setup_test_pool().await;
        let ws = insert_workspace(&pool).await;

        let intent = WorkspaceBundleIntent::create(
            &pool,
            ws,
            BundleIntentOperation::Create,
            r#"{"members":["app"]}"#,
        )
        .await
        .expect("create intent");

        sqlx::query("DELETE FROM workspaces WHERE id = ?")
            .bind(ws)
            .execute(&pool)
            .await
            .expect("delete workspace");

        let preserved = WorkspaceBundleIntent::find_by_id(&pool, intent.id)
            .await
            .expect("find after workspace delete")
            .expect("intent must survive workspace deletion via ON DELETE SET NULL");
        assert_eq!(preserved.workspace_id, None);
        assert_eq!(preserved.status, BundleIntentStatus::InProgress);

        let in_progress = WorkspaceBundleIntent::find_in_progress(&pool)
            .await
            .expect("find_in_progress after workspace delete");
        assert_eq!(in_progress.len(), 1);
        assert_eq!(in_progress[0].id, intent.id);
        assert_eq!(in_progress[0].workspace_id, None);
    }
}
