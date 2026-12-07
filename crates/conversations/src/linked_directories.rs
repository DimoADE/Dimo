use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex as StdMutex, OnceLock},
};

use agents::AgentId;
use db::models::{
    project_link::{SessionDirectorySource, SessionExtraDirectoryView},
    workspace::Workspace,
    workspace_repo::RepoWithTargetBranch,
};
use services::services::project_link::{
    is_git_directory, normalize_directory_path, path_dedup_key,
};
use sha2::{Digest, Sha256};
use utils::path::normalize_windows_extended_path_prefix;
use uuid::Uuid;

/// Hard UTF-8 byte budget for the injected `<linked_projects>` system context block
/// (kept comfortably below Codex's 4 KiB per-item context cap).
pub const MAX_LINKED_PROJECTS_CONTEXT_BYTES: usize = 3_600;

/// Active worktree workspace isolation boundary and materialized member worktrees.
/// Supplied when `workspace.use_worktree == true` so linked-directory resolution
/// prevents primary-checkout leaks and projects isolated sibling worktrees into
/// `<linked_projects>`.
#[derive(Debug, Clone)]
pub struct WorktreeIsolationContext<'a> {
    pub workspace: &'a Workspace,
    pub container_ref: Option<&'a str>,
    pub members: &'a [RepoWithTargetBranch],
    pub allow_primary_checkout_access: bool,
}

/// A resolved linked directory ready for prompt context rendering and UI/runtime use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLinkedDirectory {
    pub display_name: String,
    pub stored_path: PathBuf,
    pub canonical_path: Option<PathBuf>,
    pub is_git: bool,
    pub source: SessionDirectorySource,
    /// When `Some(branch)`, this entry represents an isolated sibling member
    /// worktree inside the current multi-project worktree bundle rather than a
    /// non-isolated external directory.
    pub isolated_worktree_branch: Option<String>,
}

fn canonicalize_normalized(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() {
        return None;
    }
    std::fs::canonicalize(path)
        .ok()
        .map(normalize_windows_extended_path_prefix)
        .map(|canonical| normalize_directory_path(&canonical.to_string_lossy()))
        .filter(|normalized| !normalized.is_empty())
        .map(PathBuf::from)
}

fn matches_excluded(
    stored_key: &str,
    canonical_key: Option<&str>,
    excluded_keys: &HashSet<String>,
) -> bool {
    excluded_keys.contains(stored_key)
        || canonical_key.is_some_and(|key| excluded_keys.contains(key))
}

/// Merge workspace repository roots and effective linked directories into:
/// 1. `sandbox_roots`: dual-path normalized list containing both `stored_path` and
///    `canonical_path` (when distinct) for every allowed directory, excluding `cwd`
///    and `canonical(cwd)`, stably deduplicated (case-insensitive on Windows).
/// 2. `prompt_entries`: deduplicated display entries using `stored_path` only,
///    ordered with `SessionOverride` ahead of `ProjectLink` for prompt budget priority.
pub fn expand_dual_sandbox_roots(
    working_dir: &str,
    workspace_roots: Vec<PathBuf>,
    linked_dirs: &[SessionExtraDirectoryView],
) -> (Vec<PathBuf>, Vec<ResolvedLinkedDirectory>) {
    expand_dual_sandbox_roots_with_worktree_isolation(
        working_dir,
        workspace_roots,
        linked_dirs,
        None,
    )
}

/// Worktree-aware variant of [`expand_dual_sandbox_roots`].
///
/// When `worktree_isolation` is `Some(iso)` with `iso.workspace.use_worktree == true`:
/// - Every non-primary isolated member worktree (`workspace.repo_path_for_workspace_repo(&member)`
///   != `cwd`) is added to both `sandbox_roots` and `prompt_entries` with
///   `isolated_worktree_branch = Some(workspace.branch)`.
/// - When `!iso.allow_primary_checkout_access` (the strict default), `ProjectLink` entries
///   that correspond to an already-materialized member (by `source_project_id` or normalized
///   primary checkout path) OR that are un-isolated Git repositories are excluded from both
///   `sandbox_roots` and `prompt_entries`. Non-Git `ProjectLink` reference directories and
///   explicit `SessionOverride` entries remain mounted.
/// - When `iso.allow_primary_checkout_access == true`, existing P0 `ProjectLink` behavior is
///   preserved alongside isolated member worktrees, deduplicated cleanly by path.
pub fn expand_dual_sandbox_roots_with_worktree_isolation(
    working_dir: &str,
    workspace_roots: Vec<PathBuf>,
    linked_dirs: &[SessionExtraDirectoryView],
    worktree_isolation: Option<&WorktreeIsolationContext<'_>>,
) -> (Vec<PathBuf>, Vec<ResolvedLinkedDirectory>) {
    let cwd_stored = normalize_directory_path(working_dir);
    let cwd_canonical = (!cwd_stored.is_empty())
        .then(|| canonicalize_normalized(Path::new(&cwd_stored)))
        .flatten();

    let mut excluded_keys = HashSet::new();
    if !cwd_stored.is_empty() {
        excluded_keys.insert(path_dedup_key(&cwd_stored));
    }
    if let Some(ref canon) = cwd_canonical {
        excluded_keys.insert(path_dedup_key(&canon.to_string_lossy()));
    }

    let mut sandbox_roots = Vec::new();
    let mut seen_sandbox_keys = HashSet::new();

    let mut push_dual_sandbox = |stored: &Path, stored_key: &str, canonical: Option<&Path>| {
        if seen_sandbox_keys.insert(stored_key.to_string()) {
            sandbox_roots.push(stored.to_path_buf());
        }
        if let Some(canon) = canonical {
            let canon_key = path_dedup_key(&canon.to_string_lossy());
            if !canon_key.is_empty()
                && !excluded_keys.contains(&canon_key)
                && seen_sandbox_keys.insert(canon_key)
            {
                sandbox_roots.push(canon.to_path_buf());
            }
        }
    };

    // 1. Existing workspace repository roots first.
    for root in workspace_roots {
        let normalized = normalize_directory_path(&root.to_string_lossy());
        if normalized.is_empty() {
            continue;
        }
        let stored = PathBuf::from(&normalized);
        let stored_key = path_dedup_key(&normalized);
        let canonical = canonicalize_normalized(&stored);
        let canonical_key = canonical
            .as_ref()
            .map(|p| path_dedup_key(&p.to_string_lossy()));
        if matches_excluded(&stored_key, canonical_key.as_deref(), &excluded_keys) {
            continue;
        }
        push_dual_sandbox(&stored, &stored_key, canonical.as_deref());
    }

    struct CandidateEntry {
        resolved: ResolvedLinkedDirectory,
        stored_key: String,
        canonical_key: Option<String>,
    }

    let active_isolation = worktree_isolation.filter(|iso| iso.workspace.use_worktree);
    let mut member_primary_keys = HashSet::new();
    let mut member_source_project_ids = HashSet::new();
    let mut isolated_member_candidates = Vec::new();

    if let Some(iso) = active_isolation {
        member_source_project_ids.insert(iso.workspace.project_id);
        let ws_with_container = iso
            .container_ref
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(|container| {
                let mut ws = iso.workspace.clone();
                ws.container_ref = Some(container.to_string());
                ws
            });

        for member in iso.members {
            if let Some(source_project_id) = member.source_project_id {
                member_source_project_ids.insert(source_project_id);
            }
            let primary_normalized =
                normalize_directory_path(&member.repo.path.to_string_lossy());
            if !primary_normalized.is_empty() {
                member_primary_keys.insert(path_dedup_key(&primary_normalized));
                if let Some(primary_canon) =
                    canonicalize_normalized(Path::new(&primary_normalized))
                {
                    member_primary_keys.insert(path_dedup_key(&primary_canon.to_string_lossy()));
                }
            }

            let Some(ref ws_with_container) = ws_with_container else {
                continue;
            };
            let Some(member_worktree_path) =
                ws_with_container.repo_path_for_workspace_repo(member)
            else {
                continue;
            };
            let normalized =
                normalize_directory_path(&member_worktree_path.to_string_lossy());
            if normalized.is_empty() {
                continue;
            }
            let stored = PathBuf::from(&normalized);
            let stored_key = path_dedup_key(&normalized);
            let canonical = canonicalize_normalized(&stored);
            let canonical_key = canonical
                .as_ref()
                .map(|p| path_dedup_key(&p.to_string_lossy()));
            if matches_excluded(&stored_key, canonical_key.as_deref(), &excluded_keys) {
                continue;
            }
            push_dual_sandbox(&stored, &stored_key, canonical.as_deref());
            let display_name = if !member.repo.display_name.trim().is_empty() {
                member.repo.display_name.clone()
            } else {
                member.effective_dir_name().to_string()
            };
            isolated_member_candidates.push(CandidateEntry {
                resolved: ResolvedLinkedDirectory {
                    display_name,
                    stored_path: stored,
                    canonical_path: canonical,
                    is_git: true,
                    source: SessionDirectorySource::ProjectLink,
                    isolated_worktree_branch: Some(iso.workspace.branch.clone()),
                },
                stored_key,
                canonical_key,
            });
        }
    }

    // 2. Resolve existing linked directories once (filtering out missing paths, cwd,
    //    and primary checkouts blocked by strict worktree isolation).
    let mut candidates = Vec::new();
    for entry in linked_dirs.iter().filter(|entry| entry.path_exists) {
        let normalized = normalize_directory_path(&entry.path);
        if normalized.is_empty() {
            continue;
        }
        let stored = PathBuf::from(&normalized);
        let stored_key = path_dedup_key(&normalized);
        let canonical = canonicalize_normalized(&stored);
        let canonical_key = canonical
            .as_ref()
            .map(|p| path_dedup_key(&p.to_string_lossy()));
        if matches_excluded(&stored_key, canonical_key.as_deref(), &excluded_keys) {
            continue;
        }

        if let Some(iso) = active_isolation
            && !iso.allow_primary_checkout_access
        {
            let matches_member_primary_path = matches_excluded(
                &stored_key,
                canonical_key.as_deref(),
                &member_primary_keys,
            );
            if entry.source == SessionDirectorySource::ProjectLink {
                let matches_member_project = entry
                    .target_project_id
                    .is_some_and(|project_id| member_source_project_ids.contains(&project_id));
                let is_git_repo = entry.is_git || is_git_directory(&stored);
                if matches_member_project || matches_member_primary_path || is_git_repo {
                    continue;
                }
            } else if matches_member_primary_path {
                continue;
            }
        }

        candidates.push(CandidateEntry {
            resolved: ResolvedLinkedDirectory {
                display_name: entry.display_name.clone(),
                stored_path: stored,
                canonical_path: canonical,
                is_git: entry.is_git,
                source: entry.source,
                isolated_worktree_branch: None,
            },
            stored_key,
            canonical_key,
        });
    }

    // Sandbox merge order per spec Section 5.1: workspace_repos -> project_links -> session_extras.
    for candidate in candidates
        .iter()
        .filter(|c| c.resolved.source == SessionDirectorySource::ProjectLink)
        .chain(
            candidates
                .iter()
                .filter(|c| c.resolved.source == SessionDirectorySource::SessionOverride),
        )
    {
        push_dual_sandbox(
            &candidate.resolved.stored_path,
            &candidate.stored_key,
            candidate.resolved.canonical_path.as_deref(),
        );
    }

    // Prompt entries prioritize isolated sibling worktrees, then SessionOverride,
    // then ProjectLink, deduplicated by path.
    let mut prompt_entries = Vec::new();
    let mut seen_prompt_keys = HashSet::new();
    for candidate in isolated_member_candidates
        .iter()
        .chain(
            candidates
                .iter()
                .filter(|c| c.resolved.source == SessionDirectorySource::SessionOverride),
        )
        .chain(
            candidates
                .iter()
                .filter(|c| c.resolved.source != SessionDirectorySource::SessionOverride),
        )
    {
        let already_seen = seen_prompt_keys.contains(&candidate.stored_key)
            || candidate
                .canonical_key
                .as_ref()
                .is_some_and(|key| seen_prompt_keys.contains(key));
        if already_seen {
            continue;
        }
        seen_prompt_keys.insert(candidate.stored_key.clone());
        if let Some(ref canon_key) = candidate.canonical_key {
            seen_prompt_keys.insert(canon_key.clone());
        }
        prompt_entries.push(candidate.resolved.clone());
    }

    (sandbox_roots, prompt_entries)
}

/// Format the `<linked_projects>` system context block (spec Section 5.4), enforcing
/// a strict `<= MAX_LINKED_PROJECTS_CONTEXT_BYTES` (3,600 bytes) UTF-8 budget.
///
/// Prioritizes isolated sibling worktrees and `SessionOverride` entries ahead of
/// `ProjectLink` entries and truncates only at whole-line boundaries with a trailing
/// `... (+N more linked directories)` summary.
pub fn format_linked_projects_context(
    working_dir: &str,
    working_dir_is_git: bool,
    entries: &[ResolvedLinkedDirectory],
) -> Option<String> {
    if entries.is_empty() {
        return None;
    }

    let workspace_kind = if working_dir_is_git { "git" } else { "folder" };
    let normalized_cwd = normalize_directory_path(working_dir);
    let workspace_display = if normalized_cwd.is_empty() {
        working_dir.trim().to_string()
    } else {
        normalized_cwd
    };

    let prioritized: Vec<&ResolvedLinkedDirectory> = entries
        .iter()
        .filter(|entry| entry.isolated_worktree_branch.is_some())
        .chain(entries.iter().filter(|entry| {
            entry.isolated_worktree_branch.is_none()
                && entry.source == SessionDirectorySource::SessionOverride
        }))
        .chain(entries.iter().filter(|entry| {
            entry.isolated_worktree_branch.is_none()
                && entry.source != SessionDirectorySource::SessionOverride
        }))
        .collect();

    let lines: Vec<String> = prioritized
        .iter()
        .map(|entry| {
            let kind_label = match entry.isolated_worktree_branch.as_deref() {
                Some(branch) => {
                    let trimmed = branch.trim().replace(['\r', '\n'], " ");
                    if trimmed.is_empty() {
                        "isolated worktree".to_string()
                    } else {
                        format!("isolated worktree, branch: {trimmed}")
                    }
                }
                None => if entry.is_git { "git" } else { "folder" }.to_string(),
            };
            let name = entry.display_name.replace(['\r', '\n'], " ");
            let path = normalize_directory_path(&entry.stored_path.to_string_lossy());
            let path_display = if path.is_empty() {
                entry.stored_path.to_string_lossy().into_owned()
            } else {
                path
            };
            format!("- {name} ({kind_label}): {path_display}\n")
        })
        .collect();

    let header_prefix = "<linked_projects>\nCurrent workspace: ";
    let header_suffix = format!(
        " ({workspace_kind})\nLinked directories authorized for cross-project work:\n"
    );
    let footer = "Run git commands inside the specific repository directory when modifying linked repositories.\n</linked_projects>";

    let make_header = |ws: &str| format!("{header_prefix}{ws}{header_suffix}");
    let mut header = make_header(&workspace_display);

    // If all entries fit within the budget, emit the full list without truncation.
    let all_lines_bytes: usize = lines.iter().map(String::len).sum();
    if header.len() + all_lines_bytes + footer.len() <= MAX_LINKED_PROJECTS_CONTEXT_BYTES {
        let mut out = String::with_capacity(header.len() + all_lines_bytes + footer.len());
        out.push_str(&header);
        for line in &lines {
            out.push_str(line);
        }
        out.push_str(footer);
        return Some(out);
    }

    // Ensure even the empty-entry envelope (header + overflow line + footer) fits in 3,600 bytes.
    let max_overflow_line = format!("... (+{} more linked directories)\n", lines.len());
    let fixed_overhead =
        header_prefix.len() + header_suffix.len() + max_overflow_line.len() + footer.len();
    if header.len() + max_overflow_line.len() + footer.len() > MAX_LINKED_PROJECTS_CONTEXT_BYTES {
        let max_ws_bytes = MAX_LINKED_PROJECTS_CONTEXT_BYTES.saturating_sub(fixed_overhead);
        let truncated_ws = truncate_utf8_with_ellipsis(&workspace_display, max_ws_bytes);
        header = make_header(&truncated_ws);
    }

    let total = lines.len();
    let mut prefix_bytes = 0usize;
    let mut best_count = 0usize;
    for (idx, line) in lines.iter().enumerate() {
        let candidate_count = idx + 1;
        let remaining = total - candidate_count;
        if remaining == 0 {
            if header.len() + prefix_bytes + line.len() + footer.len()
                <= MAX_LINKED_PROJECTS_CONTEXT_BYTES
            {
                best_count = candidate_count;
            }
            break;
        }
        let overflow_len = format!("... (+{remaining} more linked directories)\n").len();
        if header.len() + prefix_bytes + line.len() + overflow_len + footer.len()
            <= MAX_LINKED_PROJECTS_CONTEXT_BYTES
        {
            prefix_bytes += line.len();
            best_count = candidate_count;
        } else {
            break;
        }
    }

    let remaining = total - best_count;
    let overflow_line = if remaining > 0 {
        format!("... (+{remaining} more linked directories)\n")
    } else {
        String::new()
    };

    let mut out = String::with_capacity(MAX_LINKED_PROJECTS_CONTEXT_BYTES);
    out.push_str(&header);
    for line in &lines[..best_count] {
        out.push_str(line);
    }
    out.push_str(&overflow_line);
    out.push_str(footer);
    debug_assert!(out.len() <= MAX_LINKED_PROJECTS_CONTEXT_BYTES);
    Some(out)
}

fn truncate_utf8_with_ellipsis(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    const ELLIPSIS: &str = "...";
    if max_bytes <= ELLIPSIS.len() {
        return ELLIPSIS[..max_bytes].to_string();
    }
    let budget = max_bytes - ELLIPSIS.len();
    let mut end = 0;
    for (idx, ch) in text.char_indices() {
        let next = idx + ch.len_utf8();
        if next > budget {
            break;
        }
        end = next;
    }
    format!("{}{ELLIPSIS}", &text[..end])
}

/// Deterministic fingerprint of the agent-facing `<linked_projects>` context for a turn.
/// Changes whenever the agent, working directory, git status, or effective linked set changes.
pub fn linked_projects_fingerprint(
    agent_id: &AgentId,
    working_dir: &str,
    working_dir_is_git: bool,
    entries: &[ResolvedLinkedDirectory],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(agent_id.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(path_dedup_key(working_dir).as_bytes());
    hasher.update(b"\0");
    hasher.update(if working_dir_is_git { b"1" } else { b"0" });
    hasher.update(b"\0");
    for entry in entries {
        let source_tag: &[u8] = if entry.isolated_worktree_branch.is_some() {
            b"isolated_worktree"
        } else {
            match entry.source {
                SessionDirectorySource::SessionOverride => b"session",
                SessionDirectorySource::ProjectLink => b"project",
            }
        };
        hasher.update(source_tag);
        hasher.update(b"|");
        if let Some(branch) = entry.isolated_worktree_branch.as_deref() {
            hasher.update(branch.trim().as_bytes());
        }
        hasher.update(b"|");
        hasher.update(entry.display_name.as_bytes());
        hasher.update(b"|");
        hasher.update(if entry.is_git { b"1" } else { b"0" });
        hasher.update(b"|");
        hasher.update(path_dedup_key(&entry.stored_path.to_string_lossy()).as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
}

fn injected_fingerprints() -> &'static StdMutex<HashMap<Uuid, String>> {
    static FINGERPRINTS: OnceLock<StdMutex<HashMap<Uuid, String>>> = OnceLock::new();
    FINGERPRINTS.get_or_init(|| StdMutex::new(HashMap::new()))
}

pub fn should_inject_linked_projects(conversation_id: Uuid, fingerprint: &str) -> bool {
    injected_fingerprints()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&conversation_id)
        .map(String::as_str)
        != Some(fingerprint)
}

pub fn commit_linked_projects_fingerprint(conversation_id: Uuid, fingerprint: Option<String>) {
    let mut guard = injected_fingerprints()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match fingerprint {
        Some(fp) => {
            if guard.len() > 2048 && !guard.contains_key(&conversation_id) {
                guard.clear();
            }
            guard.insert(conversation_id, fp);
        }
        None => {
            guard.remove(&conversation_id);
        }
    }
}

pub fn clear_linked_projects_fingerprint(conversation_id: Uuid) {
    injected_fingerprints()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&conversation_id);
}

/// Conditionally prepend the rendered `<linked_projects>` system context into
/// `agent_blocks` when `fingerprint` has not yet been committed for `conversation_id`.
/// Leaves any separate `display_blocks` / `display_text` untouched.
pub(crate) fn maybe_inject_linked_projects_into_blocks(
    conversation_id: Uuid,
    agent_blocks: &mut Vec<agents::AgentContentBlock>,
    context: Option<&str>,
    fingerprint: Option<&str>,
) -> bool {
    let (Some(context), Some(fingerprint)) = (context, fingerprint) else {
        return false;
    };
    if context.trim().is_empty() || !should_inject_linked_projects(conversation_id, fingerprint) {
        return false;
    }
    if let Some(agents::AgentContentBlock::Text { text }) = agent_blocks
        .iter_mut()
        .find(|block| matches!(block, agents::AgentContentBlock::Text { .. }))
    {
        if text.trim().is_empty() {
            *text = context.to_string();
        } else {
            *text = format!("{context}\n\n{text}");
        }
    } else {
        agent_blocks.insert(
            0,
            agents::AgentContentBlock::Text {
                text: context.to_string(),
            },
        );
    }
    true
}

/// Returns `true` when `canonical_path` lies inside (or equals) any root in `canonical_roots`.
/// Uses component-level prefix comparison so sibling prefixes (e.g. `/foo` vs `/foobar`)
/// never falsely match, while normalizing Windows extended prefixes and case.
pub(crate) fn path_is_within_allowed_roots(
    canonical_path: &Path,
    canonical_roots: &[PathBuf],
) -> bool {
    let file_norm = normalize_windows_extended_path_prefix(canonical_path);
    if file_norm.as_os_str().is_empty() {
        return false;
    }
    canonical_roots.iter().any(|root| {
        let root_norm = normalize_windows_extended_path_prefix(root);
        if root_norm.as_os_str().is_empty() {
            return false;
        }
        #[cfg(windows)]
        {
            let mut file_components = file_norm.components();
            for root_component in root_norm.components() {
                let Some(file_component) = file_components.next() else {
                    return false;
                };
                let root_part = root_component.as_os_str().to_string_lossy().to_lowercase();
                let file_part = file_component.as_os_str().to_string_lossy().to_lowercase();
                if root_part != file_part {
                    return false;
                }
            }
            true
        }
        #[cfg(not(windows))]
        {
            file_norm.starts_with(&root_norm)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use db::models::project_link::LinkedDirectoryAccessMode;

    fn sample_view(
        path: &Path,
        display_name: &str,
        is_git: bool,
        path_exists: bool,
        source: SessionDirectorySource,
    ) -> SessionExtraDirectoryView {
        SessionExtraDirectoryView {
            id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            target_project_id: None,
            path: path.to_string_lossy().into_owned(),
            display_name: display_name.to_string(),
            is_git,
            path_exists,
            access_mode: LinkedDirectoryAccessMode::ReadWrite,
            source,
        }
    }

    #[test]
    fn expand_excludes_cwd_and_missing_paths_and_deduplicates_stably() {
        let cwd = tempfile::tempdir().expect("cwd");
        let repo_a = tempfile::tempdir().expect("repo_a");
        let repo_b = tempfile::tempdir().expect("repo_b");
        let missing = cwd.path().join("does-not-exist");

        let linked = vec![
            sample_view(
                cwd.path(),
                "self-cwd",
                true,
                true,
                SessionDirectorySource::ProjectLink,
            ),
            sample_view(
                &missing,
                "missing-dir",
                false,
                false,
                SessionDirectorySource::ProjectLink,
            ),
            sample_view(
                repo_a.path(),
                "backend",
                true,
                true,
                SessionDirectorySource::ProjectLink,
            ),
            sample_view(
                repo_b.path(),
                "shared",
                false,
                true,
                SessionDirectorySource::SessionOverride,
            ),
            // Duplicate of repo_a should be deduplicated cleanly
            sample_view(
                repo_a.path(),
                "backend-dup",
                true,
                true,
                SessionDirectorySource::SessionOverride,
            ),
        ];

        let (sandbox_roots, prompt_entries) = expand_dual_sandbox_roots(
            &cwd.path().to_string_lossy(),
            vec![cwd.path().to_path_buf(), repo_a.path().to_path_buf()],
            &linked,
        );

        let cwd_key = path_dedup_key(&cwd.path().to_string_lossy());
        assert!(
            sandbox_roots
                .iter()
                .all(|p| path_dedup_key(&p.to_string_lossy()) != cwd_key),
            "cwd must be excluded from sandbox_roots"
        );
        assert!(
            sandbox_roots
                .iter()
                .all(|p| !p.to_string_lossy().contains("does-not-exist")),
            "missing paths must be excluded"
        );

        let repo_a_key = path_dedup_key(&repo_a.path().to_string_lossy());
        let repo_b_key = path_dedup_key(&repo_b.path().to_string_lossy());
        assert!(
            sandbox_roots
                .iter()
                .any(|p| path_dedup_key(&p.to_string_lossy()) == repo_a_key)
        );
        assert!(
            sandbox_roots
                .iter()
                .any(|p| path_dedup_key(&p.to_string_lossy()) == repo_b_key)
        );

        // Prompt entries prioritize SessionOverride ahead of ProjectLink and deduplicate repo_a.
        assert_eq!(prompt_entries.len(), 2);
        assert_eq!(prompt_entries[0].display_name, "shared");
        assert_eq!(
            prompt_entries[0].source,
            SessionDirectorySource::SessionOverride
        );
        assert_eq!(prompt_entries[1].display_name, "backend-dup");
        assert_eq!(
            prompt_entries[1].source,
            SessionDirectorySource::SessionOverride
        );
    }

    #[test]
    fn expand_strips_windows_extended_prefix_and_deduplicates_case_insensitively() {
        let cwd = tempfile::tempdir().expect("cwd");
        let dir_a = tempfile::tempdir().expect("dir_a");

        #[cfg(windows)]
        let raw_with_prefix = format!(r"\\?\{}", dir_a.path().display());
        #[cfg(not(windows))]
        let raw_with_prefix = dir_a.path().to_string_lossy().into_owned();

        let mut view = sample_view(
            Path::new(&raw_with_prefix),
            "linked-a",
            true,
            true,
            SessionDirectorySource::ProjectLink,
        );
        view.path = raw_with_prefix;

        let (sandbox_roots, prompt_entries) =
            expand_dual_sandbox_roots(&cwd.path().to_string_lossy(), Vec::new(), &[view]);

        assert!(!sandbox_roots.is_empty());
        for root in &sandbox_roots {
            assert!(
                !root.to_string_lossy().starts_with(r"\\?\"),
                "extended prefix must be stripped: {}",
                root.display()
            );
        }
        assert_eq!(prompt_entries.len(), 1);
        assert!(
            !prompt_entries[0]
                .stored_path
                .to_string_lossy()
                .starts_with(r"\\?\")
        );

        #[cfg(windows)]
        {
            let upper_cwd = cwd.path().to_string_lossy().to_uppercase();
            let lower_cwd = cwd.path().to_string_lossy().to_lowercase();
            let self_view = sample_view(
                Path::new(&lower_cwd),
                "cwd-case-diff",
                false,
                true,
                SessionDirectorySource::SessionOverride,
            );
            let (roots_case, entries_case) =
                expand_dual_sandbox_roots(&upper_cwd, vec![PathBuf::from(&lower_cwd)], &[self_view]);
            assert!(
                roots_case.is_empty(),
                "case-variant cwd must be excluded on Windows"
            );
            assert!(entries_case.is_empty());
        }
    }

    #[test]
    fn expand_includes_both_stored_and_canonical_paths_for_symlinks() {
        let base = tempfile::tempdir().expect("base");
        let cwd = base.path().join("workspace");
        let real_target = base.path().join("real-backend");
        let link_path = base.path().join("link-backend");
        std::fs::create_dir_all(&cwd).expect("cwd");
        std::fs::create_dir_all(&real_target).expect("real_target");

        #[cfg(unix)]
        let linked_ok = std::os::unix::fs::symlink(&real_target, &link_path).is_ok();
        #[cfg(windows)]
        let linked_ok = std::os::windows::fs::symlink_dir(&real_target, &link_path).is_ok();

        if !linked_ok {
            // Unprivileged Windows environments without Developer Mode may disallow symlink creation.
            return;
        }

        let view = sample_view(
            &link_path,
            "backend",
            true,
            true,
            SessionDirectorySource::ProjectLink,
        );
        let (sandbox_roots, prompt_entries) =
            expand_dual_sandbox_roots(&cwd.to_string_lossy(), Vec::new(), &[view]);

        let stored_key = path_dedup_key(&link_path.to_string_lossy());
        let canonical_target = canonicalize_normalized(&real_target).expect("canonical target");
        let canon_key = path_dedup_key(&canonical_target.to_string_lossy());

        assert!(
            sandbox_roots
                .iter()
                .any(|p| path_dedup_key(&p.to_string_lossy()) == stored_key),
            "sandbox_roots must contain stored symlink path"
        );
        assert!(
            sandbox_roots
                .iter()
                .any(|p| path_dedup_key(&p.to_string_lossy()) == canon_key),
            "sandbox_roots must contain canonical target path"
        );
        assert_eq!(prompt_entries.len(), 1);
        assert_eq!(
            path_dedup_key(&prompt_entries[0].stored_path.to_string_lossy()),
            stored_key,
            "prompt entry must display stored_path only"
        );
        assert_eq!(
            prompt_entries[0]
                .canonical_path
                .as_ref()
                .map(|p| path_dedup_key(&p.to_string_lossy())),
            Some(canon_key)
        );
    }

    #[test]
    fn format_linked_projects_context_returns_none_when_empty() {
        assert_eq!(
            format_linked_projects_context("/workspace/frontend", true, &[]),
            None
        );
    }

    #[test]
    fn format_linked_projects_context_matches_exact_spec_format() {
        let entries = vec![
            ResolvedLinkedDirectory {
                display_name: "backend".to_string(),
                stored_path: PathBuf::from("/path/to/backend"),
                canonical_path: Some(PathBuf::from("/real/path/to/backend")),
                is_git: true,
                source: SessionDirectorySource::ProjectLink,
                isolated_worktree_branch: None,
            },
            ResolvedLinkedDirectory {
                display_name: "shared-types".to_string(),
                stored_path: PathBuf::from("/path/to/shared-types"),
                canonical_path: None,
                is_git: false,
                source: SessionDirectorySource::ProjectLink,
                isolated_worktree_branch: None,
            },
        ];

        let rendered = format_linked_projects_context("/path/to/frontend", true, &entries)
            .expect("non-empty context");
        let expected = "\
<linked_projects>
Current workspace: /path/to/frontend (git)
Linked directories authorized for cross-project work:
- backend (git): /path/to/backend
- shared-types (folder): /path/to/shared-types
Run git commands inside the specific repository directory when modifying linked repositories.
</linked_projects>";
        assert_eq!(rendered, expected);
        assert!(
            !rendered.contains("/real/path/to/backend"),
            "prompt context must use stored_path only, not canonical_path"
        );
    }

    #[test]
    fn format_linked_projects_context_enforces_3600_byte_budget_with_priority_and_utf8_safety() {
        let mut entries = Vec::new();
        // Add many ProjectLink entries first (with multi-byte CJK names).
        for idx in 0..45 {
            entries.push(ResolvedLinkedDirectory {
                display_name: format!("关联项目-模块-{idx:02}"),
                stored_path: PathBuf::from(format!(
                    "/very/long/organization/monorepo/services/project-link-directory-{idx:02}/workspace"
                )),
                canonical_path: None,
                is_git: idx % 2 == 0,
                source: SessionDirectorySource::ProjectLink,
                isolated_worktree_branch: None,
            });
        }
        // Append high-priority SessionOverride entries at the end of the slice.
        entries.push(ResolvedLinkedDirectory {
            display_name: "临时挂载-核心服务".to_string(),
            stored_path: PathBuf::from("/session/override/core-service"),
            canonical_path: None,
            is_git: true,
            source: SessionDirectorySource::SessionOverride,
            isolated_worktree_branch: None,
        });
        entries.push(ResolvedLinkedDirectory {
            display_name: "临时挂载-脚本目录".to_string(),
            stored_path: PathBuf::from("/session/override/scripts"),
            canonical_path: None,
            is_git: false,
            source: SessionDirectorySource::SessionOverride,
            isolated_worktree_branch: None,
        });

        let rendered = format_linked_projects_context("/workspace/main-app", false, &entries)
            .expect("truncated context");

        assert!(
            rendered.len() <= MAX_LINKED_PROJECTS_CONTEXT_BYTES,
            "byte length {} exceeded budget {}",
            rendered.len(),
            MAX_LINKED_PROJECTS_CONTEXT_BYTES
        );
        assert!(rendered.starts_with("<linked_projects>\nCurrent workspace: /workspace/main-app (folder)\n"));
        assert!(rendered.ends_with(
            "Run git commands inside the specific repository directory when modifying linked repositories.\n</linked_projects>"
        ));
        assert!(rendered.contains("- 临时挂载-核心服务 (git): /session/override/core-service\n"));
        assert!(rendered.contains("- 临时挂载-脚本目录 (folder): /session/override/scripts\n"));
        assert!(rendered.contains("... (+"));
        assert!(rendered.contains(" more linked directories)\n"));

        // Verify SessionOverride entries appear before ProjectLink entries and no line is half-cut.
        let pos_override = rendered
            .find("- 临时挂载-核心服务")
            .expect("session override present");
        let pos_link = rendered
            .find("- 关联项目-模块-00")
            .expect("first project link present");
        assert!(pos_override < pos_link);

        for line in rendered.lines() {
            if line.starts_with("- ") {
                assert!(
                    line.contains("): /"),
                    "every emitted directory line must be complete, got: {line}"
                );
            }
        }
    }

    #[test]
    fn fingerprint_tracking_triggers_on_first_turn_and_changes() {
        let conversation_id = Uuid::new_v4();
        let claude = AgentId::parse("claude").expect("agent id");
        let codex = AgentId::parse("codex").expect("agent id");
        let entry_a = ResolvedLinkedDirectory {
            display_name: "a".to_string(),
            stored_path: PathBuf::from("/linked/a"),
            canonical_path: None,
            is_git: true,
            source: SessionDirectorySource::ProjectLink,
            isolated_worktree_branch: None,
        };
        let entry_b = ResolvedLinkedDirectory {
            display_name: "b".to_string(),
            stored_path: PathBuf::from("/linked/b"),
            canonical_path: None,
            is_git: false,
            source: SessionDirectorySource::SessionOverride,
            isolated_worktree_branch: None,
        };

        let fp_a = linked_projects_fingerprint(&claude, "/ws", true, std::slice::from_ref(&entry_a));
        assert!(should_inject_linked_projects(conversation_id, &fp_a));
        commit_linked_projects_fingerprint(conversation_id, Some(fp_a.clone()));
        assert!(!should_inject_linked_projects(conversation_id, &fp_a));

        // Adding a new linked directory changes the fingerprint.
        let fp_ab = linked_projects_fingerprint(&claude, "/ws", true, &[entry_a.clone(), entry_b]);
        assert_ne!(fp_a, fp_ab);
        assert!(should_inject_linked_projects(conversation_id, &fp_ab));

        // Switching agent changes the fingerprint.
        let fp_codex = linked_projects_fingerprint(&codex, "/ws", true, std::slice::from_ref(&entry_a));
        assert_ne!(fp_a, fp_codex);
        assert!(should_inject_linked_projects(conversation_id, &fp_codex));

        // Clearing (e.g. removing all links or forgetting runtime) re-arms injection.
        commit_linked_projects_fingerprint(conversation_id, None);
        assert!(should_inject_linked_projects(conversation_id, &fp_a));
        clear_linked_projects_fingerprint(conversation_id);
    }

    #[test]
    fn path_is_within_allowed_roots_rejects_empty_root() {
        let target = Path::new("/workspace/project/src/main.rs");
        assert!(
            !path_is_within_allowed_roots(target, &[PathBuf::from("")]),
            "empty allowed root must never vacuously match a path"
        );
        assert!(
            !path_is_within_allowed_roots(Path::new(""), &[PathBuf::from("/workspace")]),
            "empty target path must not match"
        );
        assert!(
            !path_is_within_allowed_roots(
                Path::new("/workspace-other/file.rs"),
                &[PathBuf::from(""), PathBuf::from("/workspace")],
            ),
            "sibling prefix must still be rejected alongside empty root"
        );
        assert!(path_is_within_allowed_roots(
            target,
            &[PathBuf::from(""), PathBuf::from("/workspace/project")],
        ));
    }

    #[test]
    fn clearing_fingerprint_reinjects_linked_projects_while_keeping_display_text_clean() {
        let conversation_id = Uuid::new_v4();
        let claude = AgentId::parse("claude").expect("agent id");
        let entry = ResolvedLinkedDirectory {
            display_name: "backend".to_string(),
            stored_path: PathBuf::from("/linked/backend"),
            canonical_path: None,
            is_git: true,
            source: SessionDirectorySource::ProjectLink,
            isolated_worktree_branch: None,
        };
        let context = format_linked_projects_context("/ws/frontend", true, std::slice::from_ref(&entry))
            .expect("context");
        let fingerprint =
            linked_projects_fingerprint(&claude, "/ws/frontend", true, std::slice::from_ref(&entry));

        let display_text = "Inspect API schema".to_string();
        let display_blocks = vec![agents::AgentContentBlock::Text {
            text: display_text.clone(),
        }];

        // Turn 1: injects <linked_projects> into agent_blocks, leaving display_blocks untouched.
        let mut turn1_blocks = vec![agents::AgentContentBlock::Text {
            text: display_text.clone(),
        }];
        assert!(maybe_inject_linked_projects_into_blocks(
            conversation_id,
            &mut turn1_blocks,
            Some(&context),
            Some(&fingerprint),
        ));
        match &turn1_blocks[0] {
            agents::AgentContentBlock::Text { text } => {
                assert!(text.starts_with("<linked_projects>\n"));
                assert!(text.ends_with("\n\nInspect API schema"));
            }
            other => panic!("expected text block, got {other:?}"),
        }
        assert_eq!(
            display_blocks,
            vec![agents::AgentContentBlock::Text {
                text: "Inspect API schema".to_string()
            }]
        );

        // Commit fingerprint only after send succeeds; Turn 2 in same session skips re-injection.
        commit_linked_projects_fingerprint(conversation_id, Some(fingerprint.clone()));
        let mut turn2_blocks = vec![agents::AgentContentBlock::Text {
            text: "Follow-up".to_string(),
        }];
        assert!(!maybe_inject_linked_projects_into_blocks(
            conversation_id,
            &mut turn2_blocks,
            Some(&context),
            Some(&fingerprint),
        ));
        assert_eq!(
            turn2_blocks,
            vec![agents::AgentContentBlock::Text {
                text: "Follow-up".to_string()
            }]
        );

        // Simulate Fresh / CreatedNewSession / live connection reset clearing the fingerprint.
        clear_linked_projects_fingerprint(conversation_id);

        // Next turn MUST re-inject <linked_projects> into agent_blocks while display_text stays clean.
        let mut turn3_blocks = vec![agents::AgentContentBlock::Text {
            text: display_text.clone(),
        }];
        assert!(maybe_inject_linked_projects_into_blocks(
            conversation_id,
            &mut turn3_blocks,
            Some(&context),
            Some(&fingerprint),
        ));
        match &turn3_blocks[0] {
            agents::AgentContentBlock::Text { text } => {
                assert!(text.contains("<linked_projects>"));
                assert!(text.contains("/linked/backend"));
                assert!(text.ends_with("\n\nInspect API schema"));
            }
            other => panic!("expected text block, got {other:?}"),
        }
        assert!(!display_text.contains("<linked_projects>"));

        // Image-only turn (no Text block) inserts a leading Text block.
        let mut image_only_blocks = vec![agents::AgentContentBlock::Image {
            data: "abc".to_string(),
            mime_type: "image/png".to_string(),
            uri: None,
        }];
        assert!(maybe_inject_linked_projects_into_blocks(
            conversation_id,
            &mut image_only_blocks,
            Some(&context),
            Some(&fingerprint),
        ));
        assert_eq!(image_only_blocks.len(), 2);
        assert!(matches!(
            &image_only_blocks[0],
            agents::AgentContentBlock::Text { text } if text == &context
        ));

        clear_linked_projects_fingerprint(conversation_id);
    }

    fn sample_member(
        name: &str,
        display_name: &str,
        primary_path: &Path,
        member_dir_name: Option<&str>,
        source_project_id: Option<Uuid>,
        is_primary: bool,
    ) -> RepoWithTargetBranch {
        let now = chrono::Utc::now();
        RepoWithTargetBranch {
            repo: db::models::repo::Repo {
                id: Uuid::new_v4(),
                path: primary_path.to_path_buf(),
                name: name.to_string(),
                display_name: display_name.to_string(),
                setup_script: None,
                cleanup_script: None,
                archive_script: None,
                copy_files: None,
                parallel_setup_script: false,
                dev_server_script: None,
                default_target_branch: Some("main".to_string()),
                default_working_dir: None,
                created_at: now,
                updated_at: now,
            },
            target_branch: "main".to_string(),
            member_dir_name: member_dir_name.map(ToOwned::to_owned),
            source_project_id,
            is_primary,
        }
    }

    fn sample_worktree_workspace(project_id: Uuid, branch: &str) -> Workspace {
        let now = chrono::Utc::now();
        Workspace {
            id: Uuid::new_v4(),
            project_id,
            task_id: Uuid::new_v4(),
            parent_workspace_id: None,
            container_ref: None,
            branch: branch.to_string(),
            use_worktree: true,
            agent_working_dir: Some("team-a-api".to_string()),
            setup_completed_at: None,
            created_at: now,
            updated_at: now,
            archived: false,
            pinned: false,
            name: None,
        }
    }

    #[test]
    fn worktree_isolation_blocks_git_project_links_projects_isolated_siblings_and_keeps_non_git_refs()
    {
        let base = tempfile::tempdir().expect("base");
        let container = base.path().join("wt-bundle");
        let wt_primary = container.join("team-a-api");
        let wt_sibling = container.join("team-b-api");
        let primary_checkout_a = base.path().join("primary-a");
        let primary_checkout_b = base.path().join("primary-b");
        let unjoined_git_repo = base.path().join("unjoined-git");
        let unjoined_git_by_dotgit = base.path().join("unjoined-dotgit");
        let non_git_docs = base.path().join("design-docs");
        let session_override_dir = base.path().join("scratch-ref");

        for dir in [
            &wt_primary,
            &wt_sibling,
            &primary_checkout_a,
            &primary_checkout_b,
            &unjoined_git_repo,
            &unjoined_git_by_dotgit,
            &non_git_docs,
            &session_override_dir,
        ] {
            std::fs::create_dir_all(dir).expect("create dir");
        }
        std::fs::create_dir_all(unjoined_git_by_dotgit.join(".git")).expect("create .git");

        let primary_project_id = Uuid::new_v4();
        let sibling_project_id = Uuid::new_v4();
        let unjoined_project_id = Uuid::new_v4();
        let workspace = sample_worktree_workspace(primary_project_id, "feat/multi-repo");

        let members = vec![
            sample_member(
                "api",
                "Team A API",
                &primary_checkout_a,
                Some("team-a-api"),
                Some(primary_project_id),
                true,
            ),
            sample_member(
                "api",
                "Team B API",
                &primary_checkout_b,
                Some("team-b-api"),
                Some(sibling_project_id),
                false,
            ),
        ];

        let mut linked_member_by_project_id = sample_view(
            &primary_checkout_b, "Team B Primary", true, true, SessionDirectorySource::ProjectLink,
        );
        linked_member_by_project_id.target_project_id = Some(sibling_project_id);
        let linked_member_by_path = sample_view(
            &primary_checkout_a, "Team A Primary", false, true, SessionDirectorySource::ProjectLink,
        );
        let mut linked_unjoined_git = sample_view(
            &unjoined_git_repo, "Unjoined Service", true, true, SessionDirectorySource::ProjectLink,
        );
        linked_unjoined_git.target_project_id = Some(unjoined_project_id);
        let linked_unjoined_dotgit = sample_view(
            &unjoined_git_by_dotgit, "Unjoined DotGit", false, true, SessionDirectorySource::ProjectLink,
        );
        let linked_docs = sample_view(
            &non_git_docs, "Design Docs", false, true, SessionDirectorySource::ProjectLink,
        );
        let override_ref = sample_view(
            &session_override_dir, "Scratch Ref", false, true, SessionDirectorySource::SessionOverride,
        );

        let linked_dirs = vec![
            linked_member_by_project_id,
            linked_member_by_path,
            linked_unjoined_git,
            linked_unjoined_dotgit,
            linked_docs,
            override_ref,
        ];

        let container_str = container.to_string_lossy().into_owned();
        let isolation = WorktreeIsolationContext {
            workspace: &workspace,
            container_ref: Some(&container_str),
            members: &members,
            allow_primary_checkout_access: false,
        };

        let (sandbox_roots, prompt_entries) = expand_dual_sandbox_roots_with_worktree_isolation(
            &wt_primary.to_string_lossy(),
            vec![wt_sibling.clone()],
            &linked_dirs,
            Some(&isolation),
        );

        let root_keys: HashSet<String> = sandbox_roots
            .iter()
            .map(|p| path_dedup_key(&p.to_string_lossy()))
            .collect();

        // Must include isolated sibling worktree (disambiguated dir), non-git ProjectLink, and SessionOverride.
        assert!(root_keys.contains(&path_dedup_key(&wt_sibling.to_string_lossy())));
        assert!(root_keys.contains(&path_dedup_key(&non_git_docs.to_string_lossy())));
        assert!(root_keys.contains(&path_dedup_key(&session_override_dir.to_string_lossy())));

        // Must NOT include ANY primary checkout or un-isolated git ProjectLink.
        for forbidden in [
            &wt_primary,
            &primary_checkout_a,
            &primary_checkout_b,
            &unjoined_git_repo,
            &unjoined_git_by_dotgit,
        ] {
            assert!(
                !root_keys.contains(&path_dedup_key(&forbidden.to_string_lossy())),
                "forbidden primary/unjoined git path leaked into sandbox_roots: {}",
                forbidden.display()
            );
        }

        // Prompt entries must start with the isolated sibling worktree, followed by SessionOverride and non-git ProjectLink.
        assert_eq!(prompt_entries.len(), 3);
        assert_eq!(prompt_entries[0].display_name, "Team B API");
        assert_eq!(
            prompt_entries[0].isolated_worktree_branch.as_deref(),
            Some("feat/multi-repo")
        );
        assert_eq!(
            path_dedup_key(&prompt_entries[0].stored_path.to_string_lossy()),
            path_dedup_key(&wt_sibling.to_string_lossy())
        );
        assert_eq!(prompt_entries[1].display_name, "Scratch Ref");
        assert_eq!(prompt_entries[2].display_name, "Design Docs");

        // Rendered <linked_projects> clearly marks the isolated sibling worktree and branch.
        let rendered = format_linked_projects_context(
            &wt_primary.to_string_lossy(),
            true,
            &prompt_entries,
        )
        .expect("rendered context");
        assert!(rendered.contains("Team B API (isolated worktree, branch: feat/multi-repo):"));
        assert!(rendered.contains("Scratch Ref (folder):"));
        assert!(rendered.contains("Design Docs (folder):"));
        assert!(!rendered.contains("Unjoined Service"));

        // Explicit opt-in preserves P0 git project links while still including isolated member worktrees.
        let opt_in = WorktreeIsolationContext {
            allow_primary_checkout_access: true,
            ..isolation
        };
        let (opt_in_roots, opt_in_entries) = expand_dual_sandbox_roots_with_worktree_isolation(
            &wt_primary.to_string_lossy(),
            vec![wt_sibling.clone(), primary_checkout_a.clone(), primary_checkout_b.clone()],
            &linked_dirs,
            Some(&opt_in),
        );
        let opt_in_keys: HashSet<String> = opt_in_roots
            .iter()
            .map(|p| path_dedup_key(&p.to_string_lossy()))
            .collect();
        assert!(opt_in_keys.contains(&path_dedup_key(&primary_checkout_b.to_string_lossy())));
        assert!(opt_in_keys.contains(&path_dedup_key(&unjoined_git_repo.to_string_lossy())));
        assert!(
            opt_in_entries
                .iter()
                .any(|entry| entry.isolated_worktree_branch.as_deref() == Some("feat/multi-repo"))
        );

        // Adding a new isolated member dynamically changes the fingerprint so next turn re-injects.
        let claude = AgentId::parse("claude").expect("agent");
        let fp_before = linked_projects_fingerprint(
            &claude,
            &wt_primary.to_string_lossy(),
            true,
            &prompt_entries,
        );
        let wt_third = container.join("unjoined-git");
        std::fs::create_dir_all(&wt_third).expect("wt_third");
        let mut expanded_members = members;
        expanded_members.push(sample_member(
            "unjoined-git",
            "Unjoined Service",
            &unjoined_git_repo,
            Some("unjoined-git"),
            Some(unjoined_project_id),
            false,
        ));
        let expanded_isolation = WorktreeIsolationContext {
            workspace: &workspace,
            container_ref: Some(&container_str),
            members: &expanded_members,
            allow_primary_checkout_access: false,
        };
        let (_, expanded_entries) = expand_dual_sandbox_roots_with_worktree_isolation(
            &wt_primary.to_string_lossy(),
            vec![wt_sibling, wt_third],
            &linked_dirs,
            Some(&expanded_isolation),
        );
        let fp_after = linked_projects_fingerprint(
            &claude,
            &wt_primary.to_string_lossy(),
            true,
            &expanded_entries,
        );
        assert_ne!(
            fp_before, fp_after,
            "adding a new isolated member worktree must change linked_projects_fingerprint"
        );
    }

    #[test]
    fn worktree_isolation_without_container_blocks_git_links_and_member_session_overrides() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (primary_a, git_link, docs, ext_override) = (
            tmp.path().join("primary-a"),
            tmp.path().join("other-git"),
            tmp.path().join("docs"),
            tmp.path().join("ext-ref"),
        );
        for dir in [&primary_a, &git_link, &docs, &ext_override] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }
        let pid = Uuid::new_v4();
        let ws = sample_worktree_workspace(pid, "feat/pending");
        let members = vec![sample_member("a", "A", &primary_a, Some("a"), Some(pid), true)];
        let linked = vec![
            sample_view(&git_link, "Other Git", true, true, SessionDirectorySource::ProjectLink),
            sample_view(&docs, "Docs", false, true, SessionDirectorySource::ProjectLink),
            sample_view(&primary_a, "Primary Override", true, true, SessionDirectorySource::SessionOverride),
            sample_view(&ext_override, "Ext Override", false, true, SessionDirectorySource::SessionOverride),
        ];
        let strict = WorktreeIsolationContext {
            workspace: &ws, container_ref: None, members: &members, allow_primary_checkout_access: false,
        };
        let (strict_roots, _) = expand_dual_sandbox_roots_with_worktree_isolation("", vec![], &linked, Some(&strict));
        let keys: HashSet<String> = strict_roots.iter().map(|p| path_dedup_key(&p.to_string_lossy())).collect();
        assert!(!keys.contains(&path_dedup_key(&git_link.to_string_lossy())));
        assert!(!keys.contains(&path_dedup_key(&primary_a.to_string_lossy())));
        assert!(keys.contains(&path_dedup_key(&docs.to_string_lossy())));
        assert!(keys.contains(&path_dedup_key(&ext_override.to_string_lossy())));

        let relaxed = WorktreeIsolationContext { allow_primary_checkout_access: true, ..strict };
        let (relaxed_roots, _) = expand_dual_sandbox_roots_with_worktree_isolation("", vec![], &linked, Some(&relaxed));
        let rkeys: HashSet<String> = relaxed_roots.iter().map(|p| path_dedup_key(&p.to_string_lossy())).collect();
        assert!(rkeys.contains(&path_dedup_key(&primary_a.to_string_lossy())));
        assert!(rkeys.contains(&path_dedup_key(&git_link.to_string_lossy())));
    }
}
