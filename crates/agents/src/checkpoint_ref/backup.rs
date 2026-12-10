//! Atomic `RawWorkspaceBackup` for safe checkpoint rollback recovery.
//!
//! Before mutating any tracked or untracked files during a checkpoint restore,
//! [`RawWorkspaceBackup`] snapshots every affected target path byte-for-byte into
//! a temporary directory. If rollback fails mid-way (e.g., Windows file lock or
//! permission error), [`RawWorkspaceBackup::restore_all`] atomically restores all
//! original files and removes any partially materialized files so the user's
//! workspace is never left half-reverted.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use uuid::Uuid;

use super::{
    CheckpointRefError, prune_empty_parent_dirs,
    quarantine::{clear_readonly_attr, remove_dir_all_force, remove_file_force},
};

#[derive(Debug)]
struct BackupDirGuard {
    root: PathBuf,
}

impl BackupDirGuard {
    fn new(parent: Option<&Path>) -> Result<Self, CheckpointRefError> {
        let base = parent
            .filter(|p| p.is_dir())
            .map(Path::to_path_buf)
            .unwrap_or_else(std::env::temp_dir);
        let root = base.join(format!("dimo-rollback-backup-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    fn path(&self) -> &Path {
        &self.root
    }
}

impl Drop for BackupDirGuard {
    fn drop(&mut self) {
        let _ = remove_dir_all_force(&self.root);
    }
}

#[derive(Debug)]
enum BackupEntry {
    /// Target path existed on disk before rollback and was copied byte-for-byte into `backup_path`.
    Existed {
        rel_path: String,
        backup_path: PathBuf,
        readonly: bool,
    },
    /// Target path was a symbolic link before rollback (recorded with its raw link target).
    Symlink {
        rel_path: String,
        target: PathBuf,
        #[cfg_attr(not(windows), allow(dead_code))]
        is_dir_symlink: bool,
    },
    /// Target path did not exist before rollback (must be removed if rollback fails after creating it).
    Absent { rel_path: String },
}

/// Byte-for-byte pre-rollback snapshot of every path a checkpoint restore will touch.
pub struct RawWorkspaceBackup {
    _backup_dir: BackupDirGuard,
    entries: Vec<BackupEntry>,
}

impl RawWorkspaceBackup {
    /// Captures all `affected_rel_paths` from `worktree` into a temporary backup directory
    /// before any file mutation takes place.
    pub fn capture<I, S>(
        worktree: &Path,
        backup_parent: Option<&Path>,
        affected_rel_paths: I,
    ) -> Result<Self, CheckpointRefError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let backup_dir = BackupDirGuard::new(backup_parent)?;

        let unique_paths: BTreeSet<String> = affected_rel_paths
            .into_iter()
            .map(|s| s.as_ref().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let mut entries = Vec::with_capacity(unique_paths.len());
        for rel_path in unique_paths {
            let src = worktree.join(&rel_path);
            match std::fs::symlink_metadata(&src) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    let target = std::fs::read_link(&src)?;
                    let is_dir_symlink = std::fs::metadata(&src).is_ok_and(|m| m.is_dir());
                    entries.push(BackupEntry::Symlink {
                        rel_path,
                        target,
                        is_dir_symlink,
                    });
                }
                Ok(meta) if meta.is_file() => {
                    let backup_path = backup_dir.path().join(&rel_path);
                    if let Some(parent) = backup_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::copy(&src, &backup_path)?;
                    let readonly = meta.permissions().readonly();
                    entries.push(BackupEntry::Existed {
                        rel_path,
                        backup_path,
                        readonly,
                    });
                }
                Ok(_) => {
                    // Directories are left out of raw byte copy.
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    entries.push(BackupEntry::Absent { rel_path });
                }
                Err(err) => return Err(err.into()),
            }
        }

        Ok(Self {
            _backup_dir: backup_dir,
            entries,
        })
    }

    /// Number of tracked target entries captured in this backup.
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Restores every captured entry back to `worktree`, returning any per-path recovery errors
    /// (best-effort across all entries so one locked file never prevents restoring all others).
    pub fn restore_all(&self, worktree: &Path) -> Vec<String> {
        let mut errors = Vec::new();
        for entry in &self.entries {
            match entry {
                BackupEntry::Absent { rel_path } => {
                    let target = worktree.join(rel_path);
                    if target.is_file() || target.is_symlink() {
                        if let Err(err) = remove_file_force(&target) {
                            errors.push(format!("remove `{rel_path}`: {err}"));
                        } else {
                            prune_empty_parent_dirs(&target, worktree);
                        }
                    }
                }
                BackupEntry::Symlink {
                    rel_path,
                    target,
                    is_dir_symlink,
                } => {
                    let link_path = worktree.join(rel_path);
                    if let Err(err) = restore_single_symlink(&link_path, target, *is_dir_symlink) {
                        errors.push(format!("restore symlink `{rel_path}`: {err}"));
                    }
                }
                BackupEntry::Existed {
                    rel_path,
                    backup_path,
                    readonly,
                } => {
                    let target = worktree.join(rel_path);
                    if let Err(err) = restore_single_file(backup_path, &target, *readonly) {
                        // If the target file itself was never modified (e.g., it was the
                        // locked/read-only file that caused rollback to fail), verify its
                        // bytes still match the backup before reporting a recovery error.
                        let unchanged = files_identical(&target, backup_path);
                        if !unchanged {
                            errors.push(format!("restore `{rel_path}`: {err}"));
                        }
                    }
                }
            }
        }
        errors
    }
}

fn restore_single_symlink(
    link_path: &Path,
    target: &Path,
    is_dir_symlink: bool,
) -> std::io::Result<()> {
    if std::fs::read_link(link_path).ok().as_deref() == Some(target) {
        return Ok(());
    }
    if let Some(parent) = link_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Ok(meta) = std::fs::symlink_metadata(link_path) {
        if meta.file_type().is_symlink() || meta.is_file() {
            if remove_file_force(link_path).is_err() {
                let _ = std::fs::remove_dir(link_path);
            }
        } else if meta.is_dir() {
            remove_dir_all_force(link_path)?;
        }
    }

    #[cfg(unix)]
    {
        let _ = is_dir_symlink;
        std::os::unix::fs::symlink(target, link_path)
    }
    #[cfg(windows)]
    {
        if is_dir_symlink {
            std::os::windows::fs::symlink_dir(target, link_path)
        } else {
            std::os::windows::fs::symlink_file(target, link_path)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (link_path, target, is_dir_symlink);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "symlinks are unsupported on this platform",
        ))
    }
}

fn restore_single_file(
    backup_path: &Path,
    target: &Path,
    restore_readonly: bool,
) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Fast skip if target already has identical bytes (e.g., an untouched locked file).
    if files_identical(target, backup_path) {
        return Ok(());
    }

    clear_readonly_attr(target);

    // Stage into a sibling temp file and rename for atomic replacement.
    let parent = target.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "restore target has no parent directory",
        )
    })?;
    let tmp_path = parent.join(format!(".dimo-restore-{}", Uuid::new_v4()));
    std::fs::copy(backup_path, &tmp_path)?;

    let replace_result = match std::fs::rename(&tmp_path, target) {
        Ok(()) => Ok(()),
        Err(_) => {
            // On Windows, `rename` fails if destination exists and is read-only or requires
            // overwrite semantics. Remove/copy fallback ensures clean recovery.
            let _ = remove_file_force(target);
            match std::fs::rename(&tmp_path, target) {
                Ok(()) => Ok(()),
                Err(_) => {
                    let copy_res = std::fs::copy(&tmp_path, target).map(|_| ());
                    let _ = remove_file_force(&tmp_path);
                    copy_res
                }
            }
        }
    };

    if replace_result.is_err() {
        let _ = remove_file_force(&tmp_path);
        return replace_result;
    }

    if restore_readonly && let Ok(meta) = std::fs::metadata(target) {
        let mut perms = meta.permissions();
        perms.set_readonly(true);
        let _ = std::fs::set_permissions(target, perms);
    }
    Ok(())
}

fn files_identical(a: &Path, b: &Path) -> bool {
    let (Ok(bytes_a), Ok(bytes_b)) = (std::fs::read(a), std::fs::read(b)) else {
        return false;
    };
    bytes_a == bytes_b
}
