use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use super::{HostCapabilityBroker, broker_error, capability_matches};

impl HostCapabilityBroker {
    async fn authorized_file_roots_and_limits(
        &self,
        plugin_id: &str,
        operation_key: &str,
    ) -> Result<(Vec<std::path::PathBuf>, crate::GrantLimits), crate::WorkerHostError> {
        let grants = self.effective_grants_for_plugin(plugin_id).await;
        let matching: Vec<&crate::HostCapabilityGrant> = grants
            .iter()
            .filter(|grant| capability_matches(&grant.capability, operation_key, "files"))
            .collect();
        if matching.is_empty() {
            return Err(broker_error(
                "files_root_denied",
                "File roots are bound to workspace and plugin-data sessions",
            ));
        }

        let default_workspace_root = self
            .workspace_root
            .read()
            .ok()
            .and_then(|guard| guard.clone());
        let default_plugin_data_root = self
            .plugin_data_root
            .read()
            .ok()
            .and_then(|guard| guard.clone());

        let mut candidate_roots = Vec::new();
        let mut limits = crate::GrantLimits::default();
        let mut has_custom_limit = false;

        for grant in matching {
            let grant_limits = grant.effective_limits();
            if !has_custom_limit || grant_limits.max_request_bytes < limits.max_request_bytes {
                limits = grant_limits;
                has_custom_limit = true;
            }
            collect_grant_roots(
                plugin_id,
                &grant.scope,
                default_workspace_root.as_deref(),
                default_plugin_data_root.as_deref(),
                &mut candidate_roots,
            );
        }

        let mut canonical_roots = Vec::new();
        for root in candidate_roots {
            if let Ok(canonical) = std::fs::canonicalize(&root)
                && !canonical_roots.contains(&canonical)
            {
                canonical_roots.push(canonical);
            }
        }

        if canonical_roots.is_empty() {
            return Err(broker_error(
                "files_root_denied",
                "File roots are bound to workspace and plugin-data sessions",
            ));
        }

        Ok((canonical_roots, limits))
    }

    pub(super) async fn call_files(
        &self,
        plugin_id: &str,
        key: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        use base64::Engine as _;

        let (authorized_roots, limits) = self
            .authorized_file_roots_and_limits(plugin_id, key)
            .await?;

        let raw_request_len = serde_json::to_vec(&input)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        if raw_request_len > limits.max_request_bytes {
            return Err(broker_error(
                "files_limit_exceeded",
                format!(
                    "File request payload ({raw_request_len} bytes) exceeds max_request_bytes ({} bytes)",
                    limits.max_request_bytes
                ),
            ));
        }

        let requested_path = input
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or(".");
        let preferred_root = select_preferred_root(
            plugin_id,
            &input,
            &authorized_roots,
            self.workspace_root
                .read()
                .ok()
                .and_then(|g| g.clone())
                .as_deref(),
            self.plugin_data_root
                .read()
                .ok()
                .and_then(|g| g.clone())
                .as_deref(),
        );

        match key {
            "files.read" => {
                let target = resolve_authorized_file_path(
                    requested_path,
                    preferred_root.as_deref(),
                    &authorized_roots,
                    false,
                    false,
                )?;
                let metadata = tokio::fs::metadata(&target)
                    .await
                    .map_err(|error| broker_error("files_io_error", error))?;
                if !metadata.is_file() {
                    return Err(broker_error(
                        "files_not_a_file",
                        format!("`{}` is not a regular file", target.display()),
                    ));
                }
                if metadata.len() > (limits.max_request_bytes as u64) {
                    return Err(broker_error(
                        "files_limit_exceeded",
                        format!(
                            "File size ({} bytes) exceeds max_request_bytes ({} bytes)",
                            metadata.len(),
                            limits.max_request_bytes
                        ),
                    ));
                }
                let bytes = tokio::fs::read(&target)
                    .await
                    .map_err(|error| broker_error("files_io_error", error))?;
                if bytes.len() > limits.max_request_bytes {
                    return Err(broker_error(
                        "files_limit_exceeded",
                        format!(
                            "File size ({} bytes) exceeds max_request_bytes ({} bytes)",
                            bytes.len(),
                            limits.max_request_bytes
                        ),
                    ));
                }
                let encoding = input
                    .get("encoding")
                    .and_then(Value::as_str)
                    .unwrap_or("utf8")
                    .trim()
                    .to_ascii_lowercase();
                let content = match encoding.as_str() {
                    "base64" => base64::engine::general_purpose::STANDARD.encode(&bytes),
                    "utf8" | "utf-8" | "text" => String::from_utf8(bytes.clone())
                        .map_err(|error| broker_error("files_invalid_utf8", error))?,
                    other => {
                        return Err(broker_error(
                            "files_invalid_encoding",
                            format!("Unsupported file encoding `{other}`"),
                        ));
                    }
                };
                Ok(json!({
                    "path": target.to_string_lossy(),
                    "content": content,
                    "encoding": if encoding == "base64" { "base64" } else { "utf8" },
                    "size": bytes.len(),
                }))
            }
            "files.write" => {
                let encoding = input
                    .get("encoding")
                    .and_then(Value::as_str)
                    .unwrap_or("utf8")
                    .trim()
                    .to_ascii_lowercase();
                let raw_content = input
                    .get("content")
                    .or_else(|| input.get("data"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| broker_error("files_content_missing", "content is required"))?;
                let bytes = match encoding.as_str() {
                    "base64" => base64::engine::general_purpose::STANDARD
                        .decode(raw_content)
                        .map_err(|error| broker_error("files_invalid_base64", error))?,
                    "utf8" | "utf-8" | "text" => raw_content.as_bytes().to_vec(),
                    other => {
                        return Err(broker_error(
                            "files_invalid_encoding",
                            format!("Unsupported file encoding `{other}`"),
                        ));
                    }
                };
                if bytes.len() > limits.max_request_bytes {
                    return Err(broker_error(
                        "files_limit_exceeded",
                        format!(
                            "Write payload ({} bytes) exceeds max_request_bytes ({} bytes)",
                            bytes.len(),
                            limits.max_request_bytes
                        ),
                    ));
                }
                let create_dirs = input
                    .get("createDirs")
                    .or_else(|| input.get("create_dirs"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let target = resolve_authorized_file_path(
                    requested_path,
                    preferred_root.as_deref(),
                    &authorized_roots,
                    true,
                    create_dirs,
                )?;
                let parent = target.parent().ok_or_else(|| {
                    broker_error("files_root_denied", "Target file must have a valid parent")
                })?;
                let temp_name =
                    format!(".dimo-tmp-{}-{}", std::process::id(), uuid::Uuid::new_v4());
                let temp_path = parent.join(temp_name);
                let write_result = async {
                    let mut file = tokio::fs::File::create(&temp_path).await?;
                    file.write_all(&bytes).await?;
                    file.flush().await?;
                    drop(file);
                    tokio::fs::rename(&temp_path, &target).await
                }
                .await;
                if let Err(error) = write_result {
                    let _ = tokio::fs::remove_file(&temp_path).await;
                    return Err(broker_error("files_io_error", error));
                }
                Ok(json!({
                    "path": target.to_string_lossy(),
                    "bytesWritten": bytes.len(),
                    "size": bytes.len(),
                }))
            }
            "files.stat" => {
                let target = resolve_authorized_file_path(
                    requested_path,
                    preferred_root.as_deref(),
                    &authorized_roots,
                    false,
                    false,
                )?;
                let metadata = tokio::fs::metadata(&target)
                    .await
                    .map_err(|error| broker_error("files_io_error", error))?;
                let modified_at_ms = metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|duration| duration.as_millis() as u64)
                    .unwrap_or(0);
                Ok(json!({
                    "exists": true,
                    "path": target.to_string_lossy(),
                    "size": metadata.len(),
                    "is_file": metadata.is_file(),
                    "isFile": metadata.is_file(),
                    "is_dir": metadata.is_dir(),
                    "isDir": metadata.is_dir(),
                    "modified_at_ms": modified_at_ms,
                    "modifiedAtMs": modified_at_ms,
                }))
            }
            "files.list" => {
                let target = resolve_authorized_file_path(
                    requested_path,
                    preferred_root.as_deref(),
                    &authorized_roots,
                    false,
                    false,
                )?;
                let metadata = tokio::fs::metadata(&target)
                    .await
                    .map_err(|error| broker_error("files_io_error", error))?;
                if !metadata.is_dir() {
                    return Err(broker_error(
                        "files_not_a_directory",
                        format!("`{}` is not a directory", target.display()),
                    ));
                }
                let mut read_dir = tokio::fs::read_dir(&target)
                    .await
                    .map_err(|error| broker_error("files_io_error", error))?;
                let mut entries = Vec::new();
                while let Some(entry) = read_dir
                    .next_entry()
                    .await
                    .map_err(|error| broker_error("files_io_error", error))?
                {
                    let entry_path = entry.path();
                    let Ok(canonical_entry) = std::fs::canonicalize(&entry_path) else {
                        continue;
                    };
                    if !authorized_roots
                        .iter()
                        .any(|root| canonical_entry.starts_with(root))
                    {
                        continue;
                    }
                    let Ok(entry_meta) = tokio::fs::metadata(&canonical_entry).await else {
                        continue;
                    };
                    let modified_at_ms = entry_meta
                        .modified()
                        .ok()
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|duration| duration.as_millis() as u64)
                        .unwrap_or(0);
                    let name = entry.file_name().to_string_lossy().into_owned();
                    entries.push(json!({
                        "name": name,
                        "path": canonical_entry.to_string_lossy(),
                        "size": entry_meta.len(),
                        "is_file": entry_meta.is_file(),
                        "isFile": entry_meta.is_file(),
                        "is_dir": entry_meta.is_dir(),
                        "isDir": entry_meta.is_dir(),
                        "modified_at_ms": modified_at_ms,
                        "modifiedAtMs": modified_at_ms,
                    }));
                }
                entries.sort_by(|left, right| {
                    left["name"]
                        .as_str()
                        .unwrap_or_default()
                        .cmp(right["name"].as_str().unwrap_or_default())
                });
                Ok(json!({
                    "path": target.to_string_lossy(),
                    "entries": entries,
                }))
            }
            _ => Err(broker_error(
                "capability_unimplemented",
                format!("{key} is not implemented"),
            )),
        }
    }
}

fn push_safe_grant_root(out: &mut Vec<std::path::PathBuf>, candidate: std::path::PathBuf) {
    if !crate::grants::contains_parent_dir_component(&candidate) {
        out.push(candidate);
    }
}

fn collect_grant_roots(
    plugin_id: &str,
    scope: &Value,
    default_workspace_root: Option<&std::path::Path>,
    default_plugin_data_root: Option<&std::path::Path>,
    out: &mut Vec<std::path::PathBuf>,
) {
    match scope {
        Value::String(path_str) => {
            let trimmed = path_str.trim();
            if trimmed == "workspace" || trimmed == "workspace_root" {
                if let Some(ws) = default_workspace_root {
                    push_safe_grant_root(out, ws.to_path_buf());
                }
            } else if trimmed == "plugin_data" || trimmed == "plugin_data_dir" {
                if let Some(data_root) = default_plugin_data_root {
                    let plugin_dir = data_root.join(plugin_id);
                    let _ = std::fs::create_dir_all(&plugin_dir);
                    push_safe_grant_root(out, plugin_dir);
                }
            } else if !trimmed.is_empty() {
                push_safe_grant_root(out, std::path::PathBuf::from(trimmed));
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_grant_roots(
                    plugin_id,
                    item,
                    default_workspace_root,
                    default_plugin_data_root,
                    out,
                );
            }
        }
        Value::Object(map) => {
            for key in ["workspace_root", "workspaceRoot", "workspace"] {
                match map.get(key) {
                    Some(Value::String(path)) if !path.trim().is_empty() => {
                        push_safe_grant_root(out, std::path::PathBuf::from(path.trim()));
                    }
                    Some(Value::Bool(true)) => {
                        if let Some(ws) = default_workspace_root {
                            push_safe_grant_root(out, ws.to_path_buf());
                        }
                    }
                    _ => {}
                }
            }
            for key in ["plugin_data_dir", "pluginDataDir", "plugin_data", "dataDir"] {
                match map.get(key) {
                    Some(Value::String(path)) if !path.trim().is_empty() => {
                        let dir = std::path::PathBuf::from(path.trim());
                        if !crate::grants::contains_parent_dir_component(&dir) {
                            let _ = std::fs::create_dir_all(&dir);
                            out.push(dir);
                        }
                    }
                    Some(Value::Bool(true)) => {
                        if let Some(data_root) = default_plugin_data_root {
                            let plugin_dir = data_root.join(plugin_id);
                            let _ = std::fs::create_dir_all(&plugin_dir);
                            push_safe_grant_root(out, plugin_dir);
                        }
                    }
                    _ => {}
                }
            }
            if let Some(Value::String(root)) = map.get("root")
                && !root.trim().is_empty()
            {
                push_safe_grant_root(out, std::path::PathBuf::from(root.trim()));
            }
            for key in ["roots", "allowed_roots", "allowedRoots", "paths"] {
                if let Some(Value::Array(roots)) = map.get(key) {
                    for item in roots {
                        if let Some(path) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                            push_safe_grant_root(out, std::path::PathBuf::from(path));
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn select_preferred_root(
    plugin_id: &str,
    input: &Value,
    authorized_roots: &[std::path::PathBuf],
    default_workspace_root: Option<&std::path::Path>,
    default_plugin_data_root: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    let scope_hint = input
        .get("root")
        .or_else(|| input.get("scope"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let candidate = match scope_hint {
        "workspace" | "workspace_root" | "workspaceRoot" => {
            default_workspace_root.map(std::path::Path::to_path_buf)
        }
        "plugin_data" | "plugin_data_dir" | "pluginDataDir" => {
            default_plugin_data_root.map(|root| root.join(plugin_id))
        }
        other => Some(std::path::PathBuf::from(other)),
    }?;
    if crate::grants::contains_parent_dir_component(&candidate) {
        return None;
    }
    let canonical = std::fs::canonicalize(candidate).ok()?;
    authorized_roots
        .iter()
        .find(|authorized| {
            canonical.starts_with(*authorized)
                && crate::grants::path_has_component_prefix(&canonical, authorized)
        })
        .map(|_| canonical)
}

fn resolve_authorized_file_path(
    requested_path: &str,
    preferred_root: Option<&std::path::Path>,
    authorized_roots: &[std::path::PathBuf],
    for_write: bool,
    create_dirs: bool,
) -> Result<std::path::PathBuf, crate::WorkerHostError> {
    use std::path::Path;

    let raw_path = Path::new(requested_path);
    if crate::grants::contains_parent_dir_component(raw_path) {
        return Err(broker_error(
            "files_root_denied",
            "Path traversal (`..`) is not permitted outside authorized roots",
        ));
    }

    let roots_to_try: Vec<&std::path::PathBuf> = if let Some(preferred) = preferred_root {
        authorized_roots
            .iter()
            .filter(|root| {
                preferred.starts_with(*root)
                    && crate::grants::path_has_component_prefix(preferred, root)
            })
            .collect()
    } else {
        authorized_roots.iter().collect()
    };

    if raw_path.is_absolute() {
        return verify_candidate_under_roots(raw_path, &roots_to_try, for_write, create_dirs);
    }

    let base_root = preferred_root
        .or_else(|| authorized_roots.first().map(std::path::PathBuf::as_path))
        .ok_or_else(|| {
            broker_error(
                "files_root_denied",
                "No authorized file root is configured for this plugin",
            )
        })?;
    let joined = if requested_path.is_empty() || requested_path == "." {
        base_root.to_path_buf()
    } else {
        base_root.join(raw_path)
    };
    verify_candidate_under_roots(&joined, &roots_to_try, for_write, create_dirs)
}

fn is_path_under_authorized_roots(
    candidate: &std::path::Path,
    authorized_roots: &[&std::path::PathBuf],
) -> bool {
    authorized_roots.iter().any(|root| {
        candidate.starts_with(root) && crate::grants::path_has_component_prefix(candidate, root)
    })
}

fn verify_candidate_under_roots(
    candidate: &std::path::Path,
    authorized_roots: &[&std::path::PathBuf],
    for_write: bool,
    create_dirs: bool,
) -> Result<std::path::PathBuf, crate::WorkerHostError> {
    let mut existing_ancestor = candidate;
    while !existing_ancestor.exists() {
        existing_ancestor = existing_ancestor.parent().ok_or_else(|| {
            broker_error("files_root_denied", "Target path has no existing ancestor")
        })?;
    }
    let canonical_ancestor = std::fs::canonicalize(existing_ancestor)
        .map_err(|error| broker_error("files_root_denied", error))?;
    if !is_path_under_authorized_roots(&canonical_ancestor, authorized_roots) {
        return Err(broker_error(
            "files_root_denied",
            "Target path escapes the plugin's authorized file roots",
        ));
    }

    if for_write {
        let parent = candidate.parent().ok_or_else(|| {
            broker_error(
                "files_root_denied",
                "Write path must have a parent directory",
            )
        })?;
        if !parent.exists() {
            if create_dirs {
                std::fs::create_dir_all(parent)
                    .map_err(|error| broker_error("files_io_error", error))?;
            } else {
                return Err(broker_error(
                    "files_parent_not_found",
                    format!("Parent directory `{}` does not exist", parent.display()),
                ));
            }
        }
        let canonical_parent = std::fs::canonicalize(parent)
            .map_err(|error| broker_error("files_root_denied", error))?;
        if !is_path_under_authorized_roots(&canonical_parent, authorized_roots) {
            return Err(broker_error(
                "files_root_denied",
                "Target parent directory escapes the plugin's authorized file roots",
            ));
        }
        let file_name = candidate.file_name().ok_or_else(|| {
            broker_error(
                "files_invalid_path",
                "Write target must include a file name",
            )
        })?;
        let resolved = canonical_parent.join(file_name);
        if resolved.exists() {
            let canonical_existing = std::fs::canonicalize(&resolved)
                .map_err(|error| broker_error("files_root_denied", error))?;
            if !is_path_under_authorized_roots(&canonical_existing, authorized_roots) {
                return Err(broker_error(
                    "files_root_denied",
                    "Target symlink escapes the plugin's authorized file roots",
                ));
            }
            return Ok(canonical_existing);
        }
        Ok(resolved)
    } else {
        if !candidate.exists() {
            return Err(broker_error(
                "files_not_found",
                format!("File or directory `{}` does not exist", candidate.display()),
            ));
        }
        let canonical_target = std::fs::canonicalize(candidate)
            .map_err(|error| broker_error("files_root_denied", error))?;
        if !is_path_under_authorized_roots(&canonical_target, authorized_roots) {
            return Err(broker_error(
                "files_root_denied",
                "Target path escapes the plugin's authorized file roots",
            ));
        }
        Ok(canonical_target)
    }
}
