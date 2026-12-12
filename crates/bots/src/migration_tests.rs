use std::str::FromStr;

use api_types::bot_v2::ConnectorBindingKind;
use db::models::bot_v2::{BotDb, ConnectorAccountDb, GroupSpaceV2Db, ensure_bot_v2_schema};
use services::vault::MemoryVault;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::*;
use crate::{
    connectors::UpsertConnectorBindingInput,
    home::{
        AGENTS_BOOTSTRAP_FILE, CLAUDE_BOOTSTRAP_FILE, CONNECTORS_FILE,
        HOST_MANAGED_BOOTSTRAP_MARKER, SOUL_FILE,
    },
};

async fn setup_legacy_fixture_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("memory sqlite pool");
    ensure_bot_v2_schema(&pool).await.expect("bot v2 schema");

    sqlx::query(
        "CREATE TABLE collaboration_members (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            avatar TEXT,
            role_id TEXT,
            agent TEXT,
            model TEXT,
            persona_prompt TEXT,
            is_supervisor INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );
        CREATE TABLE collaboration_threads (
            id TEXT PRIMARY KEY NOT NULL,
            kind TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            workspace_id TEXT,
            created_at TEXT NOT NULL
        );
        CREATE TABLE collaboration_thread_members (
            thread_id TEXT NOT NULL,
            member_id TEXT NOT NULL,
            conversation_id TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'active',
            joined_at TEXT NOT NULL
        );
        CREATE TABLE collaboration_spaces (
            id TEXT PRIMARY KEY NOT NULL,
            workspace_id TEXT NOT NULL,
            name TEXT NOT NULL,
            created_by_conversation_id TEXT,
            lead_member_id TEXT,
            created_at TEXT NOT NULL
        );
        CREATE TABLE collaboration_space_members (
            space_id TEXT NOT NULL,
            member_id TEXT NOT NULL,
            conversation_id TEXT,
            nickname TEXT NOT NULL,
            kind TEXT NOT NULL,
            visible_to_agents INTEGER NOT NULL
        );",
    )
    .execute(&pool)
    .await
    .expect("create legacy tables");

    sqlx::query(
        "INSERT INTO collaboration_members
            (id, name, role_id, agent, model, persona_prompt, is_supervisor, created_at)
         VALUES
            ('bot-ops', 'Ops Captain', NULL, 'claude_code', 'claude-sonnet-4-5', 'Guard production deploys and triage alerts.', 1, '2026-10-01T00:00:00Z'),
            ('bot-qa', 'QA Analyst', NULL, 'codex', 'gpt-5', 'Verify edge cases before release.', 0, '2026-10-02T00:00:00Z');
         INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at)
         VALUES
            ('direct:bot-ops', 'direct', 'Ops Captain', 'ws-1', '2026-10-01T00:00:00Z'),
            ('direct:bot-qa', 'direct', 'QA Analyst', 'ws-1', '2026-10-02T00:00:00Z'),
            ('grp-launch', 'group', 'Launch Council', 'ws-1', '2026-10-03T00:00:00Z');
         INSERT INTO collaboration_thread_members (thread_id, member_id, conversation_id, status, joined_at)
         VALUES
            ('direct:bot-ops', 'bot-ops', 'conv-ops-direct', 'active', '2026-10-01T00:00:00Z'),
            ('direct:bot-qa', 'bot-qa', 'conv-qa-direct', 'active', '2026-10-02T00:00:00Z'),
            ('grp-launch', 'bot-ops', 'conv-launch-ops', 'active', '2026-10-03T00:00:00Z'),
            ('grp-launch', 'bot-qa', 'conv-launch-qa', 'active', '2026-10-03T00:00:00Z');
         INSERT INTO collaboration_spaces (id, workspace_id, name, created_by_conversation_id, lead_member_id, created_at)
         VALUES
            ('grp-launch', 'ws-1', 'Launch Council', 'conv-launch-ops', 'bot-qa', '2026-10-03T00:00:00Z');
         INSERT INTO collaboration_space_members (space_id, member_id, conversation_id, nickname, kind, visible_to_agents)
         VALUES
            ('grp-launch', 'bot-ops', 'conv-launch-ops', 'Ops Captain', 'agent', 1),
            ('grp-launch', 'bot-qa', 'conv-launch-qa', 'QA Analyst', 'agent', 1);",
    )
    .execute(&pool)
    .await
    .expect("seed legacy fixture rows");

    pool
}

#[tokio::test]
async fn full_filesystem_sqlite_vault_migration_and_idempotent_reruns() {
    let pool = setup_legacy_fixture_pool().await;
    let vault = Arc::new(MemoryVault::new());
    let tmp = tempfile::tempdir().expect("tempdir");

    let legacy_spaces = tmp.path().join("spaces");
    let bots_root = tmp.path().join("bots");
    let groups_root = tmp.path().join("groups");

    // Seed legacy Bot Home files under ~/.dimo/spaces/direct_bot-ops/
    let legacy_ops_dir = legacy_spaces.join("direct_bot-ops");
    fs::create_dir_all(legacy_ops_dir.join("topics")).expect("legacy topics");
    fs::create_dir_all(legacy_ops_dir.join("collection/runbooks")).expect("legacy collection");
    fs::write(
        legacy_ops_dir.join("MEMORY.md"),
        "# Ops Memory\n\n- Always verify staging health before prod cutover.\n",
    )
    .expect("write legacy memory");
    fs::write(
        legacy_ops_dir.join("topics/deploys.md"),
        "# Deploy Notes\n- Rollback within 5 minutes.\n",
    )
    .expect("write legacy topic");
    fs::write(
        legacy_ops_dir.join("collection/runbooks/p0.md"),
        "# P0 Runbook\nPage on-call immediately.\n",
    )
    .expect("write legacy collection");

    // Seed legacy Group space files under ~/.dimo/spaces/grp-launch/
    let legacy_grp_dir = legacy_spaces.join("grp-launch");
    fs::create_dir_all(legacy_grp_dir.join("topics")).expect("legacy group topics");
    fs::write(
        legacy_grp_dir.join("MEMORY.md"),
        "# Launch Council Memory\n- Freeze window starts Friday 18:00 UTC.\n",
    )
    .expect("write legacy group memory");
    fs::write(
        legacy_grp_dir.join("topics/checklist.md"),
        "# Release Checklist\n- Verify migrations.\n",
    )
    .expect("write legacy group topic");

    // Seed legacy global MCP/IM config JSON containing plaintext secrets.
    let gh_secret = "ghp_legacy_super_secret_token_987654321";
    let feishu_secret = "feishu_app_secret_xyz_123456";
    let legacy_config_path = tmp.path().join("legacy-connectors.json");
    fs::write(
        &legacy_config_path,
        serde_json::to_string_pretty(&json!({
            "mcpServers": {
                "github": {
                    "url": "https://api.github.com/mcp",
                    "headers": {
                        "Authorization": format!("Bearer {gh_secret}")
                    }
                }
            },
            "imChannels": [
                {
                    "id": "feishu-oncall",
                    "platform": "feishu",
                    "name": "On-Call Feishu",
                    "appId": "cli_12345",
                    "appSecret": feishu_secret
                }
            ]
        }))
        .expect("serialize config"),
    )
    .expect("write legacy config");

    let config = BotV2MigrationConfig::new(&legacy_spaces, &bots_root, &groups_root)
        .with_legacy_connectors_config_path(&legacy_config_path);
    let migrator = DefaultBotV2Migrator::new(pool.clone(), vault.clone(), config);

    // 1. Dry-run leaves filesystem, SQLite, and Vault completely untouched.
    let dry = migrator.dry_run().await.expect("dry run");
    assert!(dry.dry_run);
    assert_eq!(dry.migrated_bots, 2);
    assert_eq!(dry.migrated_groups, 1);
    assert_eq!(dry.migrated_connector_accounts, 2);
    assert!(dry.needs_connector_inheritance_selection);
    assert!(!bots_root.exists());
    assert!(vault.list_keys().await.expect("vault keys").is_empty());

    // 2. Live migration pass.
    let report = migrator
        .migrate_legacy_bots_and_groups()
        .await
        .expect("live migration");
    assert!(!report.dry_run);
    assert!(!report.already_migrated);
    assert_eq!(report.migrated_bots, 2);
    assert_eq!(report.migrated_groups, 1);
    assert_eq!(report.migrated_connector_accounts, 2);
    assert!(report.needs_connector_inheritance_selection);
    assert!(report.copied_files >= 4);

    // Verify Bot Home canonical structure & copied assets.
    let ops_bot = BotDb::get_by_id(&pool, "bot-ops")
        .await
        .expect("get ops bot")
        .expect("ops bot exists");
    let ops_home = PathBuf::from(&ops_bot.home_path);
    assert_eq!(ops_home, bots_root.join("bot-ops"));

    let soul = fs::read_to_string(ops_home.join(SOUL_FILE)).expect("read SOUL.md");
    assert!(soul.contains("Guard production deploys and triage alerts."));
    assert!(soul.contains("## Never"));

    let memory = fs::read_to_string(ops_home.join(MEMORY_FILE)).expect("read MEMORY.md");
    assert!(memory.contains("Always verify staging health before prod cutover."));

    let topic =
        fs::read_to_string(ops_home.join("memory/topics/deploys.md")).expect("read migrated topic");
    assert!(topic.contains("Rollback within 5 minutes."));

    let runbook = fs::read_to_string(ops_home.join("collection/runbooks/p0.md"))
        .expect("read migrated collection");
    assert!(runbook.contains("Page on-call immediately."));

    let agents_md =
        fs::read_to_string(ops_home.join(AGENTS_BOOTSTRAP_FILE)).expect("read AGENTS.md");
    let claude_md =
        fs::read_to_string(ops_home.join(CLAUDE_BOOTSTRAP_FILE)).expect("read CLAUDE.md");
    assert!(agents_md.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
    assert!(claude_md.starts_with(HOST_MANAGED_BOOTSTRAP_MARKER));
    assert!(agents_md.contains("Ops Captain"));

    // Verify Group Home assets.
    let group = GroupSpaceV2Db::get_by_id(&pool, "grp-launch")
        .await
        .expect("get group")
        .expect("group exists");
    let group_home = PathBuf::from(&group.home_path);
    assert!(group_home.join(GROUP_MANIFEST_FILE).is_file());
    let group_memory =
        fs::read_to_string(group_home.join(GROUP_MEMORY_FILE)).expect("read group memory");
    assert!(group_memory.contains("Freeze window starts Friday 18:00 UTC."));
    assert!(group_home.join("memory/topics/checklist.md").is_file());

    // Verify Vault secrets & ZERO plaintext leakage in SQLite or connectors.json.
    let accounts = ConnectorAccountDb::list(&pool, None)
        .await
        .expect("list connector accounts");
    assert_eq!(accounts.len(), 2);

    let gh_account = accounts
        .iter()
        .find(|a| a.provider == "github")
        .expect("github account");
    let feishu_account = accounts
        .iter()
        .find(|a| a.provider == "feishu")
        .expect("feishu account");

    let vault_gh = vault
        .get_secret(&gh_account.vault_key)
        .await
        .expect("read gh secret")
        .expect("gh secret stored in vault");
    assert!(vault_gh.contains(gh_secret));
    let vault_feishu = vault
        .get_secret(&feishu_account.vault_key)
        .await
        .expect("read feishu secret")
        .expect("feishu secret stored in vault");
    assert!(vault_feishu.contains(feishu_secret));

    let sqlite_dump: Vec<String> = sqlx::query_scalar(
        "SELECT id || '|' || provider || '|' || label || '|' || vault_key FROM connector_accounts",
    )
    .fetch_all(&pool)
    .await
    .expect("dump connector accounts");
    for row in &sqlite_dump {
        assert!(
            !row.contains(gh_secret),
            "SQLite must not contain GitHub secret"
        );
        assert!(
            !row.contains(feishu_secret),
            "SQLite must not contain Feishu secret"
        );
    }
    let connectors_json =
        fs::read_to_string(ops_home.join(CONNECTORS_FILE)).expect("read connectors.json");
    assert!(!connectors_json.contains(gh_secret));
    assert!(!connectors_json.contains(feishu_secret));

    // 3. Customize SOUL.md and re-run migration -> must be strictly idempotent & preserve SOUL.md edits.
    let custom_soul = "# Ops Captain\n\nCustom post-migration soul edits.\n";
    fs::write(ops_home.join(SOUL_FILE), custom_soul).expect("edit SOUL.md");

    let rerun = migrator
        .migrate_legacy_bots_and_groups()
        .await
        .expect("idempotent rerun");
    assert!(rerun.already_migrated);
    assert_eq!(rerun.migrated_bots, 0);
    assert_eq!(rerun.skipped_bots, 2);
    assert_eq!(rerun.migrated_groups, 0);
    assert_eq!(rerun.skipped_groups, 1);
    assert_eq!(rerun.migrated_connector_accounts, 0);
    assert_eq!(rerun.skipped_connector_accounts, 2);
    assert_eq!(rerun.copied_files, 0);
    assert!(rerun.needs_connector_inheritance_selection);

    let soul_after =
        fs::read_to_string(ops_home.join(SOUL_FILE)).expect("read SOUL.md after rerun");
    assert_eq!(
        soul_after, custom_soul,
        "custom SOUL.md edits must be preserved"
    );

    // 4. Binding a migrated account clears needs_connector_inheritance_selection.
    let connector_svc = DefaultBotConnectorService::new(pool.clone(), vault.clone());
    connector_svc
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: ops_bot.id.clone(),
            binding_id: "github-mcp".to_string(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(gh_account.id.clone()),
            config_json: json!({ "provider": "github" }),
            allowed_tools: vec![],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("bind migrated connector");

    assert!(
        !migrator
            .needs_connector_inheritance_selection()
            .await
            .expect("check inheritance needed")
    );
}

#[tokio::test]
async fn mark_connector_inheritance_resolved_clears_prompt_even_when_skipped() {
    let pool = setup_legacy_fixture_pool().await;
    let vault = Arc::new(MemoryVault::new());
    let tmp = tempfile::tempdir().expect("tempdir");

    let config = BotV2MigrationConfig::new(
        tmp.path().join("spaces"),
        tmp.path().join("bots"),
        tmp.path().join("groups"),
    )
    .with_legacy_connectors(vec![LegacyConnectorCredential {
        legacy_id: Some("mcp:linear".into()),
        provider: "linear".into(),
        label: "Team Linear".into(),
        auth_kind: ConnectorAuthKind::ApiKey,
        secret_payload: json!({ "apiKey": "lin_api_secret_123" }),
    }]);
    let migrator = DefaultBotV2Migrator::new(pool, vault, config);

    let report = migrator
        .migrate_legacy_bots_and_groups()
        .await
        .expect("migrate");
    assert!(report.needs_connector_inheritance_selection);

    migrator
        .mark_connector_inheritance_resolved()
        .await
        .expect("mark resolved");

    let after = migrator
        .migrate_legacy_bots_and_groups()
        .await
        .expect("rerun after skip");
    assert!(!after.needs_connector_inheritance_selection);
}

#[tokio::test]
async fn dry_run_on_fresh_legacy_db_without_bot_v2_tables_succeeds() {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite options")
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("connect sqlite");

    // Fresh legacy DB with ONLY legacy collaboration tables (no `bots`, no `connector_accounts`,
    // no `bot_connector_bindings`, no `bot_v2_migration_state`).
    sqlx::query(
        "CREATE TABLE collaboration_members (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL
        );
        INSERT INTO collaboration_members (id, name) VALUES ('legacy-m1', 'Legacy Bot');",
    )
    .execute(&pool)
    .await
    .expect("seed legacy table");

    let vault = Arc::new(MemoryVault::new());
    let tmp = tempfile::tempdir().expect("tempdir");
    let config = BotV2MigrationConfig::new(
        tmp.path().join("spaces"),
        tmp.path().join("bots"),
        tmp.path().join("groups"),
    )
    .with_legacy_connectors(vec![LegacyConnectorCredential {
        legacy_id: Some("mcp:github".into()),
        provider: "github".into(),
        label: "GitHub".into(),
        auth_kind: ConnectorAuthKind::ApiKey,
        secret_payload: json!({ "token": "ghp_dryrun_test" }),
    }]);
    let migrator = DefaultBotV2Migrator::new(pool.clone(), vault, config);

    let report = migrator
        .dry_run()
        .await
        .expect("dry_run must not crash when connector_accounts table does not exist");
    assert!(report.dry_run);
    assert_eq!(report.migrated_bots, 1);
    assert_eq!(report.migrated_connector_accounts, 1);
    assert!(report.needs_connector_inheritance_selection);
}

#[tokio::test]
async fn failed_vault_or_fs_phase_does_not_write_completed_marker() {
    let pool = setup_legacy_fixture_pool().await;
    let vault = Arc::new(MemoryVault::new());
    let tmp = tempfile::tempdir().expect("tempdir");

    // Place a regular file where `bots` root directory must be created so FS phase fails.
    let blocking_bots_root = tmp.path().join("bots-file-blocker");
    fs::write(&blocking_bots_root, "not-a-dir").unwrap();

    let config = BotV2MigrationConfig::new(
        tmp.path().join("spaces"),
        blocking_bots_root,
        tmp.path().join("groups"),
    );
    let migrator = DefaultBotV2Migrator::new(pool.clone(), vault, config);

    let err = migrator
        .migrate_legacy_bots_and_groups()
        .await
        .expect_err("migration must fail when bots_root is a file");
    assert!(matches!(err, BotError::Io(_)));

    let marker = get_migration_mapping(
        &pool,
        MigrationEntityKind::Run,
        db::bot_v2_migration::MIGRATION_RUN_MARKER_KEY,
    )
    .await
    .expect("query marker");
    assert!(
        marker.is_none(),
        "failed migration must not prematurely mark MIGRATION_RUN_MARKER_KEY completed"
    );
}
