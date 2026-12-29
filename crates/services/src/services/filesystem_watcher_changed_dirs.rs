use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
};

use notify_debouncer_full::DebouncedEvent;

use super::{is_rescan_batch, strip_root_prefix};

/// Maximum distinct changed directory paths reported per batch before falling
/// back to a truncated signal so consumers can do a broader refresh.
pub const MAX_CHANGED_DIRS: usize = 32;

/// Canonicalizes `path` if it exists; otherwise canonicalizes its longest
/// existing ancestor and re-appends the remaining segments so deleted paths
/// under symlinked or differently-cased roots still strip cleanly against
/// `canonical_root`.
fn canonicalize_lossy_with_ancestor(path: &Path) -> PathBuf {
    if let Ok(resolved) = dunce::canonicalize(path) {
        return utils::path::normalize_windows_extended_path_prefix(resolved);
    }
    let mut missing = Vec::new();
    let mut cursor = path;
    while let Some(file_name) = cursor.file_name() {
        missing.push(file_name.to_os_string());
        let Some(parent) = cursor.parent() else {
            return utils::path::normalize_windows_extended_path_prefix(path);
        };
        if let Ok(resolved_parent) = dunce::canonicalize(parent) {
            let mut full = utils::path::normalize_windows_extended_path_prefix(resolved_parent);
            for segment in missing.into_iter().rev() {
                full.push(segment);
            }
            return full;
        }
        cursor = parent;
    }
    utils::path::normalize_windows_extended_path_prefix(path)
}

/// Root-relative, forward-slashed directory paths whose direct children may
/// have changed in this batch (`""` represents the workspace root itself).
///
/// Returns `(Vec::new(), true)` when the batch requests a full rescan, or
/// truncates to `max` sorted, deduplicated entries with `truncated = true`.
pub fn collect_changed_dirs(
    events: &[DebouncedEvent],
    canonical_root: &Path,
    max: usize,
) -> (Vec<String>, bool) {
    if is_rescan_batch(events) {
        return (Vec::new(), true);
    }

    let mut dirs = BTreeSet::new();

    for path in events
        .iter()
        .filter(|event| !event.kind.is_access())
        .flat_map(|event| event.paths.iter())
    {
        let canonical_path = canonicalize_lossy_with_ancestor(path);
        let Some(relative) = strip_root_prefix(&canonical_path, canonical_root) else {
            continue;
        };
        if relative
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            continue;
        }

        let rel_str = relative
            .to_string_lossy()
            .replace('\\', "/")
            .trim_matches('/')
            .to_string();

        if rel_str.is_empty() {
            dirs.insert(String::new());
            continue;
        }

        let parent = rel_str
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_default();
        dirs.insert(parent);

        if canonical_path.is_dir() {
            dirs.insert(rel_str);
        }
    }

    let mut result: Vec<String> = dirs.into_iter().collect();
    let truncated = result.len() > max;
    if truncated {
        result.truncate(max);
    }

    (result, truncated)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use notify::{
        Event,
        event::{AccessKind, CreateKind, EventKind, RemoveKind},
    };
    use notify_debouncer_full::DebouncedEvent;
    use tempfile::TempDir;

    use super::{MAX_CHANGED_DIRS, collect_changed_dirs};
    use crate::services::filesystem_watcher::{canonicalize_lossy, make_rescan_event};

    fn create_event(path: std::path::PathBuf, kind: CreateKind) -> DebouncedEvent {
        DebouncedEvent::new(
            Event::new(EventKind::Create(kind)).add_path(path),
            Instant::now(),
        )
    }

    fn remove_event(path: std::path::PathBuf, kind: RemoveKind) -> DebouncedEvent {
        DebouncedEvent::new(
            Event::new(EventKind::Remove(kind)).add_path(path),
            Instant::now(),
        )
    }

    #[test]
    fn collect_changed_dirs_handles_nested_root_dirs_deleted_paths_and_access_events() {
        let temp = TempDir::new().expect("tempdir");
        let root = canonicalize_lossy(temp.path());
        std::fs::create_dir_all(root.join("src/components")).unwrap();
        let existing_file = root.join("src/components/Button.tsx");
        std::fs::write(&existing_file, "export {}").unwrap();
        let root_file = root.join("README.md");
        std::fs::write(&root_file, "# hi").unwrap();
        let deleted_nested = root.join("src/deleted_folder/gone.rs");
        let existing_dir = root.join("src/components");
        let access_only = root.join("ignored_access.txt");
        std::fs::write(&access_only, "read").unwrap();

        let events = [
            create_event(existing_file, CreateKind::File),
            create_event(root_file, CreateKind::File),
            remove_event(deleted_nested, RemoveKind::File),
            create_event(existing_dir, CreateKind::Folder),
            DebouncedEvent::new(
                Event::new(EventKind::Access(AccessKind::Any)).add_path(access_only),
                Instant::now(),
            ),
        ];

        let (dirs, truncated) = collect_changed_dirs(&events, &root, MAX_CHANGED_DIRS);

        assert!(!truncated);
        assert_eq!(
            dirs,
            vec!["", "src", "src/components", "src/deleted_folder"]
        );
    }

    #[test]
    fn collect_changed_dirs_returns_truncated_on_rescan_batch() {
        let temp = TempDir::new().expect("tempdir");
        let root = canonicalize_lossy(temp.path());
        let events = [make_rescan_event(&root)];

        let (dirs, truncated) = collect_changed_dirs(&events, &root, MAX_CHANGED_DIRS);

        assert!(dirs.is_empty());
        assert!(truncated);
    }

    #[test]
    fn collect_changed_dirs_caps_and_marks_truncated() {
        let temp = TempDir::new().expect("tempdir");
        let root = canonicalize_lossy(temp.path());
        let events: Vec<DebouncedEvent> = (0..5)
            .map(|i| {
                let dir = root.join(format!("dir_{i}"));
                std::fs::create_dir_all(&dir).unwrap();
                let file = dir.join("file.txt");
                std::fs::write(&file, "x").unwrap();
                create_event(file, CreateKind::File)
            })
            .collect();

        let (dirs, truncated) = collect_changed_dirs(&events, &root, 3);

        assert!(truncated);
        assert_eq!(dirs, vec!["dir_0", "dir_1", "dir_2"]);
    }
}
