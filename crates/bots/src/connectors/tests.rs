use std::{fs, str::FromStr, sync::Arc};

use api_types::bot_v2::{
    BotHostEvent, BotStatus, ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind,
    ConnectorOwnerKind, WhoCanAskConfig, WhoCanAskPolicy,
};
use db::models::bot_v2::{BotDb, NewBotRow, ensure_bot_v2_schema};
use serde_json::json;
use services::vault::{CredentialVault, MemoryVault};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tokio::sync::broadcast;

use super::*;
use crate::{error::BotError, home::CONNECTORS_FILE};

async fn test_pool() -> SqlitePool {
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
        .expect("bot_v2 migration sql");
    pool
}

async fn insert_test_bot(pool: &SqlitePool, id: &str, slug: &str, home_dir: &std::path::Path) {
    fs::create_dir_all(home_dir).expect("create bot home dir");
    BotDb::insert(
        pool,
        NewBotRow {
            id: id.to_string(),
            slug: slug.to_string(),
            name: format!("Bot {slug}"),
            home_path: home_dir.to_string_lossy().into_owned(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("insert bot");
}

#[tokio::test]
async fn save_account_keeps_secrets_only_in_vault_and_metadata_in_sqlite() {
    let pool = test_pool().await;
    let vault = Arc::new(MemoryVault::new());
    let service = DefaultBotConnectorService::new(pool.clone(), vault.clone());

    let raw_secret = "ghp_1234567890abcdefghijklmnopQRSTUV";
    let account = service
        .save_account(SaveConnectorAccountInput {
            id: Some("acc-gh-1".into()),
            provider: "github".into(),
            label: "Work GitHub".into(),
            auth_kind: ConnectorAuthKind::Oauth,
            status: ConnectorAccountStatus::Active,
            secret_payload: Some(json!(raw_secret)),
        })
        .await
        .expect("save account");

    assert_eq!(account.id, "acc-gh-1");
    assert_eq!(account.provider, "github");
    assert_eq!(account.vault_key, "dimo:connector:github:acc-gh-1");
    assert_eq!(
        vault
            .get_secret(&account.vault_key)
            .await
            .expect("vault read")
            .as_deref(),
        Some(raw_secret)
    );

    // Ensure raw SQLite row contains zero secret material.
    let serialized_row: String = sqlx::query_scalar(
        "SELECT id || '|' || provider || '|' || label || '|' || vault_key || '|' || auth_kind || '|' || status
         FROM connector_accounts WHERE id = ?",
    )
    .bind("acc-gh-1")
    .fetch_one(&pool)
    .await
    .expect("select raw sqlite row");
    assert!(
        !serialized_row.contains(raw_secret),
        "SQLite must never store secret payload"
    );

    let listed = service.list_accounts(Some("github")).await.expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "acc-gh-1");
}

#[tokio::test]
async fn bidirectional_connectors_json_sync_and_accept_offer_emit_events() {
    let pool = test_pool().await;
    let vault = Arc::new(MemoryVault::new());
    let (tx, mut rx) = broadcast::channel(16);
    let service = DefaultBotConnectorService::with_event_sender(pool.clone(), vault, tx);

    let tmp = tempfile::tempdir().expect("tempdir");
    let bot_home = tmp.path().join("ops-bot");
    insert_test_bot(&pool, "bot-1", "ops-bot", &bot_home).await;

    let account = service
        .save_account(SaveConnectorAccountInput {
            id: Some("acc-1".into()),
            provider: "github".into(),
            label: "GitHub".into(),
            auth_kind: ConnectorAuthKind::ApiKey,
            status: ConnectorAccountStatus::Active,
            secret_payload: Some(json!("ghp_secret_value_1234567890abcdef")),
        })
        .await
        .expect("save account");

    // 1. accept_offer creates binding, writes connectors.json, and emits BotHostEvent.
    let accepted = service
        .accept_offer(AcceptConnectorOfferInput {
            bot_id: "bot-1".into(),
            offer_id: "offer-42".into(),
            binding_id: "github-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: Some(account.id.clone()),
            allowed_tools: vec!["list_issues".into(), "get_pr".into()],
            inheritable_by_workers: true,
        })
        .await
        .expect("accept offer");

    assert_eq!(accepted.binding_id, "github-mcp");
    assert_eq!(
        accepted.config_json.get("acceptedOfferId"),
        Some(&json!("offer-42"))
    );

    let evt = rx.recv().await.expect("receive event");
    assert_eq!(
        evt,
        BotHostEvent::BotConnectorBindingsChanged {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-1".into(),
        }
    );

    // connectors.json must exist on disk and match SQLite without any secret material.
    let connectors_path = bot_home.join(CONNECTORS_FILE);
    let raw_file = fs::read_to_string(&connectors_path).expect("read connectors.json");
    assert!(!raw_file.contains("ghp_secret_value"));
    let parsed_doc = read_connectors_file(&connectors_path)
        .expect("parse connectors.json")
        .expect("file exists");
    assert_eq!(parsed_doc.bindings.len(), 1);
    assert_eq!(parsed_doc.bindings[0].binding_id, "github-mcp");

    // 2. Edit connectors.json directly (add a second binding and remove the first), then sync -> DB.
    let updated_doc = json!({
        "schemaVersion": 1,
        "bindings": [
            {
                "bindingId": "linear-mcp",
                "connectorKind": "mcp_server",
                "accountId": account.id,
                "config": { "endpoint": "https://mcp.linear.app/sse" },
                "allowedTools": ["list_tickets"],
                "inheritableByWorkers": false,
                "enabled": true
            }
        ]
    });
    fs::write(
        &connectors_path,
        serde_json::to_string_pretty(&updated_doc).unwrap(),
    )
    .expect("write edited connectors.json");

    let synced = service
        .sync_connectors_file_to_db(ConnectorOwnerKind::Bot, "bot-1")
        .await
        .expect("sync file to db");
    assert_eq!(synced.len(), 1);
    assert_eq!(synced[0].binding_id, "linear-mcp");

    let evt2 = rx.recv().await.expect("receive sync event");
    assert_eq!(
        evt2,
        BotHostEvent::BotConnectorBindingsChanged {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-1".into(),
        }
    );

    // 3. delete_binding removes from DB and updates connectors.json atomically.
    let deleted = service
        .delete_binding(ConnectorOwnerKind::Bot, "bot-1", "linear-mcp")
        .await
        .expect("delete binding");
    assert!(deleted);

    let after_delete = read_connectors_file(&connectors_path)
        .expect("read connectors.json after delete")
        .expect("file still present");
    assert!(after_delete.bindings.is_empty());
}

#[tokio::test]
async fn connectors_json_with_plaintext_secrets_is_rejected() {
    let pool = test_pool().await;
    let vault = Arc::new(MemoryVault::new());
    let service = DefaultBotConnectorService::new(pool.clone(), vault);

    let tmp = tempfile::tempdir().expect("tempdir");
    let bot_home = tmp.path().join("sec-bot");
    insert_test_bot(&pool, "bot-sec", "sec-bot", &bot_home).await;
    let connectors_path = bot_home.join(CONNECTORS_FILE);

    // Case 1: Provider token detected by SecretScanner::scan_text (even under an arbitrary field name).
    let with_provider_token = json!({
        "schemaVersion": 1,
        "bindings": [{
            "bindingId": "github-mcp",
            "connectorKind": "mcp_server",
            "config": {
                "endpoint": "https://api.github.com/mcp",
                "customNote": "ghp_1234567890abcdefghijklmnopQRSTUV"
            },
            "enabled": true
        }]
    });
    fs::write(
        &connectors_path,
        serde_json::to_string_pretty(&with_provider_token).unwrap(),
    )
    .unwrap();
    let err = service
        .sync_connectors_file_to_db(ConnectorOwnerKind::Bot, "bot-sec")
        .await
        .expect_err("must reject provider secret token");
    assert!(
        matches!(err, BotError::SecretDetected { .. }),
        "expected SecretDetected, got {err:?}"
    );

    // Case 2: Forbidden plaintext secret field (even a short string that wouldn't trigger entropy).
    let with_forbidden_field = json!({
        "schemaVersion": 1,
        "bindings": [{
            "bindingId": "custom-mcp",
            "connectorKind": "mcp_server",
            "config": {
                "endpoint": "https://mcp.example.com",
                "headers": {
                    "Authorization": "Bearer short-raw"
                }
            },
            "enabled": true
        }]
    });
    fs::write(
        &connectors_path,
        serde_json::to_string_pretty(&with_forbidden_field).unwrap(),
    )
    .unwrap();
    let err2 = service
        .sync_connectors_file_to_db(ConnectorOwnerKind::Bot, "bot-sec")
        .await
        .expect_err("must reject forbidden Authorization header field");
    assert!(
        matches!(err2, BotError::SecretDetected { .. }),
        "expected SecretDetected, got {err2:?}"
    );

    // Case 3: Plaintext apiKey passed via upsert_binding is also rejected.
    let err3 = service
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-sec".into(),
            binding_id: "bad-mcp".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": "https://mcp.example.com", "apiKey": "plain-123" }),
            allowed_tools: vec![],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect_err("upsert_binding must reject plaintext apiKey");
    assert!(
        matches!(err3, BotError::SecretDetected { .. }),
        "expected SecretDetected, got {err3:?}"
    );
}

#[tokio::test]
async fn authorize_tool_call_enforces_bot_isolation_allowlist_and_worker_grants() {
    let pool = test_pool().await;
    let vault = Arc::new(MemoryVault::new());
    let service = DefaultBotConnectorService::new(pool, vault);

    // Bind mcp-x to bot-a (inheritable by workers, restricted tool list).
    service
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "mcp-x".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": "http://127.0.0.1:9999/mcp" }),
            allowed_tools: vec!["list_issues".into()],
            inheritable_by_workers: true,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("upsert mcp-x");

    // Bind mcp-non-inheritable to bot-a (inheritable_by_workers = false).
    service
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "mcp-private".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({ "endpoint": "http://127.0.0.1:9999/mcp" }),
            allowed_tools: vec!["*".into()],
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        })
        .await
        .expect("upsert mcp-private");

    // Disabled binding on bot-a.
    service
        .upsert_binding(UpsertConnectorBindingInput {
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-a".into(),
            binding_id: "mcp-disabled".into(),
            connector_kind: ConnectorBindingKind::McpServer,
            account_id: None,
            config_json: json!({}),
            allowed_tools: vec!["*".into()],
            inheritable_by_workers: true,
            who_can_ask: None,
            enabled: false,
        })
        .await
        .expect("upsert mcp-disabled");

    // Coordinator bot-a allowed for allowlisted tool.
    service
        .authorize_tool_call(AuthorizedToolCallCheck {
            bot_id: "bot-a".into(),
            binding_id: "mcp-x".into(),
            tool_name: "list_issues".into(),
            is_worker: false,
            worker_connector_grants: vec![],
        })
        .await
        .expect("bot-a coordinator should be authorized");

    // Coordinator bot-a denied for tool not in allowlist.
    assert!(matches!(
        service
            .authorize_tool_call(AuthorizedToolCallCheck {
                bot_id: "bot-a".into(),
                binding_id: "mcp-x".into(),
                tool_name: "delete_repo".into(),
                is_worker: false,
                worker_connector_grants: vec![],
            })
            .await,
        Err(BotError::UnauthorizedConnector { .. })
    ));

    // Coordinator bot-b denied for bot-a's binding.
    assert!(matches!(
        service
            .authorize_tool_call(AuthorizedToolCallCheck {
                bot_id: "bot-b".into(),
                binding_id: "mcp-x".into(),
                tool_name: "list_issues".into(),
                is_worker: false,
                worker_connector_grants: vec![],
            })
            .await,
        Err(BotError::UnauthorizedConnector { .. })
    ));

    // Disabled binding denied.
    assert!(matches!(
        service
            .authorize_tool_call(AuthorizedToolCallCheck {
                bot_id: "bot-a".into(),
                binding_id: "mcp-disabled".into(),
                tool_name: "any_tool".into(),
                is_worker: false,
                worker_connector_grants: vec![],
            })
            .await,
        Err(BotError::UnauthorizedConnector { .. })
    ));

    // Worker with inheritable_by_workers=true AND explicit grant -> allowed.
    service
        .authorize_tool_call(AuthorizedToolCallCheck {
            bot_id: "bot-a".into(),
            binding_id: "mcp-x".into(),
            tool_name: "list_issues".into(),
            is_worker: true,
            worker_connector_grants: vec!["mcp-x".into()],
        })
        .await
        .expect("granted worker on inheritable binding should be allowed");

    // Worker with inheritable_by_workers=true WITHOUT explicit grant -> denied.
    assert!(matches!(
        service
            .authorize_tool_call(AuthorizedToolCallCheck {
                bot_id: "bot-a".into(),
                binding_id: "mcp-x".into(),
                tool_name: "list_issues".into(),
                is_worker: true,
                worker_connector_grants: vec![],
            })
            .await,
        Err(BotError::UnauthorizedConnector { .. })
    ));

    // Worker with inheritable_by_workers=false EVEN WITH explicit grant -> denied.
    assert!(matches!(
        service
            .authorize_tool_call(AuthorizedToolCallCheck {
                bot_id: "bot-a".into(),
                binding_id: "mcp-private".into(),
                tool_name: "secret_tool".into(),
                is_worker: true,
                worker_connector_grants: vec!["mcp-private".into()],
            })
            .await,
        Err(BotError::UnauthorizedConnector { .. })
    ));
}

#[test]
fn who_can_ask_evaluates_all_four_policies_accurately() {
    // 1. OwnerOnly
    let owner_only = WhoCanAskConfig {
        policy: WhoCanAskPolicy::OwnerOnly,
        allowlist: vec!["alice".into()],
    };
    assert_eq!(
        evaluate_who_can_ask(&owner_only, "owner-1", true),
        WhoCanAskDecision::Allow
    );
    assert!(matches!(
        evaluate_who_can_ask(&owner_only, "alice", false),
        WhoCanAskDecision::Deny { .. }
    ));

    // 2. Allowlist
    let allowlist = WhoCanAskConfig {
        policy: WhoCanAskPolicy::Allowlist,
        allowlist: vec!["alice".into(), " bob ".into()],
    };
    assert_eq!(
        evaluate_who_can_ask(&allowlist, "owner-1", true),
        WhoCanAskDecision::Allow
    );
    assert_eq!(
        evaluate_who_can_ask(&allowlist, "alice", false),
        WhoCanAskDecision::Allow
    );
    assert_eq!(
        evaluate_who_can_ask(&allowlist, "bob", false),
        WhoCanAskDecision::Allow
    );
    assert!(matches!(
        evaluate_who_can_ask(&allowlist, "mallory", false),
        WhoCanAskDecision::Deny { .. }
    ));
    assert!(matches!(
        evaluate_who_can_ask(&allowlist, "   ", false),
        WhoCanAskDecision::Deny { .. }
    ));

    // 3. AllowlistWithApproval
    let allowlist_approval = WhoCanAskConfig {
        policy: WhoCanAskPolicy::AllowlistWithApproval,
        allowlist: vec!["alice".into()],
    };
    assert_eq!(
        evaluate_who_can_ask(&allowlist_approval, "owner-1", true),
        WhoCanAskDecision::Allow
    );
    assert_eq!(
        evaluate_who_can_ask(&allowlist_approval, "alice", false),
        WhoCanAskDecision::Allow
    );
    assert!(matches!(
        evaluate_who_can_ask(&allowlist_approval, "charlie", false),
        WhoCanAskDecision::RequireApproval { .. }
    ));

    // 4. Open
    let open = WhoCanAskConfig {
        policy: WhoCanAskPolicy::Open,
        allowlist: vec![],
    };
    assert_eq!(
        evaluate_who_can_ask(&open, "owner-1", true),
        WhoCanAskDecision::Allow
    );
    assert_eq!(
        evaluate_who_can_ask(&open, "stranger", false),
        WhoCanAskDecision::Allow
    );
}
