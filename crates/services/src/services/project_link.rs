use std::{
    collections::{HashMap, HashSet},
    fmt,
    path::{Path, PathBuf},
};

use db::models::{
    project::Project,
    project_link::{
        LinkedDirectoryAccessMode, ProjectLink, ProjectLinkInput, ProjectLinkView,
        SessionDirectorySource, SessionExtraDirectory, SessionExtraDirectoryView,
    },
    session::Session,
    workspace::Workspace,
};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use thiserror::Error;
use ts_rs::TS;
use utils::path::normalize_windows_extended_path_prefix;
use uuid::Uuid;

pub const MAX_PROJECT_LINKS: usize = 32;
pub const MAX_SESSION_EXTRA_DIRECTORIES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ProjectLinkValidationViolation {
    pub index: Option<usize>,
    pub field: String,
    pub code: String,
    pub message: String,
}

impl ProjectLinkValidationViolation {
    fn new(index: Option<usize>, field: &str, code: &str, message: impl Into<String>) -> Self {
        Self {
            index,
            field: field.to_string(),
            code: code.to_string(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ProjectLinkValidationViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.index {
            Some(i) => write!(f, "[{i}] {} ({}): {}", self.field, self.code, self.message),
            None => write!(f, "{} ({}): {}", self.field, self.code, self.message),
        }
    }
}

fn format_violations(violations: &[ProjectLinkValidationViolation]) -> String {
    violations
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

#[derive(Debug, Error)]
pub enum ProjectLinkServiceError {
    #[error("Project not found: {0}")]
    ProjectNotFound(Uuid),
    #[error("Session not found: {0}")]
    SessionNotFound(Uuid),
    #[error("Project link not found: {0}")]
    LinkNotFound(Uuid),
    #[error("Project link validation failed: {}", format_violations(.0))]
    ValidationFailed(Vec<ProjectLinkValidationViolation>),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Normalize a directory path string by trimming whitespace, stripping Windows
/// extended-length prefixes (`\\?\`, `\\?\UNC\`), and removing trailing path
/// separators while preserving filesystem roots (such as `/` or `C:\`).
pub fn normalize_directory_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stripped = normalize_windows_extended_path_prefix(PathBuf::from(trimmed));
    strip_trailing_separators(&stripped.to_string_lossy())
}

fn strip_trailing_separators(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return path.chars().next().map_or_else(String::new, String::from);
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() == 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && let Some(sep) = path.as_bytes().get(2).copied()
        && matches!(sep, b'/' | b'\\')
    {
        return format!("{trimmed}{}", sep as char);
    }
    trimmed.to_string()
}

/// Produce a comparison key for deduplicating directory paths.
/// Case-insensitive with normalized backslashes on Windows; exact on Unix.
pub fn path_dedup_key(path: &str) -> String {
    let normalized = normalize_directory_path(path);
    #[cfg(windows)]
    {
        normalized.replace('/', "\\").to_lowercase()
    }
    #[cfg(not(windows))]
    {
        normalized
    }
}

pub fn is_git_directory(path: &Path) -> bool {
    path.join(".git").exists()
}

pub fn display_name_for_path(path: &Path) -> String {
    path.file_name()
        .and_then(|name| {
            let text = name.to_string_lossy();
            (!text.is_empty()).then(|| text.into_owned())
        })
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn normalize_label(label: Option<&str>) -> Option<String> {
    label
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

struct ProjectIndex {
    by_id: HashMap<Uuid, Project>,
    visible_id_by_path_key: HashMap<String, Uuid>,
}

impl ProjectIndex {
    async fn load(pool: &SqlitePool) -> Result<Self, sqlx::Error> {
        let mut projects = Project::find_all_including_hidden(pool).await?;
        projects.sort_by(|a, b| {
            a.hidden
                .cmp(&b.hidden)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        let mut by_id = HashMap::with_capacity(projects.len());
        let mut visible_id_by_path_key = HashMap::new();
        for project in projects {
            if !project.hidden {
                let key = path_dedup_key(&project.root_path);
                if !key.is_empty() {
                    visible_id_by_path_key.entry(key).or_insert(project.id);
                }
            }
            by_id.insert(project.id, project);
        }
        Ok(Self {
            by_id,
            visible_id_by_path_key,
        })
    }
}

struct ResolvedTarget {
    target_project_id: Option<Uuid>,
    resolved_path: String,
    dedup_key: String,
    violation_field: &'static str,
}

impl ResolvedTarget {
    fn into_link_input(
        self,
        label: Option<String>,
        access_mode: LinkedDirectoryAccessMode,
    ) -> ProjectLinkInput {
        match self.target_project_id {
            Some(tid) => ProjectLinkInput {
                target_project_id: Some(tid),
                external_path: None,
                label,
                access_mode: Some(access_mode),
            },
            None => ProjectLinkInput {
                target_project_id: None,
                external_path: Some(self.resolved_path),
                label,
                access_mode: Some(access_mode),
            },
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ProjectLinkService;

impl ProjectLinkService {
    /// Exhaustively validates every item in `items` in a single pass, returning
    /// all violations at once instead of failing fast on the first error.
    /// External paths matching an existing visible `Project.root_path` are
    /// auto-normalized into `target_project_id` references.
    pub async fn validate_batch(
        pool: &SqlitePool,
        project_id: Uuid,
        items: &[ProjectLinkInput],
    ) -> Result<Vec<ProjectLinkInput>, ProjectLinkServiceError> {
        let owner = Project::find_by_id(pool, project_id)
            .await?
            .ok_or(ProjectLinkServiceError::ProjectNotFound(project_id))?;
        let index = ProjectIndex::load(pool).await?;

        let mut violations = Vec::new();
        if items.len() > MAX_PROJECT_LINKS {
            violations.push(ProjectLinkValidationViolation::new(
                None,
                "items",
                "limit_exceeded",
                format!(
                    "A project can have at most {MAX_PROJECT_LINKS} linked directories (got {})",
                    items.len()
                ),
            ));
        }

        let owner_path_key = path_dedup_key(&owner.root_path);
        let (mut seen_ids, mut seen_keys) = (HashSet::new(), HashSet::new());
        let mut normalized = Vec::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            if let Some(valid) = validate_single_item(
                owner.id,
                &owner_path_key,
                &index,
                item,
                Some(idx),
                &mut seen_ids,
                &mut seen_keys,
                &mut violations,
            ) {
                normalized.push(valid);
            }
        }

        if !violations.is_empty() {
            return Err(ProjectLinkServiceError::ValidationFailed(violations));
        }
        Ok(normalized)
    }

    pub async fn list_for_project(
        pool: &SqlitePool,
        project_id: Uuid,
    ) -> Result<Vec<ProjectLinkView>, ProjectLinkServiceError> {
        if Project::find_by_id(pool, project_id).await?.is_none() {
            return Err(ProjectLinkServiceError::ProjectNotFound(project_id));
        }
        let links = ProjectLink::find_by_project_id(pool, project_id).await?;
        if links.is_empty() {
            return Ok(Vec::new());
        }
        let index = ProjectIndex::load(pool).await?;
        Ok(links
            .iter()
            .map(|link| resolve_project_link_view(link, &index.by_id))
            .collect())
    }

    pub async fn add_link(
        pool: &SqlitePool,
        project_id: Uuid,
        input: ProjectLinkInput,
    ) -> Result<ProjectLinkView, ProjectLinkServiceError> {
        let owner = Project::find_by_id(pool, project_id)
            .await?
            .ok_or(ProjectLinkServiceError::ProjectNotFound(project_id))?;
        let existing = ProjectLink::find_by_project_id(pool, project_id).await?;
        let index = ProjectIndex::load(pool).await?;

        let mut violations = Vec::new();
        if existing.len() >= MAX_PROJECT_LINKS {
            violations.push(ProjectLinkValidationViolation::new(
                None,
                "items",
                "limit_exceeded",
                format!("A project can have at most {MAX_PROJECT_LINKS} linked directories"),
            ));
        }

        let (mut seen_ids, mut seen_keys) = (HashSet::new(), HashSet::new());
        seed_seen_from_links(&existing, &index.by_id, &mut seen_ids, &mut seen_keys);

        let owner_path_key = path_dedup_key(&owner.root_path);
        let validated = validate_single_item(
            owner.id,
            &owner_path_key,
            &index,
            &input,
            None,
            &mut seen_ids,
            &mut seen_keys,
            &mut violations,
        );
        if !violations.is_empty() {
            return Err(ProjectLinkServiceError::ValidationFailed(violations));
        }

        let normalized = validated.expect("validated item must exist when violations are empty");
        let next_order = existing
            .iter()
            .map(|l| l.sort_order)
            .max()
            .map_or(0, |m| m + 1);
        let created = ProjectLink::create(pool, project_id, &normalized, next_order).await?;
        Ok(resolve_project_link_view(&created, &index.by_id))
    }

    pub async fn remove_link(
        pool: &SqlitePool,
        project_id: Uuid,
        link_id: Uuid,
    ) -> Result<(), ProjectLinkServiceError> {
        if Project::find_by_id(pool, project_id).await?.is_none() {
            return Err(ProjectLinkServiceError::ProjectNotFound(project_id));
        }
        if ProjectLink::delete_for_project(pool, project_id, link_id).await? == 0 {
            return Err(ProjectLinkServiceError::LinkNotFound(link_id));
        }
        Ok(())
    }

    pub async fn set_links_batch(
        pool: &SqlitePool,
        project_id: Uuid,
        items: Vec<ProjectLinkInput>,
    ) -> Result<Vec<ProjectLinkView>, ProjectLinkServiceError> {
        let normalized = Self::validate_batch(pool, project_id, &items).await?;
        ProjectLink::replace_all_for_project(pool, project_id, &normalized).await?;
        Self::list_for_project(pool, project_id).await
    }

    pub async fn resolve_project_id_for_session(
        pool: &SqlitePool,
        session_id: Uuid,
    ) -> Result<Option<Uuid>, ProjectLinkServiceError> {
        let session = Session::find_by_id(pool, session_id)
            .await?
            .ok_or(ProjectLinkServiceError::SessionNotFound(session_id))?;
        Ok(Workspace::find_by_id(pool, session.workspace_id)
            .await?
            .map(|ws| ws.project_id))
    }

    pub async fn list_for_session(
        pool: &SqlitePool,
        session_id: Uuid,
    ) -> Result<Vec<SessionExtraDirectoryView>, ProjectLinkServiceError> {
        let project_id = Self::resolve_project_id_for_session(pool, session_id).await?;
        resolve_effective_session_extra_directories(pool, project_id, Some(session_id))
            .await
            .map_err(ProjectLinkServiceError::Database)
    }

    pub async fn add_session_extra_directory(
        pool: &SqlitePool,
        session_id: Uuid,
        target_project_id: Option<Uuid>,
        path: Option<String>,
        label: Option<String>,
        access_mode: Option<LinkedDirectoryAccessMode>,
        persist_to_project: bool,
    ) -> Result<Vec<SessionExtraDirectoryView>, ProjectLinkServiceError> {
        let owner_project_id = Self::resolve_project_id_for_session(pool, session_id).await?;
        let index = ProjectIndex::load(pool).await?;
        let owner_path_key = owner_project_id
            .and_then(|pid| index.by_id.get(&pid))
            .map(|p| path_dedup_key(&p.root_path));

        let mut violations = Vec::new();
        let resolved = resolve_validated_target(
            owner_project_id,
            owner_path_key.as_deref(),
            &index,
            target_project_id,
            path.as_deref(),
            "path",
            None,
            &mut violations,
        );
        if !violations.is_empty() {
            return Err(ProjectLinkServiceError::ValidationFailed(violations));
        }

        let target = resolved.expect("resolved target must exist when violations are empty");
        let normalized_label = normalize_label(label.as_deref());
        let effective_mode = access_mode.unwrap_or_default();
        let current_effective =
            resolve_effective_session_extra_directories(pool, owner_project_id, Some(session_id))
                .await?;
        let already_effective = current_effective
            .iter()
            .any(|e| path_dedup_key(&e.path) == target.dedup_key);

        if persist_to_project && let Some(project_id) = owner_project_id {
            let existing = ProjectLink::find_by_project_id(pool, project_id).await?;
            let (mut existing_ids, mut existing_keys) = (HashSet::new(), HashSet::new());
            seed_seen_from_links(
                &existing,
                &index.by_id,
                &mut existing_ids,
                &mut existing_keys,
            );

            let already_linked = target
                .target_project_id
                .is_some_and(|tid| existing_ids.contains(&tid))
                || (!target.dedup_key.is_empty() && existing_keys.contains(&target.dedup_key));

            let persisted_dedup_key = target.dedup_key.clone();
            if !already_linked {
                let mut cap_violations = Vec::new();
                if existing.len() >= MAX_PROJECT_LINKS {
                    cap_violations.push(ProjectLinkValidationViolation::new(
                        None,
                        "items",
                        "limit_exceeded",
                        format!(
                            "A project can have at most {MAX_PROJECT_LINKS} linked directories"
                        ),
                    ));
                }
                if !already_effective && current_effective.len() >= MAX_SESSION_EXTRA_DIRECTORIES {
                    cap_violations.push(ProjectLinkValidationViolation::new(
                        None,
                        "path",
                        "limit_exceeded",
                        format!("A session can have at most {MAX_SESSION_EXTRA_DIRECTORIES} extra directories"),
                    ));
                }
                if !cap_violations.is_empty() {
                    return Err(ProjectLinkServiceError::ValidationFailed(cap_violations));
                }
                let next_order = existing
                    .iter()
                    .map(|l| l.sort_order)
                    .max()
                    .map_or(0, |m| m + 1);
                let link_input = target.into_link_input(normalized_label, effective_mode);
                ProjectLink::create(pool, project_id, &link_input, next_order).await?;
            }
            if !persisted_dedup_key.is_empty() {
                let overrides = SessionExtraDirectory::find_by_session_id(pool, session_id).await?;
                for entry in overrides {
                    let entry_view = resolve_session_override_view(&entry, &index.by_id);
                    if path_dedup_key(&entry.path) == persisted_dedup_key
                        || path_dedup_key(&entry_view.path) == persisted_dedup_key
                    {
                        SessionExtraDirectory::delete_for_session(pool, session_id, entry.id)
                            .await?;
                    }
                }
            }
        } else if !already_effective {
            if current_effective.len() >= MAX_SESSION_EXTRA_DIRECTORIES {
                return Err(ProjectLinkServiceError::ValidationFailed(vec![
                    ProjectLinkValidationViolation::new(
                        None,
                        "path",
                        "limit_exceeded",
                        format!(
                            "A session can have at most {MAX_SESSION_EXTRA_DIRECTORIES} extra directories"
                        ),
                    ),
                ]));
            }
            SessionExtraDirectory::create_or_get(
                pool,
                session_id,
                target.target_project_id,
                &target.resolved_path,
                normalized_label.as_deref(),
                effective_mode,
            )
            .await?;
        }

        Self::list_for_session(pool, session_id).await
    }

    pub async fn remove_session_extra_directory(
        pool: &SqlitePool,
        session_id: Uuid,
        entry_id: Uuid,
    ) -> Result<Vec<SessionExtraDirectoryView>, ProjectLinkServiceError> {
        let _ = Self::resolve_project_id_for_session(pool, session_id).await?;
        if SessionExtraDirectory::delete_for_session(pool, session_id, entry_id).await? == 0 {
            return Err(ProjectLinkServiceError::LinkNotFound(entry_id));
        }
        Self::list_for_session(pool, session_id).await
    }

    pub async fn resolve_effective_session_extra_directories(
        pool: &SqlitePool,
        project_id: Option<Uuid>,
        session_id: Option<Uuid>,
    ) -> Result<Vec<SessionExtraDirectoryView>, sqlx::Error> {
        resolve_effective_session_extra_directories(pool, project_id, session_id).await
    }
}

/// Lightweight helper for resolving all active linked directories (persistent
/// project links merged with session-scoped overrides, deduplicated and capped
/// to `MAX_SESSION_EXTRA_DIRECTORIES`) for any session/project pair.
pub async fn resolve_effective_session_extra_directories(
    pool: &SqlitePool,
    project_id: Option<Uuid>,
    session_id: Option<Uuid>,
) -> Result<Vec<SessionExtraDirectoryView>, sqlx::Error> {
    let project_links = match project_id {
        Some(pid) => ProjectLink::find_by_project_id(pool, pid).await?,
        None => Vec::new(),
    };
    let session_overrides = match session_id {
        Some(sid) => SessionExtraDirectory::find_by_session_id(pool, sid).await?,
        None => Vec::new(),
    };
    if project_links.is_empty() && session_overrides.is_empty() {
        return Ok(Vec::new());
    }

    let index = ProjectIndex::load(pool).await?;
    let effective_session_id = session_id.unwrap_or(Uuid::nil());

    // 1. Resolve and deduplicate persistent project links, recording key -> index
    //    so any overlapping session override preserves `ProjectLink` source metadata.
    let mut project_views = Vec::with_capacity(project_links.len());
    let mut project_index_by_key = HashMap::with_capacity(project_links.len());
    for link in &project_links {
        let v = resolve_project_link_view(link, &index.by_id);
        let key = path_dedup_key(&v.resolved_path);
        if !key.is_empty() && project_index_by_key.contains_key(&key) {
            continue;
        }
        let idx = project_views.len();
        if !key.is_empty() {
            project_index_by_key.insert(key, idx);
        }
        project_views.push(SessionExtraDirectoryView {
            id: v.id,
            session_id: effective_session_id,
            target_project_id: v.target_project_id,
            path: v.resolved_path,
            display_name: v.display_name,
            is_git: v.is_git,
            path_exists: v.path_exists,
            access_mode: v.access_mode,
            source: SessionDirectorySource::ProjectLink,
        });
    }

    // 2. Prioritize session overrides ahead of project links when truncating at
    //    `MAX_SESSION_EXTRA_DIRECTORIES` (Spec §5.4). If an override matches a
    //    project link path, retain the `ProjectLink` view and protect it from truncation.
    let mut prioritized_project_indices = HashSet::new();
    let mut kept_overrides = Vec::new();
    let mut seen_override_keys = HashSet::new();
    let mut selected_count = 0usize;

    for entry in &session_overrides {
        if selected_count >= MAX_SESSION_EXTRA_DIRECTORIES {
            break;
        }
        let v = resolve_session_override_view(entry, &index.by_id);
        let key = path_dedup_key(&v.path);
        if !key.is_empty() && !seen_override_keys.insert(key.clone()) {
            continue;
        }
        if !key.is_empty()
            && let Some(&project_idx) = project_index_by_key.get(&key)
        {
            if prioritized_project_indices.insert(project_idx) {
                selected_count += 1;
            }
            continue;
        }
        kept_overrides.push(v);
        selected_count += 1;
    }

    // 3. Fill remaining slots with non-overlapping project links in persisted sort order,
    //    emitting project links followed by session overrides.
    let mut remaining_project_slots = MAX_SESSION_EXTRA_DIRECTORIES.saturating_sub(selected_count);
    let mut views = Vec::with_capacity(
        (project_views.len() + kept_overrides.len()).min(MAX_SESSION_EXTRA_DIRECTORIES),
    );
    for (idx, view) in project_views.into_iter().enumerate() {
        if prioritized_project_indices.contains(&idx) {
            views.push(view);
        } else if remaining_project_slots > 0 {
            remaining_project_slots -= 1;
            views.push(view);
        }
    }
    views.extend(kept_overrides);

    Ok(views)
}

#[allow(clippy::too_many_arguments)]
fn validate_single_item(
    owner_project_id: Uuid,
    owner_path_key: &str,
    index: &ProjectIndex,
    item: &ProjectLinkInput,
    item_index: Option<usize>,
    seen_ids: &mut HashSet<Uuid>,
    seen_keys: &mut HashSet<String>,
    violations: &mut Vec<ProjectLinkValidationViolation>,
) -> Option<ProjectLinkInput> {
    let target = resolve_validated_target(
        Some(owner_project_id),
        Some(owner_path_key),
        index,
        item.target_project_id,
        item.external_path.as_deref(),
        "external_path",
        item_index,
        violations,
    )?;

    let id_ok = target
        .target_project_id
        .is_none_or(|tid| seen_ids.insert(tid));
    let key_ok = target.dedup_key.is_empty() || seen_keys.insert(target.dedup_key.clone());
    if !id_ok || !key_ok {
        violations.push(ProjectLinkValidationViolation::new(
            item_index,
            target.violation_field,
            "duplicate_link",
            format!("Duplicate linked directory: {}", target.resolved_path),
        ));
        return None;
    }

    Some(target.into_link_input(
        normalize_label(item.label.as_deref()),
        item.access_mode.unwrap_or_default(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn resolve_validated_target(
    owner_project_id: Option<Uuid>,
    owner_path_key: Option<&str>,
    index: &ProjectIndex,
    target_project_id: Option<Uuid>,
    raw_path: Option<&str>,
    path_field: &'static str,
    item_index: Option<usize>,
    violations: &mut Vec<ProjectLinkValidationViolation>,
) -> Option<ResolvedTarget> {
    let matches_owner_path = |key: &str| {
        owner_path_key.is_some_and(|owner_key| !owner_key.is_empty() && owner_key == key)
    };

    match (target_project_id, raw_path) {
        (Some(_), Some(_)) => {
            violations.push(ProjectLinkValidationViolation::new(
                item_index,
                "target_project_id",
                "ambiguous_target",
                format!("Specify either target_project_id or {path_field}, not both"),
            ));
            None
        }
        (None, None) => {
            violations.push(ProjectLinkValidationViolation::new(
                item_index,
                "target_project_id",
                "missing_target",
                format!("Either target_project_id or {path_field} is required"),
            ));
            None
        }
        (Some(target_id), None) => {
            if owner_project_id == Some(target_id) {
                violations.push(ProjectLinkValidationViolation::new(
                    item_index,
                    "target_project_id",
                    "self_link",
                    "A project cannot be linked to itself",
                ));
                return None;
            }
            let Some(project) = index.by_id.get(&target_id) else {
                violations.push(ProjectLinkValidationViolation::new(
                    item_index,
                    "target_project_id",
                    "target_project_not_found",
                    format!("Target project not found: {target_id}"),
                ));
                return None;
            };
            if project.hidden {
                violations.push(ProjectLinkValidationViolation::new(
                    item_index,
                    "target_project_id",
                    "target_project_hidden",
                    format!("Target project is hidden: {target_id}"),
                ));
                return None;
            }
            let resolved_path = normalize_directory_path(&project.root_path);
            let dedup_key = path_dedup_key(&resolved_path);
            if matches_owner_path(&dedup_key) {
                violations.push(ProjectLinkValidationViolation::new(
                    item_index,
                    "target_project_id",
                    "self_path",
                    "Linked project shares the same root path as the current project",
                ));
                return None;
            }
            Some(ResolvedTarget {
                target_project_id: Some(target_id),
                resolved_path,
                dedup_key,
                violation_field: "target_project_id",
            })
        }
        (None, Some(raw)) => {
            let normalized = normalize_directory_path(raw);
            if normalized.is_empty() {
                violations.push(ProjectLinkValidationViolation::new(
                    item_index,
                    path_field,
                    "invalid_path",
                    "Directory path cannot be empty",
                ));
                return None;
            }
            let path_ref = Path::new(&normalized);
            if !path_ref.is_absolute() {
                violations.push(ProjectLinkValidationViolation::new(
                    item_index,
                    path_field,
                    "invalid_path",
                    format!("Directory path must be absolute: {normalized}"),
                ));
                return None;
            }
            let dedup_key = path_dedup_key(&normalized);
            if matches_owner_path(&dedup_key) {
                violations.push(ProjectLinkValidationViolation::new(
                    item_index,
                    path_field,
                    "self_path",
                    "Cannot link the current project's own root directory",
                ));
                return None;
            }
            if !path_ref.exists() {
                violations.push(ProjectLinkValidationViolation::new(
                    item_index,
                    path_field,
                    "path_not_found",
                    format!("Directory does not exist: {normalized}"),
                ));
                return None;
            }
            if !path_ref.is_dir() {
                violations.push(ProjectLinkValidationViolation::new(
                    item_index,
                    path_field,
                    "not_a_directory",
                    format!("Path is not a directory: {normalized}"),
                ));
                return None;
            }

            // Auto-normalize external paths matching an existing project into a target_project_id link.
            if let Some(&matched_id) = index.visible_id_by_path_key.get(&dedup_key) {
                if owner_project_id == Some(matched_id) {
                    violations.push(ProjectLinkValidationViolation::new(
                        item_index,
                        path_field,
                        "self_path",
                        "Cannot link the current project's own root directory",
                    ));
                    return None;
                }
                let matched_path = index
                    .by_id
                    .get(&matched_id)
                    .map(|p| normalize_directory_path(&p.root_path))
                    .unwrap_or(normalized);
                return Some(ResolvedTarget {
                    target_project_id: Some(matched_id),
                    resolved_path: matched_path,
                    dedup_key,
                    violation_field: path_field,
                });
            }

            Some(ResolvedTarget {
                target_project_id: None,
                resolved_path: normalized,
                dedup_key,
                violation_field: path_field,
            })
        }
    }
}

fn seed_seen_from_links(
    links: &[ProjectLink],
    projects_by_id: &HashMap<Uuid, Project>,
    seen_ids: &mut HashSet<Uuid>,
    seen_keys: &mut HashSet<String>,
) {
    for link in links {
        if let Some(target_id) = link.target_project_id {
            seen_ids.insert(target_id);
            if let Some(p) = projects_by_id.get(&target_id) {
                let key = path_dedup_key(&p.root_path);
                if !key.is_empty() {
                    seen_keys.insert(key);
                }
            }
        } else if let Some(ext) = link.external_path.as_deref() {
            let key = path_dedup_key(ext);
            if !key.is_empty() {
                seen_keys.insert(key);
            }
        }
    }
}

fn resolve_path_metadata(resolved_path: &str) -> (bool, bool) {
    let path_ref = Path::new(resolved_path);
    let exists = !resolved_path.is_empty() && path_ref.is_dir();
    (exists, exists && is_git_directory(path_ref))
}

fn resolve_project_link_view(
    link: &ProjectLink,
    projects_by_id: &HashMap<Uuid, Project>,
) -> ProjectLinkView {
    let (resolved_path, default_name) = if let Some(target_id) = link.target_project_id {
        match projects_by_id.get(&target_id) {
            Some(p) => (normalize_directory_path(&p.root_path), p.name.clone()),
            None => (String::new(), target_id.to_string()),
        }
    } else if let Some(ext) = link.external_path.as_deref() {
        let normalized = normalize_directory_path(ext);
        let name = display_name_for_path(Path::new(&normalized));
        (normalized, name)
    } else {
        (String::new(), link.id.to_string())
    };
    let (path_exists, is_git) = resolve_path_metadata(&resolved_path);
    ProjectLinkView {
        id: link.id,
        project_id: link.project_id,
        target_project_id: link.target_project_id,
        resolved_path,
        display_name: normalize_label(link.label.as_deref()).unwrap_or(default_name),
        is_git,
        path_exists,
        access_mode: link.access_mode,
        sort_order: link.sort_order,
    }
}

fn resolve_session_override_view(
    entry: &SessionExtraDirectory,
    projects_by_id: &HashMap<Uuid, Project>,
) -> SessionExtraDirectoryView {
    let (resolved_path, default_name) = if let Some(tid) = entry.target_project_id
        && let Some(p) = projects_by_id.get(&tid)
    {
        (normalize_directory_path(&p.root_path), p.name.clone())
    } else {
        let normalized = normalize_directory_path(&entry.path);
        let name = display_name_for_path(Path::new(&normalized));
        (normalized, name)
    };
    let (path_exists, is_git) = resolve_path_metadata(&resolved_path);
    SessionExtraDirectoryView {
        id: entry.id,
        session_id: entry.session_id,
        target_project_id: entry.target_project_id,
        path: resolved_path,
        display_name: normalize_label(entry.label.as_deref()).unwrap_or(default_name),
        is_git,
        path_exists,
        access_mode: entry.access_mode,
        source: SessionDirectorySource::SessionOverride,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use db::DBService;
    use tempfile::TempDir;

    use super::*;

    fn target_input(id: Uuid) -> ProjectLinkInput {
        ProjectLinkInput {
            target_project_id: Some(id),
            ..Default::default()
        }
    }

    fn path_input(path: impl Into<String>) -> ProjectLinkInput {
        ProjectLinkInput {
            external_path: Some(path.into()),
            ..Default::default()
        }
    }

    async fn setup_test_db() -> DBService {
        let db = DBService::new_in_memory_for_tests().await.expect("test db");
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&db.pool)
            .await
            .expect("fk on");
        db
    }

    async fn insert_project(pool: &SqlitePool, name: &str, root_path: &Path) -> Uuid {
        let id = Uuid::new_v4();
        let path_str = normalize_directory_path(&root_path.to_string_lossy());
        sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, ?, ?, 0)")
            .bind(id)
            .bind(name)
            .bind(path_str)
            .execute(pool)
            .await
            .expect("insert project");
        id
    }

    async fn insert_session(pool: &SqlitePool, project_id: Uuid) -> Uuid {
        let (task_id, workspace_id, session_id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'test task')")
            .bind(task_id)
            .bind(project_id)
            .execute(pool)
            .await
            .expect("insert task");
        sqlx::query(
            "INSERT INTO workspaces (id, task_id, project_id, branch) VALUES (?, ?, ?, 'main')",
        )
        .bind(workspace_id)
        .bind(task_id)
        .bind(project_id)
        .execute(pool)
        .await
        .expect("insert workspace");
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
    fn path_normalization_and_helpers_handle_roots_and_extended_prefixes() {
        assert_eq!(normalize_directory_path("   "), "");
        assert_eq!(normalize_directory_path("/"), "/");
        assert_eq!(normalize_directory_path("///"), "/");
        assert_eq!(normalize_directory_path("  /tmp/demo/// "), "/tmp/demo");
        assert_eq!(
            normalize_directory_path(r"\\?\C:\Users\dev\repo\"),
            r"C:\Users\dev\repo"
        );
        assert_eq!(normalize_directory_path(r"\\?\C:\"), r"C:\");
        assert_eq!(normalize_directory_path(r"C:\\\"), r"C:\");
        assert_eq!(normalize_directory_path(r"C:/"), r"C:/");
        assert_eq!(
            normalize_directory_path(r"\\?\UNC\server\share\dir\"),
            r"\\server\share\dir"
        );

        #[cfg(windows)]
        {
            assert_eq!(
                path_dedup_key(r"\\?\C:\Users\Dev\Repo\"),
                path_dedup_key("c:/users/dev/repo")
            );
            assert_eq!(path_dedup_key(r"C:\"), path_dedup_key("c:/"));
        }
        #[cfg(not(windows))]
        {
            assert_eq!(path_dedup_key("/tmp/Repo/"), "/tmp/Repo");
            assert_ne!(path_dedup_key("/tmp/Repo"), path_dedup_key("/tmp/repo"));
        }

        assert_eq!(
            display_name_for_path(Path::new("/a/b/my-folder")),
            "my-folder"
        );
        assert_eq!(display_name_for_path(Path::new("/")), "/");
    }

    #[tokio::test]
    async fn validate_batch_is_exhaustive_non_fail_fast() {
        let db = setup_test_db().await;
        let tmp = TempDir::new().expect("tempdir");
        let (owner_dir, valid_dir, regular_file, missing_dir) = (
            tmp.path().join("owner"),
            tmp.path().join("external"),
            tmp.path().join("notes.txt"),
            tmp.path().join("does-not-exist"),
        );
        fs::create_dir_all(&owner_dir).unwrap();
        fs::create_dir_all(&valid_dir).unwrap();
        fs::write(&regular_file, "hello").unwrap();

        let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;
        let unknown_id = Uuid::new_v4();
        let valid_str = valid_dir.to_string_lossy().into_owned();

        let items = vec![
            target_input(owner_id),
            path_input(missing_dir.to_string_lossy()),
            path_input(valid_str.clone()),
            path_input(format!("{valid_str}/")),
            path_input("relative/folder"),
            ProjectLinkInput {
                target_project_id: Some(unknown_id),
                external_path: Some(valid_str),
                ..Default::default()
            },
            ProjectLinkInput::default(),
            target_input(unknown_id),
            path_input(regular_file.to_string_lossy()),
            path_input(owner_dir.to_string_lossy()),
        ];

        let err = ProjectLinkService::validate_batch(&db.pool, owner_id, &items)
            .await
            .expect_err("batch must collect all violations");
        let ProjectLinkServiceError::ValidationFailed(violations) = err else {
            panic!("expected ValidationFailed, got {err:?}");
        };
        let summary: Vec<(Option<usize>, &str)> = violations
            .iter()
            .map(|v| (v.index, v.code.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![
                (Some(0), "self_link"),
                (Some(1), "path_not_found"),
                (Some(3), "duplicate_link"),
                (Some(4), "invalid_path"),
                (Some(5), "ambiguous_target"),
                (Some(6), "missing_target"),
                (Some(7), "target_project_not_found"),
                (Some(8), "not_a_directory"),
                (Some(9), "self_path"),
            ]
        );
    }

    #[tokio::test]
    async fn external_path_auto_normalizes_to_existing_project_and_catches_cross_duplicates() {
        let db = setup_test_db().await;
        let tmp = TempDir::new().expect("tempdir");
        let (frontend_dir, backend_dir) = (tmp.path().join("frontend"), tmp.path().join("backend"));
        fs::create_dir_all(&frontend_dir).unwrap();
        fs::create_dir_all(backend_dir.join(".git")).unwrap();

        let frontend_id = insert_project(&db.pool, "frontend", &frontend_dir).await;
        let backend_id = insert_project(&db.pool, "backend", &backend_dir).await;
        let backend_with_trailing = format!("{}/", backend_dir.to_string_lossy());

        let normalized = ProjectLinkService::validate_batch(
            &db.pool,
            frontend_id,
            &[ProjectLinkInput {
                target_project_id: None,
                external_path: Some(backend_with_trailing.clone()),
                label: Some("  Backend API  ".to_string()),
                access_mode: Some(LinkedDirectoryAccessMode::ReadOnly),
            }],
        )
        .await
        .expect("external path matching project should auto-normalize");
        assert_eq!(normalized[0].target_project_id, Some(backend_id));
        assert_eq!(normalized[0].external_path, None);
        assert_eq!(normalized[0].label.as_deref(), Some("Backend API"));
        assert_eq!(
            normalized[0].access_mode,
            Some(LinkedDirectoryAccessMode::ReadOnly)
        );

        let dup_err = ProjectLinkService::validate_batch(
            &db.pool,
            frontend_id,
            &[target_input(backend_id), path_input(backend_with_trailing)],
        )
        .await
        .expect_err("duplicate after auto-normalization must fail");
        let ProjectLinkServiceError::ValidationFailed(violations) = dup_err else {
            panic!("expected ValidationFailed");
        };
        assert_eq!(violations.len(), 1);
        assert_eq!(
            (violations[0].index, violations[0].code.as_str()),
            (Some(1), "duplicate_link")
        );

        let views = ProjectLinkService::set_links_batch(&db.pool, frontend_id, normalized)
            .await
            .expect("set_links_batch");
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].target_project_id, Some(backend_id));
        assert_eq!(views[0].display_name, "Backend API");
        assert!(views[0].path_exists && views[0].is_git);
    }

    #[tokio::test]
    async fn missing_directory_on_disk_does_not_fail_list_methods() {
        let db = setup_test_db().await;
        let tmp = TempDir::new().expect("tempdir");
        let (main_dir, ephemeral_dir, session_dir) = (
            tmp.path().join("main"),
            tmp.path().join("ephemeral"),
            tmp.path().join("session-temp"),
        );
        for d in [&main_dir, &ephemeral_dir, &session_dir] {
            fs::create_dir_all(d).unwrap();
        }
        let main_id = insert_project(&db.pool, "main", &main_dir).await;
        let session_id = insert_session(&db.pool, main_id).await;

        ProjectLinkService::add_link(
            &db.pool,
            main_id,
            path_input(ephemeral_dir.to_string_lossy()),
        )
        .await
        .expect("add external link");
        ProjectLinkService::add_session_extra_directory(
            &db.pool,
            session_id,
            None,
            Some(session_dir.to_string_lossy().into_owned()),
            None,
            None,
            false,
        )
        .await
        .expect("add session extra dir");

        fs::remove_dir_all(&ephemeral_dir).unwrap();
        fs::remove_dir_all(&session_dir).unwrap();

        let project_views = ProjectLinkService::list_for_project(&db.pool, main_id)
            .await
            .expect("list_for_project must not fail for deleted dir");
        assert_eq!(project_views.len(), 1);
        assert!(!project_views[0].path_exists && !project_views[0].is_git);

        let session_views = ProjectLinkService::list_for_session(&db.pool, session_id)
            .await
            .expect("list_for_session must not fail for deleted dir");
        assert_eq!(session_views.len(), 2);
        assert!(session_views.iter().all(|v| !v.path_exists && !v.is_git));
    }

    #[tokio::test]
    async fn session_extra_directories_lifecycle_persist_dedup_and_remove() {
        let db = setup_test_db().await;
        let tmp = TempDir::new().expect("tempdir");
        let (main_dir, peer_dir, scratch_dir) = (
            tmp.path().join("main"),
            tmp.path().join("peer"),
            tmp.path().join("scratch"),
        );
        fs::create_dir_all(&main_dir).unwrap();
        fs::create_dir_all(peer_dir.join(".git")).unwrap();
        fs::create_dir_all(&scratch_dir).unwrap();

        let main_id = insert_project(&db.pool, "main", &main_dir).await;
        let peer_id = insert_project(&db.pool, "peer", &peer_dir).await;
        let session_id = insert_session(&db.pool, main_id).await;

        let after_session = ProjectLinkService::add_session_extra_directory(
            &db.pool,
            session_id,
            None,
            Some(scratch_dir.to_string_lossy().into_owned()),
            Some("Scratch".to_string()),
            Some(LinkedDirectoryAccessMode::ReadOnly),
            false,
        )
        .await
        .expect("add session-only dir");
        assert_eq!(after_session.len(), 1);
        assert_eq!(
            after_session[0].source,
            SessionDirectorySource::SessionOverride
        );
        assert_eq!(after_session[0].display_name, "Scratch");
        assert_eq!(
            after_session[0].access_mode,
            LinkedDirectoryAccessMode::ReadOnly
        );
        assert!(
            ProjectLinkService::list_for_project(&db.pool, main_id)
                .await
                .unwrap()
                .is_empty()
        );

        let scratch_entry_id = after_session[0].id;
        let after_persist = ProjectLinkService::add_session_extra_directory(
            &db.pool,
            session_id,
            None,
            Some(peer_dir.to_string_lossy().into_owned()),
            None,
            None,
            true,
        )
        .await
        .expect("add persisted dir");
        assert_eq!(after_persist.len(), 2);
        assert_eq!(after_persist[0].source, SessionDirectorySource::ProjectLink);
        assert_eq!(after_persist[0].target_project_id, Some(peer_id));
        assert!(after_persist[0].is_git);
        assert_eq!(after_persist[1].id, scratch_entry_id);

        let after_dup = ProjectLinkService::add_session_extra_directory(
            &db.pool,
            session_id,
            Some(peer_id),
            None,
            None,
            None,
            true,
        )
        .await
        .expect("idempotent re-persist");
        assert_eq!(after_dup.len(), 2);

        SessionExtraDirectory::create_or_get(
            &db.pool,
            session_id,
            Some(peer_id),
            &normalize_directory_path(&peer_dir.to_string_lossy()),
            None,
            LinkedDirectoryAccessMode::ReadWrite,
        )
        .await
        .expect("insert overlapping override");
        let deduped = ProjectLinkService::list_for_session(&db.pool, session_id)
            .await
            .unwrap();
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].source, SessionDirectorySource::ProjectLink);

        let after_remove = ProjectLinkService::remove_session_extra_directory(
            &db.pool,
            session_id,
            scratch_entry_id,
        )
        .await
        .expect("remove session override");
        assert_eq!(after_remove.len(), 1);
        assert_eq!(after_remove[0].target_project_id, Some(peer_id));

        let helper_views =
            resolve_effective_session_extra_directories(&db.pool, Some(main_id), Some(session_id))
                .await
                .expect("helper views");
        assert_eq!(helper_views, after_remove);
    }

    #[tokio::test]
    async fn enforces_max_project_links_limit() {
        let db = setup_test_db().await;
        let tmp = TempDir::new().expect("tempdir");
        let owner_dir = tmp.path().join("owner");
        fs::create_dir_all(&owner_dir).unwrap();
        let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;

        let over_limit_items: Vec<ProjectLinkInput> = (0..=MAX_PROJECT_LINKS)
            .map(|i| {
                let dir = tmp.path().join(format!("link-{i:02}"));
                fs::create_dir_all(&dir).unwrap();
                path_input(dir.to_string_lossy())
            })
            .collect();

        let err = ProjectLinkService::validate_batch(&db.pool, owner_id, &over_limit_items)
            .await
            .expect_err("33 links must exceed MAX_PROJECT_LINKS");
        let ProjectLinkServiceError::ValidationFailed(violations) = err else {
            panic!("expected ValidationFailed");
        };
        assert!(violations.iter().any(|v| v.code == "limit_exceeded"));

        let saved = ProjectLinkService::set_links_batch(
            &db.pool,
            owner_id,
            over_limit_items[..MAX_PROJECT_LINKS].to_vec(),
        )
        .await
        .expect("32 links must succeed");
        assert_eq!(saved.len(), MAX_PROJECT_LINKS);

        let add_err = ProjectLinkService::add_link(
            &db.pool,
            owner_id,
            over_limit_items[MAX_PROJECT_LINKS].clone(),
        )
        .await
        .expect_err("33rd link via add_link must fail");
        let ProjectLinkServiceError::ValidationFailed(add_violations) = add_err else {
            panic!("expected ValidationFailed");
        };
        assert!(add_violations.iter().any(|v| v.code == "limit_exceeded"));

        ProjectLinkService::remove_link(&db.pool, owner_id, saved[0].id)
            .await
            .expect("remove first link");
        let added = ProjectLinkService::add_link(
            &db.pool,
            owner_id,
            over_limit_items[MAX_PROJECT_LINKS].clone(),
        )
        .await
        .expect("adding after removal should succeed");
        assert_eq!(added.display_name, format!("link-{MAX_PROJECT_LINKS:02}"));
    }

    #[tokio::test]
    async fn workspaceless_session_resolves_none_and_falls_back_to_session_override() {
        let db = DBService::new_in_memory_for_tests().await.expect("test db");
        let tmp = TempDir::new().expect("tempdir");
        let extra_dir = tmp.path().join("extra");
        fs::create_dir_all(&extra_dir).unwrap();

        let (session_id, missing_ws_id) = (Uuid::new_v4(), Uuid::new_v4());
        sqlx::query("INSERT INTO sessions (id, workspace_id) VALUES (?, ?)")
            .bind(session_id)
            .bind(missing_ws_id)
            .execute(&db.pool)
            .await
            .expect("insert detached session");

        assert_eq!(
            ProjectLinkService::resolve_project_id_for_session(&db.pool, session_id)
                .await
                .unwrap(),
            None
        );

        let views = ProjectLinkService::add_session_extra_directory(
            &db.pool,
            session_id,
            None,
            Some(extra_dir.to_string_lossy().into_owned()),
            None,
            None,
            true,
        )
        .await
        .expect("persist_to_project on workspaceless session falls back to session override");
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].source, SessionDirectorySource::SessionOverride);
    }

    #[tokio::test]
    async fn persisting_session_override_deletes_matching_override_preventing_zombie() {
        let db = setup_test_db().await;
        let tmp = TempDir::new().expect("tempdir");
        let (main_dir, extra_dir) = (tmp.path().join("main"), tmp.path().join("extra"));
        fs::create_dir_all(&main_dir).unwrap();
        fs::create_dir_all(&extra_dir).unwrap();

        let main_id = insert_project(&db.pool, "main", &main_dir).await;
        let session_id = insert_session(&db.pool, main_id).await;
        let extra_path = extra_dir.to_string_lossy().into_owned();

        // 1. Add as session-scoped override first.
        let after_override = ProjectLinkService::add_session_extra_directory(
            &db.pool,
            session_id,
            None,
            Some(extra_path.clone()),
            Some("Extra".to_string()),
            None,
            false,
        )
        .await
        .expect("add session override");
        assert_eq!(after_override.len(), 1);
        assert_eq!(
            after_override[0].source,
            SessionDirectorySource::SessionOverride
        );
        assert_eq!(
            SessionExtraDirectory::find_by_session_id(&db.pool, session_id)
                .await
                .unwrap()
                .len(),
            1
        );

        // 2. Promote the same path (with trailing slash) to a persistent project link.
        let after_persist = ProjectLinkService::add_session_extra_directory(
            &db.pool,
            session_id,
            None,
            Some(format!("{extra_path}/")),
            Some("Extra".to_string()),
            None,
            true,
        )
        .await
        .expect("persist override to project");
        assert_eq!(after_persist.len(), 1);
        assert_eq!(after_persist[0].source, SessionDirectorySource::ProjectLink);
        assert!(
            SessionExtraDirectory::find_by_session_id(&db.pool, session_id)
                .await
                .unwrap()
                .is_empty(),
            "persisting to project_links must delete the matching session_extra_directories row"
        );

        // 3. Removing the project link later must NOT resurrect the deleted override.
        let project_links = ProjectLinkService::list_for_project(&db.pool, main_id)
            .await
            .unwrap();
        assert_eq!(project_links.len(), 1);
        ProjectLinkService::remove_link(&db.pool, main_id, project_links[0].id)
            .await
            .expect("remove project link");

        let after_remove = ProjectLinkService::list_for_session(&db.pool, session_id)
            .await
            .unwrap();
        assert!(
            after_remove.is_empty(),
            "removing the project link must not resurrect a zombie session override"
        );
    }

    #[tokio::test]
    async fn rejects_hidden_target_project_in_validation_and_session_add() {
        let db = setup_test_db().await;
        let tmp = TempDir::new().expect("tempdir");
        let (owner_dir, hidden_dir) = (tmp.path().join("owner"), tmp.path().join("hidden-proj"));
        fs::create_dir_all(&owner_dir).unwrap();
        fs::create_dir_all(&hidden_dir).unwrap();

        let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;
        let hidden_id = Uuid::new_v4();
        sqlx::query("INSERT INTO projects (id, name, root_path, hidden) VALUES (?, ?, ?, 1)")
            .bind(hidden_id)
            .bind("hidden-proj")
            .bind(normalize_directory_path(&hidden_dir.to_string_lossy()))
            .execute(&db.pool)
            .await
            .expect("insert hidden project");
        let session_id = insert_session(&db.pool, owner_id).await;

        let batch_err =
            ProjectLinkService::validate_batch(&db.pool, owner_id, &[target_input(hidden_id)])
                .await
                .expect_err("hidden target project must be rejected in validate_batch");
        let ProjectLinkServiceError::ValidationFailed(batch_violations) = batch_err else {
            panic!("expected ValidationFailed, got {batch_err:?}");
        };
        assert_eq!(batch_violations.len(), 1);
        assert_eq!(batch_violations[0].code, "target_project_hidden");

        let session_err = ProjectLinkService::add_session_extra_directory(
            &db.pool,
            session_id,
            Some(hidden_id),
            None,
            None,
            None,
            false,
        )
        .await
        .expect_err("hidden target project must be rejected in add_session_extra_directory");
        let ProjectLinkServiceError::ValidationFailed(session_violations) = session_err else {
            panic!("expected ValidationFailed, got {session_err:?}");
        };
        assert_eq!(session_violations.len(), 1);
        assert_eq!(session_violations[0].code, "target_project_hidden");
    }

    #[tokio::test]
    async fn resolve_effective_prioritizes_session_overrides_at_cap_and_preserves_project_link_dedup()
    {
        let db = setup_test_db().await;
        let tmp = TempDir::new().expect("tempdir");
        let owner_dir = tmp.path().join("owner");
        fs::create_dir_all(&owner_dir).unwrap();
        let owner_id = insert_project(&db.pool, "owner", &owner_dir).await;
        let session_id = insert_session(&db.pool, owner_id).await;

        // Fill project_links to MAX_SESSION_EXTRA_DIRECTORIES (32).
        let mut link_inputs = Vec::with_capacity(MAX_SESSION_EXTRA_DIRECTORIES);
        let mut last_project_link_path = String::new();
        for idx in 0..MAX_SESSION_EXTRA_DIRECTORIES {
            let dir = tmp.path().join(format!("proj-{idx:02}"));
            fs::create_dir_all(&dir).unwrap();
            let normalized = normalize_directory_path(&dir.to_string_lossy());
            if idx == MAX_SESSION_EXTRA_DIRECTORIES - 1 {
                last_project_link_path = normalized.clone();
            }
            link_inputs.push(path_input(normalized));
        }
        ProjectLinkService::set_links_batch(&db.pool, owner_id, link_inputs)
            .await
            .expect("seed 32 project links");

        // Add 2 distinct session overrides plus 1 override overlapping the last project link (proj-31).
        let override_a = tmp.path().join("override-a");
        let override_b = tmp.path().join("override-b");
        fs::create_dir_all(&override_a).unwrap();
        fs::create_dir_all(&override_b).unwrap();
        let override_a_norm = normalize_directory_path(&override_a.to_string_lossy());
        let override_b_norm = normalize_directory_path(&override_b.to_string_lossy());

        for path in [&override_a_norm, &override_b_norm, &last_project_link_path] {
            SessionExtraDirectory::create_or_get(
                &db.pool,
                session_id,
                None,
                path,
                None,
                LinkedDirectoryAccessMode::ReadWrite,
            )
            .await
            .expect("insert session override");
        }

        let effective =
            resolve_effective_session_extra_directories(&db.pool, Some(owner_id), Some(session_id))
                .await
                .expect("resolve effective");
        assert_eq!(effective.len(), MAX_SESSION_EXTRA_DIRECTORIES);

        // Distinct session overrides must be preserved ahead of excess project links.
        let find_by_name = |name: &str| effective.iter().find(|v| v.display_name == name);
        assert_eq!(
            find_by_name("override-a").map(|v| v.source),
            Some(SessionDirectorySource::SessionOverride)
        );
        assert_eq!(
            find_by_name("override-b").map(|v| v.source),
            Some(SessionDirectorySource::SessionOverride)
        );

        // Overlapping override for proj-31 must be retained AND preserve ProjectLink metadata.
        assert_eq!(
            find_by_name("proj-31").map(|v| v.source),
            Some(SessionDirectorySource::ProjectLink)
        );

        // Earliest 29 non-overridden project links stay; proj-29 and proj-30 are truncated.
        assert!(find_by_name("proj-00").is_some());
        assert!(find_by_name("proj-28").is_some());
        assert!(find_by_name("proj-29").is_none());
        assert!(find_by_name("proj-30").is_none());
    }
}
