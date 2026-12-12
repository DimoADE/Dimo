use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde_json::json;

use super::{
    extract_reply_channel_destination, is_forbidden_ip, looks_like_github_comment_target,
    parse_github_comment_destination_with_base, validate_outbound_url_syntax,
};

#[test]
fn extract_reply_channel_destination_handles_strings_and_reply_channel_objects() {
    assert_eq!(
        extract_reply_channel_destination(&json!({
            "replyChannel": {
                "sourceKind": "github",
                "instanceId": "gh-1",
                "channelId": "acme/dimo#42",
                "threadId": "github:acme/dimo#42"
            }
        }))
        .as_deref(),
        Some("github:acme/dimo#42")
    );
    assert_eq!(
        extract_reply_channel_destination(&json!({
            "replyChannels": [{
                "sourceKind": "github",
                "channelId": "acme/dimo@abc1234"
            }]
        }))
        .as_deref(),
        Some("acme/dimo@abc1234")
    );
    assert_eq!(
        extract_reply_channel_destination(&json!({
            "threadKey": "github:acme/dimo#7"
        }))
        .as_deref(),
        Some("github:acme/dimo#7")
    );
}

#[test]
fn parse_github_comment_destination_supports_pr_and_commit_with_custom_base() {
    assert!(looks_like_github_comment_target("github:acme/dimo#42"));
    assert!(looks_like_github_comment_target("acme/dimo@deadbeef"));
    assert!(!looks_like_github_comment_target("space:ops"));

    let (url, ep, repo) = parse_github_comment_destination_with_base(
        "github:acme/dimo#42",
        "http://127.0.0.1:8888",
    )
    .expect("pr destination");
    assert_eq!(
        url,
        "http://127.0.0.1:8888/repos/acme/dimo/issues/42/comments"
    );
    assert_eq!(ep.as_deref(), Some("repos/acme/dimo/issues/42/comments"));
    assert_eq!(repo.as_deref(), Some("acme/dimo"));

    let (commit_url, commit_ep, commit_repo) = parse_github_comment_destination_with_base(
        "github:acme/dimo@abc1234",
        "https://api.github.com",
    )
    .expect("commit destination");
    assert_eq!(
        commit_url,
        "https://api.github.com/repos/acme/dimo/commits/abc1234/comments"
    );
    assert_eq!(
        commit_ep.as_deref(),
        Some("repos/acme/dimo/commits/abc1234/comments")
    );
    assert_eq!(commit_repo.as_deref(), Some("acme/dimo"));
}

#[test]
fn ssrf_validator_blocks_private_metadata_and_cross_origin_targets() {
    assert!(is_forbidden_ip(
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
        false
    ));
    assert!(!is_forbidden_ip(
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
        true
    ));
    assert!(is_forbidden_ip(
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        true
    ));
    assert!(is_forbidden_ip(
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
        true
    ));
    assert!(is_forbidden_ip(
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)),
        true
    ));
    assert!(is_forbidden_ip(
        IpAddr::V6("::ffff:169.254.169.254".parse::<Ipv6Addr>().unwrap()),
        true
    ));
    assert!(is_forbidden_ip(
        IpAddr::V6("fe80::1".parse::<Ipv6Addr>().unwrap()),
        false
    ));
    assert!(is_forbidden_ip(
        IpAddr::V6("fc00::1".parse::<Ipv6Addr>().unwrap()),
        false
    ));
    assert!(!is_forbidden_ip(
        IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
        false
    ));

    assert!(validate_outbound_url_syntax("http://169.254.169.254/latest", false).is_err());
    assert!(validate_outbound_url_syntax("http://[::ffff:127.0.0.1]/admin", false).is_err());
    assert!(validate_outbound_url_syntax("http://user:pass@example.com/hook", false).is_err());
    assert!(validate_outbound_url_syntax("file:///etc/passwd", false).is_err());
    assert!(
        validate_outbound_url_syntax("https://hooks.feishu.cn/open-apis/bot/v2/hook/1", false)
            .is_ok()
    );

    assert!(
        parse_github_comment_destination_with_base(
            "https://attacker.example/repos/acme/dimo/issues/1/comments",
            "https://api.github.com",
        )
        .is_err()
    );
}

fn sample_outbox_record(
    target_kind: &str,
    payload: serde_json::Value,
) -> super::PulseOutboxRecord {
    super::PulseOutboxRecord {
        id: "obx-test-1".to_string(),
        dedupe_key: "dedupe-1".to_string(),
        target_kind: target_kind.to_string(),
        payload,
        status: "pending".to_string(),
        attempts: 0,
        next_attempt_at: "2026-01-01T00:00:00Z".to_string(),
        last_error: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        updated_at: "2026-01-01T00:00:00Z".to_string(),
    }
}

#[test]
fn parse_im_outbox_target_handles_all_five_platforms_and_skips_non_im_targets() {
    for (dest, expected_platform, expected_chat) in [
        ("im:feishu:oc_111", super::ImPlatform::Feishu, "oc_111"),
        ("lark:oc_222", super::ImPlatform::Feishu, "oc_222"),
        (
            "im:telegram:-100999",
            super::ImPlatform::Telegram,
            "-100999",
        ),
        ("qq:group-555", super::ImPlatform::Qq, "group-555"),
        ("im:wecom:chat-777", super::ImPlatform::WeCom, "chat-777"),
        ("slack:C0123456", super::ImPlatform::Slack, "C0123456"),
    ] {
        let rec = sample_outbox_record("reply_channel", json!({ "destination": dest }));
        let parsed = super::parse_im_outbox_target(&rec).expect("should parse IM destination");
        assert_eq!(parsed.platform, expected_platform);
        assert_eq!(parsed.chat_id, expected_chat);
    }

    let structured = sample_outbox_record(
        "reply_channel",
        json!({
            "destination": "auto",
            "replyChannel": {
                "sourceKind": "slack",
                "channelId": "ch-slack-ops",
                "chatId": "C9988",
                "replyToMessageId": "1700.42",
                "threadId": "1700.42",
                "accountId": "acc-sl-1",
                "ownerKind": "bot",
                "ownerId": "bot-1"
            }
        }),
    );
    let parsed = super::parse_im_outbox_target(&structured).expect("structured IM target");
    assert_eq!(parsed.platform, super::ImPlatform::Slack);
    assert_eq!(parsed.chat_id, "C9988");
    assert_eq!(parsed.reply_to_message_id.as_deref(), Some("1700.42"));
    assert_eq!(parsed.thread_id.as_deref(), Some("1700.42"));
    assert_eq!(parsed.account_id.as_deref(), Some("acc-sl-1"));

    for non_im in [
        json!({ "destination": "space:ops" }),
        json!({ "destination": "github:acme/dimo#42" }),
        json!({ "destination": "https://example.com/webhook" }),
    ] {
        let rec = sample_outbox_record("reply_channel", non_im);
        assert!(super::parse_im_outbox_target(&rec).is_none());
    }
}

#[tokio::test]
async fn outbox_im_ack_reply_and_needs_you_lifecycle_uses_vault_and_redacts_errors() {
    use std::{str::FromStr, sync::Arc};

    use api_types::bot_v2::{
        ConnectorAccountStatus, ConnectorAuthKind, ConnectorBindingKind, ConnectorOwnerKind,
    };
    use axum::{
        Json, Router,
        http::StatusCode,
        routing::{delete, post},
    };
    use db::models::bot_v2::{
        BotConnectorBindingDb, ConnectorAccountDb, UpsertBotConnectorBindingRow,
        UpsertConnectorAccountRow, ensure_bot_v2_schema,
    };
    use services::vault::{CredentialVault, MemoryVault};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use tokio::sync::Mutex;

    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite opts")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("pool");
    ensure_bot_v2_schema(&pool).await.expect("bot_v2 schema");

    let vault = MemoryVault::new();
    let feishu_secret = "fs_vault_secret_xyz987654321";
    let tg_token = "123456:AAGH_secret_telegram_token_999";
    vault
        .set_secret(
            "dimo:connector:feishu:acc-fs",
            &json!({ "appId": "cli_outbox", "appSecret": feishu_secret }).to_string(),
        )
        .await
        .expect("store feishu secret");
    vault
        .set_secret("dimo:connector:telegram:acc-tg", tg_token)
        .await
        .expect("store tg secret");

    ConnectorAccountDb::upsert(
        &pool,
        UpsertConnectorAccountRow {
            id: "acc-fs".into(),
            provider: "feishu".into(),
            label: "Feishu".into(),
            vault_key: "dimo:connector:feishu:acc-fs".into(),
            auth_kind: ConnectorAuthKind::AppSecret,
            status: ConnectorAccountStatus::Active,
        },
    )
    .await
    .expect("upsert fs account");
    ConnectorAccountDb::upsert(
        &pool,
        UpsertConnectorAccountRow {
            id: "acc-tg".into(),
            provider: "telegram".into(),
            label: "Telegram".into(),
            vault_key: "dimo:connector:telegram:acc-tg".into(),
            auth_kind: ConnectorAuthKind::BotToken,
            status: ConnectorAccountStatus::Active,
        },
    )
    .await
    .expect("upsert tg account");

    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-fs-1".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-ops".into(),
            binding_id: "fs-ops".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: Some("acc-fs".into()),
            config_json: json!({ "platform": "feishu", "channelId": "ch-fs-ops" }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("upsert fs binding");
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-tg-1".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-ops".into(),
            binding_id: "tg-ops".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: Some("acc-tg".into()),
            config_json: json!({
                "platform": "telegram",
                "channelId": "ch-tg-ops",
                "ownerChatId": "777888"
            }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("upsert tg binding");

    let calls: Arc<Mutex<Vec<(String, serde_json::Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            "/open-apis/auth/v3/tenant_access_token/internal",
            post(|| async {
                Json(json!({ "code": 0, "tenant_access_token": "tenant-obx-1" }))
            }),
        )
        .route(
            "/open-apis/im/v1/messages/om_obx_1/reactions",
            post({
                let calls = Arc::clone(&calls);
                move |Json(body): Json<serde_json::Value>| {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.lock().await.push(("feishu:ack:add".into(), body));
                        Json(json!({ "code": 0, "data": { "reaction_id": "rx_obx_1" } }))
                    }
                }
            }),
        )
        .route(
            "/open-apis/im/v1/messages/om_obx_1/reply",
            post({
                let calls = Arc::clone(&calls);
                move |Json(body): Json<serde_json::Value>| {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls.lock().await.push(("feishu:reply".into(), body));
                        Json(json!({ "code": 0, "data": { "message_id": "om_obx_2" } }))
                    }
                }
            }),
        )
        .route(
            "/open-apis/im/v1/messages/om_obx_1/reactions/rx_obx_1",
            delete({
                let calls = Arc::clone(&calls);
                move || {
                    let calls = Arc::clone(&calls);
                    async move {
                        calls
                            .lock()
                            .await
                            .push(("feishu:ack:remove".into(), serde_json::Value::Null));
                        Json(json!({ "code": 0 }))
                    }
                }
            }),
        )
        .route(
            &format!("/bot{tg_token}/sendMessage"),
            post({
                let calls = Arc::clone(&calls);
                move |Json(body): Json<serde_json::Value>| {
                    let calls = Arc::clone(&calls);
                    async move {
                        if body["chat_id"] == "fail-secret" {
                            return (
                                StatusCode::BAD_GATEWAY,
                                Json(json!({
                                    "ok": false,
                                    "description": format!("leaked {tg_token}")
                                })),
                            );
                        }
                        calls.lock().await.push(("tg:send".into(), body));
                        (StatusCode::OK, Json(json!({ "ok": true })))
                    }
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base_url = format!("http://{}", listener.local_addr().expect("addr"));
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. Outbox `im_reaction_ack` adds `👀`
    let ack_rec = sample_outbox_record(
        "im_reaction_ack",
        json!({
            "action": "add",
            "destination": "im:feishu:oc_obx",
            "replyChannel": {
                "sourceKind": "feishu",
                "channelId": "ch-fs-ops",
                "chatId": "oc_obx",
                "messageId": "om_obx_1",
                "ownerKind": "bot",
                "ownerId": "bot-ops",
                "bindingId": "fs-ops"
            }
        }),
    );
    super::deliver_im_outbox_record_with_deps(
        &pool,
        Some(&vault),
        None,
        &ack_rec,
        true,
        Some(&base_url),
    )
    .await
    .expect("deliver ack");

    // 2. Outbox `reply_channel` replies in-thread & automatically clears `👀`
    let reply_rec = sample_outbox_record(
        "reply_channel",
        json!({
            "destination": "auto",
            "renderedText": "Release v2.4 deployed.",
            "replyChannel": {
                "sourceKind": "feishu",
                "channelId": "ch-fs-ops",
                "chatId": "oc_obx",
                "replyToMessageId": "om_obx_1",
                "threadId": "omt_obx_1",
                "ownerKind": "bot",
                "ownerId": "bot-ops",
                "bindingId": "fs-ops"
            }
        }),
    );
    super::deliver_im_outbox_record_with_deps(
        &pool,
        Some(&vault),
        None,
        &reply_rec,
        true,
        Some(&base_url),
    )
    .await
    .expect("deliver reply");

    // 3. Outbox `user_interaction_mirror` sends NeedsYou interactive buttons to owner Telegram
    let needs_you_rec = sample_outbox_record(
        "user_interaction_mirror",
        json!({
            "kind": "needs_you",
            "destination": "im:telegram:777888",
            "replyChannel": {
                "sourceKind": "telegram",
                "channelId": "ch-tg-ops",
                "chatId": "777888",
                "ownerKind": "bot",
                "ownerId": "bot-ops",
                "bindingId": "tg-ops"
            },
            "needsYou": {
                "botId": "bot-ops",
                "botName": "Ops Bot",
                "itemId": "item_ny_1",
                "title": "External IM access request",
                "reason": "sender requires owner approval",
                "sourceChannel": "ch-fs-ops",
                "senderId": "u_ext_42",
                "messagePreview": "Can you deploy staging?"
            }
        }),
    );
    super::deliver_im_outbox_record_with_deps(
        &pool,
        Some(&vault),
        None,
        &needs_you_rec,
        true,
        Some(&base_url),
    )
    .await
    .expect("deliver needs_you");

    // 4. Error redaction strips Vault bot tokens from error strings
    let fail_rec = sample_outbox_record(
        "reply_channel",
        json!({
            "destination": "im:telegram:fail-secret",
            "renderedText": "ping",
            "replyChannel": {
                "sourceKind": "telegram",
                "chatId": "fail-secret",
                "accountId": "acc-tg"
            }
        }),
    );
    let err = super::deliver_im_outbox_record_with_deps(
        &pool,
        Some(&vault),
        None,
        &fail_rec,
        true,
        Some(&base_url),
    )
    .await
    .expect_err("expected telegram failure");
    assert!(
        !err.contains(tg_token),
        "error leaked telegram token: {err}"
    );
    assert!(
        err.contains("[REDACTED]"),
        "expected redaction marker: {err}"
    );

    let recorded = calls.lock().await;
    let labels: Vec<&str> = recorded.iter().map(|(l, _)| l.as_str()).collect();
    assert_eq!(
        labels,
        vec![
            "feishu:ack:add",
            "feishu:reply",
            "feishu:ack:remove",
            "tg:send"
        ]
    );
    assert_eq!(recorded[1].1["reply_in_thread"], true);
    assert_eq!(
        recorded[3].1["reply_markup"]["inline_keyboard"][0][0]["callback_data"],
        "cb:ny:approve:item_ny_1"
    );
    server.abort();
}
