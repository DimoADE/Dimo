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
            let primary_normalized = normalize_directory_path(&member.repo.path.to_string_lossy());
            if !primary_normalized.is_empty() {
                member_primary_keys.insert(path_dedup_key(&primary_normalized));
                if let Some(primary_canon) = canonicalize_normalized(Path::new(&primary_normalized))
                {
                    member_primary_keys.insert(path_dedup_key(&primary_canon.to_string_lossy()));
                }
            }

            let Some(ref ws_with_container) = ws_with_container else {
                continue;
            };
            let Some(member_worktree_path) = ws_with_container.repo_path_for_workspace_repo(member)
            else {
                continue;
            };
            let normalized = normalize_directory_path(&member_worktree_path.to_string_lossy());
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
            let matches_member_primary_path =
                matches_excluded(&stored_key, canonical_key.as_deref(), &member_primary_keys);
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
    let header_suffix =
        format!(" ({workspace_kind})\nLinked directories authorized for cross-project work:\n");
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
#[path = "linked_directories_tests.rs"]
mod tests;
