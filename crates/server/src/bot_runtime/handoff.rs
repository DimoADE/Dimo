use super::*;

impl BotRuntime {
    /// Persists a Worker run's `completion_wake` policy so settlement wakeups honor
    /// `Always`, `SettledOnly`, and `Silent` across adapters and restarts.
    pub async fn record_worker_completion_wake(
        &self,
        worker_run_id: &str,
        completion_wake: BotWorkerCompletionWake,
    ) {
        persist_worker_completion_wake(&self.pool, worker_run_id, completion_wake).await;
    }

    /// Transfers an existing Worker run (and its underlying project worktree session)
    /// from its current owning Bot to `target_bot_id`, creating a linked `BotItem` under
    /// the target Bot, transferring runtime ownership, and waking the target Coordinator.
    pub async fn transfer_worker_to_bot(
        &self,
        worker_run_id: &str,
        target_bot_id: &str,
        note: Option<&str>,
    ) -> BotResult<WorkerTransferResult> {
        let worker_id = worker_run_id.trim();
        let target_id = target_bot_id.trim();
        if worker_id.is_empty() {
            return Err(BotError::InvalidInput(
                "worker_run_id cannot be empty".into(),
            ));
        }
        if target_id.is_empty() {
            return Err(BotError::InvalidInput(
                "target_bot_id cannot be empty".into(),
            ));
        }

        let worker = BotWorkerRunDb::get_by_id(&self.pool, worker_id)
            .await?
            .ok_or_else(|| BotError::NotFound(format!("bot worker `{worker_id}`")))?;
        if worker.status == BotWorkerStatus::Cancelled {
            return Err(BotError::InvalidInput(format!(
                "cannot transfer cancelled worker `{}`",
                worker.id
            )));
        }
        if worker.bot_id == target_id {
            return Err(BotError::InvalidInput(format!(
                "worker `{}` is already owned by bot `{target_id}`",
                worker.id
            )));
        }

        let target_bot = self.homes.get_bot(target_id).await?;
        if target_bot.status == BotStatus::Archived {
            return Err(BotError::InvalidInput(format!(
                "cannot transfer worker to archived bot `{target_id}`"
            )));
        }

        let from_bot_id = worker.bot_id.clone();
        let from_item_id = worker.item_id.clone();
        let from_bot_name = self
            .homes
            .get_bot(&from_bot_id)
            .await
            .map(|b| b.name)
            .unwrap_or_else(|_| from_bot_id.clone());
        let source_item = BotItemDb::get_by_id(&self.pool, &from_item_id).await?;

        let trimmed_note = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let item_title = worker
            .role_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                source_item
                    .as_ref()
                    .map(|i| i.title.trim())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("Transferred worker")
            .to_string();

        let item_summary = match (
            &trimmed_note,
            source_item.as_ref().map(|i| i.summary.trim()),
        ) {
            (Some(note_text), Some(src)) if !src.is_empty() => format!("{note_text}\n\n{src}"),
            (Some(note_text), _) => note_text.clone(),
            (None, Some(src)) if !src.is_empty() => src.to_string(),
            _ => format!("Transferred from {from_bot_name}"),
        };

        let new_item_id = format!("itm_{}", Uuid::new_v4().simple());
        let new_item = BotItemDb::insert(
            &self.pool,
            NewBotItemRow {
                id: new_item_id,
                bot_id: target_bot.id.clone(),
                group_id: None,
                parent_item_id: None,
                title: item_title.clone(),
                summary: item_summary,
                status: BotItemStatus::Working,
                priority: source_item
                    .as_ref()
                    .map(|i| i.priority)
                    .unwrap_or(BotItemPriority::Normal),
                source_kind: BotItemSourceKind::User,
                source_ref: worker
                    .conversation_id
                    .clone()
                    .or_else(|| Some(worker.id.clone())),
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            },
        )
        .await?;

        let next_status = if worker.status.is_terminal() {
            BotWorkerStatus::WaitingForInput
        } else {
            worker.status
        };
        let next_phase = format!("transferred_from:{from_bot_id}");

        let updated_worker = BotWorkerRunDb::transfer_to_bot(
            &self.pool,
            &worker.id,
            &target_bot.id,
            &new_item.id,
            next_status,
            Some(&next_phase),
        )
        .await?;

        // Revoke old Bot relay tokens and re-bind local session ownership to the target Bot.
        self.relay_tokens
            .revoke_by_worker_run_id(&updated_worker.id);
        if normalize_remote_env_id(updated_worker.target_environment_id.as_deref()).is_none()
            && let Some(raw_cid) = updated_worker.conversation_id.as_deref()
            && let Ok(conv_uuid) = Uuid::parse_str(raw_cid)
        {
            unregister_bot_session(conv_uuid);
            register_bot_worker_session(
                conv_uuid,
                target_bot.id.clone(),
                updated_worker.id.clone(),
                Vec::new(),
                Some(PathBuf::from(&target_bot.home_path)),
            );
        }

        // Notify both old and new Bot workbenches so lists update immediately.
        if let Some(src_item) = source_item {
            let _ = self.event_tx.send(BotHostEvent::BotItemChanged {
                bot_id: from_bot_id.clone(),
                group_id: src_item.group_id,
                item_id: src_item.id,
                status: src_item.status,
                version: src_item.version,
            });
        }
        let _ = self.event_tx.send(BotHostEvent::BotItemChanged {
            bot_id: target_bot.id.clone(),
            group_id: new_item.group_id.clone(),
            item_id: new_item.id.clone(),
            status: new_item.status,
            version: new_item.version,
        });
        let _ = self.event_tx.send(BotHostEvent::BotWorkerUpdated {
            bot_id: from_bot_id.clone(),
            item_id: from_item_id,
            worker_run_id: updated_worker.id.clone(),
            status: updated_worker.status,
            progress_phase: updated_worker.progress_phase.clone(),
        });
        let _ = self.event_tx.send(BotHostEvent::BotWorkerUpdated {
            bot_id: target_bot.id.clone(),
            item_id: new_item.id.clone(),
            worker_run_id: updated_worker.id.clone(),
            status: updated_worker.status,
            progress_phase: updated_worker.progress_phase.clone(),
        });

        let conv_line = updated_worker
            .conversation_id
            .as_deref()
            .map(|cid| format!("- Session: `dimo://conversation/{cid}` (`{cid}`)\n"))
            .unwrap_or_default();
        let worktree_line = match (&updated_worker.worktree_path, &updated_worker.git_branch) {
            (Some(path), Some(branch)) => format!("- Worktree: `{path}` (branch `{branch}`)\n"),
            (Some(path), None) => format!("- Worktree: `{path}`\n"),
            (None, Some(branch)) => format!("- Branch: `{branch}`\n"),
            (None, None) => String::new(),
        };
        let note_line = trimmed_note
            .as_deref()
            .map(|n| format!("- Handoff note from user: {n}\n"))
            .unwrap_or_default();
        let wake_prompt = format!(
            "[Worker Transferred]\n\
             The user transferred an active workspace worker session from **{from_bot_name}** (`{from_bot_id}`) to you.\n\
             - Title: {item_title}\n\
             - Item ID: `{item_id}`\n\
             - Worker Run ID: `{worker_id}`\n\
             - Status: `{status}`\n\
             {conv_line}{worktree_line}{note_line}\
             You now own this worker session. Inspect its recent progress with `worker_inspect`, steer or continue it with `worker_steer` if needed, and briefly acknowledge takeover to the user.",
            item_id = new_item.id,
            worker_id = updated_worker.id,
            status = updated_worker.status.as_str(),
        );
        self.turn_queue.enqueue(QueuedBotTurn::internal_event(
            BotInteractionOrigin::bot_dm(target_bot.id.clone(), None),
            TurnPriority::InteractiveCardWake,
            Some(format!("worker_transfer:{}", updated_worker.id)),
            "worker_transferred",
            wake_prompt,
            "bot_v2_worker_transfer",
        ));

        Ok(WorkerTransferResult {
            worker: updated_worker,
            item: new_item,
            from_bot_id,
            to_bot_id: target_bot.id,
        })
    }

    /// Adopts an existing workspace session into `target_bot_id` as a tracked `BotItem` +
    /// `BotWorkerRun` (in-place, with no wrapper chat) and wakes the target Bot Coordinator.
    /// If the session is already owned by another Bot, seamlessly transfers it to `target_bot_id`.
    pub async fn hand_session_to_bot(
        &self,
        conversation_id: &str,
        target_bot_id: &str,
        title: Option<&str>,
        note: Option<&str>,
    ) -> BotResult<SessionHandToBotResult> {
        let conv_raw = conversation_id.trim();
        let target_id = target_bot_id.trim();
        if conv_raw.is_empty() {
            return Err(BotError::InvalidInput(
                "conversation_id cannot be empty".into(),
            ));
        }
        if target_id.is_empty() {
            return Err(BotError::InvalidInput(
                "target_bot_id cannot be empty".into(),
            ));
        }
        let conv_uuid = Uuid::parse_str(conv_raw).map_err(|err| {
            BotError::InvalidInput(format!("invalid conversation_id `{conv_raw}`: {err}"))
        })?;

        let target_bot = self.homes.get_bot(target_id).await?;
        if target_bot.status == BotStatus::Archived {
            return Err(BotError::InvalidInput(format!(
                "cannot hand session to archived bot `{target_id}`"
            )));
        }

        // If this conversation is already tracked as a non-cancelled Bot worker run:
        // - same Bot (and not handed_over) -> reject as duplicate
        // - different Bot -> transfer directly so the user gets seamless Bot -> Bot handoff
        if let Some(existing) = BotWorkerRunDb::get_by_conversation_id(&self.pool, conv_raw).await?
            && existing.status != BotWorkerStatus::Cancelled
        {
            if existing.bot_id == target_bot.id && existing.status != BotWorkerStatus::HandedOver {
                return Err(BotError::InvalidInput(format!(
                    "session `{conv_raw}` is already managed by bot `{}`",
                    target_bot.name
                )));
            }
            if existing.bot_id != target_bot.id {
                let transferred = self
                    .transfer_worker_to_bot(&existing.id, &target_bot.id, note)
                    .await?;
                return Ok(SessionHandToBotResult {
                    worker: transferred.worker,
                    item: transferred.item,
                    conversation_id: conv_raw.to_string(),
                    target_bot_id: target_bot.id,
                    transferred_from_bot_id: Some(transferred.from_bot_id),
                });
            }
        }

        let session = Session::find_by_id(&self.pool, conv_uuid)
            .await
            .map_err(|err| BotError::Internal(anyhow::anyhow!(err)))?
            .ok_or_else(|| BotError::NotFound(format!("session `{conv_raw}`")))?;
        let workspace = Workspace::find_by_id(&self.pool, session.workspace_id)
            .await
            .ok()
            .flatten();

        let has_active_turn = find_active_turn_id(&self.pool, conv_uuid).await.is_some();
        let worker_status = if has_active_turn {
            BotWorkerStatus::Running
        } else {
            BotWorkerStatus::WaitingForInput
        };
        let progress_phase = if has_active_turn {
            "adopted_running"
        } else {
            "adopted_ready"
        };

        let resolved_title = title
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                session
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .or_else(|| {
                session
                    .initial_prompt
                    .as_deref()
                    .and_then(|p| p.lines().next())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("Workspace session");
        let resolved_title: String = resolved_title.chars().take(120).collect();

        let trimmed_note = note
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let latest_summary = extract_latest_conversation_summary(&self.pool, conv_uuid).await;
        let item_summary = match (&trimmed_note, latest_summary.as_deref()) {
            (Some(note_text), Some(summary)) if !summary.is_empty() => {
                format!("{note_text}\n\n{summary}")
            }
            (Some(note_text), _) => note_text.clone(),
            (None, Some(summary)) if !summary.is_empty() => summary.to_string(),
            _ => session
                .initial_prompt
                .clone()
                .unwrap_or_else(|| resolved_title.clone()),
        };

        let agent_id = session
            .agent_id
            .as_ref()
            .map(|a| a.as_str().to_string())
            .or_else(|| {
                session
                    .executor
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .or_else(|| {
                target_bot
                    .default_agent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "claude_code".to_string());

        let worktree_path = workspace.as_ref().and_then(|w| {
            w.agent_working_dir
                .clone()
                .or_else(|| w.container_ref.clone())
        });
        let git_branch = workspace
            .as_ref()
            .map(|w| w.branch.trim().to_string())
            .filter(|b| !b.is_empty());
        let target_project_id = workspace.as_ref().map(|w| w.project_id.to_string());
        let worktree_strategy = if workspace.as_ref().is_some_and(|w| w.use_worktree) {
            BotWorktreeStrategy::ExistingWorktree
        } else {
            BotWorktreeStrategy::Root
        };

        let item_id = format!("itm_{}", Uuid::new_v4().simple());
        let item = BotItemDb::insert(
            &self.pool,
            NewBotItemRow {
                id: item_id,
                bot_id: target_bot.id.clone(),
                group_id: None,
                parent_item_id: None,
                title: resolved_title.clone(),
                summary: item_summary,
                status: BotItemStatus::Working,
                priority: BotItemPriority::Normal,
                source_kind: BotItemSourceKind::User,
                source_ref: Some(conv_raw.to_string()),
                needs_you_reason: None,
                needs_you_payload: None,
                waiting_until: None,
                waiting_event_topic: None,
            },
        )
        .await?;

        let worker_id = format!("wrk_{}", Uuid::new_v4().simple());
        let worker = BotWorkerRunDb::insert(
            &self.pool,
            NewBotWorkerRunRow {
                id: worker_id,
                item_id: item.id.clone(),
                bot_id: target_bot.id.clone(),
                delegation_run_id: None,
                conversation_id: Some(conv_raw.to_string()),
                role_label: Some(resolved_title.clone()),
                target_environment_id: Some("local".to_string()),
                target_project_id,
                worktree_strategy,
                worktree_path: worktree_path.clone(),
                git_branch: git_branch.clone(),
                agent_id,
                model_id: None,
                status: worker_status,
                progress_phase: Some(progress_phase.to_string()),
            },
        )
        .await?;

        persist_worker_completion_wake(&self.pool, &worker.id, BotWorkerCompletionWake::Always)
            .await;
        register_bot_worker_session(
            conv_uuid,
            target_bot.id.clone(),
            worker.id.clone(),
            Vec::new(),
            Some(PathBuf::from(&target_bot.home_path)),
        );

        let _ = self.event_tx.send(BotHostEvent::BotItemChanged {
            bot_id: target_bot.id.clone(),
            group_id: item.group_id.clone(),
            item_id: item.id.clone(),
            status: item.status,
            version: item.version,
        });
        let _ = self.event_tx.send(BotHostEvent::BotWorkerUpdated {
            bot_id: target_bot.id.clone(),
            item_id: item.id.clone(),
            worker_run_id: worker.id.clone(),
            status: worker.status,
            progress_phase: worker.progress_phase.clone(),
        });

        let worktree_line = match (&worktree_path, &git_branch) {
            (Some(path), Some(branch)) => format!("- Worktree: `{path}` (branch `{branch}`)\n"),
            (Some(path), None) => format!("- Worktree: `{path}`\n"),
            (None, Some(branch)) => format!("- Branch: `{branch}`\n"),
            (None, None) => String::new(),
        };
        let note_line = trimmed_note
            .as_deref()
            .map(|n| format!("- Instruction from user: {n}\n"))
            .unwrap_or_default();
        let state_hint = if has_active_turn {
            "The session currently has an active turn running; you will be notified automatically when it settles."
        } else {
            "The session is idle and ready for you to inspect (`worker_inspect`) or continue (`worker_steer`)."
        };
        let wake_prompt = format!(
            "[Workspace Session Handed To You]\n\
             The user handed an existing workspace session to you as a tracked Worker.\n\
             - Title: {resolved_title}\n\
             - Session: `dimo://conversation/{conv_raw}` (`{conv_raw}`)\n\
             - Item ID: `{item_id}`\n\
             - Worker Run ID: `{worker_id}`\n\
             {worktree_line}{note_line}\
             {state_hint} Review the session context and acknowledge takeover to the user.",
            item_id = item.id,
            worker_id = worker.id,
        );
        self.turn_queue.enqueue(QueuedBotTurn::internal_event(
            BotInteractionOrigin::bot_dm(target_bot.id.clone(), None),
            TurnPriority::InteractiveCardWake,
            Some(format!("session_handoff:{conv_raw}")),
            "session_handed_to_bot",
            wake_prompt,
            "bot_v2_session_hand_to_bot",
        ));

        Ok(SessionHandToBotResult {
            worker,
            item,
            conversation_id: conv_raw.to_string(),
            target_bot_id: target_bot.id,
            transferred_from_bot_id: None,
        })
    }

    /// Wakes the Bot Coordinator in its originating room (`GroupChat` when `item.group_id` is set,
    /// otherwise 1v1 DM) after the user resolves a `NeedsYou` gate on a `BotItem`.
    pub async fn on_needs_you_resolved(
        &self,
        item: &api_types::bot_v2::BotItemRecord,
        decision: &str,
        note: Option<&str>,
    ) {
        bot_reply_router::route_needs_you_resolved(self, item, decision, note).await;
    }
}
