use super::*;

#[derive(Debug, sqlx::FromRow)]
pub(super) struct DelayedInputRow {
    id: String,
    conversation_id: String,
    operation_id: String,
    payload_json: String,
    principal_json: String,
    deliver_at: String,
    created_at: String,
}

pub(super) fn parse_delayed_payload(
    raw: &str,
) -> Result<ConversationInputPayload, ConversationInputControlError> {
    if let Ok(full) = serde_json::from_str::<ConversationInputPayload>(raw) {
        return Ok(full);
    }
    let val: serde_json::Value = serde_json::from_str(raw)?;
    let text = val
        .get("text")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let display_text = val
        .get("display_text")
        .or_else(|| val.get("displayText"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let agent_raw = val
        .get("agent_id")
        .or_else(|| val.get("agentId"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("codex");
    let agent_id = agents::AgentId::parse(agent_raw)
        .unwrap_or_else(|_| agents::AgentId::parse("codex").expect("fallback agent_id"));
    let workspace_id = val
        .get("workspace_id")
        .or_else(|| val.get("workspaceId"))
        .and_then(serde_json::Value::as_str)
        .and_then(|v| Uuid::parse_str(v).ok())
        .unwrap_or_else(Uuid::nil);
    let provider_instance_id = val
        .get("provider_instance_id")
        .or_else(|| val.get("providerInstanceId"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    let visibility = val
        .get("visibility")
        .and_then(|v| serde_json::from_value::<agents::ConversationInputVisibility>(v.clone()).ok())
        .unwrap_or(agents::ConversationInputVisibility::User);
    let internal_event_kind = val
        .get("internal_event_kind")
        .or_else(|| val.get("internalEventKind"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string);
    Ok(ConversationInputPayload {
        continuation_policy: None,
        expected_binding_revision: None,
        agent_id,
        workspace_id,
        executor_profile_id: None,
        text,
        display_text,
        images: Vec::new(),
        mode_override: None,
        config_overrides: Vec::new(),
        workflow_refs: Vec::new(),
        file_refs: Vec::new(),
        internal_prompt_contributions: Vec::new(),
        collaboration_origin: None,
        provider_instance_id,
        visibility,
        internal_event_kind,
    })
}

pub(super) fn delayed_row_to_view(
    row: DelayedInputRow,
    requested_conversation_id: Uuid,
    status: ConversationInputStatus,
) -> Option<ConversationInputView> {
    let id = Uuid::parse_str(&row.id).ok()?;
    let operation_id = Uuid::parse_str(&row.operation_id).unwrap_or_else(|_| Uuid::new_v4());
    let payload = parse_delayed_payload(&row.payload_json).ok()?;
    let principal =
        serde_json::from_str(&row.principal_json).unwrap_or_else(|_| serde_json::json!({}));
    let deliver_at = DateTime::parse_from_rfc3339(&row.deliver_at)
        .map(|dt| dt.with_timezone(&Utc))
        .ok()?;
    let created_at = DateTime::parse_from_rfc3339(&row.created_at)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or(deliver_at);
    let _target_conversation_id = Uuid::parse_str(&row.conversation_id).ok();
    Some(ConversationInputView {
        id,
        conversation_id: requested_conversation_id,
        operation_id,
        revision: 1,
        sort_key: deliver_at.timestamp_millis(),
        status,
        payload,
        principal,
        claim_token: None,
        claim_deadline: None,
        turn_id: None,
        created_at,
        updated_at: created_at,
        deliver_at: Some(deliver_at),
        is_editing: false,
        blocked_by_edit: false,
    })
}

pub(super) async fn list_delayed_input_views(
    pool: &SqlitePool,
    conversation_id: Uuid,
) -> Result<Vec<ConversationInputView>, ConversationInputControlError> {
    let conv_str = conversation_id.to_string();
    let rows = sqlx::query_as::<_, DelayedInputRow>(
        r#"SELECT id, conversation_id, operation_id, payload_json, principal_json, deliver_at, created_at
           FROM conversation_delayed_inputs
           WHERE status = 'scheduled'
             AND COALESCE(json_extract(principal_json, '$.kind'), '') != 'collaboration_space_post'
             AND (conversation_id = ? OR json_extract(principal_json, '$.parentConversationId') = ?)
           ORDER BY deliver_at ASC, created_at ASC"#,
    )
    .bind(&conv_str)
    .bind(&conv_str)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            delayed_row_to_view(row, conversation_id, ConversationInputStatus::Scheduled)
        })
        .collect())
}

pub(super) async fn find_delayed_input_view(
    pool: &SqlitePool,
    conversation_id: Uuid,
    input_id: Uuid,
) -> Result<Option<ConversationInputView>, ConversationInputControlError> {
    let conv_str = conversation_id.to_string();
    let row = sqlx::query_as::<_, (String, String, String, String, String, String, String, String)>(
        r#"SELECT id, conversation_id, operation_id, payload_json, principal_json, deliver_at, created_at, status
           FROM conversation_delayed_inputs
           WHERE id = ?
             AND COALESCE(json_extract(principal_json, '$.kind'), '') != 'collaboration_space_post'
             AND (conversation_id = ? OR json_extract(principal_json, '$.parentConversationId') = ?)
           LIMIT 1"#,
    )
    .bind(input_id.to_string())
    .bind(&conv_str)
    .bind(&conv_str)
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(
        |(
            id,
            row_conv_id,
            operation_id,
            payload_json,
            principal_json,
            deliver_at,
            created_at,
            status,
        )| {
            let mapped_status = match status.as_str() {
                "scheduled" => ConversationInputStatus::Scheduled,
                "cancelled" => ConversationInputStatus::Cancelled,
                "dispatched" => ConversationInputStatus::Dispatched,
                _ => ConversationInputStatus::Scheduled,
            };
            delayed_row_to_view(
                DelayedInputRow {
                    id,
                    conversation_id: row_conv_id,
                    operation_id,
                    payload_json,
                    principal_json,
                    deliver_at,
                    created_at,
                },
                conversation_id,
                mapped_status,
            )
        },
    ))
}

pub(super) async fn update_delayed_input_if_exists(
    pool: &SqlitePool,
    conversation_id: Uuid,
    input_id: Uuid,
    payload_json: &str,
    payload_digest: &str,
    delay_seconds: Option<i64>,
) -> Result<Option<ConversationInputView>, ConversationInputControlError> {
    let conv_str = conversation_id.to_string();
    let existing = sqlx::query_as::<_, DelayedInputRow>(
        r#"SELECT id, conversation_id, operation_id, payload_json, principal_json, deliver_at, created_at
           FROM conversation_delayed_inputs
           WHERE id = ? AND status = 'scheduled'
             AND COALESCE(json_extract(principal_json, '$.kind'), '') != 'collaboration_space_post'
             AND (conversation_id = ? OR json_extract(principal_json, '$.parentConversationId') = ?)
           LIMIT 1"#,
    )
    .bind(input_id.to_string())
    .bind(&conv_str)
    .bind(&conv_str)
    .fetch_optional(pool)
    .await?;
    let Some(mut row) = existing else {
        return Ok(None);
    };
    let next_deliver_at = match delay_seconds.filter(|seconds| *seconds > 0) {
        Some(seconds) => (Utc::now() + Duration::seconds(seconds))
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        None => row.deliver_at.clone(),
    };
    sqlx::query(
        r#"UPDATE conversation_delayed_inputs
           SET payload_json = ?, payload_digest = ?, deliver_at = ?
           WHERE id = ? AND status = 'scheduled'"#,
    )
    .bind(payload_json)
    .bind(payload_digest)
    .bind(&next_deliver_at)
    .bind(&row.id)
    .execute(pool)
    .await?;
    if delay_seconds.is_some_and(|seconds| seconds > 0) {
        crate::collaboration::notify_delayed_input_changed();
    }
    row.payload_json = payload_json.to_string();
    row.deliver_at = next_deliver_at;
    Ok(delayed_row_to_view(
        row,
        conversation_id,
        ConversationInputStatus::Scheduled,
    ))
}

pub(super) async fn cancel_delayed_input_if_exists(
    pool: &SqlitePool,
    conversation_id: Uuid,
    input_id: Uuid,
) -> Result<Option<ConversationInputView>, ConversationInputControlError> {
    let conv_str = conversation_id.to_string();
    let existing = sqlx::query_as::<_, DelayedInputRow>(
        r#"SELECT id, conversation_id, operation_id, payload_json, principal_json, deliver_at, created_at
           FROM conversation_delayed_inputs
           WHERE id = ? AND status = 'scheduled'
             AND COALESCE(json_extract(principal_json, '$.kind'), '') != 'collaboration_space_post'
             AND (conversation_id = ? OR json_extract(principal_json, '$.parentConversationId') = ?)
           LIMIT 1"#,
    )
    .bind(input_id.to_string())
    .bind(&conv_str)
    .bind(&conv_str)
    .fetch_optional(pool)
    .await?;
    let Some(row) = existing else {
        return Ok(None);
    };
    sqlx::query(
        r#"UPDATE conversation_delayed_inputs
           SET status = 'cancelled'
           WHERE id = ? AND status = 'scheduled'"#,
    )
    .bind(&row.id)
    .execute(pool)
    .await?;
    Ok(delayed_row_to_view(
        row,
        conversation_id,
        ConversationInputStatus::Cancelled,
    ))
}

pub(super) fn event_input_id(event: &ConversationInputEvent) -> Uuid {
    match event {
        ConversationInputEvent::Submitted { input_id, .. }
        | ConversationInputEvent::Updated { input_id, .. }
        | ConversationInputEvent::Reordered { input_id, .. }
        | ConversationInputEvent::Claimed { input_id, .. }
        | ConversationInputEvent::ClaimReleased { input_id, .. }
        | ConversationInputEvent::Dispatched { input_id, .. }
        | ConversationInputEvent::Cancelled { input_id, .. } => *input_id,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationInputState {
    pub input_id: Uuid,
    pub operation_id: Uuid,
    pub revision: u64,
    pub sort_key: i64,
    pub payload_digest: String,
    pub status: ConversationInputStatus,
    pub claim_token: Option<Uuid>,
    pub claim_deadline: Option<DateTime<Utc>>,
    pub turn_id: Option<Uuid>,
}

#[derive(Debug, Default)]
pub struct ConversationInputQueue {
    inputs: BTreeMap<Uuid, ConversationInputState>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConversationInputTransitionError {
    #[error("input {0} has already been submitted")]
    AlreadySubmitted(Uuid),
    #[error("input {0} was not submitted")]
    NotFound(Uuid),
    #[error("input {input_id} must be queued for {operation}; current status is {status:?}")]
    NotQueued {
        input_id: Uuid,
        operation: &'static str,
        status: ConversationInputStatus,
    },
    #[error("input {input_id} expected revision {expected}, received {actual}")]
    RevisionConflict {
        input_id: Uuid,
        expected: u64,
        actual: u64,
    },
    #[error("input {input_id} claim token does not match the active claim")]
    ClaimTokenMismatch { input_id: Uuid },
}

impl ConversationInputQueue {
    pub fn rebuild(
        events: impl IntoIterator<Item = ConversationInputEvent>,
    ) -> Result<Self, ConversationInputTransitionError> {
        let mut queue = Self::default();
        for event in events {
            queue.apply(event)?;
        }
        Ok(queue)
    }

    pub fn apply(
        &mut self,
        event: ConversationInputEvent,
    ) -> Result<(), ConversationInputTransitionError> {
        let input_id = event_input_id(&event);
        if let ConversationInputEvent::Submitted {
            operation_id,
            revision,
            sort_key,
            payload_digest,
            ..
        } = event
        {
            if self.inputs.contains_key(&input_id) {
                return Err(ConversationInputTransitionError::AlreadySubmitted(input_id));
            }
            if revision != 1 {
                return Err(ConversationInputTransitionError::RevisionConflict {
                    input_id,
                    expected: 1,
                    actual: revision,
                });
            }
            self.inputs.insert(
                input_id,
                ConversationInputState {
                    input_id,
                    operation_id,
                    revision,
                    sort_key,
                    payload_digest,
                    status: ConversationInputStatus::Queued,
                    claim_token: None,
                    claim_deadline: None,
                    turn_id: None,
                },
            );
            return Ok(());
        }

        let state = self
            .inputs
            .get_mut(&input_id)
            .ok_or(ConversationInputTransitionError::NotFound(input_id))?;
        match event {
            ConversationInputEvent::Submitted { .. } => unreachable!(),
            ConversationInputEvent::Updated {
                revision,
                payload_digest,
                ..
            } => {
                ensure_queued(state, "update")?;
                ensure_next_revision(state, revision)?;
                state.revision = revision;
                state.payload_digest = payload_digest;
            }
            ConversationInputEvent::Reordered {
                revision, sort_key, ..
            } => {
                ensure_queued(state, "reorder")?;
                ensure_next_revision(state, revision)?;
                state.revision = revision;
                state.sort_key = sort_key;
            }
            ConversationInputEvent::Claimed {
                claim_token,
                claim_deadline,
                ..
            } => {
                ensure_queued(state, "claim")?;
                state.status = ConversationInputStatus::Claimed;
                state.claim_token = Some(claim_token);
                state.claim_deadline = Some(claim_deadline);
            }
            ConversationInputEvent::ClaimReleased { claim_token, .. } => {
                ensure_claim_token(state, claim_token)?;
                state.status = ConversationInputStatus::Queued;
                state.claim_token = None;
                state.claim_deadline = None;
            }
            ConversationInputEvent::Dispatched {
                claim_token,
                turn_id,
                ..
            } => {
                ensure_claim_token(state, claim_token)?;
                state.status = ConversationInputStatus::Dispatched;
                state.turn_id = Some(turn_id);
                state.claim_deadline = None;
            }
            ConversationInputEvent::Cancelled { revision, .. } => {
                ensure_queued(state, "cancel")?;
                ensure_next_revision(state, revision)?;
                state.revision = revision;
                state.status = ConversationInputStatus::Cancelled;
            }
        }
        Ok(())
    }

    pub fn get(&self, input_id: Uuid) -> Option<&ConversationInputState> {
        self.inputs.get(&input_id)
    }

    pub fn queued_ids(&self) -> Vec<Uuid> {
        let mut queued = self
            .inputs
            .values()
            .filter(|input| input.status == ConversationInputStatus::Queued)
            .collect::<Vec<_>>();
        queued.sort_by_key(|input| (input.sort_key, input.input_id));
        queued.into_iter().map(|input| input.input_id).collect()
    }
}

pub(super) fn ensure_queued(
    state: &ConversationInputState,
    operation: &'static str,
) -> Result<(), ConversationInputTransitionError> {
    if state.status != ConversationInputStatus::Queued {
        return Err(ConversationInputTransitionError::NotQueued {
            input_id: state.input_id,
            operation,
            status: state.status,
        });
    }
    Ok(())
}

pub(super) fn ensure_next_revision(
    state: &ConversationInputState,
    revision: u64,
) -> Result<(), ConversationInputTransitionError> {
    let expected = state.revision + 1;
    if revision != expected {
        return Err(ConversationInputTransitionError::RevisionConflict {
            input_id: state.input_id,
            expected,
            actual: revision,
        });
    }
    Ok(())
}

pub(super) fn ensure_claim_token(
    state: &ConversationInputState,
    claim_token: Uuid,
) -> Result<(), ConversationInputTransitionError> {
    if state.status != ConversationInputStatus::Claimed || state.claim_token != Some(claim_token) {
        return Err(ConversationInputTransitionError::ClaimTokenMismatch {
            input_id: state.input_id,
        });
    }
    Ok(())
}

