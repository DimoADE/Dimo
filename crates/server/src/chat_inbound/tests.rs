use super::*;

#[test]
fn telegram_error_parsing_and_exponential_backoff() {
    assert!(parse_telegram_updates(false, &json!({ "ok": true, "result": [] })).is_none());
    assert!(
        parse_telegram_updates(true, &json!({ "ok": false, "description": "Unauthorized" }))
            .is_none()
    );
    assert!(parse_telegram_updates(true, &json!({ "ok": true })).is_none());
    assert!(parse_telegram_updates(true, &json!({ "result": [] })).is_none());
    let ok_payload = json!({ "ok": true, "result": [{ "update_id": 1 }] });
    let updates = parse_telegram_updates(true, &ok_payload).expect("valid ok=true result array");
    assert_eq!(updates.len(), 1);

    let mut backoff = TELEGRAM_ERROR_BACKOFF_INITIAL;
    assert_eq!(backoff, Duration::from_secs(2));
    backoff = next_telegram_error_backoff(backoff);
    assert_eq!(backoff, Duration::from_secs(4));
    backoff = next_telegram_error_backoff(backoff);
    assert_eq!(backoff, Duration::from_secs(8));
    backoff = next_telegram_error_backoff(backoff);
    assert_eq!(backoff, Duration::from_secs(16));
    backoff = next_telegram_error_backoff(backoff);
    assert_eq!(backoff, Duration::from_secs(32));
    backoff = next_telegram_error_backoff(backoff);
    assert_eq!(backoff, Duration::from_secs(60));
    backoff = next_telegram_error_backoff(backoff);
    assert_eq!(backoff, Duration::from_secs(60));
}

#[tokio::test]
async fn running_channel_stop_cancels_and_terminates_blocked_websocket_task() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let server_task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(stream)
            .await
            .expect("accept ws");
        // Wait until the client disconnects / closes.
        while let Some(Ok(_)) = ws.next().await {}
    });

    let shutdown = Arc::new(AtomicBool::new(false));
    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();
    let shutdown_clone = shutdown.clone();
    let (connected_tx, connected_rx) = tokio::sync::oneshot::channel::<()>();

    let handle = tokio::spawn(async move {
        let (stream, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}"))
            .await
            .expect("connect ws");
        let _ = connected_tx.send(());
        let (mut write, mut read) = stream.split();
        while !cancel_clone.is_cancelled() && !shutdown_clone.load(Ordering::Relaxed) {
            let msg = tokio::select! {
                _ = cancel_clone.cancelled() => {
                    let _ = write.close().await;
                    break;
                }
                msg = read.next() => msg,
            };
            if msg.is_none() {
                break;
            }
        }
    });

    connected_rx.await.expect("client connected");
    let running = RunningChannel {
        signature: "sig-1".to_string(),
        shutdown: shutdown.clone(),
        cancel: cancel.clone(),
        handle: Some(handle),
    };
    tokio::time::timeout(Duration::from_secs(2), running.stop())
        .await
        .expect("stop must terminate blocked ws task promptly");
    assert!(shutdown.load(Ordering::Relaxed));
    assert!(cancel.is_cancelled());
    tokio::time::timeout(Duration::from_secs(2), server_task)
        .await
        .expect("server must observe client disconnect promptly")
        .expect("server task clean");
}

struct RecordingReactionAdapter {
    added: Arc<StdMutex<Vec<ImAckRequest>>>,
    removed: Arc<StdMutex<Vec<ImAckHandle>>>,
}

impl RecordingReactionAdapter {
    fn new() -> Self {
        Self {
            added: Arc::new(StdMutex::new(Vec::new())),
            removed: Arc::new(StdMutex::new(Vec::new())),
        }
    }
}

#[async_trait::async_trait]
impl ImReactionAdapter for RecordingReactionAdapter {
    async fn add_ack_reaction(
        &self,
        req: &ImAckRequest,
        _creds: &chat_notify::ImChannelCredentials,
    ) -> Result<Option<ImAckHandle>, String> {
        self.added.lock().expect("lock").push(req.clone());
        Ok(req.message_id.as_ref().map(|mid| ImAckHandle {
            platform: req.platform,
            channel_id: req.channel_id.clone(),
            chat_id: req.chat_id.clone(),
            message_id: mid.clone(),
            reaction_id: Some("rx-mock-1".into()),
            emoji: req.emoji.clone(),
        }))
    }

    async fn remove_ack_reaction(
        &self,
        handle: &ImAckHandle,
        _creds: &chat_notify::ImChannelCredentials,
    ) -> Result<(), String> {
        self.removed.lock().expect("lock").push(handle.clone());
        Ok(())
    }
}

async fn bot_v2_test_pool() -> SqlitePool {
    use std::str::FromStr;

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
    pool
}

#[tokio::test]
async fn inbound_im_resolves_bot_and_group_connector_bindings_with_specificity() {
    use api_types::bot_v2::{GroupGovernanceMode, GroupMemberRole};
    use db::models::bot_v2::{
        GroupMembershipV2Db, NewBotRow, NewGroupSpaceV2Row, UpsertBotConnectorBindingRow,
        UpsertGroupMembershipV2Row,
    };

    let pool = bot_v2_test_pool().await;
    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-alpha".into(),
            slug: "alpha".into(),
            name: "Alpha Bot".into(),
            home_path: "/tmp/bots/alpha".into(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("create alpha");
    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-beta".into(),
            slug: "beta".into(),
            name: "Beta Bot".into(),
            home_path: "/tmp/bots/beta".into(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("create beta");
    GroupSpaceV2Db::insert(
        &pool,
        NewGroupSpaceV2Row {
            id: "grp-eng".into(),
            slug: "eng".into(),
            name: "Engineering".into(),
            home_path: "/tmp/groups/eng".into(),
            governance_mode: GroupGovernanceMode::SupervisorLed,
            tag_hue: None,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("create group");
    GroupMembershipV2Db::upsert(
        &pool,
        UpsertGroupMembershipV2Row {
            id: "gm-1".into(),
            group_id: "grp-eng".into(),
            bot_id: "bot-alpha".into(),
            role: GroupMemberRole::Supervisor,
        },
    )
    .await
    .expect("add alpha");
    GroupMembershipV2Db::upsert(
        &pool,
        UpsertGroupMembershipV2Row {
            id: "gm-2".into(),
            group_id: "grp-eng".into(),
            bot_id: "bot-beta".into(),
            role: GroupMemberRole::Member,
        },
    )
    .await
    .expect("add beta");

    // Channel-level binding to bot-alpha
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-bot".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-alpha".into(),
            binding_id: "fs-dm".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: None,
            config_json: json!({ "platform": "feishu", "channelId": "ch-fs-main" }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("bind bot");
    // More specific chatId binding to GroupSpace grp-eng on the same channel
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-grp".into(),
            owner_kind: ConnectorOwnerKind::Group,
            owner_id: "grp-eng".into(),
            binding_id: "fs-group".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: None,
            config_json: json!({
                "platform": "feishu",
                "channelId": "ch-fs-main",
                "chatId": "oc_eng_room"
            }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("bind group");

    let dm_msg = InboundImMessage {
        platform: ImPlatform::Feishu,
        channel_id: "ch-fs-main".into(),
        chat_id: "oc_dm_1".into(),
        sender_id: "ou_owner".into(),
        sender_display_name: None,
        text: "hi".into(),
        message_id: Some("om_1".into()),
        thread_id: None,
        message_type: Some("p2p".into()),
        channel_config: json!({}),
    };
    let resolved_dm = resolve_im_connector_binding(&pool, &dm_msg)
        .await
        .expect("resolve dm");
    assert!(matches!(
        resolved_dm,
        ResolvedImTarget::Bot { ref bot, .. } if bot.id == "bot-alpha"
    ));

    let group_msg = InboundImMessage {
        chat_id: "oc_eng_room".into(),
        message_type: Some("group".into()),
        ..dm_msg.clone()
    };
    let resolved_group = resolve_im_connector_binding(&pool, &group_msg)
        .await
        .expect("resolve group");
    assert!(matches!(
        resolved_group,
        ResolvedImTarget::Group { ref group, ref roster, .. }
            if group.id == "grp-eng" && roster.len() == 2
    ));

    let other_platform = InboundImMessage {
        platform: ImPlatform::Slack,
        channel_id: "ch-other".into(),
        chat_id: "C999".into(),
        ..dm_msg
    };
    assert!(
        resolve_im_connector_binding(&pool, &other_platform)
            .await
            .is_none()
    );
}

#[tokio::test]
async fn who_can_ask_enforces_all_four_modes_ack_reactions_and_needs_you_item() {
    use api_types::bot_v2::{WhoCanAskConfig, WhoCanAskPolicy};
    use db::models::bot_v2::{NewBotRow, UpsertBotConnectorBindingRow};

    let pool = bot_v2_test_pool().await;
    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-sec".into(),
            slug: "sec".into(),
            name: "Sec Bot".into(),
            home_path: "/tmp/bots/sec".into(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("create bot");

    let upsert_mode = |mode: WhoCanAskPolicy, allowlist: Vec<String>| {
        let pool = pool.clone();
        async move {
            BotConnectorBindingDb::upsert(
                &pool,
                UpsertBotConnectorBindingRow {
                    id: "bind-sec".into(),
                    owner_kind: ConnectorOwnerKind::Bot,
                    owner_id: "bot-sec".into(),
                    binding_id: "sl-sec".into(),
                    connector_kind: ConnectorBindingKind::ImChannel,
                    account_id: None,
                    config_json: json!({
                        "platform": "slack",
                        "channelId": "ch-sl-sec",
                        "ownerIds": ["U_OWNER"],
                        "ownerChatId": "D_OWNER"
                    }),
                    allowed_tools: Vec::new(),
                    inheritable_by_workers: false,
                    who_can_ask: Some(WhoCanAskConfig {
                        policy: mode,
                        allowlist,
                    }),
                    enabled: true,
                },
            )
            .await
            .expect("upsert binding");
        }
    };

    let make_msg = |sender: &str, mid: &str, text: &str| InboundImMessage {
        platform: ImPlatform::Slack,
        channel_id: "ch-sl-sec".into(),
        chat_id: "C_SEC".into(),
        sender_id: sender.into(),
        sender_display_name: None,
        text: text.into(),
        message_id: Some(mid.into()),
        thread_id: Some(mid.into()),
        message_type: Some("channel".into()),
        channel_config: json!({}),
    };

    // 1. OwnerOnly: owner allowed (+ ack), non-owner denied (no ack)
    upsert_mode(WhoCanAskPolicy::OwnerOnly, vec![]).await;
    let adapter = RecordingReactionAdapter::new();
    let owner_res = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &make_msg("U_OWNER", "1700.1", "status?"),
    )
    .await;
    match &owner_res {
        InboundImRouteOutcome::DeliveredToBot {
            bot_id,
            thread_key,
            ack_handle,
            ..
        } => {
            assert_eq!(bot_id, "bot-sec");
            assert!(ack_handle.is_some());
            assert!(get_im_reply_route(thread_key).is_some());
        }
        other => panic!("expected DeliveredToBot, got {other:?}"),
    }
    assert_eq!(adapter.added.lock().expect("lock").len(), 1);
    assert_eq!(adapter.added.lock().expect("lock")[0].emoji, "👀");

    let denied = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &make_msg("U_OUTSIDER", "1700.2", "secret?"),
    )
    .await;
    assert!(matches!(denied, InboundImRouteOutcome::Denied { .. }));
    assert_eq!(adapter.added.lock().expect("lock").len(), 1);

    // 2. Allowlist: allowlisted user allowed (+ ack), outsider denied
    upsert_mode(WhoCanAskPolicy::Allowlist, vec!["U_FRIEND".into()]).await;
    let friend_res = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &make_msg("U_FRIEND", "1700.3", "help"),
    )
    .await;
    assert!(matches!(
        friend_res,
        InboundImRouteOutcome::DeliveredToBot { .. }
    ));
    assert_eq!(adapter.added.lock().expect("lock").len(), 2);

    let outsider_res = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &make_msg("U_OUTSIDER", "1700.4", "help"),
    )
    .await;
    assert!(matches!(outsider_res, InboundImRouteOutcome::Denied { .. }));
    assert_eq!(adapter.added.lock().expect("lock").len(), 2);

    // 3. AllowlistWithApproval: outsider blocked (no ack), creates BotItem(needs_you) + owner outbox
    upsert_mode(
        WhoCanAskPolicy::AllowlistWithApproval,
        vec!["U_FRIEND".into()],
    )
    .await;
    let approval_res = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &make_msg("U_EXTERNAL", "1700.5", "Can we rotate prod keys?"),
    )
    .await;
    let item_id = match approval_res {
        InboundImRouteOutcome::ApprovalRequired {
            bot_id,
            item_id,
            holding_notice,
            ..
        } => {
            assert_eq!(bot_id, "bot-sec");
            assert!(holding_notice.is_some());
            item_id
        }
        other => panic!("expected ApprovalRequired, got {other:?}"),
    };
    assert_eq!(adapter.added.lock().expect("lock").len(), 2);

    let item = SqliteBotItemService::new(pool.clone())
        .get_item(&item_id)
        .await
        .expect("needs_you item exists");
    assert_eq!(item.status, BotItemStatus::NeedsYou);
    assert_eq!(item.source_kind, BotItemSourceKind::Im);
    let payload = item.needs_you_payload.expect("needs_you payload");
    assert_eq!(payload["senderId"], "U_EXTERNAL");
    assert_eq!(payload["channelId"], "ch-sl-sec");

    let outbox_rows = SqlitePulseStore::new(pool.clone())
        .claim_due_outbox(&Utc::now().to_rfc3339(), 10)
        .await
        .expect("claim outbox");
    assert_eq!(outbox_rows.len(), 1);
    assert_eq!(outbox_rows[0].target_kind, "user_interaction_mirror");
    assert_eq!(outbox_rows[0].payload["destination"], "im:slack:D_OWNER");

    // 4. Open: any sender allowed (+ ack)
    upsert_mode(WhoCanAskPolicy::Open, vec![]).await;
    let open_res = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &make_msg("U_ANYONE", "1700.6", "hello world"),
    )
    .await;
    assert!(matches!(
        open_res,
        InboundImRouteOutcome::DeliveredToBot { .. }
    ));
    assert_eq!(adapter.added.lock().expect("lock").len(), 3);
}

#[tokio::test]
async fn inbound_im_group_space_routes_markdown_mentions_broadcast_and_governance_fallback() {
    use api_types::bot_v2::{GroupMemberRole, WhoCanAskConfig, WhoCanAskPolicy};
    use db::models::bot_v2::{
        GroupMembershipV2Db, NewBotRow, NewGroupSpaceV2Row, UpsertBotConnectorBindingRow,
        UpsertGroupMembershipV2Row,
    };

    let pool = bot_v2_test_pool().await;
    for (id, slug, name) in [
        ("bot-sup", "lead", "Lead Bot"),
        ("bot-code", "coder", "Coder Bot"),
        ("bot-qa", "qa", "QA Bot"),
    ] {
        BotDb::insert(
            &pool,
            NewBotRow {
                id: id.into(),
                slug: slug.into(),
                name: name.into(),
                home_path: format!("/tmp/bots/{slug}"),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .expect("create bot");
    }
    GroupSpaceV2Db::insert(
        &pool,
        NewGroupSpaceV2Row {
            id: "grp-squad".into(),
            slug: "squad".into(),
            name: "Release Squad".into(),
            home_path: "/tmp/groups/squad".into(),
            governance_mode: GroupGovernanceMode::SupervisorLed,
            tag_hue: None,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("create group");
    for (mid, bot_id, role) in [
        ("gm-sup", "bot-sup", GroupMemberRole::Supervisor),
        ("gm-code", "bot-code", GroupMemberRole::Member),
        ("gm-qa", "bot-qa", GroupMemberRole::Member),
    ] {
        GroupMembershipV2Db::upsert(
            &pool,
            UpsertGroupMembershipV2Row {
                id: mid.into(),
                group_id: "grp-squad".into(),
                bot_id: bot_id.into(),
                role,
            },
        )
        .await
        .expect("upsert member");
    }
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-squad".into(),
            owner_kind: ConnectorOwnerKind::Group,
            owner_id: "grp-squad".into(),
            binding_id: "feishu-squad".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: None,
            config_json: json!({
                "platform": "feishu",
                "channelId": "ch-squad",
                "chatId": "oc_squad"
            }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: Some(WhoCanAskConfig {
                policy: WhoCanAskPolicy::Open,
                allowlist: vec![],
            }),
            enabled: true,
        },
    )
    .await
    .expect("bind squad");

    let make_msg = |mid: &str, text: &str| InboundImMessage {
        platform: ImPlatform::Feishu,
        channel_id: "ch-squad".into(),
        chat_id: "oc_squad".into(),
        sender_id: "ou_user".into(),
        sender_display_name: None,
        text: text.into(),
        message_id: Some(mid.into()),
        thread_id: None,
        message_type: Some("group".into()),
        channel_config: json!({}),
    };

    // Explicit Markdown @mention routes only to mentioned bot (ignoring code spans!)
    let adapter = RecordingReactionAdapter::new();
    let explicit = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &make_msg("om_1", "Hey @coder please fix this (do not ping `@qa`)"),
    )
    .await;
    match explicit {
        InboundImRouteOutcome::DeliveredToGroup {
            target_bot_ids,
            mailbox_item_ids,
            ..
        } => {
            assert_eq!(target_bot_ids, vec!["bot-code".to_string()]);
            assert_eq!(mailbox_item_ids.len(), 1);
        }
        other => panic!("expected DeliveredToGroup, got {other:?}"),
    }

    // Broadcast @all routes to all 3 active bots ordered by governance role priority
    let broadcast = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &make_msg("om_2", "@all standup time"),
    )
    .await;
    match broadcast {
        InboundImRouteOutcome::DeliveredToGroup { target_bot_ids, .. } => {
            assert_eq!(target_bot_ids, vec!["bot-sup", "bot-code", "bot-qa"]);
        }
        other => panic!("expected broadcast DeliveredToGroup, got {other:?}"),
    }

    // Unmentioned message in SupervisorLed group routes to Supervisor
    let fallback = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &make_msg("om_3", "What is the release status?"),
    )
    .await;
    match fallback {
        InboundImRouteOutcome::DeliveredToGroup { target_bot_ids, .. } => {
            assert_eq!(target_bot_ids, vec!["bot-sup".to_string()]);
        }
        other => panic!("expected fallback DeliveredToGroup, got {other:?}"),
    }
}

#[test]
fn extract_im_assistant_reply_preserves_multiline_markdown_and_never_echoes_user_or_tool_only_turns()
 {
    let make_row = |row_id: &str, turn_id: &str, role: &str, blocks: Value| -> TimelineRow {
        serde_json::from_value(json!({
            "row_id": row_id,
            "revision": 1,
            "row": {
                "kind": "message_turn",
                "phase": "complete",
                "turn": {
                    "id": turn_id,
                    "role": role,
                    "blocks": blocks,
                    "timestamp": "2026-01-01T00:00:00Z"
                }
            }
        }))
        .expect("valid TimelineRow")
    };

    let target_turn_id = Uuid::new_v4();
    let older_turn_id = Uuid::new_v4();

    // 1. Multiline Markdown reply from matching Assistant turn is preserved verbatim (newlines intact)
    let multiline_md = "## Release Summary\r\n- Item A\r\n- Item B\n\n```rust\nfn ok() {}\n```";
    let rows = vec![
        make_row(
            &format!("assistant:{target_turn_id}"),
            &target_turn_id.to_string(),
            "assistant",
            json!([
                { "type": "text", "text": multiline_md },
                { "type": "text", "text": "Next steps:\n1. Ship it" }
            ]),
        ),
        make_row(
            "user:1",
            "u1",
            "user",
            json!([{ "type": "text", "text": "Please summarize the release" }]),
        ),
    ];
    let extracted = extract_assistant_reply_from_timeline_rows(&rows, Some(target_turn_id), 4000)
        .expect("assistant reply should be extracted");
    assert!(extracted.contains("## Release Summary\n- Item A\n- Item B"));
    assert!(extracted.contains("```rust\nfn ok() {}\n```\nNext steps:\n1. Ship it"));

    // 2. Tool-only Assistant turn returns None (NEVER echoes user input or replays older turn)
    let tool_only_rows = vec![
        make_row(
            &format!("assistant:{target_turn_id}"),
            &target_turn_id.to_string(),
            "assistant",
            json!([
                { "type": "thinking", "text": "calling tool..." }
            ]),
        ),
        make_row(
            "user:2",
            "u2",
            "user",
            json!([{ "type": "text", "text": "Do NOT echo this user prompt" }]),
        ),
        make_row(
            &format!("assistant:{older_turn_id}"),
            &older_turn_id.to_string(),
            "assistant",
            json!([{ "type": "text", "text": "Old stale assistant message" }]),
        ),
    ];
    assert_eq!(
        extract_assistant_reply_from_timeline_rows(&tool_only_rows, Some(target_turn_id), 4000),
        None
    );

    // 3. When newest row is a User turn (assistant produced no row yet), returns None (never echoes user)
    let user_latest_rows = vec![
        make_row(
            "user:3",
            "u3",
            "user",
            json!([{ "type": "text", "text": "User message only" }]),
        ),
        make_row(
            &format!("assistant:{older_turn_id}"),
            &older_turn_id.to_string(),
            "assistant",
            json!([{ "type": "text", "text": "Earlier assistant reply" }]),
        ),
    ];
    assert_eq!(
        extract_assistant_reply_from_timeline_rows(&user_latest_rows, None, 4000),
        None
    );
    assert_eq!(
        extract_assistant_reply_from_timeline_rows(&user_latest_rows, Some(target_turn_id), 4000),
        None
    );
}

#[tokio::test]
async fn group_im_inbound_emits_group_space_changed_and_backfills_dispatched_turns() {
    use api_types::bot_v2::{GroupMemberRole, WhoCanAskConfig, WhoCanAskPolicy};
    use db::models::bot_v2::{
        GroupMembershipV2Db, NewBotRow, NewGroupSpaceV2Row, UpsertBotConnectorBindingRow,
        UpsertGroupMembershipV2Row,
    };

    let pool = bot_v2_test_pool().await;
    let bus = Arc::new(HostEventBus::new());
    let mut rx = bus.subscribe();
    register_bot_v2_event_bus(bus);

    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-im-grp-1".into(),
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
    GroupSpaceV2Db::insert(
        &pool,
        NewGroupSpaceV2Row {
            id: "grp-im-live".into(),
            slug: "im-live".into(),
            name: "IM Live Group".into(),
            home_path: "/tmp/groups/im-live".into(),
            governance_mode: GroupGovernanceMode::SupervisorLed,
            tag_hue: None,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("create group");
    GroupMembershipV2Db::upsert(
        &pool,
        UpsertGroupMembershipV2Row {
            id: "gm-im-live".into(),
            group_id: "grp-im-live".into(),
            bot_id: "bot-im-grp-1".into(),
            role: GroupMemberRole::Supervisor,
        },
    )
    .await
    .expect("upsert member");
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-im-live".into(),
            owner_kind: ConnectorOwnerKind::Group,
            owner_id: "grp-im-live".into(),
            binding_id: "feishu-live".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: None,
            config_json: json!({
                "platform": "feishu",
                "channelId": "ch-im-live",
                "chatId": "oc_im_live"
            }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: Some(WhoCanAskConfig {
                policy: WhoCanAskPolicy::Open,
                allowlist: vec![],
            }),
            enabled: true,
        },
    )
    .await
    .expect("bind group");

    let adapter = RecordingReactionAdapter::new();
    let outcome = route_inbound_im_message_with_deps(
        &pool,
        None,
        Some(&adapter),
        &InboundImMessage {
            platform: ImPlatform::Feishu,
            channel_id: "ch-im-live".into(),
            chat_id: "oc_im_live".into(),
            sender_id: "ou_tester".into(),
            sender_display_name: Some("Alice".into()),
            text: "Check prod health".into(),
            message_id: Some("om_live_1".into()),
            thread_id: None,
            message_type: Some("group".into()),
            channel_config: json!({}),
        },
    )
    .await;

    let mailbox_item_id = match outcome {
        InboundImRouteOutcome::DeliveredToGroup {
            mailbox_item_ids, ..
        } => mailbox_item_ids.into_iter().next().expect("mailbox item"),
        other => panic!("expected DeliveredToGroup, got {other:?}"),
    };

    // 1. Verify GroupSpaceChanged was broadcast live on the HostEventBus
    let mut saw_group_changed = false;
    while let Ok(evt) = rx.try_recv() {
        if evt.channel == BOT_V2_HOST_EVENT
            && evt.payload.get("kind").and_then(Value::as_str) == Some("group_space_changed")
            && evt.payload.get("groupId").and_then(Value::as_str) == Some("grp-im-live")
        {
            saw_group_changed = true;
            break;
        }
    }
    assert!(
        saw_group_changed,
        "expected BotHostEvent::GroupSpaceChanged to be emitted on inbound Group IM message"
    );

    // 2. Verify route carries group_message_id and backfill updates dispatched_turns_json
    let route = take_im_reply_route(&mailbox_item_id).expect("route registered");
    let group_msg_id = route
        .group_message_id
        .clone()
        .expect("group_message_id attached to route");
    let updated = backfill_group_message_dispatched_turn(
        &pool,
        &group_msg_id,
        GroupChatDispatchedTurn {
            bot_id: "bot-im-grp-1".into(),
            conversation_id: "conv-grp-1".into(),
            turn_id: "turn-grp-1".into(),
            fallback_content: None,
            fallback_sender_name: None,
        },
    )
    .await
    .expect("backfill dispatched turn");
    assert!(updated);

    let messages = GroupChatMessageV2Db::list_by_group(&pool, "grp-im-live", Some(10))
        .await
        .expect("list group messages");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].id, group_msg_id);
    assert_eq!(messages[0].dispatched_turns.len(), 1);
    assert_eq!(messages[0].dispatched_turns[0].bot_id, "bot-im-grp-1");
    assert_eq!(
        messages[0].dispatched_turns[0].conversation_id,
        "conv-grp-1"
    );
    assert_eq!(messages[0].dispatched_turns[0].turn_id, "turn-grp-1");
}

#[tokio::test]
async fn weixin_bot_v2_channel_defaults_to_ilink_transport_and_base_url() {
    use db::models::bot_v2::{NewBotRow, UpsertBotConnectorBindingRow};

    let pool = bot_v2_test_pool().await;
    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-wx-1".into(),
            slug: "wx-bot".into(),
            name: "Weixin Bot".into(),
            home_path: "/tmp/bots/wx-bot".into(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .expect("create bot");

    // Binding omits `mode` and `base_url` — must default to `ilink` + DEFAULT_WEIXIN_ILINK_BASE_URL
    BotConnectorBindingDb::upsert(
        &pool,
        UpsertBotConnectorBindingRow {
            id: "bind-wx-ilink".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-wx-1".into(),
            binding_id: "wx-default".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: None,
            config_json: json!({
                "platform": "weixin",
                "channelId": "ch-wx-default-test",
                "botToken": "ilink-token-xyz"
            }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("upsert weixin binding");

    let targets = inbound_targets(&pool).await.expect("load inbound targets");
    let wx_target = targets
        .iter()
        .find(|t| t.channel_id == "ch-wx-default-test")
        .expect("Weixin Bot V2 binding without explicit mode must default to ilink target");
    assert_eq!(wx_target.kind, "weixin");
    assert_eq!(wx_target.token, "ilink-token-xyz");
    assert_eq!(config_str(&wx_target.config, "mode"), "ilink");
    assert_eq!(
        config_str(&wx_target.config, "base_url"),
        DEFAULT_WEIXIN_ILINK_BASE_URL
    );

    // Explicit `wecom` passive mode should NOT enroll into ilink polling and should report `webhook` state
    let mut passive_targets = Vec::new();
    let mut seen = HashSet::new();
    push_inbound_target_for_channel(
        &mut passive_targets,
        &mut seen,
        "ch-wx-wecom-passive".into(),
        "weixin",
        "tok".into(),
        json!({ "mode": "wecom" }),
    );
    assert!(passive_targets.is_empty());
    assert_eq!(
        connection_states()
            .lock()
            .expect("lock connection states")
            .get("ch-wx-wecom-passive")
            .map(String::as_str),
        Some("webhook")
    );
}

#[tokio::test]
async fn needs_you_im_approve_and_deny_callbacks_wake_pulse_outbox_immediately() {
    use db::models::bot_v2::{NewBotRow, UpsertBotConnectorBindingRow};

    let pool = bot_v2_test_pool().await;
    ensure_pulse_schema(&pool).await.expect("pulse schema");

    BotDb::insert(
        &pool,
        NewBotRow {
            id: "bot-ny-wake".into(),
            slug: "ny-wake-bot".into(),
            name: "NY Wake Bot".into(),
            home_path: "/tmp/bots/ny-wake-bot".into(),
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
            id: "bind-ny-wake".into(),
            owner_kind: ConnectorOwnerKind::Bot,
            owner_id: "bot-ny-wake".into(),
            binding_id: "tg-ny".into(),
            connector_kind: ConnectorBindingKind::ImChannel,
            account_id: None,
            config_json: json!({
                "platform": "telegram",
                "channelId": "ch-tg-ny",
                "ownerId": "owner-99"
            }),
            allowed_tools: Vec::new(),
            inheritable_by_workers: false,
            who_can_ask: None,
            enabled: true,
        },
    )
    .await
    .expect("upsert owner binding");

    let item_service = SqliteBotItemService::new(pool.clone());
    let approve_item = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-ny-wake".into(),
            group_id: None,
            parent_item_id: None,
            title: "Approve external ask".into(),
            summary: "Guest asked for status".into(),
            status: BotItemStatus::NeedsYou,
            priority: BotItemPriority::High,
            source_kind: BotItemSourceKind::Im,
            source_ref: Some("ch-tg-ny".into()),
            needs_you_reason: Some("WhoCanAsk owner approval required".into()),
            needs_you_payload: Some(json!({
                "kind": "im_who_can_ask_approval",
                "platform": "telegram",
                "chatId": "chat-guest",
                "senderId": "guest-1",
                "originalText": "Please summarize today's release"
            })),
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create approve item");

    let approve_cb = InboundImMessage {
        platform: ImPlatform::Telegram,
        channel_id: "ch-tg-ny".into(),
        chat_id: "chat-owner".into(),
        sender_id: "owner-99".into(),
        sender_display_name: Some("Owner".into()),
        text: format!("cb:ny:approve:{}", approve_item.id),
        message_id: Some("m-approve".into()),
        thread_id: None,
        message_type: Some("private".into()),
        channel_config: json!({}),
    };

    // Arm listener BEFORE resolving so any synchronous notify_one() is captured immediately.
    let approve_woken = pulse_outbox_wake().notified();
    tokio::pin!(approve_woken);
    approve_woken.as_mut().enable();

    let approve_reply =
        handle_needs_you_callback_with_wake(&pool, &approve_cb, &approve_cb.text).await;
    assert!(
        approve_reply.text.starts_with("Approved "),
        "expected Approved reply, got {:?}",
        approve_reply.text
    );
    tokio::time::timeout(Duration::from_millis(250), approve_woken)
        .await
        .expect("cb:ny:approve must immediately wake pulse_outbox_wake()");

    // Verify the approved mailbox item was enqueued for immediate pickup.
    let store = SqlitePulseStore::new(pool.clone());
    let claimed = store
        .claim_next_bot_turn("bot-ny-wake", &Utc::now().to_rfc3339())
        .await
        .expect("claim bot turn");
    assert!(
        claimed.is_some(),
        "approved im_who_can_ask_approval item must be queued in pulse_bot_mailbox"
    );

    // Also verify cb:ny:deny triggers instant wake.
    let deny_item = item_service
        .create_item(CreateBotItemRequest {
            bot_id: "bot-ny-wake".into(),
            group_id: None,
            parent_item_id: None,
            title: "Deny external ask".into(),
            summary: "Guest asked for secrets".into(),
            status: BotItemStatus::NeedsYou,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::Im,
            source_ref: Some("ch-tg-ny".into()),
            needs_you_reason: Some("WhoCanAsk owner approval required".into()),
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        })
        .await
        .expect("create deny item");

    let deny_cb = InboundImMessage {
        text: format!("cb:ny:deny:{}", deny_item.id),
        message_id: Some("m-deny".into()),
        ..approve_cb
    };
    let deny_woken = pulse_outbox_wake().notified();
    tokio::pin!(deny_woken);
    deny_woken.as_mut().enable();

    let deny_reply = handle_needs_you_callback_with_wake(&pool, &deny_cb, &deny_cb.text).await;
    assert!(
        deny_reply.text.starts_with("Denied "),
        "expected Denied reply, got {:?}",
        deny_reply.text
    );
    tokio::time::timeout(Duration::from_millis(250), deny_woken)
        .await
        .expect("cb:ny:deny must immediately wake pulse_outbox_wake()");
}

fn make_test_reply_route(tag: &str) -> ImReplyRouteContext {
    ImReplyRouteContext {
        platform: ImPlatform::Telegram,
        channel_id: format!("ch-{tag}"),
        chat_id: format!("chat-{tag}"),
        reply_to_message_id: Some(format!("msg-{tag}")),
        thread_id: Some(format!("thread-{tag}")),
        message_type: Some("private".to_string()),
        account_id: Some(format!("acct-{tag}")),
        binding_id: Some(format!("bind-{tag}")),
        owner_kind: ConnectorOwnerKind::Bot,
        owner_id: format!("bot-{tag}"),
        group_message_id: None,
        ack_handle: None,
    }
}

#[test]
fn im_conv_reply_queue_resolves_two_queued_turns_in_strict_fifo_order() {
    let conv_id = Uuid::new_v4();
    let conv_str = conv_id.to_string();
    let real_turn_1 = Uuid::new_v4();
    let real_turn_2 = Uuid::new_v4();

    enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("first"));
    enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("second"));

    let r1 = take_im_reply_route_for_turn(conv_id, real_turn_1)
        .expect("first queued turn must resolve first route");
    assert_eq!(r1.chat_id, "chat-first");
    assert_eq!(r1.reply_to_message_id.as_deref(), Some("msg-first"));

    let r2 = take_im_reply_route_for_turn(conv_id, real_turn_2)
        .expect("second queued turn must resolve second route");
    assert_eq!(r2.chat_id, "chat-second");
    assert_eq!(r2.reply_to_message_id.as_deref(), Some("msg-second"));

    assert!(
        take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).is_none(),
        "queue must be empty after draining all enqueued routes"
    );
}

#[test]
fn cancel_im_conv_reply_route_pops_failed_dispatch_without_disturbing_earlier_routes() {
    let conv_id = Uuid::new_v4();
    let conv_str = conv_id.to_string();

    enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("keep-1"));
    enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("keep-2"));
    enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("failed-dispatch"));

    cancel_im_conv_reply_route(&conv_str);

    let r1 = take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).expect("keep-1 route");
    assert_eq!(r1.chat_id, "chat-keep-1");
    let r2 = take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).expect("keep-2 route");
    assert_eq!(r2.chat_id, "chat-keep-2");
    assert!(
        take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).is_none(),
        "cancelled route must not remain in FIFO queue"
    );

    // Cancelling an empty/unknown conversation is a safe no-op.
    cancel_im_conv_reply_route(&conv_str);
}

#[test]
fn im_reply_route_store_prunes_expired_routes_and_queues() {
    let mut store = ImReplyRouteStore::default();
    let t0 = Instant::now();
    let t_fresh = t0 + Duration::from_secs(60);
    let t_expired = t0 + IM_REPLY_ROUTE_TTL + Duration::from_secs(1);

    let conv_expired = Uuid::new_v4();
    let conv_mixed = Uuid::new_v4();

    store.register("thread:stale", make_test_reply_route("stale-thread"), t0);
    store.register(
        "thread:fresh",
        make_test_reply_route("fresh-thread"),
        t_fresh,
    );
    store.enqueue_conv(
        &conv_expired.to_string(),
        make_test_reply_route("expired-q"),
        t0,
    );
    store.enqueue_conv(
        &conv_mixed.to_string(),
        make_test_reply_route("mixed-old"),
        t0,
    );
    store.enqueue_conv(
        &conv_mixed.to_string(),
        make_test_reply_route("mixed-new"),
        t_fresh,
    );

    // At `t_expired`, `t0` entries have exceeded TTL while `t_fresh` entries are still live.
    assert!(store.get("thread:stale", t_expired).is_none());
    assert_eq!(
        store
            .get("thread:fresh", t_expired)
            .expect("fresh thread route stays live")
            .chat_id,
        "chat-fresh-thread"
    );
    assert!(
        !store.routes.contains_key("thread:stale"),
        "expired route entry must be evicted from map"
    );

    assert!(
        store
            .take_for_turn(conv_expired, Uuid::new_v4(), t_expired)
            .is_none()
    );
    assert!(
        !store.conv_queues.contains_key(&conv_expired.to_string()),
        "expired conversation queue key must be evicted"
    );

    let mixed = store
        .take_for_turn(conv_mixed, Uuid::new_v4(), t_expired)
        .expect("fresh entry in mixed queue must survive pruning of older entry");
    assert_eq!(mixed.chat_id, "chat-mixed-new");
    assert!(
        !store.conv_queues.contains_key(&conv_mixed.to_string()),
        "emptied conversation queue key must be removed"
    );
}

#[test]
fn turn_exact_route_takes_precedence_over_conv_queue_and_legacy_conv_fallback() {
    let conv_id = Uuid::new_v4();
    let conv_str = conv_id.to_string();
    let exact_turn_id = Uuid::new_v4();
    let queued_turn_id = Uuid::new_v4();
    let legacy_turn_id = Uuid::new_v4();

    register_im_reply_route(
        format!("conv:{conv_id}"),
        make_test_reply_route("legacy-conv"),
    );
    enqueue_im_conv_reply_route(&conv_str, make_test_reply_route("fifo-queued"));
    register_im_reply_route(
        format!("turn:{exact_turn_id}"),
        make_test_reply_route("exact-turn"),
    );

    // 1. Exact `turn:{turn_id}` wins first without consuming the FIFO queue.
    let r_exact = take_im_reply_route_for_turn(conv_id, exact_turn_id)
        .expect("exact turn route must resolve first");
    assert_eq!(r_exact.chat_id, "chat-exact-turn");

    // 2. Next turn resolves from the per-conversation FIFO queue.
    let r_queued = take_im_reply_route_for_turn(conv_id, queued_turn_id)
        .expect("FIFO queued route must resolve second");
    assert_eq!(r_queued.chat_id, "chat-fifo-queued");

    // 3. Once the FIFO queue is empty, legacy `conv:{conv_id}` fallback resolves.
    let r_legacy = take_im_reply_route_for_turn(conv_id, legacy_turn_id)
        .expect("legacy conv fallback must resolve third");
    assert_eq!(r_legacy.chat_id, "chat-legacy-conv");

    assert!(take_im_reply_route_for_turn(conv_id, Uuid::new_v4()).is_none());
}

#[test]
fn im_ws_reconnect_backoff_grows_exponentially_with_jitter_and_caps_at_60s() {
    let d0 = im_ws_reconnect_backoff(0, 0);
    let d1 = im_ws_reconnect_backoff(1, 0);
    let d2 = im_ws_reconnect_backoff(2, 0);
    let d3 = im_ws_reconnect_backoff(3, 0);
    let d4 = im_ws_reconnect_backoff(4, 0);
    let d5 = im_ws_reconnect_backoff(5, 0);
    let d9 = im_ws_reconnect_backoff(9, 999_999);
    assert_eq!(d0, Duration::from_secs(2));
    assert_eq!(d1, Duration::from_secs(4));
    assert_eq!(d2, Duration::from_secs(8));
    assert_eq!(d3, Duration::from_secs(16));
    assert_eq!(d4, Duration::from_secs(32));
    assert_eq!(d5, Duration::from_secs(60));
    assert_eq!(d9, Duration::from_secs(60));

    let with_jitter = im_ws_reconnect_backoff(1, 350);
    assert!(with_jitter > Duration::from_secs(4));
    assert!(with_jitter < Duration::from_secs(5));
}

#[test]
fn im_ws_liveness_detects_missing_pong_and_idle_timeout() {
    let t0 = Instant::now();
    assert!(!im_ws_liveness_expired(
        t0,
        None,
        t0 + Duration::from_secs(25),
        IM_WS_IDLE_TIMEOUT,
        IM_WS_PONG_TIMEOUT,
    ));
    // Pending ping unanswered past pong_timeout -> expired
    let ping_at = t0 + Duration::from_secs(30);
    assert!(!im_ws_liveness_expired(
        t0,
        Some(ping_at),
        ping_at + Duration::from_secs(10),
        IM_WS_IDLE_TIMEOUT,
        IM_WS_PONG_TIMEOUT,
    ));
    assert!(im_ws_liveness_expired(
        t0,
        Some(ping_at),
        ping_at + Duration::from_secs(30),
        IM_WS_IDLE_TIMEOUT,
        IM_WS_PONG_TIMEOUT,
    ));
    // Idle past idle_timeout without ping -> expired
    assert!(im_ws_liveness_expired(
        t0,
        None,
        t0 + Duration::from_secs(60),
        IM_WS_IDLE_TIMEOUT,
        IM_WS_PONG_TIMEOUT,
    ));
}

#[test]
fn chat_inbound_static_maps_enforce_bounded_caps() {
    for idx in 0..(MAX_IM_BRIDGE_ENTRIES + 16) {
        set_session_bridge_entry("ch-cap", &format!("u-{idx}"), format!("conv-{idx}"));
        set_folder_bridge_entry("ch-cap", &format!("u-{idx}"), Uuid::new_v4());
        set_agent_bridge_entry("ch-cap", &format!("u-{idx}"), "claude".to_string());
    }
    assert!(session_bridge().lock().expect("lock").len() <= MAX_IM_BRIDGE_ENTRIES);
    assert!(folder_bridge().lock().expect("lock").len() <= MAX_IM_BRIDGE_ENTRIES);
    assert!(agent_bridge().lock().expect("lock").len() <= MAX_IM_BRIDGE_ENTRIES);

    for idx in 0..(MAX_IM_CHANNEL_STATE_ENTRIES + 16) {
        set_connection_state(&format!("cap-chan-{idx}"), "connected");
        disconnect_chat_channel(&format!("cap-paused-{idx}"));
    }
    assert!(connection_states().lock().expect("lock").len() <= MAX_IM_CHANNEL_STATE_ENTRIES);
    assert!(paused_channels().lock().expect("lock").len() <= MAX_IM_CHANNEL_STATE_ENTRIES);
    prune_removed_channel_state("ch-cap");
}
