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

    /// Get the list of files changed in a commit with numstat.
    pub fn show_commit_files(
        &self,
        worktree_path: &Path,
        sha: &str,
    ) -> Result<Vec<(String, String, u32, u32)>, GitCliError> {
        let sha = crate::validation::validate_ref_or_sha(sha, "commit")?;
        // --diff-filter to get status, --numstat for additions/deletions
        let name_status = self.git(
            worktree_path,
            [
                "diff-tree",
                "--no-commit-id",
                "-r",
                "--name-status",
                sha,
                "--",
            ],
        )?;
        let numstat = self.git(
            worktree_path,
            ["diff-tree", "--no-commit-id", "-r", "--numstat", sha, "--"],
        )?;

        let mut stat_map: std::collections::HashMap<String, (u32, u32)> =
            std::collections::HashMap::new();
        for line in numstat.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 {
                let adds = parts[0].parse::<u32>().unwrap_or(0);
                let dels = parts[1].parse::<u32>().unwrap_or(0);
                stat_map.insert(parts[2].to_string(), (adds, dels));
            }
        }

        let mut result = Vec::new();
        for line in name_status.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.splitn(2, '\t').collect();
            if parts.len() < 2 {
                continue;
            }
            let status = parts[0].to_string();
            let path = parts[1].to_string();
            let (adds, dels) = stat_map.get(&path).copied().unwrap_or((0, 0));
            result.push((path, status, adds, dels));
        }
        Ok(result)
    }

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

