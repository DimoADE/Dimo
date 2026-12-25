use super::*;

impl AgentConnectionRunner {
    pub(in crate::manager) async fn respond_pending_permission(
        &self,
        permission_id: &str,
        response: AgentPermissionResponse,
    ) {
        enum PermissionLookup {
            NotFound,
            StaleRevision {
                session_id: AgentSessionId,
                expected: u64,
                actual: u64,
            },
            InvalidOption {
                session_id: AgentSessionId,
                option_id: String,
            },
            Accepted(PendingPermission),
        }

        let outcome = {
            let mut guard = self.pending_permissions.lock().await;
            match guard.get(permission_id) {
                None => PermissionLookup::NotFound,
                Some(pending) => {
                    if let AgentPermissionResponse::Selected {
                        ref option_id,
                        expected_revision,
                        ..
                    } = response
                    {
                        if let Some(expected) = expected_revision
                            && expected != pending.revision
                        {
                            PermissionLookup::StaleRevision {
                                session_id: pending.session_id,
                                expected,
                                actual: pending.revision,
                            }
                        } else if !pending.options.is_empty()
                            && !pending.options.iter().any(|opt| opt.id == *option_id)
                        {
                            PermissionLookup::InvalidOption {
                                session_id: pending.session_id,
                                option_id: option_id.clone(),
                            }
                        } else {
                            match guard.remove(permission_id) {
                                Some(removed) => PermissionLookup::Accepted(removed),
                                None => PermissionLookup::NotFound,
                            }
                        }
                    } else {
                        match guard.remove(permission_id) {
                            Some(removed) => PermissionLookup::Accepted(removed),
                            None => PermissionLookup::NotFound,
                        }
                    }
                }
            }
        };

        match outcome {
            PermissionLookup::Accepted(pending) => {
                let is_plan_gate = Self::is_plan_approval_tool(&pending.title)
                    || self.is_session_in_plan_mode(pending.session_id).await;
                let persist_agent = !is_plan_gate && response.should_persist_agent_auto_approve();
                let persist =
                    !is_plan_gate && response.should_persist_auto_approve(&pending.options);
                let _ = pending.tx.send(response.clone());
                self.emit(
                    Some(pending.session_id),
                    None,
                    AgentEvent::PermissionResponded {
                        permission_id: pending.permission_id,
                        response,
                        auto: false,
                    },
                );
                if persist_agent {
                    self.set_connection_auto_approve_mode_if_lower(
                        AgentAutoApproveMode::AllowAlways,
                    )
                    .await;
                } else if persist {
                    self.persist_connection_auto_approve().await;
                }
            }
            PermissionLookup::StaleRevision {
                session_id,
                expected,
                actual,
            } => {
                self.emit(
                    Some(session_id),
                    None,
                    AgentEvent::RawAcpDiagnostic {
                        raw: serde_json::json!({
                            "kind": "stale_permission_revision_rejected",
                            "permission_id": permission_id,
                            "expected_revision": expected,
                            "actual_revision": actual,
                        }),
                    },
                );
            }
            PermissionLookup::InvalidOption {
                session_id,
                option_id,
            } => {
                self.emit(
                    Some(session_id),
                    None,
                    AgentEvent::RawAcpDiagnostic {
                        raw: serde_json::json!({
                            "kind": "invalid_permission_option_rejected",
                            "permission_id": permission_id,
                            "option_id": option_id,
                        }),
                    },
                );
            }
            PermissionLookup::NotFound => {
                self.emit(
                    None,
                    None,
                    AgentEvent::RawAcpDiagnostic {
                        raw: serde_json::json!({
                            "kind": "unknown_permission_response",
                            "permission_id": permission_id,
                        }),
                    },
                );
            }
        }
    }

    pub(in crate::manager) async fn set_connection_auto_approve_mode(
        &self,
        mode: AgentAutoApproveMode,
    ) {
        if mode == AgentAutoApproveMode::AllowAlways {
            self.set_connection_auto_approve_mode_if_lower(mode).await;
            return;
        }
        *self.auto_approve_mode.lock().await = mode;
        if mode != AgentAutoApproveMode::Off {
            self.drain_and_auto_approve_pending_permissions(mode).await;
        }
    }

    pub(in crate::manager) async fn set_connection_auto_approve_mode_if_lower(
        &self,
        target: AgentAutoApproveMode,
    ) {
        let rank = |mode: AgentAutoApproveMode| match mode {
            AgentAutoApproveMode::Off => 0_u8,
            AgentAutoApproveMode::AllowAlways => 1_u8,
            AgentAutoApproveMode::Yolo => 2_u8,
        };
        let effective = {
            let mut guard = self.auto_approve_mode.lock().await;
            if rank(target) > rank(*guard) {
                *guard = target;
            }
            *guard
        };
        if effective != AgentAutoApproveMode::Off {
            self.drain_and_auto_approve_pending_permissions(effective)
                .await;
        }
    }

    pub(in crate::manager) async fn persist_connection_auto_approve(&self) {
        self.set_connection_auto_approve_mode_if_lower(AgentAutoApproveMode::AllowAlways)
            .await;
    }

    async fn drain_and_auto_approve_pending_permissions(&self, mode: AgentAutoApproveMode) {
        let candidates = {
            let mut pending = self.pending_permissions.lock().await;
            pending.drain().collect::<Vec<_>>()
        };
        let mut to_auto_approve = Vec::new();
        let mut keep_manual = Vec::new();
        for (key, entry) in candidates {
            if Self::is_plan_approval_tool(&entry.title)
                || self.is_session_in_plan_mode(entry.session_id).await
            {
                keep_manual.push((key, entry));
            } else {
                to_auto_approve.push(entry);
            }
        }
        if !keep_manual.is_empty() {
            let mut pending = self.pending_permissions.lock().await;
            for (key, entry) in keep_manual {
                pending.insert(key, entry);
            }
        }
        for pending in to_auto_approve {
            let request = AgentPermissionRequest {
                id: pending.permission_id,
                session_id: pending.session_id,
                title: pending.title,
                details: pending.details,
                options: pending.options.clone(),
                revision: pending.revision,
            };
            let response = decide_auto_permission_response(mode, &request)
                .unwrap_or(AgentPermissionResponse::Cancelled);
            let _ = pending.tx.send(response.clone());
            self.emit(
                Some(pending.session_id),
                None,
                AgentEvent::PermissionResponded {
                    permission_id: pending.permission_id,
                    response,
                    auto: true,
                },
            );
        }
    }

    /// Is the agent currently blocked waiting on a permission decision for this
    /// session? Such a wait produces no ACP activity, so the idle watchdog must
    /// not mistake it for a hang.
    pub(in crate::manager) async fn has_pending_permission_for(
        &self,
        session_id: AgentSessionId,
    ) -> bool {
        self.pending_permissions
            .lock()
            .await
            .values()
            .any(|pending| pending.session_id == session_id)
    }

    pub(in crate::manager) async fn has_running_terminal_for(
        &self,
        session_id: AgentSessionId,
    ) -> bool {
        agent_terminal_registry()
            .has_running_for_session(session_id)
            .await
    }

    pub(in crate::manager) async fn has_running_async_tasks_for(
        &self,
        session_id: AgentSessionId,
    ) -> bool {
        self.session_controls
            .read()
            .await
            .get(&session_id)
            .is_some_and(|state| {
                state
                    .async_tasks
                    .iter()
                    .any(|task| !crate::async_tasks::async_task_state_is_terminal(&task.state))
            })
    }

    pub(in crate::manager) fn note_turn_probe_progress(&self, session_id: Option<AgentSessionId>) {
        if let Ok(guard) = self.active_turn_probe.lock()
            && let Some((active_session, probe)) = guard.as_ref()
            && session_id.is_none_or(|sid| sid == *active_session)
        {
            probe.note_progress();
        }
    }

    pub(in crate::manager) async fn cancel_pending_interactions(&self, session_id: AgentSessionId) {
        let pending = {
            let mut pending_permissions = self.pending_permissions.lock().await;
            let permission_ids = pending_permissions
                .iter()
                .filter(|(_, pending)| pending.session_id == session_id)
                .map(|(permission_id, _)| permission_id.clone())
                .collect::<Vec<_>>();

            permission_ids
                .into_iter()
                .filter_map(|permission_id| pending_permissions.remove(&permission_id))
                .collect::<Vec<_>>()
        };

        for pending in pending {
            let response = AgentPermissionResponse::Cancelled;
            let _ = pending.tx.send(response.clone());
            self.emit(
                Some(pending.session_id),
                None,
                AgentEvent::PermissionResponded {
                    permission_id: pending.permission_id,
                    response,
                    auto: false,
                },
            );
        }
        self.cancel_pending_elicitations(session_id).await;
        agent_terminal_registry()
            .release_all_for_session(session_id)
            .await;
    }

    pub(in crate::manager) async fn cancel_all_pending_interactions(&self) {
        let mut session_ids: std::collections::HashSet<AgentSessionId> =
            self.session_map.read().await.keys().copied().collect();
        session_ids.extend(
            self.pending_permissions
                .lock()
                .await
                .values()
                .map(|pending| pending.session_id),
        );
        session_ids.extend(
            self.pending_elicitations
                .lock()
                .await
                .values()
                .map(|pending| pending.session_id),
        );
        if let Some((session_id, _)) = *self.active_prompt.lock().await {
            session_ids.insert(session_id);
        }
        if let Some(session_id) = *self.pending_session_id.lock().await {
            session_ids.insert(session_id);
        }
        for session_id in session_ids {
            self.cancel_pending_interactions(session_id).await;
        }
    }

    pub(in crate::manager) async fn respond_pending_elicitation(
        &self,
        elicitation_id: &str,
        response: AgentElicitationResponse,
    ) {
        let pending = self
            .pending_elicitations
            .lock()
            .await
            .remove(elicitation_id);
        if let Some(pending) = pending {
            let _ = pending.tx.send(response.clone());
            self.emit(
                Some(pending.session_id),
                None,
                AgentEvent::ElicitationResponded {
                    elicitation_id: pending.elicitation_id,
                    response,
                },
            );
        } else {
            self.emit(
                None,
                None,
                AgentEvent::RawAcpDiagnostic {
                    raw: serde_json::json!({
                        "kind": "unknown_elicitation_response",
                        "elicitation_id": elicitation_id,
                    }),
                },
            );
        }
    }

    /// Is the agent blocked waiting on a user answer to an elicitation for this
    /// session? Like a permission wait, this produces no ACP activity, so the
    /// idle watchdog must not mistake it for a hang.
    pub(in crate::manager) async fn has_pending_elicitation_for(
        &self,
        session_id: AgentSessionId,
    ) -> bool {
        self.pending_elicitations
            .lock()
            .await
            .values()
            .any(|pending| pending.session_id == session_id)
    }

    pub(in crate::manager) async fn cancel_pending_elicitations(&self, session_id: AgentSessionId) {
        let pending = {
            let mut pending_elicitations = self.pending_elicitations.lock().await;
            let elicitation_ids = pending_elicitations
                .iter()
                .filter(|(_, pending)| pending.session_id == session_id)
                .map(|(elicitation_id, _)| elicitation_id.clone())
                .collect::<Vec<_>>();

            elicitation_ids
                .into_iter()
                .filter_map(|elicitation_id| pending_elicitations.remove(&elicitation_id))
                .collect::<Vec<_>>()
        };

        for pending in pending {
            let response = AgentElicitationResponse::Cancel;
            let _ = pending.tx.send(response.clone());
            self.emit(
                Some(pending.session_id),
                None,
                AgentEvent::ElicitationResponded {
                    elicitation_id: pending.elicitation_id,
                    response,
                },
            );
        }
    }
}
