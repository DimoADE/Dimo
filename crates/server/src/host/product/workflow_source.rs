use std::path::{Path, PathBuf};

use application::ApplicationError;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

const WORKFLOW_SOURCE_MAX_BYTES: usize = 4 * 1024 * 1024;
const CANVAS_VIEWING_MARKER: &str = "dimo.canvas.viewing";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowSourceArgs {
    path: String,
    #[serde(default, alias = "contents")]
    content: Option<String>,
    expected_revision: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowCanvasFocusArgs {
    path: Option<String>,
    name: Option<String>,
    definition_id: Option<String>,
    #[serde(default)]
    viewing: bool,
}

impl ServerApplicationDomains {
    pub(super) async fn workflow_source_read(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkflowSourceArgs = parse(args)?;
        serialize(self.read_workflow_source(&args.path).await?)
    }

    pub(super) async fn workflow_source_write(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkflowSourceArgs = parse(args)?;
        serialize(
            self.write_workflow_source(
                &args.path,
                args.content.unwrap_or_default(),
                args.expected_revision.as_deref(),
            )
            .await?,
        )
    }

    pub(super) async fn workflow_canvas_focus(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: WorkflowCanvasFocusArgs = parse(args)?;
        let body = tokio::task::spawn_blocking(move || write_workflow_canvas_focus(&args))
            .await
            .map_err(internal_error)??;
        serialize(body)
    }

    async fn resolve_workflow_source_read_path(
        &self,
        path: &str,
    ) -> Result<PathBuf, ApplicationError> {
        let expanded = expand_workflow_source_path(path, false).await?;
        let expanded_str = expanded.to_str().ok_or_else(|| {
            ApplicationError::bad_request("Workflow source path is not valid UTF-8")
        })?;
        self.existing_local_file(expanded_str).await
    }

    async fn resolve_workflow_source_path(
        &self,
        path: &str,
        create_shared_dir: bool,
    ) -> Result<PathBuf, ApplicationError> {
        let expanded = expand_workflow_source_path(path, create_shared_dir).await?;
        let resolved = crate::host_ops::resolve_canonical_sandbox_candidate(&expanded).await?;
        let mut allowed_roots = self.sandbox_roots().await?;
        if let Some(shared_dir) = canonicalize_shared_workflows_dir().await? {
            allowed_roots.push(shared_dir);
        }
        if !allowed_roots.iter().any(|root| resolved.starts_with(root)) {
            return Err(ApplicationError::forbidden(
                "Workflow source path is outside ~/.dimo/workflows and every registered repository or workspace",
            ));
        }

        Ok(utils::path::normalize_windows_extended_path_prefix(
            resolved,
        ))
    }

    async fn read_workflow_source(&self, path: &str) -> Result<Value, ApplicationError> {
        let path = self.resolve_workflow_source_read_path(path).await?;
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|_| ApplicationError::not_found(format!("{}: not found", path.display())))?;
        if bytes.len() > WORKFLOW_SOURCE_MAX_BYTES {
            return Err(ApplicationError::bad_request(
                "Workflow source exceeds 4 MiB",
            ));
        }
        let content = String::from_utf8(bytes.clone())
            .map_err(|_| ApplicationError::bad_request("Workflow source must be UTF-8 JSON"))?;
        Ok(json!({
            "path": path.to_string_lossy(),
            "content": content,
            "revision": workflow_source_revision(&bytes),
        }))
    }

    async fn write_workflow_source(
        &self,
        path: &str,
        content: String,
        expected_revision: Option<&str>,
    ) -> Result<Value, ApplicationError> {
        let resolved_path = self.resolve_workflow_source_path(path, false).await?;
        if content.len() > WORKFLOW_SOURCE_MAX_BYTES {
            return Err(ApplicationError::bad_request(
                "Workflow source exceeds 4 MiB",
            ));
        }
        let parsed: workflows::WorkflowDefinition =
            serde_json::from_str(&content).map_err(|error| {
                ApplicationError::bad_request(format!("Invalid Workflow JSON: {error}"))
            })?;
        workflows::validate_definition(&parsed)
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        let written_name = parsed.name.clone();
        let path = if path.starts_with("~/.dimo/workflows/") {
            self.resolve_workflow_source_path(path, true).await?
        } else {
            resolved_path
        };
        let parent = path.parent().ok_or_else(|| {
            ApplicationError::bad_request("Workflow source has no parent directory")
        })?;
        let parent_is_dir = tokio::fs::metadata(parent)
            .await
            .map(|meta| meta.is_dir())
            .unwrap_or(false);
        if !parent_is_dir {
            return Err(ApplicationError::not_found(format!(
                "Parent directory does not exist: {}",
                parent.display()
            )));
        }
        match (tokio::fs::read(&path).await, expected_revision) {
            (Ok(current), Some(expected)) if workflow_source_revision(&current) != expected => {
                return Err(ApplicationError::conflict(
                    "Workflow source changed outside this editor; reload before saving",
                ));
            }
            (Ok(_), None) => {
                return Err(ApplicationError::conflict(
                    "Existing Workflow source requires expectedRevision",
                ));
            }
            (Err(error), Some(_)) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ApplicationError::conflict(
                    "Workflow source was deleted outside this editor",
                ));
            }
            (Err(error), None) if error.kind() == std::io::ErrorKind::NotFound => {}
            (Err(error), _) => return Err(internal_error(error)),
            _ => {}
        }
        let temporary = parent.join(format!(
            ".{}.tmp",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("workflow")
        ));
        tokio::fs::write(&temporary, content.as_bytes())
            .await
            .map_err(internal_error)?;
        tokio::fs::rename(&temporary, &path)
            .await
            .map_err(internal_error)?;
        if let Some(dir) = shared_workflows_dir() {
            let normalized_dir = tokio::fs::canonicalize(&dir)
                .await
                .map(utils::path::normalize_windows_extended_path_prefix)
                .unwrap_or(dir);
            if path.starts_with(&normalized_dir) {
                let path_for_cleanup = path.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    enforce_single_unnamed_draft(&normalized_dir, &path_for_cleanup, &written_name);
                })
                .await;
            }
        }
        Ok(json!({
            "revision": workflow_source_revision(content.as_bytes()),
        }))
    }
}

fn workflow_source_revision(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{:x}", Sha256::digest(content))
}

async fn canonicalize_shared_workflows_dir() -> Result<Option<PathBuf>, ApplicationError> {
    let Some(dir) = shared_workflows_dir() else {
        return Ok(None);
    };
    let resolved = crate::host_ops::resolve_canonical_sandbox_candidate(&dir).await?;
    Ok(Some(resolved))
}

async fn expand_workflow_source_path(
    path: &str,
    create_shared_dir: bool,
) -> Result<PathBuf, ApplicationError> {
    let expanded = if let Some(rel) = path.strip_prefix("~/") {
        if !path.starts_with("~/.dimo/workflows/") {
            return Err(ApplicationError::forbidden(
                "Workflow paths under ~/ must reside inside ~/.dimo/workflows/",
            ));
        }
        let rel_path = Path::new(rel);
        if rel_path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Err(ApplicationError::bad_request(
                "path traversal is not allowed",
            ));
        }
        let home = dirs::home_dir().ok_or_else(|| {
            ApplicationError::internal("Unable to resolve the user home directory")
        })?;
        let expanded = home.join(rel_path);
        if create_shared_dir && let Some(parent) = expanded.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(internal_error)?;
        }
        expanded
    } else {
        crate::host_ops::sanitize_absolute(path)?
    };
    if !expanded
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".dimo-workflow.json"))
    {
        return Err(ApplicationError::bad_request(
            "Workflow source must end with .dimo-workflow.json",
        ));
    }
    Ok(expanded)
}

fn shared_workflows_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".dimo").join("workflows"))
}

fn canvas_focus_path() -> Option<PathBuf> {
    shared_workflows_dir().map(|dir| dir.join(".canvas-focus.json"))
}

fn is_unnamed_workflow_name(name: &str) -> bool {
    matches!(name.trim(), "" | "新建任务" | "New Task")
}

pub(super) fn enforce_single_unnamed_draft(dir: &Path, written: &Path, name: &str) {
    if !is_unnamed_workflow_name(name) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let candidate = entry.path();
        if candidate == written {
            continue;
        }
        let Some(file_name) = candidate.file_name().and_then(|item| item.to_str()) else {
            continue;
        };
        if !file_name.ends_with(".dimo-workflow.json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let Some(other_name) = value.get("name").and_then(Value::as_str) else {
            continue;
        };
        if is_unnamed_workflow_name(other_name) {
            let _ = std::fs::remove_file(candidate);
        }
    }
}

fn write_workflow_canvas_focus(args: &WorkflowCanvasFocusArgs) -> Result<Value, ApplicationError> {
    let Some(path) = canvas_focus_path() else {
        return Err(ApplicationError::internal(
            "Unable to resolve the user home directory",
        ));
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(internal_error)?;
    }
    let body = json!({
        "viewing": args.viewing,
        "marker": CANVAS_VIEWING_MARKER,
        "path": args.path,
        "name": args.name,
        "definitionId": args.definition_id,
    });
    std::fs::write(
        &path,
        serde_json::to_vec_pretty(&body).map_err(internal_error)?,
    )
    .map_err(internal_error)?;
    Ok(body)
}
