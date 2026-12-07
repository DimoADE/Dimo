use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use agents::{
    AgentId, AgentPermissionResponse, AgentSessionControlsSnapshot, AgentSessionId,
    CancelAgentPromptInput,
    conversation::{
        ConversationAgentConnectionStatus, ConversationError, ConversationEvent,
        ConversationPermissionResponse, ConversationQuestionResponse, ConversationTimelineRow,
    },
};
use chrono::{DateTime, Utc};
use db::models::{
    conversation::{ConversationAgentBindingRecord, ConversationRecord},
    conversation_side_effects::ConversationPermissionRecord,
    conversation_turn::ConversationTurnRecord,
    session::{Session, SessionStatus},
    session_checkpoint::SessionCheckpoint,
};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::{
    ConversationSessionService, is_in_flight_turn_status, parse_agent_connection_id,
    parse_agent_prompt_id, spawn_turn_end_collaboration_cleanup,
};
use crate::{ConversationInputControl, ConversationProjector, ConversationServiceError};

impl ConversationSessionService {
    pub async fn cancel_turn(
        &self,
        conversation_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), ConversationServiceError> {
        self.cancel_turn_inner(conversation_id, reason, None, true)
            .await
    }

    pub(super) async fn cancel_specific_turn(
        &self,
        conversation_id: Uuid,
        expected_turn_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), ConversationServiceError> {
        self.cancel_turn_inner(conversation_id, reason, Some(expected_turn_id), false)
            .await
    }

    async fn cancel_turn_inner(
        &self,
        conversation_id: Uuid,
        reason: Option<String>,
        expected_turn_id: Option<Uuid>,
        cancel_queued_when_idle: bool,
    ) -> Result<(), ConversationServiceError> {
        // Share the exact same per-Conversation critical section as start_turn.
        // Without this, a Workflow can expose its child Conversation as running,
        // receive Pause while the first prompt is still being prepared, and then
        // start a follow-up before the first Turn has committed its active pointer.
        // The two Agent bindings race and the old connection's close event can fail
        // the new Turn. Holding this guard makes Pause an acknowledged boundary:
        // when it returns, any concurrent start has either committed and been
        // cancelled, or never existed.
        let (snapshot, turn_id) = {
            let turn_lock = self.turn_lock(conversation_id).await;
            let _turn_guard = turn_lock.lock().await;
            let snapshot = self.runtime_snapshot(conversation_id).await;
            let pool = &self.ctx.deployment.db().pool;
            let persisted_turn_id = ConversationRecord::find_by_id(pool, conversation_id)
                .await?
                .and_then(|conversation| conversation.active_turn_id);
            let turn_id = persisted_turn_id.or(snapshot.active_turn_id);
            let turn_id = match turn_id {
                Some(turn_id) => ConversationTurnRecord::find_by_id(pool, turn_id)
                    .await?
                    .filter(|turn| is_in_flight_turn_status(&turn.status))
                    .map(|turn| turn.id),
                None => None,
            };
            if let Some(expected) = expected_turn_id
                && turn_id != Some(expected)
            {
                return Ok(());
            }
            if turn_id.is_none() && cancel_queued_when_idle {
                // Optimistic "generating" with no Turn yet: the durable input is
                // queued. Stop must cancel it, or reload shows "queued" forever.
                let inputs = ConversationInputControl::with_publisher(
                    pool.clone(),
                    self.ctx.event_publisher.clone(),
                );
                if let Err(error) = inputs.cancel_queued(conversation_id).await {
                    tracing::warn!(
                        %conversation_id,
                        %error,
                        "failed to cancel queued conversation inputs with no in-flight turn"
                    );
                }
            }
            (snapshot, turn_id)
        };
        if expected_turn_id.is_some() && turn_id.is_none() {
            return Ok(());
        }
        let cancel_target = match (
            snapshot
                .connection_id
                .as_deref()
                .and_then(parse_agent_connection_id),
            snapshot
                .active_prompt_id
                .as_deref()
                .and_then(parse_agent_prompt_id),
        ) {
            (Some(connection_id), Some(prompt_id)) => Some((connection_id, prompt_id)),
            _ => {
                self.ctx
                    .agent_runtime
                    .live_cancel_target(AgentSessionId(conversation_id))
                    .await
            }
        };
        if let Some((connection_id, prompt_id)) = cancel_target {
            if let Err(error) = self
                .ctx
                .agent_runtime
                .cancel_prompt(CancelAgentPromptInput {
                    connection_id,
                    session_id: AgentSessionId(conversation_id),
                    prompt_id,
                })
                .await
            {
                // The runtime may already be dead (auth expiry, crashed process, lost
                // transport). The user's cancel intent must still settle the durable
                // turn locally instead of leaving the composer stuck forever.
                tracing::warn!(
                    %conversation_id,
                    %prompt_id,
                    %error,
                    "Agent prompt cancellation failed; settling turn locally"
                );
            }
        } else {
            // Handshake / session-load retries have no prompt yet. Drop the live
            // connection so Stop aborts `session/new` instead of waiting it out.
            self.drop_live_agent_connection(conversation_id).await;
        }
        let Some(turn_id) = turn_id else {
            return Ok(());
        };
        crate::runtime_events::flush_conversation_persistence(conversation_id).await;
        self.ctx
            .event_publisher
            .flush_conversation(conversation_id)
            .await;
        let settled_here = {
            let turn_lock = self.turn_lock(conversation_id).await;
            let _turn_guard = turn_lock.lock().await;
            let pool = &self.ctx.deployment.db().pool;
            if let Some((_, prompt_id)) = cancel_target
                && let Err(error) =
                    ConversationTurnRecord::set_prompt_id(pool, turn_id, &prompt_id.to_string())
                        .await
            {
                tracing::warn!(
                    %conversation_id,
                    %turn_id,
                    %prompt_id,
                    %error,
                    "failed to persist prompt_id while cancelling turn"
                );
            }
            let still_in_flight = ConversationTurnRecord::find_by_id(pool, turn_id)
                .await?
                .is_some_and(|turn| is_in_flight_turn_status(&turn.status));
            if still_in_flight {
                crate::handoff::settle(pool, turn_id).await?;
                self.void_pending_turn_interactions(conversation_id, turn_id)
                    .await?;
                self.append_event(
                    conversation_id,
                    Some(turn_id),
                    "runtime",
                    ConversationEvent::TurnCancelled {
                        reason: reason.clone(),
                    },
                    Some(format!("turn:{turn_id}:cancelled")),
                )
                .await?;
            }
            if ConversationRecord::find_by_id(pool, conversation_id)
                .await?
                .and_then(|conversation| conversation.active_turn_id)
                == Some(turn_id)
            {
                ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
            }
            still_in_flight
        };
        if settled_here {
            spawn_turn_end_collaboration_cleanup(self.ctx.clone(), conversation_id, false, None);
        }
        self.update_runtime_state(conversation_id, |state| {
            if state.active_turn_id.is_none() || state.active_turn_id == Some(turn_id) {
                state.turn_in_flight = false;
                state.active_turn_id = None;
                state.active_prompt_id = None;
                state.pending_permission_id = None;
                state.pending_question_id = None;
                state.recovery_status = reason;
            }
        })
        .await;
        self.spawn_dispatch_queued_after_bind(conversation_id);
        Ok(())
    }

    /// Read-only atomic preflight check before rewinding a conversation and optionally
    /// restoring workspace files from a Git `CheckpointRef`.
    ///
    /// Aborts with zero partial mutation (neither SQLite/engine state nor the working tree
    /// is touched) if:
    /// - `user_ordinal < 0`,
    /// - the conversation does not exist,
    /// - a turn is currently in flight,
    /// - a turn anchor for `user_ordinal` is missing when turns exist, or
    /// - `restore_files` is `true` and the workspace Git repo or checkpoint commit OID
    ///   cannot be resolved.
    pub async fn preflight_rewind(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        restore_files: bool,
    ) -> Result<(), ConversationServiceError> {
        self.preflight_rewind_with_checkpoint(conversation_id, user_ordinal, restore_files, None)
            .await
    }

    pub async fn preflight_rewind_with_checkpoint(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        restore_files: bool,
        checkpoint_handle: Option<&agents::checkpoint_ref::CheckpointRefHandle>,
    ) -> Result<(), ConversationServiceError> {
        if user_ordinal < 0 {
            return Err(ConversationServiceError::BadRequest(
                "ordinal must be non-negative".into(),
            ));
        }
        let pool = &self.ctx.deployment.db().pool;
        let conversation = ConversationRecord::find_by_id(pool, conversation_id).await?;
        let session = Session::find_by_id(pool, conversation_id).await?;
        let workspace_id = match (&conversation, &session) {
            (Some(conv), _) => conv.workspace_id,
            (None, Some(sess)) => sess.workspace_id,
            (None, None) => {
                return Err(ConversationServiceError::NotFound(
                    "Conversation not found".into(),
                ));
            }
        };

        if let Some(ref conv) = conversation
            && let Some(active_turn_id) = conv.active_turn_id
            && let Some(active_turn) =
                ConversationTurnRecord::find_by_id(pool, active_turn_id).await?
            && is_in_flight_turn_status(&active_turn.status)
        {
            return Err(ConversationServiceError::Conflict(
                "Cannot truncate while a Turn is in flight".into(),
            ));
        }

        let turn_count: i64 =
            sqlx::query_scalar("SELECT COUNT(1) FROM conversation_turns WHERE conversation_id = ?")
                .bind(conversation_id)
                .fetch_one(pool)
                .await?;
        if turn_count > 0 {
            let anchor_exists: i64 = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE conversation_id = ? AND ordinal >= ?)",
            )
            .bind(conversation_id)
            .bind(user_ordinal + 1)
            .fetch_one(pool)
            .await?;
            if anchor_exists == 0 {
                return Err(ConversationServiceError::NotFound(format!(
                    "Turn anchor at ordinal {user_ordinal} not found"
                )));
            }
        }

        if restore_files {
            let worktrees =
                resolve_checkpoint_worktrees(pool, conversation_id, workspace_id).await?;
            let cp = agents::checkpoint_ref::CheckpointRef::new();
            let map_diff_err = |err| match err {
                agents::checkpoint_ref::CheckpointRefError::NotAGitRepository(path) => {
                    ConversationServiceError::BadRequest(format!(
                        "`{}` is not inside a Git repository",
                        path.display()
                    ))
                }
                agents::checkpoint_ref::CheckpointRefError::CheckpointNotFound(name) => {
                    ConversationServiceError::NotFound(format!(
                        "Checkpoint `{name}` was not found"
                    ))
                }
                other => ConversationServiceError::Internal(other.to_string()),
            };

            if let Some(explicit) = checkpoint_handle {
                let mut last_err = None;
                let mut verified = false;
                for (_, worktree) in &worktrees {
                    match cp.diff_summary(worktree, explicit).await {
                        Ok(_) => {
                            verified = true;
                            break;
                        }
                        Err(err) => last_err = Some(err),
                    }
                }
                if !verified && let Some(err) = last_err {
                    return Err(map_diff_err(err));
                }
            } else {
                let target_ord = i32::try_from(user_ordinal).map_err(|_| {
                    ConversationServiceError::BadRequest(format!(
                        "Checkpoint ordinal {user_ordinal} out of range"
                    ))
                })?;
                let allow_unscoped_fallback = worktrees.len() == 1;
                let mut verified_count = 0usize;
                for (repo_id, worktree) in &worktrees {
                    let Some(resolved_handle) = resolve_worktree_checkpoint_handle(
                        pool,
                        &cp,
                        worktree,
                        *repo_id,
                        conversation_id,
                        target_ord,
                        allow_unscoped_fallback,
                    )
                    .await?
                    else {
                        continue;
                    };
                    cp.diff_summary(worktree, &resolved_handle)
                        .await
                        .map_err(map_diff_err)?;
                    verified_count += 1;
                }
                if verified_count == 0 {
                    return Err(ConversationServiceError::NotFound(format!(
                        "Checkpoint ref for ordinal {user_ordinal} not found"
                    )));
                }
            }
        }

        Ok(())
    }

    /// Atomically verifies both the Git checkpoint ref (when `restore_files` is `true`) and
    /// the conversation turn anchor via [`Self::preflight_rewind_with_checkpoint`] before
    /// mutating either the workspace tree or the conversation/engine state.
    pub async fn atomic_rewind_to_turn(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        restore_files: bool,
        checkpoint_handle: Option<agents::checkpoint_ref::CheckpointRefHandle>,
    ) -> Result<Option<agents::checkpoint_ref::GitDiffSummary>, ConversationServiceError> {
        self.atomic_rewind_to_turn_repos(
            conversation_id,
            user_ordinal,
            restore_files,
            checkpoint_handle,
            None,
        )
        .await
    }

    /// Variant of [`Self::atomic_rewind_to_turn`] that optionally scopes git
    /// restoration and checkpoint truncation to specific `repo_ids`.
    pub async fn atomic_rewind_to_turn_repos(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        restore_files: bool,
        checkpoint_handle: Option<agents::checkpoint_ref::CheckpointRefHandle>,
        repo_ids: Option<&[Uuid]>,
    ) -> Result<Option<agents::checkpoint_ref::GitDiffSummary>, ConversationServiceError> {
        // Hold the conversation turn lock across preflight, optional workspace file
        // restoration, and DB truncation so a concurrent turn cannot start or mutate
        // files between preflight and truncate.
        let turn_lock = self.turn_lock(conversation_id).await;
        let _turn_guard = turn_lock.lock().await;

        self.preflight_rewind_with_checkpoint(
            conversation_id,
            user_ordinal,
            restore_files,
            checkpoint_handle.as_ref(),
        )
        .await?;

        let mut inferred_scoped_repos: Option<Vec<Uuid>> = repo_ids
            .filter(|ids| !ids.is_empty())
            .map(|ids| ids.to_vec());

        let summary = if restore_files {
            let pool = &self.ctx.deployment.db().pool;
            let workspace_id = ConversationRecord::find_by_id(pool, conversation_id)
                .await?
                .map(|c| c.workspace_id)
                .or(Session::find_by_id(pool, conversation_id)
                    .await?
                    .map(|s| s.workspace_id))
                .ok_or_else(|| {
                    ConversationServiceError::NotFound("Conversation not found".into())
                })?;
            let all_worktrees =
                resolve_checkpoint_worktrees(pool, conversation_id, workspace_id).await?;
            let worktrees: Vec<(Option<Uuid>, std::path::PathBuf)> =
                if let Some(ids) = inferred_scoped_repos.as_deref() {
                    all_worktrees
                        .into_iter()
                        .filter(|(repo_id, _)| {
                            repo_id.is_some_and(|id| ids.contains(&id))
                        })
                        .collect()
                } else {
                    all_worktrees
                };
            if worktrees.is_empty() {
                return Err(ConversationServiceError::NotFound(
                    "No matching repository worktrees found for rewind".into(),
                ));
            }
            let cp = agents::checkpoint_ref::CheckpointRef::new();
            let diff = if let Some(ref handle) = checkpoint_handle {
                let mut target_repo_id = worktrees[0].0;
                let mut target_worktree = &worktrees[0].1;
                if worktrees.len() > 1 {
                    for (repo_id, worktree) in &worktrees {
                        if cp.diff_summary(worktree, handle).await.is_ok() {
                            target_repo_id = *repo_id;
                            target_worktree = worktree;
                            break;
                        }
                    }
                    if inferred_scoped_repos.is_none()
                        && let Some(repo_id) = target_repo_id
                    {
                        inferred_scoped_repos = Some(vec![repo_id]);
                    }
                }
                cp.restore(target_worktree, handle)
                    .await
                    .map_err(|err| ConversationServiceError::Internal(err.to_string()))?
            } else {
                let target_ord = i32::try_from(user_ordinal).map_err(|_| {
                    ConversationServiceError::BadRequest(format!(
                        "Checkpoint ordinal {user_ordinal} out of range"
                    ))
                })?;
                let allow_unscoped_fallback = worktrees.len() == 1 && inferred_scoped_repos.is_none();
                let mut combined = agents::checkpoint_ref::GitDiffSummary::default();
                let mut restored_any = false;
                for (repo_id, worktree) in &worktrees {
                    let Some(resolved_handle) = resolve_worktree_checkpoint_handle(
                        pool,
                        &cp,
                        worktree,
                        *repo_id,
                        conversation_id,
                        target_ord,
                        allow_unscoped_fallback,
                    )
                    .await?
                    else {
                        continue;
                    };
                    let member_diff = cp
                        .restore(worktree, &resolved_handle)
                        .await
                        .map_err(|err| ConversationServiceError::Internal(err.to_string()))?;
                    combined.files_changed += member_diff.files_changed;
                    combined.insertions += member_diff.insertions;
                    combined.deletions += member_diff.deletions;
                    combined.restored_files.extend(member_diff.restored_files);
                    combined.removed_files.extend(member_diff.removed_files);
                    restored_any = true;
                }
                if !restored_any {
                    return Err(ConversationServiceError::NotFound(format!(
                        "Checkpoint ref for ordinal {user_ordinal} not found"
                    )));
                }
                combined
            };
            Some(diff)
        } else {
            None
        };

        self.truncate_to_turn_locked(
            conversation_id,
            user_ordinal,
            inferred_scoped_repos.as_deref(),
        )
        .await?;
        Ok(summary)
    }

    /// Reset-to-here: truncate the conversation back to *before* the user turn at
    /// `ordinal` — delete that turn and everything after it (events, turns,
    /// checkpoints) and rebuild the projection — so the caller can re-send that
    /// message in its original position. The optional workspace file rollback is the
    /// caller's separate concern (it must run before this, while the ordinal's
    /// checkpoint still exists).
    pub async fn truncate_to_turn(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
    ) -> Result<(), ConversationServiceError> {
        // Serialize against start_turn / cancel_turn on the same conversation.
        let turn_lock = self.turn_lock(conversation_id).await;
        let _turn_guard = turn_lock.lock().await;
        self.truncate_to_turn_locked(conversation_id, user_ordinal, None)
            .await
    }

    async fn truncate_to_turn_locked(
        &self,
        conversation_id: Uuid,
        user_ordinal: i64,
        scoped_repo_ids: Option<&[Uuid]>,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        // Reject truncation while a Turn is in flight; the pending Turn's
        // history and binding are still being established.
        let conversation = ConversationRecord::find_by_id(pool, conversation_id)
            .await?
            .ok_or_else(|| ConversationServiceError::NotFound("Conversation not found".into()))?;
        if let Some(active_turn_id) = conversation.active_turn_id
            && let Some(active_turn) =
                ConversationTurnRecord::find_by_id(pool, active_turn_id).await?
            && is_in_flight_turn_status(&active_turn.status)
        {
            return Err(ConversationServiceError::Conflict(
                "Cannot truncate while a Turn is in flight".into(),
            ));
        }
        if user_ordinal < 0 {
            return Err(ConversationServiceError::BadRequest(
                "ordinal must be non-negative".into(),
            ));
        }
        let lease = crate::checkpoint_safety::CheckpointRollbackSafety::acquire_rollback_lease(
            pool,
            conversation.workspace_id,
            &format!("truncate:{conversation_id}"),
        )
        .await
        .map_err(|err| match err {
            crate::checkpoint_safety::RollbackSafetyError::Database(db_err) => {
                ConversationServiceError::from(db_err)
            }
            other => ConversationServiceError::Conflict(other.to_string()),
        })?;

        let truncate_result: Result<(), ConversationServiceError> = async {
            let _ = crate::ensure_legacy_jsonl_migrated_on_pool(pool, conversation_id).await?;
            let turn_ordinal = user_ordinal + 1;
            let turn_count: i64 = sqlx::query_scalar(
                "SELECT COUNT(1) FROM conversation_turns WHERE conversation_id = ?",
            )
            .bind(conversation_id)
            .fetch_one(pool)
            .await?;
            if turn_count > 0 {
                let anchor_exists: i64 = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE conversation_id = ? AND ordinal >= ?)",
                )
                .bind(conversation_id)
                .bind(turn_ordinal)
                .fetch_one(pool)
                .await?;
                if anchor_exists == 0 {
                    return Err(ConversationServiceError::NotFound(format!(
                        "Turn anchor at ordinal {user_ordinal} not found"
                    )));
                }
            }
            // For live NativeEngine sessions (e.g. Codex `thread/rollback`), attempt
            // coordinated upstream turn rollback first when keeping at least one turn
            // (`user_ordinal > 0`). If the bound engine does not support turn-count
            // rollback or we are rewinding before Turn 1, detach before truncating the
            // control log so the old session cannot replay deleted messages.
            let turns_to_drop = u32::try_from(turn_count.saturating_sub(user_ordinal).max(1))
                .unwrap_or(u32::MAX);
            let native_rolled_back = if user_ordinal > 0
                && self
                    .ctx
                    .agent_runtime
                    .has_bound_acp_session(AgentSessionId(conversation_id))
                    .await
            {
                let checkpoint_commit = resolve_truncate_checkpoint_commit(
                    pool,
                    conversation.workspace_id,
                    conversation_id,
                    user_ordinal,
                    scoped_repo_ids,
                )
                .await?;
                let git_ref = i32::try_from(user_ordinal).ok().map(|ord| {
                    agents::checkpoint_ref::CheckpointRef::ref_name(conversation_id, ord)
                });
                match self
                    .ctx
                    .agent_runtime
                    .rollback_turns(
                        AgentSessionId(conversation_id),
                        turns_to_drop,
                        None,
                        git_ref,
                        checkpoint_commit,
                    )
                    .await
                {
                    Ok(()) => true,
                    Err(error) => {
                        tracing::warn!(
                            %conversation_id,
                            user_ordinal,
                            turns_to_drop,
                            %error,
                            "native turn rollback failed; detaching agent session instead"
                        );
                        false
                    }
                }
            } else {
                false
            };
            if !native_rolled_back {
                self.detach_agent_session(conversation_id).await?;
            }

            // Cancel queued follow-up inputs so stale prompts authored against the
            // discarded suffix do not auto-dispatch after rewind/truncate.
            if let Err(error) = crate::ConversationInputControl::with_publisher(
                pool.clone(),
                self.ctx.event_publisher.clone(),
            )
            .cancel_queued(conversation_id)
            .await
            {
                tracing::warn!(
                    %conversation_id,
                    %error,
                    "failed to cancel queued conversation inputs during truncate"
                );
            }

            // `user_ordinal` is the 0-based user-message index (same basis as the checkpoint
            // ordinal / `reset_agent_session_to_checkpoint`). `conversation_turns.ordinal`
            // is 1-based (created via `MAX(ordinal)+1`), so the turn to reset *from* is
            // `user_ordinal + 1`; checkpoints share the 0-based basis.
            ConversationProjector::truncate_to_turn_ordinal(pool, conversation_id, turn_ordinal)
                .await?;
            delete_checkpoints_from_ordinal(pool, conversation_id, user_ordinal, scoped_repo_ids)
                .await?;
            ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
            // The live projector cursor may now point beyond the truncated event log.
            // Invalidate it at the mutation boundary so the next committed event seeds a
            // fresh projector from its actual predecessor sequence.
            self.ctx
                .row_projectors
                .lock()
                .await
                .remove(&conversation_id);

            self.update_runtime_state(conversation_id, |state| {
                state.active_turn_id = None;
                state.active_prompt_id = None;
                state.pending_permission_id = None;
                state.pending_question_id = None;
                state.turn_in_flight = false;
                state.pending_user_message = None;
            })
            .await;
            if !native_rolled_back {
                self.record_agent_binding_recovered(
                    conversation_id,
                    agents::SessionRecoveryStrategy::Rebound,
                    None,
                )
                .await?;
            }
            let last_sequence =
                db::models::conversation_event::ConversationEventRecord::max_sequence(
                    pool,
                    conversation_id,
                )
                .await?;
            self.ctx
                .event_publisher
                .publish_reset(conversation_id, last_sequence)
                .await;

            Ok(())
        }
        .await;

        if let Err(error) = lease.release().await {
            tracing::warn!(
                %conversation_id,
                user_ordinal,
                %error,
                "failed to release checkpoint rollback lease"
            );
        }
        truncate_result
    }

    pub async fn interrupt_orphaned_turn(
        &self,
        conversation_id: Uuid,
    ) -> Result<bool, ConversationServiceError> {
        self.reclaim_dead_in_flight_turn(conversation_id).await
    }

    /// Settle an in-flight Turn whose Agent process is gone so follow-up can
    /// dispatch. Handshake still has a live process and no ACP mapping yet —
    /// that is not a zombie and must not be failed.
    pub(super) async fn reclaim_dead_in_flight_turn(
        &self,
        conversation_id: Uuid,
    ) -> Result<bool, ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let Some(conversation) = ConversationRecord::find_by_id(pool, conversation_id).await?
        else {
            return Ok(false);
        };
        let Some(turn_id) = conversation.active_turn_id else {
            return Ok(false);
        };
        let Some(turn) = ConversationTurnRecord::find_by_id(pool, turn_id).await? else {
            return Ok(false);
        };
        if turn.status == "pending" && crate::continuation::preparing(conversation_id) {
            // A reserved Turn may still be preparing history, hooks or session/new.
            return Ok(false);
        }
        if !is_zombie_in_flight_turn(
            is_in_flight_turn_status(&turn.status),
            self.ctx
                .agent_runtime
                .has_bound_acp_session(AgentSessionId(conversation_id))
                .await,
            self.ctx
                .agent_runtime
                .has_live_agent_process(AgentSessionId(conversation_id))
                .await,
        ) {
            return Ok(false);
        }

        if turn_predates_this_host(turn.created_at) {
            self.interrupt_in_flight_turn(turn.conversation_id, turn.id)
                .await?;
            return Ok(true);
        }

        self.fail_dead_in_flight_turn(turn.conversation_id, turn.id)
            .await?;
        Ok(true)
    }

    pub(crate) async fn void_pending_turn_interactions(
        &self,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let permissions = ConversationPermissionRecord::list_for_turn(pool, turn_id).await?;
        for permission in permissions.into_iter().filter(|p| p.status == "pending") {
            self.append_event(
                conversation_id,
                Some(turn_id),
                "runtime",
                ConversationEvent::PermissionResponded {
                    permission_id: permission.permission_id.clone(),
                    response: ConversationPermissionResponse {
                        response: AgentPermissionResponse::Cancelled,
                        auto: true,
                    },
                },
                Some(format!(
                    "recovery:permission-cancelled:{}",
                    permission.permission_id
                )),
            )
            .await?;
        }

        let side_rows = ConversationProjector::persisted_side_rows(pool, conversation_id).await?;
        for entry in side_rows {
            if let ConversationTimelineRow::QuestionRequest {
                request,
                response: None,
            } = entry.row
            {
                self.append_event(
                    conversation_id,
                    Some(turn_id),
                    "runtime",
                    ConversationEvent::QuestionResponded {
                        question_id: request.question_id.clone(),
                        response: ConversationQuestionResponse {
                            answer: "cancelled".to_string(),
                            content: None,
                        },
                    },
                    Some(format!(
                        "conversation:{conversation_id}:question:{}:responded",
                        request.question_id
                    )),
                )
                .await?;
            }
        }
        Ok(())
    }

    async fn fail_dead_in_flight_turn(
        &self,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        crate::handoff::settle(pool, turn_id).await?;
        self.void_pending_turn_interactions(conversation_id, turn_id)
            .await?;
        let agent_id = Session::find_by_id(pool, conversation_id)
            .await?
            .and_then(|session| session.agent_id);
        self.append_event(
            conversation_id,
            Some(turn_id),
            "runtime",
            ConversationEvent::TurnFailed {
                error: ConversationError::new(
                    "Agent connection closed before the turn completed.",
                    Some("connection_closed".into()),
                    None,
                )
                .with_cached_plan_usage(agent_id.as_ref()),
            },
            Some(format!("turn:{turn_id}:connection_closed")),
        )
        .await?;
        ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
        spawn_turn_end_collaboration_cleanup(self.ctx.clone(), conversation_id, false, None);
        self.drop_live_agent_connection(conversation_id).await;
        self.update_runtime_state(conversation_id, |state| {
            state.turn_in_flight = false;
            state.active_turn_id = None;
            state.active_prompt_id = None;
            state.pending_permission_id = None;
            state.pending_question_id = None;
            state.recovery_status = Some("connection_closed".to_string());
        })
        .await;
        Ok(())
    }

    async fn interrupt_in_flight_turn(
        &self,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        crate::handoff::settle(pool, turn_id).await?;
        self.void_pending_turn_interactions(conversation_id, turn_id)
            .await?;
        self.append_event(
            conversation_id,
            Some(turn_id),
            "runtime",
            ConversationEvent::TurnInterrupted {
                reason: Some("会话在生成过程中因应用重启而中断".to_string()),
            },
            Some(format!("recovery:turn-interrupted:{turn_id}")),
        )
        .await?;
        ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
        spawn_turn_end_collaboration_cleanup(self.ctx.clone(), conversation_id, false, None);
        self.forget_conversation_runtime(conversation_id).await;
        Ok(())
    }

    pub async fn close_conversation(
        &self,
        conversation_id: Uuid,
        reason: Option<String>,
    ) -> Result<(), ConversationServiceError> {
        let turn_lock = self.turn_lock(conversation_id).await;
        let _turn_guard = turn_lock.lock().await;
        let pool = &self.ctx.deployment.db().pool;
        if let Some(conversation) = ConversationRecord::find_by_id(pool, conversation_id).await?
            && let Some(turn_id) = conversation.active_turn_id
            && let Some(turn) = ConversationTurnRecord::find_by_id(pool, turn_id).await?
            && is_in_flight_turn_status(&turn.status)
        {
            self.void_pending_turn_interactions(conversation_id, turn.id)
                .await?;
            self.append_event(
                conversation_id,
                Some(turn.id),
                "runtime",
                ConversationEvent::TurnCancelled {
                    reason: reason.clone(),
                },
                Some(format!("turn:{}:cancelled", turn.id)),
            )
            .await?;
            crate::handoff::settle(pool, turn.id).await?;
            ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
        }
        let inputs = crate::ConversationInputControl::with_publisher(
            pool.clone(),
            self.ctx.event_publisher.clone(),
        );
        if let Err(error) = inputs.cancel_queued(conversation_id).await {
            tracing::warn!(
                %conversation_id,
                %error,
                "failed to cancel queued conversation inputs while closing conversation"
            );
        }
        if let Err(error) = inputs.cancel_scheduled_delayed(conversation_id).await {
            tracing::warn!(
                %conversation_id,
                %error,
                "failed to cancel scheduled delayed conversation inputs while closing conversation"
            );
        }
        self.append_event(
            conversation_id,
            None,
            "runtime",
            ConversationEvent::AgentConnectionStatusChanged {
                status: ConversationAgentConnectionStatus::Closed,
                message: None,
                bound: false,
            },
            None,
        )
        .await?;
        ConversationRecord::update_status(
            &self.ctx.deployment.db().pool,
            conversation_id,
            SessionStatus::Done,
        )
        .await?;
        self.update_runtime_state(conversation_id, |state| {
            state.turn_in_flight = false;
            state.active_turn_id = None;
            state.active_prompt_id = None;
            state.pending_permission_id = None;
            state.pending_question_id = None;
            state.connection_status = Some("closed".to_string());
            state.recovery_status = reason;
        })
        .await;
        // Release the ACP child, keepalive registration, and hosted terminals before
        // forgetting maps. Close previously only dropped in-memory coordination, so
        // the agent process kept running until process exit.
        self.drop_live_agent_connection(conversation_id).await;
        // Drop this conversation's in-memory coordination state now that it is closed.
        // Without this, both maps leaked one entry per conversation ever opened — the
        // whole codebase had no `remove` on either (架构报告 recovery). The closed
        // status is authoritative in the event log + SessionStatus, not these maps.
        self.forget_conversation_runtime(conversation_id).await;
        Ok(())
    }

    /// Reconcile turns orphaned by the previous process lifecycle (startup recovery,
    /// ADR-0001). Drives orphaned in-flight turns to **Interrupted**, voids pending
    /// interactions, and enqueues automatic restart continuations for eligible
    /// conversations (dispatched immediately afterward by `dispatch_queued_inputs`).
    /// Returns the number of turns recovered.
    pub async fn recover_interrupted_turns(&self) -> Result<usize, ConversationServiceError> {
        note_host_lifetime();
        let pool = &self.ctx.deployment.db().pool;
        crate::handoff::recover(pool).await?;
        let inputs = ConversationInputControl::with_publisher(
            pool.clone(),
            self.ctx.event_publisher.clone(),
        );
        let released_claims = inputs.recover_orphaned_unsubmitted_claims().await?;
        if released_claims > 0 {
            tracing::info!(
                released_claims,
                "released orphaned unsubmitted input claims"
            );
        }
        if let Err(error) = self.recover_orphaned_connecting_conversations().await {
            tracing::warn!(
                %error,
                "startup recovery: failed to reconcile orphaned connecting conversations"
            );
        }
        let in_flight = ConversationTurnRecord::list_in_flight(pool).await?;
        if in_flight.is_empty() {
            return Ok(0);
        }

        let count = in_flight.len();
        tracing::info!(
            count,
            "startup recovery: marking orphaned in-flight turns as interrupted"
        );

        let mut recovered = 0usize;
        let mut failed = 0usize;
        let mut settled_turns = Vec::with_capacity(in_flight.len());
        for turn in in_flight {
            let turn_lock = self.turn_lock(turn.conversation_id).await;
            let _turn_guard = turn_lock.lock().await;
            let still_in_flight = ConversationTurnRecord::find_by_id(pool, turn.id)
                .await?
                .is_some_and(|current| is_in_flight_turn_status(&current.status));
            if !still_in_flight {
                continue;
            }
            if self
                .conversation_has_live_host_activity(turn.conversation_id)
                .await
            {
                tracing::info!(
                    conversation_id = %turn.conversation_id,
                    turn_id = %turn.id,
                    "startup recovery: skipping live in-flight turn owned by current host"
                );
                continue;
            }
            let had_pending_user_interaction = self
                .turn_had_pending_user_interaction(&turn)
                .await
                .unwrap_or(true);
            match self
                .interrupt_in_flight_turn(turn.conversation_id, turn.id)
                .await
            {
                Ok(()) => {
                    recovered += 1;
                    settled_turns.push(super::restart_continuation::SettledInterruptedTurn {
                        turn,
                        had_pending_user_interaction,
                    });
                }
                Err(error) => {
                    failed += 1;
                    tracing::error!(
                        conversation_id = %turn.conversation_id,
                        turn_id = %turn.id,
                        %error,
                        "startup crash-recovery failed for one turn"
                    );
                }
            }
        }
        if failed > 0 {
            tracing::error!(
                recovered,
                failed,
                "startup crash-recovery left orphaned in-flight turns; they will be interrupted when next opened"
            );
        }
        if let Err(error) = self.enqueue_restart_continuations(&settled_turns).await {
            tracing::warn!(%error, "startup recovery: failed to schedule automatic restart continuations");
        }

        Ok(recovered)
    }

    async fn conversation_has_live_host_activity(&self, conversation_id: Uuid) -> bool {
        let session_id = AgentSessionId(conversation_id);
        self.ctx
            .agent_runtime
            .has_live_agent_process(session_id)
            .await
            || self
                .ctx
                .agent_runtime
                .live_connection_id(session_id)
                .await
                .is_some()
            || self.runtime_snapshot(conversation_id).await.turn_in_flight
    }

    async fn recover_orphaned_connecting_conversations(
        &self,
    ) -> Result<usize, ConversationServiceError> {
        reconcile_orphaned_connecting_conversations_with_skip(
            &self.ctx.deployment.db().pool,
            Some(self.ctx.event_publisher.as_ref()),
            |conversation_id| self.conversation_has_live_host_activity(conversation_id),
        )
        .await
    }
    /// Remove a conversation's entries from the in-memory coordination maps (turn
    /// locks, runtime state, and the cached incremental row projector).
    ///
    /// The turn lock is only pruned when nobody still holds a clone of it. Removing
    /// a referenced lock lets a concurrent `start_turn` / `dispatch_next_queued_input`
    /// `or_insert` a *second* mutex for the same conversation, after which both tasks
    /// believe they hold exclusive access — the very double in-flight Turn the lock
    /// exists to prevent (ADR-0061 §4.2, CONTEXT.md "In-flight turn").
    pub(crate) async fn drop_live_agent_connection(&self, conversation_id: Uuid) {
        let from_state = self
            .runtime_snapshot(conversation_id)
            .await
            .connection_id
            .as_deref()
            .and_then(parse_agent_connection_id);
        let from_runtime = self
            .ctx
            .agent_runtime
            .live_connection_id(AgentSessionId(conversation_id))
            .await;
        let mut connection_ids = Vec::with_capacity(2);
        if let Some(conn_id) = from_state {
            connection_ids.push(conn_id);
        }
        if let Some(conn_id) = from_runtime
            && !connection_ids.contains(&conn_id)
        {
            connection_ids.push(conn_id);
        }
        for connection_id in connection_ids {
            agents::transcript_target::release(connection_id);
            if let Err(error) = self
                .ctx
                .agent_runtime
                .discard_connection(connection_id)
                .await
            {
                tracing::warn!(
                    %conversation_id,
                    %connection_id,
                    %error,
                    "failed to drop Agent connection while reloading or cancelling"
                );
            }
        }
        let session_id = AgentSessionId(conversation_id);
        let _ = self
            .ctx
            .agent_runtime
            .set_session_keepalive(session_id, false)
            .await;
        agents::terminal::agent_terminal_registry()
            .release_all_for_session(session_id)
            .await;
        crate::linked_directories::clear_linked_projects_fingerprint(conversation_id);
        self.update_runtime_state(conversation_id, |state| {
            state.connection_id = None;
            state.active_prompt_id = None;
            state.pending_permission_id = None;
            state.pending_question_id = None;
            state.connection_status = Some("closed".to_string());
        })
        .await;
    }

    pub(super) async fn forget_conversation_runtime(&self, conversation_id: Uuid) {
        super::clear_pending_workspace_switch(conversation_id);
        crate::linked_directories::clear_linked_projects_fingerprint(conversation_id);
        self.ctx.input_edit_locks.clear_conversation(conversation_id);
        self.prune_turn_lock(conversation_id).await;
        self.ctx
            .runtime_states
            .lock()
            .await
            .remove(&conversation_id);
        self.ctx
            .row_projectors
            .lock()
            .await
            .remove(&conversation_id);
    }

    async fn prune_turn_lock(&self, conversation_id: Uuid) {
        prune_unreferenced_turn_lock(&mut *self.ctx.turn_locks.lock().await, conversation_id);
    }

    pub(super) async fn turn_is_still_in_flight(
        &self,
        conversation_id: Uuid,
        turn_id: Uuid,
    ) -> Result<bool, ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        let Some(turn) = ConversationTurnRecord::find_by_id(pool, turn_id).await? else {
            return Ok(false);
        };
        if !is_in_flight_turn_status(&turn.status) {
            return Ok(false);
        }
        let active = ConversationRecord::find_by_id(pool, conversation_id)
            .await?
            .and_then(|conversation| conversation.active_turn_id);
        Ok(active == Some(turn_id))
    }

    pub async fn rebind_session(
        &self,
        conversation_id: Uuid,
    ) -> Result<AgentSessionControlsSnapshot, ConversationServiceError> {
        let preparation = crate::continuation::preparation_lock(conversation_id);
        let _preparation_guard = preparation.lock().await;
        let controls = {
            let turn_lock = self.turn_lock(conversation_id).await;
            let _turn_guard = turn_lock.lock().await;
            self.interrupt_orphaned_turn(conversation_id).await?;
            let conversation =
                ConversationRecord::find_by_id(&self.ctx.deployment.db().pool, conversation_id)
                    .await?
                    .ok_or_else(|| {
                        ConversationServiceError::NotFound(format!(
                            "Conversation {conversation_id} not found"
                        ))
                    })?;
            if let Some(active_turn_id) = conversation.active_turn_id {
                let pool = &self.ctx.deployment.db().pool;
                if let Some(active_turn) =
                    ConversationTurnRecord::find_by_id(pool, active_turn_id).await?
                    && active_turn.status == "blocked"
                {
                    if super::turn_is_auth_blocked(pool, active_turn_id).await? {
                        ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
                    } else {
                        self.void_pending_turn_interactions(conversation_id, active_turn_id)
                            .await?;
                        self.append_event(
                            conversation_id,
                            Some(active_turn_id),
                            "host",
                            ConversationEvent::TurnCancelled {
                                reason: Some("Session rebound".to_string()),
                            },
                            Some(format!("turn:{active_turn_id}:rebind_cancelled")),
                        )
                        .await?;
                        ConversationRecord::update_active_turn(pool, conversation_id, None).await?;
                    }
                    self.update_runtime_state(conversation_id, |state| {
                        state.turn_in_flight = false;
                        state.active_turn_id = None;
                        state.active_prompt_id = None;
                        state.pending_permission_id = None;
                        state.pending_question_id = None;
                    })
                    .await;
                }
            }
            let conversation =
                ConversationRecord::find_by_id(&self.ctx.deployment.db().pool, conversation_id)
                    .await?
                    .ok_or_else(|| {
                        ConversationServiceError::NotFound(format!(
                            "Conversation {conversation_id} not found"
                        ))
                    })?;
            super::ensure_conversation_has_no_in_flight_turn(
                &self.ctx.deployment.db().pool,
                &conversation,
            )
            .await?;
            self.detach_agent_session(conversation_id).await?;
            self.record_agent_binding_recovered(
                conversation_id,
                agents::SessionRecoveryStrategy::Rebound,
                None,
            )
            .await?;
            self.ensure_session_controls_locked(conversation_id, None)
                .await?
        };
        self.spawn_dispatch_queued_after_bind(conversation_id);
        Ok(controls)
    }

    /// Release execution while retaining the native generation for a future return.
    pub(super) async fn release_agent_session_for_switch(
        &self,
        conversation_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let pool = &self.ctx.deployment.db().pool;
        crate::runtime_events::flush_conversation_persistence(conversation_id).await;
        self.ctx
            .event_publisher
            .flush_conversation(conversation_id)
            .await;
        self.drop_live_agent_connection(conversation_id).await;
        self.forget_conversation_runtime(conversation_id).await;
        let _ = sqlx::query("UPDATE conversation_agent_bindings SET connection_id = NULL WHERE id = (SELECT active_agent_binding_id FROM sessions WHERE id = ?)")
            .bind(conversation_id).execute(pool).await?;
        Ok(())
    }

    /// Prepare a session for moving to another workspace. Rejects while a turn or
    /// background Agent task is active, drops any live Agent connection, and clears
    /// unprompted pre-bound ACP state so the session opens cleanly in the new root.
    pub async fn prepare_workspace_switch(
        &self,
        conversation_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        let preparation = crate::continuation::preparation_lock(conversation_id);
        let _preparation_guard = preparation.lock().await;
        self.interrupt_orphaned_turn(conversation_id).await?;

        let pool = &self.ctx.deployment.db().pool;
        if let Some(conversation) = ConversationRecord::find_by_id(pool, conversation_id).await?
            && let Some(active_turn_id) = conversation.active_turn_id
            && let Some(active_turn) =
                ConversationTurnRecord::find_by_id(pool, active_turn_id).await?
            && is_in_flight_turn_status(&active_turn.status)
        {
            return Err(ConversationServiceError::Conflict(
                "Cannot switch workspace while a turn is running".into(),
            ));
        }
        if self
            .runtime_snapshot(conversation_id)
            .await
            .active_turn_id
            .is_some()
        {
            return Err(ConversationServiceError::Conflict(
                "Cannot switch workspace while a turn is running".into(),
            ));
        }
        if let Ok(controls) = self
            .ctx
            .agent_runtime
            .session_controls_snapshot(agents::AgentSessionId(conversation_id))
            .await
            && controls
                .async_tasks
                .iter()
                .any(|task| !agents::async_tasks::async_task_state_is_terminal(&task.state))
        {
            return Err(ConversationServiceError::Conflict(
                "Stop background Agent tasks before switching workspace".into(),
            ));
        }

        super::workspace_switch::clear_pending_workspace_switch(conversation_id);
        self.release_agent_session_for_switch(conversation_id)
            .await?;

        let has_turns = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM conversation_turns WHERE conversation_id = ?)",
        )
        .bind(conversation_id)
        .fetch_one(pool)
        .await?;

        if !has_turns {
            ConversationAgentBindingRecord::invalidate_active(
                pool,
                conversation_id,
                "workspace_switch",
            )
            .await?;
            sqlx::query(
                r#"UPDATE sessions
                   SET external_session_id = NULL,
                       active_agent_binding_id = NULL,
                       binding_revision = binding_revision + 1,
                       updated_at = datetime('now', 'subsec')
                   WHERE id = ?"#,
            )
            .bind(conversation_id)
            .execute(pool)
            .await?;
        }
        Ok(())
    }

    /// Rebind abandons this native generation; keeping its ID is evidence only.
    pub(super) async fn detach_agent_session(
        &self,
        conversation_id: Uuid,
    ) -> Result<(), ConversationServiceError> {
        self.release_agent_session_for_switch(conversation_id)
            .await?;
        ConversationAgentBindingRecord::invalidate_active(
            &self.ctx.deployment.db().pool,
            conversation_id,
            "rebind",
        )
        .await?;
        Ok(())
    }

    pub(super) async fn record_agent_binding_recovered(
        &self,
        conversation_id: Uuid,
        strategy: agents::SessionRecoveryStrategy,
        continues_from: Option<String>,
    ) -> Result<(), ConversationServiceError> {
        self.append_event(
            conversation_id,
            None,
            "runtime",
            ConversationEvent::AgentBindingRecovered {
                strategy,
                continues_from,
            },
            None,
        )
        .await?;
        Ok(())
    }
}

/// Handshake has a live process and no ACP mapping yet. A leftover running
/// Turn with neither mapping nor process can never complete — follow-up must
/// settle it instead of queueing behind a ghost.
pub(super) fn is_zombie_in_flight_turn(
    turn_is_in_flight: bool,
    has_bound_acp_session: bool,
    has_live_agent_process: bool,
) -> bool {
    turn_is_in_flight && !has_bound_acp_session && !has_live_agent_process
}

pub(super) fn host_started_at() -> DateTime<Utc> {
    static STARTED: OnceLock<DateTime<Utc>> = OnceLock::new();
    *STARTED.get_or_init(Utc::now)
}

fn note_host_lifetime() {
    let _ = host_started_at();
}

pub(super) fn turn_predates_this_host(created_at: DateTime<Utc>) -> bool {
    created_at < host_started_at()
}

/// Drop a conversation's turn mutex only when the map holds its last reference.
///
/// The map itself owns one strong reference; anything above that is a live guard
/// holder. Evicting a referenced mutex lets the next `or_insert` mint a second one
/// for the same conversation, so two tasks can hold "the" turn lock at once.
pub(super) fn prune_unreferenced_turn_lock(
    locks: &mut HashMap<Uuid, Arc<Mutex<()>>>,
    conversation_id: Uuid,
) {
    if locks
        .get(&conversation_id)
        .is_some_and(|lock| Arc::strong_count(lock) == 1)
    {
        locks.remove(&conversation_id);
    }
}

pub(super) fn resume_external_session_id(
    known_id: Option<String>,
    has_live_bound_acp_session: bool,
) -> Option<String> {
    known_id
        .filter(|id| !is_placeholder_acp_session_id(id))
        .filter(|_| !has_live_bound_acp_session)
}

fn is_placeholder_acp_session_id(id: &str) -> bool {
    agents::is_placeholder_acp_session_id(id)
}

pub(super) fn restorable_agent_binding<'a>(
    bindings: &'a [ConversationAgentBindingRecord],
    agent_id: &AgentId,
) -> Option<&'a ConversationAgentBindingRecord> {
    // An invalidated generation is a recovery barrier even when its native ID
    // is retained. Never fall back to an older generation after rebind.
    let latest_for_agent = bindings
        .iter()
        .rev()
        .find(|binding| binding.agent_id == *agent_id)?;
    if !latest_for_agent.resume_allowed {
        return None;
    }
    latest_for_agent
        .acp_session_id
        .as_deref()
        .filter(|id| !is_placeholder_acp_session_id(id))?;
    Some(latest_for_agent)
}

pub(super) fn known_acp_session_id(
    latest_binding: Option<&ConversationAgentBindingRecord>,
    persisted_session: Option<&Session>,
    agent_id: &AgentId,
) -> Option<String> {
    if latest_binding
        .is_some_and(|binding| binding.agent_id == *agent_id && !binding.resume_allowed)
    {
        return None;
    }
    latest_binding
        .filter(|binding| binding.agent_id == *agent_id && binding.resume_allowed)
        .and_then(|binding| binding.acp_session_id.clone())
        .filter(|id| !is_placeholder_acp_session_id(id))
        .or_else(|| {
            persisted_session
                .filter(|session| {
                    session
                        .agent_id
                        .as_ref()
                        .is_some_and(|persisted_id| persisted_id == agent_id)
                })
                .and_then(|session| session.external_session_id.clone())
                .filter(|id| !is_placeholder_acp_session_id(id))
        })
}

#[cfg(test)]
pub(super) async fn reconcile_orphaned_connecting_conversations_in_pool(
    pool: &sqlx::SqlitePool,
    publisher: Option<&dyn super::ConversationEventPublisher>,
) -> Result<usize, ConversationServiceError> {
    reconcile_orphaned_connecting_conversations_with_skip(pool, publisher, |_| async { false })
        .await
}

pub(super) async fn reconcile_orphaned_connecting_conversations_with_skip<F, Fut>(
    pool: &sqlx::SqlitePool,
    publisher: Option<&dyn super::ConversationEventPublisher>,
    is_live: F,
) -> Result<usize, ConversationServiceError>
where
    F: Fn(Uuid) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let candidates: Vec<Uuid> = sqlx::query_scalar(
        r#"SELECT DISTINCT r.conversation_id
           FROM conversation_timeline_rows r
           LEFT JOIN sessions s ON s.id = r.conversation_id
           WHERE r.deleted_sequence IS NULL
             AND COALESCE(s.status, '') NOT IN ('done', 'archived')
             AND s.deleted_at IS NULL
             AND (
                 r.row_id = 'notice:agent-connection-recovering'
                 OR (
                     r.row_id = 'status:agent-connection'
                     AND COALESCE(
                         json_extract(r.row_json, '$.row.notice.connection_status.status'),
                         ''
                     ) NOT IN ('', 'closed', 'error')
                 )
             )"#,
    )
    .fetch_all(pool)
    .await?;

    let mut closed_count = 0usize;
    for conversation_id in candidates {
        if is_live(conversation_id).await {
            continue;
        }
        let side_rows: Vec<(String, String)> = sqlx::query_as(
            r#"SELECT row_id, row_json
               FROM conversation_timeline_rows
               WHERE conversation_id = ?
                 AND deleted_sequence IS NULL
                 AND row_id IN ('notice:agent-connection-recovering', 'status:agent-connection')"#,
        )
        .bind(conversation_id)
        .fetch_all(pool)
        .await?;

        let mut has_recovering_notice = false;
        let mut had_live_connection = false;
        for (row_id, row_json) in side_rows {
            if row_id == "notice:agent-connection-recovering" {
                has_recovering_notice = true;
            } else if row_id == "status:agent-connection"
                && let Ok(row) =
                    serde_json::from_str::<agents::conversation::TimelineRow>(&row_json)
                && let agents::conversation::ConversationTimelineRow::SessionNotice { notice } =
                    row.row
                && notice.connection_status.as_ref().is_some_and(|connection| {
                    !matches!(
                        connection.status,
                        ConversationAgentConnectionStatus::Closed
                            | ConversationAgentConnectionStatus::Error
                    )
                })
            {
                had_live_connection = true;
            }
        }

        if has_recovering_notice || had_live_connection {
            let last_sequence: i64 = sqlx::query_scalar(
                "SELECT COALESCE(MAX(sequence), 0) FROM conversation_events WHERE conversation_id = ?",
            )
            .bind(conversation_id)
            .fetch_one(pool)
            .await?;
            let event = ConversationEvent::AgentConnectionStatusChanged {
                status: ConversationAgentConnectionStatus::Closed,
                message: None,
                bound: false,
            };
            let normalized_json = serde_json::to_string(&event)
                .map_err(|e| ConversationServiceError::Internal(e.to_string()))?;
            let idempotency_key = format!("recovery:connection-closed:{last_sequence}");
            let record = crate::ConversationEventAppender::append(
                pool,
                db::models::conversation_event::AppendConversationEvent {
                    id: Uuid::new_v4(),
                    conversation_id,
                    turn_id: None,
                    binding_id: None,
                    connection_id: None,
                    prompt_id: None,
                    source: "runtime",
                    event_kind: "agent_connection_status_changed",
                    normalized_json: &normalized_json,
                    raw_json: None,
                    idempotency_key: Some(&idempotency_key),
                },
            )
            .await?;
            if let Some(publisher) = publisher {
                publisher.publish(&record).await;
            }
            closed_count += 1;
        }
    }
    Ok(closed_count)
}

async fn resolve_checkpoint_worktrees(
    pool: &sqlx::SqlitePool,
    conversation_id: Uuid,
    workspace_id: Uuid,
) -> Result<Vec<(Option<Uuid>, std::path::PathBuf)>, ConversationServiceError> {
    if let Some(ws) = db::models::workspace::Workspace::find_by_id(pool, workspace_id).await? {
        let container_path = ws
            .container_ref
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(std::path::PathBuf::from);
        let members =
            db::models::workspace_repo::WorkspaceRepo::find_repos_with_target_branch_for_workspace(
                pool, ws.id,
            )
            .await?;
        if let Some(ref container) = container_path
            && (members.is_empty() || (members.len() == 1 && container.join(".git").exists()))
        {
            let repo_id = members.first().map(|m| m.repo.id);
            return Ok(vec![(repo_id, container.clone())]);
        }
        if !members.is_empty() {
            let mut resolved = Vec::new();
            for member in &members {
                if let Some(path) = ws.repo_path_for_workspace_repo(member)
                    && !resolved.iter().any(|(_, existing)| existing == &path)
                {
                    resolved.push((Some(member.repo.id), path));
                }
            }
            if !resolved.is_empty() {
                return Ok(resolved);
            }
        }
        if let Some(container) = container_path {
            return Ok(vec![(None, container)]);
        }
    }
    if let Some(working_dir) =
        ConversationAgentBindingRecord::latest_for_conversation(pool, conversation_id)
            .await?
            .map(|b| b.working_dir)
            .filter(|s| !s.trim().is_empty())
    {
        return Ok(vec![(None, std::path::PathBuf::from(working_dir))]);
    }
    Err(ConversationServiceError::BadRequest(
        "Cannot restore files: conversation has no bound workspace directory".into(),
    ))
}

async fn resolve_worktree_checkpoint_handle(
    pool: &sqlx::SqlitePool,
    cp: &agents::checkpoint_ref::CheckpointRef,
    worktree: &std::path::Path,
    repo_id: Option<Uuid>,
    conversation_id: Uuid,
    target_ord: i32,
    allow_unscoped_fallback: bool,
) -> Result<Option<agents::checkpoint_ref::CheckpointRefHandle>, ConversationServiceError> {
    let handles = cp
        .list_checkpoints(worktree, conversation_id)
        .await
        .map_err(|err| match err {
            agents::checkpoint_ref::CheckpointRefError::NotAGitRepository(path) => {
                ConversationServiceError::BadRequest(format!(
                    "`{}` is not inside a Git repository",
                    path.display()
                ))
            }
            other => ConversationServiceError::Internal(other.to_string()),
        })?;
    if let Some(found) = handles.into_iter().find(|h| h.turn_ordinal == target_ord) {
        return Ok(Some(found));
    }
    let user_ordinal = i64::from(target_ord);
    let mut stored_commit: Option<String> = if let Some(repo_id) = repo_id {
        sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(commit_oid, ''), before_head_commit) \
             FROM session_checkpoints \
             WHERE session_id = ? AND ordinal = ? AND repo_id = ? \
             LIMIT 1",
        )
        .bind(conversation_id)
        .bind(user_ordinal)
        .bind(repo_id)
        .fetch_optional(pool)
        .await?
        .flatten()
    } else {
        None
    };
    if stored_commit.as_deref().is_none_or(|s| s.trim().is_empty()) && allow_unscoped_fallback {
        stored_commit = sqlx::query_scalar(
            "SELECT COALESCE(NULLIF(commit_oid, ''), before_head_commit) \
             FROM session_checkpoints \
             WHERE session_id = ? AND ordinal = ? \
             LIMIT 1",
        )
        .bind(conversation_id)
        .bind(user_ordinal)
        .fetch_optional(pool)
        .await?
        .flatten();
    }
    let Some(commit_oid) = stored_commit.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    Ok(Some(agents::checkpoint_ref::CheckpointRefHandle {
        conversation_id,
        turn_ordinal: target_ord,
        ref_name: agents::checkpoint_ref::CheckpointRef::ref_name(conversation_id, target_ord),
        commit_oid,
        head_commit_oid: None,
    }))
}

async fn resolve_truncate_checkpoint_commit(
    pool: &sqlx::SqlitePool,
    workspace_id: Uuid,
    conversation_id: Uuid,
    user_ordinal: i64,
    scoped_repo_ids: Option<&[Uuid]>,
) -> Result<Option<String>, ConversationServiceError> {
    let rows: Vec<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT sc.repo_id, COALESCE(NULLIF(sc.commit_oid, ''), sc.before_head_commit) \
         FROM session_checkpoints sc \
         LEFT JOIN workspace_repos wr \
           ON wr.workspace_id = ? AND wr.repo_id = sc.repo_id \
         WHERE sc.session_id = ? AND sc.ordinal = ? \
         ORDER BY COALESCE(wr.is_primary, 0) DESC, wr.created_at ASC, sc.repo_id ASC",
    )
    .bind(workspace_id)
    .bind(conversation_id)
    .bind(user_ordinal)
    .fetch_all(pool)
    .await?;

    let scoped = scoped_repo_ids.filter(|ids| !ids.is_empty());
    let matched = rows.into_iter().find_map(|(repo_id, commit)| {
        if let Some(ids) = scoped
            && !ids.contains(&repo_id)
        {
            return None;
        }
        commit.filter(|value| !value.is_empty())
    });
    Ok(matched)
}

async fn delete_checkpoints_from_ordinal(
    pool: &sqlx::SqlitePool,
    conversation_id: Uuid,
    user_ordinal: i64,
    scoped_repo_ids: Option<&[Uuid]>,
) -> Result<(), ConversationServiceError> {
    if let Some(repo_ids) = scoped_repo_ids.filter(|ids| !ids.is_empty()) {
        for repo_id in repo_ids {
            sqlx::query(
                "DELETE FROM session_checkpoints \
                 WHERE session_id = ? AND ordinal >= ? AND repo_id = ?",
            )
            .bind(conversation_id)
            .bind(user_ordinal)
            .bind(*repo_id)
            .execute(pool)
            .await?;
        }
    } else {
        SessionCheckpoint::delete_from_ordinal(pool, conversation_id, user_ordinal).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use db::models::{
        project::{CreateProject, Project},
        project_repo::ProjectRepo,
        task::{CreateTask, Task, TaskStatus},
        workspace::{CreateWorkspace, Workspace},
        workspace_repo::{CreateWorkspaceRepoMember, WorkspaceRepo},
    };
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

    use super::*;

    #[tokio::test]
    async fn resolve_checkpoint_worktrees_resolves_disambiguated_bundle_members() {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("connect");
        sqlx::migrate!("../db/migrations")
            .run(&pool)
            .await
            .expect("migrate");

        let tmp = tempfile::tempdir().expect("tempdir");
        let container = tmp.path().join("bundle");
        let member_a = container.join("team-a-api");
        let member_b = container.join("team-b-api");
        let primary_a = tmp.path().join("primary-a");
        let primary_b = tmp.path().join("primary-b");
        for dir in [&member_a, &member_b, &primary_a, &primary_b] {
            std::fs::create_dir_all(dir).expect("mkdir");
        }

        let project = Project::create(
            &pool,
            &CreateProject {
                name: "Primary".into(),
                repositories: Vec::new(),
                parent_project_id: None,
                root_path: primary_a.to_string_lossy().into_owned(),
            },
            Uuid::new_v4(),
        )
        .await
        .expect("project");
        let repo_a = ProjectRepo::add_repo_to_project(
            &pool,
            project.id,
            &primary_a.to_string_lossy(),
            "api",
        )
        .await
        .expect("repo_a");
        let repo_b = ProjectRepo::add_repo_to_project(
            &pool,
            project.id,
            &primary_b.to_string_lossy(),
            "api-b",
        )
        .await
        .expect("repo_b");
        let task = Task::create(
            &pool,
            &CreateTask {
                project_id: project.id,
                title: "Bundle".into(),
                description: None,
                status: Some(TaskStatus::Todo),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .expect("task");
        let workspace = Workspace::create(
            &pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: "feat/bundle".into(),
                container_ref: Some(container.to_string_lossy().into_owned()),
                use_worktree: true,
                agent_working_dir: Some("team-a-api".into()),
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .expect("workspace");
        WorkspaceRepo::create_many_members(
            &pool,
            workspace.id,
            &[
                CreateWorkspaceRepoMember {
                    repo_id: repo_a.id,
                    target_branch: "main".into(),
                    member_dir_name: Some("team-a-api".into()),
                    source_project_id: Some(project.id),
                    is_primary: true,
                },
                CreateWorkspaceRepoMember {
                    repo_id: repo_b.id,
                    target_branch: "main".into(),
                    member_dir_name: Some("team-b-api".into()),
                    source_project_id: None,
                    is_primary: false,
                },
            ],
        )
        .await
        .expect("members");

        let resolved = resolve_checkpoint_worktrees(&pool, Uuid::new_v4(), workspace.id)
            .await
            .expect("resolved");
        assert_eq!(resolved.len(), 2);
        assert!(resolved.contains(&(Some(repo_a.id), member_a)));
        assert!(resolved.contains(&(Some(repo_b.id), member_b)));
    }

    #[tokio::test]
    async fn scoped_truncate_checkpoint_lookup_and_deletion_preserve_sibling_repos() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("connect");
        sqlx::migrate!("../db/migrations")
            .run(&pool)
            .await
            .expect("migrate");

        let temp = tempfile::tempdir().expect("tempdir");
        let dir_primary = temp.path().join("primary");
        let dir_secondary = temp.path().join("secondary");
        std::fs::create_dir_all(&dir_primary).expect("mkdir primary");
        std::fs::create_dir_all(&dir_secondary).expect("mkdir secondary");

        let project = Project::create(
            &pool,
            &CreateProject {
                name: "ScopedTruncate".into(),
                root_path: temp.path().to_string_lossy().into_owned(),
                ..Default::default()
            },
            Uuid::new_v4(),
        )
        .await
        .expect("project");
        let repo_primary = ProjectRepo::add_repo_to_project(
            &pool,
            project.id,
            &dir_primary.to_string_lossy(),
            "primary",
        )
        .await
        .expect("repo primary")
        .id;
        let repo_secondary = ProjectRepo::add_repo_to_project(
            &pool,
            project.id,
            &dir_secondary.to_string_lossy(),
            "secondary",
        )
        .await
        .expect("repo secondary")
        .id;
        let task = Task::create(
            &pool,
            &CreateTask {
                project_id: project.id,
                title: "ScopedTruncate".into(),
                description: None,
                status: Some(TaskStatus::Todo),
                parent_workspace_id: None,
                image_ids: None,
            },
            Uuid::new_v4(),
        )
        .await
        .expect("task");
        let workspace = Workspace::create(
            &pool,
            &CreateWorkspace {
                project_id: project.id,
                parent_workspace_id: None,
                branch: "main".into(),
                container_ref: Some(temp.path().to_string_lossy().into_owned()),
                use_worktree: false,
                agent_working_dir: None,
            },
            Uuid::new_v4(),
            task.id,
        )
        .await
        .expect("workspace");
        let workspace_id = workspace.id;
        let session_id = Uuid::new_v4();
        sqlx::query("INSERT INTO sessions (id, workspace_id, executor) VALUES (?, ?, 'codex')")
            .bind(session_id)
            .bind(workspace_id)
            .execute(&pool)
            .await
            .expect("session");

        WorkspaceRepo::create_many_members(
            &pool,
            workspace_id,
            &[
                CreateWorkspaceRepoMember::simple(repo_secondary, "main", false),
                CreateWorkspaceRepoMember::simple(repo_primary, "main", true),
            ],
        )
        .await
        .expect("members");

        SessionCheckpoint::insert_with_ref(
            &pool,
            Uuid::new_v4(),
            session_id,
            1,
            repo_secondary,
            "sec-before-1",
            None,
            Some("sec-commit-1"),
        )
        .await
        .expect("cp sec 1");
        SessionCheckpoint::insert_with_ref(
            &pool,
            Uuid::new_v4(),
            session_id,
            1,
            repo_primary,
            "pri-before-1",
            None,
            Some("pri-commit-1"),
        )
        .await
        .expect("cp pri 1");
        SessionCheckpoint::insert_with_ref(
            &pool,
            Uuid::new_v4(),
            session_id,
            2,
            repo_secondary,
            "sec-before-2",
            None,
            Some("sec-commit-2"),
        )
        .await
        .expect("cp sec 2");

        // Unscoped lookup deterministically selects the primary repo's commit.
        let unscoped =
            resolve_truncate_checkpoint_commit(&pool, workspace_id, session_id, 1, None)
                .await
                .expect("unscoped");
        assert_eq!(unscoped.as_deref(), Some("pri-commit-1"));

        // Scoped lookup selects only the requested repo's commit.
        let scoped = resolve_truncate_checkpoint_commit(
            &pool,
            workspace_id,
            session_id,
            1,
            Some(&[repo_secondary]),
        )
        .await
        .expect("scoped");
        assert_eq!(scoped.as_deref(), Some("sec-commit-1"));

        // Scoped deletion drops repo_secondary's checkpoints >= 1 while preserving repo_primary.
        delete_checkpoints_from_ordinal(&pool, session_id, 1, Some(&[repo_secondary]))
            .await
            .expect("scoped delete");
        let remaining_ord1 = SessionCheckpoint::find_by_ordinal(&pool, session_id, 1)
            .await
            .expect("remaining 1");
        assert_eq!(remaining_ord1.len(), 1);
        assert_eq!(remaining_ord1[0].repo_id, repo_primary);
        let remaining_ord2 = SessionCheckpoint::find_by_ordinal(&pool, session_id, 2)
            .await
            .expect("remaining 2");
        assert!(remaining_ord2.is_empty());
    }
}
