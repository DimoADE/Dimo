//! Native Pulse Event Automation (`pulse` — 7 commands) and Dual-Primitive Workflow DAGs
//! (`workflow` — 14 subcommands) calling `POST /api/v1/call/{command}` directly and
//! handling local CAS workflow source read/write/patch via `workflow_local`.

use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{
    args::ParsedArgs,
    client::HostClient,
    commands::{
        CommandOutput, insert_opt_str, insert_opt_string, insert_opt_u64,
        workflow_local::{
            self, annotate_catalog_with_focus, atomic_cas_write_text, cas_write_error_to_cli,
            execute_workflow_graph_patch, load_workflow_definition, read_canvas_focus,
            read_workflow_source, resolve_safe_source_path, str_prop, violation,
            workspace_root_from_env,
        },
    },
    output::CliError,
};

pub const MAX_HOP_COUNT: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MandateOrigin {
    ExplicitHuman,
    TrustedInternal,
    UntrustedExternal,
}

impl MandateOrigin {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "explicit_human" | "explicithuman" | "human" => Some(Self::ExplicitHuman),
            "trusted_internal" | "trustedinternal" | "internal" => Some(Self::TrustedInternal),
            "untrusted_external" | "untrustedexternal" | "external" | "untrusted" => {
                Some(Self::UntrustedExternal)
            }
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExplicitHuman => "explicit_human",
            Self::TrustedInternal => "trusted_internal",
            Self::UntrustedExternal => "untrusted_external",
        }
    }

    fn privilege_rank(self) -> u8 {
        match self {
            Self::UntrustedExternal => 0,
            Self::TrustedInternal => 1,
            Self::ExplicitHuman => 2,
        }
    }

    pub fn combine_least_privilege(self, other: Self) -> Self {
        if self.privilege_rank() <= other.privilege_rank() {
            self
        } else {
            other
        }
    }
}

/// Resolves caller `MandateOrigin` across `HostConfig::mandate_origin` / `DIMO_MANDATE_ORIGIN`
/// and optional JSON arguments using strict least-privilege intersection so an
/// `untrusted_external` turn can never escalate itself.
pub fn resolve_mandate_origin(
    config_override: Option<&str>,
    arguments: Option<&Value>,
) -> MandateOrigin {
    let mut resolved: Option<MandateOrigin> = None;
    let mut observe = |candidate: Option<MandateOrigin>| {
        if let Some(origin) = candidate {
            resolved = Some(match resolved {
                Some(existing) => existing.combine_least_privilege(origin),
                None => origin,
            });
        }
    };

    let env_val = config_override
        .map(str::to_owned)
        .or_else(|| std::env::var("DIMO_MANDATE_ORIGIN").ok());
    if let Some(raw) = env_val.as_deref() {
        if let Some(parsed) = MandateOrigin::parse(raw) {
            observe(Some(parsed));
        } else if !raw.trim().is_empty() {
            observe(Some(MandateOrigin::UntrustedExternal));
        }
    }

    if let Some(container) = arguments {
        for key in ["mandate_origin", "mandateOrigin"] {
            if let Some(raw) = container.get(key).and_then(Value::as_str) {
                observe(Some(
                    MandateOrigin::parse(raw).unwrap_or(MandateOrigin::UntrustedExternal),
                ));
            }
        }
    }

    resolved.unwrap_or(MandateOrigin::ExplicitHuman)
}

const SECRET_KEY_NAMES: &[&str] = &[
    "signing_secret",
    "signingsecret",
    "webhook_secret",
    "webhooksecret",
    "secret",
    "secret_ciphertext",
    "secretciphertext",
    "client_secret",
    "clientsecret",
    "app_secret",
    "appsecret",
    "signing_key",
    "signingkey",
];

/// Recursively scrubs signing secrets (`signing_secret`, `whsec_*`, etc.) from
/// Pulse catalog, source, or rule JSON payloads before returning to the caller.
pub fn redact_secrets(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                let normalized = key.to_ascii_lowercase();
                if SECRET_KEY_NAMES.contains(&normalized.as_str()) {
                    if !child.is_null() {
                        *child = Value::String("[REDACTED]".to_string());
                    }
                } else {
                    redact_secrets(child);
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                redact_secrets(item);
            }
        }
        Value::String(text) => {
            if text.trim_start().starts_with("whsec_") {
                *text = "whsec_[REDACTED]".to_string();
            }
        }
        _ => {}
    }
}

pub async fn dispatch_pulse(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let sub = args.req_pos(1, "subcommand")?;
    let mut data = match sub {
        "catalog" => pulse_catalog(args, client).await?,
        "event-define" => pulse_event_define(args, client).await?,
        "event-emit" => pulse_event_emit(args, client).await?,
        "timer" => pulse_timer(args, client).await?,
        "rule-save" => pulse_rule_save(args, client).await?,
        "rule-dry-run" => pulse_rule_dry_run(args, client).await?,
        "subscribe" => pulse_subscribe(args, client).await?,
        other => {
            return Err(CliError::invalid_args_with_hint(
                format!("Unknown `pulse` subcommand `{other}`."),
                "Valid subcommands: catalog, event-define, event-emit, timer, rule-save, rule-dry-run, subscribe.",
            ));
        }
    };
    redact_secrets(&mut data);
    Ok(CommandOutput::Structured(data))
}

async fn pulse_catalog(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let category = args.flag("category").unwrap_or("all");
    let project_id = args
        .flag_any(&["project", "project-id"])
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let deck = client
        .call_command("pulse_deck_snapshot", json!({ "projectId": project_id }))
        .await?;
    let schemas = client
        .call_command_with_operation_id(
            "pulse_event_schema_list",
            &format!("{}-schemas", client.config().operation_id),
            json!({}),
        )
        .await?;

    let sources = deck
        .get("sources")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let rules = deck
        .get("rules")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let subscriptions = deck
        .get("subscriptions")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));

    let mut payload = Map::new();
    payload.insert("deck".into(), deck);
    if matches!(category, "all" | "schemas") {
        payload.insert("schemas".into(), schemas.clone());
        payload.insert("eventSchemas".into(), schemas);
    }
    if matches!(category, "all" | "sources") {
        payload.insert("sources".into(), sources);
    }
    if category == "all" {
        payload.insert("rules".into(), rules);
        payload.insert("subscriptions".into(), subscriptions);
    }
    if matches!(category, "all" | "presets") {
        payload.insert("workflowPresets".into(), workflow_presets_catalog());
    }

    Ok(Value::Object(payload))
}

async fn pulse_event_define(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let mut body = if let Some(Value::Object(map)) = args.spec_file_flag("file")? {
        map
    } else {
        Map::new()
    };
    insert_opt_str(&mut body, "event_type", args.flag("event-type"));
    insert_opt_string(&mut body, "summary", args.payload_flag("summary")?);
    if let Some(schema) = args.json_flag("schema")?.or(args.json_flag("json-schema")?) {
        body.insert("json_schema".to_string(), schema);
    }

    let raw = Value::Object(body);
    let event_type = str_prop(&raw, &["event_type", "eventType"])
        .unwrap_or("")
        .trim()
        .to_string();
    if event_type.is_empty() {
        return Err(CliError::invalid_args(
            "Missing required flag `--event-type <domain.entity.action>` (or `--file`).",
        ));
    }
    let summary = str_prop(&raw, &["summary"]).unwrap_or("").trim().to_string();
    let json_schema = raw
        .get("json_schema")
        .or_else(|| raw.get("jsonSchema"))
        .cloned()
        .unwrap_or_else(|| json!({}));

    let host_args = json!({
        "eventType": event_type,
        "summary": summary,
        "jsonSchema": json_schema,
    });
    client.call_command("pulse_event_schema_define", host_args).await
}

async fn pulse_event_emit(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let mut body = if let Some(Value::Object(map)) = args.spec_file_flag("file")? {
        map
    } else {
        Map::new()
    };
    insert_opt_str(&mut body, "event_type", args.flag("event-type"));
    if let Some(payload) = args.json_flag("payload")? {
        body.insert("payload".to_string(), payload);
    }
    insert_opt_str(&mut body, "thread_key", args.flag("thread-key"));
    let correlations = args.flag_all("correlation");
    if !correlations.is_empty() {
        body.insert("correlations".to_string(), json!(correlations));
    }
    insert_opt_str(&mut body, "delivery_id", args.flag("delivery-id"));
    insert_opt_str(&mut body, "source_instance_id", args.flag("source"));
    insert_opt_u64(&mut body, "hop_count", args.flag_u64("hop-count")?);

    let raw = Value::Object(body);
    let event_type = str_prop(&raw, &["event_type", "eventType"])
        .unwrap_or("")
        .trim()
        .to_string();
    if event_type.is_empty() {
        return Err(CliError::invalid_args(
            "Missing required flag `--event-type <type>` (or `--file`).",
        ));
    }

    let hop_count = compute_effective_hop_count(&raw);
    if hop_count > MAX_HOP_COUNT {
        return Err(CliError::from_host_error(
            Some(400),
            "hop_limit_exceeded",
            format!(
                "Pulse anti-loop guard rejected event '{event_type}': hopCount {hop_count} exceeds maximum {MAX_HOP_COUNT}."
            ),
            vec![violation(
                "hopCount",
                "hop_limit_exceeded",
                &format!("hopCount {hop_count} exceeds maximum {MAX_HOP_COUNT}"),
            )],
        ));
    }

    let thread_key = str_prop(&raw, &["thread_key", "threadKey"])
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let source_instance_id = str_prop(&raw, &["source_instance_id", "sourceInstanceId"])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("dimo-cli");
    let delivery_id = str_prop(&raw, &["delivery_id", "deliveryId"])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("dlv_{}", Uuid::new_v4().simple()));
    let payload = raw.get("payload").cloned().unwrap_or_else(|| json!({}));
    let root_event_id = extract_trace_root_event_id(&raw);
    let parent_run_id = extract_trace_parent_run_id(&raw);

    let mut input = Map::new();
    input.insert("eventType".into(), json!(event_type));
    input.insert("threadKey".into(), json!(thread_key));
    input.insert("sourceInstanceId".into(), json!(source_instance_id));
    input.insert("deliveryId".into(), json!(delivery_id));
    if let Some(corrs) = raw.get("correlations").and_then(Value::as_array) {
        input.insert("correlations".into(), Value::Array(corrs.clone()));
    }
    if hop_count > 0 || root_event_id.is_some() || parent_run_id.is_some() {
        if hop_count > 0 {
            input.insert("hopCount".into(), json!(hop_count));
        }
        if let Some(ref root_id) = root_event_id {
            input.insert("rootEventId".into(), json!(root_id));
        }
        if let Some(ref run_id) = parent_run_id {
            input.insert("parentRunId".into(), json!(run_id));
        }
        let mut trace = Map::new();
        if hop_count > 0 {
            trace.insert("hopCount".into(), json!(hop_count));
        }
        if let Some(ref root_id) = root_event_id {
            trace.insert("rootEventId".into(), json!(root_id));
        }
        if let Some(ref run_id) = parent_run_id {
            trace.insert("parentRunId".into(), json!(run_id));
        }
        input.insert("trace".into(), Value::Object(trace));
    }
    input.insert("payload".into(), payload);

    client
        .call_command("pulse_event_emit", json!({ "input": Value::Object(input) }))
        .await
}

async fn pulse_timer(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let mut body = if let Some(Value::Object(map)) = args.spec_file_flag("file")? {
        map
    } else {
        Map::new()
    };
    insert_opt_str(&mut body, "id", args.flag("id"));
    insert_opt_str(&mut body, "name", args.flag("name"));
    insert_opt_string(&mut body, "description", args.payload_flag("description")?);
    insert_opt_str(&mut body, "eval_mode", args.flag("eval-mode"));
    if let Some(temporal) = args.json_flag("temporal")? {
        body.insert("temporal".to_string(), temporal);
    }
    if let Some(targets) = args.json_flag("targets")? {
        body.insert("targets".to_string(), targets);
    }
    if args.has_bool("enabled") {
        body.insert("enabled".to_string(), json!(true));
    } else if args.has_bool("disabled") {
        body.insert("enabled".to_string(), json!(false));
    }

    let raw = Value::Object(body);
    let synthesized = synthesize_timer_rule_args(&raw);
    save_pulse_rule(client, &synthesized, &raw, false).await
}

async fn pulse_rule_save(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let spec = args.req_spec_file_flag("file")?;
    save_pulse_rule(client, &spec, &spec, true).await
}

async fn save_pulse_rule(
    client: &HostClient,
    normalized_args: &Value,
    raw_caller_args: &Value,
    include_webhook_route_id: bool,
) -> Result<Value, CliError> {
    let raw_spec = normalized_args
        .get("spec")
        .cloned()
        .unwrap_or_else(|| normalized_args.clone());
    let mut spec = normalize_rule_spec_camel_case(&raw_spec);

    let mandate_origin = resolve_mandate_origin(
        client.config().mandate_origin.as_deref(),
        Some(raw_caller_args),
    );
    let requested_enabled = bool_field(normalized_args, &["enabled"])
        .or_else(|| bool_field(raw_caller_args, &["enabled"]))
        .unwrap_or(false);
    let requested_draft = bool_field(
        normalized_args,
        &["draft_only", "draftOnly", "propose_only", "proposeOnly"],
    )
    .or_else(|| {
        bool_field(
            raw_caller_args,
            &["draft_only", "draftOnly", "propose_only", "proposeOnly"],
        )
    })
    .unwrap_or(false);
    let requested_mode = str_prop(&spec, &["evalMode", "eval_mode"])
        .unwrap_or("observe")
        .to_string();

    let (final_enabled, final_draft_only, final_mode, security_notice) = if mandate_origin
        == MandateOrigin::UntrustedExternal
    {
        (
            false,
            true,
            "observe".to_string(),
            Some(json!({
                "coerced": true,
                "code": "untrusted_mandate_draft_coercion",
                "mandateOrigin": "untrusted_external",
                "requestedEnabled": requested_enabled,
                "requestedEvalMode": requested_mode,
                "enforcedDraftOnly": true,
                "enforcedEnabled": false,
                "enforcedEvalMode": "observe",
                "message": "Caller MandateOrigin is untrusted_external; rule was coerced to draftOnly=true, enabled=false, evalMode=observe and requires explicit human confirmation.",
            })),
        )
    } else if requested_draft {
        (false, true, "observe".to_string(), None)
    } else {
        (requested_enabled, false, requested_mode, None)
    };

    if let Some(spec_obj) = spec.as_object_mut() {
        spec_obj.remove("eval_mode");
        spec_obj.insert("evalMode".into(), json!(final_mode));
    }

    let id = str_prop(normalized_args, &["id"])
        .or_else(|| str_prop(raw_caller_args, &["id"]))
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let webhook_route_id = str_prop(normalized_args, &["webhook_route_id", "webhookRouteId"])
        .or_else(|| str_prop(raw_caller_args, &["webhook_route_id", "webhookRouteId"]))
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut input_map = Map::new();
    input_map.insert("id".into(), json!(id));
    input_map.insert("enabled".into(), json!(final_enabled));
    input_map.insert("draftOnly".into(), json!(final_draft_only));
    input_map.insert("mandateOrigin".into(), json!(mandate_origin.as_str()));
    if include_webhook_route_id {
        input_map.insert("webhookRouteId".into(), json!(webhook_route_id));
    }
    input_map.insert("spec".into(), spec);

    let mut host_data = client
        .call_command("pulse_rule_save", json!({ "input": Value::Object(input_map) }))
        .await?;
    redact_secrets(&mut host_data);
    if host_data.is_object() && host_data.get("rule").is_none() && host_data.get("id").is_some() {
        let rule_snapshot = host_data.clone();
        if let Some(obj) = host_data.as_object_mut() {
            obj.insert("rule".into(), rule_snapshot);
        }
    }
    if let Some(notice) = security_notice
        && let Some(obj) = host_data.as_object_mut()
    {
        obj.entry("notice").or_insert_with(|| notice.clone());
        obj.entry("securityNotice").or_insert(notice);
    }
    Ok(host_data)
}

async fn pulse_rule_dry_run(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let mut body = match args.req_spec_file_flag("file")? {
        Value::Object(map) => map,
        _ => {
            return Err(CliError::invalid_args(
                "`--file` for `pulse rule-dry-run` must be a JSON object.",
            ));
        }
    };
    if let Some(ev) = args.json_flag("event")? {
        body.insert("sample_event".to_string(), ev);
    }
    let raw = Value::Object(body);
    let raw_spec = raw
        .get("spec")
        .or_else(|| raw.get("rule"))
        .cloned()
        .unwrap_or(Value::Null);
    let raw_event = raw
        .get("sample_event")
        .or_else(|| raw.get("sampleEvent"))
        .or_else(|| raw.get("event"))
        .cloned()
        .unwrap_or(Value::Null);

    let spec = normalize_rule_spec_camel_case(&raw_spec);
    let sample_event = normalize_sample_event_envelope(&raw_event);

    client
        .call_command(
            "pulse_rule_dry_run",
            json!({
                "spec": spec,
                "sampleEvent": sample_event,
            }),
        )
        .await
}

async fn pulse_subscribe(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
    let mut body = if let Some(Value::Object(map)) = args.spec_file_flag("file")? {
        map
    } else {
        Map::new()
    };
    insert_opt_str(&mut body, "action", args.flag("action"));
    insert_opt_str(&mut body, "thread_key", args.flag("thread-key"));
    insert_opt_str(
        &mut body,
        "subscription_id",
        args.flag_any(&["subscription-id", "subscription"]),
    );
    insert_opt_str(
        &mut body,
        "subscriber_kind",
        args.flag_any(&["subscriber-kind", "kind"]),
    );
    insert_opt_str(
        &mut body,
        "subscriber_id",
        args.flag_any(&["subscriber-id", "subscriber", "rule", "rule-id"]),
    );
    if let Some(target) = args.json_flag("target")? {
        if !body.contains_key("subscriber_kind")
            && let Some(kind) = str_prop(&target, &["kind", "subscriberKind", "subscriber_kind"])
        {
            body.insert("subscriber_kind".to_string(), json!(kind));
        }
        if !body.contains_key("subscriber_id")
            && let Some(id) = str_prop(&target, &["id", "subscriberId", "subscriber_id"])
        {
            body.insert("subscriber_id".to_string(), json!(id));
        }
        body.insert("target".to_string(), target);
    }

    let raw = Value::Object(body);
    let action = str_prop(&raw, &["action"]).unwrap_or("subscribe");
    match action {
        "unsubscribe" => {
            let mut sub_id = str_prop(&raw, &["subscription_id", "subscriptionId"])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            if sub_id.is_none() {
                let thread_key = str_prop(&raw, &["thread_key", "threadKey"])
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let subscriber_id = str_prop(&raw, &["subscriber_id", "subscriberId"])
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let (Some(tk), Some(sid)) = (thread_key, subscriber_id) {
                    let deck = client
                        .call_command("pulse_deck_snapshot", json!({ "projectId": null }))
                        .await?;
                    sub_id = deck
                        .get("subscriptions")
                        .and_then(Value::as_array)
                        .and_then(|subs| {
                            subs.iter().find_map(|s| {
                                let matches_pair = s.get("threadKey").and_then(Value::as_str)
                                    == Some(tk)
                                    && s.get("subscriberId").and_then(Value::as_str) == Some(sid);
                                if matches_pair {
                                    s.get("id").and_then(Value::as_str).map(str::to_string)
                                } else {
                                    None
                                }
                            })
                        });
                }
            }

            let Some(subscription_id) = sub_id else {
                return Err(CliError::from_host_error(
                    Some(400),
                    "missing_unsubscribe_selector",
                    "Missing subscription_id for unsubscribe (or an active thread_key + subscriber_id pair).",
                    vec![violation(
                        "subscription_id",
                        "missing_unsubscribe_selector",
                        "subscription_id is required to unsubscribe (or an active thread_key + subscriber_id pair).",
                    )],
                ));
            };

            let resp = client
                .call_command(
                    "pulse_thread_unsubscribe",
                    json!({ "subscriptionId": subscription_id }),
                )
                .await?;
            if resp.is_null() {
                Ok(json!({
                    "unsubscribed": true,
                    "subscriptionId": subscription_id,
                    "active": false,
                }))
            } else {
                Ok(resp)
            }
        }
        "subscribe" => {
            let thread_key = str_prop(&raw, &["thread_key", "threadKey"])
                .unwrap_or("")
                .trim()
                .to_string();
            let subscriber_kind = str_prop(&raw, &["subscriber_kind", "subscriberKind"])
                .unwrap_or("")
                .trim()
                .to_string();
            let subscriber_id = str_prop(&raw, &["subscriber_id", "subscriberId"])
                .unwrap_or("")
                .trim()
                .to_string();
            let active = bool_field(&raw, &["active"]).unwrap_or(true);

            client
                .call_command(
                    "pulse_thread_subscribe",
                    json!({
                        "threadKey": thread_key,
                        "subscriberKind": subscriber_kind,
                        "subscriberId": subscriber_id,
                        "active": active,
                    }),
                )
                .await
        }
        other => Err(CliError::invalid_args(format!(
            "Unsupported action '{other}'; expected 'subscribe' or 'unsubscribe'."
        ))),
    }
}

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
                CliError::runtime("write_worker_error", format!("workflow write failed: {err}"))
            })?;
            let revision = write_outcome.map_err(|(code, msg)| cas_write_error_to_cli(code, msg))?;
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
                CliError::runtime("patch_worker_error", format!("workflow patch failed: {err}"))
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
            let workspace_id = args
                .flag_any(&["workspace", "workspace-id", "project", "project-id"])
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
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
                let mut req = Map::new();
                if let Some(run_id) = args.flag("run").or(path_or_run) {
                    req.insert("runId".to_string(), json!(run_id));
                }
                if let Some(path) = args.flag("path") {
                    req.insert("sourcePath".to_string(), json!(path));
                }
                req.insert("stepId".to_string(), json!(from_step));
                req.insert("input".to_string(), input);
                client
                    .call_command("workflow_fork", json!({ "request": Value::Object(req) }))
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
                let definition_id = args
                    .flag_any(&["definition-id", "definition"])
                    .map(|s| json!(s))
                    .unwrap_or(Value::Null);
                let workspace_id = args
                    .flag_any(&["workspace", "workspace-id", "project", "project-id"])
                    .map(|s| json!(s))
                    .unwrap_or(Value::Null);
                let policy_override = args.json_flag("policy-override")?.unwrap_or(Value::Null);
                let step_id = args.flag("step").map(|s| json!(s)).unwrap_or(Value::Null);
                let parent_run_id = args
                    .flag("parent-run")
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
                .call_command("workflow_resume_run", json!({ "request": { "runId": run_id } }))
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
                    let mut req = Map::new();
                    req.insert("runId".to_string(), json!(run_id));
                    req.insert("stepId".to_string(), json!(step_id));
                    insert_opt_string(&mut req, "note", args.payload_flag("note")?);
                    if let Some(input) = args.json_flag("input")? {
                        req.insert("input".to_string(), input);
                    }
                    client
                        .call_command(
                            "workflow_step_input",
                            json!({ "request": Value::Object(req) }),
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
                    let review_action = args
                        .flag_any(&["decision", "action"])
                        .unwrap_or("accept");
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
            let decision = args.req_flag("decision")?;
            let mut req = Map::new();
            req.insert("runId".to_string(), json!(run_id));
            insert_opt_str(
                &mut req,
                "approvalId",
                args.flag_any(&["approval", "approval-id"]),
            );
            req.insert("decision".to_string(), json!(decision));
            insert_opt_string(&mut req, "note", args.payload_flag("note")?);
            client
                .call_command("workflow_decide", json!({ "request": Value::Object(req) }))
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

async fn workflow_inspect(args: &ParsedArgs, client: &HostClient) -> Result<Value, CliError> {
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

    let ver_op = format!("{base_op}-ver");
    let steps_op = format!("{base_op}-steps");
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

async fn fetch_all_workflow_events(
    client: &HostClient,
    base_op_id: &str,
    run_id: &str,
) -> Result<Vec<Value>, CliError> {
    let mut all = Vec::new();
    let mut after_sequence: i64 = 0;
    let mut page_idx: usize = 0;
    loop {
        let page_op = format!("{base_op_id}-ev-{page_idx}");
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

fn bool_field(value: &Value, keys: &[&str]) -> Option<bool> {
    for key in keys {
        if let Some(found) = value.get(*key).and_then(Value::as_bool) {
            return Some(found);
        }
    }
    None
}

pub fn compute_effective_hop_count(arguments: &Value) -> u32 {
    let parent_env_hop = std::env::var("DIMO_PULSE_HOP_COUNT")
        .ok()
        .and_then(|v| {
            v.trim()
                .parse::<u64>()
                .ok()
                .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        });
    compute_effective_hop_count_with_env(arguments, parent_env_hop)
}

pub fn compute_effective_hop_count_with_env(
    arguments: &Value,
    parent_env_hop: Option<u32>,
) -> u32 {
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

fn extract_trace_root_event_id(arguments: &Value) -> Option<String> {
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

fn extract_trace_parent_run_id(arguments: &Value) -> Option<String> {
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

fn synthesize_timer_rule_args(arguments: &Value) -> Value {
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
        .or_else(|| arguments.get("target").cloned().map(|single| json!([single])))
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

fn normalize_rule_spec_camel_case(raw: &Value) -> Value {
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

fn normalize_sample_event_envelope(raw: &Value) -> Value {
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

fn rename_alias(map: &mut Map<String, Value>, snake: &str, camel: &str) {
    if let Some(val) = map.remove(snake) {
        map.entry(camel.to_string()).or_insert(val);
    }
}

fn workflow_presets_catalog() -> Value {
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
