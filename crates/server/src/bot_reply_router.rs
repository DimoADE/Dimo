//! Origin-aware reply routing and group interactive card aggregation for Bot v2.
//!
//! Ensures every internal Bot wake (`NeedsYou` resolution, Google guided setup step/OAuth,
//! connector offer acceptance, worker settlement, and Pulse automation) routes strictly back to
//! the originating surface (`BotDm` vs `GroupChat`) through [`crate::bot_turn_queue::BotTurnQueue`],
//! preventing cross-room reply leaks into 1v1 private chats.

use std::collections::HashMap;

use api_types::bot_v2::{
    BotConnectorOfferRecord, BotHostEvent, BotInteractionOrigin, BotItemRecord, BotItemStatus,
    GoogleSetupRunState, GoogleSetupSnapshot, GroupInteractiveCardsSnapshot,
};
use bots::{BotResult, GroupSpaceV2Service};

use crate::{
    bot_runtime::BotRuntime,
    bot_turn_queue::{BotTurnDispatchError, QueuedBotTurn, QueuedTurnKind, TurnPriority},
};

/// Tracks a group internal wake whose input was queued behind an in-flight turn so its
/// placeholder `input_id` in `group_chat_messages_v2.dispatched_turns_json` is rewritten to the
/// real `turn_id` once that turn finishes.
#[derive(Debug, Clone)]
pub(crate) struct PendingGroupWakeTurn {
    pub group_id: String,
    pub message_id: String,
    pub bot_id: String,
    pub conversation_id: uuid::Uuid,
    pub queued_input_id: uuid::Uuid,
}

/// Reconciles any pending queued group internal-wake message whose `queued_input_id` materialized
/// into `turn_id` on `conversation_id`. Returns the affected `group_id`s for UI refresh.
pub(crate) async fn reconcile_pending_group_wake_turns(
    pool: &sqlx::SqlitePool,
    pending: &std::sync::Mutex<Vec<PendingGroupWakeTurn>>,
    conversation_id: uuid::Uuid,
    turn_id: uuid::Uuid,
) -> Vec<String> {
    let candidates: Vec<PendingGroupWakeTurn> = {
        let guard = pending.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .filter(|entry| entry.conversation_id == conversation_id)
            .cloned()
            .collect()
    };
    if candidates.is_empty() {
        return Vec::new();
    }

    let mut matched_ids = Vec::new();
    let mut updated_groups = Vec::new();
    for entry in candidates {
        let input_turn_id = sqlx::query_scalar::<_, Option<String>>(
            "SELECT turn_id FROM conversation_inputs WHERE id = ?1",
        )
        .bind(entry.queued_input_id.to_string())
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .flatten();
        if input_turn_id.as_deref() != Some(&turn_id.to_string()) {
            continue;
        }
        let turn_row = api_types::bot_v2::GroupChatDispatchedTurn {
            bot_id: entry.bot_id.clone(),
            conversation_id: entry.conversation_id.to_string(),
            turn_id: turn_id.to_string(),
            fallback_content: None,
            fallback_sender_name: None,
        };
        if let Ok(dispatched_json) = serde_json::to_string(&vec![turn_row]) {
            let _ = sqlx::query(
                "UPDATE group_chat_messages_v2 SET dispatched_turns_json = ?1 WHERE id = ?2",
            )
            .bind(dispatched_json)
            .bind(&entry.message_id)
            .execute(pool)
            .await;
            updated_groups.push(entry.group_id.clone());
        }
        matched_ids.push(entry.queued_input_id);
    }

    if !matched_ids.is_empty() {
        let mut guard = pending.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|entry| !matched_ids.contains(&entry.queued_input_id));
    }
    updated_groups
}

/// Resolves the canonical [`BotInteractionOrigin`] for an item/worker that may belong to a group.
pub fn origin_for_bot_or_group(bot_id: &str, group_id: Option<&str>) -> BotInteractionOrigin {
    if let Some(gid) = group_id.map(str::trim).filter(|g| !g.is_empty()) {
        BotInteractionOrigin::group_chat(bot_id, gid, None, None)
    } else {
        BotInteractionOrigin::bot_dm(bot_id, None)
    }
}

/// Dispatches a single dequeued [`QueuedBotTurn`] to either the originating GroupSpace member
/// conversation or the Bot's 1v1 DM conversation, honoring [`QueuedTurnKind`].
pub async fn dispatch_queued_turn(
    runtime: &BotRuntime,
    turn: &QueuedBotTurn,
) -> Result<(), BotTurnDispatchError> {
    let result = if let Some(group_id) = turn.origin.effective_group_id() {
        runtime
            .send_bot_group_chat_internal_wake(
                group_id,
                turn.origin.group_session_id.as_deref(),
                &turn.origin.bot_id,
                &turn.prompt,
                &turn.event_kind,
                &turn.principal_source,
            )
            .await
            .map(|_| ())
    } else if turn.kind == QueuedTurnKind::UserMessage {
        runtime
            .send_bot_chat_message(&turn.origin.bot_id, &turn.prompt, &turn.principal_source)
            .await
            .map(|_| ())
    } else {
        runtime
            .send_bot_dm_internal_wake(
                &turn.origin.bot_id,
                &turn.prompt,
                &turn.event_kind,
                &turn.principal_source,
            )
            .await
            .map(|_| ())
    };

    result.map_err(|err| {
        if matches!(err, bots::BotError::NotFound(_) | bots::BotError::InvalidInput(_)) {
            BotTurnDispatchError::non_retryable(err.to_string())
        } else {
            BotTurnDispatchError::retryable(err.to_string())
        }
    })
}

/// Emits a structured [`BotHostEvent::InternalWakeFailed`] push event when a queued wake fails.
pub fn emit_internal_wake_failed(
    runtime: &BotRuntime,
    turn: &QueuedBotTurn,
    err: &BotTurnDispatchError,
) {
    let group_id = turn.origin.effective_group_id().map(ToOwned::to_owned);
    runtime.emit_event(BotHostEvent::InternalWakeFailed {
        bot_id: turn.origin.bot_id.clone(),
        group_id: group_id.clone(),
        conversation_id: turn.origin.conversation_id.clone(),
        event_kind: turn.event_kind.clone(),
        reason: err.reason.clone(),
        retryable: err.retryable,
    });
    if let Some(gid) = group_id {
        runtime.emit_event(BotHostEvent::GroupSpaceChanged { group_id: gid });
    }
}

/// Routes a `NeedsYou` resolution wake back to the originating group chat (if `item.group_id` is
/// set) or 1v1 DM via the per-lane serial turn queue.
pub async fn route_needs_you_resolved(
    runtime: &BotRuntime,
    item: &BotItemRecord,
    decision: &str,
    note: Option<&str>,
) {
    let note_line = note
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| format!("\n- User note: {v}"))
        .unwrap_or_default();
    let prompt = format!(
        "[NeedsYou Resolved]\n\
         - item_id: {}\n\
         - title: {}\n\
         - decision: {}\n\
         - new_status: {}{}\n\n\
         Resume or finalize this item accordingly.",
        item.id,
        item.title,
        decision.trim(),
        item.status.as_str(),
        note_line
    );
    let origin = origin_for_bot_or_group(&item.bot_id, item.group_id.as_deref());
    let turn = QueuedBotTurn::internal_event(
        origin,
        TurnPriority::InteractiveCardWake,
        Some(format!("needs_you:{}", item.id)),
        "needs_you_resolved",
        prompt,
        "bot_v2_needs_you_resolved",
    );
    if let Err(err) = runtime.turn_queue().enqueue_and_wait(turn).await {
        tracing::warn!(
            bot_id = %item.bot_id,
            group_id = ?item.group_id,
            item_id = %item.id,
            reason = %err.reason,
            "failed to wake bot coordinator after NeedsYou resolution"
        );
    }
}

/// Enqueues a Google guided-setup wake back to the run's originating room (`GroupChat` or `BotDm`).
pub fn enqueue_google_setup_wake(
    runtime: &BotRuntime,
    origin: Option<&BotInteractionOrigin>,
    bot_id: &str,
    message: String,
) {
    let resolved_origin = origin
        .cloned()
        .unwrap_or_else(|| BotInteractionOrigin::bot_dm(bot_id, None));
    let turn = QueuedBotTurn::internal_event(
        resolved_origin,
        TurnPriority::InteractiveCardWake,
        Some(format!("google_setup:{bot_id}")),
        "google_setup_wake",
        message,
        "google_setup",
    );
    runtime.turn_queue().enqueue(turn);
}

/// Enqueues a connector-offer acceptance wake back to the offer's originating room.
pub fn enqueue_connector_offer_accepted_wake(
    runtime: &BotRuntime,
    offer: &BotConnectorOfferRecord,
    binding_id: &str,
) {
    let resolved_origin = offer
        .origin
        .clone()
        .unwrap_or_else(|| BotInteractionOrigin::bot_dm(&offer.bot_id, None));
    let prompt = format!(
        "[Connector Connected]\n\
         - provider: {}\n\
         - binding_id: {}\n\
         - offer_id: {}\n\n\
         The owner accepted and connected this service. Continue helping the owner with their original request.",
        offer.provider.as_deref().unwrap_or(&offer.name),
        binding_id,
        offer.offer_id
    );
    let turn = QueuedBotTurn::internal_event(
        resolved_origin,
        TurnPriority::InteractiveCardWake,
        Some(format!("connector_offer:{}", offer.offer_id)),
        "connector_offer_accepted",
        prompt,
        "bot_v2_connector_offer",
    );
    runtime.turn_queue().enqueue(turn);
}

/// Routes a settled Bot Worker wake back to the originating group chat (if the parent `BotItem`
/// belongs to a group) or 1v1 DM through the per-lane serial turn queue.
pub async fn route_worker_settled_wake(
    runtime: &BotRuntime,
    bot_id: &str,
    item_id: &str,
    group_id: Option<&str>,
    wake_prompt: String,
) {
    let origin = origin_for_bot_or_group(bot_id, group_id);
    let turn = QueuedBotTurn::internal_event(
        origin,
        TurnPriority::WorkerSettled,
        Some(format!("worker_settled:{item_id}")),
        "worker_settled",
        wake_prompt,
        "bot_v2_worker_settled",
    );
    if let Err(err) = runtime.turn_queue().enqueue_and_wait(turn).await {
        tracing::warn!(
            bot_id = %bot_id,
            group_id = ?group_id,
            item_id = %item_id,
            reason = %err.reason,
            "failed to wake bot coordinator after worker settlement"
        );
    }
}

/// Aggregates all active inline interactive cards belonging to `group_id` across its member Bots
/// (`group_v2.interactive_cards_list`), eliminating N+1 per-member polling in the frontend.
pub async fn list_group_interactive_cards(
    runtime: &BotRuntime,
    group_id: &str,
) -> BotResult<GroupInteractiveCardsSnapshot> {
    let detail = runtime.groups.get_group(group_id).await?;
    let mut member_bot_ids: Vec<String> = detail
        .memberships
        .iter()
        .map(|m| m.bot_id.clone())
        .collect();
    member_bot_ids.sort();
    member_bot_ids.dedup();

    let mut deduped_offers: HashMap<(String, String), BotConnectorOfferRecord> = HashMap::new();
    let mut google_setup_snapshots: Vec<GoogleSetupSnapshot> = Vec::new();

    for bot_id in &member_bot_ids {
        if let Ok(offers) = runtime.list_connector_offers(bot_id).await {
            for offer in offers {
                let belongs_to_group = offer
                    .origin
                    .as_ref()
                    .and_then(|o| o.effective_group_id())
                    == Some(detail.group.id.as_str());
                if !belongs_to_group {
                    continue;
                }
                let dedup_provider = offer
                    .provider
                    .clone()
                    .or_else(|| offer.suggested_binding_id.clone())
                    .unwrap_or_else(|| offer.offer_id.clone())
                    .to_ascii_lowercase();
                let key = (bot_id.clone(), dedup_provider);
                match deduped_offers.get(&key) {
                    Some(existing) if existing.created_at >= offer.created_at => {}
                    _ => {
                        deduped_offers.insert(key, offer);
                    }
                }
            }
        }

        if let Ok(snapshot) = runtime.google_setup_get(bot_id).await
            && let Some(ref run) = snapshot.run
            && run.state != GoogleSetupRunState::Cancelled
            && run
                .origin
                .as_ref()
                .and_then(|o| o.effective_group_id())
                == Some(detail.group.id.as_str())
        {
            google_setup_snapshots.push(snapshot);
        }
    }

    let mut offers: Vec<BotConnectorOfferRecord> = deduped_offers.into_values().collect();
    offers.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    google_setup_snapshots.sort_by(|a, b| {
        let a_ts = a.run.as_ref().map(|r| r.created_at.as_str()).unwrap_or("");
        let b_ts = b.run.as_ref().map(|r| r.created_at.as_str()).unwrap_or("");
        a_ts.cmp(b_ts)
    });

    let mut needs_you_items = runtime
        .groups
        .list_group_items(&detail.group.id, Some(BotItemStatus::NeedsYou))
        .await?;
    needs_you_items.sort_by(|a, b| a.created_at.cmp(&b.created_at));

    Ok(GroupInteractiveCardsSnapshot {
        group_id: detail.group.id,
        offers,
        google_setup_snapshots,
        needs_you_items,
    })
}

#[cfg(test)]
mod tests {
    use api_types::bot_v2::{
        BotInteractionOriginKind, BotItemPriority, BotItemSourceKind, CreateBotItemRequest,
        CreateBotRequest, GroupGovernanceMode, GroupMemberRole,
    };
    use bots::{
        BotHomeService, BotItemService,
        group::{CreateGroupSpaceV2Input, GroupMemberAssignment},
    };
    use delegation::TokenPermissions;
    use serde_json::json;

    use super::*;
    use crate::{
        bot_mcp_tools::{BotMcpCallerClaims, BotMcpToolsContext, call_bot_v2_tool},
        bot_runtime::test_support::build_bot_host_test_harness,
        product_mcp::bot_coordinator_scopes,
    };

    #[tokio::test]
    async fn group_origin_cards_stay_scoped_to_group_and_aggregate_via_interactive_cards_list() {
        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Biner".to_string(),
                slug: Some("biner".to_string()),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: None,
                soul_markdown: None,
                memory_markdown: None,
                skip_bootstrap_greeting: true,
                initial_session_mode: None,
                initial_session_config: None,
                preferred_language: None,
            })
            .await
            .expect("create bot");
        let group = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Ops Group".to_string(),
                slug: Some("ops-group".to_string()),
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                charter_markdown: None,
                tag_hue: None,
                members: vec![GroupMemberAssignment {
                    bot_id: bot.id.clone(),
                    role: GroupMemberRole::Member,
                }],
            })
            .await
            .expect("create group");

        let group_origin =
            BotInteractionOrigin::group_chat(&bot.id, &group.group.id, None, None);
        let group_claims =
            BotMcpCallerClaims::coordinator(&bot.id).with_origin(group_origin.clone());

        let rt_for_offer = harness.bots.clone();
        let rt_for_google = harness.bots.clone();
        let mcp_ctx = BotMcpToolsContext::new(
            harness.bots.homes.clone(),
            harness.bots.items.clone(),
            harness.bots.workers.clone(),
            harness.bots.memory.clone(),
            harness.bots.connectors.clone(),
        )
        .with_offer_persister(std::sync::Arc::new(move |offer| {
            let rt = rt_for_offer.clone();
            Box::pin(async move {
                rt.persist_connector_offer(offer).await?;
                Ok(())
            })
        }))
        .with_google_setup_controller(std::sync::Arc::new(move |bot_id, origin, args| {
            let rt = rt_for_google.clone();
            Box::pin(async move { rt.google_setup_bot_control(&bot_id, origin, &args).await })
        }));

        let perms = TokenPermissions::default();
        let scopes = bot_coordinator_scopes();

        // 1. Bot emits connector_offer from inside Group Chat
        let offer_res = call_bot_v2_tool(
            &mcp_ctx,
            &group_claims,
            &perms,
            &scopes,
            "connector_offer",
            json!({
                "provider": "google",
                "reason": "Connect Gmail for the ops group"
            }),
        )
        .await
        .expect("connector_offer from group");
        assert_eq!(offer_res["offer"]["origin"]["kind"], "group_chat");
        assert_eq!(offer_res["offer"]["origin"]["groupId"], group.group.id);

        // 2. Bot starts Google setup from inside Group Chat
        let setup_res = call_bot_v2_tool(
            &mcp_ctx,
            &group_claims,
            &perms,
            &scopes,
            "google_setup_control",
            json!({ "action": "start", "services": ["gmail"] }),
        )
        .await
        .expect("google_setup_control start from group");
        assert_eq!(
            setup_res["snapshot"]["run"]["origin"]["kind"],
            "group_chat"
        );
        assert_eq!(
            setup_res["snapshot"]["run"]["origin"]["groupId"],
            group.group.id
        );

        // 3. Bot creates a NeedsYou item without specifying group_id -> auto-inherited from claims.origin
        let item_res = call_bot_v2_tool(
            &mcp_ctx,
            &group_claims,
            &perms,
            &scopes,
            "bot_item_create",
            json!({
                "title": "Confirm deploy window",
                "status": "needs_you",
                "needs_you_reason": "Approve Friday release?"
            }),
        )
        .await
        .expect("bot_item_create inherits group origin");
        assert_eq!(item_res["item"]["groupId"], group.group.id);

        // 4. DM scoped queries must NOT show group-originated offers or Google setup runs
        let dm_offers = harness
            .bots
            .list_connector_offers_for_scope(&bot.id, None)
            .await
            .expect("list dm offers");
        assert!(dm_offers.is_empty(), "group offer must not leak into DM");
        let dm_google = harness
            .bots
            .google_setup_get_for_scope(&bot.id, None)
            .await
            .expect("get dm google setup");
        assert!(
            dm_google.run.is_none(),
            "group Google setup run must not leak into DM"
        );

        // 5. group_v2.interactive_cards_list aggregates all 3 card types for the group
        let cards = list_group_interactive_cards(&harness.bots, &group.group.id)
            .await
            .expect("list group interactive cards");
        assert_eq!(cards.group_id, group.group.id);
        assert_eq!(cards.offers.len(), 1);
        assert_eq!(
            cards.offers[0].origin.as_ref().map(|o| o.kind),
            Some(BotInteractionOriginKind::GroupChat)
        );
        assert_eq!(cards.google_setup_snapshots.len(), 1);
        assert_eq!(
            cards.google_setup_snapshots[0]
                .run
                .as_ref()
                .and_then(|r| r.origin.as_ref())
                .and_then(|o| o.effective_group_id()),
            Some(group.group.id.as_str())
        );
        assert_eq!(cards.needs_you_items.len(), 1);
        assert_eq!(cards.needs_you_items[0].title, "Confirm deploy window");
    }

    #[tokio::test]
    async fn needs_you_resolution_routes_group_item_to_group_and_dm_item_to_dm() {
        let harness = build_bot_host_test_harness().await;
        let bot = harness
            .bots
            .homes
            .create_bot(CreateBotRequest {
                name: "Biner".to_string(),
                slug: Some("biner-route".to_string()),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: None,
                soul_markdown: None,
                memory_markdown: None,
                skip_bootstrap_greeting: true,
                initial_session_mode: None,
                initial_session_config: None,
                preferred_language: None,
            })
            .await
            .expect("create bot");
        let group = harness
            .bots
            .groups
            .create_group(CreateGroupSpaceV2Input {
                name: "Routing Group".to_string(),
                slug: Some("routing-group".to_string()),
                governance_mode: GroupGovernanceMode::PeerRoundRobin,
                charter_markdown: None,
                tag_hue: None,
                members: vec![GroupMemberAssignment {
                    bot_id: bot.id.clone(),
                    role: GroupMemberRole::Member,
                }],
            })
            .await
            .expect("create group");

        let dm_ensured = harness
            .bots
            .ensure_bot_chat(&bot.id)
            .await
            .expect("ensure dm chat");
        let dm_conv_id = uuid::Uuid::parse_str(&dm_ensured.conversation_id).unwrap();

        let group_item = harness
            .bots
            .items
            .create_item(CreateBotItemRequest {
                bot_id: bot.id.clone(),
                group_id: Some(group.group.id.clone()),
                parent_item_id: None,
                title: "Group approval".to_string(),
                summary: "Needs approval in group".to_string(),
                status: BotItemStatus::NeedsYou,
                priority: BotItemPriority::High,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: Some("Approve in group?".to_string()),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create group item");

        // Resolve group item -> must post an internal-event group row and NOT touch DM conversation!
        route_needs_you_resolved(&harness.bots, &group_item, "approve", Some("Ship it")).await;

        let group_messages = harness
            .bots
            .list_group_chat_messages(&group.group.id, Some(20))
            .await
            .expect("list group messages");
        assert_eq!(
            group_messages.len(),
            1,
            "group NeedsYou resolution must route into group_chat_messages_v2"
        );
        assert!(group_messages[0].is_internal_event);
        assert_eq!(group_messages[0].dispatched_turns.len(), 1);
        assert_eq!(group_messages[0].dispatched_turns[0].bot_id, bot.id);
        assert_ne!(
            group_messages[0].dispatched_turns[0].conversation_id,
            dm_ensured.conversation_id,
            "group NeedsYou wake must never target DM conversation"
        );

        let dm_events_after_group: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM conversation_events WHERE conversation_id = ?",
        )
        .bind(dm_conv_id)
        .fetch_one(harness.bots.test_pool())
        .await
        .expect("count dm events");
        assert_eq!(
            dm_events_after_group, 0,
            "DM conversation must receive zero events from group NeedsYou resolution"
        );

        // Resolve DM item -> must route to DM conversation and NOT add another group message!
        let dm_item = harness
            .bots
            .items
            .create_item(CreateBotItemRequest {
                bot_id: bot.id.clone(),
                group_id: None,
                parent_item_id: None,
                title: "DM approval".to_string(),
                summary: "Needs approval in DM".to_string(),
                status: BotItemStatus::NeedsYou,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: None,
                needs_you_reason: Some("Approve in DM?".to_string()),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            })
            .await
            .expect("create dm item");

        route_needs_you_resolved(&harness.bots, &dm_item, "approve", None).await;

        let group_messages_after_dm = harness
            .bots
            .list_group_chat_messages(&group.group.id, Some(20))
            .await
            .expect("list group messages after dm");
        assert_eq!(
            group_messages_after_dm.len(),
            1,
            "DM NeedsYou resolution must not post to group chat"
        );
        let dm_events_after_dm: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM conversation_events WHERE conversation_id = ?",
        )
        .bind(dm_conv_id)
        .fetch_one(harness.bots.test_pool())
        .await
        .expect("count dm events after dm");
        assert!(
            dm_events_after_dm > 0,
            "DM NeedsYou resolution must dispatch to DM conversation"
        );
    }
}
