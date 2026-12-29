use db::models::project_link::LinkedDirectoryAccessMode;

use super::*;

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
    assert!(
        rendered
            .starts_with("<linked_projects>\nCurrent workspace: /workspace/main-app (folder)\n")
    );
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
    let context =
        format_linked_projects_context("/ws/frontend", true, std::slice::from_ref(&entry))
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
fn worktree_isolation_blocks_git_project_links_projects_isolated_siblings_and_keeps_non_git_refs() {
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
        &primary_checkout_b,
        "Team B Primary",
        true,
        true,
        SessionDirectorySource::ProjectLink,
    );
    linked_member_by_project_id.target_project_id = Some(sibling_project_id);
    let linked_member_by_path = sample_view(
        &primary_checkout_a,
        "Team A Primary",
        false,
        true,
        SessionDirectorySource::ProjectLink,
    );
    let mut linked_unjoined_git = sample_view(
        &unjoined_git_repo,
        "Unjoined Service",
        true,
        true,
        SessionDirectorySource::ProjectLink,
    );
    linked_unjoined_git.target_project_id = Some(unjoined_project_id);
    let linked_unjoined_dotgit = sample_view(
        &unjoined_git_by_dotgit,
        "Unjoined DotGit",
        false,
        true,
        SessionDirectorySource::ProjectLink,
    );
    let linked_docs = sample_view(
        &non_git_docs,
        "Design Docs",
        false,
        true,
        SessionDirectorySource::ProjectLink,
    );
    let override_ref = sample_view(
        &session_override_dir,
        "Scratch Ref",
        false,
        true,
        SessionDirectorySource::SessionOverride,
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
    let rendered =
        format_linked_projects_context(&wt_primary.to_string_lossy(), true, &prompt_entries)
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
        vec![
            wt_sibling.clone(),
            primary_checkout_a.clone(),
            primary_checkout_b.clone(),
        ],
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
    let members = vec![sample_member(
        "a",
        "A",
        &primary_a,
        Some("a"),
        Some(pid),
        true,
    )];
    let linked = vec![
        sample_view(
            &git_link,
            "Other Git",
            true,
            true,
            SessionDirectorySource::ProjectLink,
        ),
        sample_view(
            &docs,
            "Docs",
            false,
            true,
            SessionDirectorySource::ProjectLink,
        ),
        sample_view(
            &primary_a,
            "Primary Override",
            true,
            true,
            SessionDirectorySource::SessionOverride,
        ),
        sample_view(
            &ext_override,
            "Ext Override",
            false,
            true,
            SessionDirectorySource::SessionOverride,
        ),
    ];
    let strict = WorktreeIsolationContext {
        workspace: &ws,
        container_ref: None,
        members: &members,
        allow_primary_checkout_access: false,
    };
    let (strict_roots, _) =
        expand_dual_sandbox_roots_with_worktree_isolation("", vec![], &linked, Some(&strict));
    let keys: HashSet<String> = strict_roots
        .iter()
        .map(|p| path_dedup_key(&p.to_string_lossy()))
        .collect();
    assert!(!keys.contains(&path_dedup_key(&git_link.to_string_lossy())));
    assert!(!keys.contains(&path_dedup_key(&primary_a.to_string_lossy())));
    assert!(keys.contains(&path_dedup_key(&docs.to_string_lossy())));
    assert!(keys.contains(&path_dedup_key(&ext_override.to_string_lossy())));

    let relaxed = WorktreeIsolationContext {
        allow_primary_checkout_access: true,
        ..strict
    };
    let (relaxed_roots, _) =
        expand_dual_sandbox_roots_with_worktree_isolation("", vec![], &linked, Some(&relaxed));
    let rkeys: HashSet<String> = relaxed_roots
        .iter()
        .map(|p| path_dedup_key(&p.to_string_lossy()))
        .collect();
    assert!(rkeys.contains(&path_dedup_key(&primary_a.to_string_lossy())));
    assert!(rkeys.contains(&path_dedup_key(&git_link.to_string_lossy())));
}
