use super::*;

impl SqlitePulseStore {
    // --- Bot Turn Mailbox (`pulse_bot_mailbox`) ---

    pub async fn enqueue_bot_mailbox(
        &self,
        item: &PulseBotMailboxItem,
    ) -> Result<PulseBotMailboxItem, sqlx::Error> {
        let scope_str = encode_enum_str(&item.conversation_scope)?;
        let policy_str = encode_enum_str(&item.mailbox_policy)?;

        sqlx::query(
            "INSERT INTO pulse_bot_mailbox (
                id, member_id, conversation_scope, mailbox_policy, thread_key,
                event_id, rule_id, prompt_text, status, created_at, claimed_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'queued', ?, NULL)",
        )
        .bind(&item.id)
        .bind(&item.member_id)
        .bind(scope_str)
        .bind(policy_str)
        .bind(&item.thread_key)
        .bind(&item.event_id)
        .bind(&item.rule_id)
        .bind(&item.prompt_text)
        .bind(&item.created_at)
        .execute(&self.pool)
        .await?;

        let sql = format!("SELECT {MAILBOX_COLUMNS} FROM pulse_bot_mailbox WHERE id = ?");
        let row = sqlx::query_as::<_, BotMailboxRow>(&sql)
            .bind(&item.id)
            .fetch_one(&self.pool)
            .await?;
        parse_mailbox_row(row)
    }

    /// Idempotent mailbox insert (`INSERT OR IGNORE`) used by workflow `Bot` steps so retries reuse the same row.
    pub async fn enqueue_bot_turn(
        &self,
        item: &PulseBotMailboxItem,
    ) -> Result<PulseBotMailboxItem, sqlx::Error> {
        let scope_str = encode_enum_str(&item.conversation_scope)?;
        let policy_str = encode_enum_str(&item.mailbox_policy)?;

        sqlx::query(
            "INSERT OR IGNORE INTO pulse_bot_mailbox (
                id, member_id, conversation_scope, mailbox_policy, thread_key,
                event_id, rule_id, prompt_text, status, created_at, claimed_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'queued', ?, NULL)",
        )
        .bind(&item.id)
        .bind(&item.member_id)
        .bind(scope_str)
        .bind(policy_str)
        .bind(&item.thread_key)
        .bind(&item.event_id)
        .bind(&item.rule_id)
        .bind(&item.prompt_text)
        .bind(&item.created_at)
        .execute(&self.pool)
        .await?;

        let sql = format!("SELECT {MAILBOX_COLUMNS} FROM pulse_bot_mailbox WHERE id = ?");
        let row = sqlx::query_as::<_, BotMailboxRow>(&sql)
            .bind(&item.id)
            .fetch_one(&self.pool)
            .await?;
        parse_mailbox_row(row)
    }

    pub async fn peek_next_bot_turn(
        &self,
        member_id: &str,
    ) -> Result<Option<PulseBotMailboxItem>, sqlx::Error> {
        let sql = format!(
            "SELECT {MAILBOX_COLUMNS} FROM pulse_bot_mailbox
             WHERE member_id = ? AND status = 'queued'
             ORDER BY created_at ASC, rowid ASC LIMIT 1"
        );
        sqlx::query_as::<_, BotMailboxRow>(&sql)
            .bind(member_id)
            .fetch_optional(&self.pool)
            .await?
            .map(parse_mailbox_row)
            .transpose()
    }

    pub async fn list_queued_bot_member_ids(&self) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT DISTINCT member_id FROM pulse_bot_mailbox WHERE status = 'queued' ORDER BY member_id ASC",
        )
        .fetch_all(&self.pool)
        .await
    }

    pub async fn list_claimed_bot_member_ids(&self) -> Result<Vec<String>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT DISTINCT member_id FROM pulse_bot_mailbox WHERE status = 'claimed' ORDER BY member_id ASC",
        )
        .fetch_all(&self.pool)
        .await
    }

    /// Reset any bot mailbox rows left in `'claimed'` across an unclean process
    /// restart (along with `'coalesced'` rows claimed in the same batch) back to
    /// `'queued'` so single-flight claiming is never permanently deadlocked and
    /// coalesced follow-up messages are not lost.
    pub async fn recover_claimed_bot_turns(&self) -> Result<u64, sqlx::Error> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let coalesced = sqlx::query(
            "UPDATE pulse_bot_mailbox
             SET status = 'queued', claimed_at = NULL
             WHERE status = 'coalesced'
               AND claimed_at IS NOT NULL
               AND EXISTS (
                   SELECT 1 FROM pulse_bot_mailbox AS primary_row
                   WHERE primary_row.status = 'claimed'
                     AND primary_row.member_id = pulse_bot_mailbox.member_id
                     AND primary_row.claimed_at = pulse_bot_mailbox.claimed_at
               )",
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let claimed = sqlx::query(
            "UPDATE pulse_bot_mailbox
             SET status = 'queued', claimed_at = NULL
             WHERE status = 'claimed'",
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(claimed + coalesced)
    }

    /// Single-flight FIFO claim & batch coalesce per `member_id`.
    pub async fn claim_next_bot_turn(
        &self,
        member_id: &str,
        now: &str,
    ) -> Result<Option<PulseClaimedBotTurn>, sqlx::Error> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;

        let in_flight: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pulse_bot_mailbox WHERE member_id = ? AND status = 'claimed'",
        )
        .bind(member_id)
        .fetch_one(&mut *tx)
        .await?;

        if in_flight > 0 {
            tx.commit().await?;
            return Ok(None);
        }

        let head_sql = format!(
            "SELECT {MAILBOX_COLUMNS} FROM pulse_bot_mailbox
             WHERE member_id = ? AND status = 'queued'
             ORDER BY created_at ASC, rowid ASC LIMIT 1"
        );
        let Some(head_row) = sqlx::query_as::<_, BotMailboxRow>(&head_sql)
            .bind(member_id)
            .fetch_optional(&mut *tx)
            .await?
        else {
            tx.commit().await?;
            return Ok(None);
        };

        let mut head_item = parse_mailbox_row(head_row)?;
        sqlx::query("UPDATE pulse_bot_mailbox SET status = 'claimed', claimed_at = ? WHERE id = ?")
            .bind(now)
            .bind(&head_item.id)
            .execute(&mut *tx)
            .await?;
        head_item.status = "claimed".to_string();
        head_item.claimed_at = Some(now.to_string());

        let mut coalesced_items = Vec::new();
        if head_item.mailbox_policy == BotMailboxPolicy::CoalesceBatch
            && !head_item.id.starts_with("wf-bot:")
        {
            let scope_str = encode_enum_str(&head_item.conversation_scope)?;
            let fixed_scope = head_item.conversation_scope == BotConversationScope::FixedPrimary;
            let batch_sql = format!(
                "SELECT {MAILBOX_COLUMNS} FROM pulse_bot_mailbox
                 WHERE member_id = ? AND status = 'queued'
                   AND id NOT LIKE 'wf-bot:%'
                   AND mailbox_policy = 'coalesce_batch'
                   AND conversation_scope = ?
                   AND (? OR thread_key IS ?)
                 ORDER BY created_at ASC, rowid ASC"
            );
            let batch_rows = sqlx::query_as::<_, BotMailboxRow>(&batch_sql)
                .bind(member_id)
                .bind(scope_str)
                .bind(fixed_scope)
                .bind(&head_item.thread_key)
                .fetch_all(&mut *tx)
                .await?;

            for row in batch_rows {
                let mut item = parse_mailbox_row(row)?;
                sqlx::query(
                    "UPDATE pulse_bot_mailbox SET status = 'coalesced', claimed_at = ? WHERE id = ?",
                )
                .bind(now)
                .bind(&item.id)
                .execute(&mut *tx)
                .await?;
                item.status = "coalesced".to_string();
                item.claimed_at = Some(now.to_string());
                coalesced_items.push(item);
            }
        }

        tx.commit().await?;

        let mut prompts = Vec::with_capacity(1 + coalesced_items.len());
        prompts.push(head_item.prompt_text.clone());
        prompts.extend(coalesced_items.iter().map(|i| i.prompt_text.clone()));
        let combined_prompt = prompts.join("\n\n---\n\n");

        Ok(Some(PulseClaimedBotTurn {
            primary: head_item,
            coalesced_items,
            combined_prompt,
        }))
    }

    pub async fn complete_bot_turn(&self, id: &str) -> Result<bool, sqlx::Error> {
        self.finish_bot_turn(id, "completed").await
    }

    pub async fn fail_bot_turn(&self, id: &str) -> Result<bool, sqlx::Error> {
        self.finish_bot_turn(id, "failed").await
    }

    pub(super) async fn finish_bot_turn(
        &self,
        id: &str,
        next_status: &str,
    ) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE pulse_bot_mailbox SET status = ? WHERE id = ? AND status = 'claimed'",
        )
        .bind(next_status)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected() > 0)
    }

    // --- User Interactions (`pulse_user_interactions`) ---

    pub async fn create_user_interaction(
        &self,
        input: PulseCreateUserInteraction,
    ) -> Result<PulseUserInteractionView, sqlx::Error> {
        let kind_str = encode_enum_str(&input.kind)?;
        let severity_str = encode_enum_str(&input.severity)?;
        let options_json =
            serde_json::to_string(&input.approval_options).map_err(protocol_error)?;
        let form_schema_json = input
            .form_schema
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(protocol_error)?;

        sqlx::query(
            "INSERT INTO pulse_user_interactions (
                id, rule_id, workflow_run_id, step_id, kind, severity, title, body,
                approval_options_json, form_schema_json, resolution_json, status,
                sla_deadline_at, created_at, resolved_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, NULL, 'pending', ?, ?, NULL)",
        )
        .bind(&input.id)
        .bind(&input.rule_id)
        .bind(&input.workflow_run_id)
        .bind(&input.step_id)
        .bind(kind_str)
        .bind(severity_str)
        .bind(&input.title)
        .bind(&input.body)
        .bind(options_json)
        .bind(form_schema_json)
        .bind(&input.sla_deadline_at)
        .bind(&input.created_at)
        .execute(&self.pool)
        .await?;

        Ok(self
            .get_user_interaction(&input.id)
            .await?
            .ok_or(sqlx::Error::RowNotFound)?
            .view)
    }

    pub async fn get_user_interaction(
        &self,
        id: &str,
    ) -> Result<Option<PulseUserInteractionRecord>, sqlx::Error> {
        let sql = format!("SELECT {INTERACTION_COLUMNS} FROM pulse_user_interactions WHERE id = ?");
        sqlx::query_as::<_, UserInteractionRow>(&sql)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .map(parse_interaction_row)
            .transpose()
    }

    pub async fn resolve_user_interaction(
        &self,
        id: &str,
        resolution: &serde_json::Value,
        resolved_at: &str,
    ) -> Result<Option<PulseUserInteractionRecord>, sqlx::Error> {
        let resolution_json = serde_json::to_string(resolution).map_err(protocol_error)?;
        sqlx::query(
            "UPDATE pulse_user_interactions
             SET status = 'resolved', resolution_json = ?, resolved_at = ?
             WHERE id = ? AND status = 'pending'",
        )
        .bind(resolution_json)
        .bind(resolved_at)
        .bind(id)
        .execute(&self.pool)
        .await?;

        self.get_user_interaction(id).await
    }

    pub async fn expire_overdue_interactions(
        &self,
        now_iso: &str,
    ) -> Result<Vec<PulseUserInteractionView>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let sql = format!(
            "SELECT {INTERACTION_COLUMNS} FROM pulse_user_interactions
             WHERE status = 'pending' AND sla_deadline_at IS NOT NULL AND sla_deadline_at <= ?
             ORDER BY sla_deadline_at ASC"
        );
        let overdue_rows = sqlx::query_as::<_, UserInteractionRow>(&sql)
            .bind(now_iso)
            .fetch_all(&mut *tx)
            .await?;

        let mut expired = Vec::with_capacity(overdue_rows.len());
        for row in overdue_rows {
            sqlx::query(
                "UPDATE pulse_user_interactions
                 SET status = 'expired', resolved_at = ?
                 WHERE id = ? AND status = 'pending'",
            )
            .bind(now_iso)
            .bind(&row.id)
            .execute(&mut *tx)
            .await?;
            let mut parsed = parse_interaction_row(row)?.view;
            parsed.status = "expired".to_string();
            parsed.resolved_at = Some(now_iso.to_string());
            expired.push(parsed);
        }

        tx.commit().await?;
        Ok(expired)
    }

    pub async fn list_pending_user_interactions(
        &self,
    ) -> Result<Vec<PulseUserInteractionView>, sqlx::Error> {
        let sql = format!(
            "SELECT {INTERACTION_COLUMNS} FROM pulse_user_interactions
             WHERE status = 'pending' ORDER BY created_at DESC, id ASC LIMIT 200"
        );
        sqlx::query_as::<_, UserInteractionRow>(&sql)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(|r| parse_interaction_row(r).map(|rec| rec.view))
            .collect()
    }

    pub async fn count_pending_user_interactions(&self) -> Result<u32, sqlx::Error> {
        self.count_u32("SELECT COUNT(*) FROM pulse_user_interactions WHERE status = 'pending'")
            .await
    }

    // --- Durable Outbox (`pulse_outbox`) ---

    pub async fn enqueue_outbox(
        &self,
        id: &str,
        dedupe_key: &str,
        target_kind: &str,
        payload: &serde_json::Value,
        now: &str,
    ) -> Result<bool, sqlx::Error> {
        let payload_json = serde_json::to_string(payload).map_err(protocol_error)?;
        let sql = "INSERT OR IGNORE INTO pulse_outbox (id, dedupe_key, target_kind, payload_json, status, attempts, next_attempt_at, last_error, created_at, updated_at) VALUES (?, ?, ?, ?, 'pending', 0, ?, NULL, ?, ?)";
        let res = sqlx::query(sql)
            .bind(id)
            .bind(dedupe_key)
            .bind(target_kind)
            .bind(payload_json)
            .bind(now)
            .bind(now)
            .bind(now)
            .execute(&self.pool)
            .await?;
        let inserted = res.rows_affected() == 1;
        if inserted {
            notify_pulse_outbox();
        }
        Ok(inserted)
    }

    /// Reset any outbox rows left in `'in_flight'` across an unclean process
    /// restart back to `'pending'` so external deliveries are retried instead of
    /// silently abandoned.
    pub async fn recover_in_flight_outbox(&self, now_iso: &str) -> Result<u64, sqlx::Error> {
        let res = sqlx::query(
            "UPDATE pulse_outbox
             SET status = 'pending', next_attempt_at = ?, updated_at = ?
             WHERE status = 'in_flight'",
        )
        .bind(now_iso)
        .bind(now_iso)
        .execute(&self.pool)
        .await?;
        Ok(res.rows_affected())
    }

    pub async fn claim_due_outbox(
        &self,
        now_iso: &str,
        limit: u32,
    ) -> Result<Vec<PulseOutboxRecord>, sqlx::Error> {
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let sql = format!(
            "SELECT {OUTBOX_COLUMNS} FROM pulse_outbox WHERE status = 'pending' AND next_attempt_at <= ? ORDER BY next_attempt_at ASC, rowid ASC LIMIT ?"
        );
        let rows = sqlx::query_as::<_, OutboxRow>(&sql)
            .bind(now_iso)
            .bind(i64::from(limit.clamp(1, 100)))
            .fetch_all(&mut *tx)
            .await?;

        let mut claimed = Vec::with_capacity(rows.len());
        let claim_sql = "UPDATE pulse_outbox SET status = 'in_flight', attempts = attempts + 1, updated_at = ? WHERE id = ?";
        for row in rows {
            sqlx::query(claim_sql)
                .bind(now_iso)
                .bind(&row.id)
                .execute(&mut *tx)
                .await?;
            let mut parsed = parse_outbox_row(row)?;
            parsed.status = "in_flight".to_string();
            parsed.attempts = parsed.attempts.saturating_add(1);
            parsed.updated_at = now_iso.to_string();
            claimed.push(parsed);
        }

        tx.commit().await?;
        Ok(claimed)
    }

    pub async fn mark_outbox_delivered(&self, id: &str, now: &str) -> Result<bool, sqlx::Error> {
        let sql = "UPDATE pulse_outbox SET status = 'delivered', last_error = NULL, updated_at = ? WHERE id = ?";
        let res = sqlx::query(sql)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn mark_outbox_failed(
        &self,
        id: &str,
        error: &str,
        retry_at: Option<&str>,
        now: &str,
    ) -> Result<bool, sqlx::Error> {
        let next_status = if retry_at.is_some() {
            "pending"
        } else {
            "failed"
        };
        let sql = "UPDATE pulse_outbox SET status = ?, last_error = ?, next_attempt_at = COALESCE(?, next_attempt_at), updated_at = ? WHERE id = ?";
        let res = sqlx::query(sql)
            .bind(next_status)
            .bind(error)
            .bind(retry_at)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_recent_outbox(
        &self,
        limit: u32,
    ) -> Result<Vec<PulseOutboxRecord>, sqlx::Error> {
        let sql = format!(
            "SELECT {OUTBOX_COLUMNS} FROM pulse_outbox ORDER BY updated_at DESC, created_at DESC LIMIT ?"
        );
        sqlx::query_as::<_, OutboxRow>(&sql)
            .bind(i64::from(limit.clamp(1, 200)))
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(parse_outbox_row)
            .collect()
    }

    // --- Event Schemas (`pulse_event_schemas`) ---

    pub async fn upsert_event_schema(
        &self,
        event_type: &str,
        summary: &str,
        json_schema: &serde_json::Value,
        built_in: bool,
        now: &str,
    ) -> Result<PulseEventSchemaView, sqlx::Error> {
        let schema_str = serde_json::to_string(json_schema).map_err(protocol_error)?;
        let sql = "INSERT INTO pulse_event_schemas (event_type, summary, json_schema, built_in, updated_at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(event_type) DO UPDATE SET summary = excluded.summary, json_schema = excluded.json_schema, built_in = excluded.built_in, updated_at = excluded.updated_at";
        sqlx::query(sql)
            .bind(event_type)
            .bind(summary)
            .bind(schema_str)
            .bind(built_in)
            .bind(now)
            .execute(&self.pool)
            .await?;

        self.get_event_schema(event_type)
            .await?
            .ok_or(sqlx::Error::RowNotFound)
    }

    pub async fn get_event_schema(
        &self,
        event_type: &str,
    ) -> Result<Option<PulseEventSchemaView>, sqlx::Error> {
        let sql = "SELECT event_type, summary, json_schema, built_in, updated_at FROM pulse_event_schemas WHERE event_type = ?";
        sqlx::query_as::<_, EventSchemaRow>(sql)
            .bind(event_type)
            .fetch_optional(&self.pool)
            .await?
            .map(parse_event_schema_row)
            .transpose()
    }

    pub async fn list_event_schemas(&self) -> Result<Vec<PulseEventSchemaView>, sqlx::Error> {
        let sql = "SELECT event_type, summary, json_schema, built_in, updated_at FROM pulse_event_schemas ORDER BY built_in DESC, event_type ASC";
        sqlx::query_as::<_, EventSchemaRow>(sql)
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(parse_event_schema_row)
            .collect()
    }

    pub(super) async fn exec_affected(&self, sql: &str, id: &str) -> Result<bool, sqlx::Error> {
        let res = sqlx::query(sql).bind(id).execute(&self.pool).await?;
        Ok(res.rows_affected() > 0)
    }

    pub(super) async fn count_u32(&self, sql: &str) -> Result<u32, sqlx::Error> {
        let count: i64 = sqlx::query_scalar(sql).fetch_one(&self.pool).await?;
        Ok(u32::try_from(count.max(0)).unwrap_or(u32::MAX))
    }
}
