use std::{
    fs::File,
    io::Read as _,
    path::Path,
};

use git2::{Delta, DiffFindOptions, DiffOptions, ObjectType, Repository};
use utils::diff::{Diff, DiffChangeKind, FileDiffDetails, compute_line_change_counts};

use crate::{
    DiffTarget, GitCli, GitService, GitServiceError,
    cli::{ChangeType, StatusDiffEntry, StatusDiffOptions},
};

/// Max inline diff size for a single file (in bytes). Files larger than this have
/// their contents omitted from the diff stream to avoid UI crashes and large allocations.
pub(crate) const MAX_INLINE_DIFF_BYTES: usize = 2 * 1024 * 1024;

/// Maximum total bytes read/emitted across an entire diff generation call (64 MiB).
/// Checked BEFORE reading files or blobs into RAM so large repos/binaries never OOM.
pub const MAX_DIFF_TOTAL_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
struct DiffReadBudget {
    remaining: usize,
    per_file_limit: usize,
}

impl DiffReadBudget {
    fn new(total_budget: usize) -> Self {
        Self {
            remaining: total_budget,
            per_file_limit: MAX_INLINE_DIFF_BYTES.min(total_budget),
        }
    }

    fn default_budget() -> Self {
        Self::new(MAX_DIFF_TOTAL_BYTES)
    }

    fn fits_single(&self, size: usize) -> bool {
        size <= self.per_file_limit && size <= self.remaining
    }

    fn fits_pair(&self, old_size: usize, new_size: usize) -> bool {
        old_size <= self.per_file_limit
            && new_size <= self.per_file_limit
            && old_size.saturating_add(new_size) <= self.remaining
    }

    fn consume(&mut self, bytes: usize) {
        self.remaining = self.remaining.saturating_sub(bytes);
    }

    fn max_readable_now(&self) -> usize {
        self.per_file_limit.min(self.remaining)
    }
}

impl GitService {
    /// Get diffs between branches or worktree changes.
    pub fn get_diffs(
        &self,
        target: DiffTarget,
        path_filter: Option<&[&str]>,
    ) -> Result<Vec<Diff>, GitServiceError> {
        self.get_diffs_with_budget(target, path_filter, true, MAX_DIFF_TOTAL_BYTES)
    }

    /// Fast-path stats-only diff computation using `git diff -M --raw --numstat -z`
    /// (plus streaming line counts for untracked worktree files) without reading
    /// full file contents into `old_content`/`new_content` or running diff algorithms
    /// over in-memory buffers.
    pub fn get_diffs_stats_only(
        &self,
        target: DiffTarget,
        path_filter: Option<&[&str]>,
    ) -> Result<Vec<Diff>, GitServiceError> {
        let path_filter_owned: Option<Vec<String>> =
            path_filter.map(|fs| fs.iter().map(|s| (*s).to_string()).collect());
        let git = GitCli::new();
        match target {
            DiffTarget::Worktree {
                worktree_path,
                base_commit,
            } => {
                let cli_opts = StatusDiffOptions {
                    path_filter: path_filter_owned,
                    include_untracked: true,
                    ignore_cr_at_eol: false,
                };
                git.diff_worktree_stats_only(worktree_path, base_commit, cli_opts)
                    .map_err(|e| {
                        GitServiceError::InvalidRepository(format!("git diff failed: {e}"))
                    })
            }
            DiffTarget::Branch {
                repo_path,
                branch_name,
                base_branch,
            } => {
                let repo = self.open_repo(repo_path)?;
                let base_oid = Self::find_branch(&repo, base_branch)?
                    .get()
                    .peel_to_commit()?
                    .id();
                let branch_oid = Self::find_branch(&repo, branch_name)?
                    .get()
                    .peel_to_commit()?
                    .id();
                git.diff_trees_stats_only(
                    repo_path,
                    &base_oid.to_string(),
                    &branch_oid.to_string(),
                    path_filter_owned.as_ref(),
                )
                .map_err(|e| {
                    GitServiceError::InvalidRepository(format!("git diff failed: {e}"))
                })
            }
            DiffTarget::Commit {
                repo_path,
                commit_sha,
            } => {
                let repo = self.open_repo(repo_path)?;
                let commit_oid = git2::Oid::from_str(commit_sha).map_err(|_| {
                    GitServiceError::InvalidRepository(format!("Invalid commit SHA: {commit_sha}"))
                })?;
                let commit = repo.find_commit(commit_oid)?;
                let parent = commit.parent(0).map_err(|_| {
                    GitServiceError::InvalidRepository(
                        "Commit has no parent; cannot diff a squash merge without a baseline"
                            .into(),
                    )
                })?;
                git.diff_trees_stats_only(
                    repo_path,
                    &parent.id().to_string(),
                    &commit_oid.to_string(),
                    path_filter_owned.as_ref(),
                )
                .map_err(|e| {
                    GitServiceError::InvalidRepository(format!("git diff failed: {e}"))
                })
            }
        }
    }

    /// Worktree diffs used by checkpoint preview. Untracked files are omitted so
    /// a freshly initialized folder does not trigger a minutes-long `git status`.
    /// Ignores CR-at-EOL so raw-byte checkpoint trees do not produce phantom CRLF
    /// diffs against LF-normalized `.git/index` entries on Windows.
    pub fn get_tracked_diffs(
        &self,
        target: DiffTarget,
        path_filter: Option<&[&str]>,
    ) -> Result<Vec<Diff>, GitServiceError> {
        self.get_diffs_with_options(target, path_filter, false, true, MAX_DIFF_TOTAL_BYTES)
    }

    pub(crate) fn get_diffs_with_budget(
        &self,
        target: DiffTarget,
        path_filter: Option<&[&str]>,
        include_untracked: bool,
        max_total_bytes: usize,
    ) -> Result<Vec<Diff>, GitServiceError> {
        self.get_diffs_with_options(
            target,
            path_filter,
            include_untracked,
            false,
            max_total_bytes,
        )
    }

    fn get_diffs_with_options(
        &self,
        target: DiffTarget,
        path_filter: Option<&[&str]>,
        include_untracked: bool,
        ignore_cr_at_eol: bool,
        max_total_bytes: usize,
    ) -> Result<Vec<Diff>, GitServiceError> {
        let mut budget = DiffReadBudget::new(max_total_bytes);
        match target {
            DiffTarget::Worktree {
                worktree_path,
                base_commit,
            } => {
                let repo = Repository::open(worktree_path)?;
                let base_tree = repo
                    .find_commit(base_commit.as_oid())?
                    .tree()
                    .map_err(|e| {
                        GitServiceError::InvalidRepository(format!(
                            "Failed to find base commit tree: {e}"
                        ))
                    })?;
                let odb = repo.odb()?;

                let git = GitCli::new();
                let cli_opts = StatusDiffOptions {
                    path_filter: path_filter.map(|fs| fs.iter().map(|s| s.to_string()).collect()),
                    include_untracked,
                    ignore_cr_at_eol,
                };
                let entries = git
                    .diff_status(worktree_path, base_commit, cli_opts)
                    .map_err(|e| {
                        GitServiceError::InvalidRepository(format!("git diff failed: {e}"))
                    })?;
                Ok(entries
                    .into_iter()
                    .map(|e| Self::status_entry_to_diff(&repo, &odb, &base_tree, e, &mut budget))
                    .collect())
            }
            DiffTarget::Branch {
                repo_path,
                branch_name,
                base_branch,
            } => {
                let repo = self.open_repo(repo_path)?;
                let base_tree = Self::find_branch(&repo, base_branch)?
                    .get()
                    .peel_to_commit()?
                    .tree()?;
                let branch_tree = Self::find_branch(&repo, branch_name)?
                    .get()
                    .peel_to_commit()?
                    .tree()?;

                let mut diff_opts = DiffOptions::new();
                diff_opts.include_typechange(true);

                if let Some(paths) = path_filter {
                    for path in paths {
                        diff_opts.pathspec(*path);
                    }
                }

                let mut diff = repo.diff_tree_to_tree(
                    Some(&base_tree),
                    Some(&branch_tree),
                    Some(&mut diff_opts),
                )?;

                let mut find_opts = DiffFindOptions::new();
                diff.find_similar(Some(&mut find_opts))?;

                self.convert_diff_to_file_diffs_with_budget(diff, &repo, &mut budget)
            }
            DiffTarget::Commit {
                repo_path,
                commit_sha,
            } => {
                let repo = self.open_repo(repo_path)?;
                let commit_oid = git2::Oid::from_str(commit_sha).map_err(|_| {
                    GitServiceError::InvalidRepository(format!("Invalid commit SHA: {commit_sha}"))
                })?;
                let commit = repo.find_commit(commit_oid)?;
                let parent = commit.parent(0).map_err(|_| {
                    GitServiceError::InvalidRepository(
                        "Commit has no parent; cannot diff a squash merge without a baseline"
                            .into(),
                    )
                })?;

                let parent_tree = parent.tree()?;
                let commit_tree = commit.tree()?;

                let mut diff_opts = DiffOptions::new();
                diff_opts.include_typechange(true);

                if let Some(paths) = path_filter {
                    for path in paths {
                        diff_opts.pathspec(*path);
                    }
                }

                let mut diff = repo.diff_tree_to_tree(
                    Some(&parent_tree),
                    Some(&commit_tree),
                    Some(&mut diff_opts),
                )?;

                let mut find_opts = DiffFindOptions::new();
                diff.find_similar(Some(&mut find_opts))?;

                self.convert_diff_to_file_diffs_with_budget(diff, &repo, &mut budget)
            }
        }
    }

    pub(crate) fn convert_diff_to_file_diffs(
        &self,
        diff: git2::Diff,
        repo: &Repository,
    ) -> Result<Vec<Diff>, GitServiceError> {
        let mut budget = DiffReadBudget::default_budget();
        self.convert_diff_to_file_diffs_with_budget(diff, repo, &mut budget)
    }

    fn convert_diff_to_file_diffs_with_budget(
        &self,
        diff: git2::Diff,
        repo: &Repository,
        budget: &mut DiffReadBudget,
    ) -> Result<Vec<Diff>, GitServiceError> {
        let odb = repo.odb()?;
        let mut file_diffs = Vec::new();
        let mut delta_index: usize = 0;

        diff.foreach(
            &mut |delta, _| {
                if delta.status() == Delta::Unreadable {
                    return true;
                }

                let status = delta.status();
                // Check object sizes BEFORE reading blobs into RAM via `odb.read_header`.
                let old_size = if matches!(status, Delta::Added) {
                    0
                } else {
                    Self::precheck_blob_size(&odb, delta.old_file().id())
                };
                let new_size = if matches!(status, Delta::Deleted) {
                    0
                } else {
                    Self::precheck_blob_size(&odb, delta.new_file().id())
                };

                let mut content_omitted = !budget.fits_pair(old_size, new_size);

                let (old_path, old_content) = if matches!(status, Delta::Added) {
                    (None, None)
                } else {
                    let path_opt = delta
                        .old_file()
                        .path()
                        .map(|p| p.to_string_lossy().to_string());
                    if content_omitted {
                        (path_opt, None)
                    } else {
                        let details = delta.old_file().path().map(|p| {
                            self.create_file_details(p, &delta.old_file().id(), repo, budget)
                        });
                        let content = details.as_ref().and_then(|f| f.content.clone());
                        if let Some(ref c) = content {
                            budget.consume(c.len());
                        }
                        (
                            details.and_then(|f| f.file_name),
                            content,
                        )
                    }
                };

                let (new_path, new_content) = if matches!(status, Delta::Deleted) {
                    (None, None)
                } else {
                    let path_opt = delta
                        .new_file()
                        .path()
                        .map(|p| p.to_string_lossy().to_string());
                    if content_omitted || !budget.fits_single(new_size) {
                        content_omitted = true;
                        (path_opt, None)
                    } else {
                        let details = delta.new_file().path().map(|p| {
                            self.create_file_details(p, &delta.new_file().id(), repo, budget)
                        });
                        let content = details.as_ref().and_then(|f| f.content.clone());
                        if let Some(ref c) = content {
                            budget.consume(c.len());
                        }
                        (
                            details.and_then(|f| f.file_name),
                            content,
                        )
                    }
                };

                let mut change = match status {
                    Delta::Added => DiffChangeKind::Added,
                    Delta::Deleted => DiffChangeKind::Deleted,
                    Delta::Modified => DiffChangeKind::Modified,
                    Delta::Renamed => DiffChangeKind::Renamed,
                    Delta::Copied => DiffChangeKind::Copied,
                    Delta::Untracked => DiffChangeKind::Added,
                    _ => DiffChangeKind::Modified,
                };

                if matches!(status, Delta::Modified)
                    && delta.old_file().mode() != delta.new_file().mode()
                    && old_content.is_some()
                    && new_content.is_some()
                    && old_content == new_content
                {
                    change = DiffChangeKind::PermissionChange;
                }

                // Skip libgit2 `Patch::from_diff` when content is omitted to avoid
                // decompressing multi-hundred-MB blobs into RAM just for line stats.
                let (additions, deletions) = if content_omitted {
                    (None, None)
                } else if let Ok(Some(patch)) = git2::Patch::from_diff(&diff, delta_index)
                    && let Ok((_ctx, adds, dels)) = patch.line_stats()
                {
                    (Some(adds), Some(dels))
                } else {
                    (None, None)
                };

                file_diffs.push(Diff {
                    change,
                    old_path,
                    new_path,
                    old_content,
                    new_content,
                    content_omitted,
                    additions,
                    deletions,
                    repo_id: None,
                });

                delta_index += 1;
                true
            },
            None,
            None,
            None,
        )?;

        Ok(file_diffs)
    }

    /// Extract file path from a Diff for indexing and ConversationPatch.
    pub fn diff_path(diff: &Diff) -> String {
        diff.new_path
            .clone()
            .or_else(|| diff.old_path.clone())
            .unwrap_or_default()
    }

    fn precheck_blob_size(odb: &git2::Odb<'_>, oid: git2::Oid) -> usize {
        if oid.is_zero() {
            return 0;
        }
        match odb.read_header(oid) {
            Ok((size, ObjectType::Blob)) => size,
            _ => 0,
        }
    }

    fn blob_to_string(blob: &git2::Blob, max_bytes: usize) -> Option<String> {
        if blob.is_binary() || blob.size() > max_bytes {
            None
        } else {
            std::str::from_utf8(blob.content())
                .ok()
                .map(|s| s.to_string())
        }
    }

    /// Read file content from filesystem using the default per-file inline diff cap.
    pub(crate) fn read_file_to_string(repo: &Repository, rel_path: &Path) -> Option<String> {
        Self::read_file_to_string_with_limit(repo, rel_path, MAX_INLINE_DIFF_BYTES)
    }

    /// Read file content from filesystem with strict pre-read size check and bounded `Read::take`.
    pub(crate) fn read_file_to_string_with_limit(
        repo: &Repository,
        rel_path: &Path,
        max_bytes: usize,
    ) -> Option<String> {
        let workdir = repo.workdir()?;
        let abs_path = workdir.join(rel_path);

        let meta = match std::fs::metadata(&abs_path) {
            Ok(meta) => meta,
            Err(e) => {
                tracing::debug!("Failed to stat file from filesystem: {:?}: {}", abs_path, e);
                return None;
            }
        };

        if !meta.is_file() {
            return None;
        }

        let file_len = usize::try_from(meta.len()).unwrap_or(usize::MAX);
        if file_len > max_bytes {
            tracing::debug!(
                "Skipping large file ({}KB > {}KB): {:?}",
                file_len / 1024,
                max_bytes / 1024,
                abs_path
            );
            return None;
        }

        let file = match File::open(&abs_path) {
            Ok(file) => file,
            Err(e) => {
                tracing::debug!("Failed to open file from filesystem: {:?}: {}", abs_path, e);
                return None;
            }
        };

        // Guard against TOCTOU file growth between metadata() and read() by capping bytes read.
        let mut bytes = Vec::with_capacity(file_len);
        let take_limit = (max_bytes as u64).saturating_add(1);
        if let Err(e) = file.take(take_limit).read_to_end(&mut bytes) {
            tracing::debug!("Failed to read file from filesystem: {:?}: {}", abs_path, e);
            return None;
        }

        if bytes.len() > max_bytes {
            tracing::debug!(
                "Skipping file that grew past limit ({}KB): {:?}",
                bytes.len() / 1024,
                abs_path
            );
            return None;
        }

        if bytes.contains(&0) {
            tracing::debug!("Skipping binary file: {:?}", abs_path);
            return None;
        }

        match String::from_utf8(bytes) {
            Ok(content) => Some(content),
            Err(e) => {
                tracing::debug!("File is not valid UTF-8: {:?}: {}", abs_path, e);
                None
            }
        }
    }

    fn create_file_details(
        &self,
        path: &Path,
        blob_id: &git2::Oid,
        repo: &Repository,
        budget: &DiffReadBudget,
    ) -> FileDiffDetails {
        let file_name = path.to_string_lossy().to_string();
        let max_bytes = budget.max_readable_now();

        let content = if !blob_id.is_zero() {
            repo.find_blob(*blob_id)
                .ok()
                .and_then(|blob| Self::blob_to_string(&blob, max_bytes))
                .or_else(|| {
                    tracing::debug!(
                        "Blob not found for non-zero OID, reading from filesystem: {}",
                        file_name
                    );
                    Self::read_file_to_string_with_limit(repo, path, max_bytes)
                })
        } else {
            Self::read_file_to_string_with_limit(repo, path, max_bytes)
        };

        FileDiffDetails {
            file_name: Some(file_name),
            content,
        }
    }

    fn status_entry_to_diff(
        repo: &Repository,
        odb: &git2::Odb<'_>,
        base_tree: &git2::Tree,
        e: StatusDiffEntry,
        budget: &mut DiffReadBudget,
    ) -> Diff {
        let mut change = match e.change {
            ChangeType::Added => DiffChangeKind::Added,
            ChangeType::Deleted => DiffChangeKind::Deleted,
            ChangeType::Modified => DiffChangeKind::Modified,
            ChangeType::Renamed => DiffChangeKind::Renamed,
            ChangeType::Copied => DiffChangeKind::Copied,
            ChangeType::TypeChanged | ChangeType::Unmerged => DiffChangeKind::Modified,
            ChangeType::Unknown(_) => DiffChangeKind::Modified,
        };

        let (old_path_opt, new_path_opt): (Option<String>, Option<String>) = match e.change {
            ChangeType::Added => (None, Some(e.path.clone())),
            ChangeType::Deleted => (Some(e.old_path.unwrap_or(e.path.clone())), None),
            ChangeType::Modified | ChangeType::TypeChanged | ChangeType::Unmerged => (
                Some(e.old_path.unwrap_or(e.path.clone())),
                Some(e.path.clone()),
            ),
            ChangeType::Renamed | ChangeType::Copied => (e.old_path.clone(), Some(e.path.clone())),
            ChangeType::Unknown(_) => (e.old_path.clone(), Some(e.path.clone())),
        };

        // Pre-read size checks BEFORE reading blobs or files into RAM.
        let mut old_blob_oid: Option<git2::Oid> = None;
        let old_size = if let Some(ref oldp) = old_path_opt {
            let rel = Path::new(oldp);
            if let Ok(entry) = base_tree.get_path(rel)
                && entry.kind() == Some(ObjectType::Blob)
            {
                let oid = entry.id();
                old_blob_oid = Some(oid);
                Self::precheck_blob_size(odb, oid)
            } else {
                0
            }
        } else {
            0
        };

        let new_size = if let Some(ref newp) = new_path_opt
            && let Some(workdir) = repo.workdir()
        {
            let abs = workdir.join(newp);
            match std::fs::metadata(&abs) {
                Ok(md) if md.is_file() => usize::try_from(md.len()).unwrap_or(usize::MAX),
                _ => 0,
            }
        } else {
            0
        };

        let content_omitted = !budget.fits_pair(old_size, new_size);

        let (old_content, new_content) = if content_omitted {
            (None, None)
        } else {
            let old_limit = budget.max_readable_now();
            let old_content = old_blob_oid.and_then(|oid| {
                repo.find_blob(oid)
                    .ok()
                    .and_then(|b| Self::blob_to_string(&b, old_limit))
            });
            if let Some(ref s) = old_content {
                budget.consume(s.len());
            }

            let new_limit = budget.max_readable_now();
            let new_content = if let Some(ref newp) = new_path_opt {
                Self::read_file_to_string_with_limit(repo, Path::new(newp), new_limit)
            } else {
                None
            };
            if let Some(ref s) = new_content {
                budget.consume(s.len());
            }
            (old_content, new_content)
        };

        if matches!(change, DiffChangeKind::Modified)
            && old_content.is_some()
            && new_content.is_some()
            && old_content == new_content
        {
            change = DiffChangeKind::PermissionChange;
        }

        let (additions, deletions) = match (&old_content, &new_content) {
            (Some(old), Some(new)) => {
                let (adds, dels) = compute_line_change_counts(old, new);
                (Some(adds), Some(dels))
            }
            (Some(old), None) => (Some(0), Some(old.lines().count())),
            (None, Some(new)) => (Some(new.lines().count()), Some(0)),
            (None, None) => (None, None),
        };

        Diff {
            change,
            old_path: old_path_opt,
            new_path: new_path_opt,
            old_content,
            new_content,
            content_omitted,
            additions,
            deletions,
            repo_id: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use git2::Repository;
    use tempfile::TempDir;
    use utils::diff::DiffChangeKind;

    use crate::{Commit, DiffTarget, GitCli, GitService, MAX_DIFF_TOTAL_BYTES, cli::StatusDiffOptions};

    fn configure_identity(repo_path: &Path) {
        let repo = Repository::open(repo_path).expect("open repo");
        let mut cfg = repo.config().expect("repo config");
        cfg.set_str("user.name", "Dimo Test").expect("set name");
        cfg.set_str("user.email", "test@dimo.local")
            .expect("set email");
    }

    fn count_loose_objects(repo_path: &Path) -> usize {
        let objects_dir = repo_path.join(".git").join("objects");
        let mut count = 0usize;
        let Ok(entries) = fs::read_dir(&objects_dir) else {
            return 0;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            // Loose object fanout directories are 2 lowercase hex chars.
            if name_str.len() == 2
                && name_str.chars().all(|c| c.is_ascii_hexdigit())
                && entry.path().is_dir()
                && let Ok(sub) = fs::read_dir(entry.path())
            {
                count += sub.flatten().count();
            }
        }
        count
    }

    #[test]
    fn diff_status_and_get_diffs_create_zero_loose_objects_across_50_files() {
        let td = TempDir::new().expect("tempdir");
        let repo_path = td.path().join("repo");
        let service = GitService::new();
        service
            .initialize_repo_with_main_branch(&repo_path)
            .expect("init repo");
        configure_identity(&repo_path);

        // Seed initial committed files including a file we will rename & a binary file.
        for i in 0..25 {
            fs::write(
                repo_path.join(format!("tracked_{i:02}.txt")),
                format!("line 1 of file {i}\nline 2 of file {i}\nline 3 of file {i}\nline 4\n"),
            )
            .expect("write tracked");
        }
        fs::write(repo_path.join("to_rename.txt"), "alpha\nbeta\ngamma\ndelta\n")
            .expect("write rename src");
        fs::write(repo_path.join("asset.bin"), [0u8, 1, 2, 3, 255, 0, 42]).expect("write bin");
        service.commit(&repo_path, "seed").expect("seed commit");

        let base_oid = service.get_head_info(&repo_path).expect("head").oid;
        let base_commit = Commit::new(git2::Oid::from_str(&base_oid).expect("oid"));
        let loose_before = count_loose_objects(&repo_path);

        // Modify 25 tracked files, create 25 untracked files, rename 1 file, modify binary.
        for i in 0..25 {
            fs::write(
                repo_path.join(format!("tracked_{i:02}.txt")),
                format!("line 1 of file {i}\nmodified {i}\nline 3 of file {i}\nline 4\n"),
            )
            .expect("modify tracked");
            fs::write(
                repo_path.join(format!("untracked_{i:02}.txt")),
                format!("brand new file {i}\n"),
            )
            .expect("write untracked");
        }
        fs::remove_file(repo_path.join("to_rename.txt")).expect("remove rename src");
        fs::write(
            repo_path.join("renamed_dest.txt"),
            "alpha\nbeta\ngamma\ndelta\n",
        )
        .expect("write rename dest");
        fs::write(repo_path.join("asset.bin"), [0u8, 9, 8, 7, 0, 1]).expect("modify bin");

        // Run diff_status and get_diffs repeatedly (simulating repeated saves & diff views).
        let cli = GitCli::new();
        for round in 0..5 {
            fs::write(
                repo_path.join("tracked_00.txt"),
                format!("round {round} content\n"),
            )
            .expect("re-edit");
            let status_entries = cli
                .diff_status(&repo_path, &base_commit, StatusDiffOptions::default())
                .expect("diff_status");
            assert!(
                status_entries.iter().any(|e| {
                    e.path == "renamed_dest.txt"
                        && e.old_path.as_deref() == Some("to_rename.txt")
                }),
                "untracked rename must be detected in memory; got {status_entries:?}"
            );

            let diffs = service
                .get_diffs(
                    DiffTarget::Worktree {
                        worktree_path: &repo_path,
                        base_commit: &base_commit,
                    },
                    None,
                )
                .expect("get_diffs");
            assert!(diffs.len() >= 52);
            let bin_diff = diffs
                .iter()
                .find(|d| d.new_path.as_deref() == Some("asset.bin"))
                .expect("binary diff present");
            assert!(matches!(bin_diff.change, DiffChangeKind::Modified));
            assert!(bin_diff.new_content.is_none());
        }

        let loose_after = count_loose_objects(&repo_path);
        assert_eq!(
            loose_after, loose_before,
            "diff_status / get_diffs must NEVER write loose objects into .git/objects/ (before={loose_before}, after={loose_after})"
        );
    }

    #[test]
    fn diff_budget_omits_huge_and_over_budget_files_without_reading_them() {
        let td = TempDir::new().expect("tempdir");
        let repo_path = td.path().join("repo");
        let service = GitService::new();
        service
            .initialize_repo_with_main_branch(&repo_path)
            .expect("init repo");
        configure_identity(&repo_path);

        fs::write(repo_path.join("seed.txt"), "seed\n").expect("seed");
        service.commit(&repo_path, "seed").expect("commit");
        let base_oid = service.get_head_info(&repo_path).expect("head").oid;
        let base_commit = Commit::new(git2::Oid::from_str(&base_oid).expect("oid"));

        // Create a real >64 MiB file via set_len (sparse / zero-filled metadata without allocating 64 MiB in Rust RAM).
        let huge_path = repo_path.join("huge.txt");
        {
            let file = fs::File::create(&huge_path).expect("create huge");
            file.set_len((MAX_DIFF_TOTAL_BYTES as u64) + 1024)
                .expect("set_len > 64 MiB");
        }
        // Plus several normal files to test the cumulative budget cap.
        fs::write(repo_path.join("a_small.txt"), "a".repeat(600)).expect("write a");
        fs::write(repo_path.join("b_small.txt"), "b".repeat(600)).expect("write b");
        fs::write(repo_path.join("c_small.txt"), "c".repeat(600)).expect("write c");

        // 1. Default 64 MiB budget: huge file is pre-checked by metadata and omitted without OOM.
        let diffs_full = service
            .get_diffs(
                DiffTarget::Worktree {
                    worktree_path: &repo_path,
                    base_commit: &base_commit,
                },
                None,
            )
            .expect("get_diffs with huge file");
        let huge_diff = diffs_full
            .iter()
            .find(|d| d.new_path.as_deref() == Some("huge.txt"))
            .expect("huge diff entry");
        assert!(huge_diff.content_omitted);
        assert!(huge_diff.new_content.is_none());

        // 2. Simulated tight cumulative budget (1,000 bytes): first 600B file included, subsequent ones omitted cleanly.
        let diffs_tight = service
            .get_diffs_with_budget(
                DiffTarget::Worktree {
                    worktree_path: &repo_path,
                    base_commit: &base_commit,
                },
                None,
                true,
                1_000,
            )
            .expect("get_diffs with tight budget");
        let included_bytes: usize = diffs_tight
            .iter()
            .filter_map(|d| d.new_content.as_ref().map(String::len))
            .sum();
        assert!(
            included_bytes <= 1_000,
            "total materialized bytes ({included_bytes}) must never exceed budget (1000)"
        );
        assert!(
            diffs_tight
                .iter()
                .any(|d| d.new_path.as_deref() != Some("huge.txt") && d.content_omitted),
            "at least one over-budget small file must be marked content_omitted"
        );
    }

    #[test]
    fn get_tracked_diffs_ignores_crlf_checkpoint_mismatch_and_reconciles_untracked_checkpoint_files()
    {
        let tmp = TempDir::new().expect("tempdir");
        let repo_path = tmp.path().to_path_buf();
        let repo = Repository::init(&repo_path).expect("init repo");
        configure_identity(&repo_path);

        let cli = GitCli::new();
        cli.git(&repo_path, ["config", "core.autocrlf", "input"])
            .expect("set core.autocrlf=input");

        // Commit tracked.txt with LF in HEAD, then rewrite it as CRLF on disk
        // (matching a Windows working tree cloned with autocrlf=true and repo autocrlf=input).
        fs::write(repo_path.join("tracked.txt"), "line1\nline2\n").expect("write tracked");
        cli.git(&repo_path, ["add", "tracked.txt"]).expect("stage");
        cli.git(&repo_path, ["commit", "-m", "initial"])
            .expect("commit");
        fs::write(repo_path.join("tracked.txt"), "line1\r\nline2\r\n")
            .expect("write crlf tracked");
        // Refresh the normal index so `.git/index` stat-matches the CRLF file to HEAD's LF blob.
        let _ = cli.git(&repo_path, ["status", "--porcelain"]);

        // Create an untracked file on disk before capturing the checkpoint.
        fs::write(repo_path.join("untracked_note.txt"), "hello\r\nworld\r\n")
            .expect("write untracked");

        // Capture a raw-byte checkpoint commit using an isolated index with `core.autocrlf=false`,
        // mirroring `CheckpointRef::capture`.
        let cp_index = tmp.path().join(".git").join("cp_test_index");
        let mut cmd = std::process::Command::new("git");
        cmd.current_dir(&repo_path)
            .env("GIT_INDEX_FILE", &cp_index)
            .args(["-c", "core.autocrlf=false", "add", "-A", "--", "."]);
        assert!(cmd.status().expect("cp add").success());

        let tree_out = std::process::Command::new("git")
            .current_dir(&repo_path)
            .env("GIT_INDEX_FILE", &cp_index)
            .args(["write-tree"])
            .output()
            .expect("write-tree");
        assert!(tree_out.status.success());
        let tree_oid = String::from_utf8_lossy(&tree_out.stdout).trim().to_string();

        let head_oid = repo.head().unwrap().peel_to_commit().unwrap().id();
        let commit_out = std::process::Command::new("git")
            .current_dir(&repo_path)
            .env("GIT_INDEX_FILE", &cp_index)
            .args([
                "commit-tree",
                &tree_oid,
                "-p",
                &head_oid.to_string(),
                "-m",
                "checkpoint",
            ])
            .output()
            .expect("commit-tree");
        assert!(commit_out.status.success());
        let cp_oid = git2::Oid::from_str(String::from_utf8_lossy(&commit_out.stdout).trim())
            .expect("parse cp oid");
        let _ = fs::remove_file(&cp_index);

        let service = GitService::new();
        let cp_commit = Commit::new(cp_oid);

        // 1. No real changes since checkpoint: neither CRLF-only `tracked.txt` nor
        //    still-present untracked `untracked_note.txt` may appear as changed/deleted.
        let clean_diffs = service
            .get_tracked_diffs(
                DiffTarget::Worktree {
                    worktree_path: &repo_path,
                    base_commit: &cp_commit,
                },
                None,
            )
            .expect("get_tracked_diffs clean");
        assert!(
            clean_diffs.is_empty(),
            "expected 0 diffs against identical raw checkpoint, got: {clean_diffs:?}"
        );

        // 2. Real edits to both the tracked file and the checkpointed untracked file must surface.
        fs::write(repo_path.join("tracked.txt"), "line1\r\nline2-edited\r\n")
            .expect("edit tracked");
        fs::write(
            repo_path.join("untracked_note.txt"),
            "hello\r\nworld-edited\r\n",
        )
        .expect("edit untracked");

        let edited_diffs = service
            .get_tracked_diffs(
                DiffTarget::Worktree {
                    worktree_path: &repo_path,
                    base_commit: &cp_commit,
                },
                None,
            )
            .expect("get_tracked_diffs edited");
        let tracked = edited_diffs
            .iter()
            .find(|d| d.new_path.as_deref() == Some("tracked.txt"))
            .expect("tracked.txt must be reported as modified");
        assert!(matches!(tracked.change, DiffChangeKind::Modified));
        let untracked = edited_diffs
            .iter()
            .find(|d| d.new_path.as_deref() == Some("untracked_note.txt"))
            .expect("untracked_note.txt must be reported as modified");
        assert!(matches!(untracked.change, DiffChangeKind::Modified));
    }
}
