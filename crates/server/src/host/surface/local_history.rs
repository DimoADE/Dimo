use std::{collections::HashMap, sync::Arc};

use agents::{
    AgentId, AgentKind, ImportedAgentMessageRole, LocalHistoryImportJobSnapshot,
    conversation::{ConversationEvent, ConversationInputBlock},
    load_configured_history_session, scan_configured_history,
    scan_configured_history_with_progress,
};
use application::ApplicationError;
use conversations::ConversationEventAppender;
use db::models::{
    conversation_event::AppendConversationEvent,
    conversation_turn::CreateConversationTurn,
    session::{CreateSession, SessionStatus},
    surface_host_store::SurfaceHostStore,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{AgentIdArgs, parse_uuid};
use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

impl ServerApplicationDomains {
    pub(super) async fn agent_scan_local_history(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentIdArgs = parse(args)?;
        let kind = AgentKind::from_lenient(args.agent_id.as_str()).ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "Agent `{}` does not expose local history",
                args.agent_id
            ))
        })?;
        let store = self.surface_host_store();
        let configured_env = store
            .load_agent_configured_env(args.agent_id.as_str())
            .await
            .map_err(internal_error)?;
        let bus = crate::host::events::current_host_events();
        let entries = tokio::task::spawn_blocking(move || {
            scan_configured_history_with_progress(kind, &configured_env, |progress| {
                bus.emit("local-history-scan-progress", progress);
            })
        })
        .await
        .map_err(internal_error)?
        .map_err(|error| ApplicationError::internal(error.to_string()))?;
        serialize(
            crate::host::local_history::assemble_local_history_scan_page(store.pool(), entries)
                .await
                .map_err(internal_error)?,
        )
    }

    pub(super) async fn agent_list_local_history(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let args: AgentIdArgs = parse(args)?;
        let kind = AgentKind::from_lenient(args.agent_id.as_str()).ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "Agent `{}` does not expose local history",
                args.agent_id
            ))
        })?;
        let entries =
            tokio::task::spawn_blocking(move || scan_configured_history(kind, &HashMap::new()))
                .await
                .map_err(internal_error)?
                .map_err(|error| ApplicationError::internal(error.to_string()))?;
        serialize(json!({
            "sessions": entries.into_iter().map(|entry| json!({
                "acpSessionId": entry.external_session_id,
                "cwd": entry.workspace_path.map(|path| path.display().to_string()).unwrap_or_default(),
                "title": entry.title,
                "updatedAt": entry.updated_at.map(|at| at.to_rfc3339()),
                "meta": { "source": "local_history", "messageCount": entry.message_count },
            })).collect::<Vec<_>>(),
            "nextCursor": Value::Null,
            "meta": { "source": "local_history" }
        }))
    }

    pub(super) async fn agent_import_local_history(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ImportArgs {
            agent_id: AgentId,
            workspace_id: String,
            acp_session_id: String,
            title: Option<String>,
        }
        let args: ImportArgs = parse(args)?;
        let workspace_id = parse_uuid("workspace_id", &args.workspace_id)?;
        let workspace = self.require_workspace(workspace_id).await?;
        let kind = AgentKind::from_lenient(args.agent_id.as_str()).ok_or_else(|| {
            ApplicationError::bad_request(format!(
                "Agent `{}` does not expose local history",
                args.agent_id
            ))
        })?;
        let store = self.surface_host_store();
        let configured_env = store
            .load_agent_configured_env(args.agent_id.as_str())
            .await
            .map_err(internal_error)?;
        let external_session_id = args.acp_session_id.clone();
        let imported = tokio::task::spawn_blocking(move || {
            load_configured_history_session(kind, &configured_env, &external_session_id)
        })
        .await
        .map_err(internal_error)?
        .map_err(|error| ApplicationError::internal(error.to_string()))?;
        let title = args
            .title
            .or_else(|| imported.title.clone())
            .or_else(|| Some(args.acp_session_id.clone()));
        let session = store
            .create_session(
                &CreateSession {
                    executor: Some(args.agent_id.to_string()),
                    agent_id: Some(args.agent_id.clone()),
                    provider_instance_id: None,
                    task_id: Some(workspace.task_id),
                    name: title,
                    initial_prompt: imported.messages.iter().find_map(|message| {
                        matches!(message.role, ImportedAgentMessageRole::User)
                            .then(|| message.content.trim().to_string())
                            .filter(|value| !value.is_empty())
                    }),
                    status: Some(SessionStatus::Done),
                },
                Uuid::new_v4(),
                workspace.id,
            )
            .await
            .map_err(internal_error)?;
        store
            .bind_conversation_external_id(session.id, &args.acp_session_id, &args.agent_id)
            .await
            .map_err(internal_error)?;
        append_imported_history_events(&store, session.id, &imported).await?;
        serialize(session)
    }

    pub(super) async fn agent_import_local_history_batch(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct BatchArgs {
            selections: Vec<agents::LocalHistoryImportSelection>,
        }
        let args: BatchArgs = parse(args)?;
        if args.selections.is_empty() {
            return Err(ApplicationError::bad_request(
                "Select at least one local conversation to import",
            ));
        }
        let snapshot = {
            let mut job = local_history_job()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if job.running {
                return Err(ApplicationError::conflict(
                    "A local conversation import is already running",
                ));
            }
            job.running = true;
            job.snapshot = LocalHistoryImportJobSnapshot::begin_running();
            job.snapshot.clone()
        };
        let mut guard = HistoryImportJobGuard::new(self.events.clone());
        let events = self.events.clone();
        let store = self.surface_host_store();
        let selections = args.selections;
        tokio::spawn(crate::host::events::bind_host_events(events, async move {
            let total = selections.len() as u32;
            let mut result = agents::LocalHistoryImportResult {
                imported: 0,
                skipped: 0,
                failed: 0,
                conversation_ids: Vec::new(),
                errors: Vec::new(),
            };
            for (index, selection) in selections.iter().enumerate() {
                let progress = agents::LocalHistoryImportProgress::for_selection(
                    index as u32 + 1,
                    total,
                    selection,
                    selection.title.clone(),
                    agents::LocalHistoryImportPhase::Loading,
                    &result,
                );
                apply_history_progress(progress);
                match import_one_history_selection(&store, selection).await {
                    Ok(HistorySelectionOutcome::Created(conversation_id)) => {
                        result.imported += 1;
                        result.conversation_ids.push(conversation_id);
                        // New rows only. An existing Dimo conversation that already
                        // owns this external id is left untouched below.
                        crate::host::events::current_host_events().emit(
                            "workspace-sessions-changed",
                            serde_json::json!({
                                "workspace_id": selection.workspace_id,
                                "conversation_id": conversation_id,
                            }),
                        );
                        apply_history_progress(
                            agents::LocalHistoryImportProgress::for_selection(
                                index as u32 + 1,
                                total,
                                selection,
                                selection.title.clone(),
                                agents::LocalHistoryImportPhase::Imported,
                                &result,
                            )
                            .with_conversation(conversation_id, selection.workspace_id),
                        );
                    }
                    Ok(HistorySelectionOutcome::AlreadyPresent) => {
                        result.skipped += 1;
                        apply_history_progress(agents::LocalHistoryImportProgress::for_selection(
                            index as u32 + 1,
                            total,
                            selection,
                            selection.title.clone(),
                            agents::LocalHistoryImportPhase::Skipped,
                            &result,
                        ));
                    }
                    Err(error) => {
                        result.failed += 1;
                        let message = error.to_string();
                        result.errors.push(message.clone());
                        apply_history_progress(
                            agents::LocalHistoryImportProgress::for_selection(
                                index as u32 + 1,
                                total,
                                selection,
                                selection.title.clone(),
                                agents::LocalHistoryImportPhase::Failed,
                                &result,
                            )
                            .with_error(message),
                        );
                    }
                }
            }
            let snapshot = {
                let mut job = local_history_job()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                job.running = false;
                job.snapshot.finish(result);
                guard.mark_completed();
                job.snapshot.clone()
            };
            crate::host::events::current_host_events()
                .emit("local-history-import-progress", snapshot);
        }));
        serialize(snapshot)
    }
}

pub(super) async fn append_imported_history_events(
    store: &SurfaceHostStore,
    conversation_id: Uuid,
    session: &agents::ImportedAgentSession,
) -> Result<(), ApplicationError> {
    let mut current_turn_id: Option<Uuid> = None;
    let mut imported_any_turn = false;
    for (index, message) in session.messages.iter().enumerate() {
        match message.role {
            ImportedAgentMessageRole::User => {
                if let Some(prev_turn_id) = current_turn_id.take() {
                    complete_imported_history_turn(store, conversation_id, prev_turn_id).await?;
                }
                let blocks = vec![ConversationInputBlock::Text {
                    text: message.content.clone(),
                }];
                let turn = store
                    .create_pending_conversation_turn(
                        Uuid::new_v4(),
                        CreateConversationTurn {
                            conversation_id,
                            prompt_id: None,
                            text_preview: Some(message.content.as_str()),
                            input_blocks_json: &serde_json::to_string(&blocks)
                                .map_err(internal_error)?,
                        },
                    )
                    .await
                    .map_err(internal_error)?;
                append_history_event(
                    store,
                    conversation_id,
                    Some(turn.id),
                    ConversationEvent::UserTurnCreated {
                        blocks,
                        workflow_refs: Vec::new(),
                        visibility: agents::ConversationInputVisibility::User,
                        internal_event_kind: None,
                    },
                    &format!("import-user-{index}"),
                )
                .await?;
                current_turn_id = Some(turn.id);
                imported_any_turn = true;
            }
            ImportedAgentMessageRole::Assistant => {
                let turn_id = match current_turn_id {
                    Some(turn_id) => turn_id,
                    None => continue,
                };
                append_history_event(
                    store,
                    conversation_id,
                    Some(turn_id),
                    ConversationEvent::AssistantTextDelta {
                        text: message.content.clone(),
                        message_id: Some(message.imported_agent_message_id(index)),
                    },
                    &format!("import-assistant-{index}"),
                )
                .await?;
            }
            _ => {}
        }
    }
    if let Some(last_turn_id) = current_turn_id.take() {
        complete_imported_history_turn(store, conversation_id, last_turn_id).await?;
    }
    if imported_any_turn {
        conversations::workbench_status::mark_latest_turn_viewed(store.pool(), conversation_id)
            .await
            .map_err(internal_error)?;
    }
    Ok(())
}

async fn complete_imported_history_turn(
    store: &SurfaceHostStore,
    conversation_id: Uuid,
    turn_id: Uuid,
) -> Result<(), ApplicationError> {
    append_history_event(
        store,
        conversation_id,
        Some(turn_id),
        ConversationEvent::TurnCompleted {
            stop_reason: Some("end_turn".to_string()),
        },
        &format!("import-turn-completed-{turn_id}"),
    )
    .await
}

async fn append_history_event(
    store: &SurfaceHostStore,
    conversation_id: Uuid,
    turn_id: Option<Uuid>,
    event: ConversationEvent,
    idempotency_key: &str,
) -> Result<(), ApplicationError> {
    let event_kind = serde_json::to_value(&event)
        .map_err(internal_error)?
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let normalized_json = serde_json::to_string(&event).map_err(internal_error)?;
    ConversationEventAppender::append(
        store.pool(),
        AppendConversationEvent {
            id: Uuid::new_v4(),
            conversation_id,
            turn_id,
            binding_id: None,
            connection_id: None,
            prompt_id: None,
            source: "import",
            event_kind: &event_kind,
            normalized_json: &normalized_json,
            raw_json: None,
            idempotency_key: Some(idempotency_key),
        },
    )
    .await
    .map_err(internal_error)?;
    Ok(())
}

pub(super) struct LocalHistoryImportRuntime {
    pub(super) running: bool,
    pub(super) snapshot: LocalHistoryImportJobSnapshot,
}

pub(super) struct HistoryImportJobGuard {
    completed: bool,
    events: Arc<crate::host::events::HostEventBus>,
}

impl HistoryImportJobGuard {
    pub(super) fn new(events: Arc<crate::host::events::HostEventBus>) -> Self {
        Self {
            completed: false,
            events,
        }
    }

    fn mark_completed(&mut self) {
        self.completed = true;
    }
}

impl Drop for HistoryImportJobGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let snapshot = {
            let mut job = local_history_job()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            job.running = false;
            if matches!(
                job.snapshot.status,
                agents::LocalHistoryImportJobStatus::Running
            ) {
                job.snapshot
                    .fail_to_start("Local conversation import terminated unexpectedly".to_string());
            }
            job.snapshot.clone()
        };
        self.events.emit("local-history-import-progress", snapshot);
    }
}

pub(super) fn local_history_job() -> &'static std::sync::Mutex<LocalHistoryImportRuntime> {
    static JOB: std::sync::OnceLock<std::sync::Mutex<LocalHistoryImportRuntime>> =
        std::sync::OnceLock::new();
    JOB.get_or_init(|| {
        std::sync::Mutex::new(LocalHistoryImportRuntime {
            running: false,
            snapshot: LocalHistoryImportJobSnapshot::default(),
        })
    })
}

fn apply_history_progress(progress: agents::LocalHistoryImportProgress) {
    let snapshot = {
        let mut job = local_history_job()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        job.snapshot.apply_progress(progress);
        job.snapshot.clone()
    };
    crate::host::events::current_host_events().emit("local-history-import-progress", snapshot);
}

enum HistorySelectionOutcome {
    Created(Uuid),
    /// The external session is already bound to a live Dimo conversation.
    /// Leave that conversation's messages and workspace as they are.
    AlreadyPresent,
}

async fn import_one_history_selection(
    store: &SurfaceHostStore,
    selection: &agents::LocalHistoryImportSelection,
) -> Result<HistorySelectionOutcome, ApplicationError> {
    if store
        .find_conversation_by_external_id(&selection.external_session_id, &selection.agent_id)
        .await
        .map_err(internal_error)?
        .is_some()
    {
        return Ok(HistorySelectionOutcome::AlreadyPresent);
    }
    let kind = AgentKind::from_lenient(selection.agent_id.as_str()).ok_or_else(|| {
        ApplicationError::bad_request(format!(
            "Agent `{}` does not expose local history",
            selection.agent_id
        ))
    })?;
    let configured_env = store
        .load_agent_configured_env(selection.agent_id.as_str())
        .await
        .map_err(internal_error)?;
    let external_session_id = selection.external_session_id.clone();
    let imported = tokio::task::spawn_blocking(move || {
        load_configured_history_session(kind, &configured_env, &external_session_id)
    })
    .await
    .map_err(internal_error)?
    .map_err(|error| ApplicationError::internal(error.to_string()))?;
    let workspace = store
        .find_workspace_by_id(selection.workspace_id)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| ApplicationError::not_found("workspace not found"))?;
    let session = store
        .create_session(
            &CreateSession {
                executor: Some(selection.agent_id.to_string()),
                agent_id: Some(selection.agent_id.clone()),
                provider_instance_id: None,
                task_id: Some(workspace.task_id),
                name: imported.title.clone(),
                initial_prompt: None,
                status: Some(SessionStatus::Done),
            },
            Uuid::new_v4(),
            workspace.id,
        )
        .await
        .map_err(internal_error)?;
    store
        .bind_conversation_external_id(
            session.id,
            &selection.external_session_id,
            &selection.agent_id,
        )
        .await
        .map_err(internal_error)?;
    append_imported_history_events(store, session.id, &imported).await?;
    Ok(HistorySelectionOutcome::Created(session.id))
}
