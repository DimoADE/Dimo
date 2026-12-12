use super::*;

pub(super) fn validate_dual_primitive_workflow(def: &Value, violations: &mut Vec<Value>) {
    let name = str_prop(def, &["name"]).unwrap_or("").trim();
    if name.is_empty() {
        violations.push(violation(
            "name",
            "empty_workflow_name",
            "Workflow name is required.",
        ));
    }

    if let Some(orch) = str_prop(def, &["orchestrator"])
        && !matches!(
            orch,
            "direct_reflex"
                | "superagent_router"
                | "hybrid_pipeline"
                | "event_saga"
                | "window_aggregator"
        )
    {
        violations.push(violation(
            "orchestrator",
            "invalid_orchestrator",
            "orchestrator must be direct_reflex, superagent_router, hybrid_pipeline, event_saga, or window_aggregator.",
        ));
    }

    let Some(steps) = def.get("steps").and_then(Value::as_array) else {
        violations.push(violation(
            "steps",
            "missing_steps",
            "Workflow steps array is required.",
        ));
        return;
    };
    if steps.is_empty() {
        violations.push(violation(
            "steps",
            "empty_steps",
            "Workflow must contain at least one step.",
        ));
        return;
    }

    let mut known_ids = BTreeSet::new();
    for (idx, step) in steps.iter().enumerate() {
        let base = format!("steps[{idx}]");
        let id = str_prop(step, &["id"]).unwrap_or("").trim();
        if !is_valid_step_id(id) {
            violations.push(violation(
                &format!("{base}.id"),
                "invalid_step_id",
                "Step id must match ^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$.",
            ));
        } else if !known_ids.insert(id.to_string()) {
            violations.push(violation(
                &format!("{base}.id"),
                "duplicate_step_id",
                &format!("Duplicate step id '{id}'."),
            ));
        }
    }

    let mut adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for id in &known_ids {
        adj.insert(id.clone(), Vec::new());
    }

    for (idx, step) in steps.iter().enumerate() {
        let base = format!("steps[{idx}]");
        let step_id = str_prop(step, &["id"]).unwrap_or("");
        let kind = str_prop(step, &["kind"]).unwrap_or("");

        if let Some(deps) = step.get("dependsOn").and_then(Value::as_array) {
            for (d_idx, dep_val) in deps.iter().enumerate() {
                let dep_id = dep_val.as_str().unwrap_or("").trim();
                if dep_id.is_empty() || !known_ids.contains(dep_id) {
                    violations.push(violation(
                        &format!("{base}.dependsOn[{d_idx}]"),
                        "unknown_dependency",
                        &format!("Step '{step_id}' depends on unknown step '{dep_id}'."),
                    ));
                } else if dep_id == step_id {
                    violations.push(violation(
                        &format!("{base}.dependsOn[{d_idx}]"),
                        "self_dependency",
                        &format!("Step '{step_id}' cannot depend on itself."),
                    ));
                } else if let Some(children) = adj.get_mut(dep_id) {
                    children.push(step_id.to_string());
                }
            }
        }

        match kind {
            "session" => {
                if str_prop(step, &["agentId", "agent_id"])
                    .unwrap_or("")
                    .trim()
                    .is_empty()
                {
                    violations.push(violation(
                        &format!("{base}.agentId"),
                        "missing_agent_id",
                        "Session step requires a non-empty agentId.",
                    ));
                }
                if str_prop(step, &["prompt"]).unwrap_or("").trim().is_empty() {
                    violations.push(violation(
                        &format!("{base}.prompt"),
                        "empty_prompt",
                        "Session step requires a non-empty prompt.",
                    ));
                }
                if bool_prop(step, &["refreshContext", "refresh_context"]) == Some(false) {
                    violations.push(violation(
                        &format!("{base}.refreshContext"),
                        "session_requires_fresh_context",
                        "Ephemeral session steps must keep refreshContext=true; use kind='bot' for persistent context.",
                    ));
                }
                let iso = str_prop(step, &["workspaceIsolation", "workspace_isolation"])
                    .unwrap_or("isolated_worktree");
                if !matches!(iso, "isolated_worktree" | "project_root" | "scratch") {
                    violations.push(violation(
                        &format!("{base}.workspaceIsolation"),
                        "invalid_workspace_isolation",
                        "workspaceIsolation must be isolated_worktree, project_root, or scratch.",
                    ));
                }
            }
            "bot" => {
                if str_prop(step, &["memberId", "member_id"])
                    .unwrap_or("")
                    .trim()
                    .is_empty()
                {
                    violations.push(violation(
                        &format!("{base}.memberId"),
                        "missing_member_id",
                        "Persistent bot step requires a non-empty memberId.",
                    ));
                }
                if str_prop(step, &["prompt"]).unwrap_or("").trim().is_empty() {
                    violations.push(violation(
                        &format!("{base}.prompt"),
                        "empty_prompt",
                        "Persistent bot step requires a non-empty prompt.",
                    ));
                }
                if bool_prop(step, &["preserveContext", "preserve_context"]) == Some(false) {
                    violations.push(violation(
                        &format!("{base}.preserveContext"),
                        "bot_requires_preserved_context",
                        "Persistent bot steps must keep preserveContext=true; use kind='session' for fresh context.",
                    ));
                }
                let scope = str_prop(step, &["conversationScope", "conversation_scope"])
                    .unwrap_or("fixed_primary");
                if !matches!(scope, "fixed_primary" | "per_thread_topic") {
                    violations.push(violation(
                        &format!("{base}.conversationScope"),
                        "invalid_conversation_scope",
                        "conversationScope must be fixed_primary or per_thread_topic.",
                    ));
                }
                let mailbox =
                    str_prop(step, &["mailboxPolicy", "mailbox_policy"]).unwrap_or("fifo_serial");
                if !matches!(mailbox, "fifo_serial" | "coalesce_batch" | "steer_active") {
                    violations.push(violation(
                        &format!("{base}.mailboxPolicy"),
                        "invalid_mailbox_policy",
                        "mailboxPolicy must be fifo_serial, coalesce_batch, or steer_active.",
                    ));
                }
            }
            "group_stage" => {
                if str_prop(step, &["spaceId", "space_id"])
                    .unwrap_or("")
                    .trim()
                    .is_empty()
                {
                    violations.push(violation(
                        &format!("{base}.spaceId"),
                        "missing_space_id",
                        "group_stage step requires a non-empty spaceId.",
                    ));
                }
                if step
                    .get("dispatchMode")
                    .or_else(|| step.get("dispatch_mode"))
                    .is_none()
                {
                    violations.push(violation(
                        &format!("{base}.dispatchMode"),
                        "missing_dispatch_mode",
                        "group_stage step requires dispatchMode.",
                    ));
                }
                if str_prop(step, &["prompt"]).unwrap_or("").trim().is_empty() {
                    violations.push(violation(
                        &format!("{base}.prompt"),
                        "empty_prompt",
                        "group_stage step requires a non-empty prompt.",
                    ));
                }
            }
            "user_gate" => {
                let ik =
                    str_prop(step, &["interactionKind", "interaction_kind"]).unwrap_or("approval");
                if !matches!(ik, "approval" | "ask_form" | "notify") {
                    violations.push(violation(
                        &format!("{base}.interactionKind"),
                        "invalid_interaction_kind",
                        "user_gate interactionKind must be approval, ask_form, or notify.",
                    ));
                }
                if str_prop(step, &["title"]).unwrap_or("").trim().is_empty() {
                    violations.push(violation(
                        &format!("{base}.title"),
                        "empty_title",
                        "user_gate step requires a non-empty title.",
                    ));
                }
            }
            "bounded_loop" => {
                match i64_prop(step, &["maxIterations", "max_iterations"]) {
                    None => violations.push(violation(
                        &format!("{base}.maxIterations"),
                        "missing_max_iterations",
                        "bounded_loop step requires integer maxIterations (1..=50).",
                    )),
                    Some(n) if n < 1 => violations.push(violation(
                        &format!("{base}.maxIterations"),
                        "max_iterations_below_minimum",
                        "bounded_loop maxIterations must be >= 1.",
                    )),
                    Some(n) if n > MAX_BOUNDED_LOOP_ITERATIONS => violations.push(violation(
                        &format!("{base}.maxIterations"),
                        "max_iterations_exceeded",
                        &format!(
                            "bounded_loop maxIterations ({n}) exceeds ceiling of {MAX_BOUNDED_LOOP_ITERATIONS}."
                        ),
                    )),
                    Some(_) => {}
                }

                match arr_prop(step, &["bodyStepIds", "body_step_ids"]) {
                    None => violations.push(violation(
                        &format!("{base}.bodyStepIds"),
                        "empty_loop_body",
                        "bounded_loop requires a non-empty bodyStepIds array.",
                    )),
                    Some([]) => violations.push(violation(
                        &format!("{base}.bodyStepIds"),
                        "empty_loop_body",
                        "bounded_loop requires at least one step in bodyStepIds.",
                    )),
                    Some(body) => {
                        for (b_idx, item) in body.iter().enumerate() {
                            let bid = item.as_str().unwrap_or("").trim();
                            if bid == step_id {
                                violations.push(violation(
                                    &format!("{base}.bodyStepIds[{b_idx}]"),
                                    "loop_self_reference",
                                    "bounded_loop cannot include itself in bodyStepIds.",
                                ));
                            } else if !known_ids.contains(bid) {
                                violations.push(violation(
                                    &format!("{base}.bodyStepIds[{b_idx}]"),
                                    "unknown_loop_body_step",
                                    &format!("bounded_loop references unknown body step '{bid}'."),
                                ));
                            }
                        }
                    }
                }

                let cond_ptr = str_prop(step, &["conditionPointer", "condition_pointer"])
                    .unwrap_or("")
                    .trim();
                if !cond_ptr.starts_with('/') {
                    violations.push(violation(
                        &format!("{base}.conditionPointer"),
                        "invalid_condition_pointer",
                        "bounded_loop conditionPointer must be an RFC 6901 JSON Pointer starting with '/'.",
                    ));
                }

                if let Some(exhausted) =
                    str_prop(step, &["onExhaustedStepId", "on_exhausted_step_id"])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    && !known_ids.contains(exhausted)
                {
                    violations.push(violation(
                        &format!("{base}.onExhaustedStepId"),
                        "unknown_exhausted_step",
                        &format!(
                            "bounded_loop onExhaustedStepId references unknown step '{exhausted}'."
                        ),
                    ));
                }
            }
            "wait_for_event" => {
                match arr_prop(step, &["eventTypes", "event_types"]) {
                    None => violations.push(violation(
                        &format!("{base}.eventTypes"),
                        "empty_event_types",
                        "wait_for_event requires a non-empty eventTypes array.",
                    )),
                    Some([]) => violations.push(violation(
                        &format!("{base}.eventTypes"),
                        "empty_event_types",
                        "wait_for_event requires at least one eventType.",
                    )),
                    Some(_) => {}
                }
                match i64_prop(step, &["timeoutSeconds", "timeout_seconds"]) {
                    None => violations.push(violation(
                        &format!("{base}.timeoutSeconds"),
                        "missing_timeout_seconds",
                        "wait_for_event requires timeoutSeconds >= 5.",
                    )),
                    Some(secs) if secs < 5 => violations.push(violation(
                        &format!("{base}.timeoutSeconds"),
                        "timeout_too_short",
                        "wait_for_event timeoutSeconds must be >= 5.",
                    )),
                    Some(_) => {}
                }
                if let Some(ptr) = str_prop(step, &["threadKeyPointer", "thread_key_pointer"])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !ptr.starts_with('/')
                {
                    violations.push(violation(
                        &format!("{base}.threadKeyPointer"),
                        "invalid_thread_key_pointer",
                        "threadKeyPointer must start with '/'.",
                    ));
                }
                if let Some(timeout_step) =
                    str_prop(step, &["onTimeoutStepId", "on_timeout_step_id"])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    && !known_ids.contains(timeout_step)
                {
                    violations.push(violation(
                        &format!("{base}.onTimeoutStepId"),
                        "unknown_timeout_step",
                        &format!(
                            "wait_for_event onTimeoutStepId references unknown step '{timeout_step}'."
                        ),
                    ));
                }
            }
            "outbox_action" => {
                let ak = str_prop(step, &["actionKind", "action_kind"]).unwrap_or("");
                if !matches!(
                    ak,
                    "reply_channel" | "emit_event" | "webhook_post" | "issue_update"
                ) {
                    violations.push(violation(
                        &format!("{base}.actionKind"),
                        "invalid_action_kind",
                        "outbox_action actionKind must be reply_channel, emit_event, webhook_post, or issue_update.",
                    ));
                }
                if str_prop(step, &["payloadTemplate", "payload_template"])
                    .unwrap_or("")
                    .trim()
                    .is_empty()
                {
                    violations.push(violation(
                        &format!("{base}.payloadTemplate"),
                        "empty_payload_template",
                        "outbox_action requires a non-empty payloadTemplate.",
                    ));
                }
            }
            other => violations.push(violation(
                &format!("{base}.kind"),
                "invalid_step_kind",
                &format!("Unsupported workflow step kind '{other}'."),
            )),
        }
    }

    let mut in_degree: BTreeMap<String, usize> = known_ids.iter().map(|k| (k.clone(), 0)).collect();
    for targets in adj.values() {
        for target in targets {
            if let Some(deg) = in_degree.get_mut(target) {
                *deg += 1;
            }
        }
    }
    let mut queue: Vec<String> = in_degree
        .iter()
        .filter(|(_, deg)| **deg == 0)
        .map(|(k, _)| k.clone())
        .collect();
    let mut visited = 0usize;
    while let Some(node) = queue.pop() {
        visited += 1;
        if let Some(targets) = adj.get(&node) {
            for target in targets {
                if let Some(deg) = in_degree.get_mut(target) {
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push(target.clone());
                    }
                }
            }
        }
    }
    if visited < known_ids.len() {
        let cycle_nodes: Vec<String> = in_degree
            .into_iter()
            .filter_map(|(k, deg)| (deg > 0).then_some(k))
            .collect();
        violations.push(violation(
            "steps",
            "dependency_cycle_detected",
            &format!(
                "Workflow dependsOn graph contains a cycle involving step(s): {}.",
                cycle_nodes.join(", ")
            ),
        ));
    }
}

pub(super) fn is_valid_step_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 {
        return false;
    }
    let mut bytes = id.bytes();
    let first = bytes.next().unwrap();
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(super) fn summarize_workflow(def: &Value) -> Value {
    let steps = def
        .get("steps")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut session_count = 0i64;
    let mut bot_count = 0i64;
    let mut loop_count = 0i64;
    for step in steps {
        match str_prop(step, &["kind"]) {
            Some("session") => session_count += 1,
            Some("bot") => bot_count += 1,
            Some("bounded_loop") => loop_count += 1,
            _ => {}
        }
    }
    json!({
        "stepCount": steps.len() as i64,
        "sessionSteps": session_count,
        "botSteps": bot_count,
        "boundedLoopSteps": loop_count,
    })
}

pub fn build_preset_workflow(preset: &str, params: &Value) -> Result<Value, String> {
    let agent_id = str_prop(params, &["agentId", "agent_id"]).unwrap_or("codex");
    let member_id = str_prop(params, &["memberId", "member_id"]).unwrap_or("bot-lead");
    let reviewer_bot =
        str_prop(params, &["reviewerMemberId", "reviewer_member_id"]).unwrap_or(member_id);
    let max_iters = i64_prop(params, &["maxIterations", "max_iterations"]).unwrap_or(3);
    let timeout_secs = i64_prop(params, &["timeoutSeconds", "timeout_seconds"]).unwrap_or(3600);

    match preset {
        "direct_reflex" => Ok(json!({
            "schemaVersion": 2,
            "name": str_prop(params, &["name"]).unwrap_or("Direct Reflex Workflow"),
            "orchestrator": "direct_reflex",
            "steps": [
                normalize_step(&json!({
                    "id": "execute_session",
                    "kind": "session",
                    "agentId": agent_id,
                    "workspaceIsolation": "isolated_worktree",
                    "refreshContext": true,
                    "prompt": str_prop(params, &["prompt"]).unwrap_or(
                        "Handle incoming Pulse event {{event.type}} on {{threadKey}}."
                    ),
                    "dependsOn": [],
                })),
                normalize_step(&json!({
                    "id": "reply_outbox",
                    "kind": "outbox_action",
                    "actionKind": "reply_channel",
                    "payloadTemplate": "Completed direct reflex for {{threadKey}}.",
                    "dependsOn": ["execute_session"],
                })),
            ],
        })),
        "superagent_router" => Ok(json!({
            "schemaVersion": 2,
            "name": str_prop(params, &["name"]).unwrap_or("Superagent Triage & Coding Router"),
            "orchestrator": "superagent_router",
            "steps": [
                normalize_step(&json!({
                    "id": "triage_bot",
                    "kind": "bot",
                    "memberId": member_id,
                    "preserveContext": true,
                    "conversationScope": "fixed_primary",
                    "mailboxPolicy": "fifo_serial",
                    "prompt": "Triage incoming ticket {{threadKey}} using rolling project memory and emit implementation brief.",
                    "dependsOn": [],
                })),
                normalize_step(&json!({
                    "id": "implement_session",
                    "kind": "session",
                    "agentId": agent_id,
                    "workspaceIsolation": "isolated_worktree",
                    "refreshContext": true,
                    "prompt": "Implement the triaged fix in a clean isolated worktree and run verification tests.",
                    "dependsOn": ["triage_bot"],
                    "inputBindings": {
                        "triageBrief": "steps.triage_bot.output"
                    },
                })),
                normalize_step(&json!({
                    "id": "reply_source",
                    "kind": "outbox_action",
                    "actionKind": "reply_channel",
                    "payloadTemplate": "Triage and implementation completed for {{threadKey}}.",
                    "dependsOn": ["implement_session"],
                })),
            ],
        })),
        "hybrid_pipeline" => Ok(json!({
            "schemaVersion": 2,
            "name": str_prop(params, &["name"]).unwrap_or("Hybrid Dual-Primitive Delivery Pipeline"),
            "orchestrator": "hybrid_pipeline",
            "steps": [
                normalize_step(&json!({
                    "id": "plan_bot",
                    "kind": "bot",
                    "memberId": member_id,
                    "preserveContext": true,
                    "conversationScope": "fixed_primary",
                    "mailboxPolicy": "fifo_serial",
                    "prompt": "Synthesize architecture plan for {{threadKey}} from persistent Bot context.",
                    "dependsOn": [],
                })),
                normalize_step(&json!({
                    "id": "code_session",
                    "kind": "session",
                    "agentId": agent_id,
                    "workspaceIsolation": "isolated_worktree",
                    "refreshContext": true,
                    "prompt": "Execute implementation in fresh session context without prior turn pollution.",
                    "dependsOn": ["plan_bot"],
                })),
                normalize_step(&json!({
                    "id": "verify_bot",
                    "kind": "bot",
                    "memberId": reviewer_bot,
                    "preserveContext": true,
                    "conversationScope": "fixed_primary",
                    "mailboxPolicy": "fifo_serial",
                    "prompt": "Audit diff and test evidence; set /approved=true when ready.",
                    "dependsOn": ["code_session"],
                })),
                normalize_step(&json!({
                    "id": "review_loop",
                    "kind": "bounded_loop",
                    "maxIterations": max_iters,
                    "bodyStepIds": ["code_session", "verify_bot"],
                    "conditionPointer": "/approved",
                    "onExhaustedStepId": "release_approval",
                    "dependsOn": ["verify_bot"],
                })),
                normalize_step(&json!({
                    "id": "release_approval",
                    "kind": "user_gate",
                    "interactionKind": "approval",
                    "title": "Approve hybrid delivery for {{threadKey}}",
                    "dependsOn": ["review_loop"],
                })),
                normalize_step(&json!({
                    "id": "publish_outbox",
                    "kind": "outbox_action",
                    "actionKind": "reply_channel",
                    "payloadTemplate": "Hybrid pipeline approved and published for {{threadKey}}.",
                    "dependsOn": ["release_approval"],
                })),
            ],
        })),
        "event_saga" => Ok(json!({
            "schemaVersion": 2,
            "name": str_prop(params, &["name"]).unwrap_or("Stateful Event Saga"),
            "orchestrator": "event_saga",
            "steps": [
                normalize_step(&json!({
                    "id": "prepare_session",
                    "kind": "session",
                    "agentId": agent_id,
                    "workspaceIsolation": "isolated_worktree",
                    "refreshContext": true,
                    "prompt": "Open candidate PR and emit verification checks for {{threadKey}}.",
                    "dependsOn": [],
                })),
                normalize_step(&json!({
                    "id": "await_ci_signal",
                    "kind": "wait_for_event",
                    "eventTypes": ["github.ci.passed", "github.pr.approved"],
                    "threadKeyPointer": "/threadKey",
                    "timeoutSeconds": timeout_secs,
                    "onTimeoutStepId": "sla_escalation_gate",
                    "dependsOn": ["prepare_session"],
                })),
                normalize_step(&json!({
                    "id": "sla_escalation_gate",
                    "kind": "user_gate",
                    "interactionKind": "notify",
                    "title": "Event Saga timed out awaiting CI/review on {{threadKey}}",
                    "dependsOn": [],
                })),
                normalize_step(&json!({
                    "id": "finalize_bot",
                    "kind": "bot",
                    "memberId": member_id,
                    "preserveContext": true,
                    "conversationScope": "fixed_primary",
                    "mailboxPolicy": "fifo_serial",
                    "prompt": "Record release completion in long-lived Bot release ledger.",
                    "dependsOn": ["await_ci_signal"],
                })),
            ],
        })),
        "window_aggregator" => Ok(json!({
            "schemaVersion": 2,
            "name": str_prop(params, &["name"]).unwrap_or("Sliding Window Digest Aggregator"),
            "orchestrator": "window_aggregator",
            "steps": [
                normalize_step(&json!({
                    "id": "digest_bot",
                    "kind": "bot",
                    "memberId": member_id,
                    "preserveContext": true,
                    "conversationScope": "fixed_primary",
                    "mailboxPolicy": "coalesce_batch",
                    "prompt": "Deduplicate and summarize batched alert window into actionable root causes.",
                    "dependsOn": [],
                })),
                normalize_step(&json!({
                    "id": "notify_digest",
                    "kind": "user_gate",
                    "interactionKind": "notify",
                    "title": "Aggregated Pulse Window Digest",
                    "dependsOn": ["digest_bot"],
                })),
            ],
        })),
        other => Err(format!(
            "Unsupported preset '{other}'; expected direct_reflex, superagent_router, hybrid_pipeline, event_saga, or window_aggregator."
        )),
    }
}

