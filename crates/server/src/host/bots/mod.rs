//! HostCommand single-seam handlers for all 60 `bot_v2.*` and `group_v2.*` commands.
//!
//! Strict `[I2]` Port Purity: this module delegates 100% of operations through `crates/bots`
//! service traits and `BotRuntime` helpers on `domains.bots` and never touches database internals directly.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use agents::ConversationFileRef;
use api_types::bot_v2::{
    BotHostEvent, BotItemStatus, BotStatus, ConnectorBindingKind, ConnectorOAuthStartRequest,
    ConnectorOwnerKind, ConnectorProviderProbeRequest, ConnectorQuickConnectRequest,
    ConnectorSetupStartRequest, ConnectorTokenConnectRequest, CreateBotItemRequest,
    CreateBotRequest, DispatchWorkerRequest, GoogleSetupAnswerRequest, GoogleSetupImportKeyRequest,
    GoogleSetupStartOAuthRequest, GoogleSetupStartRequest, GoogleSetupStopRequest,
    ResolveNeedsYouRequest, UpdateBotItemRequest, UpdateBotRequest, deserialize_double_option,
};
use application::{ApplicationError, DomainCommand};
use bots::{
    BotConnectorService, BotError, BotHomeService, BotItemService, BotMemoryService,
    BotWorkerOrchestrator, GroupSpaceV2Service,
    connectors::{SaveConnectorAccountInput, UpsertConnectorBindingInput},
    group::{CreateGroupSpaceV2Input, UpdateGroupSpaceV2Input},
    home::BotBundleImportRequest,
    items::BotItemListQuery,
    memory::{
        BUILTIN_LOOK_AROUND_ID, BUILTIN_MEMORY_TIDY_UP_ID, MemoryTidyTriggerRequest,
        UpdateBotAutomationPatch,
    },
};
use chrono::Utc;
use deployment::Deployment;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::domains::ServerApplicationDomains;

const DEFAULT_TIDY_HISTORY_LIMIT: usize = 20;

/// Returns `true` for all 79 `bot_v2.*` and `group_v2.*` Host Commands.
pub const fn handles(command: DomainCommand) -> bool {
    matches!(
        command,
        DomainCommand::BotV2List
            | DomainCommand::BotV2Get
            | DomainCommand::BotV2Create
            | DomainCommand::BotV2Update
            | DomainCommand::BotV2Delete
            | DomainCommand::BotV2HomeListFiles
            | DomainCommand::BotV2HomeReadFile
            | DomainCommand::BotV2HomeWriteFile
            | DomainCommand::BotV2HomeDeleteFile
            | DomainCommand::BotV2ExportBundle
            | DomainCommand::BotV2ImportBundle
            | DomainCommand::BotV2ItemsList
            | DomainCommand::BotV2ItemCreate
            | DomainCommand::BotV2ItemUpdate
            | DomainCommand::BotV2ItemResolveNeedsYou
            | DomainCommand::BotV2WorkerDispatch
            | DomainCommand::BotV2WorkerInspect
            | DomainCommand::BotV2WorkerSteer
            | DomainCommand::BotV2WorkerCancel
            | DomainCommand::BotV2WorkerHandOver
            | DomainCommand::BotV2WorkerTransfer
            | DomainCommand::BotV2SessionHandToBot
            | DomainCommand::BotV2WorkspaceTopology
            | DomainCommand::BotV2MemoryGet
            | DomainCommand::BotV2MemoryTidyRun
            | DomainCommand::BotV2MemoryTidyHistory
            | DomainCommand::BotV2MemoryTidyUndo
            | DomainCommand::BotV2MemoryReaddGuardList
            | DomainCommand::BotV2AutomationsList
            | DomainCommand::BotV2AutomationUpdate
            | DomainCommand::BotV2ConnectorAccountsList
            | DomainCommand::BotV2ConnectorAccountSave
            | DomainCommand::BotV2ConnectorBindingsList
            | DomainCommand::BotV2ConnectorBindingUpsert
            | DomainCommand::BotV2ConnectorBindingDelete
            | DomainCommand::BotV2ConnectorOffersList
            | DomainCommand::BotV2ConnectorOfferAccept
            | DomainCommand::BotV2ConnectorOfferDecide
            | DomainCommand::BotV2ConnectorSetupStart
            | DomainCommand::BotV2ConnectorOAuthStart
            | DomainCommand::BotV2ConnectorOAuthStatus
            | DomainCommand::BotV2ConnectorTokenConnect
            | DomainCommand::BotV2ConnectorProviderProbe
            | DomainCommand::BotV2ConnectorQuickConnect
            | DomainCommand::BotV2GoogleSetupGet
            | DomainCommand::BotV2GoogleSetupStart
            | DomainCommand::BotV2GoogleSetupAnswer
            | DomainCommand::BotV2GoogleSetupStop
            | DomainCommand::BotV2GoogleSetupImportKey
            | DomainCommand::BotV2GoogleSetupStartOAuth
            | DomainCommand::BotV2GoogleSetupCheckReadiness
            | DomainCommand::BotV2ChatEnsure
            | DomainCommand::BotV2ChatSend
            | DomainCommand::BotV2ChatListSessions
            | DomainCommand::BotV2ChatNewSession
            | DomainCommand::BotV2ChatSwitchSession
            | DomainCommand::BotV2ChatDeleteSession
            | DomainCommand::BotV2Notify
            | DomainCommand::BotV2MigrationStatus
            | DomainCommand::BotV2MigrationResolve
            | DomainCommand::GroupV2List
            | DomainCommand::GroupV2Get
            | DomainCommand::GroupV2Create
            | DomainCommand::GroupV2Update
            | DomainCommand::GroupV2Delete
            | DomainCommand::GroupV2ItemsList
            | DomainCommand::GroupV2ChatList
            | DomainCommand::GroupV2ChatSend
            | DomainCommand::GroupV2ChatListSessions
            | DomainCommand::GroupV2ChatNewSession
            | DomainCommand::GroupV2ChatSwitchSession
            | DomainCommand::GroupV2ChatDeleteSession
            | DomainCommand::GroupV2CharterRead
            | DomainCommand::GroupV2CharterWrite
            | DomainCommand::GroupV2HomeList
            | DomainCommand::GroupV2HomeRead
            | DomainCommand::GroupV2HomeWrite
            | DomainCommand::GroupV2UsageSummary
            | DomainCommand::GroupV2InteractiveCardsList
    )
}

/// Dispatches any `bot_v2.*` or `group_v2.*` [`DomainCommand`] through `domains.bots` traits.
pub async fn dispatch(
    domains: &ServerApplicationDomains,
    command: DomainCommand,
    args: Value,
) -> Result<Value, ApplicationError> {
    let bots = &domains.bots;
    let global_default_agent = domains
        .deployment
        .config()
        .read()
        .await
        .executor_profile
        .executor
        .clone();
    bots.set_global_default_agent(Some(global_default_agent.clone()));

    match command {
        DomainCommand::BotV2List => {
            let input: BotListArgs = parse_args_or_default(args)?;
            let mut list = bots
                .homes
                .list_bots(input.status)
                .await
                .map_err(map_bot_error)?;
            bots.enrich_bots_with_last_message(&mut list).await;
            to_json(list)
        }
        DomainCommand::BotV2Get => {
            let input: BotIdArgs = parse_args(args)?;
            let mut bot = bots
                .homes
                .get_bot(&input.bot_id)
                .await
                .map_err(map_bot_error)?;
            bots.enrich_bots_with_last_message(std::slice::from_mut(&mut bot))
                .await;
            to_json(bot)
        }
        DomainCommand::BotV2Create => {
            let request: CreateBotRequest = parse_wrapped_or_flat(args, "request")?;
            let skip_bootstrap_greeting = request.skip_bootstrap_greeting;
            let initial_session_mode = request.initial_session_mode.clone();
            let initial_session_config = request.initial_session_config.clone();
            let explicit_preferred_language = request.preferred_language.clone();
            let created = bots
                .homes
                .create_bot(request)
                .await
                .map_err(map_bot_error)?;
            bots.watch_bot_home(&created.id, Path::new(&created.home_path));

            let has_initial_controls = initial_session_mode
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
                || initial_session_config
                    .as_ref()
                    .is_some_and(|m| !m.is_empty());

            // Pre-create the Bot's primary conversation once and apply any requested initial
            // session controls before spawning the background greeting turn so CreateBotDialog,
            // BotChatTab, and the greeting turn do not contend on chat_ensure_lock or
            // preparation_lock.
            let ensured = if !skip_bootstrap_greeting || has_initial_controls {
                match bots.ensure_bot_chat(&created.id).await {
                    Ok(ensured) => {
                        if has_initial_controls {
                            bots.apply_initial_session_controls(
                                &ensured.conversation_id,
                                initial_session_mode.as_deref(),
                                initial_session_config.as_ref(),
                            )
                            .await;
                        }
                        Some(ensured)
                    }
                    Err(error) => {
                        tracing::debug!(
                            bot_id = %created.id,
                            %error,
                            "failed to pre-ensure bot chat during bot_v2.create"
                        );
                        None
                    }
                }
            } else {
                None
            };

            let domains_clone = domains.clone();
            let created_clone = created.clone();
            tokio::spawn(async move {
                let greeting_fut = async {
                    if !skip_bootstrap_greeting {
                        let greeting_language = resolve_user_dimo_greeting_language(
                            &domains_clone,
                            explicit_preferred_language.as_deref(),
                        )
                        .await;
                        domains_clone
                            .bots
                            .dispatch_bot_bootstrap_greeting_with_options(
                                &created_clone,
                                ensured,
                                greeting_language,
                            )
                            .await;
                    }
                };
                let automations_fut =
                    sync_builtin_automations_for_bot(&domains_clone, &created_clone.id);
                tokio::join!(greeting_fut, automations_fut);
            });
            to_json(created)
        }
        DomainCommand::BotV2Update => {
            let (bot_id, request) = parse_bot_update_args(args)?;
            let updated = bots
                .homes
                .update_bot(&bot_id, request)
                .await
                .map_err(map_bot_error)?;
            if matches!(updated.status, BotStatus::Archived | BotStatus::Paused) {
                bots.revoke_and_evict_bot_mcp(&updated.id).await;
            }
            to_json(updated)
        }
        DomainCommand::BotV2Delete => {
            let input: BotDeleteArgs = parse_args(args)?;
            // Stop watching and evict relay tokens/stdio subprocesses before removing the
            // directory so OS file handles (especially on Windows) do not block removal.
            bots.unwatch_bot_home(&input.bot_id);
            bots.revoke_and_evict_bot_mcp(&input.bot_id).await;
            if let Err(err) = bots.remove_bot_from_all_groups(&input.bot_id).await {
                tracing::warn!(
                    bot_id = %input.bot_id,
                    error = %err,
                    "failed to remove deleted bot from group memberships"
                );
            }
            let deleted = bots
                .homes
                .delete_bot(&input.bot_id, input.delete_home_dir.unwrap_or(false))
                .await
                .map_err(map_bot_error)?;
            if deleted {
                if let Err(err) = bots
                    .cleanup_owner_connector_bindings(ConnectorOwnerKind::Bot, &input.bot_id)
                    .await
                {
                    tracing::warn!(
                        bot_id = %input.bot_id,
                        error = %err,
                        "failed to clean up polymorphic connector bindings for deleted bot"
                    );
                }
                if let Err(err) = domains.remove_bot_builtin_automations(&input.bot_id).await {
                    tracing::warn!(
                        bot_id = %input.bot_id,
                        error = %err,
                        "failed to remove built-in Pulse automations for deleted bot"
                    );
                }
                match bots.cleanup_bot_pulse_rules(&input.bot_id).await {
                    Ok(deleted_rule_ids) if !deleted_rule_ids.is_empty() => {
                        for rule_id in &deleted_rule_ids {
                            domains.pulse_engine.disarm_rule_sla(rule_id);
                        }
                        domains.emit_pulse_deck_changed();
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(
                            bot_id = %input.bot_id,
                            error = %err,
                            "failed to cascade-delete user-created Pulse rules for deleted bot"
                        );
                    }
                }
            }
            to_json(deleted)
        }
        DomainCommand::BotV2HomeListFiles => {
            let input: HomeListFilesArgs = parse_args(args)?;
            let entries = bots
                .homes
                .list_home_files(&input.bot_id, input.subdir.as_deref())
                .await
                .map_err(map_bot_error)?;
            to_json(entries)
        }
        DomainCommand::BotV2HomeReadFile => {
            let input: HomeReadFileArgs = parse_args(args)?;
            let file = bots
                .homes
                .read_home_file(&input.bot_id, &input.relative_path)
                .await
                .map_err(map_bot_error)?;
            to_json(file)
        }
        DomainCommand::BotV2HomeWriteFile => {
            let input: HomeWriteFileArgs = parse_args(args)?;
            let file = bots
                .homes
                .write_home_file(&input.bot_id, &input.relative_path, &input.content)
                .await
                .map_err(map_bot_error)?;
            to_json(file)
        }
        DomainCommand::BotV2HomeDeleteFile => {
            let input: HomeReadFileArgs = parse_args(args)?;
            let deleted = bots
                .homes
                .delete_home_file(&input.bot_id, &input.relative_path)
                .await
                .map_err(map_bot_error)?;
            to_json(deleted)
        }
        DomainCommand::BotV2ExportBundle => {
            let input: ExportBundleArgs = parse_args(args)?;
            let dest_path = match input
                .dest_zip_path
                .as_deref()
                .map(str::trim)
                .filter(|path| !path.is_empty())
            {
                Some(explicit) => {
                    let candidate = PathBuf::from(explicit);
                    if candidate.is_absolute() {
                        candidate
                    } else {
                        if candidate
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir))
                        {
                            return Err(map_bot_error(BotError::PathTraversal(
                                "dest_zip_path cannot contain parent directory traversal (`..`)"
                                    .to_string(),
                            )));
                        }
                        bots.exports_dir.join(candidate)
                    }
                }
                None => {
                    let bot = bots
                        .homes
                        .get_bot(&input.bot_id)
                        .await
                        .map_err(map_bot_error)?;
                    let stamp = Utc::now().format("%Y%m%d-%H%M%S");
                    bots.exports_dir
                        .join(format!("{}-{stamp}.dimo-bot.zip", bot.slug))
                }
            };
            let exported = bots
                .homes
                .export_bundle(&input.bot_id, &dest_path)
                .await
                .map_err(map_bot_error)?;
            to_json(exported)
        }
        DomainCommand::BotV2ImportBundle => {
            let input: ImportBundleArgs = parse_args(args)?;
            let imported = bots
                .homes
                .import_bundle(BotBundleImportRequest {
                    archive_path: PathBuf::from(input.archive_path),
                    override_slug: input.override_slug,
                    override_name: input.override_name,
                })
                .await
                .map_err(map_bot_error)?;
            sync_builtin_automations_for_bot(domains, &imported.id).await;
            bots.watch_bot_home(&imported.id, Path::new(&imported.home_path));
            to_json(imported)
        }
        DomainCommand::BotV2ItemsList => {
            let input: ItemsListArgs = parse_args(args)?;
            let query_limit = if input.group_id.is_some() {
                None
            } else {
                input.limit
            };
            let mut items = bots
                .items
                .list_items(BotItemListQuery {
                    bot_id: input.bot_id,
                    status: input.status,
                    limit: query_limit,
                })
                .await
                .map_err(map_bot_error)?;
            if let Some(group_id) = input.group_id.as_deref() {
                items.retain(|item| item.group_id.as_deref() == Some(group_id));
                if let Some(limit) = input.limit {
                    items.truncate(limit);
                }
            }
            let mut workers_by_item_id = HashMap::with_capacity(items.len());
            for item in &items {
                let workers = bots
                    .workers
                    .list_item_workers(&item.id)
                    .await
                    .unwrap_or_default();
                workers_by_item_id.insert(item.id.clone(), workers);
            }
            Ok(json!({
                "items": items,
                "workersByItemId": workers_by_item_id,
            }))
        }
        DomainCommand::BotV2ItemCreate => {
            let request: CreateBotItemRequest = parse_wrapped_or_flat(args, "request")?;
            let item = bots
                .items
                .create_item(request)
                .await
                .map_err(map_bot_error)?;
            to_json(item)
        }
        DomainCommand::BotV2ItemUpdate => {
            let request: UpdateBotItemRequest = parse_wrapped_or_flat(args, "request")?;
            let item = bots
                .items
                .update_item(request)
                .await
                .map_err(map_bot_error)?;
            to_json(item)
        }
        DomainCommand::BotV2ItemResolveNeedsYou => {
            let request: ResolveNeedsYouRequest = parse_wrapped_or_flat(args, "request")?;
            let decision = request.decision.clone();
            let note = request.note.clone();
            let item = bots
                .items
                .resolve_needs_you(request)
                .await
                .map_err(map_bot_error)?;
            bots.on_needs_you_resolved(&item, &decision, note.as_deref())
                .await;
            to_json(item)
        }
        DomainCommand::BotV2WorkerDispatch => {
            let mut request: DispatchWorkerRequest = parse_wrapped_or_flat(args, "request")?;
            let has_explicit_agent = request
                .agent_id
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty());
            if !has_explicit_agent
                && let Ok(bot) = bots.homes.get_bot(&request.bot_id).await
                && bot
                    .default_agent_id
                    .as_deref()
                    .map(str::trim)
                    .is_none_or(str::is_empty)
            {
                request.agent_id = Some(global_default_agent.as_str().to_string());
            }
            let completion_wake = request.completion_wake;
            let worker = bots
                .workers
                .dispatch_worker(request)
                .await
                .map_err(map_bot_error)?;
            bots.record_worker_completion_wake(&worker.id, completion_wake)
                .await;
            to_json(worker)
        }
        DomainCommand::BotV2WorkerInspect => {
            let input: WorkerRunIdArgs = parse_args(args)?;
            let snapshot = bots
                .workers
                .inspect_worker(&input.worker_run_id)
                .await
                .map_err(map_bot_error)?;
            to_json(snapshot)
        }
        DomainCommand::BotV2WorkerSteer => {
            let input: WorkerSteerArgs = parse_args(args)?;
            let worker = bots
                .workers
                .steer_worker(&input.worker_run_id, &input.instruction)
                .await
                .map_err(map_bot_error)?;
            to_json(worker)
        }
        DomainCommand::BotV2WorkerCancel => {
            let input: WorkerCancelArgs = parse_args(args)?;
            let worker = bots
                .workers
                .cancel_worker(&input.worker_run_id, input.reason.as_deref())
                .await
                .map_err(map_bot_error)?;
            bots.relay_tokens.revoke_by_worker_run_id(&worker.id);
            to_json(worker)
        }
        DomainCommand::BotV2WorkerHandOver => {
            let input: WorkerRunIdArgs = parse_args(args)?;
            let result = bots
                .workers
                .hand_over_worker(&input.worker_run_id)
                .await
                .map_err(map_bot_error)?;
            bots.relay_tokens
                .revoke_by_worker_run_id(&input.worker_run_id);
            to_json(result)
        }
        DomainCommand::BotV2WorkerTransfer => {
            let input: WorkerTransferArgs = parse_args(args)?;
            let result = bots
                .transfer_worker_to_bot(
                    &input.worker_run_id,
                    &input.target_bot_id,
                    input.note.as_deref(),
                )
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2SessionHandToBot => {
            let input: SessionHandToBotArgs = parse_args(args)?;
            let result = bots
                .hand_session_to_bot(
                    &input.conversation_id,
                    &input.target_bot_id,
                    input.title.as_deref(),
                    input.note.as_deref(),
                )
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2WorkspaceTopology => {
            let snapshot = bots
                .workers
                .workspace_topology()
                .await
                .map_err(map_bot_error)?;
            to_json(snapshot)
        }
        DomainCommand::BotV2MemoryGet => {
            let input: BotIdArgs = parse_args(args)?;
            let snapshot = bots
                .memory
                .get_memory_snapshot(&input.bot_id)
                .await
                .map_err(map_bot_error)?;
            to_json(snapshot)
        }
        DomainCommand::BotV2MemoryTidyRun => {
            let input: MemoryTidyRunArgs = parse_args(args)?;
            let dry_run = input.dry_run.unwrap_or(false);
            let run = bots
                .trigger_tidy_up(MemoryTidyTriggerRequest {
                    bot_id: input.bot_id.clone(),
                    dry_run,
                    model_override: input.model_override,
                })
                .await
                .map_err(map_bot_error)?;
            if !dry_run {
                bots.emit_event(BotHostEvent::BotMemoryTidyUpdated {
                    bot_id: run.bot_id.clone(),
                    run_id: run.id.clone(),
                    status: run.status,
                });
            }
            to_json(run)
        }
        DomainCommand::BotV2MemoryTidyHistory => {
            let input: MemoryTidyHistoryArgs = parse_args(args)?;
            let limit = input.limit.unwrap_or(DEFAULT_TIDY_HISTORY_LIMIT);
            let history = bots
                .memory
                .list_tidy_history(&input.bot_id, limit)
                .await
                .map_err(map_bot_error)?;
            to_json(history)
        }
        DomainCommand::BotV2MemoryTidyUndo => {
            let input: MemoryTidyUndoArgs = parse_args(args)?;
            let run = bots
                .memory
                .undo_tidy_run(&input.bot_id, &input.run_id)
                .await
                .map_err(map_bot_error)?;
            bots.emit_event(BotHostEvent::BotMemoryTidyUpdated {
                bot_id: run.bot_id.clone(),
                run_id: run.id.clone(),
                status: run.status,
            });
            to_json(run)
        }
        DomainCommand::BotV2MemoryReaddGuardList => {
            let input: BotIdArgs = parse_args(args)?;
            let entries = bots
                .memory
                .list_readd_guard_entries(&input.bot_id)
                .await
                .map_err(map_bot_error)?;
            to_json(entries)
        }
        DomainCommand::BotV2AutomationsList => {
            let input: BotIdArgs = parse_args(args)?;
            let automations = bots
                .memory
                .list_automations(&input.bot_id)
                .await
                .map_err(map_bot_error)?;
            to_json(automations)
        }
        DomainCommand::BotV2AutomationUpdate => {
            let input: AutomationUpdateArgs = parse_args(args)?;
            let updated = bots
                .memory
                .update_automation(
                    &input.bot_id,
                    &input.automation_id,
                    UpdateBotAutomationPatch {
                        enabled: input.enabled,
                        schedule: input.schedule,
                        model_id: input.model_id,
                        config_json: input.config_json,
                    },
                )
                .await
                .map_err(map_bot_error)?;

            if let Ok(all) = bots.memory.list_automations(&input.bot_id).await {
                let tidy = all
                    .iter()
                    .find(|item| item.kind == BUILTIN_MEMORY_TIDY_UP_ID);
                let look_around = all.iter().find(|item| item.kind == BUILTIN_LOOK_AROUND_ID);
                if let Err(err) = domains
                    .sync_bot_builtin_automations(&input.bot_id, tidy, look_around)
                    .await
                {
                    tracing::warn!(
                        bot_id = %input.bot_id,
                        automation_id = %input.automation_id,
                        error = %err,
                        "failed to sync updated built-in bot automation to PulseEngine"
                    );
                }
            }
            bots.emit_event(BotHostEvent::BotChanged {
                bot_id: input.bot_id,
            });
            to_json(updated)
        }
        DomainCommand::BotV2ConnectorAccountsList => {
            let input: ConnectorAccountsListArgs = parse_args_or_default(args)?;
            let accounts = bots
                .connectors
                .list_accounts(input.provider.as_deref())
                .await
                .map_err(map_bot_error)?;
            to_json(accounts)
        }
        DomainCommand::BotV2ConnectorAccountSave => {
            let input: SaveConnectorAccountInput = parse_wrapped_or_flat(args, "input")?;
            let saved = bots
                .connectors
                .save_account(input)
                .await
                .map_err(map_bot_error)?;
            to_json(saved)
        }
        DomainCommand::BotV2ConnectorBindingsList => {
            let input: ConnectorBindingsListArgs = parse_args(args)?;
            let bindings = bots
                .connectors
                .list_bindings(input.owner_kind, &input.owner_id)
                .await
                .map_err(map_bot_error)?;
            to_json(bindings)
        }
        DomainCommand::BotV2ConnectorBindingUpsert => {
            let input: UpsertConnectorBindingInput = parse_wrapped_or_flat(args, "input")?;
            let saved = bots
                .connectors
                .upsert_binding(input)
                .await
                .map_err(map_bot_error)?;
            bots.evict_connector_binding_stdio(&saved.binding_id).await;
            crate::chat_inbound::notify_chat_inbound_reconcile();
            to_json(saved)
        }
        DomainCommand::BotV2ConnectorBindingDelete => {
            let input: ConnectorBindingDeleteArgs = parse_args(args)?;
            let deleted = bots
                .connectors
                .delete_binding(input.owner_kind, &input.owner_id, &input.binding_id)
                .await
                .map_err(map_bot_error)?;
            if deleted {
                bots.evict_connector_binding_stdio(&input.binding_id).await;
                crate::chat_inbound::notify_chat_inbound_reconcile();
            }
            to_json(deleted)
        }
        DomainCommand::BotV2ConnectorOffersList => {
            let input: BotScopedQueryArgs = parse_args(args)?;
            let offers = bots
                .list_connector_offers_for_scope(&input.bot_id, input.group_id.as_deref())
                .await
                .map_err(map_bot_error)?;
            to_json(offers)
        }
        DomainCommand::BotV2ConnectorOfferAccept => {
            let input: ConnectorOfferDecideArgs = parse_wrapped_or_flat(args, "input")?;
            let decision = input.decision.as_deref().unwrap_or("accept");
            let result = bots
                .decide_connector_offer(
                    &input.bot_id,
                    &input.offer_id,
                    decision,
                    input.binding_id.as_deref(),
                    input.connector_kind,
                    input.account_id,
                    input.endpoint_url,
                    input.config_json,
                    input.allowed_tools,
                    input.inheritable_by_workers,
                )
                .await
                .map_err(map_bot_error)?;
            if let Some(ref binding) = result.binding {
                bots.evict_connector_binding_stdio(&binding.binding_id)
                    .await;
                crate::chat_inbound::notify_chat_inbound_reconcile();
            }
            match result.binding {
                Some(binding) => to_json(binding),
                None => to_json(result),
            }
        }
        DomainCommand::BotV2ConnectorOfferDecide => {
            let input: ConnectorOfferDecideArgs = parse_wrapped_or_flat(args, "input")?;
            let decision = input.decision.as_deref().unwrap_or("accept");
            let result = bots
                .decide_connector_offer(
                    &input.bot_id,
                    &input.offer_id,
                    decision,
                    input.binding_id.as_deref(),
                    input.connector_kind,
                    input.account_id,
                    input.endpoint_url,
                    input.config_json,
                    input.allowed_tools,
                    input.inheritable_by_workers,
                )
                .await
                .map_err(map_bot_error)?;
            if let Some(ref binding) = result.binding {
                bots.evict_connector_binding_stdio(&binding.binding_id)
                    .await;
                crate::chat_inbound::notify_chat_inbound_reconcile();
            }
            to_json(result)
        }
        DomainCommand::BotV2ConnectorSetupStart => {
            let input: ConnectorSetupStartRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots
                .start_guided_connector_setup(
                    &input.bot_id,
                    &input.provider,
                    input.reason.as_deref(),
                    input.origin,
                )
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2ConnectorOAuthStart => {
            let input: ConnectorOAuthStartRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots
                .connector_oauth
                .start_oauth(input)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2ConnectorOAuthStatus => {
            let input: ConnectorOAuthStatusArgs = parse_args(args)?;
            let result = bots
                .connector_oauth
                .oauth_status(&input.session_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2ConnectorTokenConnect => {
            let input: ConnectorTokenConnectRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots
                .connector_oauth
                .connect_with_token(input)
                .await
                .map_err(map_bot_error)?;
            bots.evict_connector_binding_stdio(&result.binding.binding_id)
                .await;
            to_json(result)
        }
        DomainCommand::BotV2ConnectorProviderProbe => {
            let input: ConnectorProviderProbeRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots
                .connector_provider_probe(&input.bot_id, &input.provider)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2ConnectorQuickConnect => {
            let input: ConnectorQuickConnectRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots
                .connector_quick_connect(input)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2GoogleSetupGet => {
            let input: BotScopedQueryArgs = parse_args(args)?;
            let result = bots
                .google_setup_get_for_scope(&input.bot_id, input.group_id.as_deref())
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2GoogleSetupStart => {
            let input: GoogleSetupStartRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots
                .google_setup_start(input)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2GoogleSetupAnswer => {
            let input: GoogleSetupAnswerRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots
                .google_setup_answer(input)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2GoogleSetupStop => {
            let input: GoogleSetupStopRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots.google_setup_stop(input).await.map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2GoogleSetupImportKey => {
            let input: GoogleSetupImportKeyRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots
                .google_setup_import_key(input)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2GoogleSetupStartOAuth => {
            let input: GoogleSetupStartOAuthRequest = parse_wrapped_or_flat(args, "input")?;
            let result = bots
                .google_setup_start_oauth(input)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2GoogleSetupCheckReadiness => {
            let input: BotIdArgs = parse_args(args)?;
            let result = bots
                .google_setup_check_readiness(&input.bot_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2ChatEnsure => {
            let input: BotIdArgs = parse_args(args)?;
            let result = bots
                .ensure_bot_chat(&input.bot_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2ChatSend => {
            let input: BotChatSendArgs = parse_args(args)?;
            let result = bots
                .send_bot_chat_message_with_attachments(
                    &input.bot_id,
                    &input.content,
                    input.images,
                    input.file_refs,
                    "bot_v2_chat",
                )
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2ChatListSessions => {
            let input: BotIdArgs = parse_args(args)?;
            let sessions = bots
                .list_bot_chat_sessions(&input.bot_id)
                .await
                .map_err(map_bot_error)?;
            to_json(sessions)
        }
        DomainCommand::BotV2ChatNewSession => {
            let input: BotIdArgs = parse_args(args)?;
            let result = bots
                .new_bot_chat_session(&input.bot_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2ChatSwitchSession => {
            let input: BotChatSwitchSessionArgs = parse_args(args)?;
            let result = bots
                .switch_bot_chat_session(&input.bot_id, &input.conversation_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2ChatDeleteSession => {
            let input: BotChatSwitchSessionArgs = parse_args(args)?;
            let result = bots
                .delete_bot_chat_session(&input.bot_id, &input.conversation_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2Notify => {
            let input: crate::bot_runtime::BotNotificationRequest = parse_args(args)?;
            let result = bots
                .send_bot_notification(&domains.events, input)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::BotV2MigrationStatus => {
            let status = bots.migration_status().await.map_err(map_bot_error)?;
            to_json(status)
        }
        DomainCommand::BotV2MigrationResolve => {
            let resolved = bots.migration_resolve().await.map_err(map_bot_error)?;
            to_json(resolved)
        }
        DomainCommand::GroupV2List => {
            let input: GroupListArgs = parse_args_or_default(args)?;
            let mut groups = bots
                .groups
                .list_groups(input.status)
                .await
                .map_err(map_bot_error)?;
            bots.enrich_groups_with_last_message(&mut groups).await;
            to_json(groups)
        }
        DomainCommand::GroupV2Get => {
            let input: GroupIdArgs = parse_args(args)?;
            let mut detail = bots
                .groups
                .get_group(&input.group_id)
                .await
                .map_err(map_bot_error)?;
            bots.enrich_groups_with_last_message(std::slice::from_mut(&mut detail.group))
                .await;
            to_json(detail)
        }
        DomainCommand::GroupV2Create => {
            let input: CreateGroupSpaceV2Input = parse_wrapped_or_flat(args, "input")?;
            let created = bots
                .groups
                .create_group(input)
                .await
                .map_err(map_bot_error)?;
            to_json(created)
        }
        DomainCommand::GroupV2Update => {
            let (group_id, input) = parse_group_update_args(args)?;
            let updated = bots
                .groups
                .update_group(&group_id, input)
                .await
                .map_err(map_bot_error)?;
            if matches!(
                updated.group.status,
                BotStatus::Archived | BotStatus::Paused
            ) {
                bots.clear_active_group_round(&updated.group.id).await;
            }
            to_json(updated)
        }
        DomainCommand::GroupV2Delete => {
            let input: GroupDeleteArgs = parse_args(args)?;
            let deleted = bots
                .groups
                .delete_group(&input.group_id, input.delete_home_dir.unwrap_or(false))
                .await
                .map_err(map_bot_error)?;
            if deleted {
                bots.clear_active_group_round(&input.group_id).await;
                if let Err(err) = bots
                    .cleanup_owner_connector_bindings(ConnectorOwnerKind::Group, &input.group_id)
                    .await
                {
                    tracing::warn!(
                        group_id = %input.group_id,
                        error = %err,
                        "failed to clean up polymorphic connector bindings for deleted group"
                    );
                }
                match bots.cleanup_group_pulse_rules(&input.group_id).await {
                    Ok(deleted_rule_ids) if !deleted_rule_ids.is_empty() => {
                        for rule_id in &deleted_rule_ids {
                            domains.pulse_engine.disarm_rule_sla(rule_id);
                        }
                        domains.emit_pulse_deck_changed();
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(
                            group_id = %input.group_id,
                            error = %err,
                            "failed to cascade-delete Pulse rules for deleted group"
                        );
                    }
                }
            }
            to_json(deleted)
        }
        DomainCommand::GroupV2ItemsList => {
            let input: GroupItemsListArgs = parse_args(args)?;
            let items = bots
                .groups
                .list_group_items(&input.group_id, input.status)
                .await
                .map_err(map_bot_error)?;
            to_json(items)
        }
        DomainCommand::GroupV2ChatList => {
            let input: GroupChatListArgs = parse_args(args)?;
            let messages = bots
                .list_group_chat_messages(&input.group_id, input.limit)
                .await
                .map_err(map_bot_error)?;
            to_json(messages)
        }
        DomainCommand::GroupV2ChatSend => {
            let input: GroupChatSendArgs = parse_args(args)?;
            let result = bots
                .send_group_chat_message_with_attachments(
                    &input.group_id,
                    &input.content,
                    input.sender_name.as_deref(),
                    input.images,
                    input.file_refs,
                )
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::GroupV2ChatListSessions => {
            let input: GroupIdArgs = parse_args(args)?;
            let sessions = bots
                .list_group_chat_sessions(&input.group_id)
                .await
                .map_err(map_bot_error)?;
            to_json(sessions)
        }
        DomainCommand::GroupV2ChatNewSession => {
            let input: GroupIdArgs = parse_args(args)?;
            let result = bots
                .new_group_chat_session(&input.group_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::GroupV2ChatSwitchSession => {
            let input: GroupChatSwitchSessionArgs = parse_args(args)?;
            let result = bots
                .switch_group_chat_session(&input.group_id, &input.session_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::GroupV2ChatDeleteSession => {
            let input: GroupChatSwitchSessionArgs = parse_args(args)?;
            let result = bots
                .delete_group_chat_session(&input.group_id, &input.session_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::GroupV2CharterRead => {
            let input: GroupIdArgs = parse_args(args)?;
            let result = bots
                .read_group_charter(&input.group_id)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::GroupV2CharterWrite => {
            let input: GroupCharterWriteArgs = parse_args(args)?;
            let result = bots
                .write_group_charter(&input.group_id, &input.content)
                .await
                .map_err(map_bot_error)?;
            to_json(result)
        }
        DomainCommand::GroupV2HomeList => {
            let input: GroupHomeListArgs = parse_args(args)?;
            let entries = bots
                .list_group_home_files(&input.group_id, input.prefix.as_deref())
                .await
                .map_err(map_bot_error)?;
            to_json(entries)
        }
        DomainCommand::GroupV2HomeRead => {
            let input: GroupHomeReadArgs = parse_args(args)?;
            let file = bots
                .read_group_home_file(&input.group_id, &input.path)
                .await
                .map_err(map_bot_error)?;
            to_json(file)
        }
        DomainCommand::GroupV2HomeWrite => {
            let input: GroupHomeWriteArgs = parse_args(args)?;
            let file = bots
                .write_group_home_file(
                    &input.group_id,
                    &input.path,
                    &input.content,
                    input.expected_sha256.as_deref(),
                )
                .await
                .map_err(map_bot_error)?;
            to_json(file)
        }
        DomainCommand::GroupV2UsageSummary => {
            let input: GroupIdArgs = parse_args(args)?;
            let summary = bots
                .group_usage_summary(&input.group_id)
                .await
                .map_err(map_bot_error)?;
            to_json(summary)
        }
        DomainCommand::GroupV2InteractiveCardsList => {
            let input: GroupIdArgs = parse_args(args)?;
            let snapshot =
                crate::bot_reply_router::list_group_interactive_cards(bots, &input.group_id)
                    .await
                    .map_err(map_bot_error)?;
            to_json(snapshot)
        }
        other => Err(ApplicationError::bad_request(format!(
            "unsupported bot_v2/group_v2 command `{}`",
            other.as_str()
        ))),
    }
}

pub(crate) async fn resolve_user_dimo_greeting_language(
    domains: &ServerApplicationDomains,
    explicit_preferred_language: Option<&str>,
) -> Option<&'static str> {
    let config_language = domains.deployment.config().read().await.language;
    if explicit_preferred_language
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        && let Some(tag) = crate::bot_runtime::resolve_bot_greeting_language_tag(
            explicit_preferred_language,
            config_language,
        )
    {
        return Some(tag);
    }
    let frontend_language = services::services::settings_store::read_section::<
        serde_json::Map<String, Value>,
    >(domains.deployment.settings_path(), "frontend")
    .await
    .ok()
    .flatten()
    .and_then(|prefs| {
        prefs
            .get("language")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    crate::bot_runtime::resolve_bot_greeting_language_tag(
        frontend_language.as_deref(),
        config_language,
    )
}

async fn sync_builtin_automations_for_bot(domains: &ServerApplicationDomains, bot_id: &str) {
    if let Ok(automations) = domains.bots.memory.list_automations(bot_id).await {
        let tidy = automations
            .iter()
            .find(|item| item.kind == BUILTIN_MEMORY_TIDY_UP_ID);
        let look_around = automations
            .iter()
            .find(|item| item.kind == BUILTIN_LOOK_AROUND_ID);
        if let Err(err) = domains
            .sync_bot_builtin_automations(bot_id, tidy, look_around)
            .await
        {
            tracing::warn!(
                bot_id = %bot_id,
                error = %err,
                "failed to sync built-in Pulse automations for bot"
            );
        }
    }
}

fn map_bot_error(error: BotError) -> ApplicationError {
    match error {
        BotError::InvalidInput(message) | BotError::PathTraversal(message) => {
            ApplicationError::bad_request(message)
        }
        BotError::NotFound(entity) => ApplicationError::not_found(entity),
        BotError::OptimisticLockConflict {
            item_id,
            expected_version,
        } => ApplicationError::conflict(format!(
            "optimistic lock conflict on bot_item `{item_id}` (expected version {expected_version})"
        ))
        .with_detail(json!({
            "itemId": item_id,
            "expectedVersion": expected_version,
        })),
        BotError::UnauthorizedConnector { bot_id, tool_name } => ApplicationError::forbidden(
            format!("connector tool `{tool_name}` is not authorized for bot `{bot_id}`"),
        ),
        BotError::SecretDetected { path, finding } => {
            ApplicationError::bad_request(format!("secret detected in `{path}`: {finding}"))
                .with_detail(json!({ "path": path, "finding": finding }))
        }
        BotError::GuardRejected { guard, reason } => {
            ApplicationError::bad_request(format!("guard `{guard}` rejected operation: {reason}"))
                .with_detail(json!({ "guard": guard, "reason": reason }))
        }
        BotError::Io(io_err) => ApplicationError::internal(io_err.to_string()),
        BotError::Database(db_err) => ApplicationError::internal(db_err.to_string()),
        BotError::Serialization(serde_err) => ApplicationError::bad_request(serde_err.to_string()),
        BotError::Internal(err) => ApplicationError::internal(err.to_string()),
    }
}

fn to_json<T: serde::Serialize>(value: T) -> Result<Value, ApplicationError> {
    serde_json::to_value(value).map_err(|err| ApplicationError::internal(err.to_string()))
}

fn parse_args<T: DeserializeOwned>(args: Value) -> Result<T, ApplicationError> {
    serde_json::from_value(args)
        .map_err(|err| ApplicationError::bad_request(format!("invalid command arguments: {err}")))
}

fn parse_args_or_default<T: DeserializeOwned + Default>(
    args: Value,
) -> Result<T, ApplicationError> {
    if args.is_null() {
        return Ok(T::default());
    }
    parse_args(args)
}

fn parse_wrapped_or_flat<T: DeserializeOwned>(
    args: Value,
    wrapper_key: &str,
) -> Result<T, ApplicationError> {
    if let Value::Object(mut map) = args {
        if let Some(inner) = map
            .remove(wrapper_key)
            .or_else(|| map.remove("request"))
            .or_else(|| map.remove("input"))
        {
            return parse_args(inner);
        }
        return parse_args(Value::Object(map));
    }
    parse_args(args)
}

fn parse_bot_update_args(args: Value) -> Result<(String, UpdateBotRequest), ApplicationError> {
    let mut map = match args {
        Value::Object(map) => map,
        _ => {
            return Err(ApplicationError::bad_request(
                "bot_v2.update arguments must be a JSON object",
            ));
        }
    };
    let bot_id = map
        .remove("botId")
        .or_else(|| map.remove("bot_id"))
        .and_then(|value| value.as_str().map(str::to_string))
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApplicationError::bad_request("missing required `botId`"))?;
    let payload = map
        .remove("request")
        .or_else(|| map.remove("input"))
        .unwrap_or(Value::Object(map));
    let request: UpdateBotRequest = parse_args(payload)?;
    Ok((bot_id, request))
}

fn parse_group_update_args(
    args: Value,
) -> Result<(String, UpdateGroupSpaceV2Input), ApplicationError> {
    let mut map = match args {
        Value::Object(map) => map,
        _ => {
            return Err(ApplicationError::bad_request(
                "group_v2.update arguments must be a JSON object",
            ));
        }
    };
    let group_id = map
        .remove("groupId")
        .or_else(|| map.remove("group_id"))
        .and_then(|value| value.as_str().map(str::to_string))
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApplicationError::bad_request("missing required `groupId`"))?;
    let payload = map
        .remove("input")
        .or_else(|| map.remove("request"))
        .unwrap_or(Value::Object(map));
    let input: UpdateGroupSpaceV2Input = parse_args(payload)?;
    Ok((group_id, input))
}

mod args;
use args::*;

#[cfg(test)]
mod tests;
