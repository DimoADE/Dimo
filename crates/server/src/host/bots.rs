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
    ConnectorSetupStartRequest, ConnectorTokenConnectRequest,
    CreateBotItemRequest, CreateBotRequest, DispatchWorkerRequest, GoogleSetupAnswerRequest,
    GoogleSetupImportKeyRequest, GoogleSetupStartOAuthRequest, GoogleSetupStartRequest,
    GoogleSetupStopRequest, ResolveNeedsYouRequest, UpdateBotItemRequest, UpdateBotRequest,
    deserialize_double_option,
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

/// Returns `true` for all 78 `bot_v2.*` and `group_v2.*` Host Commands.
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
                bots.evict_connector_binding_stdio(&binding.binding_id).await;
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
                bots.evict_connector_binding_stdio(&binding.binding_id).await;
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
            let result = bots
                .google_setup_stop(input)
                .await
                .map_err(map_bot_error)?;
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
            if matches!(updated.group.status, BotStatus::Archived | BotStatus::Paused) {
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
            let snapshot = crate::bot_reply_router::list_group_interactive_cards(
                bots,
                &input.group_id,
            )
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

async fn resolve_user_dimo_greeting_language(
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

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotListArgs {
    #[serde(default)]
    status: Option<BotStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotIdArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotScopedQueryArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(default, alias = "group_id")]
    group_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotDeleteArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(default, alias = "delete_home_dir")]
    delete_home_dir: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeListFilesArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(default)]
    subdir: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeReadFileArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(alias = "relative_path")]
    relative_path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeWriteFileArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(alias = "relative_path")]
    relative_path: String,
    content: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportBundleArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(default, alias = "dest_zip_path")]
    dest_zip_path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportBundleArgs {
    #[serde(alias = "archive_path")]
    archive_path: String,
    #[serde(default, alias = "override_slug")]
    override_slug: Option<String>,
    #[serde(default, alias = "override_name")]
    override_name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItemsListArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(default, alias = "group_id")]
    group_id: Option<String>,
    #[serde(default)]
    status: Option<BotItemStatus>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerRunIdArgs {
    #[serde(alias = "worker_run_id")]
    worker_run_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerSteerArgs {
    #[serde(alias = "worker_run_id")]
    worker_run_id: String,
    instruction: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerCancelArgs {
    #[serde(alias = "worker_run_id")]
    worker_run_id: String,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerTransferArgs {
    #[serde(alias = "worker_run_id")]
    worker_run_id: String,
    #[serde(alias = "target_bot_id")]
    target_bot_id: String,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionHandToBotArgs {
    #[serde(alias = "conversation_id")]
    conversation_id: String,
    #[serde(alias = "target_bot_id")]
    target_bot_id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryTidyRunArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(default, alias = "dry_run")]
    dry_run: Option<bool>,
    #[serde(default, alias = "model_override")]
    model_override: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryTidyHistoryArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MemoryTidyUndoArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(alias = "run_id")]
    run_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AutomationUpdateArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(alias = "automation_id")]
    automation_id: String,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    schedule: Option<Option<String>>,
    #[serde(
        default,
        alias = "model_id",
        deserialize_with = "deserialize_double_option"
    )]
    model_id: Option<Option<String>>,
    #[serde(default, alias = "config_json")]
    config_json: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotChatSendArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    images: Vec<String>,
    #[serde(default, alias = "file_refs")]
    file_refs: Vec<ConversationFileRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotChatSwitchSessionArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(alias = "conversation_id")]
    conversation_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectorAccountsListArgs {
    #[serde(default)]
    provider: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectorBindingsListArgs {
    #[serde(alias = "owner_kind")]
    owner_kind: ConnectorOwnerKind,
    #[serde(alias = "owner_id")]
    owner_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectorBindingDeleteArgs {
    #[serde(alias = "owner_kind")]
    owner_kind: ConnectorOwnerKind,
    #[serde(alias = "owner_id")]
    owner_id: String,
    #[serde(alias = "binding_id")]
    binding_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectorOAuthStatusArgs {
    #[serde(alias = "session_id")]
    session_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupListArgs {
    #[serde(default)]
    status: Option<BotStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupIdArgs {
    #[serde(alias = "group_id")]
    group_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupDeleteArgs {
    #[serde(alias = "group_id")]
    group_id: String,
    #[serde(default, alias = "delete_home_dir")]
    delete_home_dir: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupItemsListArgs {
    #[serde(alias = "group_id")]
    group_id: String,
    #[serde(default)]
    status: Option<BotItemStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupChatListArgs {
    #[serde(alias = "group_id")]
    group_id: String,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupChatSendArgs {
    #[serde(alias = "group_id")]
    group_id: String,
    #[serde(default)]
    content: String,
    #[serde(default, alias = "sender_name")]
    sender_name: Option<String>,
    #[serde(default)]
    images: Vec<String>,
    #[serde(default, alias = "file_refs")]
    file_refs: Vec<ConversationFileRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupChatSwitchSessionArgs {
    #[serde(alias = "group_id")]
    group_id: String,
    #[serde(alias = "session_id", alias = "conversationId", alias = "conversation_id")]
    session_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupCharterWriteArgs {
    #[serde(alias = "group_id")]
    group_id: String,
    content: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectorOfferDecideArgs {
    #[serde(alias = "bot_id")]
    bot_id: String,
    #[serde(alias = "offer_id")]
    offer_id: String,
    #[serde(default)]
    decision: Option<String>,
    #[serde(default, alias = "binding_id")]
    binding_id: Option<String>,
    #[serde(default, alias = "connector_kind")]
    connector_kind: Option<ConnectorBindingKind>,
    #[serde(default, alias = "account_id")]
    account_id: Option<String>,
    #[serde(default, alias = "endpoint_url", alias = "endpoint")]
    endpoint_url: Option<String>,
    #[serde(default, alias = "config_json")]
    config_json: Option<Value>,
    #[serde(default, alias = "allowed_tools")]
    allowed_tools: Option<Vec<String>>,
    #[serde(default, alias = "inheritable_by_workers")]
    inheritable_by_workers: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupHomeListArgs {
    #[serde(alias = "group_id")]
    group_id: String,
    #[serde(default, alias = "subdir")]
    prefix: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupHomeReadArgs {
    #[serde(alias = "group_id")]
    group_id: String,
    #[serde(alias = "relativePath", alias = "relative_path")]
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GroupHomeWriteArgs {
    #[serde(alias = "group_id")]
    group_id: String,
    #[serde(alias = "relativePath", alias = "relative_path")]
    path: String,
    content: String,
    #[serde(default, alias = "expected_sha256")]
    expected_sha256: Option<String>,
}

#[cfg(test)]
mod tests {
    use application::{DomainCommand, Principal};
    use remote_protocol::OperationId;
    use serde_json::json;

    use super::{AutomationUpdateArgs, BotChatSendArgs, GroupChatSendArgs, handles};
    use crate::bot_runtime::test_support::build_bot_host_test_harness;

    #[test]
    fn handles_covers_all_bot_v2_and_group_v2_domain_commands() {
        let bot_and_group_commands: Vec<DomainCommand> = DomainCommand::ALL
            .iter()
            .copied()
            .filter(|cmd| {
                cmd.as_str().starts_with("bot_v2.") || cmd.as_str().starts_with("group_v2.")
            })
            .collect();

        assert_eq!(
            bot_and_group_commands.len(),
            78,
            "expected all 78 bot_v2.* + group_v2.* DomainCommands"
        );
        for cmd in bot_and_group_commands {
            assert!(
                handles(cmd),
                "host::bots::handles must cover command `{}`",
                cmd.as_str()
            );
        }
    }

    #[tokio::test]
    async fn guided_connector_setup_and_oauth_start_roundtrip() {
        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();

        let created = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "request": {
                        "name": "Google Helper",
                        "slug": "google-helper",
                        "defaultAgentId": "claude_code",
                        "skipBootstrapGreeting": true
                    }
                }),
            )
            .await
            .expect("bot_v2.create");
        let bot_id = created.data["id"].as_str().expect("bot id").to_string();

        let setup = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.connector_setup_start",
                OperationId::new(),
                json!({
                    "botId": bot_id,
                    "provider": "google",
                    "reason": "Search Gmail and manage Calendar"
                }),
            )
            .await
            .expect("bot_v2.connector_setup_start");
        let redirect_uri = setup.data["redirectUri"]
            .as_str()
            .expect("redirectUri");
        assert!(redirect_uri.starts_with("http://127.0.0.1:"));
        assert_eq!(setup.data["offer"]["provider"], "google");
        assert_eq!(
            setup.data["offer"]["suggestedConfig"]["guidedWizard"],
            json!(true)
        );
        let offer_id = setup.data["offer"]["offerId"]
            .as_str()
            .expect("offerId")
            .to_string();

        let oauth = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.connector_oauth_start",
                OperationId::new(),
                json!({
                    "botId": bot_id,
                    "offerId": offer_id,
                    "provider": "google",
                    "clientId": "test-google-client-id.apps.googleusercontent.com",
                    "selectedServices": ["gmail", "calendar"]
                }),
            )
            .await
            .expect("bot_v2.connector_oauth_start");
        let session_id = oauth.data["sessionId"].as_str().expect("sessionId");
        let authorize_url = oauth.data["authorizeUrl"].as_str().expect("authorizeUrl");
        assert!(authorize_url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        assert!(authorize_url.contains("gmail.readonly"));
        assert!(authorize_url.contains("calendar"));
        assert!(authorize_url.contains("contacts.readonly"));

        let status = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.connector_oauth_status",
                OperationId::new(),
                json!({ "sessionId": session_id }),
            )
            .await
            .expect("bot_v2.connector_oauth_status");
        assert_eq!(status.data["status"], "pending");
    }

    #[test]
    fn automation_update_args_distinguishes_absent_null_and_value() {
        let parsed: AutomationUpdateArgs = serde_json::from_value(json!({
            "botId": "bot_1",
            "automationId": "memory-tidy-up",
            "schedule": null,
            "modelId": "claude-sonnet-4-5"
        }))
        .expect("parse AutomationUpdateArgs");

        assert_eq!(parsed.schedule, Some(None));
        assert_eq!(parsed.model_id, Some(Some("claude-sonnet-4-5".to_string())));

        let omitted: AutomationUpdateArgs = serde_json::from_value(json!({
            "botId": "bot_1",
            "automationId": "memory-tidy-up",
            "enabled": false
        }))
        .expect("parse omitted AutomationUpdateArgs");
        assert_eq!(omitted.schedule, None);
        assert_eq!(omitted.model_id, None);
    }

    #[tokio::test]
    async fn end_to_end_command_registry_dispatch_for_bots_items_workers_files_memory_connectors_and_groups()
     {
        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();
        let mut event_rx = harness.events.subscribe();

        // 1. Create & list bots
        let created = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "request": {
                        "name": "Ops Captain",
                        "slug": "ops-captain",
                        "defaultAgentId": "claude_code",
                        "defaultModel": "claude-sonnet-4-5"
                    }
                }),
            )
            .await
            .expect("bot_v2.create");
        let bot_id = created.data["id"].as_str().expect("bot id").to_string();
        assert_eq!(created.data["slug"], "ops-captain");

        let listed = harness
            .commands
            .execute_name(&principal, "bot_v2.list", OperationId::new(), json!({}))
            .await
            .expect("bot_v2.list");
        assert_eq!(listed.data.as_array().map(Vec::len), Some(1));

        // 2. Read & write Bot Home files
        let files = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.home_list_files",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.home_list_files");
        assert!(
            files
                .data
                .as_array()
                .is_some_and(|entries| entries.iter().any(|e| e["relativePath"] == "SOUL.md"))
        );

        let written = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.home_write_file",
                OperationId::new(),
                json!({
                    "botId": bot_id,
                    "relativePath": "SOUL.md",
                    "content": "# Ops Captain\nKeep production healthy.\n"
                }),
            )
            .await
            .expect("bot_v2.home_write_file");
        assert!(
            written.data["content"]
                .as_str()
                .unwrap_or("")
                .contains("Keep production healthy")
        );

        let read_back = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.home_read_file",
                OperationId::new(),
                json!({
                    "botId": bot_id,
                    "relativePath": "SOUL.md"
                }),
            )
            .await
            .expect("bot_v2.home_read_file");
        assert_eq!(read_back.data["content"], written.data["content"]);

        // 3. Create item, list items, dispatch/inspect/steer/hand_over/cancel worker
        let item = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.item_create",
                OperationId::new(),
                json!({
                    "request": {
                        "botId": bot_id,
                        "title": "Audit deployment logs",
                        "summary": "Check latest rollout",
                        "sourceKind": "user",
                        "priority": "high"
                    }
                }),
            )
            .await
            .expect("bot_v2.item_create");
        let item_id = item.data["id"].as_str().expect("item id").to_string();

        let worker = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.worker_dispatch",
                OperationId::new(),
                json!({
                    "request": {
                        "botId": bot_id,
                        "itemId": item_id,
                        "prompt": "Inspect latest rollout status",
                        "worktreeStrategy": "scratch",
                        "agentId": "claude_code"
                    }
                }),
            )
            .await
            .expect("bot_v2.worker_dispatch");
        let worker_run_id = worker.data["id"].as_str().expect("worker id").to_string();

        let items_list = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.items_list",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.items_list");
        assert_eq!(items_list.data["items"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            items_list.data["workersByItemId"][&item_id]
                .as_array()
                .map(Vec::len),
            Some(1)
        );

        let inspected = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.worker_inspect",
                OperationId::new(),
                json!({ "workerRunId": worker_run_id }),
            )
            .await
            .expect("bot_v2.worker_inspect");
        assert_eq!(inspected.data["worker"]["id"], worker_run_id);

        let topology = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.workspace_topology",
                OperationId::new(),
                json!({}),
            )
            .await
            .expect("bot_v2.workspace_topology");
        assert!(topology.data["generatedAt"].is_string());

        // 4. Memory snapshot, tidy dry-run, history, re-add guard, automations
        let memory = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.memory_get",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.memory_get");
        assert_eq!(memory.data["botId"], bot_id);

        let tidy = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.memory_tidy_run",
                OperationId::new(),
                json!({ "botId": bot_id, "dryRun": true }),
            )
            .await
            .expect("bot_v2.memory_tidy_run");
        assert_eq!(tidy.data["botId"], bot_id);
        assert!(tidy.data["id"].is_string());

        let automations = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.automations_list",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.automations_list");
        assert!(automations.data.as_array().is_some_and(|a| a.len() >= 2));

        // 5. Connector account save + binding upsert/list
        let account = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.connector_account_save",
                OperationId::new(),
                json!({
                    "provider": "github",
                    "label": "Ops Token",
                    "authKind": "api_key",
                    "secretPayload": { "token": "ghp_test_secret_value" }
                }),
            )
            .await
            .expect("bot_v2.connector_account_save");
        let account_id = account.data["id"].as_str().expect("account id").to_string();

        let binding = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.connector_binding_upsert",
                OperationId::new(),
                json!({
                    "ownerKind": "bot",
                    "ownerId": bot_id,
                    "bindingId": "github-ops",
                    "connectorKind": "mcp_server",
                    "accountId": account_id,
                    "configJson": { "url": "https://api.github.com/mcp" },
                    "allowedTools": ["list_issues"],
                    "inheritableByWorkers": true,
                    "enabled": true
                }),
            )
            .await
            .expect("bot_v2.connector_binding_upsert");
        assert_eq!(binding.data["bindingId"], "github-ops");

        let bindings = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.connector_bindings_list",
                OperationId::new(),
                json!({ "ownerKind": "bot", "ownerId": bot_id }),
            )
            .await
            .expect("bot_v2.connector_bindings_list");
        assert_eq!(bindings.data.as_array().map(Vec::len), Some(1));

        // 6. Group Space v2 create & list
        let group = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.create",
                OperationId::new(),
                json!({
                    "name": "Incident War Room",
                    "governanceMode": "lead_coordinated",
                    "members": [{ "botId": bot_id, "role": "lead" }]
                }),
            )
            .await
            .expect("group_v2.create");
        let group_id = group.data["group"]["id"]
            .as_str()
            .expect("group id")
            .to_string();

        let groups = harness
            .commands
            .execute_name(&principal, "group_v2.list", OperationId::new(), json!({}))
            .await
            .expect("group_v2.list");
        assert_eq!(groups.data.as_array().map(Vec::len), Some(1));

        let group_items = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.items_list",
                OperationId::new(),
                json!({ "groupId": group_id }),
            )
            .await
            .expect("group_v2.items_list");
        assert!(group_items.data.is_array());

        // Verify BotHostEvent -> HostEventBus bridge emitted canonical `bot-v2-host-event`
        let received = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match event_rx.recv().await {
                    Ok(ev) if ev.channel == crate::host::events::BOT_V2_HOST_EVENT => {
                        return Some(ev);
                    }
                    Ok(_) => continue,
                    Err(_) => return None,
                }
            }
        })
        .await
        .ok()
        .flatten();
        assert!(
            received.is_some(),
            "expected BotHostEvent to be bridged onto HostEventBus channel `bot-v2-host-event`"
        );
    }

    #[tokio::test]
    async fn server_router_mounts_bot_mcp_relay_and_power_resume_endpoints() {
        use axum::{
            body::{Body, to_bytes},
            http::{Method, Request, StatusCode, header},
        };
        use tower::ServiceExt as _;

        let harness = build_bot_host_test_harness().await;
        let router = harness.server.runtime().router();
        let principal = Principal::local_desktop();

        let created = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "request": {
                        "name": "Relay Guard",
                        "slug": "relay-guard"
                    }
                }),
            )
            .await
            .expect("create bot for relay test");
        let bot_id = created.data["id"].as_str().expect("bot id");
        let relay_token = harness.bots.relay_tokens.issue_coordinator_token(bot_id);

        // 1. POST /mcp/bot/{bot_id} with valid coordinator relay bearer token responds with JSON-RPC tools/list
        let relay_req = Request::builder()
            .method(Method::POST)
            .uri(format!("/mcp/bot/{bot_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {relay_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/list",
                    "params": {}
                })
                .to_string(),
            ))
            .expect("build relay request");
        let relay_resp = router
            .clone()
            .oneshot(relay_req)
            .await
            .expect("relay oneshot");
        assert_eq!(relay_resp.status(), StatusCode::OK);
        let relay_body = to_bytes(relay_resp.into_body(), 1024 * 64)
            .await
            .expect("read relay body");
        let relay_json: serde_json::Value =
            serde_json::from_slice(&relay_body).expect("parse relay json");
        assert!(relay_json["result"]["tools"].is_array());

        // 2. POST /api/pulse/power-resume with valid host bearer token returns PowerResumeCatchupReport
        let power_req = Request::builder()
            .method(Method::POST)
            .uri("/api/pulse/power-resume")
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", harness.token.as_str()),
            )
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "event": "resume",
                    "sleepDurationSecs": 120
                })
                .to_string(),
            ))
            .expect("build power-resume request");
        let power_resp = router
            .oneshot(power_req)
            .await
            .expect("power-resume oneshot");
        assert_eq!(power_resp.status(), StatusCode::OK);
        let power_body = to_bytes(power_resp.into_body(), 1024 * 64)
            .await
            .expect("read power-resume body");
        let power_json: serde_json::Value =
            serde_json::from_slice(&power_body).expect("parse power-resume json");
        assert_eq!(power_json["event"], "resume");
        assert_eq!(power_json["sleepDurationSecs"], 120);
    }

    #[tokio::test]
    async fn phase3_bot_and_group_host_commands_roundtrip() {
        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();

        // 1. Create bot with avatarJson + isSupervisor
        let created = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "request": {
                        "name": "Phase3 Bot",
                        "slug": "phase3-bot",
                        "avatarJson": "{\"shape\":\"star\",\"color\":\"#6366f1\"}",
                        "isSupervisor": true
                    }
                }),
            )
            .await
            .expect("bot_v2.create");
        let bot_id = created.data["id"].as_str().expect("bot id").to_string();
        assert_eq!(created.data["isSupervisor"], true);
        assert_eq!(
            created.data["avatarJson"],
            "{\"shape\":\"star\",\"color\":\"#6366f1\"}"
        );

        // 2. Write & delete a user home file, and verify protected file deletion fails
        harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.home_write_file",
                OperationId::new(),
                json!({
                    "botId": bot_id,
                    "relativePath": "collection/temp.md",
                    "content": "temporary note"
                }),
            )
            .await
            .expect("bot_v2.home_write_file");
        let deleted = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.home_delete_file",
                OperationId::new(),
                json!({
                    "botId": bot_id,
                    "relativePath": "collection/temp.md"
                }),
            )
            .await
            .expect("bot_v2.home_delete_file");
        assert_eq!(deleted.data, true);

        let protected_err = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.home_delete_file",
                OperationId::new(),
                json!({
                    "botId": bot_id,
                    "relativePath": "AGENTS.md"
                }),
            )
            .await;
        assert!(protected_err.is_err(), "AGENTS.md must not be deletable");

        // 3. Chat session lifecycle: ensure -> new -> list -> switch
        let first = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.chat_ensure",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.chat_ensure");
        let first_conv_id = first.data["conversationId"]
            .as_str()
            .expect("first conversationId")
            .to_string();

        let second = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.chat_new_session",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.chat_new_session");
        let second_conv_id = second.data["conversationId"]
            .as_str()
            .expect("second conversationId")
            .to_string();
        assert_ne!(first_conv_id, second_conv_id);

        let sessions = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.chat_list_sessions",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.chat_list_sessions");
        let session_list = sessions.data.as_array().expect("sessions array");
        assert_eq!(session_list.len(), 2);
        assert!(session_list.iter().any(|s| {
            s["conversationId"].as_str() == Some(second_conv_id.as_str())
                && s["isActive"].as_bool() == Some(true)
        }));

        let switched = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.chat_switch_session",
                OperationId::new(),
                json!({ "botId": bot_id, "conversationId": first_conv_id }),
            )
            .await
            .expect("bot_v2.chat_switch_session");
        assert_eq!(
            switched.data["conversationId"].as_str(),
            Some(first_conv_id.as_str())
        );

        // 4. Group with tagHue + group_v2.chat_list returns empty initially
        let group = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.create",
                OperationId::new(),
                json!({
                    "name": "Phase3 Squad",
                    "governanceMode": "peer_round_robin",
                    "tagHue": "emerald",
                    "members": [{ "botId": bot_id, "role": "member" }]
                }),
            )
            .await
            .expect("group_v2.create");
        let group_id = group.data["group"]["id"]
            .as_str()
            .expect("group id")
            .to_string();
        assert_eq!(group.data["group"]["tagHue"], "emerald");

        let chat_list = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.chat_list",
                OperationId::new(),
                json!({ "groupId": group_id }),
            )
            .await
            .expect("group_v2.chat_list");
        assert_eq!(chat_list.data.as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn bot_chat_send_args_deserializes_multimodal_images_and_file_refs_aliases() {
        let camel: BotChatSendArgs = serde_json::from_value(json!({
            "botId": "bot-1",
            "content": "Review this screenshot",
            "images": ["data:image/png;base64,AAAA"],
            "fileRefs": [
                { "path": "src/main.rs", "startLine": 10, "endLine": 25 }
            ]
        }))
        .expect("camelCase BotChatSendArgs");
        assert_eq!(camel.bot_id, "bot-1");
        assert_eq!(camel.content, "Review this screenshot");
        assert_eq!(camel.images, vec!["data:image/png;base64,AAAA"]);
        assert_eq!(camel.file_refs.len(), 1);
        assert_eq!(camel.file_refs[0].path, "src/main.rs");
        assert_eq!(camel.file_refs[0].start_line, Some(10));
        assert_eq!(camel.file_refs[0].end_line, Some(25));

        let snake: BotChatSendArgs = serde_json::from_value(json!({
            "bot_id": "bot-2",
            "images": ["img.png"],
            "file_refs": [
                { "path": "README.md" }
            ]
        }))
        .expect("snake_case BotChatSendArgs with empty default content");
        assert_eq!(snake.bot_id, "bot-2");
        assert_eq!(snake.content, "");
        assert_eq!(snake.images, vec!["img.png"]);
        assert_eq!(snake.file_refs.len(), 1);
        assert_eq!(snake.file_refs[0].path, "README.md");
    }

    #[test]
    fn group_chat_send_args_deserializes_multimodal_images_and_file_refs_aliases() {
        let camel: GroupChatSendArgs = serde_json::from_value(json!({
            "groupId": "grp-1",
            "content": "@all inspect attachment",
            "senderName": "Alice",
            "images": ["data:image/jpeg;base64,BBBB"],
            "fileRefs": [
                { "path": "crates/server/src/bot_runtime.rs", "startLine": 1, "endLine": 40 }
            ]
        }))
        .expect("camelCase GroupChatSendArgs");
        assert_eq!(camel.group_id, "grp-1");
        assert_eq!(camel.sender_name.as_deref(), Some("Alice"));
        assert_eq!(camel.images, vec!["data:image/jpeg;base64,BBBB"]);
        assert_eq!(camel.file_refs.len(), 1);
        assert_eq!(camel.file_refs[0].path, "crates/server/src/bot_runtime.rs");

        let snake: GroupChatSendArgs = serde_json::from_value(json!({
            "group_id": "grp-2",
            "sender_name": "Bob",
            "images": ["diagram.png"],
            "file_refs": [
                { "path": "docs/architecture.md" }
            ]
        }))
        .expect("snake_case GroupChatSendArgs");
        assert_eq!(snake.group_id, "grp-2");
        assert_eq!(snake.content, "");
        assert_eq!(snake.sender_name.as_deref(), Some("Bob"));
        assert_eq!(snake.images, vec!["diagram.png"]);
        assert_eq!(snake.file_refs.len(), 1);
        assert_eq!(snake.file_refs[0].path, "docs/architecture.md");
    }

    #[tokio::test]
    async fn bot_v2_create_accepts_skip_bootstrap_greeting_and_defaults_safely_headless() {
        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();

        // Explicit opt-out
        let opt_out = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "name": "Silent Starter",
                    "slug": "silent-starter",
                    "skipBootstrapGreeting": true
                }),
            )
            .await
            .expect("bot_v2.create with skipBootstrapGreeting=true");
        assert!(opt_out.data["id"].as_str().is_some());

        // Default (false): best-effort background greeting must never fail bot_v2.create
        let default_bot = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "name": "Proactive Starter",
                    "slug": "proactive-starter"
                }),
            )
            .await
            .expect("bot_v2.create with default skipBootstrapGreeting");
        assert!(default_bot.data["id"].as_str().is_some());
    }

    #[tokio::test]
    async fn p1_host_commands_connector_offers_and_group_home_usage_roundtrip() {
        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();

        let created = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "name": "Wave2 Host Bot",
                    "slug": "wave2-host-bot",
                    "skipBootstrapGreeting": true
                }),
            )
            .await
            .expect("bot_v2.create");
        let bot_id = created.data["id"].as_str().expect("bot id").to_string();

        // Persist an offer via BotRuntime, list via bot_v2.connector_offers_list, decide via bot_v2.connector_offer_decide
        harness
            .bots
            .persist_connector_offer(api_types::BotConnectorOfferRecord {
                offer_id: "offer_host_1".to_string(),
                bot_id: bot_id.clone(),
                connector_kind: api_types::ConnectorBindingKind::McpServer,
                name: "Docs MCP".to_string(),
                summary: "Search docs".to_string(),
                suggested_config: Some(json!({})),
                provider: Some("docs".to_string()),
                suggested_binding_id: Some("docs-mcp".to_string()),
                suggested_account_id: None,
                suggested_allowed_tools: vec!["search".to_string()],
                inheritable_by_workers: true,
                created_at: "2026-12-01T14:00:00.000Z".to_string(),
                origin: None,
            })
            .await
            .expect("persist offer");

        let listed = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.connector_offers_list",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.connector_offers_list");
        assert_eq!(listed.data.as_array().map(Vec::len), Some(1));
        assert_eq!(listed.data[0]["offerId"], "offer_host_1");

        let decided = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.connector_offer_decide",
                OperationId::new(),
                json!({
                    "botId": bot_id,
                    "offerId": "offer_host_1",
                    "decision": "accept",
                    "endpointUrl": "https://docs.example/mcp"
                }),
            )
            .await
            .expect("bot_v2.connector_offer_decide");
        assert_eq!(decided.data["decision"], "accept");
        assert_eq!(decided.data["binding"]["bindingId"], "docs-mcp");

        let listed_after = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.connector_offers_list",
                OperationId::new(),
                json!({ "botId": bot_id }),
            )
            .await
            .expect("bot_v2.connector_offers_list after accept");
        assert_eq!(listed_after.data.as_array().map(Vec::len), Some(0));

        // Group home list/read/write + usage_summary
        let group = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.create",
                OperationId::new(),
                json!({
                    "name": "Wave2 Squad",
                    "governanceMode": "lead_coordinated",
                    "members": [{ "botId": bot_id, "role": "lead" }]
                }),
            )
            .await
            .expect("group_v2.create");
        let group_id = group.data["group"]["id"]
            .as_str()
            .expect("group id")
            .to_string();

        let written = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.home_write",
                OperationId::new(),
                json!({
                    "groupId": group_id,
                    "path": "MEMORY.md",
                    "content": "# Group Memory\nAlways verify before deploy.\n"
                }),
            )
            .await
            .expect("group_v2.home_write");
        assert_eq!(written.data["relativePath"], "MEMORY.md");

        let read_back = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.home_read",
                OperationId::new(),
                json!({
                    "groupId": group_id,
                    "path": "MEMORY.md"
                }),
            )
            .await
            .expect("group_v2.home_read");
        assert_eq!(read_back.data["content"], written.data["content"]);

        let entries = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.home_list",
                OperationId::new(),
                json!({ "groupId": group_id }),
            )
            .await
            .expect("group_v2.home_list");
        assert!(
            entries
                .data
                .as_array()
                .is_some_and(|list| list.iter().any(|e| e["relativePath"] == "MEMORY.md"))
        );

        let usage = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.usage_summary",
                OperationId::new(),
                json!({ "groupId": group_id }),
            )
            .await
            .expect("group_v2.usage_summary");
        assert_eq!(usage.data["groupId"], group_id);
        assert_eq!(usage.data["totalTokens"], 0);
        assert_eq!(usage.data["members"].as_array().map(Vec::len), Some(1));
    }

    #[tokio::test]
    async fn bot_v2_delete_and_group_v2_delete_cascade_delete_user_created_pulse_rules() {
        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();

        // Create two bots: bot_a (to be deleted) and bot_b (control, must keep its rules).
        let bot_a = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "name": "Cascade Bot A",
                    "slug": "cascade-bot-a",
                    "skipBootstrapGreeting": true
                }),
            )
            .await
            .expect("create bot_a");
        let bot_a_id = bot_a.data["id"].as_str().expect("bot_a id").to_string();

        let bot_b = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "name": "Cascade Bot B",
                    "slug": "cascade-bot-b",
                    "skipBootstrapGreeting": true
                }),
            )
            .await
            .expect("create bot_b");
        let bot_b_id = bot_b.data["id"].as_str().expect("bot_b id").to_string();

        // Create two groups: group_a (to be deleted) and group_b (control).
        let group_a = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.create",
                OperationId::new(),
                json!({
                    "name": "Cascade Group A",
                    "governanceMode": "lead_coordinated",
                    "members": [{ "botId": bot_b_id, "role": "lead" }]
                }),
            )
            .await
            .expect("create group_a");
        let group_a_id = group_a.data["group"]["id"]
            .as_str()
            .expect("group_a id")
            .to_string();

        let group_b = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.create",
                OperationId::new(),
                json!({
                    "name": "Cascade Group B",
                    "governanceMode": "lead_coordinated",
                    "members": [{ "botId": bot_b_id, "role": "lead" }]
                }),
            )
            .await
            .expect("create group_b");
        let group_b_id = group_b.data["group"]["id"]
            .as_str()
            .expect("group_b id")
            .to_string();

        // Save user-created Pulse rules targeting bot_a, bot_b, group_a, and group_b.
        for (rule_id, target_json) in [
            (
                "user-rule-bot-a",
                json!({
                    "kind": "bot",
                    "memberId": bot_a_id,
                    "promptTemplate": "Run triage for bot A"
                }),
            ),
            (
                "user-rule-bot-b",
                json!({
                    "kind": "bot",
                    "memberId": bot_b_id,
                    "promptTemplate": "Run triage for bot B"
                }),
            ),
            (
                "user-rule-group-a",
                json!({
                    "kind": "group",
                    "spaceId": group_a_id,
                    "dispatchMode": { "type": "broadcast_log_only" },
                    "messageTemplate": "Ping group A"
                }),
            ),
            (
                "user-rule-group-b",
                json!({
                    "kind": "group",
                    "spaceId": group_b_id,
                    "dispatchMode": { "type": "broadcast_log_only" },
                    "messageTemplate": "Ping group B"
                }),
            ),
        ] {
            harness
                .commands
                .execute_name(
                    &principal,
                    "pulse_rule_save",
                    OperationId::new(),
                    json!({
                        "id": rule_id,
                        "enabled": true,
                        "spec": {
                            "name": format!("User Rule {rule_id}"),
                            "evalMode": "auto",
                            "filter": { "eventTypes": ["custom.ping"] },
                            "targets": [target_json]
                        }
                    }),
                )
                .await
                .unwrap_or_else(|err| panic!("save {rule_id}: {err:?}"));
        }

        // Delete bot_a -> must cascade-delete BOTH built-in automations and user-rule-bot-a.
        let bot_deleted = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.delete",
                OperationId::new(),
                json!({ "botId": bot_a_id }),
            )
            .await
            .expect("bot_v2.delete");
        assert_eq!(bot_deleted.data, json!(true));

        let rules_after_bot_delete = harness
            .commands
            .execute_name(
                &principal,
                "pulse_rule_list",
                OperationId::new(),
                json!({}),
            )
            .await
            .expect("pulse_rule_list after bot delete");
        let ids_after_bot: Vec<&str> = rules_after_bot_delete
            .data
            .as_array()
            .expect("rule list array")
            .iter()
            .filter_map(|r| r["id"].as_str())
            .collect();
        assert!(
            !ids_after_bot.contains(&"user-rule-bot-a"),
            "bot_v2.delete must cascade-delete user-created Pulse rules targeting deleted bot; remaining: {ids_after_bot:?}"
        );
        assert!(
            !ids_after_bot.iter().any(|id| id.contains(&bot_a_id)),
            "bot_v2.delete must remove built-in Pulse automations for deleted bot; remaining: {ids_after_bot:?}"
        );
        assert!(ids_after_bot.contains(&"user-rule-bot-b"));
        assert!(ids_after_bot.contains(&"user-rule-group-a"));
        assert!(ids_after_bot.contains(&"user-rule-group-b"));

        // Delete group_a -> must cascade-delete user-rule-group-a while preserving group_b & bot_b.
        let group_deleted = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.delete",
                OperationId::new(),
                json!({ "groupId": group_a_id }),
            )
            .await
            .expect("group_v2.delete");
        assert_eq!(group_deleted.data, json!(true));

        let rules_after_group_delete = harness
            .commands
            .execute_name(
                &principal,
                "pulse_rule_list",
                OperationId::new(),
                json!({}),
            )
            .await
            .expect("pulse_rule_list after group delete");
        let ids_after_group: Vec<&str> = rules_after_group_delete
            .data
            .as_array()
            .expect("rule list array")
            .iter()
            .filter_map(|r| r["id"].as_str())
            .collect();
        assert!(
            !ids_after_group.contains(&"user-rule-group-a"),
            "group_v2.delete must cascade-delete Pulse rules targeting deleted group; remaining: {ids_after_group:?}"
        );
        assert!(ids_after_group.contains(&"user-rule-group-b"));
        assert!(ids_after_group.contains(&"user-rule-bot-b"));
    }

    #[tokio::test]
    async fn bot_v2_delete_removes_bot_from_all_groups_promotes_lead_and_blocks_reuse() {
        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();

        let bot_a = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "name": "Removable Bot A",
                    "slug": "removable-bot-a",
                    "skipBootstrapGreeting": true
                }),
            )
            .await
            .expect("create bot_a");
        let bot_a_id = bot_a.data["id"].as_str().expect("bot_a id").to_string();

        let bot_b = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "name": "Surviving Bot B",
                    "slug": "surviving-bot-b",
                    "skipBootstrapGreeting": true
                }),
            )
            .await
            .expect("create bot_b");
        let bot_b_id = bot_b.data["id"].as_str().expect("bot_b id").to_string();

        let group_1 = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.create",
                OperationId::new(),
                json!({
                    "name": "Alpha Squad",
                    "governanceMode": "lead_coordinated",
                    "members": [
                        { "botId": bot_a_id, "role": "lead" },
                        { "botId": bot_b_id, "role": "member" }
                    ]
                }),
            )
            .await
            .expect("create group_1");
        let group_1_id = group_1.data["group"]["id"]
            .as_str()
            .expect("group_1 id")
            .to_string();
        let group_1_home = group_1.data["group"]["homePath"]
            .as_str()
            .expect("group_1 homePath")
            .to_string();

        let group_2 = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.create",
                OperationId::new(),
                json!({
                    "name": "Solo Squad",
                    "governanceMode": "peer_round_robin",
                    "members": [
                        { "botId": bot_a_id, "role": "member" }
                    ]
                }),
            )
            .await
            .expect("create group_2");
        let group_2_id = group_2.data["group"]["id"]
            .as_str()
            .expect("group_2 id")
            .to_string();
        let group_2_home = group_2.data["group"]["homePath"]
            .as_str()
            .expect("group_2 homePath")
            .to_string();

        let mut event_rx = harness.events.subscribe();

        // Delete bot_a.
        let deleted = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.delete",
                OperationId::new(),
                json!({ "botId": bot_a_id }),
            )
            .await
            .expect("bot_v2.delete");
        assert_eq!(deleted.data, json!(true));

        // 1. bot_v2.list must no longer contain bot_a.
        let bot_list = harness
            .commands
            .execute_name(&principal, "bot_v2.list", OperationId::new(), json!({}))
            .await
            .expect("bot_v2.list");
        let bot_ids: Vec<&str> = bot_list
            .data
            .as_array()
            .expect("bot list array")
            .iter()
            .filter_map(|b| b["id"].as_str())
            .collect();
        assert!(!bot_ids.contains(&bot_a_id.as_str()));
        assert!(bot_ids.contains(&bot_b_id.as_str()));

        // 2. group_1 must have removed bot_a, promoted bot_b to lead, and synced group.json.
        let g1_after = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.get",
                OperationId::new(),
                json!({ "groupId": group_1_id }),
            )
            .await
            .expect("group_v2.get group_1");
        let g1_members = g1_after.data["memberships"]
            .as_array()
            .expect("group_1 memberships");
        assert_eq!(g1_members.len(), 1);
        assert_eq!(g1_members[0]["botId"], bot_b_id);
        assert_eq!(g1_members[0]["role"], "lead");

        let g1_manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(std::path::Path::new(&group_1_home).join("group.json"))
                .expect("read group_1 group.json"),
        )
        .expect("parse group_1 group.json");
        assert_eq!(g1_manifest["members"].as_array().map(Vec::len), Some(1));
        assert_eq!(g1_manifest["members"][0]["botId"], bot_b_id);
        assert_eq!(g1_manifest["members"][0]["role"], "lead");

        // 3. group_2 must have no remaining members and synced group.json.
        let g2_after = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.get",
                OperationId::new(),
                json!({ "groupId": group_2_id }),
            )
            .await
            .expect("group_v2.get group_2");
        assert_eq!(
            g2_after.data["memberships"].as_array().map(Vec::len),
            Some(0)
        );
        let g2_manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(std::path::Path::new(&group_2_home).join("group.json"))
                .expect("read group_2 group.json"),
        )
        .expect("parse group_2 group.json");
        assert_eq!(g2_manifest["members"].as_array().map(Vec::len), Some(0));

        // 4. Attempting to create or update a group with the deleted bot ID must fail.
        let create_err = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.create",
                OperationId::new(),
                json!({
                    "name": "Ghost Group",
                    "governanceMode": "lead_coordinated",
                    "members": [{ "botId": bot_a_id, "role": "lead" }]
                }),
            )
            .await;
        assert!(
            create_err.is_err(),
            "creating a group with a deleted bot must be rejected"
        );

        let update_err = harness
            .commands
            .execute_name(
                &principal,
                "group_v2.update",
                OperationId::new(),
                json!({
                    "groupId": group_1_id,
                    "members": [
                        { "botId": bot_b_id, "role": "lead" },
                        { "botId": bot_a_id, "role": "member" }
                    ]
                }),
            )
            .await;
        assert!(
            update_err.is_err(),
            "updating a group to include a deleted bot must be rejected"
        );

        // 5. Verify GroupSpaceChanged & BotDeleted events were broadcast.
        let mut saw_g1_changed = false;
        let mut saw_g2_changed = false;
        let mut saw_bot_deleted = false;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !(saw_g1_changed && saw_g2_changed && saw_bot_deleted) {
                match event_rx.recv().await {
                    Ok(ev) if ev.channel == crate::host::events::BOT_V2_HOST_EVENT => {
                        let s = ev.payload.to_string();
                        if s.contains("group_space_changed") && s.contains(&group_1_id) {
                            saw_g1_changed = true;
                        }
                        if s.contains("group_space_changed") && s.contains(&group_2_id) {
                            saw_g2_changed = true;
                        }
                        if s.contains("bot_deleted") && s.contains(&bot_a_id) {
                            saw_bot_deleted = true;
                        }
                    }
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        })
        .await;
        assert!(saw_g1_changed, "expected group_space_changed for group_1");
        assert!(saw_g2_changed, "expected group_space_changed for group_2");
        assert!(saw_bot_deleted, "expected bot_deleted for bot_a");
    }

    #[tokio::test]
    async fn session_hand_to_bot_and_worker_transfer_roundtrip() {
        use db::models::{
            project::{CreateProject, Project},
            session::{CreateSession, Session},
            task::{CreateTask, Task},
            workspace::{CreateWorkspace, Workspace},
        };

        let harness = build_bot_host_test_harness().await;
        let principal = Principal::local_desktop();

        // Create two active bots (Alpha & Beta).
        let bot_a = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "request": {
                        "name": "Alpha",
                        "slug": "alpha",
                        "defaultAgentId": "claude_code",
                        "skipBootstrapGreeting": true
                    }
                }),
            )
            .await
            .expect("create bot alpha");
        let bot_a_id = bot_a.data["id"].as_str().expect("bot a id").to_string();

        let bot_b = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.create",
                OperationId::new(),
                json!({
                    "request": {
                        "name": "Beta",
                        "slug": "beta",
                        "defaultAgentId": "codex",
                        "skipBootstrapGreeting": true
                    }
                }),
            )
            .await
            .expect("create bot beta");
        let bot_b_id = bot_b.data["id"].as_str().expect("bot b id").to_string();

        // Seed a regular workspace session (project -> task -> workspace -> session).
        let project_id = uuid::Uuid::new_v4();
        Project::create(
            &harness.bots.pool,
            &CreateProject {
                name: "Demo Repo".to_string(),
                repositories: Vec::new(),
                parent_project_id: None,
                root_path: "/tmp/demo-repo".to_string(),
            },
            project_id,
        )
        .await
        .expect("create project");
        let task_id = uuid::Uuid::new_v4();
        Task::create(
            &harness.bots.pool,
            &CreateTask::from_title_description(project_id, "Fix login bug".into(), None),
            task_id,
        )
        .await
        .expect("create task");
        let workspace_id = uuid::Uuid::new_v4();
        Workspace::create(
            &harness.bots.pool,
            &CreateWorkspace {
                branch: "feat/fix-login".to_string(),
                agent_working_dir: Some("/tmp/demo-worktree".to_string()),
                use_worktree: true,
                project_id,
                container_ref: None,
                parent_workspace_id: None,
            },
            workspace_id,
            task_id,
        )
        .await
        .expect("create workspace");
        let conv_id = uuid::Uuid::new_v4();
        Session::create(
            &harness.bots.pool,
            &CreateSession {
                executor: Some("claude_code".to_string()),
                agent_id: Some(
                    agents::AgentId::parse("claude_code").expect("parse agent id"),
                ),
                provider_instance_id: None,
                task_id: Some(task_id),
                name: Some("Investigate OAuth timeout".to_string()),
                initial_prompt: Some("Please trace the OAuth callback timeout".to_string()),
                status: None,
            },
            conv_id,
            workspace_id,
        )
        .await
        .expect("create session");

        // 1. Hand workspace session -> Bot Alpha.
        let handed = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.session_hand_to_bot",
                OperationId::new(),
                json!({
                    "conversationId": conv_id.to_string(),
                    "targetBotId": bot_a_id,
                    "note": "Take over and finish the regression test"
                }),
            )
            .await
            .expect("session_hand_to_bot");
        let worker_id = handed.data["worker"]["id"]
            .as_str()
            .expect("worker id")
            .to_string();
        assert_eq!(handed.data["targetBotId"].as_str(), Some(bot_a_id.as_str()));
        assert_eq!(
            handed.data["conversationId"].as_str(),
            Some(conv_id.to_string().as_str())
        );
        assert!(handed.data["transferredFromBotId"].is_null());
        assert_eq!(
            handed.data["worker"]["status"].as_str(),
            Some("waiting_for_input")
        );
        assert_eq!(
            handed.data["worker"]["gitBranch"].as_str(),
            Some("feat/fix-login")
        );

        // 2. Handing the same session to Alpha again is rejected as duplicate.
        let dup_err = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.session_hand_to_bot",
                OperationId::new(),
                json!({
                    "conversationId": conv_id.to_string(),
                    "targetBotId": bot_a_id
                }),
            )
            .await;
        assert!(
            dup_err.is_err(),
            "duplicate handoff to same bot must fail"
        );

        // 3. Transfer worker from Bot Alpha -> Bot Beta via `bot_v2.worker_transfer`.
        let transferred = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.worker_transfer",
                OperationId::new(),
                json!({
                    "workerRunId": worker_id,
                    "targetBotId": bot_b_id,
                    "note": "Beta please review and merge"
                }),
            )
            .await
            .expect("worker_transfer");
        assert_eq!(
            transferred.data["fromBotId"].as_str(),
            Some(bot_a_id.as_str())
        );
        assert_eq!(
            transferred.data["toBotId"].as_str(),
            Some(bot_b_id.as_str())
        );
        assert_eq!(
            transferred.data["worker"]["botId"].as_str(),
            Some(bot_b_id.as_str())
        );
        assert_eq!(
            transferred.data["worker"]["status"].as_str(),
            Some("waiting_for_input")
        );

        // 4. Same-bot transfer is rejected.
        let same_bot_err = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.worker_transfer",
                OperationId::new(),
                json!({
                    "workerRunId": worker_id,
                    "targetBotId": bot_b_id
                }),
            )
            .await;
        assert!(same_bot_err.is_err(), "transfer to same bot must fail");

        // 5. Re-handing an already-owned workspace session to Bot Alpha via `session_hand_to_bot`
        // seamlessly transfers it back from Beta to Alpha.
        let rehanded = harness
            .commands
            .execute_name(
                &principal,
                "bot_v2.session_hand_to_bot",
                OperationId::new(),
                json!({
                    "conversationId": conv_id.to_string(),
                    "targetBotId": bot_a_id,
                    "note": "Back to Alpha"
                }),
            )
            .await
            .expect("rehand via session_hand_to_bot");
        assert_eq!(
            rehanded.data["transferredFromBotId"].as_str(),
            Some(bot_b_id.as_str())
        );
        assert_eq!(
            rehanded.data["worker"]["botId"].as_str(),
            Some(bot_a_id.as_str())
        );
    }
}



