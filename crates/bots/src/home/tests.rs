use std::{
    fs::{self, File},
    io::Write as _,
    path::{Path, PathBuf},
    str::FromStr,
    time::Duration,
};

use api_types::bot_v2::{
    BotAutomationRecord, BotHostEvent, BotStatus, ConnectorAccountStatus, ConnectorAuthKind,
    ConnectorBindingKind, ConnectorOwnerKind, CreateBotRequest, UpdateBotRequest, WhoCanAskConfig,
    WhoCanAskPolicy,
};
use db::models::bot_v2::{
    BotConnectorBindingDb, BotDb, ConnectorAccountDb, NewBotRow, UpsertConnectorAccountRow,
    ensure_bot_v2_schema,
};
use serde_json::json;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::TempDir;
use tokio::sync::broadcast;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{
    error::BotError,
    home::{
        AGENTS_BOOTSTRAP_FILE, ARTIFACTS_DIR, AUTOMATIONS_DIR, BOT_MANIFEST_FILE,
        BOT_MANIFEST_SCHEMA_VERSION, BotBundleImportRequest, BotConnectorsManifest, BotHomeService,
        BotHomeWatcher, BotManifest, CLAUDE_BOOTSTRAP_FILE, COLLECTION_DIR, CONNECTORS_FILE,
        ConnectorSummary, DeclarativeConnectorBinding, FsBotHomeService,
        HOST_MANAGED_BOOTSTRAP_MARKER, LOOK_AROUND_AUTOMATION_FILE, MEMORY_ARCHIVE_FILE,
        MEMORY_FILE, MEMORY_JOURNAL_DIR, MEMORY_READD_GUARD_FILE, MEMORY_TIDY_UP_AUTOMATION_FILE,
        MEMORY_TOPICS_DIR, MEMORY_UNDO_DIR, RUNTIME_STATE_DIR, SKILLS_DIR, SOUL_FILE,
        bots_root_for_data_dir, default_bots_root, is_ignored_watch_path, load_connectors_manifest,
        render_bootstrap_files, resolve_safe_path, sha256_hex,
    },
};

async fn test_env() -> (
    TempDir,
    SqlitePool,
    FsBotHomeService,
    broadcast::Receiver<BotHostEvent>,
) {
    let temp = tempfile::tempdir().expect("tempdir");
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory sqlite pool");
    ensure_bot_v2_schema(&pool)
        .await
        .expect("ensure_bot_v2_schema");

    let (tx, rx) = broadcast::channel(64);
    let service =
        FsBotHomeService::new(pool.clone(), temp.path().join("bots")).with_event_sender(tx);
    (temp, pool, service, rx)
}

#[tokio::test]
async fn create_bot_scaffolds_canonical_home_and_lifecycle_crud() {
    let (_temp, _pool, service, mut rx) = test_env().await;

    let bot = service
        .create_bot(CreateBotRequest {
            name: "Ops Guardian".to_string(),
            slug: None,
            default_agent_id: Some("claude_code".to_string()),
            default_model: Some("claude-sonnet-4-5".to_string()),
            soul_markdown: Some("# Ops Guardian\n\n## Never\n- Never deploy on Friday.\n".into()),
            memory_markdown: None,
            ..Default::default()
        })
        .await
        .expect("create_bot");

    assert_eq!(bot.slug, "ops-guardian");
    assert_eq!(bot.status, BotStatus::Active);

    let event = rx.try_recv().expect("BotChanged event");
    assert_eq!(
        event,
        BotHostEvent::BotChanged {
            bot_id: bot.id.clone()
        }
    );

    let home = Path::new(&bot.home_path);
    assert_eq!(home, service.bots_root().join(&bot.id));
    assert_ne!(home, service.bots_root().join(&bot.slug));
    for rel_dir in [
        MEMORY_TOPICS_DIR,
        MEMORY_JOURNAL_DIR,
        MEMORY_UNDO_DIR,
        SKILLS_DIR,
        AUTOMATIONS_DIR,
        ARTIFACTS_DIR,
        COLLECTION_DIR,
        RUNTIME_STATE_DIR,
    ] {
        assert!(home.join(rel_dir).is_dir(), "missing dir `{rel_dir}`");
    }

    for rel_file in [
        BOT_MANIFEST_FILE,
        SOUL_FILE,
        MEMORY_FILE,
        CONNECTORS_FILE,
        MEMORY_ARCHIVE_FILE,
        MEMORY_READD_GUARD_FILE,
        MEMORY_TIDY_UP_AUTOMATION_FILE,
        LOOK_AROUND_AUTOMATION_FILE,
        AGENTS_BOOTSTRAP_FILE,
        CLAUDE_BOOTSTRAP_FILE,
    ] {
        assert!(home.join(rel_file).is_file(), "missing file `{rel_file}`");
    }

    // Verify manifest JSON matches SQLite record.
    let manifest: BotManifest =
        serde_json::from_str(&fs::read_to_string(home.join(BOT_MANIFEST_FILE)).unwrap())
            .expect("parse bot.json");
    assert_eq!(manifest.id, bot.id);
    assert_eq!(manifest.slug, "ops-guardian");
    assert_eq!(manifest.name, "Ops Guardian");
    assert_eq!(manifest.schema_version, BOT_MANIFEST_SCHEMA_VERSION);

    // Verify Host-managed bootstrap marker in AGENTS.md & CLAUDE.md.
    let agents_md = fs::read_to_string(home.join(AGENTS_BOOTSTRAP_FILE)).unwrap();
    let claude_md = fs::read_to_string(home.join(CLAUDE_BOOTSTRAP_FILE)).unwrap();
    assert!(agents_md.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
    assert!(claude_md.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
    assert!(agents_md.contains("Ops Guardian"));
    assert!(claude_md.contains("claude_code"));

    // Verify built-in automations parse cleanly with spec defaults.
    let tidy_auto: BotAutomationRecord = serde_json::from_str(
        &fs::read_to_string(home.join(MEMORY_TIDY_UP_AUTOMATION_FILE)).unwrap(),
    )
    .expect("parse memory-tidy-up.json");
    assert_eq!(tidy_auto.kind, "builtin:memory-tidy-up");
    assert!(tidy_auto.enabled);
    assert_eq!(tidy_auto.schedule.as_deref(), Some("0 3 * * *"));

    let look_auto: BotAutomationRecord =
        serde_json::from_str(&fs::read_to_string(home.join(LOOK_AROUND_AUTOMATION_FILE)).unwrap())
            .expect("parse look-around.json");
    assert_eq!(look_auto.kind, "builtin:look-around");
    assert!(!look_auto.enabled);

    // Auto-derived slug collision deduplicates cleanly.
    let bot2 = service
        .create_bot(CreateBotRequest {
            name: "Ops Guardian".to_string(),
            slug: None,
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            ..Default::default()
        })
        .await
        .expect("create second bot with auto slug");
    assert_eq!(bot2.slug, "ops-guardian-2");

    // Explicit duplicate slug is rejected.
    let dup_err = service
        .create_bot(CreateBotRequest {
            name: "Another".to_string(),
            slug: Some("ops-guardian".to_string()),
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            ..Default::default()
        })
        .await
        .expect_err("duplicate explicit slug must fail");
    assert!(matches!(dup_err, BotError::InvalidInput(_)));

    // Lookup and list.
    assert_eq!(service.get_bot(&bot.id).await.unwrap().id, bot.id);
    assert_eq!(
        service.get_bot_by_slug("ops-guardian").await.unwrap().id,
        bot.id
    );
    assert_eq!(service.list_bots(None).await.unwrap().len(), 2);

    // Update syncs SQLite, bot.json, and AGENTS.md / CLAUDE.md.
    let updated = service
        .update_bot(
            &bot.id,
            UpdateBotRequest {
                name: Some("Ops Guardian Prime".to_string()),
                default_agent_id: Some(Some("codex".to_string())),
                default_model: Some(Some("gpt-5".to_string())),
                avatar_json: Some(Some(r##"{"shape":"star","color":"#f43f5e"}"##.to_string())),
                is_supervisor: Some(true),
                status: Some(BotStatus::Paused),
            },
        )
        .await
        .expect("update_bot");
    assert_eq!(updated.name, "Ops Guardian Prime");
    assert_eq!(updated.status, BotStatus::Paused);
    assert_eq!(updated.is_supervisor, Some(true));
    assert_eq!(
        updated.avatar_json.as_deref(),
        Some(r##"{"shape":"star","color":"#f43f5e"}"##)
    );
    let updated_manifest: BotManifest =
        serde_json::from_str(&fs::read_to_string(home.join(BOT_MANIFEST_FILE)).unwrap()).unwrap();
    assert_eq!(updated_manifest.name, "Ops Guardian Prime");
    assert_eq!(updated_manifest.default_agent_id.as_deref(), Some("codex"));
    let updated_agents = fs::read_to_string(home.join(AGENTS_BOOTSTRAP_FILE)).unwrap();
    assert!(updated_agents.contains("Ops Guardian Prime"));
    assert!(updated_agents.contains("gpt-5"));

    // Delete with delete_home_dir = false retains directory; delete_home_dir = true removes it.
    assert!(service.delete_bot(&bot2.id, false).await.unwrap());
    assert!(Path::new(&bot2.home_path).is_dir());

    assert!(service.delete_bot(&bot.id, true).await.unwrap());
    assert!(!home.exists());
    assert!(!service.delete_bot(&bot.id, true).await.unwrap());
}

#[tokio::test]
async fn rejects_path_traversal_and_symlink_escapes() {
    let (temp, _pool, service, _rx) = test_env().await;

    let bot = service
        .create_bot(CreateBotRequest {
            name: "Security Bot".to_string(),
            slug: Some("sec-bot".to_string()),
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            ..Default::default()
        })
        .await
        .expect("create_bot");

    let home = Path::new(&bot.home_path);

    for bad_path in [
        "../outside.txt",
        "memory/../../outside.txt",
        r"..\outside.txt",
        r"memory\..\..\outside.txt",
        "/etc/passwd",
        r"\Windows\System32\cmd.exe",
        r"C:\Windows\win.ini",
        "C:/evil.txt",
        "SOUL.md\0.txt",
    ] {
        let err = resolve_safe_path(home, bad_path)
            .expect_err(&format!("expected path traversal error for `{bad_path}`"));
        assert!(
            matches!(err, BotError::PathTraversal(_)),
            "expected PathTraversal for `{bad_path}`, got {err:?}"
        );

        let read_err = service.read_home_file(&bot.id, bad_path).await.unwrap_err();
        assert!(matches!(read_err, BotError::PathTraversal(_)));

        let write_err = service
            .write_home_file(&bot.id, bad_path, "nope")
            .await
            .unwrap_err();
        assert!(matches!(write_err, BotError::PathTraversal(_)));
    }

    let list_err = service
        .list_home_files(&bot.id, Some("../.."))
        .await
        .unwrap_err();
    assert!(matches!(list_err, BotError::PathTraversal(_)));

    // Symlink escape check (created when OS privileges permit symlinks).
    let outside_dir = temp.path().join("outside");
    fs::create_dir_all(&outside_dir).unwrap();
    let outside_file = outside_dir.join("secret.txt");
    fs::write(&outside_file, "top-secret").unwrap();

    let escape_link = home.join("escape-dir");
    #[cfg(unix)]
    let link_created = std::os::unix::fs::symlink(&outside_dir, &escape_link).is_ok();
    #[cfg(windows)]
    let link_created = std::os::windows::fs::symlink_dir(&outside_dir, &escape_link).is_ok();

    if link_created {
        let sym_err = resolve_safe_path(home, "escape-dir/secret.txt")
            .expect_err("symlink escape must be blocked");
        assert!(matches!(sym_err, BotError::PathTraversal(_)));

        let sym_new_err = resolve_safe_path(home, "escape-dir/new-file.txt")
            .expect_err("write through escaping symlink must be blocked");
        assert!(matches!(sym_new_err, BotError::PathTraversal(_)));
    }
}

#[tokio::test]
async fn atomic_write_read_and_list_home_files() {
    let (_temp, _pool, service, mut rx) = test_env().await;

    let bot = service
        .create_bot(CreateBotRequest {
            name: "Writer Bot".to_string(),
            slug: Some("writer-bot".to_string()),
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            ..Default::default()
        })
        .await
        .expect("create_bot");
    let _ = rx.try_recv(); // drain BotChanged

    let payload = "# Deployment Notes\n\n- Always verify canary health.\n";
    let written = service
        .write_home_file(&bot.id, "memory/topics/deploy.md", payload)
        .await
        .expect("write_home_file");

    assert_eq!(written.relative_path, "memory/topics/deploy.md");
    assert_eq!(written.content, payload);
    assert_eq!(written.size_bytes, payload.len() as u64);
    assert_eq!(written.sha256, sha256_hex(payload.as_bytes()));

    let ev = rx.try_recv().expect("BotHomeFileChanged event");
    assert_eq!(
        ev,
        BotHostEvent::BotHomeFileChanged {
            bot_id: bot.id.clone(),
            relative_path: "memory/topics/deploy.md".to_string(),
        }
    );

    let read_back = service
        .read_home_file(&bot.id, "memory/topics/deploy.md")
        .await
        .expect("read_home_file");
    assert_eq!(read_back, written);

    // Ensure no `.tmp.*` files remain in target directory.
    let topics_dir = Path::new(&bot.home_path).join(MEMORY_TOPICS_DIR);
    for entry in fs::read_dir(&topics_dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().to_string();
        assert!(!name.starts_with(".tmp."), "stray temp file `{name}` found");
    }

    // Root listing hides `.dimo` and returns sorted directories then files.
    let root_entries = service
        .list_home_files(&bot.id, None)
        .await
        .expect("list root");
    assert!(
        !root_entries
            .iter()
            .any(|e| e.relative_path == RUNTIME_STATE_DIR),
        ".dimo runtime dir should be hidden from default listing"
    );
    assert!(
        root_entries
            .iter()
            .any(|e| e.relative_path == SOUL_FILE && !e.is_dir)
    );
    assert!(
        root_entries
            .iter()
            .any(|e| e.relative_path == "memory" && e.is_dir)
    );

    // Subdir listing includes written topic file with sha256.
    let topic_entries = service
        .list_home_files(&bot.id, Some(MEMORY_TOPICS_DIR))
        .await
        .expect("list topics");
    assert_eq!(topic_entries.len(), 1);
    assert_eq!(topic_entries[0].relative_path, "memory/topics/deploy.md");
    assert_eq!(
        topic_entries[0].sha256.as_deref(),
        Some(written.sha256.as_str())
    );
}

#[tokio::test]
async fn bootstrap_regeneration_is_idempotent_and_repairs_drift() {
    let (_temp, _pool, service, _rx) = test_env().await;

    let bot = service
        .create_bot(CreateBotRequest {
            name: "Bootstrap Bot".to_string(),
            slug: Some("bootstrap-bot".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            default_model: Some("claude-opus-4".to_string()),
            soul_markdown: None,
            memory_markdown: None,
            ..Default::default()
        })
        .await
        .expect("create_bot");

    let home = Path::new(&bot.home_path);
    let manifest = BotManifest {
        id: bot.id.clone(),
        slug: bot.slug.clone(),
        name: bot.name.clone(),
        default_agent_id: bot.default_agent_id.clone(),
        default_model: bot.default_model.clone(),
        schema_version: BOT_MANIFEST_SCHEMA_VERSION,
    };

    let connectors = vec![
        ConnectorSummary {
            binding_id: "slack-ops".to_string(),
            connector_kind: ConnectorBindingKind::ImChannel,
            provider: Some("slack".to_string()),
            allowed_tools: vec![],
            inheritable_by_workers: false,
            enabled: false,
            requires_rebind: true,
        },
        ConnectorSummary {
            binding_id: "github-mcp".to_string(),
            connector_kind: ConnectorBindingKind::McpServer,
            provider: Some("github".to_string()),
            allowed_tools: vec!["list_issues".to_string(), "get_pr".to_string()],
            inheritable_by_workers: true,
            enabled: true,
            requires_rebind: false,
        },
    ];

    render_bootstrap_files(home, &manifest, &connectors).expect("first render");
    let first_agents = fs::read_to_string(home.join(AGENTS_BOOTSTRAP_FILE)).unwrap();
    let first_claude = fs::read_to_string(home.join(CLAUDE_BOOTSTRAP_FILE)).unwrap();

    assert!(first_agents.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
    assert!(first_claude.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
    assert!(first_agents.contains("`github-mcp` (github)"));
    assert!(first_agents.contains("requires_rebind"));
    assert!(first_agents.contains("tools: get_pr, list_issues"));

    // Second render with reversed connector order produces byte-identical output.
    let mut reversed = connectors.clone();
    reversed.reverse();
    render_bootstrap_files(home, &manifest, &reversed).expect("idempotent second render");
    assert_eq!(
        fs::read_to_string(home.join(AGENTS_BOOTSTRAP_FILE)).unwrap(),
        first_agents
    );
    assert_eq!(
        fs::read_to_string(home.join(CLAUDE_BOOTSTRAP_FILE)).unwrap(),
        first_claude
    );

    // Corrupting AGENTS.md is cleanly repaired on regeneration.
    fs::write(home.join(AGENTS_BOOTSTRAP_FILE), "manual drift").unwrap();
    render_bootstrap_files(home, &manifest, &connectors).expect("repair render");
    assert_eq!(
        fs::read_to_string(home.join(AGENTS_BOOTSTRAP_FILE)).unwrap(),
        first_agents
    );
}

#[tokio::test]
async fn export_bundle_aborts_when_secret_detected_and_ignores_runtime_dimo_dir() {
    let (temp, _pool, service, _rx) = test_env().await;

    let bot = service
        .create_bot(CreateBotRequest {
            name: "Leaky Bot".to_string(),
            slug: Some("leaky-bot".to_string()),
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            ..Default::default()
        })
        .await
        .expect("create_bot");

    let home = Path::new(&bot.home_path);

    // Secrets inside `.dimo/` runtime state are ignored and never exported.
    fs::write(
        home.join(RUNTIME_STATE_DIR).join("context-state.json"),
        r#"{"ephemeral": "AKIAIOSFODNN7EXAMPLE"}"#,
    )
    .unwrap();

    let clean_zip = temp.path().join("clean.dimo-bot.zip");
    let clean_res = service
        .export_bundle(&bot.id, &clean_zip)
        .await
        .expect("export should succeed when secret only exists in .dimo/");
    assert!(clean_zip.is_file());
    assert!(clean_res.file_count >= 10);

    // Verify `.dimo/` was NOT included in the zip archive.
    let archive = ZipArchive::new(File::open(&clean_zip).unwrap()).unwrap();
    for idx in 0..archive.len() {
        let name = archive.name_for_index(idx).unwrap();
        assert!(
            !name.starts_with(".dimo/") && name != ".dimo",
            "runtime dir `.dimo` must be excluded from bundle, found `{name}`"
        );
    }

    // Now plant a real secret in a canonical Bot Home file on line 3.
    service
        .write_home_file(
            &bot.id,
            "memory/topics/deploy.md",
            "# Deploy\n\nkey = sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz\n",
        )
        .await
        .expect("write secret file");

    let blocked_zip = temp.path().join("blocked.dimo-bot.zip");
    let err = service
        .export_bundle(&bot.id, &blocked_zip)
        .await
        .expect_err("export must abort when secret is detected");

    match err {
        BotError::SecretDetected { path, finding } => {
            assert_eq!(path, "memory/topics/deploy.md");
            assert!(
                finding.contains("line 3"),
                "expected line number in `{finding}`"
            );
            assert!(
                finding.contains("anthropic_api_key"),
                "expected rule id in `{finding}`"
            );
            assert!(
                !finding.contains("AbCdEfGhIjKlMnOpQrStUvWxYz"),
                "raw secret must never appear in error message"
            );
        }
        other => panic!("expected BotError::SecretDetected, got {other:?}"),
    }
    assert!(
        !blocked_zip.exists(),
        "blocked export must not create destination zip"
    );
}

#[tokio::test]
async fn export_and_import_bundle_roundtrip_with_overrides_and_connector_placeholders() {
    let (temp, pool, service, _rx) = test_env().await;

    // Seed one valid local host connector account so we test both bound and unbound connectors.
    ConnectorAccountDb::upsert(
        &pool,
        UpsertConnectorAccountRow {
            id: "acc-local-valid".to_string(),
            provider: "jira".to_string(),
            label: "Local Jira".to_string(),
            vault_key: "dimo:connector:acc-local-valid".to_string(),
            auth_kind: ConnectorAuthKind::Oauth,
            status: ConnectorAccountStatus::Active,
        },
    )
    .await
    .expect("seed connector account");

    let bot = service
        .create_bot(CreateBotRequest {
            name: "Release Manager".to_string(),
            slug: Some("release-manager".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            default_model: Some("claude-sonnet-4-5".to_string()),
            soul_markdown: Some("# Release Manager\n\nCoordinates weekly releases.\n".into()),
            memory_markdown: Some("# Memory\n\n- Always tag releases with semver.\n".into()),
            ..Default::default()
        })
        .await
        .expect("create source bot");

    service
        .write_home_file(
            &bot.id,
            "memory/topics/release-checklist.md",
            "# Checklist\n1. Run cargo test\n",
        )
        .await
        .unwrap();
    service
        .write_home_file(
            &bot.id,
            "skills/tag-release/SKILL.md",
            "---\nname: tag-release\n---\nTag releases cleanly.\n",
        )
        .await
        .unwrap();

    let connectors = BotConnectorsManifest {
        schema_version: 1,
        bindings: vec![
            DeclarativeConnectorBinding {
                binding_id: "github-mcp".to_string(),
                connector_kind: ConnectorBindingKind::McpServer,
                provider: Some("github".to_string()),
                account_id: Some("<YOUR_GITHUB_ACCOUNT>".to_string()),
                account_placeholder: None,
                config_json: json!({ "endpoint": "https://api.github.com/mcp" }),
                allowed_tools: vec!["list_prs".to_string(), "create_release".to_string()],
                inheritable_by_workers: true,
                who_can_ask: None,
                enabled: true,
                requires_rebind: false,
            },
            DeclarativeConnectorBinding {
                binding_id: "slack-im".to_string(),
                connector_kind: ConnectorBindingKind::ImChannel,
                provider: Some("slack".to_string()),
                account_id: Some("acc-from-other-machine".to_string()),
                account_placeholder: None,
                config_json: json!({ "channel": "#releases" }),
                allowed_tools: vec![],
                inheritable_by_workers: false,
                who_can_ask: Some(WhoCanAskConfig {
                    policy: WhoCanAskPolicy::Allowlist,
                    allowlist: vec!["alice".to_string()],
                }),
                enabled: true,
                requires_rebind: false,
            },
            DeclarativeConnectorBinding {
                binding_id: "jira-mcp".to_string(),
                connector_kind: ConnectorBindingKind::McpServer,
                provider: Some("jira".to_string()),
                account_id: Some("acc-local-valid".to_string()),
                account_placeholder: None,
                config_json: json!({ "project": "DIMO" }),
                allowed_tools: vec!["get_issue".to_string()],
                inheritable_by_workers: false,
                who_can_ask: None,
                enabled: true,
                requires_rebind: false,
            },
        ],
    };
    service
        .write_home_file(
            &bot.id,
            CONNECTORS_FILE,
            &serde_json::to_string_pretty(&connectors).unwrap(),
        )
        .await
        .unwrap();

    let bundle_path = temp.path().join("release-manager.dimo-bot.zip");
    let export_res = service
        .export_bundle(&bot.id, &bundle_path)
        .await
        .expect("export clean bundle");
    assert_eq!(export_res.bot_id, bot.id);
    assert_eq!(export_res.archive_path, bundle_path);
    assert_eq!(
        export_res.sha256,
        sha256_hex(&fs::read(&bundle_path).unwrap())
    );
    assert!(export_res.file_count >= 12);

    // Import with explicit override_slug & override_name.
    let imported = service
        .import_bundle(BotBundleImportRequest {
            archive_path: bundle_path,
            override_slug: Some("release-clone".to_string()),
            override_name: Some("Release Clone".to_string()),
        })
        .await
        .expect("import_bundle");

    assert_ne!(imported.id, bot.id);
    assert_eq!(imported.slug, "release-clone");
    assert_eq!(imported.name, "Release Clone");
    assert_eq!(imported.default_agent_id.as_deref(), Some("claude_code"));
    assert_eq!(imported.default_model.as_deref(), Some("claude-sonnet-4-5"));

    // Verify custom files round-tripped cleanly.
    let imported_soul = service
        .read_home_file(&imported.id, SOUL_FILE)
        .await
        .unwrap();
    assert!(
        imported_soul
            .content
            .contains("Coordinates weekly releases.")
    );
    let imported_topic = service
        .read_home_file(&imported.id, "memory/topics/release-checklist.md")
        .await
        .unwrap();
    assert!(imported_topic.content.contains("Run cargo test"));
    let imported_skill = service
        .read_home_file(&imported.id, "skills/tag-release/SKILL.md")
        .await
        .unwrap();
    assert!(imported_skill.content.contains("tag-release"));

    // Verify bot.json & automations updated to new bot id.
    let imported_home = Path::new(&imported.home_path);
    let imported_manifest: BotManifest =
        serde_json::from_str(&fs::read_to_string(imported_home.join(BOT_MANIFEST_FILE)).unwrap())
            .unwrap();
    assert_eq!(imported_manifest.id, imported.id);
    assert_eq!(imported_manifest.slug, "release-clone");
    assert_eq!(imported_manifest.name, "Release Clone");

    let imported_tidy: BotAutomationRecord = serde_json::from_str(
        &fs::read_to_string(imported_home.join(MEMORY_TIDY_UP_AUTOMATION_FILE)).unwrap(),
    )
    .unwrap();
    assert_eq!(imported_tidy.bot_id, imported.id);

    // Verify AGENTS.md & CLAUDE.md were regenerated with new identity and connector states.
    let imported_agents = fs::read_to_string(imported_home.join(AGENTS_BOOTSTRAP_FILE)).unwrap();
    let imported_claude = fs::read_to_string(imported_home.join(CLAUDE_BOOTSTRAP_FILE)).unwrap();
    assert!(imported_agents.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
    assert!(imported_claude.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
    assert!(imported_agents.contains("Release Clone"));
    assert!(imported_agents.contains("`github-mcp` (github)"));
    assert!(imported_agents.contains("requires_rebind"));
    assert!(imported_agents.contains("`jira-mcp` (jira)"));

    // Verify connector placeholders were normalized in connectors.json & synced to SQLite.
    let normalized_connectors = load_connectors_manifest(imported_home).unwrap();
    assert_eq!(normalized_connectors.bindings.len(), 3);

    let gh = normalized_connectors
        .bindings
        .iter()
        .find(|b| b.binding_id == "github-mcp")
        .unwrap();
    assert!(gh.account_id.is_none());
    assert_eq!(
        gh.account_placeholder.as_deref(),
        Some("<YOUR_GITHUB_ACCOUNT>")
    );
    assert!(gh.requires_rebind);
    assert!(!gh.enabled);

    let slack = normalized_connectors
        .bindings
        .iter()
        .find(|b| b.binding_id == "slack-im")
        .unwrap();
    assert!(slack.account_id.is_none());
    assert_eq!(slack.account_placeholder.as_deref(), Some("<bind:slack>"));
    assert!(slack.requires_rebind);
    assert!(!slack.enabled);

    let jira = normalized_connectors
        .bindings
        .iter()
        .find(|b| b.binding_id == "jira-mcp")
        .unwrap();
    assert_eq!(jira.account_id.as_deref(), Some("acc-local-valid"));
    assert!(!jira.requires_rebind);
    assert!(jira.enabled);

    let db_bindings =
        BotConnectorBindingDb::list_by_owner(&pool, ConnectorOwnerKind::Bot, &imported.id)
            .await
            .expect("list imported bindings in sqlite");
    assert_eq!(db_bindings.len(), 3);
}

#[tokio::test]
async fn import_bundle_rejects_zip_slip_and_symlink_entries() {
    let (temp, _pool, service, _rx) = test_env().await;

    let cases: Vec<(&str, &str, bool)> = vec![
        ("parent_unix.zip", "../escaped.txt", false),
        ("nested_parent.zip", "memory/../../escaped.txt", false),
        ("parent_windows.zip", r"..\escaped.txt", false),
        ("absolute_unix.zip", "/etc/evil.txt", false),
        ("drive_prefix.zip", "C:/evil.txt", false),
        ("symlink_entry.zip", "evil-link", true),
    ];

    for (zip_name, bad_entry_name, is_symlink) in cases {
        let zip_path = temp.path().join(zip_name);
        {
            let file = File::create(&zip_path).unwrap();
            let mut writer = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            if is_symlink {
                writer
                    .add_symlink(bad_entry_name, "../escaped.txt", opts)
                    .unwrap();
            } else {
                writer.start_file(bad_entry_name, opts).unwrap();
                writer.write_all(b"malicious payload").unwrap();
            }
            writer.finish().unwrap();
        }

        let err = service
            .import_bundle(BotBundleImportRequest {
                archive_path: zip_path,
                override_slug: Some("should-not-exist".to_string()),
                override_name: None,
            })
            .await
            .expect_err(&format!("Zip Slip case `{zip_name}` must fail"));

        assert!(
            matches!(err, BotError::PathTraversal(_)),
            "expected PathTraversal for `{zip_name}`, got {err:?}"
        );
        assert!(
            !temp.path().join("escaped.txt").exists(),
            "escaped file must not be written for `{zip_name}`"
        );
        assert!(
            !service.bots_root().join("should-not-exist").exists(),
            "bot home must not be created for `{zip_name}`"
        );
    }

    // No bot records or leftover `.tmp.*` staging directories should remain.
    assert!(service.list_bots(None).await.unwrap().is_empty());
    if service.bots_root().exists() {
        let leftovers: Vec<_> = fs::read_dir(service.bots_root())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(
            leftovers.is_empty(),
            "expected clean bots_root after failed imports, found {leftovers:?}"
        );
    }
}

#[tokio::test]
async fn watcher_debounces_changes_and_ignores_runtime_and_temp_files() {
    assert!(is_ignored_watch_path(".dimo"));
    assert!(is_ignored_watch_path(".dimo/context-state.json"));
    assert!(is_ignored_watch_path(".tmp.abc123"));
    assert!(is_ignored_watch_path("memory/topics/.tmp.abc123"));
    assert!(is_ignored_watch_path(".git/HEAD"));
    assert!(!is_ignored_watch_path("SOUL.md"));
    assert!(!is_ignored_watch_path("memory/topics/deploy.md"));

    let (_temp, _pool, service, _rx) = test_env().await;

    let bot = service
        .create_bot(CreateBotRequest {
            name: "Watch Bot".to_string(),
            slug: Some("watch-bot".to_string()),
            default_agent_id: None,
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            ..Default::default()
        })
        .await
        .expect("create_bot");

    let (watch_tx, mut watch_rx) = broadcast::channel(64);
    let _watcher = BotHomeWatcher::watch_with_debounce(
        bot.id.clone(),
        PathBuf::from(&bot.home_path),
        Duration::from_millis(200),
        watch_tx,
    )
    .expect("start BotHomeWatcher");

    // Give the OS watcher a brief moment to register.
    tokio::time::sleep(Duration::from_millis(80)).await;

    let home = Path::new(&bot.home_path);

    // Ignored writes: `.dimo/` and `.tmp.*`.
    fs::write(
        home.join(RUNTIME_STATE_DIR).join("context-state.json"),
        "{}",
    )
    .unwrap();
    fs::write(home.join(".tmp.ignored-write"), "scratch").unwrap();
    tokio::time::sleep(Duration::from_millis(320)).await;
    assert!(
        watch_rx.try_recv().is_err(),
        "ignored .dimo/ and .tmp.* writes must not emit BotHomeFileChanged"
    );

    // Rapid burst of writes to SOUL.md should coalesce into a single debounced notification.
    for idx in 0..4 {
        fs::write(home.join(SOUL_FILE), format!("# Watch Bot v{idx}\n")).unwrap();
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let event = tokio::time::timeout(Duration::from_secs(3), watch_rx.recv())
        .await
        .expect("timed out waiting for debounced watcher event")
        .expect("watcher broadcast recv");

    assert_eq!(
        event,
        BotHostEvent::BotHomeFileChanged {
            bot_id: bot.id.clone(),
            relative_path: SOUL_FILE.to_string(),
        }
    );

    // Wait briefly and verify no duplicate burst events were emitted for the same coalesced edit.
    let extra = tokio::time::timeout(Duration::from_millis(350), watch_rx.recv()).await;
    assert!(
        extra.is_err(),
        "expected burst writes to debounce into one event, got extra {extra:?}"
    );
}

#[tokio::test]
async fn delete_home_file_deletes_user_files_and_rejects_host_managed_files() {
    let (_temp, _pool, service, mut rx) = test_env().await;

    let bot = service
        .create_bot(CreateBotRequest {
            name: "File Guard Bot".to_string(),
            slug: Some("file-guard-bot".to_string()),
            ..Default::default()
        })
        .await
        .expect("create_bot");
    let _ = rx.try_recv();

    // Write a user file under collection/ and delete it.
    service
        .write_home_file(&bot.id, "collection/note.md", "# Draft\nHello\n")
        .await
        .expect("write collection/note.md");
    let _ = rx.try_recv();

    let deleted = service
        .delete_home_file(&bot.id, "collection/note.md")
        .await
        .expect("delete collection/note.md");
    assert!(deleted);
    assert!(
        !Path::new(&bot.home_path)
            .join("collection/note.md")
            .exists()
    );

    let event = rx.try_recv().expect("BotHomeFileChanged event");
    assert_eq!(
        event,
        BotHostEvent::BotHomeFileChanged {
            bot_id: bot.id.clone(),
            relative_path: "collection/note.md".to_string(),
        }
    );

    // Deleting an already-absent file returns Ok(false).
    let deleted_again = service
        .delete_home_file(&bot.id, "collection/note.md")
        .await
        .expect("delete missing file");
    assert!(!deleted_again);

    // Host-managed files must be rejected with GuardRejected.
    for protected in [
        AGENTS_BOOTSTRAP_FILE,
        CLAUDE_BOOTSTRAP_FILE,
        BOT_MANIFEST_FILE,
        MEMORY_READD_GUARD_FILE,
    ] {
        let err = service
            .delete_home_file(&bot.id, protected)
            .await
            .expect_err(&format!("expected GuardRejected for {protected}"));
        assert!(
            matches!(err, BotError::GuardRejected { .. }),
            "expected GuardRejected for {protected}, got {err:?}"
        );
    }
}

#[tokio::test]
async fn update_bot_preserves_omitted_agent_and_model_and_clears_explicit_null() {
    let (_temp, _pool, service, _rx) = test_env().await;

    let bot = service
        .create_bot(CreateBotRequest {
            name: "Partial Update Bot".to_string(),
            slug: Some("partial-update-bot".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            default_model: Some("claude-sonnet-4-5".to_string()),
            soul_markdown: None,
            memory_markdown: None,
            ..Default::default()
        })
        .await
        .expect("create_bot");

    // Partial payload omitting defaultAgentId and defaultModel must preserve both.
    let partial_req: UpdateBotRequest = serde_json::from_value(json!({
        "name": "Partial Update Bot Renamed",
        "status": "paused"
    }))
    .expect("deserialize partial UpdateBotRequest");
    assert_eq!(partial_req.default_agent_id, None);
    assert_eq!(partial_req.default_model, None);

    let preserved = service
        .update_bot(&bot.id, partial_req)
        .await
        .expect("partial update_bot");
    assert_eq!(preserved.name, "Partial Update Bot Renamed");
    assert_eq!(preserved.status, BotStatus::Paused);
    assert_eq!(preserved.default_agent_id.as_deref(), Some("claude_code"));
    assert_eq!(
        preserved.default_model.as_deref(),
        Some("claude-sonnet-4-5")
    );

    // Explicit null values clear defaultAgentId and defaultModel.
    let clear_req: UpdateBotRequest = serde_json::from_value(json!({
        "defaultAgentId": null,
        "defaultModel": null
    }))
    .expect("deserialize explicit-null UpdateBotRequest");
    assert_eq!(clear_req.default_agent_id, Some(None));
    assert_eq!(clear_req.default_model, Some(None));

    let cleared = service
        .update_bot(&bot.id, clear_req)
        .await
        .expect("clear update_bot");
    assert_eq!(cleared.default_agent_id, None);
    assert_eq!(cleared.default_model, None);
}

#[tokio::test]
async fn duplicate_bot_names_and_leftover_slug_dirs_use_unique_bot_id_directories() {
    let (_temp, _pool, service, _rx) = test_env().await;

    // Pre-create a leftover name/slug directory on disk — it must not block Bot creation.
    let leftover_dir = service.bots_root().join("release-helper");
    fs::create_dir_all(&leftover_dir).unwrap();
    fs::write(leftover_dir.join("legacy.txt"), "do not overwrite").unwrap();

    // Create two Bots with identical English names and two Bots with identical Chinese names.
    let en_a = service
        .create_bot(CreateBotRequest {
            name: "Release Helper".to_string(),
            ..Default::default()
        })
        .await
        .expect("create first Release Helper");
    let en_b = service
        .create_bot(CreateBotRequest {
            name: "Release Helper".to_string(),
            ..Default::default()
        })
        .await
        .expect("create second Release Helper");
    let zh_a = service
        .create_bot(CreateBotRequest {
            name: "代码助手".to_string(),
            ..Default::default()
        })
        .await
        .expect("create first Chinese bot");
    let zh_b = service
        .create_bot(CreateBotRequest {
            name: "代码助手".to_string(),
            ..Default::default()
        })
        .await
        .expect("create second Chinese bot");

    assert_eq!(en_a.slug, "release-helper");
    assert_eq!(en_b.slug, "release-helper-2");
    assert_eq!(zh_a.slug, "bot");
    assert_eq!(zh_b.slug, "bot-2");

    // Every Bot uses `<bots_root>/<bot_id>`, completely distinct from name/slug and leftover dirs.
    for bot in [&en_a, &en_b, &zh_a, &zh_b] {
        let expected = service.bots_root().join(&bot.id);
        assert_eq!(Path::new(&bot.home_path), expected);
        assert_eq!(service.bot_home_dir(&bot.id).unwrap(), expected);
        assert!(expected.is_dir());
    }
    assert_ne!(en_a.home_path, en_b.home_path);
    assert_ne!(zh_a.home_path, zh_b.home_path);
    assert_eq!(
        fs::read_to_string(leftover_dir.join("legacy.txt")).unwrap(),
        "do not overwrite"
    );

    // Writing to one duplicate-named Bot never affects the other.
    service
        .write_home_file(&zh_a.id, SOUL_FILE, "# 代码助手 A\n")
        .await
        .unwrap();
    service
        .write_home_file(&zh_b.id, SOUL_FILE, "# 代码助手 B\n")
        .await
        .unwrap();
    assert_eq!(
        service
            .read_home_file(&zh_a.id, SOUL_FILE)
            .await
            .unwrap()
            .content,
        "# 代码助手 A\n"
    );
    assert_eq!(
        service
            .read_home_file(&zh_b.id, SOUL_FILE)
            .await
            .unwrap()
            .content,
        "# 代码助手 B\n"
    );

    // Renaming a Bot updates bot.json and bootstrap docs without changing its stable home_path.
    let renamed = service
        .update_bot(
            &en_a.id,
            UpdateBotRequest {
                name: Some("Release Captain Renamed".to_string()),
                ..Default::default()
            },
        )
        .await
        .expect("rename bot");
    assert_eq!(renamed.home_path, en_a.home_path);
    assert_eq!(
        Path::new(&renamed.home_path),
        service.bots_root().join(&en_a.id)
    );

    // Delete keeping home dir, then recreate with the exact same name & slug -> zero collision.
    assert!(service.delete_bot(&en_a.id, false).await.unwrap());
    assert!(Path::new(&en_a.home_path).is_dir());
    let recreated = service
        .create_bot(CreateBotRequest {
            name: "Release Helper".to_string(),
            slug: Some("release-helper".to_string()),
            ..Default::default()
        })
        .await
        .expect("recreate bot with freed slug");
    assert_ne!(recreated.id, en_a.id);
    assert_eq!(
        Path::new(&recreated.home_path),
        service.bots_root().join(&recreated.id)
    );
}

#[tokio::test]
async fn legacy_home_path_remains_readable_writable_exportable_and_safely_deletable() {
    let temp = tempfile::tempdir().expect("tempdir");
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory sqlite pool");
    ensure_bot_v2_schema(&pool)
        .await
        .expect("ensure_bot_v2_schema");

    // Simulate a pre-migration legacy Bot living in `~/.dimo/bots/legacy-ops` while the new
    // configured data dir (`<temp>/custom-data/bots`) has not even been created yet!
    let legacy_bots_root = temp.path().join("legacy-home").join(".dimo").join("bots");
    let legacy_bot_dir = legacy_bots_root.join("legacy-ops");
    fs::create_dir_all(legacy_bot_dir.join(COLLECTION_DIR)).unwrap();
    fs::write(
        legacy_bot_dir.join(SOUL_FILE),
        "# Legacy Ops\nExisting soul.\n",
    )
    .unwrap();
    fs::write(legacy_bot_dir.join(MEMORY_FILE), "# Legacy Memory\n").unwrap();
    fs::write(
        legacy_bot_dir.join(CONNECTORS_FILE),
        r#"{"schemaVersion":1,"bindings":[]}"#,
    )
    .unwrap();

    let new_data_dir = temp.path().join("custom-data");
    let new_bots_root = bots_root_for_data_dir(&new_data_dir);
    assert!(!new_bots_root.exists());

    let legacy_row = BotDb::insert(
        &pool,
        NewBotRow {
            id: "legacy-bot-1".to_string(),
            slug: "legacy-ops".to_string(),
            name: "Legacy Ops".to_string(),
            home_path: legacy_bot_dir.to_string_lossy().into_owned(),
            default_agent_id: Some("claude_code".to_string()),
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("insert legacy bot row");

    let service = FsBotHomeService::new(pool.clone(), new_bots_root.clone())
        .with_legacy_bots_roots(vec![legacy_bots_root.clone()]);

    // 1. Read, list, write, and update all work seamlessly on the legacy path.
    let files = service
        .list_home_files(&legacy_row.id, None)
        .await
        .expect("list legacy home files");
    assert!(files.iter().any(|entry| entry.relative_path == SOUL_FILE));

    let soul = service
        .read_home_file(&legacy_row.id, SOUL_FILE)
        .await
        .expect("read legacy SOUL.md");
    assert!(soul.content.contains("Existing soul."));

    service
        .write_home_file(&legacy_row.id, "collection/note.md", "legacy write ok")
        .await
        .expect("write inside legacy home");
    assert_eq!(
        fs::read_to_string(legacy_bot_dir.join("collection/note.md")).unwrap(),
        "legacy write ok"
    );

    let updated = service
        .update_bot(
            &legacy_row.id,
            UpdateBotRequest {
                name: Some("Legacy Ops Updated".to_string()),
                ..Default::default()
            },
        )
        .await
        .expect("update legacy bot");
    assert_eq!(updated.home_path, legacy_row.home_path);
    assert!(legacy_bot_dir.join(BOT_MANIFEST_FILE).is_file());

    // 2. Exporting a legacy Bot works; importing it creates the new Bot under `<data_dir>/bots/<new_id>`.
    let bundle_path = temp.path().join("legacy-export.dimo-bot.zip");
    service
        .export_bundle(&legacy_row.id, &bundle_path)
        .await
        .expect("export legacy bundle");

    // Delete legacy Bot WITH delete_home_dir = true BEFORE new_bots_root even exists!
    assert!(!new_bots_root.exists());
    assert!(
        service
            .delete_bot(&legacy_row.id, true)
            .await
            .expect("delete legacy bot with home dir")
    );
    assert!(
        !legacy_bot_dir.exists(),
        "legacy bot home directory should be deleted"
    );
    assert!(
        BotDb::get_by_id(&pool, &legacy_row.id)
            .await
            .unwrap()
            .is_none()
    );

    // Importing the exported bundle lands in `<new_data_dir>/bots/<imported.id>` (not slug, not legacy).
    let imported = service
        .import_bundle(BotBundleImportRequest {
            archive_path: bundle_path,
            override_slug: Some("legacy-ops".to_string()),
            override_name: None,
        })
        .await
        .expect("import exported legacy bundle");
    assert_eq!(
        Path::new(&imported.home_path),
        new_bots_root.join(&imported.id)
    );
    assert_ne!(
        Path::new(&imported.home_path),
        new_bots_root.join(&imported.slug)
    );

    // 3. Safety guard: a directory outside both active and legacy roots is refused BEFORE deleting DB row.
    let outside_dir = temp.path().join("unrelated-user-folder");
    fs::create_dir_all(&outside_dir).unwrap();
    let outside_row = BotDb::insert(
        &pool,
        NewBotRow {
            id: "outside-bot".to_string(),
            slug: "outside-bot".to_string(),
            name: "Outside Bot".to_string(),
            home_path: outside_dir.to_string_lossy().into_owned(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("insert outside bot row");

    let err = service
        .delete_bot(&outside_row.id, true)
        .await
        .expect_err("deleting outside directory must fail");
    assert!(matches!(err, BotError::PathTraversal(_)));
    assert!(outside_dir.is_dir(), "outside dir must never be deleted");
    assert!(
        BotDb::get_by_id(&pool, &outside_row.id)
            .await
            .unwrap()
            .is_some(),
        "DB row must not be half-deleted when path validation rejects delete_home_dir"
    );
}

#[test]
fn default_bots_root_follows_configured_dimo_data_dir() {
    let custom_data_dir = PathBuf::from("/tmp/dimo-custom-data-dir");
    assert_eq!(
        bots_root_for_data_dir(&custom_data_dir),
        custom_data_dir.join("bots")
    );
    assert_eq!(
        default_bots_root().expect("default_bots_root"),
        utils::assets::host_data_dir().join("bots")
    );
}

#[tokio::test]
async fn skill_projection_dirs_are_hidden_from_listing_watcher_and_bundle_export() {
    let (temp, _pool, service, _rx) = test_env().await;

    let bot = service
        .create_bot(CreateBotRequest {
            name: "Skillful Bot".to_string(),
            slug: Some("skillful-bot".to_string()),
            default_agent_id: Some("claude_code".to_string()),
            default_model: None,
            soul_markdown: None,
            memory_markdown: None,
            avatar_json: None,
            is_supervisor: None,
            skip_bootstrap_greeting: false,
            ..Default::default()
        })
        .await
        .expect("create bot");
    let home = PathBuf::from(&bot.home_path);

    // Add a per-Bot custom skill and refresh bootstrap docs.
    service
        .write_home_file(
            &bot.id,
            "skills/code-audit/SKILL.md",
            "---\nname: code-audit\ndescription: Audit PRs thoroughly.\n---\n\n# Audit\n",
        )
        .await
        .unwrap();
    let manifest: BotManifest =
        serde_json::from_str(&fs::read_to_string(home.join(BOT_MANIFEST_FILE)).unwrap()).unwrap();
    render_bootstrap_files(&home, &manifest, &[]).unwrap();

    let agents_md = fs::read_to_string(home.join(AGENTS_BOOTSTRAP_FILE)).unwrap();
    assert!(agents_md.contains("dimo-bot"));
    assert!(agents_md.contains("code-audit"));
    assert!(agents_md.contains("Audit PRs thoroughly."));
    assert!(
        !agents_md.contains("## Operating Rules"),
        "bootstrap docs should delegate rules to dimo-bot Skill instead of duplicating Operating Rules"
    );

    // Simulate Host skill projection dirs inside Bot Home.
    for dot in [".agents", ".claude"] {
        let projected_skill = home.join(dot).join("skills/dimo-bot");
        fs::create_dir_all(&projected_skill).unwrap();
        fs::write(
            home.join(dot)
                .join(crate::home::BOT_SKILL_PROJECTION_MARKER),
            "dimo-bot-home-skill-projection\n",
        )
        .unwrap();
        fs::write(projected_skill.join("SKILL.md"), "# dimo-bot\n").unwrap();
    }

    // 1. list_home_files hides projected dot-dirs while keeping `skills/`.
    let entries = service.list_home_files(&bot.id, None).await.unwrap();
    let paths: Vec<&str> = entries.iter().map(|e| e.relative_path.as_str()).collect();
    assert!(paths.contains(&"skills"));
    assert!(!paths.contains(&".agents"));
    assert!(!paths.contains(&".claude"));

    // 2. Watcher ignores projected dot-dirs.
    assert!(is_ignored_watch_path(".agents/skills/dimo-bot/SKILL.md"));
    assert!(is_ignored_watch_path(".claude/skills/dimo-bot/SKILL.md"));
    assert!(!is_ignored_watch_path("skills/code-audit/SKILL.md"));

    // 3. Bundle export includes `skills/code-audit/SKILL.md` and excludes `.agents` / `.claude`.
    let zip_path = temp.path().join("skillful.dimo-bot.zip");
    service.export_bundle(&bot.id, &zip_path).await.unwrap();
    let file = fs::File::open(&zip_path).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    let mut names = Vec::new();
    for i in 0..archive.len() {
        names.push(archive.by_index(i).unwrap().name().to_string());
    }
    assert!(names.iter().any(|n| n == "skills/code-audit/SKILL.md"));
    assert!(!names.iter().any(|n| n.starts_with(".agents/")));
    assert!(!names.iter().any(|n| n.starts_with(".claude/")));
}
