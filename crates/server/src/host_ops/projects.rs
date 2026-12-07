use std::path::{Path, PathBuf};

use application::ApplicationError;
use db::models::{
    project::{CreateProject, Project, UpdateProject},
    project_repo::CreateProjectRepo,
    repo::Repo,
};
use deployment::Deployment;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::{PathArgs, PayloadArgs};
use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

impl ServerApplicationDomains {
    pub(super) async fn get_project(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: IdArgs = parse(args)?;
        let project = Project::find_by_id(&self.pool, args.id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found(format!("project {}", args.id)))?;
        serialize(project)
    }

    pub(super) async fn preview_project_import(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: PathArgs = parse(args)?;
        serialize(
            self.deployment
                .project()
                .preview_import(&self.pool, self.deployment.repo(), &args.path)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn hide_project(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: IdArgs = parse(args)?;
        serialize(
            self.deployment
                .project()
                .hide_project(&self.pool, args.id)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn set_project_parent(&self, args: Value) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SetParentArgs {
            id: Uuid,
            parent_project_id: Option<Uuid>,
        }
        let args: SetParentArgs = parse(args)?;
        serialize(
            self.deployment
                .project()
                .set_project_parent(&self.pool, args.id, args.parent_project_id)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn init_project_git(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: IdArgs = parse(args)?;
        serialize(
            self.deployment
                .project()
                .init_project_git(
                    &self.pool,
                    self.deployment.repo(),
                    self.deployment.git(),
                    args.id,
                )
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn get_project_git_children(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: IdArgs = parse(args)?;
        serialize(
            self.deployment
                .project()
                .git_children(&self.pool, args.id)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn create_project(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PayloadArgs<HostCreateProject> = parse(args)?;
        let linked_project_ids = args.payload.linked_project_ids;
        let linked_external_paths = args.payload.linked_external_paths;
        if let Some(init) = args.payload.init {
            let prospective_root = PathBuf::from(&init.parent_path).join(&init.folder_name);
            self.validate_initial_project_links(
                &prospective_root.to_string_lossy(),
                linked_project_ids.as_deref(),
                linked_external_paths.as_deref(),
            )
            .await?;
            return self
                .create_project_from_new_folder(
                    args.payload.name,
                    init,
                    linked_project_ids,
                    linked_external_paths,
                )
                .await;
        }
        if args.payload.repositories.is_empty()
            && args.payload.root_path.as_deref().unwrap_or("").is_empty()
        {
            return Err(ApplicationError::bad_request(
                "root_path or repositories are required unless init is provided",
            ));
        }
        let prospective_root = args
            .payload
            .root_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .or_else(|| {
                args.payload
                    .repositories
                    .first()
                    .map(|repo| repo.git_repo_path.as_str())
            })
            .unwrap_or("");
        self.validate_initial_project_links(
            prospective_root,
            linked_project_ids.as_deref(),
            linked_external_paths.as_deref(),
        )
        .await?;
        let project = self
            .deployment
            .project()
            .create_project(
                &self.pool,
                self.deployment.repo(),
                CreateProject {
                    name: args.payload.name,
                    root_path: args.payload.root_path.unwrap_or_default(),
                    parent_project_id: args.payload.parent_project_id,
                    repositories: args.payload.repositories,
                },
            )
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        self.apply_initial_project_links(project.id, linked_project_ids, linked_external_paths)
            .await?;
        serialize(project)
    }

    async fn create_project_from_new_folder(
        &self,
        name: String,
        init: HostCreateProjectInit,
        linked_project_ids: Option<Vec<Uuid>>,
        linked_external_paths: Option<Vec<String>>,
    ) -> Result<Value, ApplicationError> {
        let parent = PathBuf::from(&init.parent_path);
        let repo_path = parent.join(&init.folder_name);
        let created_directory = !repo_path.exists();
        let repo = self
            .deployment
            .repo()
            .init_repo(
                &self.pool,
                self.deployment.git(),
                &init.parent_path,
                &init.folder_name,
            )
            .await
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        if let Err(error) = write_repo_templates(&repo.path, init.templates.as_ref()).await {
            self.rollback_initialized_repo(&repo, created_directory)
                .await;
            return Err(error);
        }
        match self
            .deployment
            .project()
            .create_project(
                &self.pool,
                self.deployment.repo(),
                CreateProject {
                    name: name.clone(),
                    root_path: repo.path.to_string_lossy().into_owned(),
                    parent_project_id: None,
                    repositories: vec![CreateProjectRepo {
                        display_name: name,
                        git_repo_path: repo.path.to_string_lossy().into_owned(),
                    }],
                },
            )
            .await
        {
            Ok(project) => {
                self.apply_initial_project_links(
                    project.id,
                    linked_project_ids,
                    linked_external_paths,
                )
                .await?;
                serialize(project)
            }
            Err(error) => {
                self.rollback_initialized_repo(&repo, created_directory)
                    .await;
                Err(ApplicationError::bad_request(error.to_string()))
            }
        }
    }

    async fn rollback_initialized_repo(&self, repo: &Repo, created_directory: bool) {
        let _ = sqlx::query("DELETE FROM repos WHERE id = ?")
            .bind(repo.id)
            .execute(&self.pool)
            .await;
        if created_directory {
            let _ = tokio::fs::remove_dir_all(&repo.path).await;
        }
    }

    pub(super) async fn update_project(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: UpdateProjectArgs = parse(args)?;
        let existing = Project::find_by_id(&self.pool, args.id)
            .await
            .map_err(internal_error)?
            .ok_or_else(|| ApplicationError::not_found(format!("project {}", args.id)))?;
        serialize(
            self.deployment
                .project()
                .update_project(&self.pool, &existing, args.payload)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn delete_project(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: IdArgs = parse(args)?;
        let deleted = self
            .deployment
            .project()
            .delete_project(&self.pool, args.id)
            .await
            .map_err(internal_error)?;
        if deleted == 0 {
            return Err(ApplicationError::not_found(format!("project {}", args.id)));
        }
        Ok(Value::Null)
    }

    pub(super) async fn search_project_files(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: SearchProjectArgs = parse(args)?;
        if args.q.trim().is_empty() {
            return Err(ApplicationError::bad_request("query cannot be empty"));
        }
        let mut repositories = self
            .deployment
            .project()
            .get_repositories(&self.pool, args.id)
            .await
            .map_err(internal_error)?;
        if repositories.is_empty() {
            let project = Project::find_by_id(&self.pool, args.id)
                .await
                .map_err(internal_error)?
                .ok_or_else(|| ApplicationError::not_found(format!("project {}", args.id)))?;
            if !project.root_path.is_empty() {
                repositories.push(Repo {
                    id: args.id,
                    path: std::path::PathBuf::from(&project.root_path),
                    name: project.name.clone(),
                    display_name: project.name,
                    setup_script: None,
                    cleanup_script: None,
                    archive_script: None,
                    copy_files: None,
                    parallel_setup_script: false,
                    dev_server_script: None,
                    default_target_branch: None,
                    default_working_dir: None,
                    created_at: project.created_at,
                    updated_at: project.updated_at,
                });
            }
        }
        let mode = match args.mode.as_deref() {
            Some("settings") => services::services::file_search::SearchMode::Settings,
            _ => services::services::file_search::SearchMode::TaskForm,
        };
        serialize(
            self.deployment
                .project()
                .search_files(
                    self.deployment.file_search(),
                    &repositories,
                    &services::services::file_search::SearchQuery { q: args.q, mode },
                )
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn add_project_repository(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AddRepoArgs = parse(args)?;
        serialize(
            self.deployment
                .project()
                .add_repository(&self.pool, self.deployment.repo(), args.id, &args.payload)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn delete_project_repository(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: DeleteRepoArgs = parse(args)?;
        self.deployment
            .project()
            .delete_repository(&self.pool, args.project_id, args.repo_id)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }
}

pub(super) async fn write_repo_templates(
    root: &Path,
    templates: Option<&HostRepoTemplates>,
) -> Result<(), ApplicationError> {
    let Some(templates) = templates else {
        return Ok(());
    };
    for (name, content) in [
        ("README.md", templates.readme.as_deref()),
        (".gitignore", templates.gitignore.as_deref()),
        ("LICENSE", templates.license.as_deref()),
    ] {
        let Some(content) = content else {
            continue;
        };
        tokio::fs::write(root.join(name), content)
            .await
            .map_err(internal_error)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct IdArgs {
    id: Uuid,
}

#[derive(Deserialize)]
struct UpdateProjectArgs {
    id: Uuid,
    payload: UpdateProject,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchProjectArgs {
    id: Uuid,
    q: String,
    mode: Option<String>,
}

#[derive(Deserialize)]
struct AddRepoArgs {
    id: Uuid,
    payload: CreateProjectRepo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteRepoArgs {
    project_id: Uuid,
    repo_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostCreateProject {
    pub(super) name: String,
    #[serde(default)]
    pub(super) repositories: Vec<CreateProjectRepo>,
    #[serde(default, alias = "root_path")]
    pub(super) root_path: Option<String>,
    #[serde(default, alias = "parent_project_id")]
    pub(super) parent_project_id: Option<Uuid>,
    #[serde(default)]
    pub(super) init: Option<HostCreateProjectInit>,
    #[serde(default)]
    pub(super) linked_project_ids: Option<Vec<Uuid>>,
    #[serde(default)]
    pub(super) linked_external_paths: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostCreateProjectInit {
    pub(super) parent_path: String,
    pub(super) folder_name: String,
    #[serde(default)]
    pub(super) templates: Option<HostRepoTemplates>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostRepoTemplates {
    pub(super) readme: Option<String>,
    pub(super) gitignore: Option<String>,
    pub(super) license: Option<String>,
}
