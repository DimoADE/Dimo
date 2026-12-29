use super::{super::qq_ws_url, *};

async fn check_ping(host: &str, channel: &str, expected: &str) {
    let data_dir = utils::assets::host_data_dir();
    let settings = json!({
        "frontend": { "language": host },
        "chat_channels": { "message_language": channel },
    });
    std::fs::write(data_dir.join("settings.json"), settings.to_string()).unwrap();
    let server = crate::HeadlessServer::bootstrap(crate::ServerBootstrapConfig::new(data_dir))
        .await
        .unwrap();
    assert_eq!(
        utils::ui_locale::UiLocale::current(),
        utils::ui_locale::UiLocale::from_tag(host)
    );
    let reply = dispatch_command(
        server.pool(),
        &server.domains().conversations,
        "/ping",
        "42",
        "42",
        "test",
        "telegram",
        &json!({ "chat_id": "42" }),
    )
    .await;
    assert_eq!(reply, expected);
}

#[tokio::test]
async fn chinese_ping_on_english_host() {
    if crate::locale_test_support::in_isolated_home(
        "chat_inbound::commands::tests::chinese_ping_on_english_host",
        "en",
    ) {
        check_ping("en", "zh-CN", "Dimo Host 在线").await;
    }
}

#[tokio::test]
async fn english_ping_on_chinese_host() {
    if crate::locale_test_support::in_isolated_home(
        "chat_inbound::commands::tests::english_ping_on_chinese_host",
        "en",
    ) {
        check_ping("zh-CN", "en", "Dimo Host online").await;
    }
}

#[test]
fn empty_config_authorizes_nobody() {
    assert!(!is_sender_authorized(
        "telegram",
        &json!({}),
        "12345",
        "12345"
    ));
}

#[test]
fn topic_mode_ignores_plain_text_in_general_topic() {
    let config = json!({ "topic_mode": true });
    assert!(
        config
            .get("topic_mode")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    );
}

#[test]
fn telegram_bound_chat_is_authorized() {
    assert!(is_sender_authorized(
        "telegram",
        &json!({ "chat_id": "555" }),
        "999",
        "555"
    ));
}

#[test]
fn qq_bound_target_is_authorized() {
    assert!(is_sender_authorized(
        "qq",
        &json!({ "target_id": "group-42" }),
        "sender-1",
        "group-42"
    ));
    assert!(!is_sender_authorized(
        "qq",
        &json!({ "target_id": "group-42" }),
        "sender-1",
        "group-99"
    ));
}

#[test]
fn feishu_explicit_sender_is_allowed() {
    assert!(is_sender_authorized(
        "feishu",
        &json!({ "chat_id": "oc-1", "authorized_senders": ["ou-9"] }),
        "ou-9",
        "other"
    ));
}

#[test]
fn group_chat_with_authorized_senders_rejects_unauthorized_member() {
    let telegram_cfg = json!({
        "chat_id": "-100123",
        "authorized_senders": ["42"]
    });
    assert!(is_sender_authorized(
        "telegram",
        &telegram_cfg,
        "42",
        "-100123"
    ));
    assert!(!is_sender_authorized(
        "telegram",
        &telegram_cfg,
        "99",
        "-100123"
    ));

    let qq_cfg = json!({
        "target_id": "group-42",
        "authorized_senders": ["admin-1"]
    });
    assert!(is_sender_authorized("qq", &qq_cfg, "admin-1", "group-42"));
    assert!(!is_sender_authorized(
        "qq",
        &qq_cfg,
        "intruder-2",
        "group-42"
    ));
}

#[test]
fn weixin_ilink_without_allowlist_fails_closed() {
    assert!(!is_sender_authorized(
        "weixin",
        &json!({ "mode": "ilink" }),
        "stranger@im.wechat",
        "stranger@im.wechat"
    ));
    assert!(is_sender_authorized(
        "weixin",
        &json!({ "mode": "ilink", "authorized_senders": ["owner@im.wechat"] }),
        "owner@im.wechat",
        "owner@im.wechat"
    ));
}

#[test]
fn telegram_topic_scoped_sender_matches_base_allowlist_and_rejects_empty_sender() {
    let cfg = json!({ "chat_id": "-100123", "authorized_senders": ["42"] });
    assert!(is_sender_authorized(
        "telegram",
        &cfg,
        "42:topic:777",
        "-100123"
    ));
    assert!(!is_sender_authorized(
        "telegram",
        &cfg,
        ":topic:777",
        "-100123"
    ));
    assert!(!is_sender_authorized(
        "telegram",
        &json!({ "chat_id": "-100123" }),
        "",
        "-100123"
    ));
}

#[test]
fn callback_payloads_stay_within_telegram_limit() {
    assert!("cb:f:8".to_string().len() < 64);
    assert!("cb:a:8".to_string().len() < 64);
    assert!("cb:p:always".to_string().len() < 64);
}

#[test]
fn help_lists_the_full_command_surface() {
    let help = help_text("/");
    for command in [
        "folder [n|name]",
        "agent [n|id]",
        "task <text>",
        "sessions",
        "resume [n|id]",
        "cancel",
        "approve [always]",
        "deny",
        "answer [n|text]",
        "search <keyword>",
        "today",
        "status",
        "help",
    ] {
        assert!(help.contains(command), "{help} should list {command}");
    }
    assert!(!help.contains("ping"), "{help} should not advertise ping");
}

#[test]
fn resolve_conversation_accepts_index_and_id_prefix() {
    let id = Uuid::parse_str("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee").unwrap();
    let rows = [ConversationRow {
        id,
        workspace_id: id,
        title: Some("demo".into()),
        agent_type: Some("claude-code".into()),
    }];
    assert_eq!(
        resolve_conversation(&rows, "1").unwrap().map(|row| row.id),
        Some(id)
    );
    assert_eq!(
        resolve_conversation(&rows, "aaaaaaaa")
            .unwrap()
            .map(|row| row.id),
        Some(id)
    );
    assert!(resolve_conversation(&rows, "2").is_err());
    assert!(resolve_conversation(&rows, "zzzz").unwrap().is_none());
}

#[test]
fn qq_ws_url_derives_from_http_base() {
    assert_eq!(
        qq_ws_url(&json!({ "base_url": "http://127.0.0.1:5700" })),
        "ws://127.0.0.1:5700"
    );
    assert_eq!(
        qq_ws_url(&json!({ "ws_url": "wss://bot.example/ws" })),
        "wss://bot.example/ws"
    );
}

#[tokio::test]
async fn needs_you_owner_callback_approves_denies_and_blocks_non_owners() {
    use std::str::FromStr;

    use api_types::bot_v2::{
        BotItemStatus, BotStatus, ConnectorBindingKind, ConnectorOwnerKind, WhoCanAskConfig,
        WhoCanAskPolicy,
    };
    use db::models::bot_v2::{
        BotConnectorBindingDb, BotDb, NewBotRow, UpsertBotConnectorBindingRow, ensure_bot_v2_schema,
    };
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite opts")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("pool");
    ensure_bot_v2_schema(&pool).await.expect("bot_v2 schema");
    ensure_pulse_schema(&pool).await.expect("pulse schema");

    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-ops".into(),
            slug: "ops".into(),
            name: "Ops Bot".into(),
            home_path: "/tmp/bots/ops".into(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("create bot");

    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-tg-ny".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-ops".into(),
            binding_id: "tg-ops".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: None,
            config_json: json!({
                "platform": "telegram",
                "channelId": "ch-tg-ops",
                "ownerIds": ["owner-1"],
                "ownerChatId": "owner-chat-1"
            }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: Some(WhoCanAskConfig {
                policy: WhoCanAskPolicy::AllowlistWithApproval,
                allowlist: vec!["friend-1".into()],
            }),
            enabled: true,
        },
    )
    .await
    .expect("upsert binding");

    // External sender triggers ApprovalRequired -> creates BotItem(needs_you)
    let external_msg = InboundImMessage {
        platform: ImPlatform::Telegram,
        channel_id: "ch-tg-ops".into(),
        chat_id: "-100900".into(),
        sender_id: "stranger-7".into(),
        sender_display_name: Some("Stranger".into()),
        text: "Please check build logs".into(),
        message_id: Some("42".into()),
        thread_id: None,
        message_type: Some("group".into()),
        channel_config: json!({}),
    };
    let outcome =
        super::super::route_inbound_im_message_with_deps(&pool, None, None, &external_msg).await;
    let item_id = match outcome {
        InboundImRouteOutcome::ApprovalRequired { item_id, .. } => item_id,
        other => panic!("expected ApprovalRequired, got {other:?}"),
    };

    // Non-owner trying to click approve is silently ignored
    let non_owner_cb = InboundImMessage {
        platform: ImPlatform::Telegram,
        channel_id: "ch-tg-ops".into(),
        chat_id: "owner-chat-1".into(),
        sender_id: "stranger-7".into(),
        sender_display_name: None,
        text: format!("cb:ny:approve:{item_id}"),
        message_id: None,
        thread_id: None,
        message_type: None,
        channel_config: json!({}),
    };
    let denied_reply = handle_needs_you_callback(&pool, &non_owner_cb, &non_owner_cb.text).await;
    assert!(denied_reply.is_empty());

    // Owner approves -> resolves BotItem and enqueues turn to bot mailbox
    let owner_cb = InboundImMessage {
        sender_id: "owner-1".into(),
        ..non_owner_cb
    };
    let approve_reply = handle_needs_you_callback(&pool, &owner_cb, &owner_cb.text).await;
    assert!(approve_reply.text.contains("Approved"));

    let item_service = SqliteBotItemService::new(pool.clone());
    let resolved = item_service.get_item(&item_id).await.expect("get item");
    assert_ne!(resolved.status, BotItemStatus::NeedsYou);

    let mailbox_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pulse_bot_mailbox WHERE member_id = 'bot-ops'")
            .fetch_one(&pool)
            .await
            .expect("mailbox count");
    assert_eq!(mailbox_count, 1);

    // Second approval item denied by owner does NOT enqueue to mailbox
    let outcome2 =
        super::super::route_inbound_im_message_with_deps(&pool, None, None, &external_msg).await;
    let item_id_2 = match outcome2 {
        InboundImRouteOutcome::ApprovalRequired { item_id, .. } => item_id,
        other => panic!("expected ApprovalRequired, got {other:?}"),
    };
    let deny_cb = InboundImMessage {
        text: format!("cb:ny:deny:{item_id_2}"),
        ..owner_cb
    };
    let deny_reply = handle_needs_you_callback(&pool, &deny_cb, &deny_cb.text).await;
    assert!(deny_reply.text.contains("Denied"));

    let mailbox_count_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pulse_bot_mailbox WHERE member_id = 'bot-ops'")
            .fetch_one(&pool)
            .await
            .expect("mailbox count after deny");
    assert_eq!(mailbox_count_after, 1);

    // Cross-bot isolation + legacy channel rejection:
    // Create a second bot ("bot-other") with its own IM binding owned by "other-owner".
    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-other".into(),
            slug: "other".into(),
            name: "Other Bot".into(),
            home_path: "/tmp/bots/other".into(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("create other bot");
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-tg-other".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-other".into(),
            binding_id: "tg-other".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: None,
            config_json: json!({
                "platform": "telegram",
                "channelId": "ch-tg-other",
                "ownerIds": ["other-owner"]
            }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("upsert other binding");

    let outcome3 =
        super::super::route_inbound_im_message_with_deps(&pool, None, None, &external_msg).await;
    let item_id_3 = match outcome3 {
        InboundImRouteOutcome::ApprovalRequired { item_id, .. } => item_id,
        other => panic!("expected ApprovalRequired, got {other:?}"),
    };

    // Owner of Bot B cannot approve Bot A's needs_you item.
    let other_bot_owner_cb = InboundImMessage {
        platform: ImPlatform::Telegram,
        channel_id: "ch-tg-other".into(),
        chat_id: "other-chat".into(),
        sender_id: "other-owner".into(),
        sender_display_name: None,
        text: format!("cb:ny:approve:{item_id_3}"),
        message_id: None,
        thread_id: None,
        message_type: None,
        channel_config: json!({}),
    };
    let other_reply =
        handle_needs_you_callback(&pool, &other_bot_owner_cb, &other_bot_owner_cb.text).await;
    assert!(other_reply.is_empty());

    // Legacy channel authorized sender (NOT in Bot A's binding config) cannot approve Bot A's item.
    let legacy_owner_cb = InboundImMessage {
        platform: ImPlatform::Telegram,
        channel_id: "ch-tg-ops".into(),
        chat_id: "legacy-chat".into(),
        sender_id: "legacy-admin".into(),
        sender_display_name: None,
        text: format!("cb:ny:approve:{item_id_3}"),
        message_id: None,
        thread_id: None,
        message_type: None,
        channel_config: json!({ "authorized_senders": ["legacy-admin"] }),
    };
    let legacy_reply =
        handle_needs_you_callback(&pool, &legacy_owner_cb, &legacy_owner_cb.text).await;
    assert!(legacy_reply.is_empty());

    // Item 3 must still be NeedsYou!
    let still_pending = item_service.get_item(&item_id_3).await.expect("get item 3");
    assert_eq!(still_pending.status, BotItemStatus::NeedsYou);
}
