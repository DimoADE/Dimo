use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::File,
    io::Read as _,
    path::Path,
};

use git2::{ObjectType, Repository};

use crate::{
    Commit,
    cli::{ChangeType, GitCli, GitCliError, StatusDiffEntry, StatusDiffOptions},
    diff_ops::MAX_INLINE_DIFF_BYTES,
};

/// Upper bound on total bytes read into memory during untracked-vs-deleted rename matching.
const MAX_RENAME_DETECT_TOTAL_BYTES: usize = 16 * 1024 * 1024;
/// Maximum candidate pairs examined for fuzzy (non-exact) rename matching.
const MAX_FUZZY_RENAME_CANDIDATES: usize = 128;

impl GitCli {
    /// Diff status vs `base_commit` comparing `base_commit` against the working tree
    /// (staged, unstaged, and optionally untracked files) WITHOUT writing any objects
    /// to `.git/objects/` or touching `.git/index`.
    pub fn diff_status(
        &self,
        worktree_path: &Path,
        base_commit: &Commit,
        opts: StatusDiffOptions,
    ) -> Result<Vec<StatusDiffEntry>, GitCliError> {
        // Step 1: Strictly read-only diff of tracked/staged working-tree state vs `base_commit`.
        // `git diff -M --name-status -z <base>` compares `<base>` tree directly with the
        // working tree (including staged entries, renames, submodules, typechanges, binaries)
        // without creating any loose objects or lock files.
        let mut diff_args: Vec<OsString> = vec![
            "-c".into(),
            "core.quotepath=false".into(),
            "--no-optional-locks".into(),
            "diff".into(),
        ];
        if opts.ignore_cr_at_eol {
            diff_args.push("--ignore-cr-at-eol".into());
        }
        diff_args.extend([
            OsString::from("-M"),
            OsString::from("--name-status"),
            OsString::from("-z"),
            OsString::from(base_commit.to_string()),
        ]);
        diff_args = Self::apply_pathspec_filter(diff_args, opts.path_filter.as_ref());
        let diff_out = self.git_impl(worktree_path, diff_args, None, None)?;
        let mut entries = parse_name_status_z(&diff_out);

        if !opts.include_untracked {
            reconcile_deleted_present_on_disk(
                worktree_path,
                base_commit,
                &mut entries,
                opts.ignore_cr_at_eol,
            );
            return Ok(entries);
        }

        // Step 2: Strictly read-only enumeration of untracked files respecting `.gitignore`,
        // `.git/info/exclude`, `ALWAYS_SKIP_DIRS`, and optional `path_filter`.
        let mut untracked_args: Vec<OsString> = vec![
            "-c".into(),
            "core.quotepath=false".into(),
            "--no-optional-locks".into(),
            "ls-files".into(),
            "--others".into(),
            "--exclude-standard".into(),
            "-z".into(),
        ];
        untracked_args = Self::apply_pathspec_filter(untracked_args, opts.path_filter.as_ref());
        let untracked_out = self.git_impl(worktree_path, untracked_args, None, None)?;

        let mut untracked_paths: Vec<String> = Vec::new();
        for raw in untracked_out.split(|b| *b == 0) {
            if raw.is_empty() {
                continue;
            }
            untracked_paths.push(String::from_utf8_lossy(raw).into_owned());
        }

        if untracked_paths.is_empty() {
            return Ok(entries);
        }

        // Step 3: Reconcile same-path deleted+untracked (e.g. `git rm --cached`) and detect
        // renames between deleted tracked files and untracked files purely in memory.
        reconcile_untracked_and_renames(
            worktree_path,
            base_commit,
            &mut entries,
            untracked_paths,
            opts.ignore_cr_at_eol,
        );
        Ok(entries)
    }
}

/// Parse NUL-delimited `git diff --name-status -z` output.
pub(crate) fn parse_name_status_z(output: &[u8]) -> Vec<StatusDiffEntry> {
    let mut out = Vec::new();
    let mut parts = output.split(|b| *b == 0);

    while let Some(code_bytes) = parts.next() {
        if code_bytes.is_empty() {
            continue;
        }
        let code = String::from_utf8_lossy(code_bytes);
        let change = match code.chars().next().unwrap_or('?') {
            'A' => ChangeType::Added,
            'M' => ChangeType::Modified,
            'D' => ChangeType::Deleted,
            'R' => ChangeType::Renamed,
            'C' => ChangeType::Copied,
            'T' => ChangeType::TypeChanged,
            'U' => ChangeType::Unmerged,
            other => ChangeType::Unknown(other.to_string()),
        };

        match change {
            ChangeType::Renamed | ChangeType::Copied => {
                let Some(old_bytes) = parts.next() else {
                    break;
                };
                let Some(new_bytes) = parts.next() else {
                    break;
                };
                out.push(StatusDiffEntry {
                    change,
                    path: String::from_utf8_lossy(new_bytes).into_owned(),
                    old_path: Some(String::from_utf8_lossy(old_bytes).into_owned()),
                });
            }
            _ => {
                let Some(path_bytes) = parts.next() else {
                    break;
                };
                out.push(StatusDiffEntry {
                    change,
                    path: String::from_utf8_lossy(path_bytes).into_owned(),
                    old_path: None,
                });
            }
        }
    }

    out
}

fn next_byte_ignoring_crlf(bytes: &[u8], idx: &mut usize) -> Option<u8> {
    let b = *bytes.get(*idx)?;
    *idx += 1;
    if b == b'\r' && bytes.get(*idx) == Some(&b'\n') {
        *idx += 1;
        Some(b'\n')
    } else {
        Some(b)
    }
}

fn bytes_equal_for_diff(old: &[u8], new: &[u8], ignore_cr_at_eol: bool) -> bool {
    if old == new {
        return true;
    }
    if !ignore_cr_at_eol || old.contains(&0) || new.contains(&0) {
        return false;
    }
    let (mut i, mut j) = (0usize, 0usize);
    loop {
        match (
            next_byte_ignoring_crlf(old, &mut i),
            next_byte_ignoring_crlf(new, &mut j),
        ) {
            (Some(a), Some(b)) if a == b => continue,
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// Reconciles `Deleted` entries that actually still exist on disk (e.g., an untracked file
/// captured inside a checkpoint commit tree that is absent from `.git/index`). Only stats
/// paths already reported as `Deleted`, avoiding any `git ls-files --others` directory walk.
fn reconcile_deleted_present_on_disk(
    worktree_path: &Path,
    base_commit: &Commit,
    entries: &mut Vec<StatusDiffEntry>,
    ignore_cr_at_eol: bool,
) {
    let existing_deleted_indices: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
            (matches!(entry.change, ChangeType::Deleted)
                && worktree_path.join(&entry.path).is_file())
            .then_some(idx)
        })
        .collect();
    if existing_deleted_indices.is_empty() {
        return;
    }
    let Ok(repo) = Repository::open(worktree_path) else {
        return;
    };
    let Ok(commit) = repo.find_commit(base_commit.as_oid()) else {
        return;
    };
    let Ok(base_tree) = commit.tree() else {
        return;
    };
    let Ok(odb) = repo.odb() else {
        return;
    };

    let mut budget = MAX_RENAME_DETECT_TOTAL_BYTES;
    let mut remove_entry_indices: HashSet<usize> = HashSet::new();
    for idx in existing_deleted_indices {
        let path = entries[idx].path.clone();
        let old_bytes = read_tree_blob_bounded(&repo, &odb, &base_tree, &path, &mut budget);
        let new_bytes = read_worktree_file_bounded(worktree_path, &path, &mut budget);
        match (old_bytes, new_bytes) {
            (Some(old), Some(new)) if bytes_equal_for_diff(&old, &new, ignore_cr_at_eol) => {
                remove_entry_indices.insert(idx);
            }
            _ => {
                entries[idx].change = ChangeType::Modified;
            }
        }
    }
    if !remove_entry_indices.is_empty() {
        let mut idx = 0usize;
        entries.retain(|_| {
            let keep = !remove_entry_indices.contains(&idx);
            idx += 1;
            keep
        });
    }
}

fn reconcile_untracked_and_renames(
    worktree_path: &Path,
    base_commit: &Commit,
    entries: &mut Vec<StatusDiffEntry>,
    untracked_paths: Vec<String>,
    ignore_cr_at_eol: bool,
) {
    let untracked_set: HashSet<String> = untracked_paths.iter().cloned().collect();
    let mut consumed_untracked: HashSet<String> = HashSet::new();

    // Open repo & base tree read-only only if we actually have deletions to compare.
    let has_deleted = entries
        .iter()
        .any(|e| matches!(e.change, ChangeType::Deleted));

    if !has_deleted {
        let existing_paths: HashSet<String> = entries.iter().map(|e| e.path.clone()).collect();
        for path in untracked_paths {
            if !existing_paths.contains(&path) {
                entries.push(StatusDiffEntry {
                    change: ChangeType::Added,
                    path,
                    old_path: None,
                });
            }
        }
        return;
    }

    let Ok(repo) = Repository::open(worktree_path) else {
        append_remaining_untracked(entries, untracked_paths, &consumed_untracked);
        return;
    };
    let Ok(commit) = repo.find_commit(base_commit.as_oid()) else {
        append_remaining_untracked(entries, untracked_paths, &consumed_untracked);
        return;
    };
    let Ok(base_tree) = commit.tree() else {
        append_remaining_untracked(entries, untracked_paths, &consumed_untracked);
        return;
    };
    let Ok(odb) = repo.odb() else {
        append_remaining_untracked(entries, untracked_paths, &consumed_untracked);
        return;
    };

    let mut budget = MAX_RENAME_DETECT_TOTAL_BYTES;

    // 1. Handle same-path `Deleted` + untracked (e.g., `git rm --cached <file>` where file stays on disk).
    let mut remove_entry_indices: HashSet<usize> = HashSet::new();
    for (idx, entry) in entries.iter_mut().enumerate() {
        if matches!(entry.change, ChangeType::Deleted) && untracked_set.contains(&entry.path) {
            consumed_untracked.insert(entry.path.clone());
            let old_bytes =
                read_tree_blob_bounded(&repo, &odb, &base_tree, &entry.path, &mut budget);
            let new_bytes = read_worktree_file_bounded(worktree_path, &entry.path, &mut budget);
            match (old_bytes, new_bytes) {
                (Some(old), Some(new)) if bytes_equal_for_diff(&old, &new, ignore_cr_at_eol) => {
                    remove_entry_indices.insert(idx);
                }
                _ => {
                    entry.change = ChangeType::Modified;
                }
            }
        }
    }
    if !remove_entry_indices.is_empty() {
        let mut idx = 0usize;
        entries.retain(|_| {
            let keep = !remove_entry_indices.contains(&idx);
            idx += 1;
            keep
        });
    }

    // 2. Collect remaining deleted entries & remaining untracked paths for in-memory rename detection.
    let deleted_indices: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| matches!(e.change, ChangeType::Deleted).then_some(i))
        .collect();
    let candidate_untracked: Vec<String> = untracked_paths
        .iter()
        .filter(|p| !consumed_untracked.contains(*p))
        .cloned()
        .collect();

    if !deleted_indices.is_empty() && !candidate_untracked.is_empty() {
        // Load candidate old blobs & new files up to budget (pre-checking sizes first).
        let mut old_blobs: HashMap<usize, Vec<u8>> = HashMap::new();
        for &del_idx in &deleted_indices {
            if budget == 0 {
                break;
            }
            if let Some(bytes) =
                read_tree_blob_bounded(&repo, &odb, &base_tree, &entries[del_idx].path, &mut budget)
            {
                old_blobs.insert(del_idx, bytes);
            }
        }

        let mut new_files: HashMap<String, Vec<u8>> = HashMap::new();
        for path in &candidate_untracked {
            if budget == 0 {
                break;
            }
            if let Some(bytes) = read_worktree_file_bounded(worktree_path, path, &mut budget) {
                new_files.insert(path.clone(), bytes);
            }
        }

        let mut matched_deleted: HashSet<usize> = HashSet::new();

        // Phase 2a: Exact content matches (O(1) by length + byte equality; handles text & binary).
        let mut new_by_len: HashMap<usize, Vec<&String>> = HashMap::new();
        for (path, bytes) in &new_files {
            new_by_len.entry(bytes.len()).or_default().push(path);
        }

        for &del_idx in &deleted_indices {
            let Some(old_bytes) = old_blobs.get(&del_idx) else {
                continue;
            };
            if old_bytes.is_empty() {
                continue;
            }
            let Some(same_len_paths) = new_by_len.get(&old_bytes.len()) else {
                continue;
            };
            if let Some(matched_path) = same_len_paths.iter().copied().find(|p| {
                !consumed_untracked.contains(*p)
                    && new_files
                        .get(*p)
                        .is_some_and(|new_bytes| new_bytes.as_slice() == old_bytes.as_slice())
            }) {
                let old_path = entries[del_idx].path.clone();
                entries[del_idx] = StatusDiffEntry {
                    change: ChangeType::Renamed,
                    path: matched_path.clone(),
                    old_path: Some(old_path),
                };
                matched_deleted.insert(del_idx);
                consumed_untracked.insert(matched_path.clone());
            }
        }

        // Phase 2b: In-memory >=50% line similarity matching for modified renames (bounded).
        let remaining_deleted: Vec<usize> = deleted_indices
            .iter()
            .copied()
            .filter(|i| !matched_deleted.contains(i) && old_blobs.contains_key(i))
            .take(MAX_FUZZY_RENAME_CANDIDATES)
            .collect();
        let remaining_new: Vec<String> = candidate_untracked
            .iter()
            .filter(|p| !consumed_untracked.contains(*p) && new_files.contains_key(*p))
            .take(MAX_FUZZY_RENAME_CANDIDATES)
            .cloned()
            .collect();

        if !remaining_deleted.is_empty() && !remaining_new.is_empty() {
            let mut scored_pairs: Vec<(usize, String, u32)> = Vec::new();
            for &del_idx in &remaining_deleted {
                let old_bytes = &old_blobs[&del_idx];
                if old_bytes.contains(&0) {
                    continue;
                }
                for new_path in &remaining_new {
                    let new_bytes = &new_files[new_path];
                    if new_bytes.contains(&0) {
                        continue;
                    }
                    let score = text_similarity_percent(old_bytes, new_bytes);
                    if score >= 50 {
                        scored_pairs.push((del_idx, new_path.clone(), score));
                    }
                }
            }
            scored_pairs.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));

            for (del_idx, new_path, _score) in scored_pairs {
                if matched_deleted.contains(&del_idx) || consumed_untracked.contains(&new_path) {
                    continue;
                }
                let old_path = entries[del_idx].path.clone();
                entries[del_idx] = StatusDiffEntry {
                    change: ChangeType::Renamed,
                    path: new_path.clone(),
                    old_path: Some(old_path),
                };
                matched_deleted.insert(del_idx);
                consumed_untracked.insert(new_path);
            }
        }
    }

    append_remaining_untracked(entries, untracked_paths, &consumed_untracked);
}

fn append_remaining_untracked(
    entries: &mut Vec<StatusDiffEntry>,
    untracked_paths: Vec<String>,
    consumed_untracked: &HashSet<String>,
) {
    let existing_paths: HashSet<String> = entries.iter().map(|e| e.path.clone()).collect();
    for path in untracked_paths {
        if !consumed_untracked.contains(&path) && !existing_paths.contains(&path) {
            entries.push(StatusDiffEntry {
                change: ChangeType::Added,
                path,
                old_path: None,
            });
        }
    }
}

fn read_tree_blob_bounded(
    repo: &Repository,
    odb: &git2::Odb<'_>,
    tree: &git2::Tree<'_>,
    rel_path: &str,
    budget: &mut usize,
) -> Option<Vec<u8>> {
    let entry = tree.get_path(Path::new(rel_path)).ok()?;
    if entry.kind() != Some(ObjectType::Blob) {
        return None;
    }
    let (size, kind) = odb.read_header(entry.id()).ok()?;
    if kind != ObjectType::Blob || size > MAX_INLINE_DIFF_BYTES || size > *budget {
        return None;
    }
    let blob = repo.find_blob(entry.id()).ok()?;
    let bytes = blob.content();
    if bytes.len() > MAX_INLINE_DIFF_BYTES || bytes.len() > *budget {
        return None;
    }
    *budget = budget.saturating_sub(bytes.len());
    Some(bytes.to_vec())
}

fn read_worktree_file_bounded(
    worktree_path: &Path,
    rel_path: &str,
    budget: &mut usize,
) -> Option<Vec<u8>> {
    let abs = worktree_path.join(rel_path);
    let meta = std::fs::metadata(&abs).ok()?;
    if !meta.is_file() {
        return None;
    }
    let len = usize::try_from(meta.len()).ok()?;
    if len > MAX_INLINE_DIFF_BYTES || len > *budget {
        return None;
    }
    let file = File::open(&abs).ok()?;
    let cap = len.min(MAX_INLINE_DIFF_BYTES).min(*budget);
    let mut buf = Vec::with_capacity(cap);
    let read_limit = (cap as u64).saturating_add(1);
    file.take(read_limit).read_to_end(&mut buf).ok()?;
    if buf.len() > MAX_INLINE_DIFF_BYTES || buf.len() > *budget {
        return None;
    }
    *budget = budget.saturating_sub(buf.len());
    Some(buf)
}

/// Compute Git-style line-multiset similarity percentage (0..=100) between two text buffers.
fn text_similarity_percent(old: &[u8], new: &[u8]) -> u32 {
    let max_len = old.len().max(new.len());
    if max_len == 0 {
        return 0;
    }
    // Quick size ratio bound: similarity cannot exceed min_len / max_len.
    let min_len = old.len().min(new.len());
    if min_len.saturating_mul(100) / max_len < 50 {
        return 0;
    }

    let mut old_lines: HashMap<&[u8], usize> = HashMap::new();
    for line in old.split(|b| *b == b'\n') {
        let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
        *old_lines.entry(trimmed).or_insert(0) += 1;
    }

    let mut matched_bytes = 0usize;
    for line in new.split(|b| *b == b'\n') {
        let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(count) = old_lines.get_mut(trimmed)
            && *count > 0
        {
            *count -= 1;
            matched_bytes = matched_bytes.saturating_add(trimmed.len().saturating_add(1));
        }
    }

    ((matched_bytes.min(max_len) * 100) / max_len) as u32
}
