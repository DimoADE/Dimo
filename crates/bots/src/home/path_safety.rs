//! Path-traversal defense, symlink containment, and atomic file I/O for `Bot Home`.

use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::{BotError, BotResult};

/// Prefix used for atomic temporary files (ignored by watcher & bundle export).
pub const ATOMIC_TMP_PREFIX: &str = ".tmp.";

/// Validates and normalizes a user-supplied relative path inside `Bot Home`.
///
/// Rejects NUL bytes, absolute paths, Windows drive/UNC prefixes, and `..` traversal
/// across both `/` and `\` separators.
pub fn normalize_relative_path(relative_path: &str) -> BotResult<PathBuf> {
    if relative_path.contains('\0') {
        return Err(BotError::PathTraversal(
            "relative path must not contain NUL bytes".to_string(),
        ));
    }

    let trimmed = relative_path.trim();
    if trimmed.is_empty() {
        return Err(BotError::InvalidInput(
            "relative path cannot be empty".to_string(),
        ));
    }

    if trimmed.starts_with('/') || trimmed.starts_with('\\') || Path::new(trimmed).is_absolute() {
        return Err(BotError::PathTraversal(format!(
            "absolute path `{relative_path}` is not permitted"
        )));
    }

    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(BotError::PathTraversal(format!(
            "drive-prefixed path `{relative_path}` is not permitted"
        )));
    }

    let mut normalized = PathBuf::new();
    for segment in trimmed.split(['/', '\\']) {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(BotError::PathTraversal(format!(
                "parent traversal `..` in `{relative_path}` is not permitted"
            )));
        }
        // Extra safety against platform-specific prefix components.
        let seg_path = Path::new(segment);
        for comp in seg_path.components() {
            match comp {
                Component::Normal(part) => normalized.push(part),
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(BotError::PathTraversal(format!(
                        "unsafe path component in `{relative_path}`"
                    )));
                }
                Component::CurDir => {}
            }
        }
    }

    if normalized.as_os_str().is_empty() {
        return Err(BotError::InvalidInput(format!(
            "relative path `{relative_path}` must reference a path inside bot home"
        )));
    }

    Ok(normalized)
}

/// Validates a relative path and returns its canonical forward-slash (`/`)-separated form.
pub fn normalize_relative_posix(relative_path: &str) -> BotResult<String> {
    let rel = normalize_relative_path(relative_path)?;
    path_to_posix(&rel).ok_or_else(|| {
        BotError::InvalidInput(format!(
            "relative path `{relative_path}` contains invalid UTF-8"
        ))
    })
}

/// Resolves `relative_path` strictly inside `bot_home_dir`.
///
/// Rejects `..`, absolute paths, Windows prefixes, dangling symlinks, and any symlink
/// whose canonical target escapes `bot_home_dir`. Works for both existing files and
/// not-yet-created files inside existing or new subdirectories.
pub fn resolve_safe_path(bot_home_dir: &Path, relative_path: &str) -> BotResult<PathBuf> {
    let canonical_root = canonicalize_home_root(bot_home_dir)?;
    let rel = normalize_relative_path(relative_path)?;
    resolve_normalized_inside_root(&canonical_root, &rel, relative_path)
}

/// Resolves an optional subdirectory strictly inside `bot_home_dir`.
///
/// `None`, `""`, and `"."` resolve to the canonical `bot_home_dir` itself.
pub fn resolve_safe_dir(bot_home_dir: &Path, subdir: Option<&str>) -> BotResult<PathBuf> {
    let canonical_root = canonicalize_home_root(bot_home_dir)?;
    let Some(raw) = subdir.map(str::trim).filter(|s| !s.is_empty() && *s != ".") else {
        return Ok(canonical_root);
    };
    let rel = normalize_relative_path(raw)?;
    resolve_normalized_inside_root(&canonical_root, &rel, raw)
}

fn canonicalize_home_root(bot_home_dir: &Path) -> BotResult<PathBuf> {
    fs::canonicalize(bot_home_dir).map_err(|err| {
        if err.kind() == io::ErrorKind::NotFound {
            BotError::NotFound(format!(
                "bot home directory `{}` does not exist",
                bot_home_dir.display()
            ))
        } else {
            BotError::Io(err)
        }
    })
}

fn resolve_normalized_inside_root(
    canonical_root: &Path,
    rel: &Path,
    display_rel: &str,
) -> BotResult<PathBuf> {
    let mut current = canonical_root.to_path_buf();
    let mut existing_prefix = canonical_root.to_path_buf();
    let mut remaining_components: Vec<OsString> = Vec::new();
    let mut diverged_to_nonexistent = false;

    for component in rel.components() {
        let Component::Normal(segment) = component else {
            return Err(BotError::PathTraversal(format!(
                "unsafe path component in `{display_rel}`"
            )));
        };

        if diverged_to_nonexistent {
            remaining_components.push(segment.to_os_string());
            continue;
        }

        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    let resolved = fs::canonicalize(&current).map_err(|_| {
                        BotError::PathTraversal(format!(
                            "symlink `{display_rel}` cannot be resolved safely inside bot home"
                        ))
                    })?;
                    if !resolved.starts_with(canonical_root) {
                        return Err(BotError::PathTraversal(format!(
                            "symlink `{display_rel}` escapes bot home directory"
                        )));
                    }
                    existing_prefix = resolved;
                    current = existing_prefix.clone();
                } else {
                    existing_prefix = current.clone();
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                diverged_to_nonexistent = true;
                remaining_components.push(segment.to_os_string());
            }
            Err(err) => return Err(BotError::Io(err)),
        }
    }

    let canonical_existing = fs::canonicalize(&existing_prefix)?;
    if !canonical_existing.starts_with(canonical_root) {
        return Err(BotError::PathTraversal(format!(
            "resolved path `{display_rel}` escapes bot home directory"
        )));
    }

    let mut resolved = canonical_existing;
    for segment in remaining_components {
        resolved.push(segment);
    }

    Ok(resolved)
}

/// Atomically writes `bytes` to `target_path` using a sibling `.tmp.<uuid>` file,
/// `sync_all()`, and `rename()`.
pub fn atomic_write_bytes(target_path: &Path, bytes: &[u8]) -> BotResult<()> {
    let parent = target_path.parent().ok_or_else(|| {
        BotError::InvalidInput(format!(
            "cannot determine parent directory for `{}`",
            target_path.display()
        ))
    })?;
    fs::create_dir_all(parent)?;

    let tmp_name = format!("{ATOMIC_TMP_PREFIX}{}", Uuid::new_v4());
    let tmp_path = parent.join(tmp_name);

    let write_result = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(BotError::Io(err));
    }

    if let Err(err) = fs::rename(&tmp_path, target_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(BotError::Io(err));
    }

    #[cfg(unix)]
    if let Ok(dir) = fs::File::open(parent) {
        let _ = dir.sync_all();
    }

    Ok(())
}

/// Atomically writes UTF-8 `content` to `target_path`.
pub fn atomic_write_str(target_path: &Path, content: &str) -> BotResult<()> {
    atomic_write_bytes(target_path, content.as_bytes())
}

/// Computes lowercase hex-encoded SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Converts a relative `Path` into a forward-slash (`/`)-separated string.
pub fn path_to_posix(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        if let Component::Normal(segment) = component {
            parts.push(segment.to_str()?);
        }
    }
    Some(parts.join("/"))
}

/// Computes a POSIX-style relative path of `full_path` beneath `root`.
pub fn to_posix_relative(root: &Path, full_path: &Path) -> Option<String> {
    if let Ok(rel) = full_path.strip_prefix(root) {
        return path_to_posix(rel);
    }

    let stripped_root = strip_verbatim_prefix(root);
    let stripped_full = strip_verbatim_prefix(full_path);
    stripped_full
        .strip_prefix(stripped_root)
        .ok()
        .and_then(path_to_posix)
}

/// Strips Windows extended-length verbatim path prefix (`\\?\`) when comparing paths
/// returned by OS watchers vs `std::fs::canonicalize`.
pub(crate) fn strip_verbatim_prefix(path: &Path) -> &Path {
    if let Some(raw) = path.to_str()
        && let Some(stripped) = raw.strip_prefix(r"\\?\")
    {
        return Path::new(stripped);
    }
    path
}

/// Returns `true` if `file_name` matches an atomic temporary file created by Dimo Host.
pub fn is_temp_file_name(file_name: &str) -> bool {
    file_name.starts_with(ATOMIC_TMP_PREFIX)
}
