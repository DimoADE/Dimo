use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use super::crud::place_skill;
use super::{
    crud::{
        list_skills_in_dir, parse_frontmatter_description, remove_if_exists, skill_group,
        symlink_dir,
    },
    hosting::{
        LEGACY_MULTI_AGENT_SKILL_ID, merge_hosting_destination, owned_plugin_projection,
        physical_path_key, project_plugin_skills_with_layout,
        remove_plugin_skill_projections_with_layout,
        sync_builtin_workflow_pulse_skills_with_layout, sync_host_multi_agent_skill_with_layout,
    },
    market::{
        order_snapshot_for_view, parse_popular_skills, parse_skill_description,
        parse_skill_markdown_from_html,
    },
    paths::{
        SkillHostingLayout, agent_primary_skill_dir, allows_markdown_file, parse_agent_keys,
        resolved_skill_dirs, skill_dirs, validate_skill_id,
    },
    types::{ALL_AGENTS, SkillDir},
    *,
};
use crate::AgentKind;

#[test]
fn skills_surface_is_registry_wide() {
    let surfaces = ALL_AGENTS
        .into_iter()
        .map(skills_surface)
        .collect::<Vec<_>>();

    assert_eq!(surfaces.len(), ALL_AGENTS.len());
    assert!(surfaces.iter().any(|surface| {
        surface.agent_type == AgentKind::Codex && surface.strategy == AgentSkillsStrategy::Directory
    }));
}

#[test]
fn validates_skill_ids() {
    assert_eq!(validate_skill_id("  my-skill ").unwrap(), "my-skill");
    assert!(validate_skill_id("").is_err());
    assert!(validate_skill_id(".hidden").is_err());
    assert!(validate_skill_id("a/b").is_err());
    assert!(validate_skill_id("a b").is_err());
}

#[tokio::test]
async fn lists_nested_skill_bundles() {
    let temp = tempfile::tempdir().unwrap();
    let nested = temp.path().join("pack").join("nested-skill");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(
        nested.join("SKILL.md"),
        "---\ndescription: Nested skill\n---\nbody\n",
    )
    .unwrap();
    std::fs::write(temp.path().join("flat.md"), "---\ndescription: Flat\n---\n").unwrap();

    let dir = SkillDir {
        scope: AgentSkillScope::Global,
        path: temp.path().to_path_buf(),
        read_only: false,
    };
    let items = list_skills_in_dir(&dir, true).await;
    let mut ids: Vec<_> = items.into_iter().map(|item| item.id).collect();
    ids.sort();
    assert_eq!(ids, vec!["flat".to_string(), "nested-skill".to_string()]);
}

#[test]
fn parses_frontmatter_description() {
    let content = "---\nname: x\nshort-description: hello world\n---\nbody";
    assert_eq!(
        parse_frontmatter_description(content).as_deref(),
        Some("hello world")
    );
    let fallback = "---\ndescription: \"fallback\"\n---\nbody";
    assert_eq!(
        parse_frontmatter_description(fallback).as_deref(),
        Some("fallback")
    );
    assert_eq!(parse_frontmatter_description("no frontmatter"), None);
}

#[test]
fn codex_and_pi_support_markdown_file_skills() {
    assert!(allows_markdown_file(AgentKind::Codex));
    assert!(allows_markdown_file(AgentKind::Pi));
    assert!(!allows_markdown_file(AgentKind::ClaudeCode));
}

#[test]
fn groups_skills_by_prefix() {
    assert_eq!(skill_group("minimax-search"), "minimax");
    assert_eq!(skill_group("minimax-tts"), "minimax");
    assert_eq!(skill_group("standalone"), "standalone");
    assert_eq!(skill_group("-leading"), "-leading");
}

#[test]
fn parses_popular_skills_from_homepage_payload() {
    let html = r#"x[{\"source\":\"vercel-labs/skills\",\"skillId\":\"find-skills\",\"name\":\"find-skills\",\"installs\":2002939,\"weeklyInstalls\":[10,20,30,40,50,60,70,80],\"isOfficial\":true},{\"source\":\"a/b\",\"skillId\":\"low\",\"name\":\"Low\",\"installs\":5}]y"#;
    let items = parse_popular_skills(html, 50);
    assert_eq!(items.len(), 2);
    // Sorted by installs descending.
    assert_eq!(items[0].skill_id, "find-skills");
    assert_eq!(items[0].id, "vercel-labs/skills/find-skills");
    assert_eq!(items[0].installs, Some(2002939));
    assert!(items[0].is_official);
    assert_eq!(
        items[0].weekly_installs,
        vec![10, 20, 30, 40, 50, 60, 70, 80]
    );
    assert_eq!(items[1].skill_id, "low");
    assert!(!items[1].is_official);
    assert_eq!(items[1].weekly_installs.len(), 8);
}

#[test]
fn builtin_leaderboard_snapshot_supports_all_time_trending_and_hot_views() {
    let all_time = order_snapshot_for_view(Some("all-time"), 20);
    assert_eq!(all_time.len(), 20);
    assert_eq!(all_time[0].skill_id, "find-skills");
    assert!(all_time.iter().all(|item| item.weekly_installs.len() == 8));

    let trending = order_snapshot_for_view(Some("trending"), 20);
    assert_eq!(trending.len(), 20);
    assert!(
        trending[0].weekly_installs.last().copied().unwrap_or(0)
            >= trending[1].weekly_installs.last().copied().unwrap_or(0)
    );

    let hot = order_snapshot_for_view(Some("hot"), 20);
    assert_eq!(hot.len(), 20);
}

#[test]
fn parses_skill_markdown_from_embedded_rsc_preview_and_rest_html() {
    let html = r#"<script>self.__next_f.push([1,"{\"previewHtml\":\"<h1>Find Skills</h1><p>Discover and install <code>SKILL.md</code> packages.</p>\",\"restHtml\":\"<h2>Usage</h2><pre><code>npx skills add vercel-labs/skills --skill find-skills</code></pre>\"}"])</script>"#;
    let md = parse_skill_markdown_from_html(
        html,
        "find-skills",
        "vercel-labs/skills",
        Some("Fallback description"),
    )
    .expect("extracted markdown");
    assert!(md.contains("# Find Skills"), "md: {md}");
    assert!(md.contains("`SKILL.md`"), "md: {md}");
    assert!(md.contains("## Usage"), "md: {md}");
    assert!(
        md.contains("npx skills add vercel-labs/skills --skill find-skills"),
        "md: {md}"
    );
}

#[test]
fn parses_skill_description_skipping_site_boilerplate() {
    let html = r#"<script>{"name":"x","description":"A great skill that does things.\nUse it often."}</script>
        <script>{"url":"https://www.skills.sh","description":"Discover and install skills for AI agents."}</script>"#;
    // The site boilerplate appears second; the skill description must win
    // regardless of order, so put the real one first here and confirm.
    assert_eq!(
        parse_skill_description(html).as_deref(),
        Some("A great skill that does things.\nUse it often.")
    );
    assert_eq!(
        parse_skill_description(r#"{"description":"Discover and install skills for AI agents."}"#),
        None
    );
}

#[test]
fn every_agent_has_a_primary_skill_dir() {
    for agent in ALL_AGENTS {
        assert!(
            agent_primary_skill_dir(agent).is_some(),
            "{agent:?} should resolve a primary skills dir"
        );
    }
}

#[test]
fn every_agent_has_a_writable_global_skill_dir() {
    for agent in ALL_AGENTS {
        let dirs = skill_dirs(agent, None);
        assert!(
            dirs.iter()
                .any(|d| matches!(d.scope, AgentSkillScope::Global) && !d.read_only),
            "{agent:?} should have a writable global skills dir"
        );
    }
}

#[test]
fn deepseek_project_skills_walk_up_to_the_git_root() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join(".git"), "gitdir: /tmp/fake").unwrap();
    let nested = root.path().join("crates").join("agents");
    std::fs::create_dir_all(&nested).unwrap();

    let dirs = skill_dirs(AgentKind::DeepseekHarness, Some(&nested));
    assert!(
        dirs.iter().any(|dir| {
            dir.scope == AgentSkillScope::Project
                && dir.path == root.path().join(".dsh").join("skills")
        }),
        "DeepSeek project skills must hang off the git root, not the nested cwd"
    );
}

fn plant_owned_host_skill(agent_dir: &Path, skill_id: &str) {
    let skill = agent_dir.join(skill_id);
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "stale projection").unwrap();
    std::fs::write(skill.join(".dimo-plugin-owner"), HOST_MULTI_AGENT_PLUGIN_ID).unwrap();
}

#[test]
fn host_bot_skill_is_written_only_under_dimo_home() {
    let temp = tempfile::tempdir().unwrap();
    let codex = temp.path().join("codex");
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), codex.clone())]),
    };
    plant_owned_host_skill(&codex, LEGACY_MULTI_AGENT_SKILL_ID);
    plant_owned_host_skill(&codex, HOST_MULTI_AGENT_SKILL_ID);
    let plugin_store = temp
        .path()
        .join("store/.plugins")
        .join(HOST_MULTI_AGENT_PLUGIN_ID)
        .join(LEGACY_MULTI_AGENT_SKILL_ID);
    std::fs::create_dir_all(&plugin_store).unwrap();
    std::fs::write(plugin_store.join("SKILL.md"), "stale store").unwrap();

    let dest = temp.path().join("dimo-home/skills/dimo-bot");
    sync_host_multi_agent_skill_with_layout(true, &layout, &dest).unwrap();

    assert!(dest.join("SKILL.md").is_file());
    assert!(dest.join("SPACE-RULES.md").is_file());
    assert!(dest.join("MEMORY.md").is_file());
    assert!(
        std::fs::read_to_string(dest.join("SKILL.md"))
            .unwrap()
            .contains("name: dimo-bot")
    );
    assert!(!dest.join("COLLABORATION-SPACE.md").exists());
    assert!(!dest.join("SESSION-AND-DELEGATION.md").exists());
    assert!(
        !codex.join(LEGACY_MULTI_AGENT_SKILL_ID).exists(),
        "legacy Agent CLI projections must be removed"
    );
    assert!(
        !codex.join(HOST_MULTI_AGENT_SKILL_ID).exists(),
        "dimo-bot must not be projected into Agent CLI skill dirs"
    );
    assert!(
        !temp
            .path()
            .join("store/.plugins")
            .join(HOST_MULTI_AGENT_PLUGIN_ID)
            .exists()
    );

    sync_host_multi_agent_skill_with_layout(false, &layout, &dest).unwrap();
    assert!(!dest.exists());
}

#[test]
fn dimo_bot_skill_dir_is_under_dimo_home_skills() {
    let dir = dimo_bot_skill_dir();
    assert!(dir.is_absolute());
    assert_eq!(
        dir.file_name().and_then(|name| name.to_str()),
        Some(HOST_MULTI_AGENT_SKILL_ID)
    );
    assert_eq!(
        dir.parent()
            .and_then(|parent| parent.file_name())
            .and_then(|name| name.to_str()),
        Some("skills")
    );
}

#[test]
fn plugin_projection_never_overwrites_an_unowned_same_name_skill() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([
            ("codex".to_string(), temp.path().join("codex")),
            ("claude_code".to_string(), temp.path().join("claude")),
        ]),
    };
    let source = temp.path().join("source/research");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("SKILL.md"), "plugin skill").unwrap();
    let user_skill = temp.path().join("codex/research");
    std::fs::create_dir_all(&user_skill).unwrap();
    std::fs::write(user_skill.join("SKILL.md"), "user skill").unwrap();

    let results = project_plugin_skills_with_layout(
        "dev.dimo.research",
        &[("research".to_string(), source.join("SKILL.md"))],
        &BTreeSet::from(["codex".to_string(), "claude_code".to_string()]),
        true,
        &layout,
    )
    .unwrap();

    assert_eq!(
        std::fs::read_to_string(user_skill.join("SKILL.md")).unwrap(),
        "user skill"
    );
    assert!(results.iter().any(|result| {
        result.agent_id == "codex" && result.status == PluginSkillProjectionStatus::Collision
    }));
    assert_eq!(
        std::fs::read_to_string(temp.path().join("claude/research/SKILL.md")).unwrap(),
        "plugin skill"
    );
    assert!(owned_plugin_projection(
        &temp.path().join("claude/research"),
        "dev.dimo.research"
    ));
}

#[test]
fn plugin_projection_prunes_skills_the_plugin_no_longer_contributes() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([
            ("codex".to_string(), temp.path().join("codex")),
            ("claude_code".to_string(), temp.path().join("claude")),
        ]),
    };
    let sources = temp.path().join("source");
    let skill_source = |id: &str| {
        let dir = sources.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), format!("---\nname: {id}\n---\n")).unwrap();
        (id.to_string(), dir.join("SKILL.md"))
    };
    let all = vec![skill_source("kept"), skill_source("dropped")];
    let agents = BTreeSet::from(["codex".to_string(), "claude_code".to_string()]);
    let store = temp.path().join("store/.plugins/dev.dimo.science");

    project_plugin_skills_with_layout("dev.dimo.science", &all, &agents, true, &layout).unwrap();
    assert!(temp.path().join("codex/dropped/SKILL.md").is_file());

    // A later projection contributes only `kept`, as happens when a domain
    // is switched off or a package upgrade drops a Skill.
    let results =
        project_plugin_skills_with_layout("dev.dimo.science", &all[..1], &agents, true, &layout)
            .unwrap();

    assert!(temp.path().join("codex/kept/SKILL.md").is_file());
    assert!(!temp.path().join("codex/dropped").exists());
    assert!(!temp.path().join("claude/dropped").exists());
    assert!(!store.join("dropped").exists());
    assert!(
        store.join("kept/SKILL.md").is_file(),
        "pruning one Skill must not disturb its siblings"
    );
    assert!(
        results.iter().all(|result| result.skill_id != "dropped"),
        "a pruned Skill is reconciliation, not a per-Agent projection outcome"
    );
}

#[test]
fn bundled_plugin_development_skill_projects_into_agent_dirs() {
    let source = tempfile::tempdir().unwrap();
    let skill = source.path().join("SKILL.md");
    std::fs::write(
        &skill,
        "---\nname: dimo-plugin-development\ndescription: Develop a plugin.\n---\n# Develop\n",
    )
    .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), temp.path().join("codex"))]),
    };

    let results = project_plugin_skills_with_layout(
        "dimo.plugin-development",
        &[("dimo-plugin-development".to_string(), skill)],
        &BTreeSet::from(["codex".to_string()]),
        false,
        &layout,
    )
    .unwrap();

    assert!(results.iter().any(|result| {
        result.agent_id == "codex" && result.status == PluginSkillProjectionStatus::Projected
    }));
    assert!(
        temp.path()
            .join("codex/dimo-plugin-development/SKILL.md")
            .is_file()
    );
}

#[test]
fn removing_a_plugin_deletes_only_its_owned_skill_projections() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([
            ("codex".to_string(), temp.path().join("codex")),
            ("claude_code".to_string(), temp.path().join("claude")),
        ]),
    };
    let source = temp.path().join("source/research");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("SKILL.md"), "plugin skill").unwrap();
    project_plugin_skills_with_layout(
        "dev.dimo.research",
        &[("research".to_string(), source.join("SKILL.md"))],
        &BTreeSet::from(["codex".to_string(), "claude_code".to_string()]),
        true,
        &layout,
    )
    .unwrap();
    let user_skill = temp.path().join("codex/notes");
    std::fs::create_dir_all(&user_skill).unwrap();
    std::fs::write(user_skill.join("SKILL.md"), "user skill").unwrap();

    remove_plugin_skill_projections_with_layout(
        "dev.dimo.research",
        &["research".to_owned(), "notes".to_owned()],
        &layout,
    )
    .unwrap();

    assert!(!temp.path().join("codex/research").exists());
    assert!(!temp.path().join("claude/research").exists());
    assert!(
        !temp
            .path()
            .join("store/.plugins/dev.dimo.research")
            .exists()
    );
    assert_eq!(
        std::fs::read_to_string(user_skill.join("SKILL.md")).unwrap(),
        "user skill"
    );
}

#[test]
fn custom_agent_skills_require_an_explicit_storage_declaration() {
    assert!(resolved_skill_dirs("local-reviewer", None, None).is_err());

    let directory = std::env::temp_dir().join("dimo-custom-agent-skills");
    let storage = CustomAgentSkillStorage {
        agent_id: "local-reviewer".to_string(),
        shared_store: true,
        directory: Some(directory.clone()),
    };
    let workspace = std::env::temp_dir().join("dimo-custom-agent-workspace");
    let (dirs, allow_markdown) =
        resolved_skill_dirs("local-reviewer", Some(&storage), Some(&workspace)).unwrap();

    assert!(!allow_markdown);
    assert_eq!(dirs.first().map(|dir| &dir.path), Some(&directory));
    assert!(dirs.iter().any(|dir| {
        dir.scope == AgentSkillScope::Project
            && dir.path == workspace.join(".agents").join("skills")
    }));
}

#[tokio::test]
async fn saved_cline_data_root_resolves_the_sibling_skills_directory() {
    let root = tempfile::tempdir().unwrap();
    let cline_root = root.path().join(".cline");
    let data_root = cline_root.join("data");
    let environment = HashMap::from([("CLINE_DIR".to_string(), data_root.display().to_string())]);

    let paths = with_saved_agent_environment(environment, async {
        skill_dirs(AgentKind::Cline, None)
            .into_iter()
            .map(|dir| dir.path)
            .collect::<Vec<_>>()
    })
    .await;

    assert!(paths.contains(&cline_root.join("skills")));
    assert!(!paths.contains(&data_root.join("skills")));
}

#[test]
fn physical_skill_paths_normalize_parent_segments_and_symlinked_ancestors() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    let lexical = real.join("nested").join("..").join("skill");
    let expected = physical_path_key(&real.join("skill"));

    assert_eq!(physical_path_key(&lexical), expected);

    #[cfg(unix)]
    {
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(physical_path_key(&link.join("skill")), expected);
    }
}

#[cfg(unix)]
#[test]
fn existing_managed_skill_symlink_never_collapses_into_the_central_source() {
    let root = tempfile::tempdir().unwrap();
    let central = root.path().join("central").join("example");
    let destination = root.path().join("agent").join("skills").join("example");
    std::fs::create_dir_all(&central).unwrap();
    std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&central, &destination).unwrap();

    let mut destinations = BTreeMap::new();
    merge_hosting_destination(&mut destinations, destination.clone(), true);

    let key = destinations.keys().next().unwrap();
    assert_eq!(key, &physical_path_key(&destination));
    assert_ne!(key, &std::fs::canonicalize(&central).unwrap());
    place_skill(&central, key, true).unwrap();
    assert!(central.is_dir());
    assert_eq!(
        std::fs::canonicalize(key).unwrap(),
        std::fs::canonicalize(&central).unwrap()
    );
}

#[tokio::test]
async fn saved_hermes_home_expands_tilde_for_skills() {
    let environment =
        HashMap::from([("HERMES_HOME".to_string(), "~/.hermes-dimo-test".to_string())]);
    let paths = with_saved_agent_environment(environment, async {
        skill_dirs(AgentKind::Hermes, None)
            .into_iter()
            .map(|dir| dir.path)
            .collect::<Vec<_>>()
    })
    .await;

    assert!(
        paths.contains(
            &dirs::home_dir()
                .unwrap()
                .join(".hermes-dimo-test")
                .join("skills")
        )
    );
}

#[test]
fn hermes_and_fixed_custom_storage_report_only_supported_scopes() {
    let hermes = skills_surface(AgentKind::Hermes);
    assert!(hermes.global_supported);
    assert!(!hermes.project_supported);

    let storage = CustomAgentSkillStorage {
        agent_id: "fixed-reviewer".to_string(),
        shared_store: false,
        directory: Some(std::env::temp_dir().join("fixed-reviewer-skills")),
    };
    let (dirs, _) = resolved_skill_dirs("fixed-reviewer", Some(&storage), None).unwrap();
    assert!(dirs.iter().all(|dir| dir.scope == AgentSkillScope::Global));
}

#[test]
fn marketplace_target_validation_accepts_declared_custom_agents() {
    let storage = CustomAgentSkillStorage {
        agent_id: "local-reviewer".to_string(),
        shared_store: true,
        directory: None,
    };
    assert_eq!(
        parse_agent_keys(&["local-reviewer".to_string()], &[storage])
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>(),
        ["local-reviewer"]
    );
}

#[test]
fn dimo_bot_skill_states_space_protocol_and_core_tools() {
    let skill = include_str!("dimo-bot/SKILL.md");
    let playbook = include_str!("dimo-bot/SPACE-RULES.md");
    let memory = include_str!("dimo-bot/MEMORY.md");
    for body in [skill, playbook, memory] {
        assert!(
            !body.contains("我正在查看项目中"),
            "progress examples must stay out of skill text"
        );
        assert!(
            !body.contains("我已经查看了项目的完整架构"),
            "progress examples must stay out of skill text"
        );
        assert!(body.contains("Person"), "missing Person term");
        assert!(body.contains("BotSpace"), "missing BotSpace term");
        assert!(body.contains("GroupSpace"), "missing GroupSpace term");
    }
    for body in [skill, playbook] {
        assert!(body.contains("[PASS]"), "missing silent-pass token");
        assert!(body.contains("@BotName"), "missing GroupSpace @ addressing");
        assert!(
            body.contains("post_space_message"),
            "missing cross-space post tool"
        );
    }
    assert!(
        skill.contains("任务交接") && skill.contains("SPACE-RULES.md"),
        "skill must point at the handoff playbook"
    );
    assert!(
        playbook.contains("【已完成】")
            && playbook.contains("【上下文与约束】")
            && playbook.contains("【待办与闭环要求】"),
        "missing three-part handoff structure"
    );
    assert!(
        playbook.contains("三节都空则输出 `[PASS]`"),
        "empty handoff must fail closed"
    );
    assert!(
        playbook.contains("日志回执") && playbook.contains("叫醒回读"),
        "cross-space posts must distinguish log receipt from wake"
    );
    assert!(playbook.contains("~/.dimo/spaces/<space_id>/collection/"));
    assert!(
        playbook.contains("DIMO_TEAM_SPACES_ROOT"),
        "collection root override must be named"
    );
    assert!(playbook.contains("space_id") && playbook.contains("session_id"));
    assert!(playbook.contains("负责人"), "missing group lead role");
    assert!(playbook.contains("叫你的人"), "missing asker-replies rule");
    assert!(
        playbook.contains("activity") && playbook.contains("waiting_for_bot"),
        "list_spaces roster must expose live activity"
    );
    assert!(
        playbook.contains("没有 `@` 则只进群日志"),
        "cross-space group posts must wake from body @"
    );
    assert!(
        playbook.contains("像同事发消息"),
        "missing everyday speech register"
    );
    assert!(
        playbook.contains("三种回合"),
        "playbook must distinguish Person / peer / group turns"
    );
    assert!(
        playbook.contains("[Message from …]") && playbook.contains("[Group chat …]"),
        "playbook must key off delivery headers"
    );
    assert!(
        playbook.contains("[上次发言后的群内新消息]")
            && (playbook.contains("严禁播报查看群消息") || playbook.contains("严禁琐碎单步流水账")),
        "playbook must document envelope incremental context and forbid group-message peek / trivial step-by-step announcements"
    );
    assert!(
        playbook.contains("绝口不提协作规则")
            && playbook.contains("严禁复述已有结论")
            && playbook.contains("初步结论与长内容一律走「群收藏」")
            && playbook.contains("按受众定制内容")
            && playbook.contains("收到消息立即回应")
            && playbook.contains("冲突"),
        "playbook must enforce 3-stage rhythm, forbid rule meta-talk and repeating peer conclusions, require collection for long/preliminary outputs, and tailor content to audience"
    );
    assert!(
        skill.contains("[上次发言后的群内新消息]")
            && skill.contains("收到消息立即简短回应")
            && skill.contains("按汇报对象的职责与需求定制内容"),
        "skill must note that GroupSpace envelopes already carry incremental context and state the 3-stage audience-aware principles"
    );
    assert!(
        playbook.contains("interrupt")
            && playbook.contains("list_agents")
            && playbook.contains("thinking_level"),
        "playbook must document manage_bot interrupt, list_agents, and thinking_level"
    );
    assert!(
        skill.contains("list_agents")
            && skill.contains("model")
            && skill.contains("thinking_level"),
        "manage_bot skill table must document list_agents, model, and thinking_level"
    );
    assert!(
        skill.contains("按场景加载") && skill.contains("只加载当前回合用得到的节"),
        "skill must load SPACE-RULES by turn branch"
    );
    assert!(
        skill.contains(
            "`action`: `create` / `rename` / `delete` / `add_bot` / `remove_bot` / `leave` / `set_lead`"
        ),
        "manage_group must name required actions"
    );
    assert!(
        skill.contains("必填 `target.agent_id`、`task`"),
        "delegate_task must name required args"
    );
    assert!(memory.contains("private"));
    assert!(
        memory.contains("`memory_write` 返回成功才算已记住"),
        "memory writes need a completion check"
    );
    assert!(
        memory.contains("[[topic:<slug>]]") && memory.contains("[[collection:<file>]]"),
        "memory skill must document topic and collection index pointers"
    );
    assert!(
        memory.contains("replace") && memory.contains("remove") && memory.contains("fact_id"),
        "memory skill must document in-place fact update and removal"
    );
    assert!(
        memory.contains("严禁写入密钥与凭证"),
        "memory skill must state the credential guard rule"
    );
    assert!(
        skill.contains("[[topic:...]]") && skill.contains("[[collection:...]]"),
        "SKILL.md router must point to MEMORY.md for topic and collection index pointers"
    );
    for tool in [
        "list_spaces",
        "read_space_messages",
        "post_space_message",
        "manage_bot",
        "manage_group",
        "ask_user_question",
        "request_approval",
        "memory_search",
        "memory_write",
        "delegate_task",
        "task_status",
        "send_session_input",
    ] {
        assert!(skill.contains(tool), "missing tool {tool}");
    }
}

#[test]
fn shared_hosting_destinations_keep_a_selected_owner() {
    let shared = PathBuf::from("/tmp/shared-skills/example");
    let mut destinations = BTreeMap::new();

    merge_hosting_destination(&mut destinations, shared.clone(), true);
    merge_hosting_destination(&mut destinations, shared.clone(), false);

    assert_eq!(destinations.get(&physical_path_key(&shared)), Some(&true));
}

#[test]
fn sync_host_multi_agent_skill_updates_in_place_without_deleting_live_dir() {
    let temp = tempfile::tempdir().unwrap();
    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), temp.path().join("codex"))]),
    };
    let dest = temp.path().join("dimo-bot");

    sync_host_multi_agent_skill_with_layout(true, &layout, &dest).unwrap();
    assert!(dest.join("SKILL.md").is_file());
    assert!(dest.join("SPACE-RULES.md").is_file());
    assert!(dest.join("MEMORY.md").is_file());

    // Write a stale file and hold an open file handle to SKILL.md while re-syncing
    let stale = dest.join("STALE.md");
    std::fs::write(&stale, "stale").unwrap();
    let _open_handle = std::fs::File::open(dest.join("SKILL.md")).unwrap();

    sync_host_multi_agent_skill_with_layout(true, &layout, &dest).unwrap();
    assert!(!stale.exists(), "stale entry should be pruned");
    assert!(dest.join("SKILL.md").is_file());
}

#[test]
fn remove_skill_entry_handles_directory_symlinks_and_readonly_directories() {
    let temp = tempfile::tempdir().unwrap();
    let target_dir = temp.path().join("target-skill");
    std::fs::create_dir_all(&target_dir).unwrap();
    std::fs::write(target_dir.join("SKILL.md"), "---\nname: target\n---\n").unwrap();

    let link_path = temp.path().join("linked-skill");
    if symlink_dir(&target_dir, &link_path).is_ok() {
        remove_if_exists(&link_path).expect("directory symlink must be removable");
        assert!(!link_path.exists());
        assert!(
            target_dir.join("SKILL.md").is_file(),
            "removing directory symlink must not delete target contents"
        );
    }

    let readonly_dir = temp.path().join("readonly-skill");
    std::fs::create_dir_all(&readonly_dir).unwrap();
    let readonly_file = readonly_dir.join("SKILL.md");
    std::fs::write(&readonly_file, "---\nname: ro\n---\n").unwrap();
    let mut perms = std::fs::metadata(&readonly_file).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&readonly_file, perms).unwrap();

    remove_if_exists(&readonly_dir).expect("readonly skill directory must be removable");
    assert!(!readonly_dir.exists());
}

#[test]
fn sync_builtin_workflow_pulse_skills_projects_into_store_and_agents() {
    let temp = tempfile::tempdir().unwrap();
    let codex_dir = temp.path().join("codex");
    let legacy_plugin_skill = codex_dir.join("dimo-workflow-creator");
    std::fs::create_dir_all(&legacy_plugin_skill).unwrap();
    std::fs::write(legacy_plugin_skill.join("SKILL.md"), "legacy").unwrap();
    std::fs::write(
        legacy_plugin_skill.join(".dimo-plugin-owner"),
        "dimo.workflow-creator",
    )
    .unwrap();

    let layout = SkillHostingLayout {
        store: temp.path().join("store"),
        agent_dirs: BTreeMap::from([("codex".to_string(), codex_dir.clone())]),
    };
    sync_builtin_workflow_pulse_skills_with_layout(&layout).unwrap();

    for skill_id in [
        "dimo-workflow-creator",
        "pulse-workflow-author",
        "pulse-automation-architect",
    ] {
        assert!(layout.store.join(skill_id).join("SKILL.md").is_file());
        assert!(codex_dir.join(skill_id).join("SKILL.md").is_file());
    }
    let updated =
        std::fs::read_to_string(codex_dir.join("dimo-workflow-creator/SKILL.md")).unwrap();
    assert!(updated.contains("Dimo-superagent-mcp"));
    assert!(
        !codex_dir
            .join("dimo-workflow-creator/.dimo-plugin-owner")
            .exists()
    );
}

#[test]
fn codex_skills_traversal_budget_detects_entry_and_dir_overflows_and_ranks_heaviest_subdirs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    let small = root.join("small-skill");
    let heavy = root.join("bloated-skill");
    std::fs::create_dir_all(&small).unwrap();
    std::fs::create_dir_all(heavy.join("node_modules/pkg")).unwrap();
    std::fs::write(small.join("SKILL.md"), "ok").unwrap();
    for idx in 0..8 {
        std::fs::write(heavy.join(format!("file-{idx}.txt")), "x").unwrap();
    }

    // Under budget returns None.
    assert!(check_codex_skills_traversal_budget_with_limits(&root, 100, 100, 6).is_none());

    // Entry overflow stops promptly and flags `bloated-skill` first.
    let overflow = check_codex_skills_traversal_budget_with_limits(&root, 6, 100, 6)
        .expect("should detect entry overflow");
    assert!(overflow.entries_scanned > 6);
    assert_eq!(overflow.heaviest_subdirs[0].name, "bloated-skill");
    let diag = overflow.format_diagnostic();
    assert!(diag.contains("bloated-skill"));
    assert!(diag.contains("~/.agents/skills"));

    // Dir overflow stops promptly when max_dirs is exceeded.
    let dir_overflow = check_codex_skills_traversal_budget_with_limits(&root, 100, 2, 6)
        .expect("should detect dir overflow");
    assert!(dir_overflow.dirs_scanned > 2);
    assert!(dir_overflow.format_diagnostic().contains("directories"));
}

#[test]
fn codex_skills_traversal_budget_respects_max_depth_and_guards_symlink_cycles() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    let deep = root.join("skill-a/d2/d3/d4");
    std::fs::create_dir_all(&deep).unwrap();
    for idx in 0..10 {
        std::fs::write(deep.join(format!("deep-{idx}.txt")), "x").unwrap();
    }

    // With max_depth = 2, entries at depth 4/5 are never visited so budget is not exceeded.
    assert!(check_codex_skills_traversal_budget_with_limits(&root, 8, 8, 2).is_none());
    // With max_depth = 6, those deep entries are visited and trigger overflow.
    assert!(check_codex_skills_traversal_budget_with_limits(&root, 8, 8, 6).is_some());

    // Directory symlink cycle back to root must not loop infinitely.
    let cycle_root = temp.path().join("cycle-skills");
    let sub = cycle_root.join("looping");
    std::fs::create_dir_all(&sub).unwrap();
    let _ = symlink_dir(&cycle_root, &sub.join("back-to-root"));
    assert!(check_codex_skills_traversal_budget_with_limits(&cycle_root, 50, 50, 6).is_none());
}

#[test]
fn codex_skills_traversal_error_enrichment_lists_offenders_and_is_idempotent() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skills");
    let heavy = root.join("huge-vendor");
    std::fs::create_dir_all(&heavy).unwrap();
    for idx in 0..6 {
        std::fs::write(heavy.join(format!("f-{idx}.txt")), "x").unwrap();
    }

    let raw = "failed to load skills: skills scan reached its traversal limit";
    let enriched = enrich_codex_skills_traversal_error_with_limits(raw, &[root], 4, 10, 6)
        .expect("should enrich traversal limit error");
    assert!(enriched.contains("huge-vendor"));
    assert!(enriched.contains("~/.agents/skills"));

    // Second enrichment pass must be a no-op (idempotent).
    assert!(enrich_codex_skills_traversal_error_with_limits(&enriched, &[], 4, 10, 6).is_none());

    // Unrelated errors are untouched.
    assert!(
        enrich_codex_skills_traversal_error_with_limits("random rpc error", &[], 4, 10, 6)
            .is_none()
    );
}
