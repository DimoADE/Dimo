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
    let schemas_op =
        crate::client::derive_command_operation_id(&client.config().operation_id, "schemas");
    let schemas = client
        .call_command_with_operation_id("pulse_event_schema_list", &schemas_op, json!({}))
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
    let summary = str_prop(&raw, &["summary"])
        .unwrap_or("")
        .trim()
        .to_string();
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
    client
        .call_command("pulse_event_schema_define", host_args)
        .await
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
        .call_command(
            "pulse_rule_save",
            json!({ "input": Value::Object(input_map) }),
        )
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

mod workflow;
pub use workflow::*;
