#[cfg(not(any(target_os = "windows", target_os = "macos")))]
use std::collections::HashSet;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use futures::channel::mpsc::{Receiver, channel};
use ignore::{
    WalkBuilder,
    gitignore::{Gitignore, GitignoreBuilder},
};
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
use notify::event::RenameMode;
use notify::{
    Config, Event, RecommendedWatcher, RecursiveMode, Watcher,
    event::{CreateKind, EventKind, Flag, ModifyKind, RemoveKind},
};
use notify_debouncer_full::{DebounceEventResult, DebouncedEvent};
use thiserror::Error;
use utils::path::ALWAYS_SKIP_DIRS;

/// Default debounce window for filesystem watcher event coalescing.
const WATCHER_DEBOUNCE: Duration = Duration::from_millis(200);
/// Upper bound on how long a continuous burst can defer flushing.
const WATCHER_MAX_BATCH_WAIT: Duration = Duration::from_millis(800);
/// Maximum distinct dirty paths buffered before coalescing into a single debounced rescan.
const MAX_COALESCED_PATHS: usize = 4_096;
/// Maximum queued errors per batch.
const MAX_COALESCED_ERRORS: usize = 16;

/// Guard keeping the OS filesystem watcher and its coalescing thread alive.
/// Dropping this handle stops the watcher and wakes the coalescer thread for immediate exit.
pub struct WatcherHandle {
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    _watcher: RecommendedWatcher,
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    _watcher: Arc<Mutex<RecommendedWatcher>>,
    coalescer: Arc<EventCoalescer>,
}

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        self.coalescer.close();
    }
}

pub type WatcherComponents = (WatcherHandle, Receiver<DebounceEventResult>, PathBuf);

#[derive(Debug, Error)]
pub enum FilesystemWatcherError {
    #[error(transparent)]
    Notify(#[from] notify::Error),
    #[error(transparent)]
    Ignore(#[from] ignore::Error),
    #[error(transparent)]
    IoError(#[from] std::io::Error),
    #[error("Failed to build gitignore: {0}")]
    GitignoreBuilder(String),
    #[error("Invalid path: {0}")]
    InvalidPath(String),
}

#[path = "filesystem_watcher_changed_dirs.rs"]
mod changed_dirs;
pub use changed_dirs::{MAX_CHANGED_DIRS, collect_changed_dirs};

fn canonicalize_lossy(path: &Path) -> PathBuf {
    let resolved = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    utils::path::normalize_windows_extended_path_prefix(resolved)
}

/// Strips `root` from `path`, normalizing Windows `\\?\` extended-length prefixes
/// and performing case-insensitive component matching on Windows so deleted paths
/// (where `canonicalize` fails) never fail to match `canonical_root`.
pub(crate) fn strip_root_prefix(path: &Path, root: &Path) -> Option<PathBuf> {
    let norm_path = utils::path::normalize_windows_extended_path_prefix(path);
    let norm_root = utils::path::normalize_windows_extended_path_prefix(root);
    if let Ok(rel) = norm_path.strip_prefix(&norm_root) {
        return Some(rel.to_path_buf());
    }
    #[cfg(windows)]
    {
        let path_parts: Vec<std::path::Component<'_>> = norm_path
            .components()
            .filter(|c| !matches!(c, std::path::Component::CurDir))
            .collect();
        let root_parts: Vec<std::path::Component<'_>> = norm_root
            .components()
            .filter(|c| !matches!(c, std::path::Component::CurDir))
            .collect();
        if path_parts.len() < root_parts.len() {
            return None;
        }
        let matches = root_parts.iter().zip(path_parts.iter()).all(|(r, p)| {
            r.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&p.as_os_str().to_string_lossy())
        });
        if matches {
            let mut rel = PathBuf::new();
            for comp in &path_parts[root_parts.len()..] {
                rel.push(comp.as_os_str());
            }
            return Some(rel);
        }
    }
    None
}

/// System, profile-junction, and package-cache directories that must never be
/// scanned or watched when a workspace points at a user home directory or
/// parent folder. Watching `AppData` or `.dimo` on Windows walks tens of
/// thousands of cache/diagnostic folders (`ElevatedDiagnostics`, `Temp\WinSAT`,
/// WebView2 `EBWebView`, SQLite WAL/logs) and creates a self-triggering watch
/// loop plus large cache allocations.
pub(crate) const WATCHER_SKIP_DIRS: &[&str] = &[
    "appdata",
    "application data",
    "local settings",
    "cookies",
    "nethood",
    "printhood",
    "recent",
    "sendto",
    "start menu",
    "templates",
    "elevateddiagnostics",
    "system volume information",
    "$recycle.bin",
    "library",
    ".trash",
    ".dimo",
    ".cache",
    ".cargo",
    ".rustup",
    ".npm",
    ".pnpm-store",
    ".yarn",
    ".gradle",
    ".m2",
    ".nuget",
];

pub(crate) fn should_skip_dir(name: &str) -> bool {
    ALWAYS_SKIP_DIRS.contains(&name)
        || WATCHER_SKIP_DIRS
            .iter()
            .any(|skipped| name.eq_ignore_ascii_case(skipped))
}

/// Check if the platform supports efficient native recursive watching.
/// macOS (FSEvents) and Windows (ReadDirectoryChangesW) support recursive watching natively.
/// Linux (inotify) does not - it requires a watch descriptor per directory.
fn platform_supports_native_recursive() -> bool {
    cfg!(target_os = "macos") || cfg!(target_os = "windows")
}

/// Returns true if `event` represents a watcher overflow / rescan signal requiring
/// consumers to perform a debounced full resync.
pub fn is_rescan_event(event: &DebouncedEvent) -> bool {
    event.event.need_rescan()
}

/// Returns true if any event in `events` requests a full rescan.
pub fn is_rescan_batch(events: &[DebouncedEvent]) -> bool {
    events.iter().any(is_rescan_event)
}

fn make_rescan_event(canonical_root: &Path) -> DebouncedEvent {
    let mut event = Event::new(EventKind::Other).add_path(canonical_root.to_path_buf());
    event.attrs.set_flag(Flag::Rescan);
    DebouncedEvent::new(event, Instant::now())
}

fn is_overflow_error(error: &notify::Error) -> bool {
    if matches!(error.kind, notify::ErrorKind::MaxFilesWatch) {
        return true;
    }
    if let notify::ErrorKind::Io(ref io_err) = error.kind {
        // Windows ERROR_NOTIFY_ENUM_DIR (1022) signals ReadDirectoryChangesW buffer overflow.
        #[cfg(windows)]
        if io_err.raw_os_error() == Some(1022) {
            return true;
        }
        let _ = io_err;
    }
    let msg = error.to_string().to_ascii_lowercase();
    msg.contains("rescan")
        || msg.contains("overflow")
        || msg.contains("notify_enum_dir")
        || msg.contains("too many open files")
}

fn build_gitignore_set(root: &Path) -> Result<Gitignore, FilesystemWatcherError> {
    let mut builder = GitignoreBuilder::new(root);

    // Walk once to collect all .gitignore files under root.
    // Use git_ignore(true) to avoid walking into gitignored directories.
    WalkBuilder::new(root)
        .follow_links(false)
        .hidden(false) // we *want* to see .gitignore
        .git_ignore(true) // Respect gitignore to skip heavy directories
        .filter_entry(|entry| {
            let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);

            // Skip .git and system/cache directories
            if is_dir
                && let Some(name) = entry.file_name().to_str()
                && should_skip_dir(name)
            {
                return false;
            }

            // only recurse into directories and .gitignore files
            is_dir
                || entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name == ".gitignore")
        })
        .build()
        .try_for_each(|result| match result {
            Ok(dir_entry) => {
                if !dir_entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false) {
                    builder.add(dir_entry.path());
                }
                Ok(())
            }
            Err(err)
                if err.io_error().is_some_and(|io_err| {
                    matches!(
                        io_err.kind(),
                        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                    )
                }) =>
            {
                tracing::debug!(
                    "Skipping unreadable or transient path during gitignore scan: {}",
                    err
                );
                Ok(())
            }
            Err(e) => Err(FilesystemWatcherError::Ignore(e)),
        })?;

    // Optionally include repo-local excludes
    let info_exclude = root.join(".git/info/exclude");
    if info_exclude.exists() {
        builder.add(info_exclude);
    }

    Ok(builder.build()?)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PathKindHint {
    File,
    Directory,
}

impl PathKindHint {
    fn is_dir(self) -> bool {
        matches!(self, Self::Directory)
    }
}

fn path_kind_hint(kind: &EventKind) -> Option<PathKindHint> {
    match kind {
        EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File) => {
            Some(PathKindHint::File)
        }
        EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder) => {
            Some(PathKindHint::Directory)
        }
        _ => None,
    }
}

fn has_skipped_component(path: &Path) -> bool {
    path.components().any(|component| {
        matches!(
            component,
            std::path::Component::Normal(name) if name.to_str().is_some_and(should_skip_dir)
        )
    })
}

fn path_allowed(
    path: &Path,
    gi: &Gitignore,
    canonical_root: &Path,
    kind_hint: Option<PathKindHint>,
) -> bool {
    // Fast path: check always-skip directories (`target/`, `node_modules/`, `.git/`,
    // etc.) on the root-relative path in pure memory BEFORE calling `canonicalize_lossy`
    // or `std::fs::metadata`, discarding build/install bursts with zero syscalls.
    if let Some(raw_relative) = strip_root_prefix(path, canonical_root)
        && !raw_relative
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        && has_skipped_component(&raw_relative)
    {
        return false;
    }

    let canonical_path = canonicalize_lossy(path);

    // Convert absolute path to relative path from the gitignore root (normalizing
    // Windows `\\?\` prefixes and case-insensitive paths so deleted paths match cleanly).
    let Some(relative_path) = strip_root_prefix(&canonical_path, canonical_root) else {
        // Even if `strip_prefix` misses, inspect components past any shared prefix
        // with `canonical_root` so deleted `.git/` or `node_modules/` paths never fail open.
        let norm_root = utils::path::normalize_windows_extended_path_prefix(canonical_root);
        let shared_len = norm_root
            .components()
            .zip(canonical_path.components())
            .take_while(|(r, p)| {
                #[cfg(windows)]
                {
                    r.as_os_str()
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&p.as_os_str().to_string_lossy())
                }
                #[cfg(not(windows))]
                {
                    r == p
                }
            })
            .count();
        for component in canonical_path.components().skip(shared_len) {
            if let std::path::Component::Normal(name) = component
                && let Some(name_str) = name.to_str()
                && should_skip_dir(name_str)
            {
                return false;
            }
        }
        return true;
    };

    // Check if path or any of its ancestors is an always-skip directory
    if has_skipped_component(&relative_path) {
        return false;
    }

    let is_dir = if let Ok(metadata) = std::fs::metadata(&canonical_path) {
        metadata.is_dir()
    } else {
        kind_hint
            .map(PathKindHint::is_dir)
            .unwrap_or_else(|| relative_path.extension().is_none())
    };
    let matched = gi.matched_path_or_any_parents(&relative_path, is_dir);

    !matched.is_ignore()
}

fn debounced_should_forward(event: &DebouncedEvent, gi: &Gitignore, canonical_root: &Path) -> bool {
    if is_rescan_event(event) {
        return true;
    }
    if event.kind.is_access() {
        return false;
    }
    let kind_hint = path_kind_hint(&event.kind);

    !event.paths.is_empty()
        && event
            .paths
            .iter()
            .any(|path| path_allowed(path, gi, canonical_root, kind_hint))
}

/// How many created files one change batch reports. A batch that lands a whole
/// directory tree should not hand the UI a tab per file.
pub const MAX_ADDED_PATHS: usize = 8;

/// Root-relative, forward-slashed paths of the files created in this batch,
/// capped at `max`. The flag reports whether the cap dropped entries, so a
/// caller can tell "that was all of them" from "there were more".
pub fn collect_added_paths(
    events: &[DebouncedEvent],
    canonical_root: &Path,
    max: usize,
) -> (Vec<String>, bool) {
    if is_rescan_batch(events) {
        return (Vec::new(), true);
    }

    let mut added: Vec<String> = Vec::new();

    for path in events
        .iter()
        .filter(|event| brings_a_path_into_existence(&event.kind))
        .flat_map(|event| event.paths.iter())
    {
        if !path.is_file() {
            continue;
        }

        let canonical_path = canonicalize_lossy(path);
        let Some(relative) = strip_root_prefix(&canonical_path, canonical_root) else {
            continue;
        };
        let relative = relative.to_string_lossy().replace('\\', "/");
        if relative.is_empty() || added.iter().any(|existing| existing == &relative) {
            continue;
        }

        added.push(relative);
    }

    let truncated = added.len() > max;
    added.truncate(max);

    (added, truncated)
}

fn brings_a_path_into_existence(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(_))
    )
}

/// Represents a directory to watch with its recursive mode.
#[derive(Debug, Clone)]
struct WatchTarget {
    path: PathBuf,
    recursive: RecursiveMode,
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
#[derive(Default)]
struct WatchedDirs {
    all: HashSet<PathBuf>,
    recursive: HashSet<PathBuf>,
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
impl WatchedDirs {
    fn contains(&self, path: &Path) -> bool {
        self.all.contains(path)
    }

    fn has_recursive_cover(&self, path: &Path) -> bool {
        self.recursive
            .iter()
            .any(|ancestor| ancestor != path && path.starts_with(ancestor))
    }

    fn insert(&mut self, path: PathBuf, mode: RecursiveMode) {
        if matches!(mode, RecursiveMode::Recursive) {
            self.recursive.insert(path.clone());
        } else {
            self.recursive.remove(&path);
        }
        self.all.insert(path);
    }

    fn remove_dir_and_children<F>(&mut self, prefix: &Path, mut f: F)
    where
        F: FnMut(&Path),
    {
        let to_remove: Vec<PathBuf> = self
            .all
            .iter()
            .filter(|path| path.starts_with(prefix))
            .cloned()
            .collect();

        for path in to_remove {
            self.all.remove(&path);
            self.recursive.remove(&path);
            f(&path);
        }
    }
}

/// Collect directories to watch.
///
/// On Windows (`ReadDirectoryChangesW`) and macOS (`FSEvents`), always returns a
/// **single root recursive watch** so the process holds at most one directory handle
/// per workspace (preventing Windows `ERROR_SHARING_VIOLATION` locks on subdirectory
/// renames/deletes) and filters ignored paths in userspace.
///
/// On Linux (`inotify`), walks non-ignored directories non-recursively.
fn collect_watch_directories(root: &Path, _gi: &Gitignore) -> Vec<WatchTarget> {
    if platform_supports_native_recursive() {
        return vec![WatchTarget {
            path: root.to_path_buf(),
            recursive: RecursiveMode::Recursive,
        }];
    }

    let mut allowed_dirs: Vec<PathBuf> = WalkBuilder::new(root)
        .follow_links(false)
        .hidden(false)
        .git_ignore(true)
        .filter_entry(|entry| {
            let is_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
            if !is_dir {
                return false;
            }
            if let Some(name) = entry.file_name().to_str()
                && should_skip_dir(name)
            {
                return false;
            }
            true
        })
        .build()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false)
                && std::fs::read_dir(entry.path()).is_ok()
        })
        .map(|entry| entry.into_path())
        .collect();

    allowed_dirs.sort();
    allowed_dirs
        .into_iter()
        .map(|path| WatchTarget {
            path,
            recursive: RecursiveMode::NonRecursive,
        })
        .collect()
}

/// Single-lock dirty-path coalescer eliminating all AB-BA lock inversion between
/// the OS watcher callback thread and the consumer thread.
struct EventCoalescer {
    state: Mutex<CoalescerState>,
    condvar: Condvar,
    max_paths: usize,
}

#[derive(Default)]
struct CoalescerState {
    /// Keyed by primary event path so rapid bursts on the same path coalesce in O(1).
    events: HashMap<PathBuf, Event>,
    needs_rescan: bool,
    errors: Vec<notify::Error>,
    first_event_at: Option<Instant>,
    last_event_at: Option<Instant>,
    closed: bool,
}

struct CoalescedBatch {
    events: Vec<Event>,
    needs_rescan: bool,
    errors: Vec<notify::Error>,
}

impl EventCoalescer {
    fn new(max_paths: usize) -> Self {
        Self {
            state: Mutex::new(CoalescerState::default()),
            condvar: Condvar::new(),
            max_paths: max_paths.max(1),
        }
    }

    /// Push a raw `notify` callback result without blocking or touching any watcher handle.
    fn push(&self, res: notify::Result<Event>) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed {
            return;
        }

        let now = Instant::now();
        match res {
            Ok(event) => {
                if event.kind.is_access() && !event.need_rescan() {
                    return;
                }
                if event.need_rescan() {
                    state.needs_rescan = true;
                    state.events.clear();
                } else if !state.needs_rescan {
                    // Use the last path (rename destination or primary path) as coalescing key.
                    let key = event.paths.last().cloned().unwrap_or_else(PathBuf::new);
                    if !state.events.contains_key(&key) && state.events.len() >= self.max_paths {
                        state.needs_rescan = true;
                        state.events.clear();
                    } else {
                        merge_event(&mut state.events, key, event);
                    }
                }
                state.first_event_at.get_or_insert(now);
                state.last_event_at = Some(now);
            }
            Err(err) => {
                if is_overflow_error(&err) {
                    state.needs_rescan = true;
                    state.events.clear();
                } else if state.errors.len() < MAX_COALESCED_ERRORS {
                    state.errors.push(err);
                }
                state.first_event_at.get_or_insert(now);
                state.last_event_at = Some(now);
            }
        }

        self.condvar.notify_one();
    }

    fn mark_needs_rescan(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.closed {
            return;
        }
        let now = Instant::now();
        state.needs_rescan = true;
        state.events.clear();
        state.first_event_at.get_or_insert(now);
        state.last_event_at = Some(now);
        self.condvar.notify_one();
    }

    fn close(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.closed = true;
        self.condvar.notify_all();
    }

    /// Block until a debounced batch is ready, or return `None` when closed.
    fn next_batch(&self, debounce: Duration, max_batch_wait: Duration) -> Option<CoalescedBatch> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        loop {
            let has_pending =
                state.needs_rescan || !state.events.is_empty() || !state.errors.is_empty();

            if state.closed && !has_pending {
                return None;
            }

            if !has_pending {
                state = self
                    .condvar
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                continue;
            }

            if state.closed {
                return Some(Self::take_batch(&mut state));
            }

            let now = Instant::now();
            let debounce_deadline = state.last_event_at.map(|t| t + debounce).unwrap_or(now);
            let max_deadline = state
                .first_event_at
                .map(|t| t + max_batch_wait)
                .unwrap_or(now);
            let deadline = debounce_deadline.min(max_deadline);

            if now >= deadline {
                return Some(Self::take_batch(&mut state));
            }

            let wait = deadline.saturating_duration_since(now);
            let (guard, _) = self
                .condvar
                .wait_timeout(state, wait)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = guard;
        }
    }

    fn take_batch(state: &mut CoalescerState) -> CoalescedBatch {
        state.first_event_at = None;
        state.last_event_at = None;
        let needs_rescan = std::mem::take(&mut state.needs_rescan);
        let events = if needs_rescan {
            state.events.clear();
            Vec::new()
        } else {
            state.events.drain().map(|(_, ev)| ev).collect()
        };
        let errors = std::mem::take(&mut state.errors);
        CoalescedBatch {
            events,
            needs_rescan,
            errors,
        }
    }
}

/// Merge consecutive events on the same path while preserving creation/rename semantics
/// so `Create` followed by `Modify(Data)` still reports as `Create`.
fn merge_event(map: &mut HashMap<PathBuf, Event>, key: PathBuf, incoming: Event) {
    match map.get_mut(&key) {
        Some(existing) => {
            let keep_existing_kind = matches!(
                (&existing.kind, &incoming.kind),
                (
                    EventKind::Create(_),
                    EventKind::Modify(
                        ModifyKind::Data(_) | ModifyKind::Metadata(_) | ModifyKind::Any
                    )
                ) | (
                    EventKind::Modify(ModifyKind::Name(_)),
                    EventKind::Modify(
                        ModifyKind::Data(_) | ModifyKind::Metadata(_) | ModifyKind::Any
                    )
                )
            );
            if !keep_existing_kind {
                *existing = incoming;
            }
        }
        None => {
            map.insert(key, incoming);
        }
    }
}

pub fn async_watcher(root: PathBuf) -> Result<WatcherComponents, FilesystemWatcherError> {
    // A workspace can be the user profile, and gitignore scan is synchronous.
    // Run initialization on a dedicated thread with an 8 MiB stack to avoid overflowing
    // smaller worker stacks.
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("dimo-file-tree-watch".to_string())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let _ = sender.send(build_async_watcher(root));
        })
        .map_err(FilesystemWatcherError::IoError)?;
    receiver.recv().map_err(|_| {
        FilesystemWatcherError::InvalidPath(
            "file tree watcher stopped before it was ready".to_string(),
        )
    })?
}

fn build_async_watcher(root: PathBuf) -> Result<WatcherComponents, FilesystemWatcherError> {
    let canonical_root = canonicalize_lossy(&root);
    let gi_set = Arc::new(build_gitignore_set(&canonical_root)?);

    let (mut filtered_tx, filtered_rx) = channel::<DebounceEventResult>(64);
    let coalescer = Arc::new(EventCoalescer::new(MAX_COALESCED_PATHS));
    let coalescer_for_cb = Arc::clone(&coalescer);

    let mut watcher = RecommendedWatcher::new(
        move |res: notify::Result<Event>| {
            coalescer_for_cb.push(res);
        },
        Config::default(),
    )?;

    let watch_targets = collect_watch_directories(&canonical_root, &gi_set);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut watched_dirs = WatchedDirs::default();

    for target in &watch_targets {
        if let Err(e) = watcher.watch(&target.path, target.recursive) {
            tracing::warn!("Failed to watch {:?}: {}", target.path, e);
        } else {
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            watched_dirs.insert(target.path.clone(), target.recursive);
        }
    }

    let coalescer_for_thread = Arc::clone(&coalescer);
    let gi_for_thread = Arc::clone(&gi_set);
    let root_for_thread = canonical_root.clone();

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let watcher_for_linux = Arc::new(Mutex::new(watcher));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let watcher_for_linux_thread = Arc::downgrade(&watcher_for_linux);

    std::thread::Builder::new()
        .name("dimo-fs-coalescer".to_string())
        .spawn(move || {
            while let Some(batch) =
                coalescer_for_thread.next_batch(WATCHER_DEBOUNCE, WATCHER_MAX_BATCH_WAIT)
            {
                if batch.needs_rescan {
                    let rescan = vec![make_rescan_event(&root_for_thread)];
                    if let Err(err) = filtered_tx.try_send(Ok(rescan)) {
                        if err.is_disconnected() {
                            break;
                        }
                        // Channel temporarily full: retain rescan flag so the next tick delivers it.
                        coalescer_for_thread.mark_needs_rescan();
                    }
                    continue;
                }

                if !batch.errors.is_empty()
                    && let Err(err) = filtered_tx.try_send(Err(batch.errors))
                {
                    if err.is_disconnected() {
                        break;
                    }
                    coalescer_for_thread.mark_needs_rescan();
                    continue;
                }

                #[cfg(not(any(target_os = "windows", target_os = "macos")))]
                if let Some(w_arc) = watcher_for_linux_thread.upgrade() {
                    let mut w_guard = w_arc
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    update_linux_watches(
                        &mut w_guard,
                        &mut watched_dirs,
                        &batch.events,
                        &gi_for_thread,
                        &root_for_thread,
                    );
                }

                let now = Instant::now();
                let filtered_events: Vec<DebouncedEvent> = batch
                    .events
                    .into_iter()
                    .map(|ev| DebouncedEvent::new(ev, now))
                    .filter(|ev| debounced_should_forward(ev, &gi_for_thread, &root_for_thread))
                    .collect();

                if !filtered_events.is_empty()
                    && let Err(err) = filtered_tx.try_send(Ok(filtered_events))
                {
                    if err.is_disconnected() {
                        break;
                    }
                    // Consumer is lagging behind a burst; escalate to a single debounced rescan.
                    coalescer_for_thread.mark_needs_rescan();
                }
            }
        })
        .map_err(FilesystemWatcherError::IoError)?;

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let handle = WatcherHandle {
        _watcher: watcher_for_linux,
        coalescer,
    };
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let handle = WatcherHandle {
        _watcher: watcher,
        coalescer,
    };

    Ok((handle, filtered_rx, canonical_root))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn update_linux_watches(
    watcher: &mut RecommendedWatcher,
    watched_dirs: &mut WatchedDirs,
    events: &[Event],
    gi: &Gitignore,
    canonical_root: &Path,
) {
    let add_dir = |watcher: &mut RecommendedWatcher,
                   watched_dirs: &mut WatchedDirs,
                   dir_path: &Path| {
        let canonical_dir = canonicalize_lossy(dir_path);
        if !path_allowed(
            &canonical_dir,
            gi,
            canonical_root,
            Some(PathKindHint::Directory),
        ) {
            return;
        }
        if watched_dirs.contains(&canonical_dir) || watched_dirs.has_recursive_cover(&canonical_dir)
        {
            return;
        }
        for target in collect_watch_directories(&canonical_dir, gi) {
            if !path_allowed(
                &target.path,
                gi,
                canonical_root,
                Some(PathKindHint::Directory),
            ) || watched_dirs.contains(&target.path)
            {
                continue;
            }
            if let Err(e) = watcher.watch(&target.path, target.recursive) {
                tracing::warn!("Failed to watch new directory {:?}: {}", target.path, e);
            } else {
                watched_dirs.insert(target.path, target.recursive);
            }
        }
    };

    let remove_dir =
        |watcher: &mut RecommendedWatcher, watched_dirs: &mut WatchedDirs, dir_path: &Path| {
            let canonical_dir = canonicalize_lossy(dir_path);
            watched_dirs.remove_dir_and_children(&canonical_dir, |path| {
                let _ = watcher.unwatch(path);
            });
        };

    for event in events {
        if event.kind.is_create() {
            for path in &event.paths {
                if path.is_dir() {
                    add_dir(watcher, watched_dirs, path);
                }
            }
        } else if event.kind.is_remove() {
            for path in &event.paths {
                remove_dir(watcher, watched_dirs, path);
            }
        } else if let EventKind::Modify(ModifyKind::Name(mode)) = &event.kind {
            match mode {
                RenameMode::From => {
                    for path in &event.paths {
                        remove_dir(watcher, watched_dirs, path);
                    }
                }
                RenameMode::To => {
                    for path in &event.paths {
                        if path.is_dir() {
                            add_dir(watcher, watched_dirs, path);
                        }
                    }
                }
                RenameMode::Both => {
                    if let Some((from, rest)) = event.paths.split_first() {
                        remove_dir(watcher, watched_dirs, from);
                        if let Some(to) = rest.last()
                            && to.is_dir()
                        {
                            add_dir(watcher, watched_dirs, to);
                        }
                    }
                }
                RenameMode::Any | RenameMode::Other => {
                    for path in &event.paths {
                        remove_dir(watcher, watched_dirs, path);
                    }
                    for path in &event.paths {
                        if path.is_dir() {
                            add_dir(watcher, watched_dirs, path);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use futures::StreamExt;
    use notify::{
        Event,
        event::{RemoveKind, RenameMode},
    };
    use tempfile::TempDir;

    use super::*;

    fn gitignore_for(root: &Path, contents: &str) -> Gitignore {
        std::fs::write(root.join(".gitignore"), contents).unwrap();
        build_gitignore_set(root).unwrap()
    }

    fn remove_event(path: PathBuf, kind: RemoveKind) -> DebouncedEvent {
        DebouncedEvent::new(
            Event::new(EventKind::Remove(kind)).add_path(path),
            Instant::now(),
        )
    }

    #[test]
    fn deleted_extensionless_file_does_not_match_directory_only_gitignore_rule() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        let gi = gitignore_for(&root, "ignored-dir/\n");

        let file_event = remove_event(root.join("ignored-dir"), RemoveKind::File);

        assert!(debounced_should_forward(&file_event, &gi, &root));
    }

    #[test]
    fn deleted_directory_still_matches_directory_only_gitignore_rule() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        let gi = gitignore_for(&root, "ignored-dir/\n");

        let directory_event = remove_event(root.join("ignored-dir"), RemoveKind::Folder);

        assert!(!debounced_should_forward(&directory_event, &gi, &root));
    }

    fn create_event(path: PathBuf, kind: CreateKind) -> DebouncedEvent {
        DebouncedEvent::new(
            Event::new(EventKind::Create(kind)).add_path(path),
            Instant::now(),
        )
    }

    #[test]
    fn reports_created_files_as_root_relative_paths() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        std::fs::create_dir(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/page.html"), "<p>hi</p>").unwrap();

        let events = [create_event(root.join("docs/page.html"), CreateKind::File)];

        let (added, truncated) = collect_added_paths(&events, &root, MAX_ADDED_PATHS);

        assert_eq!(added, vec!["docs/page.html"]);
        assert!(!truncated);
    }

    #[test]
    fn ignores_created_directories() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        std::fs::create_dir(root.join("assets")).unwrap();

        let events = [create_event(root.join("assets"), CreateKind::Folder)];

        let (added, truncated) = collect_added_paths(&events, &root, MAX_ADDED_PATHS);

        assert!(added.is_empty());
        assert!(!truncated);
    }

    #[test]
    fn ignores_paths_outside_the_watched_root() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        let outside = TempDir::new().unwrap();
        let outside_file = outside.path().join("page.html");
        std::fs::write(&outside_file, "<p>hi</p>").unwrap();

        let events = [create_event(outside_file, CreateKind::File)];

        let (added, _) = collect_added_paths(&events, &root, MAX_ADDED_PATHS);

        assert!(added.is_empty());
    }

    #[test]
    fn ignores_events_that_do_not_bring_a_path_into_existence() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        let path = root.join("page.html");
        std::fs::write(&path, "<p>hi</p>").unwrap();

        let events = [
            remove_event(path.clone(), RemoveKind::File),
            DebouncedEvent::new(
                Event::new(EventKind::Modify(ModifyKind::Data(
                    notify::event::DataChange::Any,
                )))
                .add_path(path.clone()),
                Instant::now(),
            ),
            DebouncedEvent::new(
                Event::new(EventKind::Access(notify::event::AccessKind::Any)).add_path(path),
                Instant::now(),
            ),
        ];

        let (added, _) = collect_added_paths(&events, &root, MAX_ADDED_PATHS);

        assert!(added.is_empty());
    }

    #[test]
    fn counts_a_rename_destination_but_not_its_source() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        let source = root.join("page.html.tmp");
        let destination = root.join("page.html");
        std::fs::write(&destination, "<p>hi</p>").unwrap();

        let events = [DebouncedEvent::new(
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(source)
                .add_path(destination),
            Instant::now(),
        )];

        let (added, _) = collect_added_paths(&events, &root, MAX_ADDED_PATHS);

        assert_eq!(added, vec!["page.html"]);
    }

    #[test]
    fn ignores_paths_that_are_no_longer_there() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());

        let events = [create_event(root.join("vanished.html"), CreateKind::File)];

        let (added, _) = collect_added_paths(&events, &root, MAX_ADDED_PATHS);

        assert!(added.is_empty());
    }

    #[test]
    fn reports_the_same_path_once() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        let path = root.join("page.html");
        std::fs::write(&path, "<p>hi</p>").unwrap();

        let events = [
            create_event(path.clone(), CreateKind::File),
            create_event(path.clone(), CreateKind::Any),
        ];

        let (added, _) = collect_added_paths(&events, &root, MAX_ADDED_PATHS);

        assert_eq!(added, vec!["page.html"]);
    }

    #[test]
    fn caps_the_batch_and_says_so() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        let events: Vec<DebouncedEvent> = (0..5)
            .map(|index| {
                let path = root.join(format!("page{index}.html"));
                std::fs::write(&path, "<p>hi</p>").unwrap();
                create_event(path, CreateKind::File)
            })
            .collect();

        let (added, truncated) = collect_added_paths(&events, &root, 3);

        assert_eq!(added, vec!["page0.html", "page1.html", "page2.html"]);
        assert!(truncated);
    }

    #[test]
    fn a_batch_at_the_cap_is_not_truncated() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        let events: Vec<DebouncedEvent> = (0..3)
            .map(|index| {
                let path = root.join(format!("page{index}.html"));
                std::fs::write(&path, "<p>hi</p>").unwrap();
                create_event(path, CreateKind::File)
            })
            .collect();

        let (added, truncated) = collect_added_paths(&events, &root, 3);

        assert_eq!(added.len(), 3);
        assert!(!truncated);
    }

    #[test]
    fn starts_a_watcher_off_the_caller_thread() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        let watcher = async_watcher(root);
        assert!(watcher.is_ok());
    }

    #[test]
    fn skips_appdata_and_system_cache_directories_when_watching_user_profile() {
        let temp = TempDir::new().unwrap();
        let root = canonicalize_lossy(temp.path());
        std::fs::create_dir_all(root.join("AppData/Local/ElevatedDiagnostics")).unwrap();
        std::fs::create_dir_all(root.join("AppData/Local/Temp/WinSAT")).unwrap();
        std::fs::create_dir_all(root.join(".dimo/skills/dimo-bot")).unwrap();
        std::fs::create_dir_all(root.join(".cargo/registry")).unwrap();
        std::fs::create_dir_all(root.join("projects/demo")).unwrap();

        let gi = build_gitignore_set(&root).unwrap();
        let targets = collect_watch_directories(&root, &gi);
        let watched_paths: Vec<PathBuf> = targets.into_iter().map(|t| t.path).collect();

        #[cfg(any(target_os = "windows", target_os = "macos"))]
        assert_eq!(
            watched_paths,
            vec![root.clone()],
            "Windows/macOS must use a single root recursive watcher"
        );

        assert!(
            !watched_paths
                .iter()
                .any(|p| p.ends_with("AppData") || p.ends_with("ElevatedDiagnostics")),
            "AppData and ElevatedDiagnostics must never be watched: {watched_paths:?}"
        );
        assert!(
            !watched_paths.iter().any(|p| p.ends_with(".dimo")),
            ".dimo runtime dir must never be watched: {watched_paths:?}"
        );
        assert!(
            !watched_paths.iter().any(|p| p.ends_with(".cargo")),
            ".cargo cache dir must never be watched: {watched_paths:?}"
        );
        assert!(!path_allowed(
            &root.join("AppData/Local/ElevatedDiagnostics/test.log"),
            &gi,
            &root,
            Some(PathKindHint::File)
        ));
        assert!(path_allowed(
            &root.join("projects/demo/main.rs"),
            &gi,
            &root,
            Some(PathKindHint::File)
        ));
    }

    #[test]
    fn coalescer_escalates_overflow_and_rescan_flag_to_single_debounced_rescan() {
        let coalescer = EventCoalescer::new(32);

        // Exceeding max_paths must collapse cleanly into needs_rescan without unbounded RAM.
        for i in 0..100 {
            coalescer.push(Ok(Event::new(EventKind::Create(CreateKind::File))
                .add_path(PathBuf::from(format!("/repo/file_{i}.txt")))));
        }
        let batch = coalescer
            .next_batch(Duration::from_millis(10), Duration::from_millis(50))
            .expect("overflow batch");
        assert!(batch.needs_rescan);
        assert!(batch.events.is_empty());

        // Explicit Flag::Rescan (e.g. ReadDirectoryChangesW ERROR_NOTIFY_ENUM_DIR) triggers rescan.
        let mut rescan_ev = Event::new(EventKind::Other);
        rescan_ev.attrs.set_flag(Flag::Rescan);
        coalescer.push(Ok(rescan_ev));
        let batch2 = coalescer
            .next_batch(Duration::from_millis(10), Duration::from_millis(50))
            .expect("rescan batch");
        assert!(batch2.needs_rescan);

        coalescer.close();
        assert!(
            coalescer
                .next_batch(Duration::from_millis(10), Duration::from_millis(50))
                .is_none()
        );
    }

    #[tokio::test]
    async fn burst_creating_1200_files_converges_without_deadlock_or_subdirectory_locks() {
        let temp = TempDir::new().expect("tempdir");
        let root = canonicalize_lossy(temp.path());
        let (_handle, mut rx, canonical_root) = tokio::task::spawn_blocking({
            let root = root.clone();
            move || async_watcher(root)
        })
        .await
        .expect("spawn_blocking")
        .expect("async_watcher");

        // Burst-create 1,200 files across subdirectories + rename a subdirectory
        // (proving Windows single-root watch does NOT hold subdirectory sharing locks).
        let root_for_writes = canonical_root.clone();
        tokio::task::spawn_blocking(move || {
            let sub = root_for_writes.join("burst_dir");
            std::fs::create_dir_all(&sub).expect("mkdir burst_dir");
            for i in 0..1_200 {
                std::fs::write(sub.join(format!("f_{i:04}.txt")), "payload").expect("write");
            }
            // Rename the directory immediately while watcher is active!
            let renamed = root_for_writes.join("burst_dir_renamed");
            std::fs::rename(&sub, &renamed)
                .expect("rename watched subdir must not fail with ERROR_SHARING_VIOLATION");
        })
        .await
        .expect("burst writer finished");

        // Must receive at least one debounced event batch (or rescan batch) promptly without deadlock.
        let batch = tokio::time::timeout(Duration::from_secs(5), rx.next())
            .await
            .expect("watcher must deliver events promptly without deadlock")
            .expect("stream open")
            .expect("valid debounced event batch");
        assert!(
            !batch.is_empty(),
            "burst writes must emit non-empty coalesced events or rescan signal"
        );
    }

    #[test]
    fn path_allowed_rejects_deleted_git_and_node_modules_even_with_extended_prefix_or_case_drift() {
        let temp = TempDir::new().expect("tempdir");
        let canonical_root = canonicalize_lossy(temp.path());
        let gi = build_gitignore_set(&canonical_root).expect("gitignore");

        // Deleted file inside `.git/` with Windows extended-length prefix (does not exist on disk).
        let extended_git_lock = PathBuf::from(format!(
            r"\\?\{}",
            canonical_root.join(".git").join("index.lock").display()
        ));
        assert!(
            !path_allowed(
                &extended_git_lock,
                &gi,
                &canonical_root,
                Some(PathKindHint::File)
            ),
            "deleted .git/index.lock with \\\\?\\ prefix must never fail open"
        );

        // Deleted file inside `node_modules/` with different casing on Windows.
        #[cfg(windows)]
        {
            let lower_root = canonical_root.to_string_lossy().to_ascii_lowercase();
            let cased_nm = PathBuf::from(format!(r"{lower_root}\node_modules\pkg\index.js"));
            assert!(
                !path_allowed(&cased_nm, &gi, &canonical_root, Some(PathKindHint::File)),
                "deleted node_modules file with case mismatch must never fail open"
            );
            let cased_src = PathBuf::from(format!(r"{lower_root}\src\deleted_app.rs"));
            assert!(
                path_allowed(&cased_src, &gi, &canonical_root, Some(PathKindHint::File)),
                "deleted normal source file with case mismatch must still be allowed"
            );
        }

        // Even an unstripped external path containing `.git/` must not fail open.
        let external_git = PathBuf::from("/some/unrelated/repo/.git/HEAD.lock");
        assert!(
            !path_allowed(
                &external_git,
                &gi,
                &canonical_root,
                Some(PathKindHint::File)
            ),
            "unstripped .git/ path must never fail open"
        );
    }
}
