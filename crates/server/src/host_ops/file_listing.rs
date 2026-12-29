use std::{
    cmp::Ordering,
    collections::HashSet,
    path::{Component, Path},
};

use application::ApplicationError;
use serde::Serialize;

use crate::domains::internal_error;

#[derive(Debug, Serialize, Clone, PartialEq, Eq)]
pub struct DirectoryChildrenListing {
    pub files: Vec<String>,
    pub directories: Vec<String>,
    pub gitignored_files: Vec<String>,
    pub gitignored_directories: Vec<String>,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub total_count: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sparse_checkout_active: bool,
}

const SKIP_DIRS: &[&str] = &[".git"];

const DEPENDENCY_DIRS: &[&str] = &[
    "node_modules",
    ".pnpm-store",
    ".yarn",
    "bower_components",
    "vendor",
    ".venv",
    "venv",
    "env",
    "__pypackages__",
    "Pods",
    "Carthage",
    ".m2",
    ".ivy2",
    ".cargo",
];

const BUILD_ARTIFACT_DIRS: &[&str] = &[
    "target",
    "dist",
    "build",
    "out",
    "coverage",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".angular",
    ".parcel-cache",
    ".turbo",
    ".cache",
    ".gradle",
    "CMakeFiles",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".tox",
    ".dart_tool",
];

const MAX_FILES: usize = 10_000;
const MAX_DIRECTORIES: usize = 20_000;

pub(crate) fn is_special_dir(name: &str) -> bool {
    DEPENDENCY_DIRS.contains(&name) || BUILD_ARTIFACT_DIRS.contains(&name)
}

pub(crate) fn should_skip_dir(name: &str) -> bool {
    SKIP_DIRS.contains(&name)
}

pub(crate) fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn relative_from_root(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let normalized = normalize_path(&relative.to_string_lossy());
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn compare_numeric_str(a: &str, b: &str) -> Ordering {
    let a_trimmed = a.trim_start_matches('0');
    let b_trimmed = b.trim_start_matches('0');
    a_trimmed
        .len()
        .cmp(&b_trimmed.len())
        .then_with(|| a_trimmed.cmp(b_trimmed))
}

enum NaturalToken<'a> {
    Number(&'a str),
    Char(char),
}

struct NaturalTokens<'a> {
    rest: &'a str,
    pending_lower: Option<std::char::ToLowercase>,
}

impl<'a> NaturalTokens<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            rest: input,
            pending_lower: None,
        }
    }
}

impl<'a> Iterator for NaturalTokens<'a> {
    type Item = NaturalToken<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(ref mut lower) = self.pending_lower {
            if let Some(ch) = lower.next() {
                return Some(NaturalToken::Char(ch));
            }
            self.pending_lower = None;
        }
        let first = self.rest.chars().next()?;
        if first.is_ascii_digit() {
            let end = self
                .rest
                .bytes()
                .position(|b| !b.is_ascii_digit())
                .unwrap_or(self.rest.len());
            let (digits, tail) = self.rest.split_at(end);
            self.rest = tail;
            Some(NaturalToken::Number(digits))
        } else {
            self.rest = &self.rest[first.len_utf8()..];
            if first.is_ascii() {
                Some(NaturalToken::Char(first.to_ascii_lowercase()))
            } else {
                let mut lower = first.to_lowercase();
                let ch = lower.next()?;
                self.pending_lower = Some(lower);
                Some(NaturalToken::Char(ch))
            }
        }
    }
}

/// Natural numeric-aware comparator: digit runs are compared numerically and
/// non-digit runs case-insensitively, with an exact-case lexicographic
/// tie-breaker so the order is a strict total order.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ta = NaturalTokens::new(a);
    let mut tb = NaturalTokens::new(b);
    loop {
        match (ta.next(), tb.next()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(tok_a), Some(tok_b)) => {
                let ord = match (tok_a, tok_b) {
                    (NaturalToken::Number(na), NaturalToken::Number(nb)) => {
                        compare_numeric_str(na, nb)
                    }
                    (NaturalToken::Char(ca), NaturalToken::Char(cb)) => ca.cmp(&cb),
                    (NaturalToken::Number(_), NaturalToken::Char(cb)) => '0'.cmp(&cb),
                    (NaturalToken::Char(ca), NaturalToken::Number(_)) => ca.cmp(&'0'),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn empty_listing() -> DirectoryChildrenListing {
    DirectoryChildrenListing {
        files: Vec::new(),
        directories: Vec::new(),
        gitignored_files: Vec::new(),
        gitignored_directories: Vec::new(),
        truncated: false,
        next_cursor: None,
        total_count: 0,
        sparse_checkout_active: false,
    }
}

fn discover_repo(root: &Path) -> Option<git2::Repository> {
    git2::Repository::discover(root).ok()
}

fn path_is_gitignored(repo: Option<&git2::Repository>, relative: &str) -> bool {
    repo.and_then(|repo| repo.status_should_ignore(Path::new(relative)).ok())
        .unwrap_or(false)
}

#[derive(Debug, Clone)]
struct SparseCheckoutFilter {
    recursive_prefixes: Vec<String>,
    cone_parent_dirs: Vec<String>,
}

impl SparseCheckoutFilter {
    fn from_repo(repo: &git2::Repository) -> Option<Self> {
        let enabled = repo
            .config()
            .ok()
            .and_then(|cfg| cfg.get_bool("core.sparseCheckout").ok())
            .unwrap_or(false);
        if !enabled {
            return None;
        }
        let primary = repo.path().join("info").join("sparse-checkout");
        let content = std::fs::read_to_string(&primary).ok().or_else(|| {
            let common = repo.commondir().join("info").join("sparse-checkout");
            if common != primary {
                std::fs::read_to_string(&common).ok()
            } else {
                None
            }
        })?;
        Self::parse(&content)
    }

    fn parse(content: &str) -> Option<Self> {
        let mut cone_excluded_parents: HashSet<String> = HashSet::new();
        let mut raw_positives: Vec<String> = Vec::new();

        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(neg) = line.strip_prefix('!') {
                let normalized = normalize_path(neg);
                if normalized == "/*/" || normalized == "*/" {
                    cone_excluded_parents.insert(String::new());
                } else if let Some(prefix) = normalized.strip_suffix("/*/") {
                    let cleaned = prefix.trim_matches('/').to_string();
                    cone_excluded_parents.insert(cleaned);
                }
                continue;
            }
            raw_positives.push(normalize_path(line));
        }

        let mut recursive_prefixes: Vec<String> = Vec::new();
        let mut cone_parent_dirs: Vec<String> = Vec::new();

        for line in raw_positives {
            if matches!(line.as_str(), "/*" | "*" | "/**" | "**" | "/") {
                if cone_excluded_parents.contains("") {
                    if !cone_parent_dirs.iter().any(|p| p.is_empty()) {
                        cone_parent_dirs.push(String::new());
                    }
                    continue;
                }
                // Un-negated wildcard matches everything: fail open.
                return None;
            }

            let trimmed = line
                .trim_start_matches('/')
                .trim_end_matches("/**")
                .trim_end_matches("/*")
                .trim_end_matches('/');

            if trimmed.is_empty() || trimmed.contains(['*', '?', '[']) {
                continue;
            }

            if cone_excluded_parents.contains(trimmed) {
                if !cone_parent_dirs.iter().any(|p| p == trimmed) {
                    cone_parent_dirs.push(trimmed.to_string());
                }
            } else if !recursive_prefixes.iter().any(|p| p == trimmed) {
                recursive_prefixes.push(trimmed.to_string());
            }
        }

        if recursive_prefixes.is_empty() && cone_parent_dirs.is_empty() {
            return None;
        }

        Some(Self {
            recursive_prefixes,
            cone_parent_dirs,
        })
    }

    fn is_prefix_or_inside(path: &str, prefix: &str) -> bool {
        path == prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    }

    fn is_ancestor_of(dir: &str, prefix: &str) -> bool {
        prefix
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
    }

    fn allows(&self, repo_rel: &str, is_dir: bool) -> bool {
        if self
            .recursive_prefixes
            .iter()
            .any(|prefix| Self::is_prefix_or_inside(repo_rel, prefix))
        {
            return true;
        }
        if is_dir {
            if self
                .recursive_prefixes
                .iter()
                .any(|prefix| Self::is_ancestor_of(repo_rel, prefix))
            {
                return true;
            }
            return self.cone_parent_dirs.iter().any(|parent| {
                !parent.is_empty() && (repo_rel == parent || Self::is_ancestor_of(repo_rel, parent))
            });
        }
        let parent_dir = repo_rel.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        self.cone_parent_dirs.iter().any(|p| p == parent_dir)
    }
}

fn repo_root_prefix(repo: &git2::Repository, root: &Path) -> String {
    let Some(workdir) = repo.workdir() else {
        return String::new();
    };
    let norm_workdir = std::fs::canonicalize(workdir)
        .map(utils::path::normalize_windows_extended_path_prefix)
        .unwrap_or_else(|_| utils::path::normalize_windows_extended_path_prefix(workdir));
    let norm_root = std::fs::canonicalize(root)
        .map(utils::path::normalize_windows_extended_path_prefix)
        .unwrap_or_else(|_| utils::path::normalize_windows_extended_path_prefix(root));
    norm_root
        .strip_prefix(&norm_workdir)
        .ok()
        .map(|rel| {
            normalize_path(&rel.to_string_lossy())
                .trim_matches('/')
                .to_string()
        })
        .unwrap_or_default()
}

pub fn build_git_status_map(root: &Path) -> std::collections::HashMap<std::path::PathBuf, String> {
    let mut map = std::collections::HashMap::new();
    let Some(repo) = git2::Repository::discover(root).ok() else {
        return map;
    };
    let Ok(statuses) = repo.statuses(Some(
        git2::StatusOptions::new()
            .include_untracked(true)
            .recurse_untracked_dirs(true),
    )) else {
        return map;
    };
    let Some(workdir) = repo.workdir().map(Path::to_path_buf) else {
        return map;
    };
    for entry in statuses.iter() {
        let status = entry.status();
        let status_str =
            if status.contains(git2::Status::WT_NEW) || status.contains(git2::Status::INDEX_NEW) {
                "added"
            } else if status.contains(git2::Status::WT_MODIFIED)
                || status.contains(git2::Status::INDEX_MODIFIED)
            {
                "modified"
            } else if status.contains(git2::Status::WT_DELETED)
                || status.contains(git2::Status::INDEX_DELETED)
            {
                "deleted"
            } else if status.contains(git2::Status::WT_RENAMED)
                || status.contains(git2::Status::INDEX_RENAMED)
            {
                "renamed"
            } else if status.contains(git2::Status::CONFLICTED) {
                "conflicted"
            } else {
                continue;
            };
        if let Some(path_str) = entry.path() {
            map.insert(workdir.join(path_str), status_str.to_string());
        }
    }
    map
}

/// List the direct children of one workspace directory.
///
/// An empty `relative_path` lists `root` itself. Results are always
/// root-relative so lazy-loaded folders nest under their parent. This never
/// walks descendants: the file tree loads each folder when it is expanded.
pub fn list_directory_children_at_path(
    root: &Path,
    relative_path: &str,
) -> Result<DirectoryChildrenListing, ApplicationError> {
    list_directory_children_at_path_paged(root, relative_path, None, None)
}

/// Paginated variant of [`list_directory_children_at_path`].
///
/// Combined logical order is `directories` (sorted with [`natural_cmp`]) first,
/// followed by `files` (sorted with [`natural_cmp`]). Cursors use `"d:<path>"`
/// for directories and `"f:<path>"` for files.
pub fn list_directory_children_at_path_paged(
    root: &Path,
    relative_path: &str,
    cursor: Option<&str>,
    limit: Option<usize>,
) -> Result<DirectoryChildrenListing, ApplicationError> {
    if !root.is_dir() {
        return Ok(empty_listing());
    }

    let trimmed = normalize_path(relative_path.trim())
        .trim_matches('/')
        .to_string();
    let target_dir = if trimmed.is_empty() {
        root.to_path_buf()
    } else {
        let relative = Path::new(&trimmed);
        if relative.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        }) {
            return Err(ApplicationError::bad_request("Invalid path"));
        }
        root.join(&trimmed)
    };

    if !target_dir.is_dir() {
        if trimmed.is_empty() {
            return Ok(empty_listing());
        }
        return Err(ApplicationError::not_found(format!(
            "Directory not found: {}",
            target_dir.display()
        )));
    }

    scan_single_directory(root, &target_dir, cursor, limit)
}

fn classify_dir_entry(entry: &std::fs::DirEntry) -> Option<bool> {
    let file_type = entry.file_type().ok()?;
    if file_type.is_dir() {
        return Some(true);
    }
    if file_type.is_file() {
        return Some(false);
    }
    if !file_type.is_symlink() {
        return None;
    }
    let metadata = std::fs::metadata(entry.path()).ok()?;
    if metadata.is_dir() {
        Some(true)
    } else if metadata.is_file() {
        Some(false)
    } else {
        None
    }
}

fn parse_cursor(cursor: Option<&str>) -> Result<Option<(bool, &str)>, ApplicationError> {
    let Some(raw) = cursor.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if let Some(dir_path) = raw.strip_prefix("d:") {
        Ok(Some((true, dir_path)))
    } else if let Some(file_path) = raw.strip_prefix("f:") {
        Ok(Some((false, file_path)))
    } else {
        Err(ApplicationError::bad_request(format!(
            "Invalid cursor format: {raw}"
        )))
    }
}

fn scan_single_directory(
    root: &Path,
    target_dir: &Path,
    cursor: Option<&str>,
    limit: Option<usize>,
) -> Result<DirectoryChildrenListing, ApplicationError> {
    let parsed_cursor = parse_cursor(cursor)?;
    let mut files = Vec::new();
    let mut directories = Vec::new();
    let mut gitignored_files = Vec::new();
    let mut gitignored_directories = Vec::new();
    let repo = discover_repo(root);
    let sparse_filter = repo.as_ref().and_then(SparseCheckoutFilter::from_repo);
    let sparse_checkout_active = sparse_filter.is_some();
    let repo_prefix = if sparse_checkout_active {
        repo.as_ref()
            .map(|r| repo_root_prefix(r, root))
            .unwrap_or_default()
    } else {
        String::new()
    };

    let read_dir = std::fs::read_dir(target_dir).map_err(|error| {
        ApplicationError::internal(format!("Failed to read directory: {error}"))
    })?;

    for entry in read_dir {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(is_dir) = classify_dir_entry(&entry) else {
            continue;
        };
        let Some(relative) = relative_from_root(root, &entry.path()) else {
            continue;
        };

        if is_dir {
            if should_skip_dir(&name) {
                continue;
            }
        } else if name == ".DS_Store" {
            continue;
        }

        if let Some(ref filter) = sparse_filter {
            let repo_rel = if repo_prefix.is_empty() {
                relative.as_str().to_string()
            } else {
                format!("{repo_prefix}/{relative}")
            };
            if !filter.allows(&repo_rel, is_dir) {
                continue;
            }
        }

        if is_dir {
            directories.push(relative.clone());
            if path_is_gitignored(repo.as_ref(), &relative) {
                gitignored_directories.push(relative);
            }
        } else {
            files.push(relative.clone());
            if path_is_gitignored(repo.as_ref(), &relative) {
                gitignored_files.push(relative);
            }
        }
    }

    directories.sort_by(|a, b| natural_cmp(a, b));
    directories.dedup();
    files.sort_by(|a, b| natural_cmp(a, b));
    files.dedup();
    gitignored_directories.sort_by(|a, b| natural_cmp(a, b));
    gitignored_directories.dedup();
    gitignored_files.sort_by(|a, b| natural_cmp(a, b));
    gitignored_files.dedup();

    let total_count = directories.len() + files.len();

    // Apply cursor filter in combined `[directories..., files...]` order.
    if let Some((cursor_is_dir, cursor_path)) = parsed_cursor {
        if cursor_is_dir {
            directories.retain(|dir| natural_cmp(dir, cursor_path) == Ordering::Greater);
        } else {
            directories.clear();
            files.retain(|file| natural_cmp(file, cursor_path) == Ordering::Greater);
        }
    }

    let (truncated, next_cursor) = if let Some(raw_limit) = limit {
        let max_items = raw_limit.clamp(1, MAX_FILES);
        let remaining_total = directories.len() + files.len();
        let take_dirs = directories.len().min(max_items);
        directories.truncate(take_dirs);
        let remaining_quota = max_items.saturating_sub(take_dirs);
        files.truncate(remaining_quota);

        let is_truncated = remaining_total > max_items;
        let cursor_out = if is_truncated {
            if let Some(last_file) = files.last() {
                Some(format!("f:{last_file}"))
            } else {
                directories.last().map(|last_dir| format!("d:{last_dir}"))
            }
        } else {
            None
        };
        (is_truncated, cursor_out)
    } else {
        let dirs_truncated = directories.len() > MAX_DIRECTORIES;
        let files_truncated = files.len() > MAX_FILES;
        if dirs_truncated {
            directories.truncate(MAX_DIRECTORIES);
        }
        if files_truncated {
            files.truncate(MAX_FILES);
        }
        let is_truncated = dirs_truncated || files_truncated;
        let cursor_out = if dirs_truncated {
            directories.last().map(|last_dir| format!("d:{last_dir}"))
        } else if files_truncated {
            files.last().map(|last_file| format!("f:{last_file}"))
        } else {
            None
        };
        (is_truncated, cursor_out)
    };

    gitignored_files.retain(|path| {
        files
            .binary_search_by(|item| natural_cmp(item, path))
            .is_ok()
    });
    gitignored_directories.retain(|path| {
        directories
            .binary_search_by(|item| natural_cmp(item, path))
            .is_ok()
    });

    Ok(DirectoryChildrenListing {
        files,
        directories,
        gitignored_files,
        gitignored_directories,
        truncated,
        next_cursor,
        total_count,
        sparse_checkout_active,
    })
}

pub fn walk_file_tree(
    root: &Path,
    max_depth: u32,
    depth: u32,
    git_map: &std::collections::HashMap<std::path::PathBuf, String>,
) -> Result<Vec<serde_json::Value>, ApplicationError> {
    if depth >= max_depth {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    let mut dir_entries: Vec<std::fs::DirEntry> = std::fs::read_dir(root)
        .map_err(internal_error)?
        .filter_map(Result::ok)
        .collect();
    dir_entries.sort_by(|left, right| {
        let left_dir = left
            .file_type()
            .map(|file_type| file_type.is_dir())
            .unwrap_or(false);
        let right_dir = right
            .file_type()
            .map(|file_type| file_type.is_dir())
            .unwrap_or(false);
        match (left_dir, right_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => left.file_name().cmp(&right.file_name()),
        }
    });
    for entry in dir_entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let is_dir = path.is_dir();
        if is_dir && should_skip_dir(&name) {
            continue;
        }
        let children = if is_dir && !is_special_dir(&name) && depth + 1 < max_depth {
            Some(walk_file_tree(&path, max_depth, depth + 1, git_map)?)
        } else if is_dir {
            Some(Vec::new())
        } else {
            None
        };
        let git_status = if is_dir {
            children.as_ref().and_then(|child_entries| {
                child_entries.iter().find_map(|child| {
                    if child
                        .get("git_status")
                        .and_then(serde_json::Value::as_str)
                        .is_some()
                    {
                        Some("modified".to_string())
                    } else {
                        None
                    }
                })
            })
        } else {
            git_map.get(&path).cloned()
        };
        entries.push(serde_json::json!({
            "name": name,
            "path": path.to_string_lossy(),
            "is_dir": is_dir,
            "children": children,
            "git_status": git_status,
        }));
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{
        list_directory_children_at_path, list_directory_children_at_path_paged, natural_cmp,
    };

    fn create_temp_dir(prefix: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("dimo-host-listing-{prefix}-{unique}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn rejects_parent_relative_path() {
        let root = create_temp_dir("reject-parent");
        let error = list_directory_children_at_path(&root, "../outside").unwrap_err();
        let _ = fs::remove_dir_all(&root);
        assert!(error.to_string().contains("Invalid path"));
    }

    #[test]
    fn nested_listing_returns_root_relative_direct_children() {
        let root = create_temp_dir("single-dir");
        fs::create_dir_all(root.join("src").join("nested")).unwrap();
        fs::write(root.join("src").join("main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("src").join(".DS_Store"), "ignored").unwrap();

        let listing = list_directory_children_at_path(&root, "src").unwrap();
        let _ = fs::remove_dir_all(&root);

        assert_eq!(listing.files, vec!["src/main.rs"]);
        assert_eq!(listing.directories, vec!["src/nested"]);
        assert!(!listing.truncated);
    }

    #[test]
    fn root_scan_lists_direct_children_only() {
        let root = create_temp_dir("root-nested");
        fs::create_dir_all(root.join("assets").join("icons")).unwrap();
        fs::write(root.join("assets").join("logo.png"), "").unwrap();
        fs::write(root.join("README.md"), "").unwrap();
        fs::create_dir_all(root.join(".claude")).unwrap();

        let listing = list_directory_children_at_path(&root, "").unwrap();
        let _ = fs::remove_dir_all(&root);

        assert_eq!(listing.files, vec!["README.md"]);
        assert_eq!(listing.directories, vec![".claude", "assets"]);
        assert!(!listing.truncated);
    }

    #[test]
    fn root_scan_keeps_later_sibling_directories() {
        let root = create_temp_dir("root-siblings");
        fs::create_dir_all(root.join("aaa").join("nested")).unwrap();
        for index in 0..80 {
            fs::write(root.join("aaa").join(format!("f{index}.txt")), "").unwrap();
        }
        fs::create_dir_all(root.join("zzz")).unwrap();
        fs::write(root.join("zzz").join("keep.txt"), "").unwrap();

        let listing = list_directory_children_at_path(&root, "").unwrap();
        let _ = fs::remove_dir_all(&root);

        assert_eq!(listing.directories, vec!["aaa", "zzz"]);
        assert!(listing.files.is_empty());
        assert!(!listing.truncated);
    }

    #[test]
    fn root_scan_lists_special_directory_without_recursing_into_it() {
        let root = create_temp_dir("root-special");
        fs::create_dir_all(root.join("node_modules").join("pkg")).unwrap();
        fs::write(root.join("node_modules").join("pkg").join("index.js"), "").unwrap();
        fs::write(root.join("app.ts"), "").unwrap();

        let listing = list_directory_children_at_path(&root, "").unwrap();
        let _ = fs::remove_dir_all(&root);

        assert!(listing.files.contains(&"app.ts".to_string()));
        assert!(listing.directories.contains(&"node_modules".to_string()));
        assert!(
            !listing
                .files
                .iter()
                .any(|path| path.contains("node_modules/"))
        );
        assert!(
            !listing
                .directories
                .iter()
                .any(|path| path == "node_modules/pkg")
        );
    }

    #[test]
    fn missing_root_returns_empty_listing() {
        let listing =
            list_directory_children_at_path(Path::new("/definitely-missing-dimo-listing"), "")
                .unwrap();
        assert_eq!(listing, super::empty_listing());
    }

    #[test]
    fn root_scan_marks_gitignored_paths() {
        let root = create_temp_dir("gitignore");
        let _repo = git2::Repository::init(&root).unwrap();
        fs::write(root.join(".gitignore"), "secret.log\nignored-dir/\n").unwrap();
        fs::write(root.join("secret.log"), "hidden").unwrap();
        fs::write(root.join("visible.txt"), "ok").unwrap();
        fs::create_dir_all(root.join("ignored-dir")).unwrap();
        fs::write(root.join("ignored-dir").join("a.txt"), "hidden").unwrap();

        let listing = list_directory_children_at_path(&root, "").unwrap();
        let _ = fs::remove_dir_all(&root);

        assert!(listing.files.contains(&"secret.log".to_string()));
        assert!(listing.gitignored_files.contains(&"secret.log".to_string()));
        assert!(listing.directories.contains(&"ignored-dir".to_string()));
        assert!(
            listing
                .gitignored_directories
                .contains(&"ignored-dir".to_string())
        );
        assert!(
            !listing
                .gitignored_files
                .contains(&"visible.txt".to_string())
        );
    }

    #[cfg(unix)]
    #[test]
    fn lists_symlink_directories_as_folders() {
        let root = create_temp_dir("symlink-dir");
        fs::create_dir_all(root.join("real-folder")).unwrap();
        fs::write(root.join("real-folder").join("inside.txt"), "").unwrap();
        std::os::unix::fs::symlink(root.join("real-folder"), root.join("linked-folder")).unwrap();

        let listing = list_directory_children_at_path(&root, "").unwrap();
        let _ = fs::remove_dir_all(&root);

        assert!(listing.directories.contains(&"real-folder".to_string()));
        assert!(listing.directories.contains(&"linked-folder".to_string()));
        assert!(!listing.files.iter().any(|path| path == "linked-folder"));
    }

    #[test]
    fn natural_sort_orders_numeric_runs_and_case_correctly() {
        let mut items = vec![
            "file100.ts",
            "file9.ts",
            "file99.ts",
            "file2.ts",
            "file10.ts",
            "alpha.ts",
            "Alpha.ts",
            "Beta.ts",
        ];
        items.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            items,
            vec![
                "Alpha.ts",
                "alpha.ts",
                "Beta.ts",
                "file2.ts",
                "file9.ts",
                "file10.ts",
                "file99.ts",
                "file100.ts",
            ]
        );

        let root = create_temp_dir("natural-sort");
        for name in ["file100.ts", "file9.ts", "file99.ts", "file2.ts"] {
            fs::write(root.join(name), "").unwrap();
        }
        let listing = list_directory_children_at_path(&root, "").unwrap();
        let _ = fs::remove_dir_all(&root);

        assert_eq!(
            listing.files,
            vec!["file2.ts", "file9.ts", "file99.ts", "file100.ts"]
        );
        assert_eq!(listing.total_count, 4);
    }

    #[test]
    fn cursor_pagination_spans_directories_and_files_cleanly() {
        let root = create_temp_dir("cursor-paging");
        fs::create_dir_all(root.join("dir2")).unwrap();
        fs::create_dir_all(root.join("dir10")).unwrap();
        fs::create_dir_all(root.join("dir1")).unwrap();
        fs::write(root.join("file10.txt"), "").unwrap();
        fs::write(root.join("file2.txt"), "").unwrap();
        fs::write(root.join("file1.txt"), "").unwrap();

        // Page 1: limit 2 -> [dir1, dir2]
        let p1 = list_directory_children_at_path_paged(&root, "", None, Some(2)).unwrap();
        assert_eq!(p1.total_count, 6);
        assert_eq!(p1.directories, vec!["dir1", "dir2"]);
        assert!(p1.files.is_empty());
        assert!(p1.truncated);
        assert_eq!(p1.next_cursor.as_deref(), Some("d:dir2"));

        // Page 2: crosses dir -> file boundary -> [dir10, file1.txt]
        let p2 =
            list_directory_children_at_path_paged(&root, "", p1.next_cursor.as_deref(), Some(2))
                .unwrap();
        assert_eq!(p2.total_count, 6);
        assert_eq!(p2.directories, vec!["dir10"]);
        assert_eq!(p2.files, vec!["file1.txt"]);
        assert!(p2.truncated);
        assert_eq!(p2.next_cursor.as_deref(), Some("f:file1.txt"));

        // Page 3: remaining files -> [file2.txt, file10.txt]
        let p3 =
            list_directory_children_at_path_paged(&root, "", p2.next_cursor.as_deref(), Some(2))
                .unwrap();
        assert_eq!(p3.total_count, 6);
        assert!(p3.directories.is_empty());
        assert_eq!(p3.files, vec!["file2.txt", "file10.txt"]);
        assert!(!p3.truncated);
        assert_eq!(p3.next_cursor, None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sparse_checkout_filters_cone_and_simple_prefixes_and_fails_open() {
        // Cone mode test
        let root = create_temp_dir("sparse-cone");
        let repo = git2::Repository::init(&root).unwrap();
        repo.config()
            .unwrap()
            .set_bool("core.sparseCheckout", true)
            .unwrap();
        let sparse_file = repo.path().join("info").join("sparse-checkout");
        fs::create_dir_all(sparse_file.parent().unwrap()).unwrap();
        fs::write(
            &sparse_file,
            "/*\n!/*/\n/packages/\n!/packages/*/\n/packages/app/\n",
        )
        .unwrap();

        fs::write(root.join("README.md"), "root file").unwrap();
        fs::create_dir_all(root.join("packages/app/src")).unwrap();
        fs::create_dir_all(root.join("packages/other")).unwrap();
        fs::create_dir_all(root.join("unrelated")).unwrap();
        fs::write(root.join("packages/pkg.json"), "{}").unwrap();
        fs::write(root.join("packages/app/index.ts"), "").unwrap();

        let root_listing = list_directory_children_at_path(&root, "").unwrap();
        assert!(root_listing.sparse_checkout_active);
        assert_eq!(root_listing.directories, vec!["packages"]);
        assert_eq!(root_listing.files, vec!["README.md"]);

        let pkg_listing = list_directory_children_at_path(&root, "packages").unwrap();
        assert!(pkg_listing.sparse_checkout_active);
        assert_eq!(pkg_listing.directories, vec!["packages/app"]);
        assert_eq!(pkg_listing.files, vec!["packages/pkg.json"]);

        let app_listing = list_directory_children_at_path(&root, "packages/app").unwrap();
        assert!(app_listing.sparse_checkout_active);
        assert_eq!(app_listing.directories, vec!["packages/app/src"]);
        assert_eq!(app_listing.files, vec!["packages/app/index.ts"]);

        // Empty sparse-checkout file must fail open
        fs::write(&sparse_file, "# empty\n").unwrap();
        let open_listing = list_directory_children_at_path(&root, "").unwrap();
        assert!(!open_listing.sparse_checkout_active);
        assert_eq!(open_listing.directories, vec!["packages", "unrelated"]);

        // Simple non-cone prefixes: keeps matching prefix, ancestor dir, and excludes siblings
        fs::write(&sparse_file, "packages/app/\nREADME.md\n").unwrap();
        let non_cone_root = list_directory_children_at_path(&root, "").unwrap();
        assert!(non_cone_root.sparse_checkout_active);
        assert_eq!(non_cone_root.directories, vec!["packages"]);
        assert_eq!(non_cone_root.files, vec!["README.md"]);

        let non_cone_pkg = list_directory_children_at_path(&root, "packages").unwrap();
        assert!(non_cone_pkg.sparse_checkout_active);
        assert_eq!(non_cone_pkg.directories, vec!["packages/app"]);
        assert!(non_cone_pkg.files.is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
