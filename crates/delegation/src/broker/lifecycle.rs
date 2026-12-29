use super::*;

impl DelegationBroker {
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn fail_started(
        &self,
        call_id: &str,
        req: &DelegationRequest,
        parent_tool_use_id: String,
        has_real_tool_call: bool,
        child_session_id: Uuid,
        code: &str,
        message: &str,
        parent_setup_lease: &ParentSetupLease,
        max_result_bytes: usize,
    ) {
        let (reserved_at, workspace_write_guard, child_connection_id, early) = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let reservation = pending.setups.remove(call_id);
            pending.active_reservations.remove(call_id);
            remove_parent_setup_lease(
                &mut pending,
                &req.parent_connection_id,
                &parent_setup_lease.revoked,
            );
            let reserved_at = reservation
                .as_ref()
                .map(|reservation| reservation.started_at)
                .unwrap_or_else(Instant::now);
            let child_connection_id = reservation
                .as_ref()
                .map(|reservation| reservation.child_connection_id.clone())
                .unwrap_or_default();
            let workspace_write_guard =
                reservation.and_then(|reservation| reservation.workspace_write_guard);
            let early = pending.early_completes.remove(call_id);
            (
                reserved_at,
                workspace_write_guard,
                child_connection_id,
                early,
            )
        };
        let outcome = early.unwrap_or_else(|| DelegationOutcome::Err {
            code: code.to_string(),
            message: message.to_string(),
            child_session_id: Some(child_session_id),
        });
        self.finalize(
            FinalizeCtx {
                call_id: call_id.to_string(),
                parent_connection_id: req.parent_connection_id.clone(),
                parent_conversation_id: req.parent_session_id,
                parent_tool_use_id,
                has_real_tool_call,
                child_connection_id,
                child_session_id,
                agent_type: req.agent_type.clone(),
                duration_ms: reserved_at.elapsed().as_millis() as u64,
                max_result_bytes,
                _workspace_write_guard: workspace_write_guard,
            },
            outcome,
        )
        .await;
    }

    pub(super) fn take_pre_canceled_handle(
        &self,
        scope: &DelegationScope,
        external_handle: Option<&str>,
    ) -> bool {
        let Some(external_handle) = external_handle else {
            return false;
        };
        remove_pre_canceled(
            &mut self.pending.lock().unwrap_or_else(|e| e.into_inner()),
            &(scope.clone(), external_handle.to_string()),
        )
    }

    /// Cancel by the companion's request handle. Cancellation may arrive on a
    /// separate socket before the matching call; in that case the scoped handle
    /// is retained and the later call is rejected before it can remain running.
    pub async fn cancel_external(
        &self,
        scope: &DelegationScope,
        external_handle: &str,
    ) -> Option<DelegationTaskReport> {
        let task_id = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let task_id = pending
                .running
                .iter()
                .find(|(_, task)| {
                    running_matches(scope, task)
                        && task.external_handle.as_deref() == Some(external_handle)
                })
                .map(|(task_id, _)| task_id.clone())
                .or_else(|| {
                    pending
                        .setups
                        .iter()
                        .find(|(_, setup)| {
                            setup_matches(scope, setup)
                                && setup.external_handle.as_deref() == Some(external_handle)
                        })
                        .map(|(task_id, _)| task_id.clone())
                });
            if task_id.is_none() {
                let tombstone = (scope.clone(), external_handle.to_string());
                if pending.pre_canceled_handles.insert(tombstone.clone()) {
                    pending.pre_canceled_order.push_back(tombstone);
                }
                while pending.pre_canceled_handles.len() > TOMBSTONE_CAP {
                    let Some(oldest) = pending.pre_canceled_order.pop_front() else {
                        break;
                    };
                    pending.pre_canceled_handles.remove(&oldest);
                }
            }
            task_id
        };
        match task_id {
            Some(task_id) => Some(self.cancel_delegation(scope, &task_id).await),
            None => None,
        }
    }

    /// Resolve a running delegation with its terminal outcome. Moves the task
    /// from `running` to `completed`, tears down the child, persists terminal
    /// meta, emits the completed event, and wakes status waiters.
    pub async fn complete_call(&self, call_id: &str, outcome: DelegationOutcome) {
        let task = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            match pending.running.remove(call_id) {
                Some(task) => task,
                None => {
                    // Still in the setup window? Buffer the terminal so
                    // start_delegation applies it at registration. Otherwise the
                    // task is unknown / already terminal — drop.
                    if pending.setups.contains_key(call_id) {
                        pending
                            .early_completes
                            .entry(call_id.to_string())
                            .or_insert(outcome);
                    }
                    return;
                }
            }
        };
        let ctx = FinalizeCtx {
            call_id: call_id.to_string(),
            parent_connection_id: task.parent_connection_id,
            parent_conversation_id: task.parent_conversation_id,
            parent_tool_use_id: task.parent_tool_use_id,
            has_real_tool_call: task.has_real_tool_call,
            child_connection_id: task.child_connection_id,
            child_session_id: task.child_session_id,
            agent_type: task.agent_type,
            duration_ms: task.started_at.elapsed().as_millis() as u64,
            max_result_bytes: task.max_result_bytes,
            _workspace_write_guard: task._workspace_write_guard,
        };
        self.finalize(ctx, outcome).await;
    }

    /// Move a task to `completed` (with eviction), tear down the child, persist
    /// terminal meta, emit the completed event, and wake status waiters. Shared
    /// by normal completion and the setup-window early-resolution path.
    pub(super) async fn finalize(
        &self,
        ctx: FinalizeCtx,
        outcome: DelegationOutcome,
    ) -> DelegationTaskReport {
        let outcome = with_elapsed(outcome, ctx.duration_ms);
        let (status, text, error_code, message) = terminal_fields(&outcome, ctx.max_result_bytes);
        let completed = CompletedTask {
            parent_connection_id: ctx.parent_connection_id.clone(),
            parent_conversation_id: ctx.parent_conversation_id,
            status,
            child_session_id: Some(ctx.child_session_id),
            agent_type: Some(ctx.agent_type.clone()),
            text,
            error_code,
            message,
            duration_ms: Some(ctx.duration_ms),
        };
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            insert_completed(
                &mut pending,
                ctx.call_id.clone(),
                completed.clone(),
                self.config_snapshot().completed_cache_cap_bytes,
            );
        }

        let _ = self.spawner.release_child(ctx.child_session_id).await;
        if !ctx.child_connection_id.is_empty() {
            let _ = self.spawner.disconnect(&ctx.child_connection_id).await;
        }
        if ctx.has_real_tool_call {
            self.meta_writer
                .write_meta(
                    &ctx.parent_connection_id,
                    &ctx.parent_tool_use_id,
                    terminal_meta(&completed),
                )
                .await;
        }
        self.event_emitter
            .emit_completed(DelegationCompletedEvent {
                delegation_id: ctx.call_id.clone(),
                parent_connection_id: ctx.parent_connection_id.clone(),
                parent_conversation_id: ctx.parent_conversation_id,
                parent_tool_use_id: ctx.parent_tool_use_id.clone(),
                child_session_id: ctx.child_session_id,
                agent_type: ctx.agent_type,
                outcome,
            })
            .await;
        self.result_notify.notify_waiters();
        completed_report(&ctx.call_id, &completed)
    }

    /// Poll (or wait on) one or more delegation tasks, returning one report per
    /// id in the requested order. Returns as soon as ANY requested task is
    /// settled (terminal/unknown), honoring the wait mode.
    pub async fn get_tasks_status(
        &self,
        scope: &DelegationScope,
        task_ids: &[String],
        wait: StatusWait,
    ) -> Vec<DelegationTaskReport> {
        let deadline = match wait {
            StatusWait::Bounded(ms) => {
                Some(Instant::now() + Duration::from_millis(ms.min(STATUS_WAIT_MAX_MS)))
            }
            _ => None,
        };
        loop {
            // Register for wakeups BEFORE snapshotting so a completion landing
            // mid-snapshot can't be missed.
            let notified = self.result_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            let (reports, any_settled) = self.assemble_reports(scope, task_ids).await;
            if matches!(wait, StatusWait::Immediate) || any_settled {
                return reports;
            }
            match deadline {
                Some(dl) => {
                    let now = Instant::now();
                    if now >= dl {
                        return reports;
                    }
                    tokio::select! {
                        _ = &mut notified => {}
                        _ = tokio::time::sleep(dl - now) => {
                            return self.assemble_reports(scope, task_ids).await.0;
                        }
                    }
                }
                None => notified.await,
            }
        }
    }

    /// Cancel a running task by id and tear down its child. If it already
    /// finished, returns its cached (or DB-recovered) report instead.
    pub async fn cancel_delegation(
        &self,
        scope: &DelegationScope,
        task_id: &str,
    ) -> DelegationTaskReport {
        if let Some(report) = {
            let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending
                .completed
                .get(task_id)
                .filter(|task| task_matches(scope, task))
                .map(|task| completed_report(task_id, task))
        } {
            return report;
        }

        let running = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if pending
                .running
                .get(task_id)
                .is_some_and(|task| running_matches(scope, task))
            {
                pending.running.remove(task_id)
            } else {
                None
            }
        };
        let Some(task) = running else {
            // Mid-setup (reserved but not yet running)? Mark it canceled so
            // start_delegation resolves it as canceled when it drains. `or_insert`
            // lets a real terminal that already buffered win over the cancel.
            let setup_child = {
                let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                let child_connection_id = pending
                    .setups
                    .get(task_id)
                    .is_some_and(|setup| setup_matches(scope, setup))
                    .then(|| {
                        pending
                            .setups
                            .get(task_id)
                            .expect("matched above")
                            .child_connection_id
                            .clone()
                    });
                if child_connection_id.is_some() {
                    pending
                        .early_completes
                        .entry(task_id.to_string())
                        .or_insert_with(|| {
                            DelegationOutcome::from_err(
                                DelegationError::Canceled {
                                    reason: "canceled by request".to_string(),
                                },
                                None,
                            )
                        });
                }
                child_connection_id
            };
            if let Some(child_connection_id) = setup_child {
                if !child_connection_id.is_empty() {
                    let _ = self.spawner.cancel(&child_connection_id).await;
                    let _ = self.spawner.disconnect(&child_connection_id).await;
                }
                return canceling_report(task_id);
            }
            return match self.status_lookup.status_by_call_id(task_id).await {
                Some(record)
                    if record.parent_conversation_id == Some(scope.parent_conversation_id) =>
                {
                    report_from_record(task_id, &record)
                }
                None => unknown_report(task_id),
                Some(_) => unknown_report(task_id),
            };
        };

        let duration_ms = task.started_at.elapsed().as_millis() as u64;
        let completed = CompletedTask {
            parent_connection_id: task.parent_connection_id.clone(),
            parent_conversation_id: task.parent_conversation_id,
            status: TaskStatus::Canceled,
            child_session_id: Some(task.child_session_id),
            agent_type: Some(task.agent_type.clone()),
            text: None,
            error_code: Some("canceled".to_string()),
            message: Some("canceled by request".to_string()),
            duration_ms: Some(duration_ms),
        };
        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            insert_completed(
                &mut pending,
                task_id.to_string(),
                completed.clone(),
                self.config_snapshot().completed_cache_cap_bytes,
            );
        }

        let _ = self.spawner.cancel(&task.child_connection_id).await;
        let _ = self.spawner.release_child(task.child_session_id).await;
        let _ = self.spawner.disconnect(&task.child_connection_id).await;
        if task.has_real_tool_call {
            self.meta_writer
                .write_meta(
                    &task.parent_connection_id,
                    &task.parent_tool_use_id,
                    terminal_meta(&completed),
                )
                .await;
        }
        self.event_emitter
            .emit_completed(DelegationCompletedEvent {
                delegation_id: task_id.to_string(),
                parent_connection_id: task.parent_connection_id.clone(),
                parent_conversation_id: task.parent_conversation_id,
                parent_tool_use_id: task.parent_tool_use_id.clone(),
                child_session_id: task.child_session_id,
                agent_type: task.agent_type.clone(),
                outcome: DelegationOutcome::from_err(
                    DelegationError::Canceled {
                        reason: "canceled by request".to_string(),
                    },
                    Some(task.child_session_id),
                ),
            })
            .await;
        self.result_notify.notify_waiters();
        completed_report(task_id, &completed)
    }

    /// Cascade parent teardown to every child still running for that
    /// connection. A terminal completion that wins after the snapshot remains
    /// authoritative because explicit cancellation is already first-terminal.
    pub async fn parent_closed(&self, parent_connection_id: &str) -> Vec<DelegationTaskReport> {
        let tasks = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let parent_connection_id = parent_connection_id.to_string();
            if pending.closed_parents.insert(parent_connection_id.clone()) {
                pending
                    .closed_parent_order
                    .push_back(parent_connection_id.clone());
            }
            while pending.closed_parents.len() > TOMBSTONE_CAP {
                let Some(oldest) = pending.closed_parent_order.pop_front() else {
                    break;
                };
                pending.closed_parents.remove(&oldest);
            }
            if let Some(leases) = pending.parent_setup_leases.remove(&parent_connection_id) {
                for lease in leases.into_iter().filter_map(|lease| lease.upgrade()) {
                    lease.store(true, Ordering::Release);
                }
            }
            drop_completed_for_parent(&mut pending, &parent_connection_id);
            let mut tasks = pending
                .running
                .iter()
                .filter(|(_, task)| task.parent_connection_id == parent_connection_id)
                .map(|(task_id, task)| {
                    (
                        task_id.clone(),
                        DelegationScope {
                            parent_connection_id: task.parent_connection_id.clone(),
                            parent_conversation_id: task.parent_conversation_id,
                        },
                    )
                })
                .collect::<Vec<_>>();
            tasks.extend(
                pending
                    .setups
                    .iter()
                    .filter(|(_, setup)| setup.parent_connection_id == parent_connection_id)
                    .map(|(task_id, setup)| {
                        (
                            task_id.clone(),
                            DelegationScope {
                                parent_connection_id: setup.parent_connection_id.clone(),
                                parent_conversation_id: setup.parent_conversation_id,
                            },
                        )
                    }),
            );
            tasks
        };
        let mut reports = Vec::with_capacity(tasks.len());
        for (task_id, scope) in tasks {
            reports.push(self.cancel_delegation(&scope, &task_id).await);
        }
        reports
    }

    /// Classify each requested id (completed cache → running set → DB fallback →
    /// unknown) and report whether any is settled. A task counts as settled
    /// unless it is an *in-memory* running task — the only state a `result_notify`
    /// wakeup can ever advance. A task resolvable only from the DB (or unknown)
    /// is settled for wait purposes, since the broker has no way to wake on it
    /// (otherwise an in-progress DB row would block the wait forever).
    pub(super) async fn assemble_reports(
        &self,
        scope: &DelegationScope,
        task_ids: &[String],
    ) -> (Vec<DelegationTaskReport>, bool) {
        enum Slot {
            Ready {
                report: DelegationTaskReport,
                settled: bool,
            },
            NeedsDb(String),
        }
        let slots: Vec<Slot> = {
            let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            task_ids
                .iter()
                .map(|id| {
                    if let Some(task) = pending
                        .completed
                        .get(id)
                        .filter(|task| task_matches(scope, task))
                    {
                        Slot::Ready {
                            report: completed_report(id, task),
                            settled: true,
                        }
                    } else if let Some(task) = pending
                        .running
                        .get(id)
                        .filter(|task| running_matches(scope, task))
                    {
                        Slot::Ready {
                            report: running_report(
                                id,
                                Some(task.child_session_id),
                                task.agent_type.clone(),
                            ),
                            settled: false,
                        }
                    } else if let Some(setup) = pending
                        .setups
                        .get(id)
                        .filter(|setup| setup_matches(scope, setup))
                    {
                        Slot::Ready {
                            report: running_report(
                                id,
                                setup.child_session_id,
                                setup.agent_type.clone(),
                            ),
                            settled: false,
                        }
                    } else if pending.completed.contains_key(id)
                        || pending.running.contains_key(id)
                        || pending.setups.contains_key(id)
                    {
                        Slot::Ready {
                            report: unknown_report(id),
                            settled: true,
                        }
                    } else {
                        Slot::NeedsDb(id.clone())
                    }
                })
                .collect()
        };

        let mut reports = Vec::with_capacity(slots.len());
        let mut any_settled = false;
        for slot in slots {
            match slot {
                Slot::Ready { report, settled } => {
                    any_settled |= settled;
                    reports.push(report);
                }
                Slot::NeedsDb(id) => {
                    let report = match self.status_lookup.status_by_call_id(&id).await {
                        Some(record)
                            if record.parent_conversation_id
                                == Some(scope.parent_conversation_id) =>
                        {
                            report_from_record(&id, &record)
                        }
                        None => unknown_report(&id),
                        Some(_) => unknown_report(&id),
                    };
                    any_settled = true;
                    reports.push(report);
                }
            }
        }
        (reports, any_settled)
    }

    /// Test/inspection helper: number of currently-running tasks.
    #[cfg(test)]
    pub(super) fn running_count(&self) -> usize {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .running
            .len()
    }

    /// Test/inspection helper: clone a completed task's report, if cached.
    #[cfg(test)]
    pub(super) fn completed_report(&self, call_id: &str) -> Option<DelegationTaskReport> {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending
            .completed
            .get(call_id)
            .map(|task| completed_report(call_id, task))
    }
}

pub(super) fn task_matches(scope: &DelegationScope, task: &CompletedTask) -> bool {
    task.parent_connection_id == scope.parent_connection_id
        && task.parent_conversation_id == scope.parent_conversation_id
}

pub(super) fn running_matches(scope: &DelegationScope, task: &RunningTask) -> bool {
    task.parent_connection_id == scope.parent_connection_id
        && task.parent_conversation_id == scope.parent_conversation_id
}

pub(super) fn remove_pre_canceled(
    pending: &mut PendingInner,
    tombstone: &(DelegationScope, String),
) -> bool {
    let removed = pending.pre_canceled_handles.remove(tombstone);
    if removed {
        pending
            .pre_canceled_order
            .retain(|queued| queued != tombstone);
    }
    removed
}

pub(super) fn remove_parent_setup_lease(
    pending: &mut PendingInner,
    parent_connection_id: &str,
    lease: &Arc<AtomicBool>,
) {
    let remove_entry =
        if let Some(leases) = pending.parent_setup_leases.get_mut(parent_connection_id) {
            leases.retain(|candidate| {
                candidate
                    .upgrade()
                    .is_some_and(|candidate| !Arc::ptr_eq(&candidate, lease))
            });
            leases.is_empty()
        } else {
            false
        };
    if remove_entry {
        pending.parent_setup_leases.remove(parent_connection_id);
    }
}

pub(super) fn setup_matches(scope: &DelegationScope, setup: &SetupReservation) -> bool {
    setup.parent_connection_id == scope.parent_connection_id
        && setup.parent_conversation_id == scope.parent_conversation_id
}

pub(super) fn with_elapsed(outcome: DelegationOutcome, duration_ms: u64) -> DelegationOutcome {
    match outcome {
        DelegationOutcome::Ok(success) => DelegationOutcome::Ok(DelegationSuccess {
            duration_ms,
            ..success
        }),
        other => other,
    }
}

pub(super) fn cap_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        text.to_string()
    } else {
        let mut end = max_bytes;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text[..end].to_string()
    }
}

pub(super) fn terminal_fields(
    outcome: &DelegationOutcome,
    max_result_bytes: usize,
) -> (TaskStatus, Option<String>, Option<String>, Option<String>) {
    match outcome {
        DelegationOutcome::Ok(success) => (
            TaskStatus::Completed,
            Some(cap_text(&success.text, max_result_bytes)),
            None,
            None,
        ),
        DelegationOutcome::Err { code, message, .. } => {
            let status = if code == "canceled" {
                TaskStatus::Canceled
            } else {
                TaskStatus::Failed
            };
            (status, None, Some(code.clone()), Some(message.clone()))
        }
    }
}

pub(super) fn running_report(
    call_id: &str,
    child_session_id: Option<Uuid>,
    agent_type: AgentId,
) -> DelegationTaskReport {
    DelegationTaskReport {
        task_id: Some(call_id.to_string()),
        status: TaskStatus::Running,
        child_session_id,
        agent_type: Some(agent_type),
        text: None,
        error_code: None,
        message: Some(format!("running in background (task_id: {call_id})")),
        duration_ms: None,
    }
}

pub(super) fn completed_report(call_id: &str, task: &CompletedTask) -> DelegationTaskReport {
    DelegationTaskReport {
        task_id: Some(call_id.to_string()),
        status: task.status,
        child_session_id: task.child_session_id,
        agent_type: task.agent_type.clone(),
        text: task.text.clone(),
        error_code: task.error_code.clone(),
        message: task.message.clone().or_else(|| {
            (task.status == TaskStatus::Completed && task.text.is_none())
                .then(|| "open the child session for full output".to_string())
        }),
        duration_ms: task.duration_ms,
    }
}

pub(super) fn report_from_record(
    call_id: &str,
    record: &ChildStatusRecord,
) -> DelegationTaskReport {
    DelegationTaskReport {
        task_id: Some(call_id.to_string()),
        status: record.status,
        child_session_id: Some(record.child_session_id),
        agent_type: record.agent_type.clone(),
        text: None,
        error_code: None,
        message: Some("result not cached; open the child session for full output".to_string()),
        duration_ms: None,
    }
}

/// A report for an id that isn't recognized. `pub(crate)` so the listener can
/// reuse the same wire-stable shape.
pub(crate) fn unknown_report(call_id: &str) -> DelegationTaskReport {
    DelegationTaskReport {
        task_id: Some(call_id.to_string()),
        status: TaskStatus::Unknown,
        child_session_id: None,
        agent_type: None,
        text: None,
        error_code: None,
        message: Some("task id not recognized".to_string()),
        duration_ms: None,
    }
}

/// A terminal setup-failure report (`task_id: None`). `pub(crate)` so the
/// listener reuses the same `error_code → status` mapping.
pub(crate) fn failed_setup_report(error_code: &str, message: &str) -> DelegationTaskReport {
    let status = if error_code == "canceled" {
        TaskStatus::Canceled
    } else {
        TaskStatus::Failed
    };
    DelegationTaskReport {
        task_id: None,
        status,
        child_session_id: None,
        agent_type: None,
        text: None,
        error_code: Some(error_code.to_string()),
        message: Some(message.to_string()),
        duration_ms: None,
    }
}

/// Ack for a task canceled while still in its setup window: the terminal
/// resolution (child teardown, cached Canceled status) happens when
/// `start_delegation` drains the buffered cancel.
pub(super) fn canceling_report(task_id: &str) -> DelegationTaskReport {
    DelegationTaskReport {
        task_id: Some(task_id.to_string()),
        status: TaskStatus::Canceled,
        child_session_id: None,
        agent_type: None,
        text: None,
        error_code: Some("canceled".to_string()),
        message: Some("canceled while starting up".to_string()),
        duration_ms: None,
    }
}

pub(super) fn running_meta(child_session_id: &Uuid, agent_type: &AgentId) -> serde_json::Value {
    serde_json::json!({
        "status": "running",
        "child_session_id": child_session_id,
        "agent_type": agent_type,
    })
}

pub(super) fn terminal_meta(task: &CompletedTask) -> serde_json::Value {
    serde_json::json!({
        "status": match task.status {
            TaskStatus::Completed => "completed",
            TaskStatus::Canceled => "canceled",
            _ => "failed",
        },
        "child_session_id": task.child_session_id,
        "agent_type": task.agent_type,
        "error_code": task.error_code,
        "duration_ms": task.duration_ms,
    })
}
