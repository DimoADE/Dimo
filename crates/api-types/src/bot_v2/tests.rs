use super::*;

#[test]
fn update_bot_item_request_distinguishes_absent_null_and_value() {
    let req: UpdateBotItemRequest = serde_json::from_str(
        r#"{
            "itemId": "item_1",
            "expectedVersion": 2,
            "needsYouReason": null,
            "waitingUntil": "2026-12-01T00:00:00Z"
        }"#,
    )
    .expect("deserialize UpdateBotItemRequest");

    assert_eq!(req.needs_you_reason, Some(None));
    assert_eq!(req.needs_you_payload, None);
    assert_eq!(
        req.waiting_until,
        Some(Some("2026-12-01T00:00:00Z".to_string()))
    );
    assert_eq!(req.waiting_event_topic, None);
}

#[test]
fn create_bot_request_defaults_skip_bootstrap_greeting_and_supports_opt_out() {
    let default_req: CreateBotRequest =
        serde_json::from_str(r#"{"name": "Greeting Bot"}"#).expect("deserialize default");
    assert!(!default_req.skip_bootstrap_greeting);

    let opt_out: CreateBotRequest =
        serde_json::from_str(r#"{"name": "Quiet Bot", "skipBootstrapGreeting": true}"#)
            .expect("deserialize opt-out");
    assert!(opt_out.skip_bootstrap_greeting);
}

#[test]
fn bot_worker_completion_wake_roundtrips_all_variants_and_aliases() {
    assert_eq!(
        serde_json::from_str::<BotWorkerCompletionWake>(r#""always""#).unwrap(),
        BotWorkerCompletionWake::Always
    );
    assert_eq!(
        serde_json::from_str::<BotWorkerCompletionWake>(r#""settled_only""#).unwrap(),
        BotWorkerCompletionWake::SettledOnly
    );
    assert_eq!(
        serde_json::from_str::<BotWorkerCompletionWake>(r#""batch_only""#).unwrap(),
        BotWorkerCompletionWake::SettledOnly
    );
    assert_eq!(
        serde_json::from_str::<BotWorkerCompletionWake>(r#""silent""#).unwrap(),
        BotWorkerCompletionWake::Silent
    );
    assert_eq!(
        BotWorkerCompletionWake::from_str("batch_only").unwrap(),
        BotWorkerCompletionWake::SettledOnly
    );
    assert_eq!(BotWorkerCompletionWake::Silent.as_str(), "silent");
}

#[test]
fn bot_interaction_origin_roundtrips_and_defaults_for_legacy_records() {
    let group_origin = BotInteractionOrigin::group_chat(
        "bot_1",
        "grp_1",
        Some("sess_1".to_string()),
        Some("conv_1".to_string()),
    );
    assert_eq!(group_origin.effective_group_id(), Some("grp_1"));
    let json = serde_json::to_value(&group_origin).expect("serialize origin");
    assert_eq!(json["kind"], "group_chat");
    assert_eq!(json["botId"], "bot_1");
    assert_eq!(json["groupId"], "grp_1");
    assert_eq!(json["groupSessionId"], "sess_1");
    assert_eq!(json["conversationId"], "conv_1");
    let parsed: BotInteractionOrigin = serde_json::from_value(json).expect("deserialize");
    assert_eq!(parsed, group_origin);

    let dm_origin = BotInteractionOrigin::bot_dm("bot_1", None);
    assert_eq!(dm_origin.effective_group_id(), None);

    let legacy_offer: BotConnectorOfferRecord = serde_json::from_value(serde_json::json!({
        "offerId": "off_1",
        "botId": "bot_1",
        "connectorKind": "mcp_server",
        "name": "Google",
        "summary": "Connect Google",
        "createdAt": "2026-12-08T00:00:00Z"
    }))
    .expect("legacy offer without origin must deserialize");
    assert_eq!(legacy_offer.origin, None);
}
