use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

use application::ApplicationError;
use base64::Engine as _;
use db::models::{repo::Repo, workspace::Workspace, workspace_repo::WorkspaceRepo};
use deployment::Deployment;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    PathArgs,
    file_listing::{
        build_git_status_map, list_directory_children_at_path,
        list_directory_children_at_path_paged, walk_file_tree,
    },
    file_move,
    file_search::{TextSearchOptions, search_workspace_text_at_path},
};
use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

impl ServerApplicationDomains {
    pub(super) async fn file_tree(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: FileTreeArgs = parse(args)?;
        let root = self.existing_local_path(&args.root_path).await?;
        if !root.is_dir() {
            return Err(ApplicationError::bad_request(
                "root path is not a directory",
            ));
        }
        let depth = args.depth.unwrap_or(10);
        let entries = tokio::task::spawn_blocking(move || {
            let git_map = build_git_status_map(&root);
            walk_file_tree(&root, depth, 0, &git_map)
        })
        .await
        .map_err(|error| ApplicationError::internal(error.to_string()))??;
        serialize(entries)
    }

    pub(super) async fn read_file(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PathArgs = parse(args)?;
        let path = self.existing_local_file(&args.path).await?;
        let bytes = tokio::fs::read(&path).await.map_err(internal_error)?;
        if bytes.contains(&0) {
            return Err(ApplicationError::bad_request(
                "Binary files cannot be opened as text",
            ));
        }
        serialize(
            String::from_utf8(bytes)
                .map_err(|_| ApplicationError::bad_request("File is not valid UTF-8 text"))?,
        )
    }

    pub(super) async fn delete_file(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PathArgs = parse(args)?;
        let path = self.sandbox_existing_path(&args.path).await?;
        if path.is_dir() {
            tokio::fs::remove_dir_all(path)
                .await
                .map_err(internal_error)?;
        } else {
            tokio::fs::remove_file(path).await.map_err(internal_error)?;
        }
        Ok(Value::Null)
    }

    pub(super) async fn create_directory(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PathArgs = parse(args)?;
        let path = self.sandbox_target_path(&args.path, false).await?;
        tokio::fs::create_dir_all(path)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn list_directory(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: OptionalPathArgs = parse(args).unwrap_or_default();
        serialize(
            self.deployment
                .filesystem()
                .list_directory(args.path)
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn list_git_repos(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: OptionalPathArgs = parse(args).unwrap_or_default();
        serialize(
            self.deployment
                .filesystem()
                .list_git_repos(args.path, 2_000, 2_300, Some(4))
                .await
                .map_err(|error| ApplicationError::bad_request(error.to_string()))?,
        )
    }

    pub(super) async fn file_at_head(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: FileAtHeadArgs = parse(args)?;
        let revision = match (args.workspace_id, args.repo_id) {
            (Some(workspace_id), Some(repo_id)) => Some(
                diff_base_revision(&self.pool, self.deployment.git(), workspace_id, repo_id)
                    .await?,
            ),
            _ => None,
        };
        let file_path = args.file_path;
        let content = tokio::task::spawn_blocking(move || {
            file_at_head_content(&file_path, revision.as_deref())
        })
        .await
        .map_err(internal_error)??;
        serialize(content)
    }

    pub(super) async fn list_directory_children(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: DirectoryChildrenArgs = parse(args)?;
        let root = self.existing_local_path(&args.root_path).await?;
        if !args.relative_path.is_empty() {
            self.existing_local_path(&root.join(&args.relative_path).to_string_lossy())
                .await?;
        }
        let listing = tokio::task::spawn_blocking(move || {
            if args.cursor.is_none() && args.limit.is_none() {
                list_directory_children_at_path(&root, &args.relative_path)
            } else {
                list_directory_children_at_path_paged(
                    &root,
                    &args.relative_path,
                    args.cursor.as_deref(),
                    args.limit,
                )
            }
        })
        .await
        .map_err(|error| ApplicationError::internal(error.to_string()))??;
        serialize(listing)
    }

    pub(super) async fn read_file_truncated(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ReadTruncatedArgs = parse(args)?;
        let path = self.existing_local_file(&args.path).await?;
        let max = args.max_bytes.unwrap_or(512 * 1024) as usize;
        read_file_truncated_at_path(&path, max).await
    }

    pub(super) async fn write_ssh_host_files(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WriteSshHostFilesArgs = parse(args)?;
        let dir = ssh_host_files_dir()?;
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(internal_error)?;
        restrict_dir(&dir);
        let mut files = Vec::new();
        for file in args.files {
            let file_name = sanitize_ssh_host_file_name(&file.file_name)?;
            let path = dir.join(&file_name);
            tokio::fs::write(&path, file.content)
                .await
                .map_err(internal_error)?;
            restrict_file(&path);
            files.push(json!({
                "fileName": file_name,
                "path": path.to_string_lossy(),
            }));
        }
        Ok(json!({ "files": files }))
    }

    pub(super) async fn save_file(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: SaveFileArgs = parse(args)?;
        let path = self.sandbox_target_path(&args.path, true).await?;
        let bytes = decode_save_file_content(&args.content, args.encoding.as_deref())?;
        tokio::fs::write(path, bytes)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn trash_item(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PathArgs = parse(args)?;
        let path = self.sandbox_existing_path(&args.path).await?;
        trash_path(path).await?;
        Ok(Value::Null)
    }

    pub(super) async fn copy_item(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: PathArgs = parse(args)?;
        let source = self.sandbox_existing_path(&args.path).await?;
        let dest = unique_copy_path(&source)?;
        let is_dir = tokio::fs::symlink_metadata(&source)
            .await
            .map_err(internal_error)?
            .file_type()
            .is_dir();
        if is_dir {
            let source_clone = source.clone();
            let dest_clone = dest.clone();
            tokio::task::spawn_blocking(move || copy_dir(&source_clone, &dest_clone))
                .await
                .map_err(internal_error)??;
        } else {
            tokio::fs::copy(&source, &dest)
                .await
                .map_err(internal_error)?;
        }
        serialize(dest.to_string_lossy().into_owned())
    }

    pub(super) async fn move_item(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: MoveArgs = parse(args)?;
        let source = self.sandbox_existing_path(&args.path).await?;
        let _ = self.sandbox_target_path(&args.new_path, true).await?;
        let dest = sanitize_absolute(&args.new_path)?;
        file_move::move_item_at_paths(&source, &dest).await?;
        serialize(dest.to_string_lossy().into_owned())
    }

    pub(super) async fn search_workspace_text(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: TextSearchArgs = parse(args)?;
        let root = self.sandbox_existing_path(&args.root_path).await?;
        let options = args.options;
        let matches =
            tokio::task::spawn_blocking(move || search_workspace_text_at_path(&root, options))
                .await
                .map_err(internal_error)??;
        serialize(matches)
    }

    pub(crate) async fn existing_local_file(
        &self,
        path: &str,
    ) -> Result<PathBuf, ApplicationError> {
        existing_local_file_at(path).await
    }

    pub(crate) async fn existing_local_path(
        &self,
        path: &str,
    ) -> Result<PathBuf, ApplicationError> {
        existing_local_path_at(path).await
    }

    async fn sandbox_existing_path(&self, path: &str) -> Result<PathBuf, ApplicationError> {
        let requested = tokio::fs::canonicalize(sanitize_absolute(path)?)
            .await
            .map_err(|_| ApplicationError::not_found(format!("path {path}")))?;
        if conversations::collaboration::is_team_space_collection_file(&requested) {
            return Ok(requested);
        }
        let roots = self.sandbox_roots().await?;
        if is_within_sandbox_roots(&requested, &roots) {
            return Ok(requested);
        }
        Err(ApplicationError::forbidden(
            "path is outside every registered repository or workspace",
        ))
    }

    pub(crate) async fn sandbox_target_path(
        &self,
        path: &str,
        require_existing_parent: bool,
    ) -> Result<PathBuf, ApplicationError> {
        let sanitized = sanitize_absolute(path)?;
        if require_existing_parent {
            let parent = sanitized.parent().ok_or_else(|| {
                ApplicationError::bad_request("Target path must include a parent directory")
            })?;
            match tokio::fs::symlink_metadata(parent).await {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Err(ApplicationError::not_found(format!(
                        "Parent directory does not exist: {}",
                        parent.display()
                    )));
                }
                Err(error) => return Err(internal_error(error)),
            }
        }
        let resolved = resolve_canonical_sandbox_candidate(&sanitized).await?;
        if conversations::collaboration::is_team_space_collection_file(&resolved) {
            return Ok(utils::path::normalize_windows_extended_path_prefix(
                resolved,
            ));
        }
        let roots = self.sandbox_roots().await?;
        if is_within_sandbox_roots(&resolved, &roots) {
            return Ok(utils::path::normalize_windows_extended_path_prefix(
                resolved,
            ));
        }
        Err(ApplicationError::forbidden(
            "path is outside every registered repository or workspace",
        ))
    }

    pub(crate) async fn sandbox_roots(&self) -> Result<Vec<PathBuf>, ApplicationError> {
        let mut roots = HashSet::new();
        for path in sqlx::query_scalar::<_, String>("SELECT path FROM repos")
            .fetch_all(&self.pool)
            .await
            .map_err(internal_error)?
        {
            if let Ok(path) = tokio::fs::canonicalize(path).await {
                roots.insert(path);
            }
        }
        for path in sqlx::query_scalar::<_, String>(
            "SELECT root_path FROM projects WHERE root_path != ''",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(internal_error)?
        {
            if let Ok(path) = tokio::fs::canonicalize(path).await {
                roots.insert(path);
            }
        }
        for path in sqlx::query_scalar::<_, Option<String>>(
            "SELECT container_ref FROM workspaces WHERE container_ref IS NOT NULL",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(internal_error)?
        .into_iter()
        .flatten()
        {
            if let Ok(path) = tokio::fs::canonicalize(path).await {
                roots.insert(path);
            }
        }
        Ok(roots.into_iter().collect())
    }

    pub(crate) async fn is_within_write_sandbox(
        &self,
        path: &Path,
    ) -> Result<bool, ApplicationError> {
        let Ok(canonical) = tokio::fs::canonicalize(path).await else {
            return Ok(false);
        };
        if conversations::collaboration::is_team_space_collection_file(&canonical) {
            return Ok(true);
        }
        let roots = self.sandbox_roots().await?;
        Ok(is_within_sandbox_roots(&canonical, &roots))
    }
}

fn is_within_sandbox_roots(candidate: &Path, roots: &[PathBuf]) -> bool {
    if roots.iter().any(|root| candidate.starts_with(root)) {
        return true;
    }
    #[cfg(windows)]
    {
        let norm_candidate = utils::path::normalize_windows_extended_path_prefix(candidate);
        let candidate_parts: Vec<Component<'_>> = norm_candidate.components().collect();
        return roots.iter().any(|root| {
            let norm_root = utils::path::normalize_windows_extended_path_prefix(root);
            let root_parts: Vec<Component<'_>> = norm_root.components().collect();
            candidate_parts.len() >= root_parts.len()
                && root_parts
                    .iter()
                    .zip(candidate_parts.iter())
                    .all(|(r, c)| {
                        r.as_os_str()
                            .to_string_lossy()
                            .eq_ignore_ascii_case(&c.as_os_str().to_string_lossy())
                    })
        });
    }
    #[cfg(not(windows))]
    false
}

pub(crate) async fn resolve_canonical_sandbox_candidate(
    sanitized: &Path,
) -> Result<PathBuf, ApplicationError> {
    let mut missing_segments = Vec::new();
    let mut cursor = sanitized;
    loop {
        match tokio::fs::symlink_metadata(cursor).await {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = cursor.file_name() else {
                    break;
                };
                missing_segments.push(name.to_os_string());
                let Some(parent) = cursor.parent() else {
                    break;
                };
                cursor = parent;
            }
            Err(error) => return Err(internal_error(error)),
        }
    }
    let mut resolved = tokio::fs::canonicalize(cursor).await.map_err(|_| {
        ApplicationError::forbidden("path target or ancestor could not be resolved safely")
    })?;
    for segment in missing_segments.iter().rev() {
        resolved.push(segment);
    }
    Ok(resolved)
}

async fn diff_base_revision(
    pool: &sqlx::SqlitePool,
    git: &git::GitService,
    workspace_id: Uuid,
    repo_id: Uuid,
) -> Result<String, ApplicationError> {
    let workspace = Workspace::find_by_id(pool, workspace_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| {
            ApplicationError::not_found(format!("Workspace {workspace_id} not found"))
        })?;
    let repo = Repo::find_by_id(pool, repo_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| ApplicationError::not_found(format!("Repo {repo_id} not found")))?;
    let links = WorkspaceRepo::find_by_workspace_id(pool, workspace_id)
        .await
        .map_err(internal_error)?;
    let target_branch = links
        .into_iter()
        .find(|link| link.repo_id == repo_id)
        .map(|link| link.target_branch)
        .ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "Workspace {workspace_id} has no target branch for repo {repo_id}"
            ))
        })?;
    let git = git.clone();
    let repo_path = repo.path.clone();
    let branch = workspace.branch.clone();
    tokio::task::spawn_blocking(move || {
        git.get_base_commit(&repo_path, &branch, &target_branch)
            .map(|commit| commit.to_string())
            .map_err(|error| ApplicationError::internal(error.to_string()))
    })
    .await
    .map_err(|error| ApplicationError::internal(error.to_string()))?
}

fn file_at_head_content(
    file_path: &str,
    revision: Option<&str>,
) -> Result<String, ApplicationError> {
    let path = sanitize_absolute(file_path)?;
    let repo = git2::Repository::discover(&path)
        .map_err(|error| ApplicationError::internal(format!("Failed to open git repo: {error}")))?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| ApplicationError::internal("Bare repository has no working directory"))?;
    let workdir = workdir.canonicalize().map_err(internal_error)?;
    let relative = path.strip_prefix(&workdir).map_err(|_| {
        ApplicationError::bad_request(format!(
            "File {file_path} is not within the repository working directory"
        ))
    })?;
    let commit = match revision {
        Some(revision) => {
            let oid = git2::Oid::from_str(revision).map_err(|error| {
                ApplicationError::bad_request(format!("Invalid commit {revision}: {error}"))
            })?;
            repo.find_commit(oid).map_err(|error| {
                ApplicationError::not_found(format!("Commit {revision} was not found: {error}"))
            })?
        }
        None => repo
            .head()
            .and_then(|head| head.peel_to_commit())
            .map_err(|error| ApplicationError::internal(format!("Failed to get HEAD: {error}")))?,
    };
    let label = revision.unwrap_or("HEAD");
    let tree = commit.tree().map_err(|error| {
        ApplicationError::internal(format!("Failed to get commit tree: {error}"))
    })?;
    let git_path = relative.to_string_lossy().replace('\\', "/");
    let tree_entry = tree.get_path(Path::new(&git_path)).map_err(|_| {
        ApplicationError::not_found(format!("File not found in {label}: {git_path}"))
    })?;
    let blob = repo
        .find_blob(tree_entry.id())
        .map_err(|error| ApplicationError::internal(format!("Failed to read blob: {error}")))?;
    if blob.is_binary() {
        return Err(ApplicationError::bad_request(format!(
            "Binary file cannot be opened as text: {git_path}"
        )));
    }
    std::str::from_utf8(blob.content())
        .map(str::to_string)
        .map_err(|_| {
            ApplicationError::bad_request(format!(
                "Binary file cannot be opened as text: {git_path}"
            ))
        })
}

fn ssh_host_files_dir() -> Result<PathBuf, ApplicationError> {
    let home =
        dirs::home_dir().ok_or_else(|| ApplicationError::internal("home directory missing"))?;
    Ok(home.join(".dimo").join("ssh-hosts"))
}

fn sanitize_ssh_host_file_name(file_name: &str) -> Result<String, ApplicationError> {
    let name = file_name.trim();
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || !name.ends_with(".sshconfig")
    {
        return Err(ApplicationError::bad_request(
            "Host connection file name is invalid",
        ));
    }
    Ok(name.to_string())
}

fn restrict_dir(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn restrict_file(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
pub(super) fn path_is_host_image_cache_file(requested: &Path, cache_root: &Path) -> bool {
    requested.is_file() && requested.starts_with(cache_root)
}

pub(super) async fn existing_local_path_at(path: &str) -> Result<PathBuf, ApplicationError> {
    let sanitized = normalize_local_path_input(path)?;
    match tokio::fs::canonicalize(&sanitized).await {
        Ok(canonical) => Ok(utils::path::normalize_windows_extended_path_prefix(
            canonical,
        )),
        Err(err) => {
            if err.kind() == std::io::ErrorKind::NotFound
                && let Some(decoded) = percent_decode_utf8(path)
                && let Ok(decoded_sanitized) = normalize_local_path_input(&decoded)
                && let Ok(canonical) = tokio::fs::canonicalize(&decoded_sanitized).await
            {
                return Ok(utils::path::normalize_windows_extended_path_prefix(
                    canonical,
                ));
            }
            if err.kind() == std::io::ErrorKind::NotFound {
                Err(ApplicationError::not_found(format!(
                    "File not found: {path}"
                )))
            } else {
                Err(ApplicationError::not_found(format!(
                    "Unable to access path {path}: {err}"
                )))
            }
        }
    }
}

pub(super) async fn existing_local_file_at(path: &str) -> Result<PathBuf, ApplicationError> {
    let path = existing_local_path_at(path).await?;
    if !path.is_file() {
        return Err(ApplicationError::not_found(format!(
            "file {}",
            path.display()
        )));
    }
    Ok(path)
}

pub(crate) fn percent_decode_utf8(input: &str) -> Option<String> {
    if !input.contains('%') {
        return None;
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut changed = false;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            changed = true;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    if !changed {
        return None;
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn normalize_local_path_input(raw: &str) -> Result<PathBuf, ApplicationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ApplicationError::bad_request(
            "only absolute paths are accepted",
        ));
    }

    if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        if let Ok(parsed) = url::Url::parse(trimmed)
            && let Ok(file_path) = parsed.to_file_path()
        {
            return sanitize_absolute_path(file_path);
        }
        let after_scheme = trimmed.get(7..).unwrap_or_default();
        let stripped = after_scheme
            .strip_prefix("localhost")
            .unwrap_or(after_scheme);
        let decoded = percent_decode_utf8(stripped).unwrap_or_else(|| stripped.to_string());
        let normalized = strip_leading_slash_before_windows_drive(&decoded);
        return sanitize_absolute(normalized);
    }

    if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        let home =
            dirs::home_dir().ok_or_else(|| ApplicationError::internal("home directory missing"))?;
        let rest = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
            .unwrap_or("");
        let candidate = if rest.is_empty() {
            home
        } else {
            home.join(rest)
        };
        return sanitize_absolute_path(candidate);
    }

    sanitize_absolute(trimmed)
}

fn strip_leading_slash_before_windows_drive(path: &str) -> &str {
    let trimmed = path.trim_start_matches('/');
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
    {
        trimmed
    } else {
        path
    }
}

fn sanitize_absolute_path(path: PathBuf) -> Result<PathBuf, ApplicationError> {
    if !path.is_absolute() {
        return Err(ApplicationError::bad_request(
            "only absolute paths are accepted",
        ));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(ApplicationError::bad_request(
            "path traversal is not allowed",
        ));
    }
    Ok(path)
}

pub(crate) fn sanitize_absolute(path: &str) -> Result<PathBuf, ApplicationError> {
    sanitize_absolute_path(PathBuf::from(path))
}

fn unique_copy_path(source: &Path) -> Result<PathBuf, ApplicationError> {
    let parent = source
        .parent()
        .ok_or_else(|| ApplicationError::internal("cannot copy filesystem root"))?;
    let stem = source
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let ext = source
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    for index in 0..100 {
        let suffix = if index == 0 {
            "_copy".to_string()
        } else {
            format!("_copy_{}", index + 1)
        };
        let dest = parent.join(format!("{stem}{suffix}{ext}"));
        if !dest.exists() {
            return Ok(dest);
        }
    }
    Err(ApplicationError::conflict("too many copies exist"))
}

pub(super) async fn read_file_truncated_at_path(
    path: &Path,
    max_bytes: usize,
) -> Result<Value, ApplicationError> {
    use tokio::io::AsyncReadExt;

    let metadata = tokio::fs::metadata(path).await.map_err(internal_error)?;
    let total_len = metadata.len();
    let file = tokio::fs::File::open(path).await.map_err(internal_error)?;
    let limit = (max_bytes as u64).saturating_add(1);
    let mut bytes = Vec::with_capacity(limit.min(total_len).min(1024 * 1024) as usize);
    file.take(limit)
        .read_to_end(&mut bytes)
        .await
        .map_err(internal_error)?;
    let truncated = bytes.len() > max_bytes;
    let slice = if truncated {
        &bytes[..max_bytes]
    } else {
        &bytes
    };
    if slice.contains(&0) {
        return Err(ApplicationError::bad_request(
            "Binary files cannot be opened as text",
        ));
    }
    Ok(json!({
        "content": String::from_utf8_lossy(slice),
        "truncated": truncated,
        "byteLength": total_len.max(bytes.len() as u64),
    }))
}

fn is_symlink_or_dir_junction(metadata: &std::fs::Metadata) -> bool {
    let file_type = metadata.file_type();
    if file_type.is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if file_type.is_dir() && (metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0) {
            return true;
        }
    }
    false
}

pub(super) fn copy_dir(source: &Path, dest: &Path) -> Result<(), ApplicationError> {
    std::fs::create_dir_all(dest).map_err(internal_error)?;
    for entry in std::fs::read_dir(source).map_err(internal_error)? {
        let entry = entry.map_err(internal_error)?;
        let entry_path = entry.path();
        let metadata = std::fs::symlink_metadata(&entry_path).map_err(internal_error)?;
        if is_symlink_or_dir_junction(&metadata) {
            continue;
        }
        let to = dest.join(entry.file_name());
        let file_type = metadata.file_type();
        if file_type.is_dir() {
            copy_dir(&entry_path, &to)?;
        } else if file_type.is_file() {
            std::fs::copy(&entry_path, &to).map_err(internal_error)?;
        }
    }
    Ok(())
}

async fn trash_path(path: PathBuf) -> Result<(), ApplicationError> {
    let display = path.display().to_string();
    tokio::task::spawn_blocking(move || trash::delete(&path))
        .await
        .map_err(internal_error)?
        .map_err(|error| {
            ApplicationError::internal(format!("Failed to move to trash {display}: {error}"))
        })
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OptionalPathArgs {
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileTreeArgs {
    root_path: String,
    depth: Option<u32>,
}

fn decode_save_file_content(
    content: &str,
    encoding: Option<&str>,
) -> Result<Vec<u8>, ApplicationError> {
    match encoding {
        None | Some("utf8") => Ok(content.as_bytes().to_vec()),
        Some("base64") => base64::engine::general_purpose::STANDARD
            .decode(content)
            .map_err(|error| {
                ApplicationError::bad_request(format!("Invalid base64 content: {error}"))
            }),
        Some(other) => Err(ApplicationError::bad_request(format!(
            "Unsupported encoding: {other}"
        ))),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectoryChildrenArgs {
    root_path: String,
    relative_path: String,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadTruncatedArgs {
    path: String,
    max_bytes: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveFileArgs {
    path: String,
    content: String,
    #[serde(default)]
    encoding: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteSshHostFile {
    file_name: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteSshHostFilesArgs {
    files: Vec<WriteSshHostFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveArgs {
    path: String,
    new_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileAtHeadArgs {
    file_path: String,
    #[serde(default)]
    workspace_id: Option<Uuid>,
    #[serde(default)]
    repo_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextSearchArgs {
    root_path: String,
    options: TextSearchOptions,
}

#[cfg(test)]
mod save_file_encoding_tests {
    use base64::Engine as _;

    use super::decode_save_file_content;

    #[test]
    fn decodes_utf8_and_base64_and_rejects_invalid_inputs() {
        assert_eq!(
            decode_save_file_content("hello", None).unwrap(),
            b"hello".to_vec()
        );
        assert_eq!(
            decode_save_file_content("hello", Some("utf8")).unwrap(),
            b"hello".to_vec()
        );

        let raw_bytes = vec![0x89, b'P', b'N', b'G', 0x00, 0xFF];
        let encoded = base64::engine::general_purpose::STANDARD.encode(&raw_bytes);
        assert_eq!(
            decode_save_file_content(&encoded, Some("base64")).unwrap(),
            raw_bytes
        );

        let invalid_b64 = decode_save_file_content("!!!not-base64!!!", Some("base64")).unwrap_err();
        assert!(invalid_b64.to_string().contains("Invalid base64"));

        let unsupported = decode_save_file_content("hello", Some("latin1")).unwrap_err();
        assert!(unsupported.to_string().contains("Unsupported encoding"));
    }
}
