use super::*;

pub async fn dispatch_workflow(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let ws_root = workspace_root_from_env();
    let data = match sub {
        "catalog" => {
            if let Some(def_id) = args
                .flag_any(&["definition-id", "definition"])
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                client
                    .call_command(
                        "workflow_versions",
                        json!({ "definitionId": def_id, "limit": 100 }),
                    )
                    .await?
            } else {
                let listed = client
                    .call_command("workflow_list", json!({ "limit": 100 }))
                    .await?;
                let focus = read_canvas_focus().await;
                annotate_catalog_with_focus(listed, focus.as_ref())
            }
        }
        "read" => {
            let path = args.req_pos(2, "path")?;
            read_workflow_source(path, ws_root.as_deref()).await?
        }
        "write" => {
            let path = args.req_pos(2, "path")?;
            let definition = args.req_spec_file_flag("file")?;
            if !definition.is_object() {
                return Err(CliError::invalid_args(
                    "Workflow definition in `--file` must be a JSON object.",
                ));
            }
            let target = resolve_safe_source_path(path, ws_root.as_deref()).map_err(|msg| {
                CliError::from_host_error(
                    Some(422),
                    "invalid_source_path",
                    msg.clone(),
                    vec![violation("path", "invalid_source_path", &msg)],
                )
            })?;
            // Validate canonically against the live Host before saving.
            client
                .call_command(
                    "workflow_validate",
                    json!({ "request": { "definition": definition } }),
                )
                .await?;

            let serialized = serde_json::to_string_pretty(&definition)
                .map(|s| format!("{s}\n"))
                .map_err(|err| CliError::runtime("serialization_error", err.to_string()))?;
            let expected_rev = args
                .flag_any(&["expected-revision", "revision"])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let write_outcome = tokio::task::spawn_blocking(move || {
                atomic_cas_write_text(&target, &serialized, expected_rev.as_deref())
            })
            .await
            .map_err(|err| {
                CliError::runtime(
                    "write_worker_error",
                    format!("workflow write failed: {err}"),
                )
            })?;
            let revision =
                write_outcome.map_err(|(code, msg)| cas_write_error_to_cli(code, msg))?;
            json!({
                "path": path,
                "revision": revision,
            })
        }
        "patch" => {
            let spec = args.req_spec_file_flag("file")?;
            let mut body = match spec {
                Value::Array(ops) => {
                    let mut map = Map::new();
                    map.insert("operations".to_string(), Value::Array(ops));
                    map
                }
                Value::Object(map) => map,
                _ => {
                    return Err(CliError::invalid_args(
                        "`--file` for `workflow patch` must be a JSON object or operations array.",
                    ));
                }
            };
            if let Some(path) = args.pos(2).or_else(|| args.flag("path")) {
                body.insert("path".to_string(), json!(path));
            }
            insert_opt_str(
                &mut body,
                "expectedRevision",
                args.flag_any(&["expected-revision", "revision"]),
            );
            insert_opt_str(&mut body, "name", args.flag("name"));
            if args.has_bool("no-write") {
                body.insert("write".to_string(), json!(false));
            } else if args.has_bool("write") {
                body.insert("write".to_string(), json!(true));
            }
            let patch_args = Value::Object(body);
            tokio::task::spawn_blocking(move || {
                execute_workflow_graph_patch(&patch_args, ws_root.as_deref())
            })
            .await
            .map_err(|err| {
                CliError::runtime(
                    "patch_worker_error",
                    format!("workflow patch failed: {err}"),
                )
            })??
        }
        "validate" => {
            let definition = if let Some(def) = args.spec_file_flag("file")? {
                def
            } else if let Some(path) = args.pos(2) {
                load_workflow_definition(path, ws_root.as_deref()).await?
            } else {
                return Err(CliError::invalid_args(
                    "Provide `<path>` or `--file <def.json|->` for `workflow validate`.",
                ));
            };
            client
                .call_command(
                    "workflow_validate",
                    json!({ "request": { "definition": definition } }),
                )
                .await?
        }
        "publish" => {
            let path = args.req_pos(2, "path")?;
            let definition = if let Some(def) = args.spec_file_flag("file")? {
                def
            } else {
                load_workflow_definition(path, ws_root.as_deref()).await?
            };
            let definition_id = args
                .flag_any(&["definition-id", "definition"])
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            client
                .call_command(
                    "workflow_publish",
                    json!({
                        "request": {
                            "definition": definition,
                            "definitionId": definition_id,
                            "sourcePath": path,
                        }
                    }),
                )
                .await?
        }
        "start" => {
            let definition_version_id = args.req_pos(2, "definition_version_id")?;
            let input = args.json_flag("input")?.unwrap_or_else(|| json!({}));
            if args.flag_any(&["workspace", "workspace-id"]).is_none()
                && args.flag_any(&["project", "project-id"]).is_some()
            {
                return Err(CliError::invalid_args_with_hint(
                    "`workflow start` requires a workspace UUID via `--workspace <workspace-id>`, not `--project`.",
                    "Run `dimo worktree list --project <project-id> --json` to find the workspace UUID, or omit `--workspace` to use the current workspace.",
                ));
            }
            let workspace_id = crate::commands::workbench::resolve_workspace_id(
                args.flag_any(&["workspace", "workspace-id"]),
                client,
            )
            .await?;
            let policy_override = args.json_flag("policy-override")?.unwrap_or(Value::Null);
            let debug_step_id = args
                .flag("debug-step")
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            client
                .call_command(
                    "workflow_start",
                    json!({
                        "request": {
                            "definitionVersionId": definition_version_id,
                            "workspaceId": workspace_id,
                            "input": input,
                            "policyOverride": policy_override,
                            "debugStepId": debug_step_id,
                        }
                    }),
                )
                .await?
        }
        "inspect" => workflow_inspect(args, client).await?,
        "debug" => {
            let path_or_run = args.pos(2);
            let input = args.json_flag("input")?.unwrap_or_else(|| json!({}));
            if let Some(from_step) = args.flag("from-step") {
                let parent_run_id = args
                    .flag_any(&["run", "run-id", "parent-run", "parent-run-id"])
                    .or(path_or_run)
                    .ok_or_else(|| {
                        CliError::invalid_args(
                            "Missing required `<run_id>` (or `--run <run_id>`) for `workflow debug --from-step <step_id>`.",
                        )
                    })?;
                let definition_version_id = if let Some(ver) =
                    args.flag_any(&["definition-version", "definition-version-id", "version"])
                {
                    ver.to_string()
                } else {
                    let show_op = crate::client::derive_command_operation_id(
                        &client.config().operation_id,
                        "show",
                    );
                    let run = client
                        .call_command_with_operation_id(
                            "workflow_show",
                            &show_op,
                            json!({ "runId": parent_run_id }),
                        )
                        .await?;
                    run.get("definitionVersionId")
                        .or_else(|| run.get("definition_version_id"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .ok_or_else(|| {
                            CliError::invalid_args_with_hint(
                                format!(
                                    "Could not resolve `definitionVersionId` for parent run `{parent_run_id}`."
                                ),
                                "Pass `--definition-version <uuid>` explicitly.",
                            )
                        })?
                };
                let scope = args.flag("scope").unwrap_or("node");
                client
                    .call_command(
                        "workflow_fork",
                        json!({
                            "request": {
                                "parentRunId": parent_run_id,
                                "definitionVersionId": definition_version_id,
                                "stepId": from_step,
                                "scope": scope,
                            }
                        }),
                    )
                    .await?
            } else {
                let path = path_or_run.or_else(|| args.flag("path"));
                let definition = if let Some(def) = args.spec_file_flag("file")? {
                    def
                } else if let Some(p) = path {
                    load_workflow_definition(p, ws_root.as_deref()).await?
                } else {
                    return Err(CliError::invalid_args(
                        "Missing required `<path>` or `--file <def.json|->` for `workflow debug`.",
                    ));
                };
                let step_id = args.flag_any(&["step", "step-id"]).ok_or_else(|| {
                    CliError::invalid_args_with_hint(
                        "Missing required flag `--step <step_id>` for `workflow debug`.",
                        "Specify which step node to debug via `--step <step_id>` (or fork an existing run with `--from-step <step_id>`).",
                    )
                })?;
                if args.flag_any(&["workspace", "workspace-id"]).is_none()
                    && args.flag_any(&["project", "project-id"]).is_some()
                {
                    return Err(CliError::invalid_args_with_hint(
                        "`workflow debug` expects a workspace UUID via `--workspace <workspace-id>`, not `--project`.",
                        "Run `dimo worktree list --project <project-id> --json` to find the workspace UUID, or omit `--workspace`.",
                    ));
                }
                let definition_id = args
                    .flag_any(&["definition-id", "definition"])
                    .map(|s| json!(s))
                    .unwrap_or(Value::Null);
                let workspace_id = args
                    .flag_any(&["workspace", "workspace-id"])
                    .map(|s| json!(s))
                    .unwrap_or(Value::Null);
                let policy_override = args.json_flag("policy-override")?.unwrap_or(Value::Null);
                let parent_run_id = args
                    .flag_any(&["parent-run", "parent-run-id"])
                    .map(|s| json!(s))
                    .unwrap_or(Value::Null);
                let scope = args.flag("scope").unwrap_or("node");
                client
                    .call_command(
                        "workflow_debug",
                        json!({
                            "request": {
                                "definition": definition,
                                "definitionId": definition_id,
                                "sourcePath": path.map(|s| json!(s)).unwrap_or(Value::Null),
                                "workspaceId": workspace_id,
                                "input": input,
                                "policyOverride": policy_override,
                                "stepId": step_id,
                                "parentRunId": parent_run_id,
                                "scope": scope,
                            }
                        }),
                    )
                    .await?
            }
        }
        "pause" => {
            let run_id = args.req_pos(2, "run_id")?;
            let reason = args
                .payload_flag("reason")?
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            client
                .call_command(
                    "workflow_pause",
                    json!({ "request": { "runId": run_id, "reason": reason } }),
                )
                .await?
        }
        "resume" => {
            let run_id = args.req_pos(2, "run_id")?;
            client
                .call_command(
                    "workflow_resume_run",
                    json!({ "request": { "runId": run_id } }),
                )
                .await?
        }
        "cancel" => {
            let run_id = args.req_pos(2, "run_id")?;
            let reason = args
                .payload_flag("reason")?
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            client
                .call_command(
                    "workflow_cancel",
                    json!({ "request": { "runId": run_id, "reason": reason } }),
                )
                .await?
        }
        "step" => {
            let action = args.req_pos(2, "pause|continue|accept|review")?;
            let run_id = args.req_pos(3, "run_id")?;
            let step_id = args.req_flag("step")?;
            match action {
                "pause" => {
                    let reason = args
                        .payload_flag("reason")?
                        .or(args.payload_flag("note")?)
                        .map(|s| json!(s))
                        .unwrap_or(Value::Null);
                    client
                        .call_command(
                            "workflow_pause_step",
                            json!({
                                "request": {
                                    "runId": run_id,
                                    "stepId": step_id,
                                    "reason": reason,
                                }
                            }),
                        )
                        .await?
                }
                "continue" => {
                    let text = if let Some(t) = args.payload_flag("text")? {
                        t
                    } else if let Some(n) = args.payload_flag("note")? {
                        n
                    } else if let Some(i) = args.payload_flag("input")? {
                        i
                    } else {
                        return Err(CliError::invalid_args_with_hint(
                            "Missing required flag `--text <str|@file|->` for `workflow step continue`.",
                            "Provide the continuation input via `--text <str|@file|->` (aliases: `--note`, `--input`).",
                        ));
                    };
                    client
                        .call_command(
                            "workflow_step_input",
                            json!({
                                "request": {
                                    "runId": run_id,
                                    "stepId": step_id,
                                    "text": text,
                                }
                            }),
                        )
                        .await?
                }
                "accept" => {
                    let mut req = Map::new();
                    req.insert("runId".to_string(), json!(run_id));
                    req.insert("stepId".to_string(), json!(step_id));
                    insert_opt_str(&mut req, "candidateId", args.flag("candidate"));
                    insert_opt_string(&mut req, "note", args.payload_flag("note")?);
                    client
                        .call_command(
                            "workflow_accept_candidate",
                            json!({ "request": Value::Object(req) }),
                        )
                        .await?
                }
                "review" => {
                    let review_action = args.flag_any(&["decision", "action"]).unwrap_or("accept");
                    let mut decision = json!({
                        "kind": review_action,
                        "step_id": step_id,
                    });
                    if review_action == "accept"
                        && let Some(obj) = decision.as_object_mut()
                    {
                        obj.insert(
                            "output".into(),
                            args.json_flag("output")?.unwrap_or(Value::Null),
                        );
                    }
                    client
                        .call_command(
                            "workflow_resume",
                            json!({
                                "request": {
                                    "runId": run_id,
                                    "decision": decision,
                                }
                            }),
                        )
                        .await?
                }
                other => {
                    return Err(CliError::invalid_args_with_hint(
                        format!("Unknown `workflow step` action `{other}`."),
                        "Valid actions: pause, continue, accept, review.",
                    ));
                }
            }
        }
        "approve" => {
            let run_id = args.req_pos(2, "run_id")?;
            let step_id = args
                .flag_any(&["step", "step-id", "approval", "approval-id"])
                .ok_or_else(|| {
                    CliError::invalid_args_with_hint(
                        "Missing required flag `--step <step_id>` for `workflow approve`.",
                        "Pass `--step <step_id>` (aliases `--step-id`, `--approval`, `--approval-id`) matching the waiting Approval/UserGate step.",
                    )
                })?;
            let raw_decision = args.req_payload_flag("decision")?;
            let note = args.payload_flag("note")?;
            let decision = build_workflow_decision_payload(&raw_decision, note.as_deref());
            client
                .call_command(
                    "workflow_decide",
                    json!({
                        "request": {
                            "runId": run_id,
                            "stepId": step_id,
                            "decision": decision,
                        }
                    }),
                )
                .await?
        }
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `workflow` subcommand `{other}`."),
                "Valid subcommands: catalog, read, write, patch, validate, publish, start, inspect, debug, pause, resume, cancel, step, approve.",
            ));
        }
    };
    Ok(CommandOutput::Structured(data))
}

pub(super) fn build_workflow_decision_payload(raw_decision: &str, note: Option<&str>) -> Value {
    let trimmed = raw_decision.trim();
    if let Ok(mut parsed) = serde_json::from_str::<Value>(trimmed) {
        if let Some(obj) = parsed.as_object_mut()
            && let Some(n) = note
            && !obj.contains_key("note")
        {
            obj.insert("note".to_string(), json!(n));
        }
        return parsed;
    }

    let mut obj = Map::new();
    obj.insert("decision".to_string(), json!(trimmed));
    obj.insert("selectedOptionId".to_string(), json!(trimmed));
    match trimmed.to_ascii_lowercase().as_str() {
        "approve" | "approved" | "accept" | "yes" | "true" => {
            obj.insert("approved".to_string(), json!(true));
        }
        "reject" | "rejected" | "deny" | "denied" | "no" | "false" => {
            obj.insert("approved".to_string(), json!(false));
        }
        _ => {}
    }
    if let Some(n) = note {
        obj.insert("note".to_string(), json!(n));
    }
    Value::Object(obj)
}

pub(super) async fn workflow_inspect(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<Value, CliError> {
    let run_id = args.req_pos(2, "run_id")?;
    let base_op = client.config().operation_id.clone();

    let run = client
        .call_command_with_operation_id("workflow_show", &base_op, json!({ "runId": run_id }))
        .await?;
    let version_id = run
        .get("definitionVersionId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let ver_op = crate::client::derive_command_operation_id(&base_op, "ver");
    let steps_op = crate::client::derive_command_operation_id(&base_op, "steps");
    let (version_res, steps_res, events_res) = tokio::join!(
        client.call_command_with_operation_id(
            "workflow_version",
            &ver_op,
            json!({ "versionId": version_id }),
        ),
        client.call_command_with_operation_id(
            "workflow_steps",
            &steps_op,
            json!({ "runId": run_id }),
        ),
        fetch_all_workflow_events(client, &base_op, run_id),
    );
    let version = version_res?;
    let steps = steps_res?;
    let events = events_res?;
    let definition = version
        .get("normalizedJson")
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);

    Ok(json!({
        "run": run,
        "version": version,
        "definition": definition,
        "steps": steps,
        "events": events,
    }))
}

pub(super) async fn fetch_all_workflow_events(
    client: &HostClient,
    base_op_id: &str,
    run_id: &str,
) -> Result<Vec<Value>, CliError> {
    let mut all = Vec::new();
    let mut after_sequence: i64 = 0;
    let mut page_idx: usize = 0;
    loop {
        let page_op =
            crate::client::derive_command_operation_id(base_op_id, &format!("ev-{page_idx}"));
        let value = client
            .call_command_with_operation_id(
                "workflow_events",
                &page_op,
                json!({
                    "runId": run_id,
                    "afterSequence": after_sequence,
                    "limit": 500,
                }),
            )
            .await?;
        let Some(page) = value.as_array() else {
            break;
        };
        let count = page.len();
        all.extend(page.iter().cloned());
        if count < 500 {
            break;
        }
        let next = page
            .last()
            .and_then(|ev| ev.get("sequence"))
            .and_then(Value::as_i64)
            .unwrap_or(after_sequence);
        if next <= after_sequence {
            break;
        }
        after_sequence = next;
        page_idx += 1;
    }
    Ok(all)
}

pub(super) fn bool_field(value: &Value, keys: &[&str]) -> Option<bool> {
    for key in keys {
        if let Some(found) = value.get(*key).and_then(Value::as_bool) {
            return Some(found);
        }
    }
    None
}

pub fn compute_effective_hop_count(arguments: &Value) -> u32 {
    let parent_env_hop = std::env::var("DIMO_PULSE_HOP_COUNT").ok().and_then(|v| {
        v.trim()
            .parse::<u64>()
            .ok()
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
    });
    compute_effective_hop_count_with_env(arguments, parent_env_hop)
}

pub fn compute_effective_hop_count_with_env(arguments: &Value, parent_env_hop: Option<u32>) -> u32 {
    let explicit_hop = arguments
        .get("hop_count")
        .or_else(|| arguments.get("hopCount"))
        .or_else(|| {
            arguments
                .get("trace")
                .and_then(|t| t.get("hopCount").or_else(|| t.get("hop_count")))
        })
        .and_then(Value::as_u64)
        .map(|v| u32::try_from(v).unwrap_or(u32::MAX));

    match (parent_env_hop, explicit_hop) {
        (Some(parent), Some(explicit)) => (parent.saturating_add(1)).max(explicit),
        (Some(parent), None) => parent.saturating_add(1),
        (None, Some(explicit)) => explicit,
        (None, None) => 0,
    }
}

pub(super) fn extract_trace_root_event_id(arguments: &Value) -> Option<String> {
    let from_args = str_prop(arguments, &["root_event_id", "rootEventId"])
        .or_else(|| {
            arguments
                .get("trace")
                .and_then(|t| str_prop(t, &["rootEventId", "root_event_id"]))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let from_env = std::env::var("DIMO_PULSE_ROOT_EVENT_ID")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|s| !s.is_empty());
    from_args.or(from_env)
}

pub(super) fn extract_trace_parent_run_id(arguments: &Value) -> Option<String> {
    let from_args = str_prop(arguments, &["parent_run_id", "parentRunId"])
        .or_else(|| {
            arguments
                .get("trace")
                .and_then(|t| str_prop(t, &["parentRunId", "parent_run_id"]))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let from_env = std::env::var("DIMO_PULSE_PARENT_RUN_ID")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|s| !s.is_empty());
    from_args.or(from_env)
}

pub(super) fn synthesize_timer_rule_args(arguments: &Value) -> Value {
    let id = str_prop(arguments, &["id"])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let name = str_prop(arguments, &["name"]).unwrap_or("").to_string();
    let description = str_prop(arguments, &["description"]).map(str::to_string);
    let eval_mode = str_prop(arguments, &["eval_mode", "evalMode"]).unwrap_or("observe");
    let temporal = arguments.get("temporal").cloned().unwrap_or(Value::Null);
    let targets = arguments
        .get("targets")
        .cloned()
        .or_else(|| {
            arguments
                .get("target")
                .cloned()
                .map(|single| json!([single]))
        })
        .unwrap_or_else(|| json!([]));

    let source_kind = match temporal.get("kind").and_then(Value::as_str) {
        Some("cron" | "time_cron") => "time_cron",
        Some("once" | "time_once") => "time_once",
        Some("interval" | "time_interval") => "time_interval",
        Some("inactivity_sla" | "time_sla") => "time_sla",
        _ => "time_cron",
    };

    let mut normalized_temporal = temporal;
    if let Some(obj) = normalized_temporal.as_object_mut()
        && let Some(kind_str) = obj.get("kind").and_then(Value::as_str)
    {
        let canonical = match kind_str {
            "time_cron" => "cron",
            "time_once" => "once",
            "time_interval" => "interval",
            "time_sla" => "inactivity_sla",
            other => other,
        };
        obj.insert("kind".into(), json!(canonical));
    }

    let draft_only = bool_field(
        arguments,
        &["draft_only", "draftOnly", "propose_only", "proposeOnly"],
    )
    .unwrap_or(false);

    let mut synthesized = json!({
        "enabled": bool_field(arguments, &["enabled"]).unwrap_or(true),
        "draft_only": draft_only,
        "spec": {
            "name": name,
            "description": description,
            "evalMode": eval_mode,
            "orchestrator": "direct_reflex",
            "filter": {
                "sourceKinds": [source_kind],
                "sourceInstanceIds": [],
                "eventTypes": [],
                "allowedActors": [],
                "conditions": [],
            },
            "temporal": normalized_temporal,
            "debounceMs": 0,
            "claimExclusive": false,
            "targets": targets,
        }
    });
    if let Some(id) = id
        && let Some(obj) = synthesized.as_object_mut()
    {
        obj.insert("id".into(), json!(id));
    }
    synthesized
}

pub(super) fn normalize_rule_spec_camel_case(raw: &Value) -> Value {
    let Some(src) = raw.as_object() else {
        return raw.clone();
    };
    let mut out = src.clone();

    rename_alias(&mut out, "eval_mode", "evalMode");
    rename_alias(&mut out, "project_id", "projectId");
    rename_alias(&mut out, "workspace_id", "workspaceId");
    rename_alias(&mut out, "debounce_ms", "debounceMs");
    rename_alias(&mut out, "claim_exclusive", "claimExclusive");
    rename_alias(&mut out, "task_meta", "taskMeta");

    if let Some(Value::Object(cb_map)) = out.get_mut("callback") {
        rename_alias(cb_map, "payload_template", "payloadTemplate");
    }

    if let Some(Value::Object(meta_map)) = out.get_mut("taskMeta") {
        rename_alias(meta_map, "task_kind", "taskKind");
        rename_alias(meta_map, "lifecycle_state", "lifecycleState");
        rename_alias(meta_map, "bound_rule_template_id", "boundRuleTemplateId");
        rename_alias(meta_map, "last_tested_at", "lastTestedAt");
        rename_alias(meta_map, "last_test_passed", "lastTestPassed");
        rename_alias(meta_map, "last_run_at", "lastRunAt");
        rename_alias(meta_map, "last_run_status", "lastRunStatus");
        rename_alias(meta_map, "last_run_summary", "lastRunSummary");
    }

    if let Some(Value::Object(filter_map)) = out.get_mut("filter") {
        rename_alias(filter_map, "source_kinds", "sourceKinds");
        rename_alias(filter_map, "source_instance_ids", "sourceInstanceIds");
        rename_alias(filter_map, "event_types", "eventTypes");
        rename_alias(filter_map, "allowed_actors", "allowedActors");
    }

    if let Some(Value::Object(temp_map)) = out.get_mut("temporal") {
        if let Some(kind_str) = temp_map.get("kind").and_then(Value::as_str) {
            let canonical = match kind_str {
                "time_cron" => "cron",
                "time_once" => "once",
                "time_interval" => "interval",
                "time_sla" => "inactivity_sla",
                other => other,
            };
            temp_map.insert("kind".into(), json!(canonical));
        }
        rename_alias(temp_map, "weekdays_only", "weekdaysOnly");
        rename_alias(temp_map, "catch_up_once", "catchUpOnce");
        rename_alias(temp_map, "fire_at", "fireAt");
        rename_alias(temp_map, "every_seconds", "everySeconds");
        rename_alias(temp_map, "skip_if_busy", "skipIfBusy");
        rename_alias(temp_map, "thread_key_prefix", "threadKeyPrefix");
        rename_alias(temp_map, "timeout_seconds", "timeoutSeconds");
        rename_alias(temp_map, "expected_event_types", "expectedEventTypes");
    }

    if let Some(Value::Array(targets)) = out.get_mut("targets") {
        for target in targets.iter_mut() {
            if let Some(tmap) = target.as_object_mut() {
                rename_alias(tmap, "agent_id", "agentId");
                rename_alias(tmap, "model_override", "modelOverride");
                rename_alias(tmap, "workspace_isolation", "workspaceIsolation");
                rename_alias(tmap, "project_id", "projectId");
                rename_alias(tmap, "existing_session_id", "existingSessionId");
                rename_alias(tmap, "delivery_strategy", "deliveryStrategy");
                rename_alias(tmap, "subscribe_thread", "subscribeThread");
                rename_alias(tmap, "prompt_template", "promptTemplate");
                rename_alias(tmap, "member_id", "memberId");
                rename_alias(tmap, "conversation_scope", "conversationScope");
                rename_alias(tmap, "mailbox_policy", "mailboxPolicy");
                rename_alias(tmap, "thread_id", "threadId");
                rename_alias(tmap, "space_id", "spaceId");
                rename_alias(tmap, "dispatch_mode", "dispatchMode");
                rename_alias(tmap, "message_template", "messageTemplate");
                rename_alias(tmap, "interaction_kind", "interactionKind");
                rename_alias(tmap, "title_template", "titleTemplate");
                rename_alias(tmap, "body_template", "bodyTemplate");
                rename_alias(tmap, "mirror_to_channels", "mirrorToChannels");
                rename_alias(tmap, "approval_options", "approvalOptions");
                rename_alias(tmap, "form_schema", "formSchema");
                rename_alias(tmap, "sla_timeout_seconds", "slaTimeoutSeconds");
                rename_alias(tmap, "workflow_id", "workflowId");
                rename_alias(tmap, "pinned_version", "pinnedVersion");
                rename_alias(tmap, "input_mapping", "inputMapping");

                match tmap.get("kind").and_then(Value::as_str) {
                    Some("session") => {
                        tmap.entry("mode")
                            .or_insert_with(|| json!("ephemeral_fresh"));
                    }
                    Some("user") => {
                        tmap.entry("interactionKind")
                            .or_insert_with(|| json!("notify"));
                        tmap.entry("bodyTemplate").or_insert_with(|| json!(""));
                    }
                    Some("workflow") => {
                        tmap.entry("pinnedVersion").or_insert_with(|| json!(1));
                    }
                    _ => {}
                }
            }
        }
    }

    Value::Object(out)
}

pub(super) fn normalize_sample_event_envelope(raw: &Value) -> Value {
    let Some(src) = raw.as_object() else {
        return raw.clone();
    };
    let mut out = src.clone();
    rename_alias(&mut out, "event_id", "eventId");
    rename_alias(&mut out, "delivery_id", "deliveryId");
    rename_alias(&mut out, "event_type", "eventType");
    rename_alias(&mut out, "occurred_at", "occurredAt");
    rename_alias(&mut out, "thread_key", "threadKey");
    rename_alias(&mut out, "reply_channels", "replyChannels");

    let event_id = out
        .get("eventId")
        .and_then(Value::as_str)
        .unwrap_or("evt_dry_run")
        .to_string();
    out.entry("eventId")
        .or_insert_with(|| json!(event_id.clone()));
    out.entry("deliveryId")
        .or_insert_with(|| json!(format!("dlv_{event_id}")));
    out.entry("eventType")
        .or_insert_with(|| json!("sdk.sample.event"));
    out.entry("occurredAt")
        .or_insert_with(|| json!("2026-11-15T00:00:00Z"));
    out.entry("correlations").or_insert_with(|| json!([]));
    out.entry("replyChannels").or_insert_with(|| json!([]));
    out.entry("payload").or_insert_with(|| json!({}));

    let mut source_map = out
        .get("source")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    rename_alias(&mut source_map, "instance_id", "instanceId");
    rename_alias(&mut source_map, "trust_level", "trustLevel");
    source_map
        .entry("kind")
        .or_insert_with(|| json!("sdk_custom"));
    source_map
        .entry("instanceId")
        .or_insert_with(|| json!("dry-run"));
    source_map
        .entry("trustLevel")
        .or_insert_with(|| json!("trusted_internal"));
    out.insert("source".into(), Value::Object(source_map));

    let mut actor_map = out
        .get("actor")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    rename_alias(&mut actor_map, "display_name", "displayName");
    rename_alias(&mut actor_map, "is_bot", "isBot");
    rename_alias(&mut actor_map, "is_self", "isSelf");
    actor_map.entry("id").or_insert_with(|| json!("actor-1"));
    actor_map.entry("roles").or_insert_with(|| json!([]));
    actor_map.entry("isBot").or_insert_with(|| json!(false));
    actor_map.entry("isSelf").or_insert_with(|| json!(false));
    out.insert("actor".into(), Value::Object(actor_map));

    let mut trace_map = out
        .get("trace")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    rename_alias(&mut trace_map, "root_event_id", "rootEventId");
    rename_alias(&mut trace_map, "parent_run_id", "parentRunId");
    rename_alias(&mut trace_map, "hop_count", "hopCount");
    trace_map
        .entry("rootEventId")
        .or_insert_with(|| json!(event_id));
    trace_map.entry("hopCount").or_insert_with(|| json!(0));
    out.insert("trace".into(), Value::Object(trace_map));

    Value::Object(out)
}

pub(super) fn rename_alias(map: &mut Map<String, Value>, snake: &str, camel: &str) {
    if let Some(val) = map.remove(snake) {
        map.entry(camel.to_string()).or_insert(val);
    }
}

pub(super) fn workflow_presets_catalog() -> Value {
    json!([
        {
            "kind": "direct_reflex",
            "title": "Direct Reflex",
            "summary": "Zero-token deterministic Gate -> single or fanout target (Session, Bot, Group, or User)."
        },
        {
            "kind": "superagent_router",
            "title": "Superagent Router",
            "summary": "Persistent triage BotNode + isolated coding SessionNode + Thread Subscription fanout + Outbox reply."
        },
        {
            "kind": "hybrid_pipeline",
            "title": "Hybrid Delivery Pipeline",
            "summary": "Persistent PM BotNode -> parallel isolated SessionNodes -> BoundedLoop review -> UserGate approval -> Outbox."
        },
        {
            "kind": "event_saga",
            "title": "Event Saga",
            "summary": "Multi-day stateful pipeline chaining WaitForEvent checkpoints with inactivity SLA escalation."
        },
        {
            "kind": "window_aggregator",
            "title": "Window Aggregator",
            "summary": "Sliding debounce/batch window collapsing noisy external alerts into one summarized Bot/User digest."
        }
    ])
}

// Re-export workflow_local helper for unit tests.
#[allow(unused_imports)]
pub(crate) use workflow_local::sha256_revision;
