use std::{
    cmp::Ordering as CmpOrdering,
    collections::{BinaryHeap, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use db::models::project::{SearchMatchType, SearchResult};
use futures::StreamExt;
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use ts_rs::TS;

use crate::services::filesystem_watcher::{self, should_skip_dir};

/// Maximum indexed entries retained in memory per `(repo, SearchMode)`.
pub const MAX_INDEX_ENTRIES: usize = 100_000;
/// Maximum simultaneously cached repositories per `FileSearchService` instance.
const MAX_INDEXED_REPOS: usize = 16;
/// Maximum search results returned per query.
const MAX_SEARCH_RESULTS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum SearchMode {
    #[default]
    TaskForm,
    Settings,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchQuery {
    pub q: String,
    #[serde(default)]
    pub mode: SearchMode,
}

#[derive(Debug, Clone)]
struct IndexedEntry {
    /// Stored only when the lowercased relative path differs from the `IndexMap` key.
    path_lower_override: Option<Box<str>>,
    file_name_start: u32,
    parent_start: u32,
    parent_end: u32,
    is_file: bool,
}

impl IndexedEntry {
    fn from_relative(relative: &str, is_file: bool) -> Self {
        let path_lower_override = if relative.is_ascii() {
            if relative.bytes().any(|b| b.is_ascii_uppercase()) {
                Some(relative.to_ascii_lowercase().into_boxed_str())
            } else {
                None
            }
        } else {
            let lower = relative.to_lowercase();
            if lower == relative {
                None
            } else {
                Some(lower.into_boxed_str())
            }
        };

        let path_lower: &str = path_lower_override.as_deref().unwrap_or(relative);
        let (parent_start, parent_end, file_name_start) = match path_lower.rfind('/') {
            Some(slash) => {
                let parent = &path_lower[..slash];
                let p_start = parent.rfind('/').map_or(0, |idx| idx + 1);
                (p_start, slash, slash + 1)
            }
            None => (0, 0, 0),
        };

        Self {
            path_lower_override,
            file_name_start: u32::try_from(file_name_start).unwrap_or(u32::MAX),
            parent_start: u32::try_from(parent_start).unwrap_or(u32::MAX),
            parent_end: u32::try_from(parent_end).unwrap_or(u32::MAX),
            is_file,
        }
    }

    #[inline]
    fn path_lower<'a>(&'a self, key: &'a str) -> &'a str {
        self.path_lower_override.as_deref().unwrap_or(key)
    }

    #[inline]
    fn file_name_lower<'a>(&'a self, key: &'a str) -> &'a str {
        let lower = self.path_lower(key);
        let start = (self.file_name_start as usize).min(lower.len());
        &lower[start..]
    }

    #[inline]
    fn parent_name_lower<'a>(&'a self, key: &'a str) -> &'a str {
        let lower = self.path_lower(key);
        let start = (self.parent_start as usize).min(lower.len());
        let end = (self.parent_end as usize).clamp(start, lower.len());
        &lower[start..end]
    }
}

type IndexMap = HashMap<Box<str>, IndexedEntry>;

struct RepoIndex {
    items: Arc<RwLock<IndexMap>>,
    last_accessed: AtomicU64,
    watcher_task: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for RepoIndex {
    fn drop(&mut self) {
        if let Some(handle) = self
            .watcher_task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            handle.abort();
        }
    }
}

#[derive(Default)]
struct FileSearchCache {
    indexes: Mutex<HashMap<(PathBuf, SearchMode), Arc<RepoIndex>>>,
    access_clock: AtomicU64,
}

impl FileSearchCache {
    fn tick(&self) -> u64 {
        self.access_clock.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn get(&self, key: &(PathBuf, SearchMode)) -> Option<Arc<RepoIndex>> {
        let guard = self
            .indexes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = guard.get(key).cloned();
        if let Some(ref idx) = entry {
            idx.last_accessed.store(self.tick(), Ordering::Relaxed);
        }
        entry
    }

    fn insert(&self, key: (PathBuf, SearchMode), entry: Arc<RepoIndex>) -> Arc<RepoIndex> {
        let mut guard = self
            .indexes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = guard.get(&key) {
            existing.last_accessed.store(self.tick(), Ordering::Relaxed);
            return Arc::clone(existing);
        }
        if guard.len() >= MAX_INDEXED_REPOS
            && let Some(evict_key) = guard
                .iter()
                .min_by_key(|(_, idx)| idx.last_accessed.load(Ordering::Relaxed))
                .map(|(k, _)| k.clone())
        {
            guard.remove(&evict_key);
        }
        entry.last_accessed.store(self.tick(), Ordering::Relaxed);
        guard.insert(key, Arc::clone(&entry));
        entry
    }
}

#[derive(Clone)]
pub struct FileSearchService {
    cache: Arc<FileSearchCache>,
}

impl Default for FileSearchService {
    fn default() -> Self {
        Self::new()
    }
}

impl FileSearchService {
    pub fn new() -> Self {
        Self {
            cache: Arc::new(FileSearchCache::default()),
        }
    }

    /// Evicts any cached indexes (and aborts their watcher tasks, releasing
    /// `ReadDirectoryChangesW` OS handles on Windows) whose root equals or lives
    /// inside `root`.
    pub fn evict_path(&self, root: &Path) -> usize {
        let canonical = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let norm_root = utils::path::normalize_windows_extended_path_prefix(&canonical);
        let mut guard = self
            .cache
            .indexes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let to_remove: Vec<(PathBuf, SearchMode)> = guard
            .keys()
            .filter(|(cached_root, _)| {
                filesystem_watcher::strip_root_prefix(cached_root, &norm_root).is_some()
            })
            .cloned()
            .collect();
        let count = to_remove.len();
        for key in to_remove {
            guard.remove(&key);
        }
        count
    }

    pub async fn search_repo(
        &self,
        repo_path: &Path,
        query: &str,
        mode: SearchMode,
    ) -> Result<Vec<SearchResult>, String> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }

        let repo_path_owned = repo_path.to_path_buf();
        let canonical_root = tokio::task::spawn_blocking(move || {
            if !repo_path_owned.exists() {
                return Err(format!("Path not found: {}", repo_path_owned.display()));
            }
            Ok(dunce::canonicalize(&repo_path_owned).unwrap_or(repo_path_owned))
        })
        .await
        .map_err(|error| error.to_string())??;

        let index = self.get_or_build_index(canonical_root, mode).await?;
        let query_lower = query.to_lowercase();
        let items = Arc::clone(&index.items);

        // Offload in-memory fuzzy scan onto a blocking thread so large indexes
        // (up to 100k entries) never stall Tokio async workers.
        tokio::task::spawn_blocking(move || {
            let guard = items
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match_entries(&guard, &query_lower)
        })
        .await
        .map_err(|error| error.to_string())
    }

    async fn get_or_build_index(
        &self,
        canonical_root: PathBuf,
        mode: SearchMode,
    ) -> Result<Arc<RepoIndex>, String> {
        let key = (canonical_root.clone(), mode);
        if let Some(existing) = self.cache.get(&key) {
            return Ok(existing);
        }

        let root_for_init = canonical_root.clone();
        let (watcher_components, initial_items) = tokio::task::spawn_blocking(move || {
            // Start the OS watcher BEFORE walking the directory tree so any file created
            // during or immediately after the initial walk is guaranteed to be observed
            // with zero blind window.
            let watcher = filesystem_watcher::async_watcher(root_for_init.clone()).ok();
            let items = build_repo_index(&root_for_init, mode);
            (watcher, items)
        })
        .await
        .map_err(|error| error.to_string())?;

        let items = Arc::new(RwLock::new(initial_items));
        let index = Arc::new(RepoIndex {
            items: Arc::clone(&items),
            last_accessed: AtomicU64::new(0),
            watcher_task: Mutex::new(None),
        });

        let installed = self.cache.insert(key, Arc::clone(&index));
        if Arc::ptr_eq(&installed, &index)
            && let Some(components) = watcher_components
        {
            let task = spawn_index_watcher(components, mode, Arc::downgrade(&items));
            *installed
                .watcher_task
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(task);
        }

        Ok(installed)
    }
}

fn should_skip_entry_name(name: &str, mode: SearchMode) -> bool {
    if should_skip_dir(name) {
        return true;
    }
    match mode {
        SearchMode::Settings => {
            matches!(name, ".git" | "node_modules" | "target" | "dist" | "build")
        }
        SearchMode::TaskForm => matches!(name, ".git" | "node_modules" | "target"),
    }
}

fn relative_path_has_skipped_component(relative: &str, mode: SearchMode) -> bool {
    relative
        .split('/')
        .any(|segment| !segment.is_empty() && should_skip_entry_name(segment, mode))
}

/// Walk `repo_path` into a bounded in-memory index, gracefully skipping any
/// `PermissionDenied`, broken symlinks, or transient errors without aborting.
fn build_repo_index(repo_path: &Path, mode: SearchMode) -> IndexMap {
    let mut builder = WalkBuilder::new(repo_path);
    builder.follow_links(false).hidden(false);

    match mode {
        SearchMode::Settings => {
            builder
                .git_ignore(false)
                .git_global(false)
                .git_exclude(false);
        }
        SearchMode::TaskForm => {
            builder.git_ignore(true).git_global(true).git_exclude(true);
        }
    }

    builder.filter_entry(move |entry| {
        if entry.depth() == 0 {
            return true;
        }
        let Some(name) = entry.file_name().to_str() else {
            return true;
        };
        !should_skip_entry_name(name, mode)
    });

    let mut items = HashMap::new();
    for entry_res in builder.build() {
        let entry = match entry_res {
            Ok(entry) => entry,
            Err(err) => {
                // Never abort the entire search on PermissionDenied, broken symlinks,
                // or transient directory races; skip the failing entry cleanly.
                tracing::debug!(
                    repo = %repo_path.display(),
                    error = %err,
                    "file_search: skipping unreadable entry during index walk"
                );
                continue;
            }
        };

        let path = entry.path();
        if path == repo_path {
            continue;
        }

        let Ok(relative) = path.strip_prefix(repo_path) else {
            continue;
        };
        let relative_str = relative.to_string_lossy().replace('\\', "/");
        if relative_str.is_empty() {
            continue;
        }

        let is_file = entry.file_type().map_or_else(
            || std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()),
            |ft| ft.is_file(),
        );
        let indexed = IndexedEntry::from_relative(&relative_str, is_file);
        items.insert(relative_str.into_boxed_str(), indexed);

        if items.len() >= MAX_INDEX_ENTRIES {
            tracing::debug!(
                repo = %repo_path.display(),
                cap = MAX_INDEX_ENTRIES,
                "file_search: reached in-memory index entry cap"
            );
            break;
        }
    }

    items
}

fn spawn_index_watcher(
    watcher_components: filesystem_watcher::WatcherComponents,
    mode: SearchMode,
    items_weak: std::sync::Weak<RwLock<IndexMap>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let (_handle, mut rx, watched_root) = watcher_components;

        while let Some(batch_res) = rx.next().await {
            let Some(items_arc) = items_weak.upgrade() else {
                break;
            };

            let events = match batch_res {
                Ok(events) if !events.is_empty() => events,
                Ok(_) => continue,
                Err(_) => {
                    // On watcher error, rebuild cleanly.
                    let root_for_rebuild = watched_root.clone();
                    if let Ok(rebuilt) = tokio::task::spawn_blocking(move || {
                        build_repo_index(&root_for_rebuild, mode)
                    })
                    .await
                    {
                        *items_arc
                            .write()
                            .unwrap_or_else(|poisoned| poisoned.into_inner()) = rebuilt;
                    }
                    continue;
                }
            };

            if filesystem_watcher::is_rescan_batch(&events) {
                let root_for_rebuild = watched_root.clone();
                if let Ok(rebuilt) =
                    tokio::task::spawn_blocking(move || build_repo_index(&root_for_rebuild, mode))
                        .await
                {
                    *items_arc
                        .write()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = rebuilt;
                }
                continue;
            }

            // Collect raw changed paths and resolve metadata off the async worker thread.
            let changed_paths: Vec<PathBuf> =
                events.into_iter().flat_map(|ev| ev.event.paths).collect();
            let root_for_delta = watched_root.clone();
            let items_for_delta = Arc::clone(&items_arc);
            let _ = tokio::task::spawn_blocking(move || {
                let deltas = compute_incremental_deltas(&root_for_delta, mode, changed_paths);
                if deltas.is_empty() {
                    return;
                }
                let mut guard = items_for_delta
                    .write()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                apply_index_deltas(&mut guard, deltas);
            })
            .await;
        }
    })
}

fn flush_removed_dir_prefixes(guard: &mut IndexMap, prefixes: &mut Vec<String>) {
    if prefixes.is_empty() {
        return;
    }
    guard.retain(|k, _| !prefixes.iter().any(|prefix| k.starts_with(prefix.as_str())));
    prefixes.clear();
}

fn apply_index_deltas(guard: &mut IndexMap, deltas: Vec<IndexDelta>) {
    let mut removed_dir_prefixes: Vec<String> = Vec::new();
    for delta in deltas {
        match delta {
            IndexDelta::Upsert { path, entry } => {
                if !removed_dir_prefixes.is_empty()
                    && (guard.len() >= MAX_INDEX_ENTRIES
                        || removed_dir_prefixes
                            .iter()
                            .any(|prefix| path.starts_with(prefix.as_str())))
                {
                    flush_removed_dir_prefixes(guard, &mut removed_dir_prefixes);
                }
                if guard.contains_key(path.as_str()) || guard.len() < MAX_INDEX_ENTRIES {
                    guard.insert(path.into_boxed_str(), entry);
                }
            }
            IndexDelta::Remove(rel_path) => {
                let removed = guard.remove(rel_path.as_str());
                // Skip prefix scans completely when removing a known file key.
                if removed.is_none_or(|entry| !entry.is_file) {
                    removed_dir_prefixes.push(format!("{rel_path}/"));
                }
            }
        }
    }
    flush_removed_dir_prefixes(guard, &mut removed_dir_prefixes);
}

enum IndexDelta {
    Upsert { path: String, entry: IndexedEntry },
    Remove(String),
}

fn compute_incremental_deltas(
    watched_root: &Path,
    mode: SearchMode,
    paths: Vec<PathBuf>,
) -> Vec<IndexDelta> {
    let mut deltas = Vec::with_capacity(paths.len());
    let mut emitted_upserts = 0usize;
    for raw_path in paths {
        let resolved = dunce::canonicalize(&raw_path).unwrap_or(raw_path);
        let canonical = utils::path::normalize_windows_extended_path_prefix(resolved);
        let Some(relative) = filesystem_watcher::strip_root_prefix(&canonical, watched_root) else {
            continue;
        };
        let rel_str = relative.to_string_lossy().replace('\\', "/");
        if rel_str.is_empty() || relative_path_has_skipped_component(&rel_str, mode) {
            continue;
        }
        match std::fs::symlink_metadata(&canonical) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    // Verify symlink target is readable without aborting on broken links.
                    if let Ok(target_meta) = std::fs::metadata(&canonical) {
                        if emitted_upserts < MAX_INDEX_ENTRIES {
                            let entry =
                                IndexedEntry::from_relative(&rel_str, target_meta.is_file());
                            deltas.push(IndexDelta::Upsert {
                                path: rel_str,
                                entry,
                            });
                            emitted_upserts += 1;
                        }
                    } else {
                        deltas.push(IndexDelta::Remove(rel_str));
                    }
                } else if meta.is_dir() {
                    if emitted_upserts < MAX_INDEX_ENTRIES {
                        let entry = IndexedEntry::from_relative(&rel_str, false);
                        deltas.push(IndexDelta::Upsert {
                            path: rel_str,
                            entry,
                        });
                        emitted_upserts += 1;
                    }
                    // Walk newly created or renamed directories so nested files are indexed
                    // even when the OS watcher only emits the top-level directory event.
                    if emitted_upserts < MAX_INDEX_ENTRIES {
                        let remaining_budget = MAX_INDEX_ENTRIES - emitted_upserts;
                        let nested = walk_subdirectory_entries(
                            watched_root,
                            &canonical,
                            mode,
                            remaining_budget,
                        );
                        emitted_upserts += nested.len();
                        deltas.extend(
                            nested
                                .into_iter()
                                .map(|(path, entry)| IndexDelta::Upsert { path, entry }),
                        );
                    }
                } else if emitted_upserts < MAX_INDEX_ENTRIES {
                    let entry = IndexedEntry::from_relative(&rel_str, meta.is_file());
                    deltas.push(IndexDelta::Upsert {
                        path: rel_str,
                        entry,
                    });
                    emitted_upserts += 1;
                }
            }
            Err(_) => {
                deltas.push(IndexDelta::Remove(rel_str));
            }
        }
    }
    deltas
}

fn walk_subdirectory_entries(
    watched_root: &Path,
    dir: &Path,
    mode: SearchMode,
    budget: usize,
) -> Vec<(String, IndexedEntry)> {
    if budget == 0 {
        return Vec::new();
    }
    let mut builder = WalkBuilder::new(dir);
    builder.follow_links(false).hidden(false);
    match mode {
        SearchMode::Settings => {
            builder
                .git_ignore(false)
                .git_global(false)
                .git_exclude(false);
        }
        SearchMode::TaskForm => {
            builder.git_ignore(true).git_global(true).git_exclude(true);
        }
    }
    builder.filter_entry(move |entry| {
        if entry.depth() == 0 {
            return true;
        }
        let Some(name) = entry.file_name().to_str() else {
            return true;
        };
        !should_skip_entry_name(name, mode)
    });

    let mut out = Vec::new();
    for entry_res in builder.build() {
        let Ok(entry) = entry_res else {
            continue;
        };
        let path = entry.path();
        if path == dir {
            continue;
        }
        let Some(relative) = filesystem_watcher::strip_root_prefix(path, watched_root) else {
            continue;
        };
        let rel_str = relative.to_string_lossy().replace('\\', "/");
        if rel_str.is_empty() || relative_path_has_skipped_component(&rel_str, mode) {
            continue;
        }
        let is_file = entry.file_type().map_or_else(
            || std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()),
            |ft| ft.is_file(),
        );
        let entry = IndexedEntry::from_relative(&rel_str, is_file);
        out.push((rel_str, entry));
        if out.len() >= budget {
            break;
        }
    }
    out
}

struct RankedMatch<'a> {
    path: &'a str,
    is_file: bool,
    match_type: SearchMatchType,
    score: i64,
}

impl PartialEq for RankedMatch<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.score == other.score && self.path == other.path
    }
}

impl Eq for RankedMatch<'_> {}

impl Ord for RankedMatch<'_> {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        // Max-heap places the WORST candidate on top so replacing it keeps the
        // best `MAX_SEARCH_RESULTS` entries in O(N log K) with zero String clones.
        other
            .score
            .cmp(&self.score)
            .then_with(|| self.path.len().cmp(&other.path.len()))
            .then_with(|| self.path.cmp(other.path))
    }
}

impl PartialOrd for RankedMatch<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

fn match_entries(items: &IndexMap, query_lower: &str) -> Vec<SearchResult> {
    let mut top_k: BinaryHeap<RankedMatch<'_>> = BinaryHeap::with_capacity(MAX_SEARCH_RESULTS);

    for (path, entry) in items {
        let path: &str = path.as_ref();
        let Some((match_type, score)) = score_entry(path, entry, query_lower) else {
            continue;
        };
        let candidate = RankedMatch {
            path,
            is_file: entry.is_file,
            match_type,
            score,
        };
        if top_k.len() < MAX_SEARCH_RESULTS {
            top_k.push(candidate);
        } else if let Some(mut worst) = top_k.peek_mut()
            && candidate < *worst
        {
            *worst = candidate;
        }
    }

    // `into_sorted_vec` returns ascending `Ord` order = best-to-worst.
    top_k
        .into_sorted_vec()
        .into_iter()
        .map(|m| SearchResult {
            path: m.path.to_owned(),
            is_file: m.is_file,
            match_type: m.match_type,
            score: m.score,
        })
        .collect()
}

fn score_entry(path: &str, entry: &IndexedEntry, query: &str) -> Option<(SearchMatchType, i64)> {
    let file_name_lower = entry.file_name_lower(path);
    // 1. Filename matches (highest priority)
    if file_name_lower == query {
        return Some((SearchMatchType::FileName, 2000));
    }
    if file_name_lower.starts_with(query) {
        let len_bonus = 100i64.saturating_sub(file_name_lower.len() as i64).max(0);
        return Some((SearchMatchType::FileName, 1500 + len_bonus));
    }
    if let Some(pos) = file_name_lower.find(query) {
        let pos_bonus = 100i64.saturating_sub(pos as i64).max(0);
        return Some((SearchMatchType::FileName, 1000 + pos_bonus));
    }
    if let Some(fuzzy) = fuzzy_subsequence_score(file_name_lower, query) {
        return Some((SearchMatchType::FileName, 500 + fuzzy));
    }

    // 2. Immediate parent directory matches
    let parent_name_lower = entry.parent_name_lower(path);
    if !parent_name_lower.is_empty() {
        if parent_name_lower.contains(query) {
            return Some((SearchMatchType::DirectoryName, 300));
        }
        if let Some(fuzzy) = fuzzy_subsequence_score(parent_name_lower, query) {
            return Some((SearchMatchType::DirectoryName, 200 + fuzzy.min(99)));
        }
    }

    // 3. Full relative path matches
    let path_lower = entry.path_lower(path);
    if let Some(pos) = path_lower.find(query) {
        let pos_bonus = 50i64.saturating_sub(pos as i64).max(0);
        return Some((SearchMatchType::FullPath, 100 + pos_bonus));
    }
    if let Some(fuzzy) = fuzzy_subsequence_score(path_lower, query) {
        return Some((SearchMatchType::FullPath, 1 + fuzzy.min(98)));
    }

    None
}

/// Fast zero-allocation fuzzy subsequence scorer operating on pre-lowercased strings.
/// Rewards contiguous character runs and word-boundary matches (`/` `_` `-` `.` ` `).
fn fuzzy_subsequence_score(haystack: &str, needle: &str) -> Option<i64> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }

    let mut score: i64 = 0;
    let mut h_idx = 0usize;
    let mut prev_match: Option<usize> = None;

    for &nc in n {
        let mut found = None;
        while h_idx < h.len() {
            if h[h_idx] == nc {
                found = Some(h_idx);
                break;
            }
            h_idx += 1;
        }
        let pos = found?;
        score += 10;

        if let Some(prev) = prev_match {
            if pos == prev + 1 {
                // Consecutive characters boost
                score += 15;
            } else {
                // Small gap penalty
                let gap = (pos - prev - 1) as i64;
                score -= gap.min(8);
            }
        } else if pos == 0 {
            score += 20;
        }

        // Word-boundary boost (start of string or right after a separator)
        if pos == 0 || matches!(h[pos - 1], b'/' | b'_' | b'-' | b'.' | b' ') {
            score += 12;
        }

        prev_match = Some(pos);
        h_idx = pos + 1;
    }

    Some(score.max(1))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{FileSearchService, SearchMode, build_repo_index};

    #[tokio::test]
    async fn search_reads_the_current_filesystem_state() {
        let repo = tempfile::tempdir().expect("temp repo");
        std::fs::create_dir(repo.path().join("src")).expect("src directory");
        std::fs::write(repo.path().join("src/main.rs"), "fn main() {}").expect("source file");

        let service = FileSearchService::new();
        let results = service
            .search_repo(repo.path(), "main", SearchMode::TaskForm)
            .await
            .expect("search");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].path, "src/main.rs");
    }

    #[tokio::test]
    async fn fuzzy_search_is_sub_10ms_and_updates_incrementally_from_watcher() {
        let repo = tempfile::tempdir().expect("temp repo");
        let src = repo.path().join("src");
        std::fs::create_dir_all(&src).expect("mkdir src");
        for i in 0..400 {
            std::fs::write(src.join(format!("module_{i:03}.rs")), "// mod").expect("write");
        }
        std::fs::write(src.join("file_search_controller.rs"), "// target").expect("write target");

        let service = FileSearchService::new();
        // Prime index.
        let initial = service
            .search_repo(repo.path(), "fsc", SearchMode::TaskForm)
            .await
            .expect("initial fuzzy search");
        assert!(
            initial
                .iter()
                .any(|r| r.path == "src/file_search_controller.rs"),
            "fuzzy subsequence query 'fsc' must match file_search_controller.rs; got {initial:?}"
        );

        // Cached in-memory fuzzy query must complete well under 10ms.
        let started = Instant::now();
        let cached = service
            .search_repo(repo.path(), "fsc", SearchMode::TaskForm)
            .await
            .expect("cached fuzzy search");
        let elapsed = started.elapsed();
        assert!(!cached.is_empty());
        assert!(
            elapsed < Duration::from_millis(10),
            "cached fuzzy search took {elapsed:?}, expected < 10ms"
        );

        // Create a brand new file on disk; watcher should incrementally index it.
        std::fs::write(src.join("brand_new_widget.rs"), "// new").expect("write new file");
        let mut found = false;
        for _ in 0..25 {
            let res = service
                .search_repo(repo.path(), "bnw", SearchMode::TaskForm)
                .await
                .expect("incremental search");
            if res.iter().any(|r| r.path == "src/brand_new_widget.rs") {
                found = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            found,
            "watcher-backed index must incrementally pick up newly created files"
        );
    }

    #[tokio::test]
    async fn search_survives_unreadable_subdir_and_skips_ignored_dirs() {
        let repo = tempfile::tempdir().expect("temp repo");
        std::fs::create_dir_all(repo.path().join("src")).expect("mkdir src");
        std::fs::create_dir_all(repo.path().join("node_modules/pkg")).expect("mkdir nm");
        std::fs::create_dir_all(repo.path().join("target/debug")).expect("mkdir target");
        std::fs::create_dir_all(repo.path().join(".git/objects")).expect("mkdir .git");
        let restricted = repo.path().join("restricted_dir");
        std::fs::create_dir_all(&restricted).expect("mkdir restricted");

        std::fs::write(repo.path().join("src/valid_sibling.rs"), "pub fn ok() {}").expect("write");
        std::fs::write(repo.path().join("node_modules/pkg/valid_sibling.rs"), "").expect("write");
        std::fs::write(repo.path().join("target/debug/valid_sibling.rs"), "").expect("write");
        std::fs::write(repo.path().join(".git/objects/valid_sibling.rs"), "").expect("write");
        std::fs::write(restricted.join("secret.rs"), "").expect("write");

        // Deny read permission on `restricted_dir` using OS ACLs/mode, with a RAII guard
        // that ALWAYS restores permissions so TempDir cleanup succeeds even on panic.
        struct RestoreGuard(std::path::PathBuf);
        impl Drop for RestoreGuard {
            fn drop(&mut self) {
                #[cfg(windows)]
                {
                    let _ = std::process::Command::new("icacls")
                        .arg(&self.0)
                        .args(["/remove:d", "*S-1-1-0"])
                        .output();
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ =
                        std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
                }
            }
        }
        let _restore = RestoreGuard(restricted.clone());
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("icacls")
                .arg(&restricted)
                .args(["/deny", "*S-1-1-0:(R)"])
                .output();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&restricted, std::fs::Permissions::from_mode(0o000));
        }

        // Direct walk & async search must BOTH succeed and return the valid sibling file
        // while skipping ignored directories and the unreadable subdirectory.
        let index = build_repo_index(repo.path(), SearchMode::TaskForm);
        assert!(index.contains_key("src/valid_sibling.rs"));
        assert!(!index.contains_key("node_modules/pkg/valid_sibling.rs"));
        assert!(!index.contains_key("target/debug/valid_sibling.rs"));
        assert!(!index.contains_key(".git/objects/valid_sibling.rs"));

        let service = FileSearchService::new();
        let results = service
            .search_repo(repo.path(), "valid_sibling", SearchMode::TaskForm)
            .await
            .expect("search must not fail when a sibling subdirectory is unreadable");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].path, "src/valid_sibling.rs");
    }

    #[tokio::test]
    async fn evict_path_drops_watcher_and_deltas_handle_renamed_dirs_and_windows_prefixes() {
        let repo = tempfile::tempdir().expect("temp repo");
        let canonical_root = dunce::canonicalize(repo.path()).expect("canonicalize");
        std::fs::create_dir_all(canonical_root.join("src")).expect("mkdir src");
        std::fs::write(canonical_root.join("src/initial.rs"), "fn init() {}").expect("write");

        let service = FileSearchService::new();
        let initial = service
            .search_repo(&canonical_root, "initial", SearchMode::TaskForm)
            .await
            .expect("prime index");
        assert_eq!(initial.len(), 1);

        // Evict cached index + watcher handle so directory deletion can proceed cleanly on Windows.
        assert_eq!(service.evict_path(&canonical_root), 1);
        assert_eq!(service.evict_path(&canonical_root), 0);

        // Newly created / renamed directory must be walked incrementally to index nested files.
        let moved_dir = canonical_root.join("packages").join("newly_moved");
        std::fs::create_dir_all(moved_dir.join("nested")).expect("mkdir moved");
        std::fs::write(
            moved_dir.join("nested").join("deep_widget.ts"),
            "export {};",
        )
        .expect("write nested file");
        let deltas = super::compute_incremental_deltas(
            &canonical_root,
            SearchMode::TaskForm,
            vec![moved_dir.clone()],
        );
        assert!(
            deltas.iter().any(|d| matches!(
                d,
                super::IndexDelta::Upsert { path, entry }
                    if path == "packages/newly_moved/nested/deep_widget.ts" && entry.is_file
            )),
            "directory delta must walk and index nested files"
        );

        // Deleted file reported with Windows `\\?\` prefix must produce IndexDelta::Remove.
        let deleted_extended = std::path::PathBuf::from(format!(
            r"\\?\{}",
            canonical_root.join("src").join("removed_file.rs").display()
        ));
        let remove_deltas = super::compute_incremental_deltas(
            &canonical_root,
            SearchMode::TaskForm,
            vec![deleted_extended],
        );
        assert!(
            remove_deltas
                .iter()
                .any(|d| matches!(d, super::IndexDelta::Remove(p) if p == "src/removed_file.rs")),
            "deleted path with \\\\?\\ prefix must emit IndexDelta::Remove"
        );
    }
}
