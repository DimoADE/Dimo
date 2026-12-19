use std::path::{Path, PathBuf};

use application::ApplicationError;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use db::models::{
    image::{Image, TaskImage},
    task::Task,
    workspace::Workspace,
    workspace_repo::WorkspaceRepo,
};
use deployment::Deployment;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::unwrap_named;
use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

const PASTED_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp"];
const MAX_PASTED_IMAGE_BYTES: usize = 15 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadImageRequest {
    #[serde(alias = "file_name")]
    file_name: String,
    #[serde(alias = "data_base64")]
    data_base64: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadArgs {
    payload: UploadImageRequest,
    task_id: Option<Uuid>,
    workspace_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImageIdArgs {
    image_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskIdArgs {
    task_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskPathArgs {
    task_id: Uuid,
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspacePathArgs {
    workspace_id: Uuid,
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PastedArgs {
    directory: String,
    base64_content: String,
    extension: String,
}

#[derive(Serialize)]
struct ImageMetadataResponse {
    exists: bool,
    file_name: Option<String>,
    path: Option<String>,
    size_bytes: Option<i64>,
    format: Option<String>,
    proxy_url: Option<String>,
    updated_at: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WritePastedImageAssetResponse {
    absolute_path: String,
    file_name: String,
    markdown_path: String,
}

fn decode_image(payload: &UploadImageRequest) -> Result<Vec<u8>, ApplicationError> {
    BASE64
        .decode(payload.data_base64.as_bytes())
        .map_err(|error| ApplicationError::bad_request(format!("Invalid image payload: {error}")))
}

fn prefer_workspace_copy(
    mut metadata: ImageMetadataResponse,
    candidate: &Path,
) -> ImageMetadataResponse {
    if candidate.is_file() {
        let path = candidate.to_string_lossy().to_string();
        metadata.path = Some(path.clone());
        metadata.proxy_url = Some(path);
    }
    metadata
}

fn metadata_for(
    image_service: &services::services::image::ImageService,
    image: Option<Image>,
) -> ImageMetadataResponse {
    if let Some(image) = image {
        let absolute_path = image_service.get_absolute_path(&image);
        ImageMetadataResponse {
            exists: absolute_path.exists(),
            file_name: Some(image.original_name),
            path: Some(absolute_path.to_string_lossy().to_string()),
            size_bytes: Some(image.size_bytes),
            format: image
                .mime_type
                .as_deref()
                .and_then(|mime| mime.split('/').nth(1))
                .map(ToOwned::to_owned),
            proxy_url: Some(absolute_path.to_string_lossy().to_string()),
            updated_at: Some(image.updated_at.to_rfc3339()),
        }
    } else {
        ImageMetadataResponse {
            exists: false,
            file_name: None,
            path: None,
            size_bytes: None,
            format: None,
            proxy_url: None,
            updated_at: None,
        }
    }
}

fn map_image_error(error: services::services::image::ImageError) -> ApplicationError {
    match error {
        services::services::image::ImageError::TooLarge(_, _)
        | services::services::image::ImageError::InvalidFormat => {
            ApplicationError::bad_request(error.to_string())
        }
        services::services::image::ImageError::NotFound => {
            ApplicationError::not_found(error.to_string())
        }
        other => internal_error(other),
    }
}

pub(super) async fn upload(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let payload: UploadImageRequest = unwrap_named(args, &["payload"])?;
    let bytes = decode_image(&payload)?;
    serialize(
        domains
            .deployment
            .image()
            .store_image(&bytes, &payload.file_name)
            .await
            .map_err(map_image_error)?,
    )
}

pub(super) async fn upload_for_task(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: UploadArgs = parse(args)?;
    let task_id = args
        .task_id
        .ok_or_else(|| ApplicationError::bad_request("taskId required"))?;
    let task = Task::find_by_id(&domains.pool, task_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| ApplicationError::not_found(format!("Task {task_id} not found")))?;
    let bytes = decode_image(&args.payload)?;
    let image = domains
        .deployment
        .image()
        .store_image(&bytes, &args.payload.file_name)
        .await
        .map_err(map_image_error)?;
    TaskImage::associate_many_dedup(&domains.pool, task.id, &[image.id])
        .await
        .map_err(internal_error)?;
    serialize(image)
}

fn resolve_workspace_image_dir_for_members(
    workspace: &Workspace,
    members: &[db::models::workspace_repo::RepoWithTargetBranch],
) -> Option<PathBuf> {
    let container_ref = match workspace.container_ref.as_deref() {
        Some(path) if !path.trim().is_empty() => path.to_string(),
        _ if !workspace.use_worktree && members.len() == 1 => {
            members[0].repo.path.to_string_lossy().into_owned()
        }
        _ => return None,
    };
    Some(PathBuf::from(
        services::services::workspace_paths::resolve_absolute_workspace_agent_working_dir(
            workspace,
            &container_ref,
            members,
        ),
    ))
}

async fn resolve_workspace_image_dir(
    pool: &sqlx::SqlitePool,
    workspace: &Workspace,
) -> Result<Option<PathBuf>, sqlx::Error> {
    let members =
        WorkspaceRepo::find_repos_with_target_branch_for_workspace(pool, workspace.id).await?;
    Ok(resolve_workspace_image_dir_for_members(workspace, &members))
}

pub(super) async fn upload_for_workspace(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: UploadArgs = parse(args)?;
    let workspace_id = args
        .workspace_id
        .ok_or_else(|| ApplicationError::bad_request("workspaceId required"))?;
    let workspace = Workspace::find_by_id(&domains.pool, workspace_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| {
            ApplicationError::not_found(format!("Workspace {workspace_id} not found"))
        })?;
    let bytes = decode_image(&args.payload)?;
    let image = domains
        .deployment
        .image()
        .store_image(&bytes, &args.payload.file_name)
        .await
        .map_err(map_image_error)?;
    TaskImage::associate_many_dedup(&domains.pool, workspace.task_id, &[image.id])
        .await
        .map_err(internal_error)?;
    if let Some(workspace_path) = resolve_workspace_image_dir(&domains.pool, &workspace)
        .await
        .map_err(internal_error)?
        && workspace_path.is_dir()
    {
        domains
            .deployment
            .image()
            .copy_images_by_task_to_worktree(&workspace_path, workspace.task_id, None)
            .await
            .map_err(internal_error)?;
    }
    serialize(image)
}

pub(super) async fn delete(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: ImageIdArgs = parse(args)?;
    domains
        .deployment
        .image()
        .delete_image(args.image_id)
        .await
        .map_err(internal_error)?;
    Ok(Value::Null)
}

pub(super) async fn task_images(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: TaskIdArgs = parse(args)?;
    let _task = Task::find_by_id(&domains.pool, args.task_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| ApplicationError::not_found(format!("Task {} not found", args.task_id)))?;
    serialize(
        Image::find_by_task_id(&domains.pool, args.task_id)
            .await
            .map_err(internal_error)?,
    )
}

fn vibe_image_file_name_candidates(raw_path: &str) -> Vec<String> {
    let normalized = raw_path.trim().replace('\\', "/");
    let stripped = normalized.strip_prefix("./").unwrap_or(normalized.as_str());
    let file_name = stripped
        .strip_prefix(".vibe-images/")
        .unwrap_or(stripped)
        .to_string();
    let mut candidates = vec![file_name.clone()];
    if let Some(decoded) = crate::host_ops::percent_decode_utf8(&file_name)
        && decoded != file_name
    {
        candidates.push(decoded);
    }
    candidates
}

async fn find_image_by_vibe_path(
    domains: &ServerApplicationDomains,
    raw_path: &str,
) -> Result<(String, Option<Image>), ApplicationError> {
    let candidates = vibe_image_file_name_candidates(raw_path);
    for candidate in &candidates {
        if let Some(image) = Image::find_by_file_path(&domains.pool, candidate)
            .await
            .map_err(internal_error)?
        {
            return Ok((candidate.clone(), Some(image)));
        }
    }
    Ok((candidates.into_iter().next().unwrap_or_default(), None))
}

pub(super) async fn task_metadata(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: TaskPathArgs = parse(args)?;
    let _task = Task::find_by_id(&domains.pool, args.task_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| ApplicationError::not_found(format!("Task {} not found", args.task_id)))?;
    let (_, image) = find_image_by_vibe_path(domains, &args.path).await?;
    serialize(metadata_for(domains.deployment.image(), image))
}

pub(super) async fn workspace_metadata(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: WorkspacePathArgs = parse(args)?;
    let workspace = Workspace::find_by_id(&domains.pool, args.workspace_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| {
            ApplicationError::not_found(format!("Workspace {} not found", args.workspace_id))
        })?;
    let (file_name, image) = find_image_by_vibe_path(domains, &args.path).await?;
    let mut metadata = metadata_for(domains.deployment.image(), image.clone());
    if !metadata.exists {
        return serialize(metadata);
    }
    if let Some(workspace_root) = resolve_workspace_image_dir(&domains.pool, &workspace)
        .await
        .map_err(internal_error)?
    {
        let stored_file_name = image
            .as_ref()
            .map(|record| record.file_path.as_str())
            .unwrap_or(file_name.as_str());
        let candidate = workspace_root
            .join(utils::path::VIBE_IMAGES_DIR)
            .join(stored_file_name);
        if !candidate.is_file() && workspace_root.is_dir() {
            if let Some(image_record) = image.as_ref() {
                TaskImage::associate_many_dedup(
                    &domains.pool,
                    workspace.task_id,
                    &[image_record.id],
                )
                .await
                .map_err(internal_error)?;
                domains
                    .deployment
                    .image()
                    .copy_image_to_worktree(&workspace_root, image_record)
                    .map_err(internal_error)?;
            } else {
                domains
                    .deployment
                    .image()
                    .copy_images_by_task_to_worktree(&workspace_root, workspace.task_id, None)
                    .await
                    .map_err(internal_error)?;
            }
        }
        // Prefer the staged workspace copy when present, falling back to the
        // host image cache path returned by `metadata_for`.
        metadata = prefer_workspace_copy(metadata, &candidate);
    }
    serialize(metadata)
}

pub(super) async fn write_pasted(
    domains: &ServerApplicationDomains,
    args: Value,
) -> Result<Value, ApplicationError> {
    let args: PastedArgs = parse(args)?;
    let ext = args.extension.trim().to_ascii_lowercase();
    if !PASTED_IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        return Err(ApplicationError::bad_request(format!(
            "Unsupported image extension: {}",
            args.extension
        )));
    }
    let payload = args
        .base64_content
        .trim()
        .rsplit_once(',')
        .map_or(args.base64_content.trim(), |(_, body)| body.trim());
    if payload.is_empty() {
        return Err(ApplicationError::bad_request(
            "Pasted image content is empty",
        ));
    }
    let bytes = BASE64
        .decode(payload)
        .map_err(|_| ApplicationError::bad_request("Invalid base64 image payload"))?;
    if bytes.is_empty() {
        return Err(ApplicationError::bad_request(
            "Pasted image content is empty",
        ));
    }
    if bytes.len() > MAX_PASTED_IMAGE_BYTES {
        return Err(ApplicationError::bad_request(
            "Pasted image exceeds the 15 MB limit",
        ));
    }
    let directory = domains.sandbox_target_path(&args.directory, false).await?;
    let assets = directory.join("assets");
    tokio::fs::create_dir_all(&assets)
        .await
        .map_err(internal_error)?;
    let file_name = format!("pasted-image-{}.{}", uuid::Uuid::new_v4().simple(), ext);
    let absolute_path = assets.join(&file_name);
    tokio::fs::write(&absolute_path, bytes)
        .await
        .map_err(internal_error)?;
    serialize(WritePastedImageAssetResponse {
        absolute_path: absolute_path.to_string_lossy().into_owned(),
        markdown_path: format!("assets/{file_name}"),
        file_name,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn upload_args_accept_frontend_snake_case_payload() {
        let args: UploadArgs = parse(json!({
            "workspaceId": "11111111-1111-1111-1111-111111111111",
            "payload": {
                "file_name": "shot.png",
                "data_base64": "aaaa"
            }
        }))
        .expect("snake_case payload from the desktop client");
        assert_eq!(args.payload.file_name, "shot.png");
        assert_eq!(args.payload.data_base64, "aaaa");
        assert_eq!(
            args.workspace_id.unwrap().to_string(),
            "11111111-1111-1111-1111-111111111111"
        );
    }

    #[test]
    fn prefer_workspace_copy_uses_the_existing_worktree_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let candidate = dir.path().join(".vibe-images").join("shot.png");
        std::fs::create_dir_all(candidate.parent().expect("parent")).expect("mkdir");
        std::fs::write(&candidate, b"png").expect("write");

        let preferred = prefer_workspace_copy(
            ImageMetadataResponse {
                exists: true,
                file_name: Some("shot.png".into()),
                path: Some("/cache/shot.png".into()),
                size_bytes: Some(3),
                format: Some("png".into()),
                proxy_url: Some("/cache/shot.png".into()),
                updated_at: None,
            },
            &candidate,
        );
        let expected = candidate.to_string_lossy().to_string();
        assert_eq!(preferred.path.as_deref(), Some(expected.as_str()));
        assert_eq!(preferred.proxy_url.as_deref(), Some(expected.as_str()));
    }

    #[test]
    fn prefer_workspace_copy_keeps_cache_when_worktree_file_is_missing() {
        let preferred = prefer_workspace_copy(
            ImageMetadataResponse {
                exists: true,
                file_name: Some("shot.png".into()),
                path: Some("/cache/shot.png".into()),
                size_bytes: Some(3),
                format: Some("png".into()),
                proxy_url: Some("/cache/shot.png".into()),
                updated_at: None,
            },
            Path::new("/no/such/.vibe-images/shot.png"),
        );
        assert_eq!(preferred.path.as_deref(), Some("/cache/shot.png"));
        assert_eq!(preferred.proxy_url.as_deref(), Some("/cache/shot.png"));
    }

    #[test]
    fn upload_args_accept_camel_case_payload() {
        let args: UploadArgs = parse(json!({
            "workspaceId": "11111111-1111-1111-1111-111111111111",
            "payload": {
                "fileName": "shot.png",
                "dataBase64": "aaaa"
            }
        }))
        .expect("camelCase payload");
        assert_eq!(args.payload.file_name, "shot.png");
        assert_eq!(args.payload.data_base64, "aaaa");
    }

    #[test]
    fn map_image_error_maps_client_errors_without_500() {
        let too_large = map_image_error(services::services::image::ImageError::TooLarge(200, 100));
        assert_eq!(
            too_large.envelope().code,
            remote_protocol::ErrorCode::BadRequest
        );

        let invalid = map_image_error(services::services::image::ImageError::InvalidFormat);
        assert_eq!(
            invalid.envelope().code,
            remote_protocol::ErrorCode::BadRequest
        );

        let not_found = map_image_error(services::services::image::ImageError::NotFound);
        assert_eq!(
            not_found.envelope().code,
            remote_protocol::ErrorCode::NotFound
        );
    }

    #[test]
    fn resolve_workspace_image_dir_targets_managed_worktree_repo_subdir() {
        let now = chrono::Utc::now();
        let workspace = Workspace {
            id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            parent_workspace_id: None,
            container_ref: Some("/worktrees/cb8a-nanoshot".into()),
            branch: "feature/test".into(),
            use_worktree: true,
            agent_working_dir: None,
            setup_completed_at: None,
            created_at: now,
            updated_at: now,
            archived: false,
            pinned: false,
            name: None,
        };
        let member = db::models::workspace_repo::RepoWithTargetBranch {
            repo: db::models::repo::Repo {
                id: Uuid::new_v4(),
                path: PathBuf::from("/repos/NanoDock"),
                name: "NanoDock".into(),
                display_name: "NanoDock".into(),
                setup_script: None,
                cleanup_script: None,
                archive_script: None,
                copy_files: None,
                parallel_setup_script: false,
                dev_server_script: None,
                default_target_branch: None,
                default_working_dir: None,
                created_at: now,
                updated_at: now,
            },
            target_branch: "main".into(),
            is_primary: true,
            member_dir_name: None,
            source_project_id: None,
        };

        assert_eq!(
            resolve_workspace_image_dir_for_members(&workspace, std::slice::from_ref(&member)),
            Some(PathBuf::from("/worktrees/cb8a-nanoshot").join("NanoDock"))
        );

        let mut subdir_member = member.clone();
        subdir_member.repo.default_working_dir = Some("apps/desktop".into());
        assert_eq!(
            resolve_workspace_image_dir_for_members(&workspace, &[subdir_member]),
            Some(
                PathBuf::from("/worktrees/cb8a-nanoshot")
                    .join("NanoDock")
                    .join("apps/desktop")
            )
        );
    }

    #[test]
    fn resolve_workspace_image_dir_falls_back_to_repo_path_when_direct_workspace_has_no_container_ref()
     {
        let now = chrono::Utc::now();
        let workspace = Workspace {
            id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            parent_workspace_id: None,
            container_ref: None,
            branch: "main".into(),
            use_worktree: false,
            agent_working_dir: Some("frontend".into()),
            setup_completed_at: None,
            created_at: now,
            updated_at: now,
            archived: false,
            pinned: false,
            name: None,
        };
        let member = db::models::workspace_repo::RepoWithTargetBranch {
            repo: db::models::repo::Repo {
                id: Uuid::new_v4(),
                path: PathBuf::from("/repos/Dimo"),
                name: "Dimo".into(),
                display_name: "Dimo".into(),
                setup_script: None,
                cleanup_script: None,
                archive_script: None,
                copy_files: None,
                parallel_setup_script: false,
                dev_server_script: None,
                default_target_branch: None,
                default_working_dir: None,
                created_at: now,
                updated_at: now,
            },
            target_branch: "main".into(),
            is_primary: true,
            member_dir_name: None,
            source_project_id: None,
        };

        assert_eq!(
            resolve_workspace_image_dir_for_members(&workspace, &[member]),
            Some(PathBuf::from("/repos/Dimo").join("frontend"))
        );
    }

    #[test]
    fn vibe_image_file_name_candidates_decode_percent_encoded_chinese_names() {
        assert_eq!(
            vibe_image_file_name_candidates(
                ".vibe-images/abc123_%E6%B5%8B%E8%AF%95%E6%88%AA%E5%9B%BE.png"
            ),
            vec![
                "abc123_%E6%B5%8B%E8%AF%95%E6%88%AA%E5%9B%BE.png".to_string(),
                "abc123_测试截图.png".to_string(),
            ]
        );
        assert_eq!(
            vibe_image_file_name_candidates("./.vibe-images/abc123_100%25_%E5%9B%BE.png"),
            vec![
                "abc123_100%25_%E5%9B%BE.png".to_string(),
                "abc123_100%_图.png".to_string(),
            ]
        );
        assert_eq!(
            vibe_image_file_name_candidates(".vibe-images/plain.png"),
            vec!["plain.png".to_string()]
        );
    }
}
