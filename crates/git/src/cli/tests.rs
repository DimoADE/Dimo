use std::{fs, time::Instant};

use super::*;

fn os(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

fn init_temp_repo() -> tempfile::TempDir {
    let td = tempfile::TempDir::new().unwrap();
    let git = GitCli::new();
    git.git(td.path(), ["init"]).unwrap();
    git.git(td.path(), ["config", "user.email", "test@example.com"])
        .unwrap();
    git.git(td.path(), ["config", "user.name", "Test"]).unwrap();
    fs::write(td.path().join("README"), "seed\n").unwrap();
    git.git(td.path(), ["add", "README"]).unwrap();
    git.git(td.path(), ["commit", "-m", "seed"]).unwrap();
    td
}

#[test]
fn https_clone_url_embeds_a_token() {
    assert_eq!(
        authenticated_https_url("https://github.com/org/repo.git", Some(" secret ")),
        "https://x-access-token:secret@github.com/org/repo.git"
    );
    assert_eq!(
        authenticated_https_url("https://user@github.com/org/repo.git", Some("secret")),
        "https://user@github.com/org/repo.git"
    );
    assert_eq!(
        authenticated_https_url("git@github.com:org/repo.git", Some("secret")),
        "git@github.com:org/repo.git"
    );
}

#[test]
fn worktree_add_uses_a_checkout_timeout() {
    assert_eq!(
        timeout_for_git_args(&os(&["worktree", "add", "-b", "vx/1", "/tmp/wt", "HEAD"])),
        GitCli::CHECKOUT_TIMEOUT
    );
    assert_eq!(
        timeout_for_git_args(&os(&["worktree", "list", "--porcelain"])),
        GitCli::DEFAULT_COMMAND_TIMEOUT
    );
    assert_eq!(
        timeout_for_git_args(&os(&["rev-parse", "--verify", "HEAD"])),
        GitCli::DEFAULT_COMMAND_TIMEOUT
    );
    assert_eq!(
        timeout_for_git_args(&os(&[
            "clone",
            "--",
            "https://example.com/repo.git",
            "dest"
        ])),
        GitCli::CLONE_TIMEOUT
    );
}

#[test]
fn worktree_add_timeout_is_not_retried() {
    assert!(worktree_add_error_is_fatal_without_retry(
        &GitCliError::TimedOut(60)
    ));
    assert!(!worktree_add_error_is_fatal_without_retry(
        &GitCliError::CommandFailed("fatal: could not create worktree".into())
    ));
}

#[test]
fn large_git_stdout_does_not_deadlock() {
    let repo = init_temp_repo();
    let blob = vec![b'x'; 256 * 1024];
    fs::write(repo.path().join("big.bin"), &blob).unwrap();
    let git = GitCli::new();
    git.git(repo.path(), ["add", "big.bin"]).unwrap();
    git.git(repo.path(), ["commit", "-m", "big"]).unwrap();

    let started = Instant::now();
    let out = git.git(repo.path(), ["show", "HEAD:big.bin"]).unwrap();
    assert_eq!(out.as_bytes(), blob.as_slice());
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "git show of a 256KiB blob should not wait for the 60s command timeout"
    );
}

#[test]
fn inherited_git_dir_does_not_override_minus_c() {
    const CHILD_ENV: &str = "DIMO_TEST_INHERITED_GIT_DIR_CHILD";
    if std::env::var_os(CHILD_ENV).is_none() {
        // The environment is process-wide, so setting GIT_DIR here would redirect
        // the git commands of tests running in parallel. Use a child process.
        let repo_a = init_temp_repo();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "cli::tests::inherited_git_dir_does_not_override_minus_c",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .env("GIT_DIR", repo_a.path().join(".git"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "child test failed: {stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    assert!(std::env::var_os("GIT_DIR").is_some());
    let repo_b = init_temp_repo();
    fs::write(repo_b.path().join("from-b"), "b\n").unwrap();
    let git = GitCli::new();
    git.git(repo_b.path(), ["add", "from-b"]).unwrap();
    git.git(repo_b.path(), ["commit", "-m", "b"]).unwrap();

    let entries = git
        .list_worktrees(repo_b.path())
        .expect("list worktrees of repo B");
    let repo_b_canon =
        fs::canonicalize(repo_b.path()).unwrap_or_else(|_| repo_b.path().to_path_buf());
    assert!(
        entries.iter().any(|entry| {
            let path = PathBuf::from(&entry.path);
            fs::canonicalize(&path).unwrap_or(path) == repo_b_canon
        }),
        "GIT_DIR pointed at repo A, but -C must still list repo B; got {entries:?}"
    );
}

#[test]
fn worktree_add_supports_long_filenames() {
    let repo = init_temp_repo();
    let git = GitCli::new();
    let nested_dir = repo.path().join("dist").join("assets");
    fs::create_dir_all(&nested_dir).unwrap();
    let long_name = format!(
        "_virtual_mf___mfe_internal__dimo_computer_use__mf_owner__57630545953823__loadShare__react_mf_1_jsx_mf_2_runtime__loadShare__{}.js",
        "x".repeat(80)
    );
    let relative_path = format!("dist/assets/{long_name}");
    fs::write(
        nested_dir.join(&long_name),
        "export default 1;
",
    )
    .unwrap();
    git.git(repo.path(), ["add", &relative_path]).unwrap();
    git.git(repo.path(), ["commit", "-m", "long filename"])
        .unwrap();

    let wt_parent = tempfile::TempDir::new().unwrap();
    let wt_path = wt_parent
        .path()
        .join("worktrees")
        .join("f103-member-session-2")
        .join("dimo-plugin-computer-use");
    fs::create_dir_all(wt_path.parent().unwrap()).unwrap();

    git.worktree_add_from_ref(
        repo.path(),
        &wt_path,
        "member/c6820fd2-93aa-5a16-a2b6-aef5e8c1814a/2380a641-c09a-5c99-9216-e25b2e256ce5",
        "HEAD",
    )
    .expect("worktree_add_from_ref should succeed with long paths");
    assert!(
        wt_path
            .join("dist")
            .join("assets")
            .join(&long_name)
            .is_file()
    );
}

#[test]
fn cli_helpers_reject_flag_injection_and_unsafe_transports() {
    let repo = init_temp_repo();
    let git = GitCli::new();

    assert!(
        git.add_remote(
            repo.path(),
            "--upload-pack=evil",
            "https://example.com/r.git"
        )
        .is_err()
    );
    assert!(
        git.add_remote(repo.path(), "origin", "ext::sh -c evil")
            .is_err()
    );
    assert!(
        git.add_remote(repo.path(), "origin", "--upload-pack=evil")
            .is_err()
    );
    assert!(git.checkout_branch(repo.path(), "--orphan=evil").is_err());
    assert!(git.delete_branch(repo.path(), "--force").is_err());
    assert!(git.reset_to(repo.path(), "HEAD", "hard --merge").is_err());
    assert!(git.cherry_pick(repo.path(), "--strategy=evil").is_err());

    git.add_remote(repo.path(), "origin", "https://example.com/repo.git")
        .expect("valid remote should be added");
    assert_eq!(
        git.get_remote_url(repo.path(), "origin").unwrap(),
        "https://example.com/repo.git"
    );
    git.set_remote_url(repo.path(), "origin", "https://example.com/next.git")
        .expect("valid remote url update");
    assert_eq!(
        git.get_remote_url(repo.path(), "origin").unwrap(),
        "https://example.com/next.git"
    );
    git.remove_remote(repo.path(), "origin")
        .expect("valid remote removal");
}

#[test]
fn is_rebase_in_progress_resolves_relative_git_path_against_worktree() {
    let repo = init_temp_repo();
    let git = GitCli::new();
    assert!(
        !git.is_rebase_in_progress(repo.path()).unwrap(),
        "fresh repo should not report rebase in progress"
    );

    let rebase_merge = repo.path().join(".git").join("rebase-merge");
    fs::create_dir_all(&rebase_merge).unwrap();
    assert!(
        git.is_rebase_in_progress(repo.path()).unwrap(),
        "relative .git/rebase-merge must be resolved against worktree_path, not process CWD"
    );
    fs::remove_dir_all(&rebase_merge).unwrap();

    let rebase_apply = repo.path().join(".git").join("rebase-apply");
    fs::create_dir_all(&rebase_apply).unwrap();
    assert!(
        git.is_rebase_in_progress(repo.path()).unwrap(),
        "relative .git/rebase-apply must be resolved against worktree_path, not process CWD"
    );
    fs::remove_dir_all(&rebase_apply).unwrap();

    let abs = repo.path().join(".git").join("rebase-merge");
    assert_eq!(
        resolve_git_path(repo.path(), ".git/rebase-merge\n"),
        repo.path().join(".git/rebase-merge")
    );
    assert_eq!(resolve_git_path(repo.path(), &abs.to_string_lossy()), abs);
}

#[test]
fn worktree_add_create_branch_succeeds_and_preserves_existing_branch_on_failure() {
    let repo = init_temp_repo();
    let git = GitCli::new();

    let wt_parent = tempfile::TempDir::new().unwrap();
    let wt_new = wt_parent.path().join("wt-new");
    git.worktree_add(repo.path(), &wt_new, "feature/new-branch", true)
        .expect("worktree_add(create_branch = true) should create new branch from HEAD");
    assert!(wt_new.join("README").is_file());
    assert!(
        git.local_branch_exists(repo.path(), "feature/new-branch")
            .unwrap()
    );

    // Attempting to create a worktree with create_branch=true for an already-existing
    // branch must fail AND must NOT delete the pre-existing branch.
    git.git(repo.path(), ["branch", "existing-keep"]).unwrap();
    let existing_oid_before = git.resolve_commit(repo.path(), "existing-keep").unwrap();
    let wt_dup = wt_parent.path().join("wt-dup");
    assert!(
        git.worktree_add(repo.path(), &wt_dup, "existing-keep", true)
            .is_err(),
        "worktree_add(create_branch = true) must fail when branch already exists"
    );
    assert!(
        git.local_branch_exists(repo.path(), "existing-keep")
            .unwrap(),
        "failed worktree_add must never delete a pre-existing branch"
    );
    assert_eq!(
        git.resolve_commit(repo.path(), "existing-keep").unwrap(),
        existing_oid_before
    );

    // worktree_add_from_ref must also never delete a pre-existing branch on failure.
    let wt_dup_ref = wt_parent.path().join("wt-dup-ref");
    assert!(
        git.worktree_add_from_ref(repo.path(), &wt_dup_ref, "existing-keep", "HEAD")
            .is_err()
    );
    assert!(
        git.local_branch_exists(repo.path(), "existing-keep")
            .unwrap(),
        "failed worktree_add_from_ref must never delete a pre-existing branch"
    );
}

#[test]
fn eight_concurrent_git_mutations_produce_zero_index_lock_failures() {
    let repo = init_temp_repo();
    let repo_path = repo.path().to_path_buf();

    // Pre-create 8 distinct files to stage concurrently on the same repository.
    for i in 0..8 {
        fs::write(
            repo_path.join(format!("worker_{i}.txt")),
            format!("content {i}\n"),
        )
        .expect("write worker file");
    }

    let results: Vec<Result<(), GitCliError>> = thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let path = repo_path.clone();
                scope.spawn(move || {
                    let cli = GitCli::new();
                    let file = format!("worker_{i}.txt");
                    cli.stage_file(&path, &file)?;
                    cli.create_branch_at(&path, &format!("concurrent/branch-{i}"), "HEAD")?;
                    Ok(())
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("worker thread"))
            .collect()
    });

    for (i, res) in results.into_iter().enumerate() {
        assert!(
            res.is_ok(),
            "concurrent worker {i} failed with error (possible index.lock race): {res:?}"
        );
    }

    let cli = GitCli::new();
    cli.commit(&repo_path, "all 8 staged files")
        .expect("commit after concurrent staging");
}

#[test]
fn transient_external_index_lock_is_retried_and_succeeds() {
    let repo = init_temp_repo();
    let repo_path = repo.path().to_path_buf();
    fs::write(repo_path.join("retry_me.txt"), "hello\n").expect("write file");

    // Simulate an external git process holding `.git/index.lock` briefly (~120ms).
    let lock_path = repo_path.join(".git").join("index.lock");
    fs::write(&lock_path, b"external lock").expect("create index.lock");
    let lock_to_release = lock_path.clone();
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        let _ = fs::remove_file(lock_to_release);
    });

    let cli = GitCli::new();
    cli.stage_file(&repo_path, "retry_me.txt")
        .expect("stage_file should retry transient index.lock and succeed");
    releaser.join().expect("releaser joined");
}

#[test]
fn large_concurrent_stdin_and_stdout_does_not_deadlock_and_respects_output_cap() {
    let repo = init_temp_repo();
    let cli = GitCli::new();

    // Feed >128 KiB to stdin (`hash-object --stdin` without `-w` — zero object pollution!).
    let payload = vec![b'a'; 256 * 1024];
    let started = Instant::now();
    let oid = cli
        .git_with_stdin(repo.path(), ["hash-object", "--stdin"], None, &payload)
        .expect("hash-object --stdin on 256KiB payload");
    assert_eq!(oid.trim().len(), 40);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "256KiB stdin must not deadlock"
    );

    // Verify bounded output enforcement rejects output exceeding limit cleanly without hanging.
    let blob = vec![b'z'; 64 * 1024];
    fs::write(repo.path().join("capped.bin"), &blob).expect("write capped.bin");
    cli.git(repo.path(), ["add", "capped.bin"]).expect("add");
    cli.git(repo.path(), ["commit", "-m", "capped"])
        .expect("commit");
    let args = os(&["show", "HEAD:capped.bin"]);
    let err = cli
        .run_git_once(
            repo.path(),
            &args,
            None,
            None,
            Duration::from_secs(10),
            1024,
        )
        .expect_err("stdout exceeding 1024-byte cap must return an error");
    assert!(
        err.to_string().contains("exceeded 1024 byte limit"),
        "unexpected error: {err}"
    );
}

#[test]
fn build_pathspec_filter_prefixes_literal_for_nextjs_bracket_routes() {
    let repo = init_temp_repo();
    let cli = GitCli::new();
    let route_dir = repo.path().join("app").join("users").join("[id]");
    fs::create_dir_all(&route_dir).expect("mkdir route dir");
    fs::write(
        route_dir.join("page.tsx"),
        "export default function Page() { return null; }\n",
    )
    .expect("write page.tsx");

    let rel = "app/users/[id]/page.tsx".to_string();
    let filters = GitCli::build_pathspec_filter(Some(&vec![rel.clone()]));
    assert!(
        filters
            .iter()
            .any(|f| f == &OsString::from(":(literal)app/users/[id]/page.tsx")),
        "expected :(literal) prefix for bracket route pathspec: {filters:?}"
    );

    let args = GitCli::apply_pathspec_filter(
        ["ls-files", "--others", "--exclude-standard"],
        Some(&vec![rel]),
    );
    let out = cli.git(repo.path(), args).expect("git ls-files");
    assert_eq!(out.trim(), "app/users/[id]/page.tsx");
}
