use super::*;

impl GitCli {
    /// Stage a single file by path.
    pub fn stage_file(&self, worktree_path: &Path, file_path: &str) -> Result<(), GitCliError> {
        self.git(worktree_path, ["add", "--", file_path])?;
        Ok(())
    }

    /// Unstage a single file (move from index back to working tree).
    pub fn unstage_file(&self, worktree_path: &Path, file_path: &str) -> Result<(), GitCliError> {
        self.git(worktree_path, ["restore", "--staged", "--", file_path])?;
        Ok(())
    }

    /// Restore (revert) a single unstaged file to its HEAD state.
    pub fn restore_file(&self, worktree_path: &Path, file_path: &str) -> Result<(), GitCliError> {
        // For untracked files, `git restore` won't work — use `git clean` instead.
        let status = self.get_worktree_status(worktree_path)?;
        let path_bytes = file_path.as_bytes();
        let is_untracked = status
            .entries
            .iter()
            .any(|e| e.path == path_bytes && e.is_untracked);

        if is_untracked {
            self.git(worktree_path, ["clean", "-fd", "--", file_path])?;
        } else {
            self.git(worktree_path, ["checkout", "HEAD", "--", file_path])?;
        }
        Ok(())
    }

    /// Restore all modified files to HEAD state and clean untracked files.
    pub fn restore_all(&self, worktree_path: &Path) -> Result<(), GitCliError> {
        self.git(worktree_path, ["checkout", "HEAD", "--", "."])?;
        self.git(
            worktree_path,
            Self::apply_default_excludes(vec!["clean", "-fd"]),
        )?;
        Ok(())
    }

    /// Stash the working tree. Returns false when there was nothing to stash.
    pub fn stash_push(
        &self,
        worktree_path: &Path,
        message: Option<&str>,
        include_untracked: bool,
    ) -> Result<bool, GitCliError> {
        let mut args: Vec<String> = vec!["stash".into(), "push".into()];
        if include_untracked {
            args.push("--include-untracked".into());
        }
        if let Some(message) = message.map(str::trim).filter(|m| !m.is_empty()) {
            args.push("--message".into());
            args.push(message.to_string());
        }
        let out = self.git(worktree_path, args)?;
        Ok(!out.contains("No local changes to save"))
    }

    /// List the stash stack as raw `stash@{N}<0x1f>subject` lines.
    pub fn stash_list_raw(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.git(worktree_path, ["stash", "list", "--format=%gd%x1f%gs"])
    }

    /// Apply a stash (keeps it in the stack).
    pub fn stash_apply(&self, worktree_path: &Path, index: usize) -> Result<(), GitCliError> {
        self.git(
            worktree_path,
            ["stash", "apply", &format!("stash@{{{index}}}")],
        )
        .map(|_| ())
    }

    /// Apply a stash and drop it from the stack.
    pub fn stash_pop(&self, worktree_path: &Path, index: usize) -> Result<(), GitCliError> {
        self.git(
            worktree_path,
            ["stash", "pop", &format!("stash@{{{index}}}")],
        )
        .map(|_| ())
    }

    /// Discard a stash without applying it.
    pub fn stash_drop(&self, worktree_path: &Path, index: usize) -> Result<(), GitCliError> {
        self.git(
            worktree_path,
            ["stash", "drop", &format!("stash@{{{index}}}")],
        )
        .map(|_| ())
    }

    /// Return the patch for a stash entry (`git stash show -p`).
    pub fn stash_show(&self, worktree_path: &Path, index: usize) -> Result<String, GitCliError> {
        self.git(
            worktree_path,
            ["stash", "show", "-p", &format!("stash@{{{index}}}")],
        )
    }

    /// Get unified diff content for all changed files (both staged and unstaged vs HEAD).
    /// Returns raw diff output as a string.
    pub fn get_diff_all(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.git(worktree_path, ["diff", "HEAD"])
    }

    /// Get unified diff content for a single file (vs HEAD).
    pub fn get_diff_file(
        &self,
        worktree_path: &Path,
        file_path: &str,
    ) -> Result<String, GitCliError> {
        self.git(worktree_path, ["diff", "HEAD", "--", file_path])
    }

    /// Get git log entries with format: hash, parents, summary, author, timestamp, refs.
    pub fn get_log(&self, worktree_path: &Path, max_count: usize) -> Result<String, GitCliError> {
        self.get_log_for_refs(worktree_path, &[], max_count)
    }

    /// Get topological git log entries across one or more refs (or HEAD when `refs` is empty).
    /// Format per line: `<sha>\0<space-separated parents>\0<summary>\0<author>\0<timestamp>\0<refs>`.
    pub fn get_log_for_refs(
        &self,
        worktree_path: &Path,
        refs: &[String],
        max_count: usize,
    ) -> Result<String, GitCliError> {
        let max_arg = format!("--max-count={max_count}");
        let mut args: Vec<String> = vec![
            "log".to_string(),
            "--topo-order".to_string(),
            max_arg,
            "--format=%H%x00%P%x00%s%x00%aN%x00%ct%x00%D".to_string(),
        ];
        if !refs.is_empty() {
            for r in refs {
                let valid = crate::validation::validate_ref_or_sha(r, "log ref")?;
                args.push(valid.to_string());
            }
            args.push("--".to_string());
        }
        self.git(worktree_path, args)
    }

    /// Get the number of commits ahead and behind between two refs.
    /// Returns (ahead, behind).
    pub fn get_rev_list_count(
        &self,
        worktree_path: &Path,
        upstream: &str,
        head: &str,
    ) -> Result<(usize, usize), GitCliError> {
        let out = self.git(
            worktree_path,
            [
                "rev-list",
                "--left-right",
                "--count",
                &format!("{upstream}...{head}"),
            ],
        )?;
        let parts: Vec<&str> = out.trim().split('\t').collect();
        if parts.len() == 2 {
            let behind = parts[0].parse::<usize>().unwrap_or(0);
            let ahead = parts[1].parse::<usize>().unwrap_or(0);
            Ok((ahead, behind))
        } else {
            Ok((0, 0))
        }
    }

    /// Get the current branch name.
    pub fn get_current_branch(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        let out = self.git(worktree_path, ["rev-parse", "--abbrev-ref", "HEAD"])?;
        Ok(out.trim().to_string())
    }

    /// Get the upstream tracking branch for the current branch, if any.
    pub fn get_upstream_branch(&self, worktree_path: &Path) -> Result<Option<String>, GitCliError> {
        match self.git(
            worktree_path,
            [
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        ) {
            Ok(out) => {
                let trimmed = out.trim();
                if trimmed.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(trimmed.to_string()))
                }
            }
            Err(GitCliError::CommandFailed(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Get numstat (additions/deletions) for all files vs HEAD.
    pub fn get_numstat(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.git(worktree_path, ["diff", "HEAD", "--numstat"])
    }

    /// Get numstat for staged files only.
    pub fn get_numstat_staged(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.git(worktree_path, ["diff", "--cached", "--numstat"])
    }

    /// Pull (fetch + fast-forward merge) from remote for the current branch.
    pub fn pull(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.ensure_available()?;
        let envs = vec![(OsString::from("GIT_TERMINAL_PROMPT"), OsString::from("0"))];
        match self.git_with_env(worktree_path, ["pull", "--ff-only"], &envs) {
            Ok(output) => Ok(output),
            Err(GitCliError::CommandFailed(msg)) => Err(self.classify_cli_error(msg)),
            Err(err) => Err(err),
        }
    }

    /// Fetch all remotes.
    pub fn fetch_all(&self, worktree_path: &Path) -> Result<String, GitCliError> {
        self.ensure_available()?;
        let envs = vec![(OsString::from("GIT_TERMINAL_PROMPT"), OsString::from("0"))];
        match self.git_with_env(worktree_path, ["fetch", "--all", "--prune"], &envs) {
            Ok(output) => Ok(output),
            Err(GitCliError::CommandFailed(msg)) => Err(self.classify_cli_error(msg)),
            Err(err) => Err(err),
        }
    }

    /// Checkout an existing branch.
    pub fn checkout_branch(
        &self,
        worktree_path: &Path,
        branch_name: &str,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let branch_name = crate::validation::validate_branch_name(branch_name)?;
        self.git(worktree_path, ["checkout", branch_name])?;
        Ok(())
    }

    /// Create a new branch from the current HEAD (or optional base ref) and switch to it.
    pub fn create_and_checkout_branch(
        &self,
        worktree_path: &Path,
        branch_name: &str,
        from_ref: Option<&str>,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let branch_name = crate::validation::validate_branch_name(branch_name)?;
        match from_ref {
            Some(base) => {
                let base = crate::validation::validate_ref_or_sha(base, "base ref")?;
                self.git(worktree_path, ["checkout", "-b", branch_name, base])?;
            }
            None => {
                self.git(worktree_path, ["checkout", "-b", branch_name])?;
            }
        }
        Ok(())
    }

    /// Get detailed information about a single commit (message body, author email, files changed).
    pub fn show_commit(
        &self,
        worktree_path: &Path,
        sha: &str,
    ) -> Result<(String, String, String, String, i64), GitCliError> {
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        // Format: summary\0body\0author\0email\0timestamp
        let out = self.git(
            worktree_path,
            [
                "show",
                "--no-patch",
                "--format=%s%x00%b%x00%aN%x00%aE%x00%ct",
                sha,
                "--",
            ],
        )?;
        let trimmed = out.trim();
        let parts: Vec<&str> = trimmed.splitn(5, '\0').collect();
        if parts.len() < 5 {
            return Err(GitCliError::CommandFailed(format!(
                "unexpected show output for {sha}"
            )));
        }
        let timestamp = parts[4].trim().parse::<i64>().unwrap_or(0);
        Ok((
            parts[0].to_string(),        // summary
            parts[1].trim().to_string(), // body
            parts[2].to_string(),        // author
            parts[3].to_string(),        // author_email
            timestamp,
        ))
    }

    /// Get the list of files changed in a commit with numstat in a single git invocation.
    pub fn show_commit_files(
        &self,
        worktree_path: &Path,
        sha: &str,
    ) -> Result<Vec<(String, String, u32, u32)>, GitCliError> {
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        let combined = self.git(
            worktree_path,
            [
                "diff-tree",
                "--no-commit-id",
                "-r",
                "--raw",
                "--numstat",
                sha,
                "--",
            ],
        )?;

        let mut raw_entries: Vec<(String, String)> = Vec::new();
        let mut stat_map: std::collections::HashMap<String, (u32, u32)> =
            std::collections::HashMap::new();

        for line in combined.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with(':') {
                let Some((meta, path)) = line.split_once('\t') else {
                    continue;
                };
                let Some(status) = meta.split_whitespace().next_back() else {
                    continue;
                };
                raw_entries.push((path.to_string(), status.to_string()));
            } else {
                let mut parts = line.splitn(3, '\t');
                if let (Some(adds_s), Some(dels_s), Some(path)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    let adds = adds_s.parse::<u32>().unwrap_or(0);
                    let dels = dels_s.parse::<u32>().unwrap_or(0);
                    stat_map.insert(path.to_string(), (adds, dels));
                }
            }
        }

        let result = raw_entries
            .into_iter()
            .map(|(path, status)| {
                let (adds, dels) = stat_map.get(&path).copied().unwrap_or((0, 0));
                (path, status, adds, dels)
            })
            .collect();
        Ok(result)
    }

    /// Fast stats-only diff comparing `base_commit` against the working tree using a
    /// single `git diff -M --raw --numstat -z` invocation (plus streaming line counts for
    /// untracked files) without materializing file contents into memory.
    pub(crate) fn diff_worktree_stats_only(
        &self,
        worktree_path: &Path,
        base_commit: &crate::Commit,
        opts: StatusDiffOptions,
    ) -> Result<Vec<utils::diff::Diff>, GitCliError> {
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
            OsString::from("--raw"),
            OsString::from("--numstat"),
            OsString::from("-z"),
            OsString::from(base_commit.to_string()),
        ]);
        diff_args = Self::apply_pathspec_filter(diff_args, opts.path_filter.as_ref());
        let diff_out = self.git_impl(worktree_path, diff_args, None, None)?;
        let mut diffs = parse_raw_and_numstat_z(&diff_out);

        if !opts.include_untracked {
            return Ok(diffs);
        }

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
            return Ok(diffs);
        }

        let mut deleted_by_path: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        let mut existing_new_paths: std::collections::HashSet<String> =
            std::collections::HashSet::with_capacity(diffs.len());
        for (idx, diff) in diffs.iter().enumerate() {
            if let Some(ref new_p) = diff.new_path {
                existing_new_paths.insert(new_p.clone());
            }
            if matches!(diff.change, utils::diff::DiffChangeKind::Deleted)
                && let Some(ref old_p) = diff.old_path
            {
                deleted_by_path.insert(old_p.clone(), idx);
            }
        }

        let mut remove_indices: std::collections::HashSet<usize> = std::collections::HashSet::new();
        let mut consumed_untracked: std::collections::HashSet<String> =
            std::collections::HashSet::new();

        // Only open libgit2 / read candidate blobs when tracked deletions AND untracked files
        // coexist (e.g. `git rm --cached` or unstaged `mv tracked.rs renamed.rs`).
        if !deleted_by_path.is_empty()
            && let Ok(repo) = git2::Repository::open(worktree_path)
            && let Ok(base_tree) = repo
                .find_commit(base_commit.as_oid())
                .and_then(|commit| commit.tree())
            && let Ok(odb) = repo.odb()
        {
            const MAX_RECONCILE_BYTES: usize = 8 * 1024 * 1024;
            let mut budget = MAX_RECONCILE_BYTES;
            let read_base_blob = |rel_path: &str, budget: &mut usize| -> Option<Vec<u8>> {
                let entry = base_tree.get_path(Path::new(rel_path)).ok()?;
                let header = odb.read_header(entry.id()).ok()?;
                if header.0 > *budget {
                    return None;
                }
                let obj = odb.read(entry.id()).ok()?;
                *budget = budget.saturating_sub(obj.data().len());
                Some(obj.data().to_vec())
            };
            let read_disk_file = |rel_path: &str, budget: &mut usize| -> Option<Vec<u8>> {
                let full = worktree_path.join(rel_path);
                let meta = std::fs::metadata(&full).ok()?;
                if !meta.is_file() || meta.len() as usize > *budget {
                    return None;
                }
                let bytes = std::fs::read(&full).ok()?;
                *budget = budget.saturating_sub(bytes.len());
                Some(bytes)
            };

            let untracked_set: std::collections::HashSet<&str> =
                untracked_paths.iter().map(String::as_str).collect();
            for (del_path, &del_idx) in &deleted_by_path {
                if !untracked_set.contains(del_path.as_str()) {
                    continue;
                }
                consumed_untracked.insert(del_path.clone());
                let old_bytes = read_base_blob(del_path, &mut budget);
                let new_bytes = read_disk_file(del_path, &mut budget);
                match (old_bytes, new_bytes) {
                    (Some(old), Some(new))
                        if old == new
                            || (opts.ignore_cr_at_eol
                                && strip_cr_bytes(&old) == strip_cr_bytes(&new)) =>
                    {
                        remove_indices.insert(del_idx);
                    }
                    _ => {
                        let entry = &mut diffs[del_idx];
                        entry.change = utils::diff::DiffChangeKind::Modified;
                        entry.new_path = Some(del_path.clone());
                        entry.additions = None;
                        entry.deletions = None;
                    }
                }
            }

            let remaining_deleted: Vec<(String, usize)> = deleted_by_path
                .iter()
                .filter(|(p, idx)| {
                    !remove_indices.contains(idx) && !consumed_untracked.contains(*p)
                })
                .map(|(p, &idx)| (p.clone(), idx))
                .collect();
            let remaining_untracked: Vec<&String> = untracked_paths
                .iter()
                .filter(|p| !consumed_untracked.contains(*p) && !existing_new_paths.contains(*p))
                .collect();
            if !remaining_deleted.is_empty() && !remaining_untracked.is_empty() && budget > 0 {
                let mut new_by_len: std::collections::HashMap<usize, Vec<(&String, Vec<u8>)>> =
                    std::collections::HashMap::new();
                for path in remaining_untracked {
                    if budget == 0 {
                        break;
                    }
                    if let Some(bytes) = read_disk_file(path, &mut budget)
                        && !bytes.is_empty()
                    {
                        new_by_len
                            .entry(bytes.len())
                            .or_default()
                            .push((path, bytes));
                    }
                }
                for (del_path, del_idx) in remaining_deleted {
                    if budget == 0 {
                        break;
                    }
                    let Some(old_bytes) = read_base_blob(&del_path, &mut budget) else {
                        continue;
                    };
                    if old_bytes.is_empty() {
                        continue;
                    }
                    if let Some(candidates) = new_by_len.get(&old_bytes.len())
                        && let Some((matched_path, _)) = candidates.iter().find(|(p, new_bytes)| {
                            !consumed_untracked.contains(p.as_str())
                                && new_bytes.as_slice() == old_bytes.as_slice()
                        })
                    {
                        let entry = &mut diffs[del_idx];
                        entry.change = utils::diff::DiffChangeKind::Renamed;
                        entry.old_path = Some(del_path);
                        entry.new_path = Some((*matched_path).clone());
                        entry.additions = Some(0);
                        entry.deletions = Some(0);
                        consumed_untracked.insert((*matched_path).clone());
                    }
                }
            }
        }

        for path in untracked_paths {
            if consumed_untracked.contains(&path) || existing_new_paths.contains(&path) {
                continue;
            }
            if let Some(&del_idx) = deleted_by_path.get(&path) {
                // Fallback when repo/tree could not be opened: mark as modified.
                let entry = &mut diffs[del_idx];
                entry.change = utils::diff::DiffChangeKind::Modified;
                entry.new_path = Some(path);
                entry.additions = None;
                entry.deletions = None;
                continue;
            }
            let (additions, deletions) = count_untracked_file_lines(&worktree_path.join(&path));
            diffs.push(utils::diff::Diff {
                change: utils::diff::DiffChangeKind::Added,
                old_path: None,
                new_path: Some(path),
                old_content: None,
                new_content: None,
                content_omitted: true,
                additions,
                deletions,
                repo_id: None,
            });
        }

        if !remove_indices.is_empty() {
            let mut idx = 0usize;
            diffs.retain(|_| {
                let keep = !remove_indices.contains(&idx);
                idx += 1;
                keep
            });
        }

        Ok(diffs)
    }

    /// Fast stats-only diff between two commits/trees using `git diff -M --raw --numstat -z`.
    pub(crate) fn diff_trees_stats_only(
        &self,
        repo_path: &Path,
        old_oid: &str,
        new_oid: &str,
        path_filter: Option<&Vec<String>>,
    ) -> Result<Vec<utils::diff::Diff>, GitCliError> {
        let mut diff_args: Vec<OsString> = vec![
            "-c".into(),
            "core.quotepath=false".into(),
            "--no-optional-locks".into(),
            "diff".into(),
            "-M".into(),
            "--raw".into(),
            "--numstat".into(),
            "-z".into(),
            OsString::from(old_oid),
            OsString::from(new_oid),
        ];
        // Match libgit2 `diff_tree_to_tree` semantics: do not inject `ALWAYS_SKIP_DIRS`
        // excludes on committed tree diffs, only apply explicit caller path filters.
        if let Some(paths) = path_filter
            && !paths.is_empty()
        {
            diff_args.push("--".into());
            for path in paths {
                diff_args.push(OsString::from(path));
            }
        }
        let diff_out = self.git_impl(repo_path, diff_args, None, None)?;
        Ok(parse_raw_and_numstat_z(&diff_out))
    }
}

fn strip_cr_bytes(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().copied().filter(|&b| b != b'\r').collect()
}

impl GitCli {
    /// Cherry-pick a commit.
    pub fn cherry_pick(&self, worktree_path: &Path, sha: &str) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        self.git(worktree_path, ["cherry-pick", sha])?;
        Ok(())
    }

    /// Revert a commit (creates a new commit undoing the changes).
    pub fn revert_commit(&self, worktree_path: &Path, sha: &str) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        self.git(worktree_path, ["revert", "--no-edit", sha])?;
        Ok(())
    }

    /// Reset current branch to a specific commit.
    pub fn reset_to(&self, worktree_path: &Path, sha: &str, mode: &str) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        let mode = crate::validation::validate_reset_mode(mode)?;
        let mode_flag = format!("--{mode}");
        self.git(worktree_path, ["reset", &mode_flag, sha])?;
        Ok(())
    }

    /// Create a new branch at a specific commit (without switching to it).
    pub fn create_branch_at(
        &self,
        worktree_path: &Path,
        branch_name: &str,
        sha: &str,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let branch_name = crate::validation::validate_branch_name(branch_name)?;
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        self.git(worktree_path, ["branch", "--", branch_name, sha])?;
        Ok(())
    }

    /// Clone into `target_path` with the system Git TLS stack.
    pub fn clone_repository(
        &self,
        clone_url: &str,
        target_path: &Path,
        token: Option<&str>,
    ) -> Result<(), GitCliError> {
        self.ensure_available()?;
        let clone_url = crate::validation::validate_remote_url(clone_url)?;
        let url = authenticated_https_url(clone_url, token);
        let parent = target_path
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        self.git_impl_timed(
            parent,
            [
                OsString::from("clone"),
                OsString::from("--"),
                OsString::from(url),
                target_path.as_os_str().to_os_string(),
            ],
            None,
            None,
            Self::CLONE_TIMEOUT,
        )?;
        Ok(())
    }
}

// Private methods
impl GitCli {
    pub(super) fn classify_cli_error(&self, msg: String) -> GitCliError {
        let lower = msg.to_ascii_lowercase();
        if lower.contains("authentication failed")
            || lower.contains("could not read username")
            || lower.contains("invalid username or password")
        {
            GitCliError::AuthFailed(msg)
        } else if lower.contains("non-fast-forward")
            || lower.contains("failed to push some refs")
            || lower.contains("fetch first")
            || lower.contains("updates were rejected because the tip")
        {
            GitCliError::PushRejected(msg)
        } else {
            GitCliError::CommandFailed(msg)
        }
    }

    /// Resolve `git` once per process. Subsequent calls reuse the cached path
    /// and do not spawn `git --version`.
    pub(super) fn git_executable(&self) -> Result<&'static Path, GitCliError> {
        if let Some(path) = GIT_EXECUTABLE.get() {
            return Ok(path.as_path());
        }
        let git = resolve_executable_path_blocking("git").ok_or(GitCliError::NotAvailable)?;
        let out = new_hidden_std_command(&git, ["--version"])
            .output()
            .map_err(|_| GitCliError::NotAvailable)?;
        if !out.status.success() {
            return Err(GitCliError::NotAvailable);
        }
        Ok(GIT_EXECUTABLE.get_or_init(|| git).as_path())
    }

    pub(super) fn ensure_available(&self) -> Result<(), GitCliError> {
        self.git_executable().map(|_| ())
    }

    /// Run `git -C <repo_path> <args...>` and return stdout bytes on success.
    /// Prefer adding specific helpers (e.g. `get_worktree_status`, `diff_status`)
    /// instead of calling this directly, so all parsing and command choices are
    /// centralized here. This makes it easier to change the underlying commands
    /// without adjusting callers. Use this low-level method directly only in
    /// tests or when no dedicated helper exists yet.
    ///
    /// About `OsStr`/`OsString` usage:
    /// - `Command` and `Path` operate on `OsStr` to support non‑UTF‑8 paths and
    ///   arguments across platforms. Using `String` would force lossy conversion
    ///   or partial failures. This API accepts anything that implements
    ///   `AsRef<OsStr>` so typical call sites can still pass `&str` literals or
    ///   owned `String`s without friction.
    pub(crate) fn git_impl<I, S>(
        &self,
        repo_path: &Path,
        args: I,
        envs: Option<&[(OsString, OsString)]>,
        stdin: Option<&[u8]>,
    ) -> Result<Vec<u8>, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args: Vec<OsString> = args
            .into_iter()
            .map(|s| s.as_ref().to_os_string())
            .collect();
        let timeout = timeout_for_git_args(&args);
        self.git_impl_timed(repo_path, args, envs, stdin, timeout)
    }

    pub(super) fn git_impl_timed<I, S>(
        &self,
        repo_path: &Path,
        args: I,
        envs: Option<&[(OsString, OsString)]>,
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<Vec<u8>, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let args_vec: Vec<OsString> = args
            .into_iter()
            .map(|s| s.as_ref().to_os_string())
            .collect();
        let run = || {
            let deadline = Instant::now() + timeout;
            for attempt in 0..=LOCK_RETRY_DELAYS_MS.len() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(GitCliError::TimedOut(timeout.as_secs()));
                }
                match self.run_git_once(
                    repo_path,
                    &args_vec,
                    envs,
                    stdin,
                    remaining,
                    MAX_GIT_STDOUT_BYTES,
                ) {
                    Ok(out) => return Ok(out),
                    Err(GitCliError::CommandFailed(ref msg))
                        if attempt < LOCK_RETRY_DELAYS_MS.len()
                            && is_transient_git_lock_error(msg) =>
                    {
                        let delay = retry_backoff_duration(attempt);
                        if Instant::now() + delay >= deadline {
                            return Err(GitCliError::CommandFailed(msg.clone()));
                        }
                        tracing::debug!(
                            repo = %repo_path.display(),
                            attempt = attempt + 1,
                            delay_ms = delay.as_millis() as u64,
                            "Transient git lock contention detected; retrying with backoff"
                        );
                        thread::sleep(delay);
                    }
                    Err(err) => return Err(err),
                }
            }
            Err(GitCliError::CommandFailed(
                "git command exhausted transient lock retries".to_string(),
            ))
        };

        if is_mutating_git_command(&args_vec) {
            with_repo_mutation_lock(repo_path, run)
        } else {
            run()
        }
    }

    pub(super) fn run_git_once(
        &self,
        repo_path: &Path,
        args: &[OsString],
        envs: Option<&[(OsString, OsString)]>,
        stdin: Option<&[u8]>,
        timeout: Duration,
        max_stdout_bytes: usize,
    ) -> Result<Vec<u8>, GitCliError> {
        let git = self.git_executable()?;
        let mut cmd = new_hidden_std_command(git, std::iter::empty::<&OsStr>());
        strip_inherited_git_environment(&mut cmd);
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        cmd.env("GCM_INTERACTIVE", "Never");
        cmd.env("GIT_PAGER", "cat");
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
        cmd.arg("-c")
            .arg(format!("safe.directory={}", repo_path.display()));
        cmd.arg("-c")
            .arg(format!("core.hooksPath={}", empty_hooks_dir().display()));
        cmd.arg("-c").arg("core.fsmonitor=");
        cmd.arg("-c").arg("core.useBuiltinFSMonitor=false");
        cmd.arg("-c").arg("core.longpaths=true");
        cmd.arg("-c").arg("core.quotePath=false");
        cmd.arg("-c").arg("submodule.recurse=false");
        cmd.arg("-c").arg("gc.auto=0");
        cmd.arg("-C").arg(repo_path);
        cmd.arg("--no-pager");
        isolate_std_process_group(&mut cmd);

        if let Some(envs) = envs {
            for (k, v) in envs {
                cmd.env(k, v);
            }
        }

        for a in args {
            cmd.arg(a);
        }

        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }

        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        tracing::trace!(
            stdin = ?stdin.as_ref().map(|s| String::from_utf8_lossy(s)),
            repo = ?repo_path,
            "Running git command: {:?}",
            cmd
        );

        let mut child = cmd
            .spawn()
            .map_err(|e| GitCliError::CommandFailed(e.to_string()))?;
        let process_tree_job = ProcessTreeJob::create_and_assign(child.id());

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| GitCliError::CommandFailed("git stdout pipe missing".to_string()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| GitCliError::CommandFailed("git stderr pipe missing".to_string()))?;
        let child_stdin = child.stdin.take();

        let (status_res, stdout_res, stderr_res, stdin_write_result) = thread::scope(|scope| {
            let stdout_reader = scope.spawn(move || read_pipe_bounded(stdout, max_stdout_bytes));
            let stderr_reader =
                scope.spawn(move || read_pipe_bounded(stderr, MAX_GIT_STDERR_BYTES));
            let stdin_writer = match (stdin, child_stdin) {
                (Some(input), Some(mut pipe)) => Some(scope.spawn(move || {
                    let write_res = pipe.write_all(input);
                    drop(pipe);
                    write_res
                })),
                _ => None,
            };

            let waited = child.wait_timeout(timeout);
            let timed_out = matches!(waited, Ok(None));
            if timed_out {
                #[cfg(windows)]
                let _ = process_tree_job.terminate();
                terminate_std_child_group(&mut child);
                #[cfg(not(windows))]
                let _ = process_tree_job.terminate();
            }

            let stdout_res = stdout_reader
                .join()
                .map_err(|_| GitCliError::CommandFailed("git stdout reader panicked".to_string()));
            let stderr_res = stderr_reader
                .join()
                .map_err(|_| GitCliError::CommandFailed("git stderr reader panicked".to_string()));
            let stdin_res = stdin_writer.map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err(std::io::Error::other("git stdin writer panicked")))
            });

            (waited, stdout_res, stderr_res, stdin_res)
        });

        process_tree_job.close();

        let status = match status_res.map_err(|e| GitCliError::CommandFailed(e.to_string()))? {
            Some(status) => status,
            None => return Err(GitCliError::TimedOut(timeout.as_secs())),
        };

        let (stdout_bytes, stdout_truncated) =
            stdout_res?.map_err(|e| GitCliError::CommandFailed(e.to_string()))?;
        let (stderr_bytes, _stderr_truncated) =
            stderr_res?.map_err(|e| GitCliError::CommandFailed(e.to_string()))?;

        if !status.success() {
            return Err(GitCliError::CommandFailed(Self::format_command_output(
                &stdout_bytes,
                &stderr_bytes,
            )));
        }
        if stdout_truncated {
            return Err(GitCliError::CommandFailed(format!(
                "git stdout exceeded {max_stdout_bytes} byte limit"
            )));
        }
        if let Some(Err(e)) = stdin_write_result {
            return Err(GitCliError::CommandFailed(format!(
                "failed to write to git stdin: {e}"
            )));
        }
        Ok(stdout_bytes)
    }

    pub fn git<I, S>(&self, repo_path: &Path, args: I) -> Result<String, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let out = self.git_impl(repo_path, args, None, None)?;
        Ok(String::from_utf8_lossy(&out).to_string())
    }

    pub(super) fn git_with_env<I, S>(
        &self,
        repo_path: &Path,
        args: I,
        envs: &[(OsString, OsString)],
    ) -> Result<String, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let out = self.git_impl(repo_path, args, Some(envs), None)?;
        Ok(String::from_utf8_lossy(&out).to_string())
    }

    pub(super) fn git_with_stdin<I, S>(
        &self,
        repo_path: &Path,
        args: I,
        envs: Option<&[(OsString, OsString)]>,
        stdin: &[u8],
    ) -> Result<String, GitCliError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let out = self.git_impl(repo_path, args, envs, Some(stdin))?;
        Ok(String::from_utf8_lossy(&out).to_string())
    }

    pub(super) fn format_command_output(stdout: &[u8], stderr: &[u8]) -> String {
        let stderr = String::from_utf8_lossy(stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(stdout).trim().to_string();
        match (stdout.is_empty(), stderr.is_empty()) {
            (true, true) => "Command failed with no output".to_string(),
            (false, false) => format!("--- stderr\n{stderr}\n--- stdout\n{stdout}"),
            (false, true) => format!("--- stdout\n{stdout}"),
            (true, false) => format!("--- stderr\n{stderr}"),
        }
    }

    pub(super) fn apply_default_excludes<I, S>(args: I) -> Vec<OsString>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Self::apply_pathspec_filter(args, None)
    }

    pub(crate) fn apply_pathspec_filter<I, S>(
        args: I,
        pathspecs: Option<&Vec<String>>,
    ) -> Vec<OsString>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let filters = Self::build_pathspec_filter(pathspecs);
        let mut args = args
            .into_iter()
            .map(|s| s.as_ref().to_os_string())
            .collect::<Vec<_>>();
        if !filters.is_empty() {
            args.push("--".into());
            args.extend(filters);
        }
        args
    }

    pub(super) fn build_pathspec_filter(pathspecs: Option<&Vec<String>>) -> Vec<OsString> {
        let mut filters = Vec::new();
        filters.extend(Self::get_default_pathspec_excludes());
        if let Some(pathspecs) = pathspecs {
            for p in pathspecs {
                if p.trim().is_empty() {
                    continue;
                }
                if p.starts_with(":(") {
                    filters.push(OsString::from(p));
                } else {
                    filters.push(OsString::from(format!(":(literal){p}")));
                }
            }
        }
        filters
    }

    pub(super) fn get_default_pathspec_excludes() -> Vec<OsString> {
        ALWAYS_SKIP_DIRS
            .iter()
            .map(|d| OsString::from(format!(":(glob,exclude)**/{d}/")))
            .collect()
    }
}

pub(super) fn parse_raw_and_numstat_z(output: &[u8]) -> Vec<utils::diff::Diff> {
    struct RawEntry {
        change: ChangeType,
        mode_changed: bool,
        path: String,
        old_path: Option<String>,
    }

    let mut raw_entries: Vec<RawEntry> = Vec::new();
    let mut numstat_entries: Vec<(String, Option<usize>, Option<usize>)> = Vec::new();
    let mut parts = output.split(|b| *b == 0);

    while let Some(token) = parts.next() {
        if token.is_empty() {
            continue;
        }
        if let Some(raw_header) = token.strip_prefix(b":") {
            let header = String::from_utf8_lossy(raw_header);
            let mut fields = header.split_whitespace();
            let old_mode = fields.next().unwrap_or_default();
            let new_mode = fields.next().unwrap_or_default();
            let _old_sha = fields.next();
            let _new_sha = fields.next();
            let status = fields.next().unwrap_or("?");
            let change = match status.chars().next().unwrap_or('?') {
                'A' => ChangeType::Added,
                'M' => ChangeType::Modified,
                'D' => ChangeType::Deleted,
                'R' => ChangeType::Renamed,
                'C' => ChangeType::Copied,
                'T' => ChangeType::TypeChanged,
                'U' => ChangeType::Unmerged,
                other => ChangeType::Unknown(other.to_string()),
            };
            let mode_changed = old_mode != new_mode;
            match change {
                ChangeType::Renamed | ChangeType::Copied => {
                    let Some(old_bytes) = parts.next() else {
                        break;
                    };
                    let Some(new_bytes) = parts.next() else {
                        break;
                    };
                    raw_entries.push(RawEntry {
                        change,
                        mode_changed,
                        path: String::from_utf8_lossy(new_bytes).into_owned(),
                        old_path: Some(String::from_utf8_lossy(old_bytes).into_owned()),
                    });
                }
                _ => {
                    let Some(path_bytes) = parts.next() else {
                        break;
                    };
                    raw_entries.push(RawEntry {
                        change,
                        mode_changed,
                        path: String::from_utf8_lossy(path_bytes).into_owned(),
                        old_path: None,
                    });
                }
            }
        } else {
            let line = String::from_utf8_lossy(token);
            let mut fields = line.splitn(3, '\t');
            let Some(adds_s) = fields.next() else {
                continue;
            };
            let Some(dels_s) = fields.next() else {
                continue;
            };
            let Some(path_part) = fields.next() else {
                continue;
            };
            let additions = adds_s.parse::<usize>().ok();
            let deletions = dels_s.parse::<usize>().ok();
            let path = if path_part.is_empty() {
                // Rename/copy in `-z --numstat`: `\0<old_path>\0<new_path>\0`.
                let Some(_old_bytes) = parts.next() else {
                    break;
                };
                let Some(new_bytes) = parts.next() else {
                    break;
                };
                String::from_utf8_lossy(new_bytes).into_owned()
            } else {
                path_part.to_string()
            };
            numstat_entries.push((path, additions, deletions));
        }
    }

    let aligned = raw_entries.len() == numstat_entries.len();
    let fallback_map: std::collections::HashMap<&str, (Option<usize>, Option<usize>)> = if aligned {
        std::collections::HashMap::new()
    } else {
        numstat_entries
            .iter()
            .map(|(p, a, d)| (p.as_str(), (*a, *d)))
            .collect()
    };

    raw_entries
        .into_iter()
        .enumerate()
        .map(|(idx, entry)| {
            let (additions, deletions) = if aligned {
                (numstat_entries[idx].1, numstat_entries[idx].2)
            } else {
                fallback_map
                    .get(entry.path.as_str())
                    .copied()
                    .unwrap_or((None, None))
            };

            let mut change = match entry.change {
                ChangeType::Added => utils::diff::DiffChangeKind::Added,
                ChangeType::Deleted => utils::diff::DiffChangeKind::Deleted,
                ChangeType::Modified => utils::diff::DiffChangeKind::Modified,
                ChangeType::Renamed => utils::diff::DiffChangeKind::Renamed,
                ChangeType::Copied => utils::diff::DiffChangeKind::Copied,
                ChangeType::TypeChanged | ChangeType::Unmerged | ChangeType::Unknown(_) => {
                    utils::diff::DiffChangeKind::Modified
                }
            };

            if matches!(entry.change, ChangeType::Modified)
                && entry.mode_changed
                && additions == Some(0)
                && deletions == Some(0)
            {
                change = utils::diff::DiffChangeKind::PermissionChange;
            }

            let (old_path, new_path) = match entry.change {
                ChangeType::Added => (None, Some(entry.path)),
                ChangeType::Deleted => (Some(entry.old_path.unwrap_or(entry.path)), None),
                ChangeType::Modified | ChangeType::TypeChanged | ChangeType::Unmerged => (
                    Some(entry.old_path.unwrap_or_else(|| entry.path.clone())),
                    Some(entry.path),
                ),
                ChangeType::Renamed | ChangeType::Copied | ChangeType::Unknown(_) => {
                    (entry.old_path, Some(entry.path))
                }
            };

            utils::diff::Diff {
                change,
                old_path,
                new_path,
                old_content: None,
                new_content: None,
                content_omitted: true,
                additions,
                deletions,
                repo_id: None,
            }
        })
        .collect()
}

fn count_untracked_file_lines(abs_path: &Path) -> (Option<usize>, Option<usize>) {
    let Ok(meta) = std::fs::metadata(abs_path) else {
        return (None, None);
    };
    if !meta.is_file() || meta.len() > crate::diff_ops::MAX_INLINE_DIFF_BYTES as u64 {
        return (None, None);
    }
    let Ok(mut file) = std::fs::File::open(abs_path) else {
        return (None, None);
    };
    let mut buf = [0u8; 8192];
    let mut total_read = 0usize;
    let mut newlines = 0usize;
    let mut last_byte: Option<u8> = None;
    loop {
        let Ok(n) = std::io::Read::read(&mut file, &mut buf) else {
            return (None, None);
        };
        if n == 0 {
            break;
        }
        total_read = total_read.saturating_add(n);
        if total_read > crate::diff_ops::MAX_INLINE_DIFF_BYTES {
            return (None, None);
        }
        let slice = &buf[..n];
        if slice.contains(&0) {
            return (None, None);
        }
        newlines += slice.iter().filter(|&&b| b == b'\n').count();
        last_byte = Some(slice[n - 1]);
    }
    let lines = match last_byte {
        None => 0,
        Some(b'\n') => newlines,
        Some(_) => newlines + 1,
    };
    (Some(lines), Some(0))
}

pub(super) fn resolve_git_path(worktree_path: &Path, raw: &str) -> PathBuf {
    let trimmed = Path::new(raw.trim());
    if trimmed.is_absolute() {
        trimmed.to_path_buf()
    } else {
        worktree_path.join(trimmed)
    }
}

pub(super) fn authenticated_https_url(clone_url: &str, token: Option<&str>) -> String {
    let Some(token) = token.map(str::trim).filter(|value| !value.is_empty()) else {
        return clone_url.to_string();
    };
    let Some(rest) = clone_url.strip_prefix("https://") else {
        return clone_url.to_string();
    };
    if rest.contains('@') {
        return clone_url.to_string();
    }
    format!("https://x-access-token:{token}@{rest}")
}
