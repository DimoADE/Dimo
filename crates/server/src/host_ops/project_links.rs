use application::ApplicationError;
use db::models::project_link::{
    LinkedDirectoryAccessMode, ProjectLinkInput, ProjectLinkView, SessionExtraDirectoryView,
};
use serde::Deserialize;
use serde_json::{Value, json};
use services::services::project_link::{ProjectLinkService, ProjectLinkServiceError};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::{
    domains::{ServerApplicationDomains, internal_error, parse, serialize},
    host::events::{
        HostEventBus, PROJECT_LINKS_CHANGED_EVENT, ProjectLinksChanged,
        SESSION_EXTRA_DIRECTORIES_CHANGED_EVENT, SessionExtraDirectoriesChanged,
    },
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectLinksListArgs {
    project_id: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectLinkAddArgs {
    project_id: Uuid,
    #[serde(default)]
    target_project_id: Option<Uuid>,
    #[serde(default)]
    external_path: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    access_mode: Option<LinkedDirectoryAccessMode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectLinkRemoveArgs {
    project_id: Uuid,
    link_id: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectLinksBatchSetArgs {
    project_id: Uuid,
    #[serde(default)]
    items: Vec<ProjectLinkInput>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionExtraDirectoriesListArgs {
    session_id: Uuid,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionExtraDirectoryAddArgs {
    session_id: Uuid,
    #[serde(default)]
    target_project_id: Option<Uuid>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    access_mode: Option<LinkedDirectoryAccessMode>,
    #[serde(default)]
    persist_to_project: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionExtraDirectoryRemoveArgs {
    session_id: Uuid,
    entry_id: Uuid,
}

pub(super) fn map_project_link_error(error: ProjectLinkServiceError) -> ApplicationError {
    match error {
        ProjectLinkServiceError::ProjectNotFound(_)
        | ProjectLinkServiceError::SessionNotFound(_)
        | ProjectLinkServiceError::LinkNotFound(_) => {
            ApplicationError::not_found(error.to_string())
        }
        ProjectLinkServiceError::ValidationFailed(violations) => {
            let message = ProjectLinkServiceError::ValidationFailed(violations.clone()).to_string();
            ApplicationError::bad_request(message).with_detail(json!({ "violations": violations }))
        }
        ProjectLinkServiceError::Database(err) => internal_error(err),
    }
}

pub(super) fn build_initial_project_link_inputs(
    linked_project_ids: Option<&[Uuid]>,
    linked_external_paths: Option<&[String]>,
) -> Vec<ProjectLinkInput> {
    let mut items = Vec::new();
    if let Some(ids) = linked_project_ids {
        for &target_project_id in ids {
            items.push(ProjectLinkInput {
                target_project_id: Some(target_project_id),
                external_path: None,
                label: None,
                access_mode: None,
            });
        }
    }
    if let Some(paths) = linked_external_paths {
        for external_path in paths {
            let trimmed = external_path.trim();
            if trimmed.is_empty() {
                continue;
            }
            items.push(ProjectLinkInput {
                target_project_id: None,
                external_path: Some(trimmed.to_string()),
                label: None,
                access_mode: None,
            });
        }
    }
    items
}

pub(super) async fn validate_initial_project_links_inner(
    pool: &SqlitePool,
    owner_root_path: &str,
    linked_project_ids: Option<&[Uuid]>,
    linked_external_paths: Option<&[String]>,
) -> Result<Vec<ProjectLinkInput>, ApplicationError> {
    let items = build_initial_project_link_inputs(linked_project_ids, linked_external_paths);
    if items.is_empty() {
        return Ok(Vec::new());
    }
    ProjectLinkService::validate_batch_for_root_path(pool, owner_root_path, &items)
        .await
        .map_err(map_project_link_error)
}

pub(super) fn emit_project_links_changed(events: &HostEventBus, project_id: Uuid) {
    events.emit(
        PROJECT_LINKS_CHANGED_EVENT,
        ProjectLinksChanged { project_id },
    );
}

pub(super) fn emit_session_extra_directories_changed(
    events: &HostEventBus,
    session_id: Uuid,
    effective_count: usize,
) {
    events.emit(
        SESSION_EXTRA_DIRECTORIES_CHANGED_EVENT,
        SessionExtraDirectoriesChanged {
            session_id,
            effective_count,
        },
    );
}

async fn apply_initial_project_links_inner(
    pool: &SqlitePool,
    events: &HostEventBus,
    project_id: Uuid,
    linked_project_ids: Option<Vec<Uuid>>,
    linked_external_paths: Option<Vec<String>>,
) -> Result<Vec<ProjectLinkView>, ApplicationError> {
    let items = build_initial_project_link_inputs(
        linked_project_ids.as_deref(),
        linked_external_paths.as_deref(),
    );
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let views = ProjectLinkService::set_links_batch(pool, project_id, items)
        .await
        .map_err(map_project_link_error)?;
    emit_project_links_changed(events, project_id);
    Ok(views)
}

async fn add_project_link_inner(
    pool: &SqlitePool,
    events: &HostEventBus,
    args: ProjectLinkAddArgs,
) -> Result<(Uuid, ProjectLinkView), ApplicationError> {
    let input = ProjectLinkInput {
        target_project_id: args.target_project_id,
        external_path: args.external_path,
        label: args.label,
        access_mode: args.access_mode,
    };
    let view = ProjectLinkService::add_link(pool, args.project_id, input)
        .await
        .map_err(map_project_link_error)?;
    emit_project_links_changed(events, args.project_id);
    Ok((args.project_id, view))
}

async fn remove_project_link_inner(
    pool: &SqlitePool,
    events: &HostEventBus,
    args: ProjectLinkRemoveArgs,
) -> Result<Uuid, ApplicationError> {
    ProjectLinkService::remove_link(pool, args.project_id, args.link_id)
        .await
        .map_err(map_project_link_error)?;
    emit_project_links_changed(events, args.project_id);
    Ok(args.project_id)
}

async fn set_project_links_inner(
    pool: &SqlitePool,
    events: &HostEventBus,
    args: ProjectLinksBatchSetArgs,
) -> Result<(Uuid, Vec<ProjectLinkView>), ApplicationError> {
    let views = ProjectLinkService::set_links_batch(pool, args.project_id, args.items)
        .await
        .map_err(map_project_link_error)?;
    emit_project_links_changed(events, args.project_id);
    Ok((args.project_id, views))
}

async fn add_session_extra_directory_inner(
    pool: &SqlitePool,
    events: &HostEventBus,
    args: SessionExtraDirectoryAddArgs,
) -> Result<(Uuid, Option<Uuid>, Vec<SessionExtraDirectoryView>), ApplicationError> {
    let persisted_project_id = if args.persist_to_project {
        ProjectLinkService::resolve_project_id_for_session(pool, args.session_id)
            .await
            .map_err(map_project_link_error)?
    } else {
        None
    };

    let views = ProjectLinkService::add_session_extra_directory(
        pool,
        args.session_id,
        args.target_project_id,
        args.path,
        args.label,
        args.access_mode,
        args.persist_to_project,
    )
    .await
    .map_err(map_project_link_error)?;

    if let Some(project_id) = persisted_project_id {
        emit_project_links_changed(events, project_id);
    }
    emit_session_extra_directories_changed(events, args.session_id, views.len());
    Ok((args.session_id, persisted_project_id, views))
}

async fn remove_session_extra_directory_inner(
    pool: &SqlitePool,
    events: &HostEventBus,
    args: SessionExtraDirectoryRemoveArgs,
) -> Result<(Uuid, Vec<SessionExtraDirectoryView>), ApplicationError> {
    let views =
        ProjectLinkService::remove_session_extra_directory(pool, args.session_id, args.entry_id)
            .await
            .map_err(map_project_link_error)?;
    emit_session_extra_directories_changed(events, args.session_id, views.len());
    Ok((args.session_id, views))
}

impl ServerApplicationDomains {
    pub(super) async fn validate_initial_project_links(
        &self,
        owner_root_path: &str,
        linked_project_ids: Option<&[Uuid]>,
        linked_external_paths: Option<&[String]>,
    ) -> Result<(), ApplicationError> {
        validate_initial_project_links_inner(
            self.reader_pool(),
            owner_root_path,
            linked_project_ids,
            linked_external_paths,
        )
        .await?;
        Ok(())
    }

    pub(super) async fn apply_initial_project_links(
        &self,
        project_id: Uuid,
        linked_project_ids: Option<Vec<Uuid>>,
        linked_external_paths: Option<Vec<String>>,
    ) -> Result<(), ApplicationError> {
        apply_initial_project_links_inner(
            self.writer_pool(),
            &self.events,
            project_id,
            linked_project_ids,
            linked_external_paths,
        )
        .await?;
        Ok(())
    }

    pub(super) async fn get_project_links(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ProjectLinksListArgs = parse(args)?;
        let views = ProjectLinkService::list_for_project(self.reader_pool(), args.project_id)
            .await
            .map_err(map_project_link_error)?;
        serialize(views)
    }

    pub(super) async fn add_project_link(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ProjectLinkAddArgs = parse(args)?;
        let (project_id, view) =
            add_project_link_inner(self.writer_pool(), &self.events, args).await?;
        self.refresh_project_sessions_additional_directories_best_effort(project_id)
            .await;
        serialize(view)
    }

    pub(super) async fn remove_project_link(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ProjectLinkRemoveArgs = parse(args)?;
        let project_id = remove_project_link_inner(self.writer_pool(), &self.events, args).await?;
        self.refresh_project_sessions_additional_directories_best_effort(project_id)
            .await;
        Ok(Value::Null)
    }

    pub(super) async fn set_project_links(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ProjectLinksBatchSetArgs = parse(args)?;
        let (project_id, views) =
            set_project_links_inner(self.writer_pool(), &self.events, args).await?;
        self.refresh_project_sessions_additional_directories_best_effort(project_id)
            .await;
        serialize(views)
    }

    pub(super) async fn get_session_extra_directories(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: SessionExtraDirectoriesListArgs = parse(args)?;
        let views = ProjectLinkService::list_for_session(self.reader_pool(), args.session_id)
            .await
            .map_err(map_project_link_error)?;
        serialize(views)
    }

    pub(super) async fn add_session_extra_directory(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: SessionExtraDirectoryAddArgs = parse(args)?;
        let (session_id, persisted_project_id, views) =
            add_session_extra_directory_inner(self.writer_pool(), &self.events, args).await?;
        if let Some(project_id) = persisted_project_id {
            self.refresh_project_sessions_additional_directories_best_effort(project_id)
                .await;
        } else {
            self.refresh_session_additional_directories_best_effort(session_id)
                .await;
        }
        serialize(views)
    }

    pub(super) async fn remove_session_extra_directory(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: SessionExtraDirectoryRemoveArgs = parse(args)?;
        let (session_id, views) =
            remove_session_extra_directory_inner(self.writer_pool(), &self.events, args).await?;
        self.refresh_session_additional_directories_best_effort(session_id)
            .await;
        serialize(views)
    }

    async fn refresh_project_sessions_additional_directories_best_effort(&self, project_id: Uuid) {
        if let Err(error) = self
            .conversations
            .refresh_project_sessions_additional_directories(project_id)
            .await
        {
            tracing::warn!(
                %project_id,
                %error,
                "failed to refresh additional_directories for live project sessions"
            );
        }
    }

    async fn refresh_session_additional_directories_best_effort(&self, session_id: Uuid) {
        if let Err(error) = self
            .conversations
            .refresh_session_additional_directories(session_id)
            .await
        {
            tracing::warn!(
                %session_id,
                %error,
                "failed to refresh additional_directories for live session"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use db::models::project_link::SessionDirectorySource;
    use remote_protocol::ErrorCode;
    use serde_json::json;
    use sqlx::{
        SqlitePool,
        sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    };
    use uuid::Uuid;

    use super::*;

    async fn setup_test_pool() -> SqlitePool {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory db");
        sqlx::migrate!("../db/migrations")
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

    async fn insert_session_for_project(pool: &SqlitePool, project_id: Uuid) -> Uuid {
        let task_id = Uuid::new_v4();
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, ?)")
            .bind(task_id)
            .bind(project_id)
            .bind("test task")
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
        sqlx::query("INSERT INTO sessions (id, workspace_id, executor) VALUES (?, ?, 'claude_code')")
            .bind(session_id)
            .bind(workspace_id)
            .execute(pool)
            .await
            .expect("insert session");

        session_id
    }

    #[test]
    fn command_args_decode_canonical_camel_case_and_nested_project_link_input() {
        let project_id = Uuid::new_v4();
        let target_id = Uuid::new_v4();
        let session_id = Uuid::new_v4();
        let entry_id = Uuid::new_v4();

        let add_camel: ProjectLinkAddArgs = parse(json!({
            "projectId": project_id,
            "targetProjectId": target_id,
            "accessMode": "read_only"
        }))
        .expect("camelCase add_project_link");
        assert_eq!(add_camel.project_id, project_id);
        assert_eq!(add_camel.target_project_id, Some(target_id));
        assert_eq!(
            add_camel.access_mode,
            Some(LinkedDirectoryAccessMode::ReadOnly)
        );

        let batch: ProjectLinksBatchSetArgs = parse(json!({
            "projectId": project_id,
            "items": [
                { "target_project_id": target_id, "access_mode": "read_write" },
                { "external_path": "/tmp/shared", "label": "Shared" }
            ]
        }))
        .expect("camelCase outer + snake_case ProjectLinkInput items");
        assert_eq!(batch.project_id, project_id);
        assert_eq!(batch.items.len(), 2);
        assert_eq!(batch.items[0].target_project_id, Some(target_id));
        assert_eq!(batch.items[1].external_path.as_deref(), Some("/tmp/shared"));

        let session_add: SessionExtraDirectoryAddArgs = parse(json!({
            "sessionId": session_id,
            "targetProjectId": target_id,
            "persistToProject": true
        }))
        .expect("camelCase add_session_extra_directory");
        assert_eq!(session_add.session_id, session_id);
        assert_eq!(session_add.target_project_id, Some(target_id));
        assert!(session_add.persist_to_project);

        let session_remove: SessionExtraDirectoryRemoveArgs = parse(json!({
            "sessionId": session_id,
            "entryId": entry_id
        }))
        .expect("camelCase remove_session_extra_directory");
        assert_eq!(session_remove.session_id, session_id);
        assert_eq!(session_remove.entry_id, entry_id);

        assert!(
            parse::<ProjectLinkAddArgs>(json!({ "project_id": project_id })).is_err(),
            "snake_case outer command field must be rejected"
        );
    }

    #[tokio::test]
    async fn pre_validate_initial_project_links_rejects_invalid_targets_without_existing_project() {
        let pool = setup_test_pool().await;
        let temp = tempfile::tempdir().expect("tempdir");
        let prospective_root = temp.path().join("new-app");
        let peer_dir = temp.path().join("peer");
        std::fs::create_dir_all(&peer_dir).expect("mkdir peer");
        let peer_id = insert_project(&pool, "peer", &peer_dir.to_string_lossy()).await;
        let missing_project_id = Uuid::new_v4();

        // Valid target project succeeds before the new project exists in DB.
        let valid = validate_initial_project_links_inner(
            &pool,
            &prospective_root.to_string_lossy(),
            Some(&[peer_id]),
            None,
        )
        .await
        .expect("valid initial link");
        assert_eq!(valid.len(), 1);
        assert_eq!(valid[0].target_project_id, Some(peer_id));

        // Invalid links (missing project + relative path) are aggregated before creation.
        let err = validate_initial_project_links_inner(
            &pool,
            &prospective_root.to_string_lossy(),
            Some(&[missing_project_id]),
            Some(&["relative/bad-path".to_string()]),
        )
        .await
        .expect_err("invalid initial links must fail pre-validation");
        assert_eq!(err.envelope().code, ErrorCode::BadRequest);
        let violations = err
            .envelope()
            .details
            .as_ref()
            .and_then(|d| d.get("violations"))
            .and_then(Value::as_array)
            .expect("structured violations");
        assert_eq!(violations.len(), 2);
        assert!(!prospective_root.exists());
    }

    #[tokio::test]
    async fn project_links_round_trip_emits_host_events_and_maps_validation_errors() {
        let pool = setup_test_pool().await;
        let events = HostEventBus::new();
        let mut rx = events.subscribe();

        let temp = tempfile::tempdir().expect("tempdir");
        let main_dir = temp.path().join("frontend");
        let peer_dir = temp.path().join("backend");
        let extra_dir = temp.path().join("docs");
        std::fs::create_dir_all(&main_dir).expect("mkdir main");
        std::fs::create_dir_all(&peer_dir).expect("mkdir peer");
        std::fs::create_dir_all(&extra_dir).expect("mkdir extra");

        let main_id = insert_project(&pool, "frontend", &main_dir.to_string_lossy()).await;
        let peer_id = insert_project(&pool, "backend", &peer_dir.to_string_lossy()).await;

        // 1. Add link -> emits project-links-changed
        let (_, added) = add_project_link_inner(
            &pool,
            &events,
            ProjectLinkAddArgs {
                project_id: main_id,
                target_project_id: Some(peer_id),
                external_path: None,
                label: None,
                access_mode: Some(LinkedDirectoryAccessMode::ReadWrite),
            },
        )
        .await
        .expect("add_project_link");
        assert_eq!(added.target_project_id, Some(peer_id));
        let evt = rx.try_recv().expect("project-links-changed event");
        assert_eq!(evt.channel, PROJECT_LINKS_CHANGED_EVENT);
        assert_eq!(evt.payload, json!({ "project_id": main_id }));

        // 2. Batch set -> replaces links and emits event
        let (_, replaced) = set_project_links_inner(
            &pool,
            &events,
            ProjectLinksBatchSetArgs {
                project_id: main_id,
                items: vec![
                    ProjectLinkInput {
                        target_project_id: Some(peer_id),
                        external_path: None,
                        label: None,
                        access_mode: None,
                    },
                    ProjectLinkInput {
                        target_project_id: None,
                        external_path: Some(extra_dir.to_string_lossy().into_owned()),
                        label: Some("Docs".into()),
                        access_mode: Some(LinkedDirectoryAccessMode::ReadOnly),
                    },
                ],
            },
        )
        .await
        .expect("set_project_links");
        assert_eq!(replaced.len(), 2);
        let evt = rx.try_recv().expect("batch project-links-changed event");
        assert_eq!(evt.channel, PROJECT_LINKS_CHANGED_EVENT);

        // 3. Remove link -> removes and emits event
        let link_id = replaced[0].id;
        remove_project_link_inner(
            &pool,
            &events,
            ProjectLinkRemoveArgs {
                project_id: main_id,
                link_id,
            },
        )
        .await
        .expect("remove_project_link");
        let evt = rx.try_recv().expect("remove project-links-changed event");
        assert_eq!(evt.channel, PROJECT_LINKS_CHANGED_EVENT);
        let remaining = ProjectLinkService::list_for_project(&pool, main_id)
            .await
            .expect("list_for_project");
        assert_eq!(remaining.len(), 1);

        // 4. Validation error surfaces BadRequest with structured violations array
        let err = set_project_links_inner(
            &pool,
            &events,
            ProjectLinksBatchSetArgs {
                project_id: main_id,
                items: vec![
                    ProjectLinkInput {
                        target_project_id: Some(main_id),
                        external_path: None,
                        label: None,
                        access_mode: None,
                    },
                    ProjectLinkInput {
                        target_project_id: None,
                        external_path: Some("relative/not-allowed".into()),
                        label: None,
                        access_mode: None,
                    },
                ],
            },
        )
        .await
        .expect_err("self-link and relative path should fail validation");
        assert_eq!(err.envelope().code, ErrorCode::BadRequest);
        let violations = err
            .envelope()
            .details
            .as_ref()
            .and_then(|d| d.get("violations"))
            .and_then(Value::as_array)
            .expect("structured violations detail");
        assert_eq!(violations.len(), 2);
    }

    #[tokio::test]
    async fn session_extra_directories_and_initial_project_links_emit_expected_events() {
        let pool = setup_test_pool().await;
        let events = HostEventBus::new();
        let mut rx = events.subscribe();

        let temp = tempfile::tempdir().expect("tempdir");
        let main_dir = temp.path().join("app");
        let peer_dir = temp.path().join("api");
        let scratch_dir = temp.path().join("scratch");
        std::fs::create_dir_all(&main_dir).expect("mkdir main");
        std::fs::create_dir_all(&peer_dir).expect("mkdir peer");
        std::fs::create_dir_all(&scratch_dir).expect("mkdir scratch");

        let main_id = insert_project(&pool, "app", &main_dir.to_string_lossy()).await;
        let peer_id = insert_project(&pool, "api", &peer_dir.to_string_lossy()).await;
        let session_id = insert_session_for_project(&pool, main_id).await;

        // 1. Initial project links (from create_project)
        let initial = apply_initial_project_links_inner(
            &pool,
            &events,
            main_id,
            Some(vec![peer_id]),
            None,
        )
        .await
        .expect("apply_initial_project_links");
        assert_eq!(initial.len(), 1);
        let evt = rx.try_recv().expect("initial project-links-changed");
        assert_eq!(evt.channel, PROJECT_LINKS_CHANGED_EVENT);
        assert_eq!(evt.payload, json!({ "project_id": main_id }));

        // 2. Add session-only extra directory
        let (_, persisted_project, views) = add_session_extra_directory_inner(
            &pool,
            &events,
            SessionExtraDirectoryAddArgs {
                session_id,
                target_project_id: None,
                path: Some(scratch_dir.to_string_lossy().into_owned()),
                label: Some("Scratch".into()),
                access_mode: None,
                persist_to_project: false,
            },
        )
        .await
        .expect("add_session_extra_directory");
        assert_eq!(persisted_project, None);
        assert_eq!(views.len(), 2);
        let evt = rx.try_recv().expect("session-extra-directories-changed");
        assert_eq!(evt.channel, SESSION_EXTRA_DIRECTORIES_CHANGED_EVENT);
        assert_eq!(
            evt.payload,
            json!({ "session_id": session_id, "effective_count": 2 })
        );

        // 3. Remove session-only extra directory
        let override_entry = views
            .iter()
            .find(|v| v.source == SessionDirectorySource::SessionOverride)
            .expect("session override entry");
        let (_, after_remove) = remove_session_extra_directory_inner(
            &pool,
            &events,
            SessionExtraDirectoryRemoveArgs {
                session_id,
                entry_id: override_entry.id,
            },
        )
        .await
        .expect("remove_session_extra_directory");
        assert_eq!(after_remove.len(), 1);
        let evt = rx.try_recv().expect("remove session event");
        assert_eq!(evt.channel, SESSION_EXTRA_DIRECTORIES_CHANGED_EVENT);
        assert_eq!(
            evt.payload,
            json!({ "session_id": session_id, "effective_count": 1 })
        );

        // 4. Add with persist_to_project = true emits both project and session events
        let (_, persisted_project, persisted_views) = add_session_extra_directory_inner(
            &pool,
            &events,
            SessionExtraDirectoryAddArgs {
                session_id,
                target_project_id: None,
                path: Some(scratch_dir.to_string_lossy().into_owned()),
                label: Some("Persisted".into()),
                access_mode: None,
                persist_to_project: true,
            },
        )
        .await
        .expect("add_session_extra_directory persist_to_project");
        assert_eq!(persisted_project, Some(main_id));
        assert_eq!(persisted_views.len(), 2);
        let first_evt = rx.try_recv().expect("project-links-changed");
        let second_evt = rx.try_recv().expect("session-extra-directories-changed");
        assert_eq!(first_evt.channel, PROJECT_LINKS_CHANGED_EVENT);
        assert_eq!(first_evt.payload, json!({ "project_id": main_id }));
        assert_eq!(second_evt.channel, SESSION_EXTRA_DIRECTORIES_CHANGED_EVENT);
        assert_eq!(
            second_evt.payload,
            json!({ "session_id": session_id, "effective_count": 2 })
        );
    }
}
