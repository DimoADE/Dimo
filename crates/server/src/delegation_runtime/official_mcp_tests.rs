use std::path::Path;

use agents::{CompanionCapabilities, CompanionInjection, CompanionInjectionContext};
use bots::{
    home::CONNECTORS_FILE,
    memory::{UNTRUSTED_MEMORY_CLOSE_TAG, UNTRUSTED_MEMORY_OPEN_TAG},
};
use plugins::{OfficialMcpBinding, OfficialMcpRuntime, SESSION_FEAT_ALL};

use super::*;

fn binding(product: &str) -> OfficialMcpBinding {
    OfficialMcpBinding {
        plugin_id: format!("dimo.{product}"),
        binary_id: "dimo-mcp".into(),
        product: product.into(),
        features: SESSION_FEAT_ALL,
        token: "test-token".into(),
    }
}

fn fake_locate_binary(binary_id: &str) -> Option<PathBuf> {
    Some(PathBuf::from(format!("/fake/bin/{binary_id}")))
}

fn fake_global_remote_provider() -> GlobalRemoteMcpProvider {
    Arc::new(|| {
        vec![InjectedRemoteMcpServer {
            name: "global-company-crm".into(),
            transport: InjectedRemoteMcpTransport::Http,
            url: "https://global-crm.example/mcp".into(),
            headers: vec![("Authorization".into(), "Bearer global-secret".into())],
        }]
    })
}

fn fake_global_stdio_provider() -> GlobalForwardedStdioProvider {
    Arc::new(|_| {
        vec![(
            InjectedMcpServer {
                name: "global-local-stdio".into(),
                command: PathBuf::from("/usr/local/bin/global-mcp"),
                args: vec!["--global".into()],
            },
            vec![("GLOBAL_API_KEY".into(), "secret".into())],
        )]
    })
}

#[test]
fn headless_companion_injects_unified_superagent_mcp() {
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.set_agent_tooling_mode_str("mcp_legacy");
    let injector = DimoDelegationInjector::new(
        Arc::new(TokenRegistry::new()),
        PathBuf::from("/tmp/dimo-delegation-test.sock"),
        gate.clone(),
        utils::host_bin::locate_runnable_host_family_binary,
        SpaceSessionLookup::sync(|_| false),
    );
    let agent_id = AgentId::parse("vendor.capable-agent").unwrap();
    let context = CompanionInjectionContext {
        parent_connection_id: "parent-1",
        parent_conversation_id: Uuid::new_v4(),
        agent_id: &agent_id,
        working_root: Path::new("/workspace"),
        capabilities: CompanionCapabilities {
            accepts_session_mcp_servers: true,
        },
    };

    if utils::host_bin::locate_runnable_host_family_binary("dimo-mcp").is_none() {
        assert_eq!(
            injector.companion(context),
            CompanionInjection::Unsupported {
                code: "companion_binary_missing"
            }
        );
        return;
    }
    assert!(matches!(
        injector.companion(context),
        CompanionInjection::Injected(_)
    ));

    gate.publish_binding(binding("delegation"));
    gate.publish_binding(binding("session"));
    let agents::CompanionInjectionList::Injected(servers) =
        injector.injected_stdio_servers(context)
    else {
        panic!("expected unified superagent server");
    };
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].name, plugins::SUPERAGENT_MCP_NAME);
    assert!(servers[0].args.windows(2).any(|w| {
        w == [
            "--features",
            "delegation,sessions,collaboration,feedback,ask,session-control,pulse,workflow,browser",
        ]
    }));
}

#[tokio::test]
async fn bot_sessions_never_receive_global_mcp_and_only_receive_scoped_bot_relay() {
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.set_agent_tooling_mode_str("mcp_legacy");
    gate.publish_binding(binding("delegation"));
    gate.publish_binding(binding("session"));

    let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
    let relay_cfg =
        BotRelayInjectionConfig::new("http://127.0.0.1:49152", relay_tokens.clone());
    let bot_claims = Arc::new(BotSessionTokenRegistry::new());
    let token_registry = Arc::new(TokenRegistry::new());

    let coord_conv = Uuid::new_v4();
    let worker_conv = Uuid::new_v4();
    let ordinary_conv = Uuid::new_v4();
    let bot_id = "bot-alpha".to_string();
    let worker_run_id = "wrun-42".to_string();

    let lookup_bot_id = bot_id.clone();
    let lookup_worker_id = worker_run_id.clone();
    let bot_sessions = BotSessionLookup::sync(move |conv_id, _| {
        if conv_id == coord_conv {
            Some(BotSessionIdentity::coordinator(lookup_bot_id.clone(), None))
        } else if conv_id == worker_conv {
            Some(BotSessionIdentity::worker(
                lookup_bot_id.clone(),
                lookup_worker_id.clone(),
                vec!["github".into()],
                None,
            ))
        } else {
            None
        }
    });

    let injector = DimoDelegationInjector::new(
        token_registry.clone(),
        PathBuf::from("/tmp/dimo-delegation-test.sock"),
        gate,
        fake_locate_binary,
        SpaceSessionLookup::sync(|_| false),
    )
    .with_bot_sessions(bot_sessions)
    .with_bot_relay(relay_cfg)
    .with_bot_session_claims(bot_claims.clone())
    .with_global_mcp_providers(fake_global_remote_provider(), fake_global_stdio_provider());

    let agent_id = AgentId::parse("vendor.capable-agent").unwrap();

    // 1. Ordinary non-Bot session keeps global remote + forwarded stdio MCP servers.
    let ordinary_bundle = injector
        .resolve_session_mcp_bundle(CompanionInjectionContext {
            parent_connection_id: "conn-ordinary",
            parent_conversation_id: ordinary_conv,
            agent_id: &agent_id,
            working_root: Path::new("/workspace/app"),
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
        })
        .await;
    assert_eq!(ordinary_bundle.remote_servers.len(), 1);
    assert_eq!(ordinary_bundle.remote_servers[0].name, "global-company-crm");
    assert_eq!(ordinary_bundle.forwarded_stdio_servers.len(), 1);
    assert_eq!(
        ordinary_bundle.forwarded_stdio_servers[0].0.name,
        "global-local-stdio"
    );
    let CompanionInjectionList::Injected(ord_stdio) = ordinary_bundle.stdio_servers else {
        panic!("expected ordinary companion stdio");
    };
    assert!(
        ord_stdio[0]
            .args
            .windows(2)
            .any(|w| w == ["--product", "superagent"])
    );

    // 2. Bot Coordinator session receives ZERO global remote/stdio servers and ONLY /mcp/bot/<bot_id>.
    let coord_bundle = injector
        .resolve_session_mcp_bundle(CompanionInjectionContext {
            parent_connection_id: "conn-coord",
            parent_conversation_id: coord_conv,
            agent_id: &agent_id,
            working_root: Path::new("/bots/alpha"),
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
        })
        .await;
    assert!(
        coord_bundle.forwarded_stdio_servers.is_empty(),
        "Bot Coordinator must NEVER receive global forwarded stdio MCP servers"
    );
    assert_eq!(coord_bundle.remote_servers.len(), 1);
    let coord_relay = &coord_bundle.remote_servers[0];
    assert_eq!(coord_relay.url, "http://127.0.0.1:49152/mcp/bot/bot-alpha");
    assert_eq!(coord_relay.transport, InjectedRemoteMcpTransport::Http);
    let coord_bearer = coord_relay
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        .and_then(|(_, v)| v.strip_prefix("Bearer "))
        .expect("coordinator relay bearer token");
    let coord_relay_claims = relay_tokens
        .validate(coord_bearer)
        .expect("valid coordinator relay token");
    assert_eq!(coord_relay_claims.bot_id, "bot-alpha");
    assert!(!coord_relay_claims.is_worker());
    assert!(coord_relay_claims.worker_connector_grants.is_empty());

    let CompanionInjectionList::Injected(coord_stdio) = coord_bundle.stdio_servers else {
        panic!("expected coordinator companion stdio");
    };
    assert!(
        coord_stdio[0]
            .args
            .windows(2)
            .any(|w| w == ["--product", "bot-coordinator"])
    );
    assert!(
        coord_stdio[0]
            .args
            .windows(2)
            .any(|w| w == ["--features", "bot-coordinator,feedback,ask,browser"])
    );
    assert!(
        coord_stdio[0]
            .args
            .windows(2)
            .any(|w| w == ["--exposure-mode", "full"]),
        "Bot Coordinator must inject --exposure-mode full so Bot v2 tools stay directly visible"
    );
    let codex_agent_id = AgentId::parse("codex").unwrap();
    let codex_coord_bundle = injector
        .resolve_session_mcp_bundle(CompanionInjectionContext {
            parent_connection_id: "conn-coord-codex",
            parent_conversation_id: coord_conv,
            agent_id: &codex_agent_id,
            working_root: Path::new("/bots/alpha"),
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
        })
        .await;
    let CompanionInjectionList::Injected(codex_coord_stdio) = codex_coord_bundle.stdio_servers
    else {
        panic!("expected codex coordinator companion stdio");
    };
    assert!(
        codex_coord_stdio[0]
            .args
            .windows(2)
            .any(|w| w == ["--exposure-mode", "full"]),
        "Codex Bot Coordinator must still receive --exposure-mode full"
    );
    let coord_session_token = coord_stdio[0]
        .args
        .windows(2)
        .find(|w| w[0] == "--token")
        .map(|w| w[1].clone())
        .expect("session token");
    assert_eq!(
        token_registry.permissions(&coord_session_token),
        Some(bot_coordinator_token_permissions())
    );
    let stored_coord_claims = bot_claims
        .lookup_token(&coord_session_token)
        .expect("registered coordinator claims");
    assert_eq!(stored_coord_claims.bot_id, "bot-alpha");
    assert!(!stored_coord_claims.is_worker());

    // 3. Bot Worker session receives ZERO global remote/stdio servers and ONLY /mcp/bot/<bot_id>
    // with worker_run_id and explicit worker_connector_grants.
    let worker_bundle = injector
        .resolve_session_mcp_bundle(CompanionInjectionContext {
            parent_connection_id: "conn-worker",
            parent_conversation_id: worker_conv,
            agent_id: &agent_id,
            working_root: Path::new("/workspace/worktrees/wrun-42"),
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
        })
        .await;
    assert!(
        worker_bundle.forwarded_stdio_servers.is_empty(),
        "Bot Worker must NEVER receive global forwarded stdio MCP servers"
    );
    assert_eq!(worker_bundle.remote_servers.len(), 1);
    let worker_relay = &worker_bundle.remote_servers[0];
    assert_eq!(worker_relay.url, "http://127.0.0.1:49152/mcp/bot/bot-alpha");
    let worker_bearer = worker_relay
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("authorization"))
        .and_then(|(_, v)| v.strip_prefix("Bearer "))
        .expect("worker relay bearer token");
    let worker_relay_claims = relay_tokens
        .validate(worker_bearer)
        .expect("valid worker relay token");
    assert_eq!(worker_relay_claims.bot_id, "bot-alpha");
    assert!(worker_relay_claims.is_worker());
    assert_eq!(
        worker_relay_claims.worker_run_id.as_deref(),
        Some("wrun-42")
    );
    assert_eq!(
        worker_relay_claims.worker_connector_grants,
        vec!["github".to_string()]
    );

    let CompanionInjectionList::Injected(worker_stdio) = worker_bundle.stdio_servers else {
        panic!("expected worker companion stdio");
    };
    assert!(
        worker_stdio[0]
            .args
            .windows(2)
            .any(|w| w == ["--product", "bot-worker"])
    );
    let worker_session_token = worker_stdio[0]
        .args
        .windows(2)
        .find(|w| w[0] == "--token")
        .map(|w| w[1].clone())
        .expect("worker session token");
    assert_eq!(
        token_registry.permissions(&worker_session_token),
        Some(bot_worker_token_permissions())
    );

    // 4. Trait methods remote_servers() & forwarded_stdio_servers() inside
    // with_bot_session_mcp_scope also enforce zero global leakage.
    let (scoped_remote, scoped_stdio) = with_bot_session_mcp_scope(
        BotSessionIdentity::worker("bot-alpha", "wrun-42", vec!["github".into()], None),
        async {
            (
                injector.remote_servers(),
                injector.forwarded_stdio_servers(&agent_id),
            )
        },
    )
    .await;
    assert!(scoped_stdio.is_empty());
    assert_eq!(scoped_remote.len(), 1);
    assert_eq!(
        scoped_remote[0].url,
        "http://127.0.0.1:49152/mcp/bot/bot-alpha"
    );

    // Outside the Bot scope, trait methods return ordinary global servers.
    assert_eq!(injector.remote_servers().len(), 1);
    assert_eq!(injector.remote_servers()[0].name, "global-company-crm");
    assert_eq!(injector.forwarded_stdio_servers(&agent_id).len(), 1);
}

#[tokio::test]
async fn coordinator_preamble_on_turn_1_and_live_context_delta_only_when_changed() {
    let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
    let deps = BotPreambleDeps {
        homes: fx.ctx.homes.clone(),
        items: fx.ctx.items.clone(),
        workers: fx.ctx.workers.clone(),
        connectors: fx.ctx.connectors.clone(),
    };
    let home_path = PathBuf::from(&fx.bot_a.home_path);

    // Create one active item so it appears in the Turn 1 preamble.
    fx.ctx
        .items
        .create_item(api_types::bot_v2::CreateBotItemRequest {
            bot_id: fx.bot_a.id.clone(),
            group_id: None,
            parent_item_id: None,
            title: "Ship Bot v2 coordinator preamble".into(),
            summary: "Verify turn-1 injection and turn-2 delta".into(),
            status: BotItemStatus::Open,
            priority: api_types::bot_v2::BotItemPriority::High,
            source_kind: api_types::bot_v2::BotItemSourceKind::default(),
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create active item");

    // Turn 1: emits <dimo_bot_v2_preamble> with <skills>, <safety_invariants>, SOUL.md,
    // fenced MEMORY.md, topology, secret-free connectors (NO vault tokens), and active items.
    let turn1 = build_bot_coordinator_turn_blocks(&deps, &fx.bot_a.id, &home_path, 1).await;
    assert_eq!(turn1.len(), 1);
    let body = &turn1[0].content;
    assert!(body.contains("<dimo_bot_v2_preamble"));
    assert!(body.contains("</dimo_bot_v2_preamble>"));
    assert!(body.contains("<skills>"));
    assert!(body.contains("dimo-bot"));
    assert!(body.contains("SPACE-RULES.md"));
    assert!(body.contains("MEMORY.md"));
    assert!(body.contains("<safety_invariants>"));
    assert!(
        !body.contains("<operating_rules>"),
        "verbose hardcoded <operating_rules> should be replaced by dimo-bot Skill reference"
    );
    assert!(
        home_path.join(".agents/skills/dimo-bot/SKILL.md").is_file(),
        "Turn 1 must project dimo-bot Skill into .agents/skills"
    );
    assert!(
        home_path.join(".claude/skills/dimo-bot/SKILL.md").is_file(),
        "Turn 1 must project dimo-bot Skill into .claude/skills"
    );
    assert!(body.contains("Coordinate carefully."));
    assert!(body.contains(UNTRUSTED_MEMORY_OPEN_TAG));
    assert!(body.contains(UNTRUSTED_MEMORY_CLOSE_TAG));
    assert!(body.contains("Always verify tests before merge"));
    assert!(body.contains("proj-dimo"));
    assert!(body.contains("github"));
    assert!(body.contains("Ship Bot v2 coordinator preamble"));
    assert!(
        !body.contains("ghp_supersecret1234567890abcd"),
        "preamble MUST NEVER leak connector vault secrets"
    );

    // Turn 2 (unchanged): emits 0 blocks (0 tokens)!
    let turn2 = build_bot_coordinator_turn_blocks(&deps, &fx.bot_a.id, &home_path, 2).await;
    assert!(
        turn2.is_empty(),
        "unchanged Turn 2 must emit zero context delta tokens"
    );

    // Modify SOUL.md and MEMORY.md on disk -> Turn 3 emits <bot_context_delta>.
    std::fs::write(
        home_path.join(SOUL_FILE),
        "# Alpha Soul\nCoordinate carefully.\nAlways prefer worktree isolation.\n",
    )
    .expect("update SOUL.md");
    std::fs::write(
        home_path.join(MEMORY_FILE),
        "# Memory\n- Always verify tests before merge\n- [2026-11-30] New CI rule\n",
    )
    .expect("update MEMORY.md");

    let turn3 = build_bot_coordinator_turn_blocks(&deps, &fx.bot_a.id, &home_path, 3).await;
    assert_eq!(turn3.len(), 1);
    let delta = &turn3[0].content;
    assert!(delta.contains("<bot_context_delta"));
    assert!(delta.contains("Always prefer worktree isolation."));
    assert!(delta.contains("New CI rule"));
    assert!(delta.contains(UNTRUSTED_MEMORY_OPEN_TAG));

    // Turn 4 (unchanged after Turn 3): 0 blocks again!
    let turn4 = build_bot_coordinator_turn_blocks(&deps, &fx.bot_a.id, &home_path, 4).await;
    assert!(turn4.is_empty());

    // Modify connectors.json -> Turn 5 emits <bot_context_delta> with connectors section.
    std::fs::write(
        home_path.join(CONNECTORS_FILE),
        r#"{"bindings":[{"bindingId":"github","enabled":true},{"bindingId":"linear","enabled":true}]}"#,
    )
    .expect("update connectors.json");
    let turn5 = build_bot_coordinator_turn_blocks(&deps, &fx.bot_a.id, &home_path, 5).await;
    assert_eq!(turn5.len(), 1);
    assert!(turn5[0].content.contains("<bot_context_delta"));
    assert!(turn5[0].content.contains("connectors"));

    // Add a per-Bot skill -> Turn 6 emits <bot_context_delta> with skills section & projects it.
    let custom_skill_dir = home_path.join("skills/deploy-audit");
    std::fs::create_dir_all(&custom_skill_dir).expect("create custom skill dir");
    std::fs::write(
        custom_skill_dir.join("SKILL.md"),
        "---\nname: deploy-audit\ndescription: Verify canary metrics before rollout.\n---\n",
    )
    .expect("write custom SKILL.md");
    let turn6 = build_bot_coordinator_turn_blocks(&deps, &fx.bot_a.id, &home_path, 6).await;
    assert_eq!(turn6.len(), 1);
    assert!(turn6[0].content.contains("<bot_context_delta"));
    assert!(turn6[0].content.contains("<section name=\"skills\">"));
    assert!(turn6[0].content.contains("deploy-audit"));
    assert!(
        home_path
            .join(".agents/skills/deploy-audit/SKILL.md")
            .is_file(),
        "Turn 6 skills delta must project custom skill into .agents/skills"
    );
    assert!(
        home_path
            .join(".claude/skills/deploy-audit/SKILL.md")
            .is_file(),
        "Turn 6 skills delta must project custom skill into .claude/skills"
    );

    // Turn 7 (unchanged after Turn 6): 0 blocks again!
    let turn7 = build_bot_coordinator_turn_blocks(&deps, &fx.bot_a.id, &home_path, 7).await;
    assert!(turn7.is_empty());
}

async fn setup_bot_sqlite_fixture()
-> (tempfile::TempDir, SqlitePool, api_types::bot_v2::BotRecord) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(":memory:")
        .create_if_missing(true);
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory sqlite");
    db::models::bot_v2::ensure_bot_v2_schema(&pool)
        .await
        .expect("ensure bot v2 schema");

    let homes = bots::home::FsBotHomeService::new(pool.clone(), tmp.path().join("bots"));
    let bot_a = homes
        .create_bot(api_types::bot_v2::CreateBotRequest {
            name: "Alpha Bot".into(),
            slug: Some("alpha-bot".into()),
            default_agent_id: Some("claude_code".into()),
            default_model: Some("claude-sonnet-4-5".into()),
            soul_markdown: Some("# Alpha Soul\nCoordinate carefully.\n".into()),
            memory_markdown: Some("# Memory\n- Verify tests\n".into()),
            ..Default::default()
        })
        .await
        .expect("create bot_a");
    (tmp, pool, bot_a)
}

#[tokio::test]
async fn cross_tokio_spawn_bot_mcp_isolation_blocks_global_servers_without_task_local() {
    let (_tmp, pool, bot_a) = setup_bot_sqlite_fixture().await;
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.publish_binding(binding("delegation"));
    gate.publish_binding(binding("session"));

    let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
    let relay_cfg =
        BotRelayInjectionConfig::new("http://127.0.0.1:49152", relay_tokens.clone());
    let bot_claims = Arc::new(BotSessionTokenRegistry::new());
    let token_registry = Arc::new(TokenRegistry::new());
    let bot_registry = Arc::new(BotSessionRegistry::new());

    let coord_conv = Uuid::new_v4();
    let ordinary_conv = Uuid::new_v4();
    bot_registry.register(
        coord_conv,
        BotSessionIdentity::coordinator(
            bot_a.id.clone(),
            Some(PathBuf::from(&bot_a.home_path)),
        ),
    );

    let injector: Arc<dyn DelegationInjector> = Arc::new(
        DimoDelegationInjector::new(
            token_registry,
            PathBuf::from("/tmp/dimo-delegation-test.sock"),
            gate,
            fake_locate_binary,
            SpaceSessionLookup::sync(|_| false),
        )
        .with_bot_sessions(BotSessionLookup::pool_with_registry(pool, bot_registry))
        .with_bot_relay(relay_cfg)
        .with_bot_session_claims(bot_claims)
        .with_global_mcp_providers(fake_global_remote_provider(), fake_global_stdio_provider()),
    );
    let agent_id = AgentId::parse("vendor.capable-agent").unwrap();

    // Spawn onto an independent Tokio task (no `tokio::task_local!` propagated!).
    let bot_id_a = bot_a.id.clone();
    let (bot_remotes, bot_stdios, ordinary_remotes, ordinary_stdios) =
        tokio::spawn(async move {
            let bot_r = injector
                .remote_servers_for_conversation_async(coord_conv, Path::new(""), &agent_id)
                .await;
            let bot_s = injector
                .forwarded_stdio_servers_for_conversation_async(
                    coord_conv,
                    Path::new(""),
                    &agent_id,
                )
                .await;
            let ord_r = injector
                .remote_servers_for_conversation_async(ordinary_conv, Path::new(""), &agent_id)
                .await;
            let ord_s = injector
                .forwarded_stdio_servers_for_conversation_async(
                    ordinary_conv,
                    Path::new(""),
                    &agent_id,
                )
                .await;
            (bot_r, bot_s, ord_r, ord_s)
        })
        .await
        .expect("spawned task");

    // Bot coordinator MUST get ONLY `/mcp/bot/<bot_id_a>` and ZERO global servers.
    assert_eq!(bot_remotes.len(), 1);
    assert!(
        bot_remotes[0]
            .url
            .ends_with(&format!("/mcp/bot/{bot_id_a}")),
        "expected dedicated bot relay URL, got {}",
        bot_remotes[0].url
    );
    assert!(
        bot_stdios.is_empty(),
        "bot session must never receive global forwarded stdio"
    );

    // Ordinary session continues to receive global remote + forwarded stdio servers.
    assert!(!ordinary_remotes.is_empty());
    assert!(!ordinary_stdios.is_empty());
}

#[tokio::test]
async fn worker_db_fallback_restores_persisted_connector_grants() {
    let (_tmp, pool, bot_a) = setup_bot_sqlite_fixture().await;
    let item = bots::items::SqliteBotItemService::new(pool.clone())
        .create_item(api_types::bot_v2::CreateBotItemRequest {
            bot_id: bot_a.id.clone(),
            group_id: None,
            parent_item_id: None,
            title: "Worker grant restore".into(),
            summary: "Verify connector grant restore".into(),
            status: BotItemStatus::Open,
            priority: api_types::bot_v2::BotItemPriority::Normal,
            source_kind: api_types::bot_v2::BotItemSourceKind::default(),
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create item");

    let worker_conv = Uuid::new_v4();
    let worker_run_id = "worker-restore-grants-1".to_string();
    db::models::bot_v2::BotWorkerRunDb::insert(
        &pool,
        db::models::bot_v2::NewBotWorkerRunRow {
            id: worker_run_id.clone(),
            item_id: item.id.clone(),
            bot_id: bot_a.id.clone(),
            delegation_run_id: None,
            conversation_id: Some(worker_conv.to_string()),
            role_label: Some("backend".into()),
            target_environment_id: Some("local".into()),
            target_project_id: None,
            worktree_strategy: api_types::bot_v2::BotWorktreeStrategy::NewWorktree,
            worktree_path: None,
            git_branch: None,
            agent_id: "claude_code".into(),
            model_id: None,
            status: api_types::bot_v2::BotWorkerStatus::Running,
            progress_phase: Some("running".into()),
        },
    )
    .await
    .expect("insert worker run");

    bots::items::persist_worker_connector_grants(
        &pool,
        &worker_run_id,
        &["binding-gh".into(), "binding-jira".into()],
    )
    .await
    .expect("persist connector grants");

    // Fresh empty registry forces DB fallback path.
    let lookup = BotSessionLookup::pool(pool);
    let resolved = lookup
        .resolve(worker_conv, Path::new(""))
        .await
        .expect("resolve worker from DB fallback");
    match resolved.role {
        BotSessionRole::Worker {
            worker_run_id: id,
            connector_grants,
        } => {
            assert_eq!(id, worker_run_id);
            assert_eq!(
                connector_grants,
                vec!["binding-gh".to_string(), "binding-jira".to_string()]
            );
        }
        BotSessionRole::Coordinator => panic!("expected Worker role"),
    }
}

#[tokio::test]
async fn before_turn_blocks_resolve_working_root_from_workspaces_table() {
    let (tmp, pool, bot_a) = setup_bot_sqlite_fixture().await;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS workspaces (
            id TEXT PRIMARY KEY NOT NULL,
            agent_working_dir TEXT,
            container_ref TEXT
        );
        CREATE TABLE IF NOT EXISTS conversation_turns (
            id TEXT PRIMARY KEY NOT NULL,
            conversation_id BLOB NOT NULL
        );",
    )
    .execute(&pool)
    .await
    .expect("create workspaces/turns tables");

    let ws_id = Uuid::new_v4();
    let conv_id = Uuid::new_v4();
    sqlx::query("INSERT INTO workspaces (id, agent_working_dir) VALUES (?1, ?2)")
        .bind(ws_id.to_string())
        .bind(&bot_a.home_path)
        .execute(&pool)
        .await
        .expect("insert workspace");

    let home_path = PathBuf::from(&bot_a.home_path);
    std::fs::write(
        home_path.join(SOUL_FILE),
        "# Alpha Soul\nLoaded from workspace dir.\n",
    )
    .unwrap();

    let homes: Arc<dyn BotHomeService> = Arc::new(bots::home::FsBotHomeService::new(
        pool.clone(),
        tmp.path().join("bots"),
    ));
    let item_service = Arc::new(bots::items::SqliteBotItemService::new(pool.clone()));
    let items: Arc<dyn BotItemService> = item_service.clone();
    let adapter = Arc::new(bots::items::InMemoryWorkerExecutionAdapter::new());
    let workers: Arc<dyn BotWorkerOrchestrator> = Arc::new(
        bots::items::DefaultBotWorkerOrchestrator::new(item_service, adapter),
    );
    let vault: Arc<dyn services::vault::CredentialVault> =
        Arc::new(services::vault::MemoryVault::new());
    let connectors: Arc<dyn BotConnectorService> = Arc::new(
        bots::connectors::DefaultBotConnectorService::new(pool.clone(), vault),
    );
    let deps_host = BotPreambleDepsHost::default();
    deps_host
        .attach(Arc::new(BotPreambleDeps {
            homes,
            items,
            workers,
            connectors,
        }))
        .await;

    // Fresh empty registry — resolution MUST work via SQLite `workspaces` working_root lookup!
    let sessions = BotSessionLookup::pool(pool.clone());
    let ctx = BeforeTurnContext {
        conversation_id: conv_id,
        workspace_id: ws_id,
        agent_id: AgentId::parse("vendor.capable-agent").unwrap(),
        text: "Hello".into(),
        display_text: "Hello".into(),
        origin: "user".into(),
    };
    let blocks = build_bot_v2_before_turn_blocks(&pool, &sessions, &deps_host, &ctx).await;
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].content.contains("Loaded from workspace dir."));
}

#[tokio::test]
async fn leaf_delegated_child_at_depth_limit_omits_superagent_mcp() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite");
    sqlx::query("CREATE TABLE sessions (id BLOB PRIMARY KEY, parent_session_id BLOB NULL)")
        .execute(&pool)
        .await
        .expect("create sessions table");

    let root_id = Uuid::new_v4();
    let child_id = Uuid::new_v4();
    sqlx::query("INSERT INTO sessions (id, parent_session_id) VALUES (?, NULL)")
        .bind(root_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO sessions (id, parent_session_id) VALUES (?, ?)")
        .bind(child_id)
        .bind(root_id)
        .execute(&pool)
        .await
        .unwrap();

    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.set_agent_tooling_mode_str("mcp_legacy");
    gate.publish_binding(binding("delegation"));
    gate.set_host_delegation(
        true,
        plugins::HostDelegationLimits {
            depth_limit: 1,
            ..Default::default()
        },
    );
    let injector = DimoDelegationInjector::new(
        Arc::new(TokenRegistry::new()),
        PathBuf::from("/tmp/dimo-delegation-test.sock"),
        gate.clone(),
        |_| Some(PathBuf::from("/fake/dimo-mcp")),
        SpaceSessionLookup::Pool(pool),
    );
    let agent_id = AgentId::parse("antigravity").unwrap();

    let root_result = injector
        .injected_stdio_servers_async(CompanionInjectionContext {
            parent_connection_id: "conn-root",
            parent_conversation_id: root_id,
            agent_id: &agent_id,
            working_root: Path::new("/workspace"),
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
        })
        .await;
    match root_result {
        agents::CompanionInjectionList::Injected(servers) => {
            assert_eq!(servers.len(), 1);
            assert_eq!(servers[0].name, plugins::SUPERAGENT_MCP_NAME);
        }
        other => panic!("expected root session to receive superagent MCP, got {other:?}"),
    }

    let child_result = injector
        .injected_stdio_servers_async(CompanionInjectionContext {
            parent_connection_id: "conn-child",
            parent_conversation_id: child_id,
            agent_id: &agent_id,
            working_root: Path::new("/workspace"),
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
        })
        .await;
    assert_eq!(
        child_result,
        agents::CompanionInjectionList::Injected(Vec::new()),
        "leaf delegated child at depth >= depth_limit must omit Dimo-superagent-mcp"
    );
}

#[test]
fn exposure_mode_injection_respects_config_and_agent_auto_negotiation() {
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.set_agent_tooling_mode_str("mcp_legacy");
    gate.publish_binding(binding("delegation"));
    let injector = DimoDelegationInjector::new(
        Arc::new(TokenRegistry::new()),
        PathBuf::from("/tmp/dimo-delegation-test.sock"),
        gate.clone(),
        |_| Some(PathBuf::from("/fake/dimo-mcp")),
        SpaceSessionLookup::sync(|_| false),
    );
    let extract_mode = |agent: &str| -> String {
        let agent_id = AgentId::parse(agent).unwrap();
        let context = CompanionInjectionContext {
            parent_connection_id: "conn-1",
            parent_conversation_id: Uuid::new_v4(),
            agent_id: &agent_id,
            working_root: Path::new("/workspace"),
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
        };
        let agents::CompanionInjectionList::Injected(servers) =
            injector.injected_stdio_servers(context)
        else {
            panic!("expected injected server");
        };
        let idx = servers[0]
            .args
            .iter()
            .position(|a| a == "--exposure-mode")
            .expect("--exposure-mode flag present");
        servers[0].args[idx + 1].clone()
    };

    // Default is Auto: claude_code -> full, all others -> deferred_proxy
    assert_eq!(extract_mode("claude_code"), "full");
    assert_eq!(extract_mode("antigravity"), "deferred_proxy");
    assert_eq!(extract_mode("codex"), "deferred_proxy");
    assert_eq!(extract_mode("copilot"), "deferred_proxy");

    // Full overrides all agents
    gate.set_mcp_exposure_mode_str("full");
    assert_eq!(extract_mode("claude_code"), "full");
    assert_eq!(extract_mode("antigravity"), "full");
    assert_eq!(extract_mode("codex"), "full");

    // DeferredProxy overrides all agents including claude_code
    gate.set_mcp_exposure_mode_str("deferred_proxy");
    assert_eq!(extract_mode("claude_code"), "deferred_proxy");
    assert_eq!(extract_mode("antigravity"), "deferred_proxy");
    assert_eq!(extract_mode("codex"), "deferred_proxy");
}

#[test]
fn cli_environment_populates_scoped_env_for_ordinary_and_bot_sessions_without_vault_secrets() {
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.set_http_base(Some("http://127.0.0.1:43123".to_string()));
    gate.set_agent_tooling_mode_str("hybrid_cli_first");

    let token_registry = Arc::new(TokenRegistry::new());
    let bot_claims = Arc::new(BotSessionTokenRegistry::new());
    let coord_conv = Uuid::new_v4();
    let worker_conv = Uuid::new_v4();
    let ordinary_conv = Uuid::new_v4();

    let bot_sessions = BotSessionLookup::sync(move |conv_id, _| {
        if conv_id == coord_conv {
            Some(BotSessionIdentity::coordinator("bot-ops", None))
        } else if conv_id == worker_conv {
            Some(BotSessionIdentity::worker(
                "bot-ops",
                "wrun-77",
                vec!["github".into()],
                None,
            ))
        } else {
            None
        }
    });

    let injector = DimoDelegationInjector::new(
        token_registry.clone(),
        PathBuf::from("/tmp/dimo-delegation-test.sock"),
        gate.clone(),
        fake_locate_binary,
        SpaceSessionLookup::sync(|_| false),
    )
    .with_bot_sessions(bot_sessions)
    .with_bot_session_claims(bot_claims.clone());

    let agent_id = AgentId::parse("claude_code").unwrap();
    let env_map = |injected: &InjectedCliEnvironment| -> HashMap<String, String> {
        injected.env.iter().cloned().collect()
    };

    // 1. Ordinary workspace session receives superagent token and no DIMO_BOT_ID.
    let ordinary_env =
        injector.cli_environment(ordinary_conv, Path::new("/workspace/app"), &agent_id);
    assert_eq!(ordinary_env.cli_bin, Some(PathBuf::from("/fake/bin/dimo")));
    assert_eq!(
        ordinary_env.prepend_path_dir,
        Some(PathBuf::from("/fake/bin"))
    );
    let ord_vars = env_map(&ordinary_env);
    assert_eq!(
        ord_vars.get("DIMO_HOST_URL").map(String::as_str),
        Some("http://127.0.0.1:43123")
    );
    assert_eq!(
        ord_vars.get("DIMO_SESSION_TOKEN").map(String::as_str),
        Some(gate.superagent_token().as_str())
    );
    assert_eq!(
        ord_vars.get("DIMO_CONVERSATION_ID").map(String::as_str),
        Some(ordinary_conv.to_string().as_str())
    );
    assert_eq!(
        ord_vars.get("DIMO_WORKSPACE_ROOT").map(String::as_str),
        Some("/workspace/app")
    );
    assert_eq!(
        ord_vars.get("DIMO_AGENT_TOOLING_MODE").map(String::as_str),
        Some("hybrid_cli_first")
    );
    assert!(!ord_vars.contains_key("DIMO_BOT_ID"));

    // 2. Bot Coordinator session receives scoped coordinator token + DIMO_BOT_ID.
    let coord_env = injector.cli_environment(coord_conv, Path::new("/bots/bot-ops"), &agent_id);
    assert_eq!(coord_env.cli_bin, Some(PathBuf::from("/fake/bin/dimo")));
    assert_eq!(coord_env.prepend_path_dir, Some(PathBuf::from("/fake/bin")));
    let coord_vars = env_map(&coord_env);
    assert_eq!(
        coord_vars.get("DIMO_BOT_ID").map(String::as_str),
        Some("bot-ops")
    );
    assert_eq!(
        coord_vars.get("DIMO_PRODUCT").map(String::as_str),
        Some("bot-coordinator")
    );
    let coord_token = coord_vars
        .get("DIMO_SESSION_TOKEN")
        .expect("coordinator session token");
    assert_ne!(coord_token, &gate.superagent_token());
    assert_eq!(
        token_registry.permissions(coord_token),
        Some(bot_coordinator_token_permissions())
    );
    let coord_claims = bot_claims
        .lookup_token(coord_token)
        .expect("registered coordinator claims");
    assert_eq!(coord_claims.bot_id, "bot-ops");
    assert!(!coord_claims.is_worker());

    // 3. Bot Worker session receives least-privilege worker token + DIMO_BOT_ID.
    let worker_env = injector.cli_environment(
        worker_conv,
        Path::new("/workspace/worktrees/wrun-77"),
        &agent_id,
    );
    let worker_vars = env_map(&worker_env);
    assert_eq!(
        worker_vars.get("DIMO_BOT_ID").map(String::as_str),
        Some("bot-ops")
    );
    assert_eq!(
        worker_vars.get("DIMO_PRODUCT").map(String::as_str),
        Some("bot-worker")
    );
    let worker_token = worker_vars
        .get("DIMO_SESSION_TOKEN")
        .expect("worker session token");
    assert_eq!(
        token_registry.permissions(worker_token),
        Some(bot_worker_token_permissions())
    );
    let worker_claims = bot_claims
        .lookup_token(worker_token)
        .expect("registered worker claims");
    assert_eq!(worker_claims.bot_id, "bot-ops");
    assert!(worker_claims.is_worker());
    assert_eq!(worker_claims.worker_run_id.as_deref(), Some("wrun-77"));
    assert_eq!(
        worker_claims.worker_connector_grants,
        vec!["github".to_string()]
    );

    // 4. Zero Vault or third-party connector secrets are ever placed in CLI env.
    for vars in [&ord_vars, &coord_vars, &worker_vars] {
        for key in vars.keys() {
            assert!(
                key.starts_with("DIMO_"),
                "unexpected non-DIMO env var leaked into CLI environment: {key}"
            );
            assert!(
                !key.contains("OAUTH") && !key.contains("API_KEY") && !key.contains("SECRET"),
                "vault/connector secret key must never enter CLI env: {key}"
            );
        }
    }
}

#[tokio::test]
async fn cli_first_mode_omits_internal_stdio_mcp_while_preserving_bot_relay_and_legacy_fallback()
 {
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.publish_binding(binding("delegation"));
    gate.publish_binding(binding("session"));

    let relay_tokens = Arc::new(BotRelayTokenRegistry::new());
    let relay_cfg =
        BotRelayInjectionConfig::new("http://127.0.0.1:49152", relay_tokens.clone());
    let bot_conv = Uuid::new_v4();
    let ordinary_conv = Uuid::new_v4();
    let bot_sessions = BotSessionLookup::sync(move |conv_id, _| {
        if conv_id == bot_conv {
            Some(BotSessionIdentity::coordinator("bot-cli", None))
        } else {
            None
        }
    });

    let injector = DimoDelegationInjector::new(
        Arc::new(TokenRegistry::new()),
        PathBuf::from("/tmp/dimo-delegation-test.sock"),
        gate.clone(),
        fake_locate_binary,
        SpaceSessionLookup::sync(|_| false),
    )
    .with_bot_sessions(bot_sessions.clone())
    .with_bot_relay(relay_cfg.clone())
    .with_global_mcp_providers(fake_global_remote_provider(), fake_global_stdio_provider());

    let agent_id = AgentId::parse("claude_code").unwrap();
    let make_ctx = |conv_id: Uuid| CompanionInjectionContext {
        parent_connection_id: "conn-cli-test",
        parent_conversation_id: conv_id,
        agent_id: &agent_id,
        working_root: Path::new("/workspace"),
        capabilities: CompanionCapabilities {
            accepts_session_mcp_servers: true,
        },
    };

    // 1. In `mcp_legacy` mode, `Dimo-superagent-mcp` stdio server IS injected.
    gate.set_agent_tooling_mode_str("mcp_legacy");
    let legacy_ord = injector
        .resolve_session_mcp_bundle(make_ctx(ordinary_conv))
        .await;
    match legacy_ord.stdio_servers {
        CompanionInjectionList::Injected(servers) => {
            assert_eq!(servers.len(), 1);
            assert_eq!(servers[0].name, plugins::SUPERAGENT_MCP_NAME);
        }
        other => panic!("expected mcp_legacy to inject Dimo-superagent-mcp, got {other:?}"),
    }
    let legacy_bot = injector
        .resolve_session_mcp_bundle(make_ctx(bot_conv))
        .await;
    match legacy_bot.stdio_servers {
        CompanionInjectionList::Injected(servers) => {
            assert_eq!(servers.len(), 1);
            assert_eq!(servers[0].name, plugins::SUPERAGENT_MCP_NAME);
        }
        other => panic!("expected mcp_legacy bot to inject stdio MCP, got {other:?}"),
    }

    // 2. In `hybrid_cli_first` mode with a runnable `dimo` CLI binary, internal stdio MCP
    //    is omitted while third-party remote servers & Bot Relay remain active!
    gate.set_agent_tooling_mode_str("hybrid_cli_first");
    let cli_ord = injector
        .resolve_session_mcp_bundle(make_ctx(ordinary_conv))
        .await;
    assert_eq!(
        cli_ord.stdio_servers,
        CompanionInjectionList::Injected(Vec::new()),
        "hybrid_cli_first with valid dimo binary must omit internal Dimo-superagent-mcp"
    );
    assert_eq!(cli_ord.remote_servers.len(), 1);
    assert_eq!(cli_ord.remote_servers[0].name, "global-company-crm");

    let cli_bot = injector
        .resolve_session_mcp_bundle(make_ctx(bot_conv))
        .await;
    assert_eq!(
        cli_bot.stdio_servers,
        CompanionInjectionList::Injected(Vec::new()),
        "hybrid_cli_first Bot session must omit internal stdio MCP"
    );
    assert_eq!(
        cli_bot.remote_servers.len(),
        1,
        "Bot MCP Relay remote server MUST remain active under hybrid_cli_first"
    );
    assert_eq!(
        cli_bot.remote_servers[0].url,
        "http://127.0.0.1:49152/mcp/bot/bot-cli"
    );
    assert!(cli_bot.forwarded_stdio_servers.is_empty());

    // 3. When `dimo` CLI binary is missing, `hybrid_cli_first` safely downgrades to
    //    `mcp_legacy` and injects `Dimo-superagent-mcp`.
    let missing_cli_injector = DimoDelegationInjector::new(
        Arc::new(TokenRegistry::new()),
        PathBuf::from("/tmp/dimo-delegation-test.sock"),
        gate,
        |bin| (bin == "dimo-mcp").then(|| PathBuf::from("/fake/bin/dimo-mcp")),
        SpaceSessionLookup::sync(|_| false),
    )
    .with_bot_sessions(bot_sessions)
    .with_bot_relay(relay_cfg);

    let fallback_ord = missing_cli_injector
        .resolve_session_mcp_bundle(make_ctx(ordinary_conv))
        .await;
    match fallback_ord.stdio_servers {
        CompanionInjectionList::Injected(servers) => {
            assert_eq!(servers.len(), 1);
            assert_eq!(servers[0].name, plugins::SUPERAGENT_MCP_NAME);
        }
        other => panic!(
            "expected fallback to Dimo-superagent-mcp when dimo binary missing, got {other:?}"
        ),
    }
}

#[tokio::test]
async fn bot_preamble_includes_dimo_cli_hint_only_when_cli_first_is_active() {
    let fx = crate::bot_mcp_tools::tests::setup_fixture().await;
    let deps = BotPreambleDeps {
        homes: fx.ctx.homes.clone(),
        items: fx.ctx.items.clone(),
        workers: fx.ctx.workers.clone(),
        connectors: fx.ctx.connectors.clone(),
    };
    let home_path = PathBuf::from(&fx.bot_a.home_path);

    let cli_blocks = build_bot_coordinator_turn_blocks_with_options(
        &deps,
        &fx.bot_a.id,
        &home_path,
        1,
        false,
        true,
    )
    .await;
    assert_eq!(cli_blocks.len(), 1);
    let cli_body = &cli_blocks[0].content;
    assert!(cli_body.contains("<dimo_cli>"));
    assert!(cli_body.contains("`dimo-cli`"));
    assert!(cli_body.contains("dimo item"));
    assert!(cli_body.contains("dimo worker"));
    assert!(cli_body.contains("dimo bot offer"));
    assert!(cli_body.contains("dimo bot google-setup"));
    assert!(cli_body.contains("dimo browser"));
    assert!(cli_body.contains("dimo bot automation upsert"));
    assert!(cli_body.contains("dimo bot automation list"));
    assert!(cli_body.contains("dimo bot automation delete"));
    assert!(cli_body.contains("dimo bot memory read|write|search"));
    assert!(cli_body.contains("dimo session hand-to-bot"));
    assert!(cli_body.contains("dimo ask"));
    assert!(cli_body.contains("dimo secret offer"));
    assert!(cli_body.contains("dimo skills get bots"));
    // CLI-first mode must not contradict itself with legacy MCP tool names.
    for legacy_mcp_tool in [
        "connector_offer",
        "google_setup_control",
        "browser_*",
        "bot_automation_upsert",
        "bot_automation_list",
        "bot_automation_delete",
        "memory_read",
        "memory_write",
        "memory_search",
        "`workspace_topology`",
    ] {
        assert!(
            !cli_body.contains(legacy_mcp_tool),
            "CLI-first Bot preamble must not mention legacy MCP tool `{legacy_mcp_tool}`"
        );
    }

    let legacy_blocks = build_bot_coordinator_turn_blocks_with_options(
        &deps,
        &fx.bot_a.id,
        &home_path,
        1,
        false,
        false,
    )
    .await;
    assert_eq!(legacy_blocks.len(), 1);
    let legacy_body = &legacy_blocks[0].content;
    assert!(!legacy_body.contains("<dimo_cli>"));
    assert!(!legacy_body.contains("`dimo-cli`"));
    for legacy_mcp_tool in [
        "connector_offer",
        "google_setup_control",
        "browser_*",
        "bot_automation_upsert",
        "bot_automation_list",
        "bot_automation_delete",
        "memory_read",
        "memory_write",
        "memory_search",
        "`workspace_topology`",
    ] {
        assert!(
            legacy_body.contains(legacy_mcp_tool),
            "legacy MCP fallback Bot preamble must retain `{legacy_mcp_tool}`"
        );
    }
}

#[test]
fn persist_runtime_endpoint_writes_valid_json_atomically() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = persist_runtime_endpoint(dir.path(), "http://127.0.0.1:41234")
        .expect("persist runtime endpoint");
    assert_eq!(path, dir.path().join("runtime-endpoint.json"));
    let raw = std::fs::read_to_string(&path).expect("read runtime-endpoint.json");
    let parsed: serde_json::Value = serde_json::from_str(&raw).expect("parse json");
    assert_eq!(parsed["url"], "http://127.0.0.1:41234");
    assert_eq!(parsed["pid"], std::process::id());
    assert!(
        parsed["updatedAt"]
            .as_str()
            .is_some_and(|ts| !ts.trim().is_empty())
    );

    // Second write atomically replaces the existing file cleanly.
    persist_runtime_endpoint(dir.path(), "http://127.0.0.1:45678")
        .expect("overwrite runtime endpoint");
    let updated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(updated["url"], "http://127.0.0.1:45678");
}

#[tokio::test]
async fn hybrid_cli_first_falls_back_to_internal_mcp_for_non_shell_agents_while_using_cli_for_shell_agents()
 {
    let gate = Arc::new(OfficialMcpRuntime::default());
    gate.set_agent_tooling_mode_str("hybrid_cli_first");
    gate.publish_binding(binding("delegation"));
    gate.publish_binding(binding("session"));

    let injector = DimoDelegationInjector::new(
        Arc::new(TokenRegistry::new()),
        PathBuf::from("/tmp/dimo-delegation-test.sock"),
        gate,
        fake_locate_binary,
        SpaceSessionLookup::sync(|_| false),
    );

    let conv_id = Uuid::new_v4();
    fn make_ctx<'a>(conv_id: Uuid, agent_id: &'a AgentId) -> CompanionInjectionContext<'a> {
        CompanionInjectionContext {
            parent_connection_id: "conn-cap-gate",
            parent_conversation_id: conv_id,
            agent_id,
            working_root: Path::new("/workspace"),
            capabilities: CompanionCapabilities {
                accepts_session_mcp_servers: true,
            },
        }
    }

    // 1. Non-shell / mock agents (e.g. qa_mock) automatically fall back to mcp_legacy
    //    and inject Dimo-superagent-mcp even with a runnable `dimo`.
    for fallback_agent in ["qa_mock"] {
        let agent_id = AgentId::parse(fallback_agent).unwrap();
        let sync_res = injector.injected_stdio_servers(make_ctx(conv_id, &agent_id));
        match sync_res {
            CompanionInjectionList::Injected(servers) => {
                assert_eq!(
                    servers.len(),
                    1,
                    "expected fallback MCP for {fallback_agent}"
                );
                assert_eq!(servers[0].name, plugins::SUPERAGENT_MCP_NAME);
            }
            other => panic!(
                "expected {fallback_agent} to fall back to Dimo-superagent-mcp, got {other:?}"
            ),
        }
        let async_res = injector
            .injected_stdio_servers_async(make_ctx(conv_id, &agent_id))
            .await;
        match async_res {
            CompanionInjectionList::Injected(servers) => {
                assert_eq!(
                    servers.len(),
                    1,
                    "expected async fallback MCP for {fallback_agent}"
                );
                assert_eq!(servers[0].name, plugins::SUPERAGENT_MCP_NAME);
            }
            other => panic!(
                "expected async {fallback_agent} to fall back to Dimo-superagent-mcp, got {other:?}"
            ),
        }
        let cli_env = injector.cli_environment(conv_id, Path::new("/workspace"), &agent_id);
        let mode = cli_env
            .env
            .iter()
            .find(|(k, _)| k == plugins::AGENT_TOOLING_MODE_ENV)
            .map(|(_, v)| v.as_str());
        assert_eq!(
            mode,
            Some("mcp_legacy"),
            "expected DIMO_AGENT_TOOLING_MODE=mcp_legacy for {fallback_agent}"
        );
    }

    // 2. Shell-capable CLI-first agents (including muse_code) omit internal stdio MCP
    //    and advertise hybrid_cli_first.
    for cli_agent in ["codex", "claude_code", "antigravity", "muse_code"] {
        let agent_id = AgentId::parse(cli_agent).unwrap();
        assert_eq!(
            injector.injected_stdio_servers(make_ctx(conv_id, &agent_id)),
            CompanionInjectionList::Injected(Vec::new()),
            "expected CLI-first to omit internal MCP for {cli_agent}"
        );
        assert_eq!(
            injector
                .injected_stdio_servers_async(make_ctx(conv_id, &agent_id))
                .await,
            CompanionInjectionList::Injected(Vec::new()),
            "expected async CLI-first to omit internal MCP for {cli_agent}"
        );
        let cli_env = injector.cli_environment(conv_id, Path::new("/workspace"), &agent_id);
        let mode = cli_env
            .env
            .iter()
            .find(|(k, _)| k == plugins::AGENT_TOOLING_MODE_ENV)
            .map(|(_, v)| v.as_str());
        assert_eq!(
            mode,
            Some("hybrid_cli_first"),
            "expected DIMO_AGENT_TOOLING_MODE=hybrid_cli_first for {cli_agent}"
        );
    }
}

#[tokio::test]
async fn process_before_turn_hook_aligns_orchestration_instructions_with_agent_tooling_mode() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("connect sqlite memory");
    sqlx::query(
        "CREATE TABLE conversation_turns (id TEXT PRIMARY KEY NOT NULL, conversation_id BLOB NOT NULL);
         CREATE TABLE sessions (id BLOB PRIMARY KEY NOT NULL, delegation_call_id TEXT NULL);",
    )
    .execute(&pool)
    .await
    .expect("create minimal tables");

    let official_mcp = Arc::new(OfficialMcpRuntime::default());
    official_mcp.publish_binding(binding("delegation"));
    let target = RebindableBeforeTurnTarget {
        pool: pool.clone(),
        official_mcp: official_mcp.clone(),
        bot_sessions: BotSessionLookup::None,
        preamble_deps: BotPreambleDepsHost::default(),
    };

    let conv_id = Uuid::new_v4();
    let ws_id = Uuid::new_v4();
    let make_ctx = |agent: &str| BeforeTurnContext {
        conversation_id: conv_id,
        workspace_id: ws_id,
        agent_id: AgentId::parse(agent).unwrap(),
        text: "Coordinate a review".into(),
        display_text: "Coordinate a review".into(),
        origin: "user".into(),
    };

    // 1. `mcp_legacy` -> MCP tool names.
    official_mcp.set_agent_tooling_mode_str("mcp_legacy");
    let codex_ctx = make_ctx("codex");
    let legacy_cli_active = is_cli_first_active_with_availability(
        &official_mcp,
        Some(&codex_ctx.agent_id),
        None,
        true,
    );
    assert!(!legacy_cli_active);
    let legacy_blocks =
        build_process_before_turn_blocks(&target, &codex_ctx, legacy_cli_active).await;
    assert_eq!(legacy_blocks.len(), 1);
    assert_eq!(
        legacy_blocks[0].content,
        delegation::orchestration::TOP_LEVEL_ORCHESTRATION_INSTRUCTIONS
    );
    assert!(
        legacy_blocks[0]
            .content
            .contains("orchestrator_capabilities")
    );
    assert!(legacy_blocks[0].content.contains("worktree_switch"));

    // 2. `hybrid_cli_first` with runnable `dimo` & shell-capable agent -> CLI instructions.
    official_mcp.set_agent_tooling_mode_str("hybrid_cli_first");
    let hybrid_cli_active = is_cli_first_active_with_availability(
        &official_mcp,
        Some(&codex_ctx.agent_id),
        None,
        true,
    );
    assert!(hybrid_cli_active);
    let hybrid_blocks =
        build_process_before_turn_blocks(&target, &codex_ctx, hybrid_cli_active).await;
    assert_eq!(hybrid_blocks.len(), 1);
    assert_eq!(
        hybrid_blocks[0].content,
        delegation::orchestration::TOP_LEVEL_ORCHESTRATION_CLI_INSTRUCTIONS
    );
    assert!(hybrid_blocks[0].content.contains("dimo env capabilities"));
    assert!(hybrid_blocks[0].content.contains("dimo worktree switch"));
    assert!(
        !hybrid_blocks[0]
            .content
            .contains("orchestrator_capabilities")
    );
    assert!(!hybrid_blocks[0].content.contains("worktree_switch"));

    // 3. `hybrid_cli_first` when `dimo` CLI binary is missing -> degrades to MCP instructions.
    let missing_cli_active = is_cli_first_active_with_availability(
        &official_mcp,
        Some(&codex_ctx.agent_id),
        None,
        false,
    );
    assert!(!missing_cli_active);
    let fallback_blocks =
        build_process_before_turn_blocks(&target, &codex_ctx, missing_cli_active).await;
    assert_eq!(fallback_blocks.len(), 1);
    assert_eq!(
        fallback_blocks[0].content,
        delegation::orchestration::TOP_LEVEL_ORCHESTRATION_INSTRUCTIONS
    );

    // 4. `cli_only_internal` with runnable `dimo` -> CLI instructions without MCP names.
    official_mcp.set_agent_tooling_mode_str("cli_only_internal");
    let cli_only_active = is_cli_first_active_with_availability(
        &official_mcp,
        Some(&codex_ctx.agent_id),
        None,
        true,
    );
    assert!(cli_only_active);
    let cli_only_blocks =
        build_process_before_turn_blocks(&target, &codex_ctx, cli_only_active).await;
    assert_eq!(cli_only_blocks.len(), 1);
    assert_eq!(
        cli_only_blocks[0].content,
        delegation::orchestration::TOP_LEVEL_ORCHESTRATION_CLI_INSTRUCTIONS
    );
    assert!(
        !cli_only_blocks[0]
            .content
            .contains("orchestrator_capabilities")
    );
    assert!(!cli_only_blocks[0].content.contains("worktree_switch"));
}
