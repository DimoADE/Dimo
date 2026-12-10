//! Quarantine object store & atomic hardlink publish for Git checkpoints.
//!
//! All temporary blobs, trees, and commits created during a checkpoint capture are
//! staged inside `<git_common_dir>/dimo-quarantine-<uuid>/objects` via
//! `GIT_OBJECT_DIRECTORY` + `GIT_ALTERNATE_OBJECT_DIRECTORIES`. Only after staging
//! completes within budget are loose objects atomically hardlinked (with atomic
//! temp-copy + rename fallback) into `<git_common_dir>/objects`. If capture times
//! out, fails, or is cancelled, dropping [`QuarantineDirGuard`] deletes the entire
//! quarantine directory, leaving zero orphan objects in `.git/objects/`.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use uuid::Uuid;

use super::CheckpointRefError;

/// Maximum individual file size staged into a Git checkpoint (50 MiB).
/// Larger binary blobs are skipped so checkpoints never stall or bloat `.git/objects/`.
pub const MAX_CHECKPOINT_FILE_BYTES: u64 = 50 * 1024 * 1024;

/// RAII guard for a per-capture quarantine directory inside `git_common_dir`.
///
/// Placed alongside `.git/objects` (same filesystem/volume) so `fs::hard_link`
/// succeeds atomically without cross-device copies on both Windows and Unix.
pub(crate) struct QuarantineDirGuard {
    root: PathBuf,
    objects_dir: PathBuf,
    index_path: PathBuf,
}

impl QuarantineDirGuard {
    pub(crate) fn new(git_common_dir: &Path) -> Result<Self, CheckpointRefError> {
        let root = git_common_dir.join(format!("dimo-quarantine-{}", Uuid::new_v4()));
        let objects_dir = root.join("objects");
        std::fs::create_dir_all(&objects_dir)?;
        let index_path = root.join("index");
        Ok(Self {
            root,
            objects_dir,
            index_path,
        })
    }

    pub(crate) fn objects_dir(&self) -> &Path {
        &self.objects_dir
    }

    pub(crate) fn index_path(&self) -> &Path {
        &self.index_path
    }

    /// Atomically publishes every staged object from `self.objects_dir` into
    /// `target_objects_dir` using hardlinks (falling back to atomic temp-copy + rename
    /// if the filesystem rejects hardlinks).
    ///
    /// Returns the number of newly published object files.
    pub(crate) fn publish_into(
        &self,
        target_objects_dir: &Path,
    ) -> Result<usize, CheckpointRefError> {
        publish_quarantine_objects(&self.objects_dir, target_objects_dir)
    }
}

/// Clears the read-only attribute on a single non-symlink file or directory so
/// subsequent removal succeeds on Windows (where Git creates `0444` loose objects)
/// and Unix.
pub(crate) fn clear_readonly_attr(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    let mut perms = meta.permissions();
    if perms.readonly() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            perms.set_mode(perms.mode() | 0o200);
        }
        #[cfg(not(unix))]
        {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
        }
        let _ = std::fs::set_permissions(path, perms);
    }
}

fn clear_readonly_recursive(path: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_symlink() {
        return;
    }
    clear_readonly_attr(path);
    if meta.is_dir()
        && let Ok(entries) = std::fs::read_dir(path)
    {
        for entry in entries.flatten() {
            clear_readonly_recursive(&entry.path());
        }
    }
}

/// Removes a file or symlink, clearing any read-only attribute first on retry so
/// Windows `ERROR_ACCESS_DENIED` on read-only files/Git objects never leaks.
pub(crate) fn remove_file_force(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            clear_readonly_attr(path);
            match std::fs::remove_file(path) {
                Ok(()) => Ok(()),
                Err(retry_err) if retry_err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(retry_err) => Err(retry_err),
            }
        }
        Err(err) => Err(err),
    }
}

/// Recursively removes a directory tree even when it contains read-only files
/// (such as Git's `0444` loose objects on Windows).
pub(crate) fn remove_dir_all_force(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => {
            clear_readonly_recursive(path);
            match std::fs::remove_dir_all(path) {
                Ok(()) => Ok(()),
                Err(retry_err) if retry_err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(retry_err) => Err(retry_err),
            }
        }
    }
}

impl Drop for QuarantineDirGuard {
    fn drop(&mut self) {
        let _ = remove_dir_all_force(&self.root);
    }
}

/// Walks `quarantine_objects` and publishes every loose object (fanout dirs `00`..`ff`)
/// and any pack files into `target_objects_dir` atomically.
pub(crate) fn publish_quarantine_objects(
    quarantine_objects: &Path,
    target_objects_dir: &Path,
) -> Result<usize, CheckpointRefError> {
    if !quarantine_objects.is_dir() {
        return Ok(0);
    }
    let mut published = 0usize;
    let entries = std::fs::read_dir(quarantine_objects)?;
    for entry in entries {
        let entry = entry?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        let src_path = entry.path();
        let file_type = entry.file_type()?;

        if file_type.is_dir() && is_loose_fanout_dir(&name) {
            let dst_fanout = target_objects_dir.join(&file_name);
            std::fs::create_dir_all(&dst_fanout)?;
            for obj_entry in std::fs::read_dir(&src_path)? {
                let obj_entry = obj_entry?;
                if !obj_entry.file_type()?.is_file() {
                    continue;
                }
                let obj_name = obj_entry.file_name();
                let obj_name_str = obj_name.to_string_lossy();
                if obj_name_str.starts_with("tmp_obj_") {
                    continue;
                }
                let dst_obj = dst_fanout.join(&obj_name);
                if publish_single_object(&obj_entry.path(), &dst_obj)? {
                    published += 1;
                }
            }
        } else if file_type.is_dir() && name == "pack" {
            let dst_pack = target_objects_dir.join("pack");
            std::fs::create_dir_all(&dst_pack)?;
            for pack_entry in std::fs::read_dir(&src_path)? {
                let pack_entry = pack_entry?;
                if !pack_entry.file_type()?.is_file() {
                    continue;
                }
                let dst_file = dst_pack.join(pack_entry.file_name());
                if publish_single_object(&pack_entry.path(), &dst_file)? {
                    published += 1;
                }
            }
        }
    }
    Ok(published)
}

fn is_loose_fanout_dir(name: &str) -> bool {
    name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Publishes one immutable content-addressed Git object from `src` to `dst`.
///
/// Returns `Ok(true)` if newly published, `Ok(false)` if `dst` already existed.
fn publish_single_object(src: &Path, dst: &Path) -> Result<bool, CheckpointRefError> {
    if dst.exists() {
        return Ok(false);
    }

    match std::fs::hard_link(src, dst) {
        Ok(()) => return Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(_) => {
            // Fallback: copy to a sibling temp file in the destination directory and
            // atomically rename so a crash never leaves a half-written loose object.
        }
    }

    let parent = dst.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "object destination has no parent directory",
        )
    })?;
    let tmp_name = format!(".dimo-tmp-obj-{}", Uuid::new_v4());
    let tmp_dst = parent.join(tmp_name);
    if let Err(err) = std::fs::copy(src, &tmp_dst) {
        let _ = remove_file_force(&tmp_dst);
        return Err(err.into());
    }
    match std::fs::rename(&tmp_dst, dst) {
        Ok(()) => Ok(true),
        Err(err) => {
            let _ = remove_file_force(&tmp_dst);
            if dst.exists() {
                Ok(false)
            } else {
                Err(err.into())
            }
        }
    }
}

/// Scans `worktree` relative paths reported by `git status --porcelain=v1 -z` and returns
/// paths that must be excluded from checkpoint staging:
/// - oversized files exceeding `max_file_bytes` (e.g., 50 MiB binaries / archives),
/// - nested Git repositories / submodules (directories containing `.git`),
/// - `.git` itself.
pub(crate) fn collect_excluded_paths(
    worktree: &Path,
    status_porcelain_z: &[u8],
    max_file_bytes: u64,
) -> Vec<String> {
    let mut excluded = HashSet::new();
    let mut tokens = status_porcelain_z.split(|b| *b == 0);
    while let Some(entry) = tokens.next() {
        if entry.len() < 4 {
            continue;
        }
        let x = entry[0];
        let y = entry[1];
        let rel_bytes = &entry[3..];
        let rel = String::from_utf8_lossy(rel_bytes).into_owned();

        // For rename/copy entries in porcelain v1 -z, the next NUL token is the old path.
        if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            let _ = tokens.next();
        }

        if rel.is_empty() {
            continue;
        }
        let trimmed = rel.trim_end_matches('/');
        if trimmed == ".git" || trimmed.starts_with(".git/") || trimmed.contains("/.git/") {
            excluded.insert(trimmed.to_string());
            continue;
        }

        let full = worktree.join(trimmed);
        let Ok(meta) = std::fs::symlink_metadata(&full) else {
            continue;
        };

        if meta.is_dir() {
            if full.join(".git").exists() {
                excluded.insert(trimmed.to_string());
            }
        } else if meta.is_file() && meta.len() > max_file_bytes {
            excluded.insert(trimmed.to_string());
        }
    }

    let mut out: Vec<String> = excluded.into_iter().collect();
    out.sort();
    out
}

/// Counts loose object files under `<objects_dir>/<00..ff>/*` (useful for verification tests).
#[cfg(test)]
pub(crate) fn count_loose_objects(objects_dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(objects_dir) else {
        return 0;
    };
    let mut count = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if entry.file_type().is_ok_and(|t| t.is_dir())
            && is_loose_fanout_dir(&name.to_string_lossy())
            && let Ok(objs) = std::fs::read_dir(entry.path())
        {
            count += objs
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .count();
        }
    }
    count
}
