use super::*;

pub async fn sweep_round_grace_detach(
    pool: &SqlitePool,
    delivery: &DeliveryContext,
) -> Result<usize, CollaborationError> {
    let read_pool = delivery.reader_or(pool);
    let round_ids: Vec<String> = sqlx::query_scalar(
        r#"SELECT id FROM collaboration_rounds
           WHERE state IN ('open', 'closing')
           ORDER BY created_at ASC"#,
    )
    .fetch_all(read_pool)
    .await
    .map_err(db)?;
    let mut advanced = 0usize;
    for round_id in round_ids {
        if advance_round(pool, &round_id, delivery).await? {
            advanced += 1;
        }
    }
    Ok(advanced)
}

pub(crate) async fn advance_open_rounds_for_space(
    pool: &SqlitePool,
    space_id: &str,
    delivery_ctx: &DeliveryContext,
) -> Result<(), CollaborationError> {
    let round_ids: Vec<String> = sqlx::query_scalar(
        r#"SELECT id FROM collaboration_rounds
           WHERE space_id = ? AND state IN ('open', 'closing')
           ORDER BY created_at ASC"#,
    )
    .bind(space_id)
    .fetch_all(pool)
    .await
    .map_err(db)?;
    for round_id in round_ids {
        let _ = advance_round(pool, &round_id, delivery_ctx).await?;
    }
    Ok(())
}

pub(crate) async fn member_posted_after(
    pool: &SqlitePool,
    space_id: &str,
    conversation_id: Uuid,
    after_seq: i64,
) -> Result<bool, CollaborationError> {
    let nickname = member_nickname(pool, space_id, conversation_id)
        .await
        .ok()
        .flatten();
    let rows: Vec<String> = sqlx::query_scalar(
        r#"SELECT envelope_json FROM collaboration_space_messages
           WHERE space_id = ? AND seq > ? AND origin = 'agent'
           ORDER BY seq ASC"#,
    )
    .bind(space_id)
    .bind(after_seq)
    .fetch_all(pool)
    .await
    .map_err(db)?;
    Ok(rows.iter().any(|raw| {
        envelope_sender_is_conversation(
            &parse_space_envelope_str(raw),
            conversation_id,
            nickname.as_deref(),
        )
    }))
}

pub(super) async fn member_posted_content_equals(
    pool: &SqlitePool,
    space_id: &str,
    conversation_id: Uuid,
    after_seq: i64,
    body: &str,
    nickname: &str,
) -> Result<bool, CollaborationError> {
    let rows: Vec<String> = sqlx::query_scalar(
        r#"SELECT envelope_json FROM collaboration_space_messages
           WHERE space_id = ? AND seq > ? AND origin = 'agent'
           ORDER BY seq ASC"#,
    )
    .bind(space_id)
    .bind(after_seq)
    .fetch_all(pool)
    .await
    .map_err(db)?;
    Ok(rows.iter().any(|raw| {
        let parsed = parse_space_envelope_str(raw);
        envelope_sender_is_conversation(&parsed, conversation_id, Some(nickname))
            && strip_own_nickname_prefix(&parsed.content, nickname) == body
    }))
}

pub(crate) async fn message_actor_conversation(
    pool: &SqlitePool,
    message_id: &str,
) -> Result<Option<Uuid>, CollaborationError> {
    let raw: Option<String> =
        sqlx::query_scalar("SELECT envelope_json FROM collaboration_space_messages WHERE id = ?")
            .bind(message_id)
            .fetch_optional(pool)
            .await
            .map_err(db)?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let envelope: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    Ok(envelope_sender_conversation(&envelope))
}

#[derive(Debug, Clone)]
pub(super) struct OpenSpaceTurnDelivery {
    pub(super) target_space_id: String,
    pub(super) origin_space_id: String,
    pub(super) message_id: String,
    pub(super) local_seq: i64,
    pub(super) turn_id: Option<String>,
}

pub(crate) async fn resolve_turn_trigger_seq_in_space(
    pool: &SqlitePool,
    target_space_id: &str,
    origin_space_id: &str,
    message_id: &str,
    origin_seq: i64,
    origin_created_at: &str,
) -> Result<i64, CollaborationError> {
    if target_space_id == origin_space_id {
        return Ok(origin_seq);
    }
    let recv_id = cross_chat_receipt_message_id(message_id, target_space_id);
    if let Some(seq) = sqlx::query_scalar::<_, i64>(
        "SELECT seq FROM collaboration_space_messages WHERE space_id = ? AND id = ?",
    )
    .bind(target_space_id)
    .bind(&recv_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?
    {
        return Ok(seq);
    }
    sqlx::query_scalar::<_, i64>(
        r#"SELECT COALESCE(MAX(seq), 0)
           FROM collaboration_space_messages
           WHERE space_id = ? AND created_at <= ?"#,
    )
    .bind(target_space_id)
    .bind(origin_created_at)
    .fetch_one(pool)
    .await
    .map_err(db)
}

pub(super) async fn open_space_turn_deliveries(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<Vec<OpenSpaceTurnDelivery>, CollaborationError> {
    let raw_rows =
        sqlx::query_as::<_, (String, String, i64, String, Option<String>, Option<String>)>(
            r#"SELECT m.space_id, d.space_message_id, m.seq, m.created_at, d.turn_id, t.space_id
           FROM collaboration_space_deliveries d
           JOIN collaboration_space_messages m ON m.id = d.space_message_id
           LEFT JOIN collaboration_turns t ON t.id = d.turn_id
           WHERE d.conversation_id = ?
             AND (
               d.receipt_state = 'processing'
               OR (
                 d.receipt_state = 'queued'
                 AND d.turn_id IS NOT NULL
                 AND t.state <> 'finished'
                 AND (
                   d.status = 'dispatched'
                   OR NOT EXISTS (
                     SELECT 1 FROM collaboration_space_deliveries d2
                     WHERE d2.conversation_id = d.conversation_id
                       AND (d2.receipt_state = 'processing' OR d2.status = 'dispatched')
                   )
                 )
               )
             )
           ORDER BY m.seq ASC, m.created_at ASC"#,
        )
        .bind(conversation_id.to_string())
        .fetch_all(pool)
        .await
        .map_err(db)?;

    if raw_rows.is_empty() {
        return Ok(Vec::new());
    }

    let home_thread = thread_id_for_conversation(pool, conversation_id)
        .await?
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty() && parse_unassigned_space_id(id).is_none());

    let mut out = Vec::with_capacity(raw_rows.len());
    for (origin_space_id, message_id, origin_seq, origin_created_at, turn_id, turn_space_id) in
        raw_rows
    {
        let target_space_id = home_thread
            .clone()
            .or_else(|| {
                turn_space_id
                    .map(|id| id.trim().to_string())
                    .filter(|id| !id.is_empty() && parse_unassigned_space_id(id).is_none())
            })
            .unwrap_or_else(|| origin_space_id.clone());
        let local_seq = resolve_turn_trigger_seq_in_space(
            pool,
            &target_space_id,
            &origin_space_id,
            &message_id,
            origin_seq,
            &origin_created_at,
        )
        .await?;
        out.push(OpenSpaceTurnDelivery {
            target_space_id,
            origin_space_id,
            message_id,
            local_seq,
            turn_id,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub(crate) struct DirectSessionTurnContext {
    pub turn_id: String,
    pub space_ids: Vec<String>,
}

pub(crate) async fn latest_direct_session_turn(
    pool: &SqlitePool,
    conversation_id: Uuid,
    require_in_flight: bool,
) -> Result<Option<DirectSessionTurnContext>, CollaborationError> {
    let Some(turn) =
        db::models::conversation_turn::ConversationTurnRecord::latest_for_conversation(
            pool,
            conversation_id,
        )
        .await
        .map_err(db)?
    else {
        return Ok(None);
    };
    if require_in_flight
        && !matches!(
            turn.status.as_str(),
            "pending" | "queued" | "running" | "blocked"
        )
    {
        return Ok(None);
    }
    if !require_in_flight && matches!(turn.status.as_str(), "failed" | "cancelled") {
        return Ok(None);
    }
    if turn
        .input_blocks_json
        .contains("\"collaboration_space_origin\"")
    {
        return Ok(None);
    }
    let preview = turn.text_preview.as_deref().unwrap_or("");
    if preview.contains(PRIVATE_BOOTSTRAP_OPEN_TAG)
        || turn.input_blocks_json.contains(PRIVATE_BOOTSTRAP_OPEN_TAG)
        || crate::session_info::is_host_history_prompt(preview.trim())
    {
        return Ok(None);
    }
    let turn_id_str = turn.id.to_string();
    let has_delivery: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM collaboration_space_deliveries WHERE turn_id = ? LIMIT 1",
    )
    .bind(&turn_id_str)
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    if has_delivery.is_some() {
        return Ok(None);
    }

    let mut space_ids = Vec::new();
    if let Some(binding) = seat_binding(pool, conversation_id).await?
        && space_tracks_turns(&binding.thread_id)
        && load_space_or_unassigned(pool, &binding.thread_id)
            .await
            .is_ok()
    {
        space_ids.push(binding.thread_id);
    }
    if space_ids.is_empty() {
        let seat_spaces: Vec<String> = sqlx::query_scalar(
            r#"SELECT space_id FROM collaboration_space_members
               WHERE conversation_id = ? AND kind = 'agent'
               GROUP BY space_id
               ORDER BY MIN(rowid) ASC"#,
        )
        .bind(conversation_id.to_string())
        .fetch_all(pool)
        .await
        .map_err(db)?;
        for sid in seat_spaces {
            if space_tracks_turns(&sid)
                && !space_ids.contains(&sid)
                && load_space_or_unassigned(pool, &sid).await.is_ok()
            {
                space_ids.push(sid);
            }
        }
    }
    if space_ids.is_empty() {
        return Ok(None);
    }
    Ok(Some(DirectSessionTurnContext {
        turn_id: turn_id_str,
        space_ids,
    }))
}

pub(super) async fn member_posted_recent_content_equals(
    pool: &SqlitePool,
    space_id: &str,
    conversation_id: Uuid,
    body: &str,
    nickname: &str,
) -> Result<bool, CollaborationError> {
    let rows: Vec<String> = sqlx::query_scalar(
        r#"SELECT envelope_json FROM collaboration_space_messages
           WHERE space_id = ? AND origin = 'agent'
           ORDER BY seq DESC LIMIT 10"#,
    )
    .bind(space_id)
    .fetch_all(pool)
    .await
    .map_err(db)?;
    Ok(rows.iter().any(|raw| {
        let parsed = parse_space_envelope_str(raw);
        envelope_sender_is_conversation(&parsed, conversation_id, Some(nickname))
            && strip_own_nickname_prefix(&parsed.content, nickname) == body
    }))
}

/// Bubble the assistant text that preceded a tool call into the space log
/// without closing the current processing delivery.
pub async fn on_space_turn_tool_call(
    pool: &SqlitePool,
    conversation_id: Uuid,
    step_text: &str,
    delivery: &DeliveryContext,
) -> Result<(), CollaborationError> {
    mark_space_turn_tool_started(conversation_id);
    let rows = open_space_turn_deliveries(pool, conversation_id).await?;
    let trimmed = step_text.trim();
    if rows.is_empty() {
        if let Some(direct_ctx) = latest_direct_session_turn(pool, conversation_id, false).await? {
            for space_id in direct_ctx.space_ids {
                let nickname = finalize_nickname(pool, &space_id, conversation_id).await;
                let body = strip_own_nickname_prefix(trimmed, &nickname);
                let skip = body.is_empty() || is_pass_token(&body) || is_polite_ack_only(&body);
                if skip {
                    continue;
                }
                if member_posted_recent_content_equals(
                    pool,
                    &space_id,
                    conversation_id,
                    &body,
                    &nickname,
                )
                .await?
                {
                    continue;
                }
                let to = if is_bot_space(&space_id) {
                    vec![ENVELOPE_USER_ACTOR.to_string()]
                } else {
                    let members = list_space_members(pool, &space_id, MessageAudience::Agent)
                        .await
                        .unwrap_or_default();
                    let mentioned =
                        mentioned_local_bot_nicknames(&body, &members, Some(conversation_id));
                    if mentioned.is_empty() {
                        vec![ENVELOPE_USER_ACTOR.to_string()]
                    } else {
                        mentioned
                    }
                };
                let op_id = Uuid::new_v5(
                    &Uuid::NAMESPACE_OID,
                    format!(
                        "direct-mid-turn-step:{}:{}:{}:{}",
                        conversation_id,
                        direct_ctx.turn_id,
                        space_id,
                        digest_text(&body)
                    )
                    .as_bytes(),
                );
                if post_to_space_inner(
                    pool,
                    PostToSpace {
                        caller_id: Some(conversation_id),
                        space_id: space_id.clone(),
                        content: body,
                        summary: None,
                        to,
                        in_reply_to: None,
                        operation_id: op_id,
                    },
                    delivery,
                    false,
                )
                .await
                .is_ok()
                {
                    clear_space_turn_flushing_step(conversation_id);
                    if let Ok(space) = load_space_or_unassigned(pool, &space_id).await
                        && let Ok(ws_id) = Uuid::parse_str(&space.workspace_id)
                    {
                        let evt = latest_space_changed_event(pool, ws_id, &space_id, None).await;
                        delivery.notify_space_changed(evt);
                    }
                }
            }
            clear_space_turn_flushing_step(conversation_id);
            return Ok(());
        }
        clear_space_turn_tool_started(conversation_id);
        return Ok(());
    }

    let mut grouped: std::collections::BTreeMap<String, Vec<OpenSpaceTurnDelivery>> =
        std::collections::BTreeMap::new();
    for row in rows {
        grouped
            .entry(row.target_space_id.clone())
            .or_default()
            .push(row);
    }

    let trimmed = step_text.trim();
    for (space_id, deliveries) in grouped {
        let Some(last_delivery) = deliveries.last().cloned() else {
            continue;
        };
        let trigger_message_id = last_delivery.message_id;
        let trigger_seq = last_delivery.local_seq;
        let reopen_tuples: Vec<(String, i64, Option<String>)> = deliveries
            .iter()
            .map(|d| (d.message_id.clone(), d.local_seq, d.turn_id.clone()))
            .collect();
        if space_tracks_turns(&space_id) {
            let nickname = finalize_nickname(pool, &space_id, conversation_id).await;
            let body = strip_own_nickname_prefix(trimmed, &nickname);
            let skip = body.is_empty() || is_pass_token(&body) || is_polite_ack_only(&body);
            if !skip {
                let earliest_seq = deliveries
                    .iter()
                    .map(|d| d.local_seq)
                    .min()
                    .unwrap_or(trigger_seq);
                let posted_same = member_posted_content_equals(
                    pool,
                    &space_id,
                    conversation_id,
                    earliest_seq,
                    &body,
                    &nickname,
                )
                .await?;
                if !posted_same {
                    let to = if is_bot_space(&space_id) {
                        vec![ENVELOPE_USER_ACTOR.to_string()]
                    } else {
                        let members = list_space_members(pool, &space_id, MessageAudience::Agent)
                            .await
                            .unwrap_or_default();
                        let mentioned =
                            mentioned_local_bot_nicknames(&body, &members, Some(conversation_id));
                        if mentioned.is_empty() {
                            vec![ENVELOPE_USER_ACTOR.to_string()]
                        } else {
                            mentioned
                        }
                    };
                    let op_id = Uuid::new_v5(
                        &Uuid::NAMESPACE_OID,
                        format!(
                            "mid-turn-step:{}:{}:{}",
                            conversation_id,
                            trigger_message_id,
                            digest_text(&body)
                        )
                        .as_bytes(),
                    );
                    match post_to_space_inner(
                        pool,
                        PostToSpace {
                            caller_id: Some(conversation_id),
                            space_id: space_id.clone(),
                            content: body,
                            summary: None,
                            to,
                            in_reply_to: Some(trigger_message_id.clone()),
                            operation_id: op_id,
                        },
                        delivery,
                        false,
                    )
                    .await
                    {
                        Ok(_) => {
                            reopen_processing_deliveries(pool, conversation_id, &reopen_tuples)
                                .await?;
                            clear_space_turn_flushing_step(conversation_id);
                            if let Ok(space) = load_space_or_unassigned(pool, &space_id).await
                                && let Ok(ws_id) = Uuid::parse_str(&space.workspace_id)
                            {
                                let evt =
                                    latest_space_changed_event(pool, ws_id, &space_id, None).await;
                                delivery.notify_space_changed(evt);
                            }
                        }
                        Err(error) => {
                            tracing::warn!(
                                %error,
                                %conversation_id,
                                %space_id,
                                "mid-turn space step post failed"
                            );
                        }
                    }
                }
            }
        }
        advance_open_rounds_for_space(pool, &space_id, delivery).await?;
        for origin_space_id in deliveries
            .iter()
            .map(|d| d.origin_space_id.as_str())
            .filter(|origin| *origin != space_id)
            .collect::<std::collections::BTreeSet<_>>()
        {
            advance_open_rounds_for_space(pool, origin_space_id, delivery).await?;
        }
    }
    clear_space_turn_flushing_step(conversation_id);
    Ok(())
}

pub(super) async fn reopen_processing_deliveries(
    pool: &SqlitePool,
    conversation_id: Uuid,
    deliveries: &[(String, i64, Option<String>)],
) -> Result<(), CollaborationError> {
    let now = now_stamp();
    for (message_id, _, turn_id) in deliveries {
        sqlx::query(
            r#"UPDATE collaboration_space_deliveries
               SET receipt_state = 'processing', receipt_updated_at = ?
               WHERE conversation_id = ?
                 AND space_message_id = ?
                 AND receipt_state IN ('replied', 'passed', 'queued')"#,
        )
        .bind(&now)
        .bind(conversation_id.to_string())
        .bind(message_id)
        .execute(pool)
        .await
        .map_err(db)?;
        if let Some(turn_id) = turn_id.as_deref() {
            sqlx::query(
                r#"UPDATE collaboration_turns
                   SET state = 'running', outcome = NULL, updated_at = ?
                   WHERE id = ?"#,
            )
            .bind(&now)
            .bind(turn_id)
            .execute(pool)
            .await
            .map_err(db)?;
        } else {
            sqlx::query(
                r#"UPDATE collaboration_turns
                   SET state = 'running', outcome = NULL, updated_at = ?
                   WHERE space_message_id = ? AND conversation_id = ?"#,
            )
            .bind(&now)
            .bind(message_id)
            .bind(conversation_id.to_string())
            .execute(pool)
            .await
            .map_err(db)?;
        }
    }
    Ok(())
}

/// Finalize any unclosed `receipt_state = 'processing'` deliveries for `conversation_id`
/// when its turn completes without having called `post_to_space`.
pub async fn finalize_space_turn_deliveries(
    pool: &SqlitePool,
    conversation_id: Uuid,
    turn_assistant_text: &str,
    delivery: &DeliveryContext,
) -> Result<Vec<CollaborationSpaceChangedEvent>, CollaborationError> {
    clear_space_turn_tool_started(conversation_id);
    let provision_activity = take_space_turn_provision_activity(conversation_id);
    let rows = open_space_turn_deliveries(pool, conversation_id).await?;
    let trimmed = turn_assistant_text.trim();
    let mut events = Vec::new();

    if rows.is_empty() {
        if let Some(direct_ctx) = latest_direct_session_turn(pool, conversation_id, false).await? {
            for space_id in direct_ctx.space_ids {
                let nickname = finalize_nickname(pool, &space_id, conversation_id).await;
                let body = strip_own_nickname_prefix(trimmed, &nickname);
                let passed = body.is_empty() || is_pass_token(&body) || is_polite_ack_only(&body);
                let mut extra_envelope = serde_json::Map::new();
                if let Some(ref activity) = provision_activity {
                    extra_envelope.insert("provisionActivity".to_string(), json!(activity));
                }
                let posted_same = if !passed {
                    member_posted_recent_content_equals(
                        pool,
                        &space_id,
                        conversation_id,
                        &body,
                        &nickname,
                    )
                    .await?
                } else {
                    false
                };
                if !passed && !posted_same {
                    let to = if is_bot_space(&space_id) {
                        vec![ENVELOPE_USER_ACTOR.to_string()]
                    } else {
                        let members = list_space_members(pool, &space_id, MessageAudience::Agent)
                            .await
                            .unwrap_or_default();
                        let mentioned =
                            mentioned_local_bot_nicknames(&body, &members, Some(conversation_id));
                        if mentioned.is_empty() {
                            vec![ENVELOPE_USER_ACTOR.to_string()]
                        } else {
                            mentioned
                        }
                    };
                    let op_id = Uuid::new_v5(
                        &Uuid::NAMESPACE_OID,
                        format!(
                            "direct-finalize-turn:{}:{}:{}:{}",
                            conversation_id,
                            direct_ctx.turn_id,
                            space_id,
                            digest_text(&body)
                        )
                        .as_bytes(),
                    );
                    if let Err(error) = post_to_space_inner_with_extra(
                        pool,
                        PostToSpace {
                            caller_id: Some(conversation_id),
                            space_id: space_id.clone(),
                            content: body,
                            summary: None,
                            to,
                            in_reply_to: None,
                            operation_id: op_id,
                        },
                        delivery,
                        false,
                        extra_envelope,
                    )
                    .await
                    {
                        tracing::warn!(
                            %error,
                            %conversation_id,
                            %space_id,
                            "direct session turn post_to_space failed"
                        );
                    }
                } else if let Some(ref activity) = provision_activity {
                    let attached = attach_provision_activity_to_latest_agent_message(
                        pool,
                        &space_id,
                        conversation_id,
                        0,
                        activity,
                    )
                    .await
                    .unwrap_or(false);
                    if !attached {
                        let op_id = Uuid::new_v5(
                            &Uuid::NAMESPACE_OID,
                            format!(
                                "direct-finalize-provision:{}:{}:{}",
                                conversation_id, direct_ctx.turn_id, space_id
                            )
                            .as_bytes(),
                        );
                        let _ = post_to_space_inner_with_extra(
                            pool,
                            PostToSpace {
                                caller_id: Some(conversation_id),
                                space_id: space_id.clone(),
                                content: String::new(),
                                summary: None,
                                to: vec![ENVELOPE_USER_ACTOR.to_string()],
                                in_reply_to: None,
                                operation_id: op_id,
                            },
                            delivery,
                            false,
                            extra_envelope,
                        )
                        .await;
                    }
                }
                reset_space_turn_streaming_step(conversation_id);
                if let Ok(space) = load_space_or_unassigned(pool, &space_id).await
                    && let Ok(ws_id) = Uuid::parse_str(&space.workspace_id)
                {
                    let evt = latest_space_changed_event(pool, ws_id, &space_id, None).await;
                    delivery.notify_space_changed(evt.clone());
                    events.push(evt);
                }
            }
        }
        reset_space_turn_streaming_step(conversation_id);
        return Ok(events);
    }

    let mut grouped: std::collections::BTreeMap<String, Vec<OpenSpaceTurnDelivery>> =
        std::collections::BTreeMap::new();
    for row in rows {
        grouped
            .entry(row.target_space_id.clone())
            .or_default()
            .push(row);
    }

    let mut notified_spaces = std::collections::BTreeSet::new();
    for (space_id, deliveries) in grouped {
        let Some(last_delivery) = deliveries.last().cloned() else {
            continue;
        };
        let trigger_message_id = last_delivery.message_id;
        let trigger_seq = last_delivery.local_seq;
        if !space_tracks_turns(&space_id) {
            for d in &deliveries {
                sqlx::query(
                    r#"UPDATE collaboration_space_deliveries
                       SET receipt_state = 'replied', receipt_updated_at = ?
                       WHERE conversation_id = ?
                         AND receipt_state = 'processing'
                         AND space_message_id = ?"#,
                )
                .bind(now_stamp())
                .bind(conversation_id.to_string())
                .bind(&d.message_id)
                .execute(pool)
                .await
                .map_err(db)?;
            }
            continue;
        }

        let earliest_seq = deliveries
            .iter()
            .map(|d| d.local_seq)
            .min()
            .unwrap_or(trigger_seq);
        let mut already_posted =
            member_posted_after(pool, &space_id, conversation_id, earliest_seq).await?;
        if !already_posted {
            for origin_space_id in deliveries
                .iter()
                .map(|d| d.origin_space_id.as_str())
                .filter(|origin| *origin != space_id)
                .collect::<std::collections::BTreeSet<_>>()
            {
                let origin_earliest = deliveries
                    .iter()
                    .filter(|d| d.origin_space_id == origin_space_id)
                    .filter_map(|d| d.turn_id.as_ref().map(|_| 0_i64))
                    .min()
                    .unwrap_or(0);
                if member_posted_after(pool, origin_space_id, conversation_id, origin_earliest)
                    .await?
                {
                    already_posted = true;
                    break;
                }
            }
        }

        let nickname = finalize_nickname(pool, &space_id, conversation_id).await;
        let body = strip_own_nickname_prefix(trimmed, &nickname);
        let posted_same_body = member_posted_content_equals(
            pool,
            &space_id,
            conversation_id,
            earliest_seq,
            &body,
            &nickname,
        )
        .await?;
        let passed = body.is_empty() || is_pass_token(&body) || is_polite_ack_only(&body);
        if body.is_empty() {
            tracing::info!(
                %conversation_id,
                reason = "empty_assistant_text",
                "collaboration turn passed"
            );
        } else if is_pass_token(&body) {
            tracing::info!(
                %conversation_id,
                reason = "pass_token",
                "collaboration turn passed"
            );
        } else if is_polite_ack_only(&body) {
            tracing::info!(
                %conversation_id,
                reason = "polite_ack_only",
                "collaboration turn passed"
            );
        }

        let mut extra_envelope = serde_json::Map::new();
        if let Some(ref activity) = provision_activity {
            extra_envelope.insert("provisionActivity".to_string(), json!(activity));
        }

        let mut fallback_posted = false;
        if !passed && !posted_same_body {
            let prefix = if is_bot_space(&space_id) {
                "finalize-dm-turn"
            } else {
                "finalize-space-turn"
            }
            .to_string();
            let op_id = Uuid::new_v5(
                &Uuid::NAMESPACE_OID,
                format!(
                    "{}:{}:{}:{}",
                    prefix,
                    conversation_id,
                    trigger_message_id,
                    digest_text(&body)
                )
                .as_bytes(),
            );
            let to = implicit_space_recipients(
                pool,
                &space_id,
                conversation_id,
                &body,
                &trigger_message_id,
            )
            .await?;
            match post_to_space_inner_with_extra(
                pool,
                PostToSpace {
                    caller_id: Some(conversation_id),
                    space_id: space_id.clone(),
                    content: body,
                    summary: None,
                    to,
                    in_reply_to: Some(trigger_message_id.clone()),
                    operation_id: op_id,
                },
                delivery,
                false,
                extra_envelope,
            )
            .await
            {
                Ok(_) => {
                    fallback_posted = true;
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        %conversation_id,
                        %space_id,
                        "fallback post_to_space on turn completion failed; marking receipt passed"
                    );
                }
            }
        } else if let Some(ref activity) = provision_activity {
            let attached = if already_posted || posted_same_body {
                attach_provision_activity_to_latest_agent_message(
                    pool,
                    &space_id,
                    conversation_id,
                    earliest_seq,
                    activity,
                )
                .await
                .unwrap_or(false)
            } else {
                false
            };
            if !attached {
                let op_id = Uuid::new_v5(
                    &Uuid::NAMESPACE_OID,
                    format!(
                        "finalize-provision:{}:{}:{}",
                        conversation_id, trigger_message_id, space_id
                    )
                    .as_bytes(),
                );
                if post_to_space_inner_with_extra(
                    pool,
                    PostToSpace {
                        caller_id: Some(conversation_id),
                        space_id: space_id.clone(),
                        content: String::new(),
                        summary: None,
                        to: vec![ENVELOPE_USER_ACTOR.to_string()],
                        in_reply_to: Some(trigger_message_id.clone()),
                        operation_id: op_id,
                    },
                    delivery,
                    false,
                    extra_envelope,
                )
                .await
                .is_ok()
                {
                    fallback_posted = true;
                }
            }
        }

        let sent = fallback_posted || already_posted;
        let (outcome, receipt_state) = if sent {
            ("sent", "replied")
        } else {
            ("pass", "passed")
        };

        for d in &deliveries {
            close_processing_delivery(
                pool,
                conversation_id,
                &d.message_id,
                d.turn_id.as_deref(),
                outcome,
                receipt_state,
            )
            .await?;
        }

        reset_space_turn_streaming_step(conversation_id);
        advance_open_rounds_for_space(pool, &space_id, delivery).await?;
        notified_spaces.insert(space_id);
        for d in &deliveries {
            if d.origin_space_id != d.target_space_id {
                advance_open_rounds_for_space(pool, &d.origin_space_id, delivery).await?;
                notified_spaces.insert(d.origin_space_id.clone());
            }
        }
    }

    reset_space_turn_streaming_step(conversation_id);
    for space_id in notified_spaces {
        if let Ok(space) = load_space_or_unassigned(pool, &space_id).await
            && let Ok(ws_id) = Uuid::parse_str(&space.workspace_id)
        {
            let evt = latest_space_changed_event(pool, ws_id, &space_id, None).await;
            delivery.notify_space_changed(evt.clone());
            events.push(evt);
        }
    }

    Ok(events)
}

pub(super) async fn finalize_nickname(
    pool: &SqlitePool,
    space_id: &str,
    conversation_id: Uuid,
) -> String {
    if let Ok(Some(name)) = member_nickname(pool, space_id, conversation_id).await {
        let name = name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    let Ok(Some(binding)) = seat_binding(pool, conversation_id).await else {
        return String::new();
    };
    sqlx::query_scalar::<_, String>("SELECT name FROM collaboration_members WHERE id = ?")
        .bind(&binding.member_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_default()
}

pub(super) async fn implicit_space_recipients(
    pool: &SqlitePool,
    space_id: &str,
    conversation_id: Uuid,
    content: &str,
    trigger_message_id: &str,
) -> Result<Vec<String>, CollaborationError> {
    if is_bot_space(space_id) {
        return Ok(vec![ENVELOPE_USER_ACTOR.to_string()]);
    }
    let members = list_space_members(pool, space_id, MessageAudience::Agent)
        .await
        .unwrap_or_default();
    let mentioned = mentioned_local_bot_nicknames(content, &members, Some(conversation_id));
    if !mentioned.is_empty() {
        return Ok(mentioned);
    }
    if let Some(asker) =
        implicit_asked_by_recipient(pool, space_id, conversation_id, trigger_message_id).await?
    {
        return Ok(vec![asker]);
    }
    Ok(vec![ENVELOPE_USER_ACTOR.to_string()])
}

pub(super) async fn implicit_asked_by_recipient(
    pool: &SqlitePool,
    space_id: &str,
    sender: Uuid,
    trigger_message_id: &str,
) -> Result<Option<String>, CollaborationError> {
    let head = match load_message_head(pool, trigger_message_id).await {
        Ok(Some(head)) => head,
        _ => return Ok(None),
    };
    let envelope: Value = serde_json::from_str(&head.envelope_json).unwrap_or(Value::Null);
    let parsed = parse_space_envelope(&envelope);
    let Some(asker_cid) = parsed.conversation_id else {
        return Ok(None);
    };
    if asker_cid == sender {
        return Ok(None);
    }
    if delivery_round_has_waiting_peers(pool, sender, trigger_message_id).await? {
        return Ok(None);
    }
    if let Ok(Some(name)) = member_nickname(pool, space_id, asker_cid).await {
        let name = name.trim();
        if !name.is_empty() {
            return Ok(Some(name.to_string()));
        }
    }
    if head.space_id != space_id {
        return Ok(None);
    }
    let sender_name = parsed.sender.trim();
    if !sender_name.is_empty() && !is_person_ref(sender_name) {
        return Ok(Some(sender_name.to_string()));
    }
    Ok(None)
}

pub(super) async fn delivery_round_has_waiting_peers(
    pool: &SqlitePool,
    conversation_id: Uuid,
    trigger_message_id: &str,
) -> Result<bool, CollaborationError> {
    let row: Option<(Option<String>, Option<String>, Option<i64>)> = sqlx::query_as(
        r#"SELECT d.round_id, r.state, r.current_ordinal
           FROM collaboration_space_deliveries d
           LEFT JOIN collaboration_rounds r ON r.id = d.round_id
           WHERE d.conversation_id = ? AND d.space_message_id = ?
           LIMIT 1"#,
    )
    .bind(conversation_id.to_string())
    .bind(trigger_message_id)
    .fetch_optional(pool)
    .await
    .map_err(db)?;
    let Some((Some(round_id), Some(state), Some(current_ordinal))) = row else {
        return Ok(false);
    };
    if state != "open" && state != "closing" {
        return Ok(false);
    }
    let waiting: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*) FROM collaboration_space_deliveries
           WHERE round_id = ?
             AND round_ordinal > ?
             AND receipt_state IN ('queued', 'processing')"#,
    )
    .bind(&round_id)
    .bind(current_ordinal)
    .fetch_one(pool)
    .await
    .map_err(db)?;
    Ok(waiting > 0)
}
