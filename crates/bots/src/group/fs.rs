//! Atomic, path-safe filesystem scaffolding and manifest sync for global `GroupSpace`
//! home directories (`~/.dimo/groups/<slug>/`, ADR-0093, `docs/specs/dimo-bot-v2.md` §2.2).

use std::{
    fs::OpenOptions,
    io::Write,
    path::{Component, Path, PathBuf},
};

use api_types::bot_v2::{BotStatus, GroupGovernanceMode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{GROUP_CHARTER_FILE, GROUP_MANIFEST_FILE, GroupMemberAssignment};
use crate::error::{BotError, BotResult};

pub const GROUP_MEMORY_FILE: &str = "MEMORY.md";
pub const GROUP_CONNECTORS_FILE: &str = "connectors.json";
pub const GROUP_MEMORY_TOPICS_DIR: &str = "memory/topics";
pub const GROUP_MEMORY_ARCHIVE_FILE: &str = "memory/archive.md";
pub const GROUP_ARTIFACTS_DIR: &str = "artifacts";
pub const GROUP_COLLECTION_DIR: &str = "collection";
pub const GROUP_MANIFEST_SCHEMA_VERSION: u32 = 2;

const MAX_SLUG_LEN: usize = 64;
const AUTO_SLUG_MAX_LEN: usize = 48;

/// Declarative `group.json` manifest synced between `~/.dimo/groups/<slug>/`
/// and SQLite (`group_spaces_v2` + `group_memberships_v2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupManifest {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub governance_mode: GroupGovernanceMode,
    pub status: BotStatus,
    #[serde(default)]
    pub members: Vec<GroupMemberAssignment>,
    pub schema_version: u32,
}

/// Default root directory for global `GroupSpace` homes (`~/.dimo/groups`).
pub fn default_groups_root() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".dimo")
        .join("groups")
}

/// Normalize and validate a group slug, deriving one from `fallback_name` when omitted.
pub fn normalize_and_validate_slug(
    explicit_slug: Option<&str>,
    fallback_name: &str,
) -> BotResult<String> {
    if let Some(raw) = explicit_slug {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(BotError::InvalidInput(
                "group slug cannot be empty".to_string(),
            ));
        }
        if trimmed.contains("..")
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed.contains('\0')
        {
            return Err(BotError::PathTraversal(format!(
                "unsafe group slug `{trimmed}`"
            )));
        }
        let normalized = trimmed.to_ascii_lowercase();
        validate_slug_syntax(&normalized)?;
        return Ok(normalized);
    }

    let mut derived = String::new();
    let mut prev_hyphen = false;
    for ch in fallback_name.chars() {
        if ch.is_ascii_alphanumeric() {
            derived.push(ch.to_ascii_lowercase());
            prev_hyphen = false;
        } else if !derived.is_empty() && !prev_hyphen {
            derived.push('-');
            prev_hyphen = true;
        }
        if derived.len() >= AUTO_SLUG_MAX_LEN {
            break;
        }
    }
    let derived = derived.trim_matches('-').to_string();
    if derived.is_empty() {
        let short_id = &Uuid::new_v4().simple().to_string()[..8];
        return Ok(format!("group-{short_id}"));
    }
    validate_slug_syntax(&derived)?;
    Ok(derived)
}

fn validate_slug_syntax(slug: &str) -> BotResult<()> {
    if slug.is_empty() || slug.len() > MAX_SLUG_LEN {
        return Err(BotError::InvalidInput(format!(
            "group slug `{slug}` must be between 1 and {MAX_SLUG_LEN} characters"
        )));
    }
    if slug.starts_with('-') || slug.ends_with('-') {
        return Err(BotError::InvalidInput(format!(
            "group slug `{slug}` cannot start or end with `-`"
        )));
    }
    if !slug
        .chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
    {
        return Err(BotError::InvalidInput(format!(
            "group slug `{slug}` may only contain lowercase ASCII letters, digits, and hyphens"
        )));
    }
    Ok(())
}

/// Strip Windows `\\?\` / `\\?\UNC\` verbatim prefixes returned by `fs::canonicalize`
/// so canonical group paths compare and serialize consistently with normal paths.
fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(raw) = path.to_str() {
            if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{unc}"));
            }
            if let Some(stripped) = raw.strip_prefix(r"\\?\") {
                return PathBuf::from(stripped);
            }
        }
    }
    path
}

fn canonicalize_clean(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(strip_windows_verbatim_prefix)
}

/// Resolve `~/.dimo/groups/<slug>` while guaranteeing the directory stays strictly inside
/// `groups_root`.
pub fn resolve_group_home_path(groups_root: &Path, slug: &str) -> BotResult<PathBuf> {
    if slug.contains("..") || slug.contains('/') || slug.contains('\\') || slug.contains('\0') {
        return Err(BotError::PathTraversal(format!(
            "unsafe group slug `{slug}`"
        )));
    }
    validate_slug_syntax(slug)?;
    std::fs::create_dir_all(groups_root)?;
    let canonical_root = canonicalize_clean(groups_root)?;
    let candidate = canonical_root.join(slug);
    if candidate.parent() != Some(canonical_root.as_path())
        || !candidate.starts_with(&canonical_root)
    {
        return Err(BotError::PathTraversal(format!(
            "group home path escapes groups root for slug `{slug}`"
        )));
    }
    Ok(candidate)
}

/// Validate a relative path inside `root`, rejecting traversal components and symlink escapes.
pub fn resolve_safe_relative_path(root: &Path, relative_path: &str) -> BotResult<PathBuf> {
    let trimmed = relative_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(BotError::InvalidInput(
            "relative file path cannot be empty".to_string(),
        ));
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return Err(BotError::PathTraversal(format!(
            "absolute path rejected: `{trimmed}`"
        )));
    }

    let rel = Path::new(trimmed);
    let mut normalized_rel = PathBuf::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => normalized_rel.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(BotError::PathTraversal(format!(
                    "path traversal rejected: `{trimmed}`"
                )));
            }
        }
    }
    if normalized_rel.as_os_str().is_empty() {
        return Err(BotError::InvalidInput(
            "relative file path resolves to root directory".to_string(),
        ));
    }

    let canonical_root = canonicalize_clean(root)?;
    let candidate = canonical_root.join(&normalized_rel);

    // Ensure the deepest existing ancestor does not symlink outside `canonical_root`.
    let mut probe = candidate.as_path();
    while !probe.exists() {
        let Some(parent) = probe.parent() else {
            break;
        };
        probe = parent;
    }
    if probe.exists() {
        let canonical_probe = canonicalize_clean(probe)?;
        if !canonical_probe.starts_with(&canonical_root) {
            return Err(BotError::PathTraversal(format!(
                "path `{trimmed}` resolves outside group home"
            )));
        }
    }

    Ok(candidate)
}

/// Atomically write `bytes` to `relative_path` under `root` via same-directory temp file,
/// `sync_all`, handle close, and `rename`.
pub fn atomic_write_file(root: &Path, relative_path: &str, bytes: &[u8]) -> BotResult<PathBuf> {
    let canonical_root = canonicalize_clean(root)?;
    let dest = resolve_safe_relative_path(&canonical_root, relative_path)?;
    let parent = dest.parent().ok_or_else(|| {
        BotError::InvalidInput(format!("file `{relative_path}` has no parent directory"))
    })?;
    std::fs::create_dir_all(parent)?;
    let canonical_parent = canonicalize_clean(parent)?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(BotError::PathTraversal(format!(
            "parent directory for `{relative_path}` escapes group home"
        )));
    }

    let file_name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| BotError::InvalidInput(format!("invalid file name `{relative_path}`")))?;
    let tmp_name = format!(".{file_name}.{}.tmp", Uuid::new_v4().simple());
    let tmp_path = canonical_parent.join(tmp_name);
    let final_path = canonical_parent.join(file_name);

    let write_result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp_path, &final_path)?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(BotError::Io(err));
    }

    Ok(final_path)
}

/// Scaffold the canonical Group Home directory layout (`docs/specs/dimo-bot-v2.md` §2.2):
/// `group.json`, `GROUP.md`, `MEMORY.md`, `connectors.json`, `memory/{topics,archive.md}`,
/// `artifacts/`, and `collection/`.
pub fn scaffold_group_home(
    groups_root: &Path,
    manifest: &GroupManifest,
    charter_markdown: Option<&str>,
) -> BotResult<PathBuf> {
    let home_dir = resolve_group_home_path(groups_root, &manifest.slug)?;
    if home_dir.join(GROUP_MANIFEST_FILE).exists() {
        return Err(BotError::InvalidInput(format!(
            "group home already exists for slug `{}` at `{}`",
            manifest.slug,
            home_dir.display()
        )));
    }

    std::fs::create_dir_all(&home_dir)?;
    let canonical_home = canonicalize_clean(&home_dir)?;
    let canonical_root = canonicalize_clean(groups_root)?;
    if !canonical_home.starts_with(&canonical_root) || canonical_home == canonical_root {
        return Err(BotError::PathTraversal(format!(
            "scaffolded group home `{}` escapes groups root",
            canonical_home.display()
        )));
    }

    for subdir in [
        GROUP_MEMORY_TOPICS_DIR,
        GROUP_ARTIFACTS_DIR,
        GROUP_COLLECTION_DIR,
    ] {
        let dir_path = resolve_safe_relative_path(&canonical_home, subdir)?;
        std::fs::create_dir_all(dir_path)?;
    }

    write_manifest_in_home(&canonical_home, manifest)?;

    let charter = charter_markdown
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(|text| format!("{text}\n"))
        .unwrap_or_else(|| default_group_charter(&manifest.name, manifest.governance_mode));
    atomic_write_file(&canonical_home, GROUP_CHARTER_FILE, charter.as_bytes())?;

    let memory_md = default_group_memory(&manifest.name);
    atomic_write_file(&canonical_home, GROUP_MEMORY_FILE, memory_md.as_bytes())?;

    let connectors_json = default_group_connectors_json();
    atomic_write_file(
        &canonical_home,
        GROUP_CONNECTORS_FILE,
        connectors_json.as_bytes(),
    )?;

    atomic_write_file(
        &canonical_home,
        GROUP_MEMORY_ARCHIVE_FILE,
        b"# Archived Group Memory\n",
    )?;

    Ok(canonical_home)
}

/// Atomically sync `group.json` inside an existing `GroupSpace` home directory after verifying
/// it resides strictly inside `groups_root`.
pub fn sync_group_manifest(
    groups_root: &Path,
    home_path: &Path,
    manifest: &GroupManifest,
) -> BotResult<()> {
    std::fs::create_dir_all(groups_root)?;
    let canonical_root = canonicalize_clean(groups_root)?;
    if !home_path.exists() {
        // Re-verify safe location before creating missing directory.
        let expected = resolve_group_home_path(&canonical_root, &manifest.slug)?;
        let normalized_home = strip_windows_verbatim_prefix(home_path.to_path_buf());
        if expected != normalized_home {
            return Err(BotError::PathTraversal(format!(
                "group home `{}` does not match canonical location under groups root",
                home_path.display()
            )));
        }
        std::fs::create_dir_all(&expected)?;
    }
    let canonical_home = canonicalize_clean(home_path)?;
    if canonical_home == canonical_root || !canonical_home.starts_with(&canonical_root) {
        return Err(BotError::PathTraversal(format!(
            "group home `{}` escapes groups root",
            home_path.display()
        )));
    }
    write_manifest_in_home(&canonical_home, manifest)
}

/// Validates that `home_path` exists and is a strict child of `groups_root`.
pub fn validate_deletable_group_home(
    groups_root: &Path,
    home_path: &Path,
) -> BotResult<Option<PathBuf>> {
    if !home_path.exists() {
        return Ok(None);
    }
    let canonical_root = canonicalize_clean(groups_root)?;
    let canonical_home = canonicalize_clean(home_path)?;
    if canonical_home == canonical_root || !canonical_home.starts_with(&canonical_root) {
        return Err(BotError::PathTraversal(format!(
            "refusing to delete group home `{}` outside groups root",
            home_path.display()
        )));
    }
    Ok(Some(canonical_home))
}

/// Delete a `GroupSpace` home directory after confirming it is a strict child of `groups_root`.
pub fn delete_group_home(groups_root: &Path, home_path: &Path) -> BotResult<bool> {
    let Some(canonical_home) = validate_deletable_group_home(groups_root, home_path)? else {
        return Ok(false);
    };
    std::fs::remove_dir_all(&canonical_home)?;
    Ok(true)
}

fn write_manifest_in_home(canonical_home: &Path, manifest: &GroupManifest) -> BotResult<()> {
    let mut payload = serde_json::to_string_pretty(manifest)?;
    payload.push('\n');
    atomic_write_file(canonical_home, GROUP_MANIFEST_FILE, payload.as_bytes())?;
    Ok(())
}

fn default_group_charter(name: &str, governance_mode: GroupGovernanceMode) -> String {
    format!(
        "# {name}\n\n\
         ## Mission\n\
         Coordinate member Bots across workspaces and hosts to deliver shared outcomes cleanly.\n\n\
         ## Governance\n\
         - Mode: `{}`\n\
         - Turns run sequentially; output `[PASS]` alone when you have no incremental findings, decisions, or actions.\n\
         - Address peer Bots with bare `@BotName ` (never in backticks); never repeat peer conclusions.\n\
         - Track shared multi-step work as `BotItem`s tagged with this group's `group_id`; put long drafts in `collection/` and link the filename.\n",
        governance_mode.as_str()
    )
}

fn default_group_memory(name: &str) -> String {
    format!(
        "# {name} — Shared Memory\n\n\
         ## Pinned Rules\n\
         - Record only shared group agreements, ownership boundaries, and verified conventions.\n\n\
         ## Shared Facts\n"
    )
}

fn default_group_connectors_json() -> String {
    format!(
        "{{\n  \"schemaVersion\": {},\n  \"bindings\": []\n}}\n",
        crate::connectors::CONNECTORS_FILE_SCHEMA_VERSION
    )
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn default_group_connectors_uses_connectors_schema_version_one() {
        let parsed: serde_json::Value =
            serde_json::from_str(&default_group_connectors_json()).expect("valid json");
        assert_eq!(
            parsed["schemaVersion"].as_u64(),
            Some(u64::from(crate::connectors::CONNECTORS_FILE_SCHEMA_VERSION))
        );
        assert_eq!(parsed["schemaVersion"].as_u64(), Some(1));
    }

    #[test]
    fn scaffold_and_resolve_strip_windows_verbatim_prefix() {
        let tmp = TempDir::new().unwrap();
        let manifest = GroupManifest {
            id: "grp-1".into(),
            slug: "ops-squad".into(),
            name: "Ops Squad".into(),
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            status: BotStatus::Active,
            members: Vec::new(),
            schema_version: GROUP_MANIFEST_SCHEMA_VERSION,
        };
        let home = scaffold_group_home(tmp.path(), &manifest, None).unwrap();
        assert!(
            !home.to_string_lossy().starts_with(r"\\?\"),
            "group home path should not carry Windows verbatim prefix: {}",
            home.display()
        );
        let connectors_raw = std::fs::read_to_string(home.join(GROUP_CONNECTORS_FILE)).unwrap();
        let connectors_json: serde_json::Value = serde_json::from_str(&connectors_raw).unwrap();
        assert_eq!(connectors_json["schemaVersion"].as_u64(), Some(1));
    }
}
