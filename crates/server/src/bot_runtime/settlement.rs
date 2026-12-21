use super::*;

pub(super) async fn update_group_chat_message_turns(
    pool: &SqlitePool,
    message_id: &str,
    routed_bot_ids: &[String],
    dispatched_turns: &[GroupChatDispatchedTurn],
) -> BotResult<()> {
    let routed_json = serde_json::to_string(routed_bot_ids)?;
    let turns_json = serde_json::to_string(dispatched_turns)?;
    sqlx::query(
        "UPDATE group_chat_messages_v2
         SET routed_bot_ids_json = ?, dispatched_turns_json = ?
         WHERE id = ?",
    )
    .bind(routed_json)
    .bind(turns_json)
    .bind(message_id)
    .execute(pool)
    .await
    .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?;
    Ok(())
}

pub(super) async fn persist_worker_completion_wake(
    pool: &SqlitePool,
    worker_run_id: &str,
    completion_wake: BotWorkerCompletionWake,
) {
    if ensure_migration_state_table(pool).await.is_err() {
        return;
    }
    let key = format!("{WORKER_WAKE_KEY_PREFIX}{worker_run_id}");
    let metadata = json!({
        "kind": "worker_completion_wake",
        "completionWake": completion_wake.as_str(),
    });
    if let Err(error) = upsert_migration_mapping(
        pool,
        MigrationEntityKind::Run,
        &key,
        worker_run_id,
        None,
        &metadata,
    )
    .await
    {
        tracing::warn!(
            worker_run_id = %worker_run_id,
            %error,
            "failed to persist worker completion_wake policy"
        );
    }
}

pub(super) async fn load_worker_completion_wake(
    pool: &SqlitePool,
    worker_run_id: &str,
) -> BotWorkerCompletionWake {
    if ensure_migration_state_table(pool).await.is_err() {
        return BotWorkerCompletionWake::Always;
    }
    let key = format!("{WORKER_WAKE_KEY_PREFIX}{worker_run_id}");
    if let Ok(Some(mapping)) = get_migration_mapping(pool, MigrationEntityKind::Run, &key).await
        && let Some(raw) = mapping
            .metadata_json
            .get("completionWake")
            .and_then(Value::as_str)
        && let Ok(parsed) = raw.parse::<BotWorkerCompletionWake>()
    {
        return parsed;
    }
    BotWorkerCompletionWake::Always
}

/// Decides whether settling a Worker run should wake its Bot Coordinator based on the
/// worker's [`BotWorkerCompletionWake`] policy, batch settlement state, and whether the
/// parent `BotItem` requires human/Coordinator escalation (`NeedsYou`).
pub(crate) const fn should_wake_coordinator_on_worker_settlement(
    policy: BotWorkerCompletionWake,
    all_settled: bool,
    parent_needs_you: bool,
) -> bool {
    match policy {
        BotWorkerCompletionWake::Always => true,
        BotWorkerCompletionWake::SettledOnly => all_settled || parent_needs_you,
        BotWorkerCompletionWake::Silent => parent_needs_you,
    }
}

pub(super) fn build_worker_settlement_wake_prompt(
    worker: &api_types::bot_v2::BotWorkerRunRecord,
    succeeded: bool,
    summary_or_err: Option<&str>,
    all_workers: &[api_types::bot_v2::BotWorkerRunRecord],
) -> String {
    let outcome = if succeeded { "completed" } else { "failed" };
    let summary_text = summary_or_err
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("(no summary)");
    let role_label = worker
        .role_label
        .as_deref()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or("worker");
    let settled_count = all_workers
        .iter()
        .filter(|w| w.status.is_terminal())
        .count();
    let remaining_workers: Vec<String> = all_workers
        .iter()
        .filter(|w| !w.status.is_terminal())
        .map(|w| {
            let label = w
                .role_label
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or("worker");
            format!("{} ({}: {})", w.id, label, w.status.as_str())
        })
        .collect();
    let remaining_line = if remaining_workers.is_empty() {
        "- remaining_workers: 0 (all workers settled)".to_string()
    } else {
        format!(
            "- remaining_workers: {} [{}]",
            remaining_workers.len(),
            remaining_workers.join(", ")
        )
    };
    let guidance = if remaining_workers.is_empty() {
        "Review the settled worker output, update the BotItem if needed, and report concisely to the user."
    } else {
        "Review this worker's output while sibling workers continue running; coordinate or update the user if needed."
    };

    format!(
        "[Worker Settled]\n\
         - item_id: {}\n\
         - worker_run_id: {} ({})\n\
         - outcome: {}\n\
         - settled_workers: {}/{}\n\
         {}\n\
         - summary: {}\n\n\
         {}",
        worker.item_id,
        worker.id,
        role_label,
        outcome,
        settled_count,
        all_workers.len(),
        remaining_line,
        summary_text,
        guidance
    )
}

pub(super) async fn settle_worker_run(
    runtime: &BotRuntime,
    worker: &BotWorkerRunRecord,
    succeeded: bool,
    was_cancelled: bool,
    summary_or_err: Option<String>,
) {
    let pool = &runtime.pool;
    let workers = &runtime.workers;
    let items = &runtime.items;

    // Only revoke worker relay tokens and unregister the bot session when the worker is
    // explicitly cancelled. Normal turn completion keeps the live worktree session's relay
    // token valid (matching Orca's lifecycle model) so follow-up user prompts, steering, or
    // MCP reconnects in the same session do not fail with 401 Unauthorized.
    if was_cancelled {
        runtime.relay_tokens.revoke_by_worker_run_id(&worker.id);
        if normalize_remote_env_id(worker.target_environment_id.as_deref()).is_none()
            && let Some(raw_cid) = worker.conversation_id.as_deref()
            && let Ok(conv_uuid) = Uuid::parse_str(raw_cid)
        {
            unregister_bot_session(conv_uuid);
        }
    }

    if was_cancelled {
        let cleaned_reason = summary_or_err
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match BotWorkerRunDb::update_status(
            pool,
            &worker.id,
            UpdateBotWorkerRunRow {
                status: BotWorkerStatus::Cancelled,
                progress_phase: Some(Some("cancelled".into())),
                error_message: Some(cleaned_reason),
                ..Default::default()
            },
        )
        .await
        {
            Ok(updated) => {
                let _ = runtime.event_tx.send(BotHostEvent::BotWorkerUpdated {
                    bot_id: updated.bot_id,
                    item_id: updated.item_id,
                    worker_run_id: updated.id,
                    status: updated.status,
                    progress_phase: updated.progress_phase,
                });
            }
            Err(error) => {
                tracing::warn!(
                    worker_run_id = %worker.id,
                    conversation_id = ?worker.conversation_id,
                    %error,
                    "failed to record bot worker cancellation"
                );
                return;
            }
        }
    } else if let Err(error) = workers
        .handle_worker_completion(&worker.id, succeeded, summary_or_err.as_deref())
        .await
    {
        tracing::warn!(
            worker_run_id = %worker.id,
            conversation_id = ?worker.conversation_id,
            %error,
            "failed to record bot worker turn completion"
        );
        return;
    }

    let reconciled_status = reconcile_parent_item_after_worker_settlement(
        workers,
        items,
        &worker.item_id,
        summary_or_err.clone(),
    )
    .await;

    if !was_cancelled && worker.handed_over_at.is_none() {
        let all_workers = workers
            .list_item_workers(&worker.item_id)
            .await
            .unwrap_or_default();
        let all_settled =
            !all_workers.is_empty() && all_workers.iter().all(|w| w.status.is_terminal());
        let parent_needs_you = reconciled_status == Some(BotItemStatus::NeedsYou);
        let completion_wake = load_worker_completion_wake(pool, &worker.id).await;

        if should_wake_coordinator_on_worker_settlement(
            completion_wake,
            all_settled,
            parent_needs_you,
        ) {
            let wake_prompt = build_worker_settlement_wake_prompt(
                worker,
                succeeded,
                summary_or_err.as_deref(),
                &all_workers,
            );
            let parent_group_id = items
                .get_item(&worker.item_id)
                .await
                .ok()
                .and_then(|item| item.group_id);
            bot_reply_router::route_worker_settled_wake(
                runtime,
                &worker.bot_id,
                &worker.item_id,
                parent_group_id.as_deref(),
                wake_prompt,
            )
            .await;
        }
    }
}

pub(super) async fn handle_worker_after_turn_event(runtime: &BotRuntime, event: AfterTurnEvent) {
    let conv_id_str = event.conversation_id.to_string();
    let Ok(Some(worker)) =
        BotWorkerRunDb::get_by_conversation_id(&runtime.read_pool, &conv_id_str).await
    else {
        return;
    };
    let pool = &runtime.pool;
    if worker.status.is_terminal() {
        return;
    }

    let normalized_status = event.status.trim().to_ascii_lowercase();
    let succeeded = match normalized_status.as_str() {
        "completed" | "done" => true,
        "failed" | "error" | "cancelled" | "canceled" => false,
        _ => return,
    };
    let was_cancelled = matches!(normalized_status.as_str(), "cancelled" | "canceled");

    let summary_or_err = if succeeded {
        extract_latest_conversation_summary(pool, event.conversation_id)
            .await
            .or_else(|| event.stop_reason.clone())
    } else {
        event
            .error_message
            .clone()
            .or_else(|| event.stop_reason.clone())
            .or_else(|| Some(format!("worker turn ended with status `{}`", event.status)))
    };

    settle_worker_run(runtime, &worker, succeeded, was_cancelled, summary_or_err).await;
}

/// Polls active non-terminal remote Host workers via paired Host `/api/v1/mcp` (`thread_wait`
/// and `thread_read`) to reconcile `waiting_for_input` / `running` transitions, backfill
/// `worktree_path` / `git_branch`, and settle terminal runs through the exact same
/// `settle_worker_run` path used by local workers.
#[cfg(test)]
pub(crate) async fn reconcile_active_remote_workers(
    runtime: &BotRuntime,
    forwarder: &PairedHostMcpForwarder,
    consecutive_errors: &mut HashMap<String, u32>,
) {
    let _ = reconcile_active_remote_workers_count(runtime, forwarder, consecutive_errors).await;
}

/// Same as [`reconcile_active_remote_workers`], returning the number of remote workers that
/// remain non-terminal after this reconciliation pass so callers can keep 2s polling while
/// active and relax to idle polling when empty.
pub(super) async fn reconcile_active_remote_workers_count(
    runtime: &BotRuntime,
    forwarder: &PairedHostMcpForwarder,
    consecutive_errors: &mut HashMap<String, u32>,
) -> usize {
    let active_ids: Vec<String> = match sqlx::query_scalar(
        "SELECT id FROM bot_worker_runs
         WHERE status IN ('preparing', 'running', 'waiting_for_input')
           AND target_environment_id IS NOT NULL
           AND TRIM(target_environment_id) != ''
           AND LOWER(TRIM(target_environment_id)) != 'local'
           AND conversation_id IS NOT NULL
           AND TRIM(conversation_id) != ''",
    )
    .fetch_all(&runtime.read_pool)
    .await
    {
        Ok(ids) => ids,
        Err(error) => {
            tracing::debug!(%error, "failed to query active remote bot worker runs");
            return 0;
        }
    };

    if active_ids.is_empty() {
        consecutive_errors.clear();
        return 0;
    }

    let active_set: HashSet<&str> = active_ids.iter().map(String::as_str).collect();
    consecutive_errors.retain(|worker_id, _| active_set.contains(worker_id.as_str()));

    let mut remaining_active = 0usize;
    for worker_id in active_ids {
        let Ok(Some(worker)) = BotWorkerRunDb::get_by_id(&runtime.read_pool, &worker_id).await
        else {
            consecutive_errors.remove(&worker_id);
            continue;
        };
        if worker.status.is_terminal() {
            consecutive_errors.remove(&worker_id);
            continue;
        }
        let Some(env_id) = normalize_remote_env_id(worker.target_environment_id.as_deref()) else {
            continue;
        };
        let Some(conv_id) = worker
            .conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let wait_result = forwarder
            .forward_tool_call_with_timeout(
                env_id,
                "thread_wait",
                json!({
                    "conversation_ids": [conv_id],
                    "timeout_ms": 100,
                }),
                OrchestrationModeLimit::approval_required(),
                Some(REMOTE_WORKER_POLL_TIMEOUT),
            )
            .await;

        let wait_payload = match wait_result {
            Ok(payload) => {
                consecutive_errors.remove(&worker.id);
                payload
            }
            Err(error) => {
                let count = consecutive_errors.entry(worker.id.clone()).or_insert(0);
                *count += 1;
                let attempts = *count;
                tracing::debug!(
                    worker_run_id = %worker.id,
                    target_environment_id = %env_id,
                    attempts,
                    %error,
                    "remote worker status poll failed"
                );
                if attempts >= REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS {
                    consecutive_errors.remove(&worker.id);
                    let err_msg = format!(
                        "remote host `{env_id}` unreachable after {REMOTE_WORKER_MAX_CONSECUTIVE_ERRORS} poll attempts: {error}"
                    );
                    settle_worker_run(runtime, &worker, false, false, Some(err_msg)).await;
                } else {
                    remaining_active += 1;
                }
                continue;
            }
        };

        let threads = wait_payload
            .get("threads")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let thread = threads
            .iter()
            .find(|entry| {
                entry
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .is_some_and(|cid| cid == conv_id)
            })
            .or_else(|| (threads.len() == 1).then(|| &threads[0]));
        let Some(thread) = thread else {
            remaining_active += 1;
            continue;
        };

        let turn_status = thread
            .get("turn_status")
            .or_else(|| thread.get("status"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let has_pending_requests = thread
            .get("pending_requests")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());
        let has_pending_questions = thread
            .get("pending_questions")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());

        let is_terminal_completed = matches!(turn_status.as_str(), "completed" | "done");
        let is_terminal_failed = matches!(turn_status.as_str(), "failed" | "error");
        let is_terminal_cancelled = matches!(turn_status.as_str(), "cancelled" | "canceled");

        if is_terminal_completed || is_terminal_failed || is_terminal_cancelled {
            let read_payload = forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_read",
                    json!({
                        "conversation_id": conv_id,
                        "limit": 8,
                    }),
                    OrchestrationModeLimit::approval_required(),
                    Some(REMOTE_WORKER_POLL_TIMEOUT),
                )
                .await
                .ok();

            let mut current_worker = worker;
            if let Some(ref payload) = read_payload {
                let remote_worktree = payload
                    .get("worktree_path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let remote_branch = payload
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let needs_metadata_backfill = (current_worker.worktree_path.is_none()
                    && remote_worktree.is_some())
                    || (current_worker.git_branch.is_none() && remote_branch.is_some());
                if needs_metadata_backfill
                    && let Ok(updated) = BotWorkerRunDb::update_status(
                        &runtime.pool,
                        &current_worker.id,
                        UpdateBotWorkerRunRow {
                            status: current_worker.status,
                            worktree_path: remote_worktree.map(Some),
                            git_branch: remote_branch.map(Some),
                            ..Default::default()
                        },
                    )
                    .await
                {
                    current_worker = updated;
                }
            }

            let summary_or_err = if is_terminal_completed {
                read_payload
                    .as_ref()
                    .and_then(extract_remote_latest_assistant_summary)
                    .or_else(|| {
                        thread
                            .get("summary")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
            } else if is_terminal_cancelled {
                thread
                    .get("error_message")
                    .or_else(|| thread.get("error"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| Some("remote worker turn cancelled".to_string()))
            } else {
                thread
                    .get("error_message")
                    .or_else(|| thread.get("error"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        read_payload
                            .as_ref()
                            .and_then(extract_remote_latest_assistant_summary)
                    })
                    .or_else(|| {
                        Some(format!(
                            "remote worker turn ended with status `{turn_status}`"
                        ))
                    })
            };

            settle_worker_run(
                runtime,
                &current_worker,
                is_terminal_completed,
                is_terminal_cancelled,
                summary_or_err,
            )
            .await;
            continue;
        }

        if turn_status == "blocked" || has_pending_requests || has_pending_questions {
            if worker.status != BotWorkerStatus::WaitingForInput
                && let Err(error) = runtime
                    .workers
                    .mark_worker_waiting_for_input(&worker.id, Some("waiting_for_input"))
                    .await
            {
                tracing::debug!(
                    worker_run_id = %worker.id,
                    %error,
                    "failed to mark remote worker as waiting_for_input"
                );
            }
            remaining_active += 1;
            continue;
        }

        // Still running / queued / pending: backfill remote worktree/branch metadata if missing,
        // and recover from `preparing` or `waiting_for_input` back to `running`.
        let mut discovered_worktree: Option<String> = None;
        let mut discovered_branch: Option<String> = None;
        let needs_metadata = worker.worktree_path.is_none() || worker.git_branch.is_none();
        if needs_metadata
            && let Ok(read_payload) = forwarder
                .forward_tool_call_with_timeout(
                    env_id,
                    "thread_read",
                    json!({
                        "conversation_id": conv_id,
                        "limit": 1,
                    }),
                    OrchestrationModeLimit::approval_required(),
                    Some(REMOTE_WORKER_POLL_TIMEOUT),
                )
                .await
        {
            if worker.worktree_path.is_none() {
                discovered_worktree = read_payload
                    .get("worktree_path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            if worker.git_branch.is_none() {
                discovered_branch = read_payload
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
        }

        let needs_status_recovery = worker.status != BotWorkerStatus::Running;
        if needs_status_recovery || discovered_worktree.is_some() || discovered_branch.is_some() {
            let phase = if turn_status.is_empty() {
                "running".to_string()
            } else {
                turn_status
            };
            if let Ok(updated) = BotWorkerRunDb::update_status(
                &runtime.pool,
                &worker.id,
                UpdateBotWorkerRunRow {
                    status: BotWorkerStatus::Running,
                    worktree_path: discovered_worktree.map(Some),
                    git_branch: discovered_branch.map(Some),
                    progress_phase: Some(Some(phase)),
                    ..Default::default()
                },
            )
            .await
            {
                let _ = runtime.event_tx.send(BotHostEvent::BotWorkerUpdated {
                    bot_id: updated.bot_id,
                    item_id: updated.item_id,
                    worker_run_id: updated.id,
                    status: updated.status,
                    progress_phase: updated.progress_phase,
                });
            }
        }
        remaining_active += 1;
    }
    remaining_active
}

pub(super) async fn deliver_pending_im_reply_for_turn(
    runtime: &BotRuntime,
    conv_id: Uuid,
    turn_id: Uuid,
) {
    let Some(route) = crate::chat_inbound::take_im_reply_route_for_turn(conv_id, turn_id) else {
        return;
    };

    let Some(reply_text) = crate::chat_inbound::extract_im_assistant_reply_for_turn(
        &runtime.pool,
        conv_id,
        Some(turn_id),
        4000,
    )
    .await
    else {
        return;
    };
    let trimmed = reply_text.trim();
    if trimmed.is_empty() || bots::group::is_skip_turn_declaration(trimmed) {
        return;
    }

    let binding_config = if let Some(binding_id) = route.binding_id.as_deref() {
        runtime
            .connectors
            .list_bindings(route.owner_kind, &route.owner_id)
            .await
            .ok()
            .and_then(|list| list.into_iter().find(|b| b.binding_id == binding_id))
            .map(|b| b.config_json)
            .unwrap_or_else(|| json!({}))
    } else {
        json!({})
    };

    let creds = crate::chat_notify::resolve_im_credentials(
        &runtime.pool,
        Some(runtime.vault.as_ref()),
        route.account_id.as_deref(),
        Some(&route.channel_id),
        Some(route.platform),
        &binding_config,
    )
    .await;

    let target = crate::chat_notify::ImReplyTarget {
        platform: route.platform,
        channel_id: Some(route.channel_id.clone()),
        chat_id: route.chat_id.clone(),
        reply_to_message_id: route.reply_to_message_id.clone(),
        thread_id: route.thread_id.clone(),
        message_type: route.message_type.clone(),
        ack_handle: route.ack_handle.clone(),
    };
    let payload = crate::chat_notify::ImReplyPayload::plain(trimmed.to_string());
    let reaction_adapter = crate::chat_notify::HttpImReactionAdapter::new(false);

    if let Err(error) = crate::chat_notify::deliver_im_reply(
        &target,
        &payload,
        &creds,
        Some(&reaction_adapter),
        false,
        None,
    )
    .await
    {
        tracing::warn!(
            platform = route.platform.as_str(),
            channel_id = %route.channel_id,
            chat_id = %route.chat_id,
            %error,
            "failed to deliver Bot v2 reply back to IM"
        );
    }
}

pub(super) async fn handle_worker_rate_limit_event(
    pool: &SqlitePool,
    workers: &Arc<DefaultBotWorkerOrchestrator>,
    channel_conv_id: &str,
    payload: &Value,
) {
    let kind = payload
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind != "rate_limited" {
        return;
    }

    let conv_id = payload
        .get("conversationId")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(channel_conv_id);

    let Ok(Some(worker)) = BotWorkerRunDb::get_by_conversation_id(pool, conv_id).await else {
        return;
    };
    if worker.status.is_terminal() {
        return;
    }

    let reset_at = payload
        .get("rateLimit")
        .and_then(|rl| rl.get("resetAt").or_else(|| rl.get("reset_at")))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            (Utc::now() + ChronoDuration::minutes(5)).to_rfc3339_opts(SecondsFormat::Secs, true)
        });
    let engine_id = payload
        .get("rateLimit")
        .and_then(|rl| rl.get("engineId").or_else(|| rl.get("engine_id")))
        .and_then(Value::as_str)
        .unwrap_or("agent");
    let reason = format!("usage limit reached on `{engine_id}`");

    match workers
        .handle_usage_limit_pause(&worker.id, &reset_at, Some(&reason))
        .await
    {
        Ok(_) => {
            pulse::notify_pulse_temporal();
        }
        Err(error) => {
            tracing::warn!(
                worker_run_id = %worker.id,
                conversation_id = %conv_id,
                %error,
                "failed to pause bot worker on usage limit event"
            );
        }
    }
}

pub(super) async fn emit_bot_changed_for_coordinator_conversation(
    pool: &SqlitePool,
    events: &HostEventBus,
    conversation_id: Uuid,
) {
    let conv_id_str = conversation_id.to_string();
    let row = sqlx::query(
        "SELECT v2_id FROM bot_v2_migration_state
         WHERE ((entity_kind = 'run' AND legacy_id LIKE 'coordinator_chat:%')
                OR entity_kind = 'bot')
           AND primary_conversation_id = ?
         LIMIT 1",
    )
    .bind(&conv_id_str)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    if let Some(row) = row
        && let Ok(bot_id) = row.try_get::<String, _>("v2_id")
        && !bot_id.trim().is_empty()
    {
        events.emit(BOT_V2_HOST_EVENT, &BotHostEvent::BotChanged { bot_id });
    }
}

pub(super) async fn reconcile_parent_item_after_worker_settlement(
    workers: &Arc<DefaultBotWorkerOrchestrator>,
    items: &Arc<SqliteBotItemService>,
    item_id: &str,
    last_summary_or_err: Option<String>,
) -> Option<BotItemStatus> {
    let Ok(all_workers) = workers.list_item_workers(item_id).await else {
        return None;
    };
    if all_workers.is_empty() || all_workers.iter().any(|w| !w.status.is_terminal()) {
        return items.get_item(item_id).await.ok().map(|item| item.status);
    }

    let any_failed = all_workers
        .iter()
        .any(|w| w.status == BotWorkerStatus::Failed);
    let all_cancelled = all_workers
        .iter()
        .all(|w| w.status == BotWorkerStatus::Cancelled);
    let needs_attention = any_failed || all_cancelled;

    for attempt in 0..ITEM_RECONCILE_RETRY_ATTEMPTS {
        let Ok(item) = items.get_item(item_id).await else {
            return None;
        };
        if !matches!(item.status, BotItemStatus::Working | BotItemStatus::Waiting) {
            return Some(item.status);
        }
        let target_status = if needs_attention {
            BotItemStatus::NeedsYou
        } else {
            BotItemStatus::Done
        };
        let req = if needs_attention {
            let fallback_reason = if any_failed {
                "worker execution failed"
            } else {
                "worker execution cancelled"
            };
            UpdateBotItemRequest {
                item_id: item.id.clone(),
                expected_version: item.version,
                title: None,
                summary: None,
                status: Some(target_status),
                priority: None,
                needs_you_reason: Some(Some(
                    last_summary_or_err
                        .clone()
                        .unwrap_or_else(|| fallback_reason.to_string()),
                )),
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            }
        } else {
            UpdateBotItemRequest {
                item_id: item.id.clone(),
                expected_version: item.version,
                title: None,
                summary: last_summary_or_err.clone(),
                status: Some(target_status),
                priority: None,
                needs_you_reason: Some(None),
                needs_you_payload: Some(None),
                waiting_until: Some(None),
                waiting_event_topic: Some(None),
            }
        };

        match items.update_item(req).await {
            Ok(updated) => return Some(updated.status),
            Err(BotError::OptimisticLockConflict { .. })
                if attempt + 1 < ITEM_RECONCILE_RETRY_ATTEMPTS =>
            {
                continue;
            }
            Err(error) => {
                tracing::warn!(
                    item_id = %item_id,
                    %error,
                    "failed to reconcile parent bot_item status after worker settlement"
                );
                return Some(item.status);
            }
        }
    }
    None
}
