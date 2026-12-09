//! Pure event-formatting, error-classification, permission-detail, and elicitation-payload
//! helpers shared by [`super::native_events`] and native turn orchestration.

use serde_json::{Map, Value, json};

use crate::{
    AgentError,
    engine::NativeEngineDriver,
    idle_compaction::CacheTier,
};

fn is_insufficient_balance_or_quota(lower: &str) -> bool {
    lower.contains("insufficient balance")
        || lower.contains("insufficient_balance")
        || lower.contains("insufficient_quota")
        || lower.contains("insufficient quota")
        || lower.contains("insufficient credit")
        || lower.contains("insufficient_credit")
        || lower.contains("insufficient funds")
        || lower.contains("credit balance is too low")
        || lower.contains("credit_balance_too_low")
        || lower.contains("billing_hard_limit")
        || lower.contains("payment required")
        || ((lower.contains("403") || lower.contains("402"))
            && (lower.contains("credit")
                || lower.contains("balance")
                || lower.contains("quota")
                || lower.contains("billing")))
}

fn is_model_unavailable_signal(lower: &str) -> bool {
    lower.contains("model_not_found")
        || lower.contains("no available channel")
        || lower.contains("no_available_channel")
        || lower.contains("model is not available")
        || lower.contains("model unavailable")
        || lower.contains("model_unavailable")
}

fn is_service_unavailable_signal(lower: &str) -> bool {
    lower.contains("503")
        || lower.contains("service unavailable")
        || lower.contains("service_unavailable")
        || lower.contains("temporarily unavailable")
}

pub(in crate::manager) fn classify_native_turn_error(message: String) -> AgentError {
    if super::super::protocol::is_session_busy_error_message(&message) {
        return AgentError::SessionBusy(message);
    }

    if crate::skills::is_codex_skills_traversal_limit_error(&message) {
        let enriched =
            crate::skills::enrich_codex_skills_traversal_error(&message, &[]).unwrap_or(message);
        return AgentError::Runtime(enriched);
    }

    let lower = message.to_ascii_lowercase();
    if is_insufficient_balance_or_quota(&lower) {
        let enriched = if lower.contains("check your account balance") {
            message
        } else {
            format!(
                "{message} — Provider rejected the request due to insufficient account balance or quota. Check your account balance/billing or switch to another provider."
            )
        };
        return AgentError::Runtime(enriched);
    }

    let is_auth = lower.contains("authentication_failed")
        || lower.contains("authentication_error")
        || lower.contains("invalid_api_key")
        || lower.contains("invalid x-api-key")
        || lower.contains("invalid api key")
        || lower.contains("not logged in")
        || lower.contains("please run /login")
        || lower.contains("login required")
        || lower.contains("401 unauthorized")
        || lower.contains("status 401")
        || lower.contains("http 401")
        || lower.contains("oauth token has expired")
        || lower.contains("token has expired");
    if is_auth {
        return AgentError::AuthenticationRequired(message);
    }

    if is_model_unavailable_signal(&lower) || is_service_unavailable_signal(&lower) {
        let enriched = if lower.contains("switch to another model")
            || lower.contains("switching to another model")
        {
            message
        } else if is_model_unavailable_signal(&lower)
            || (lower.contains("503") && lower.contains("model"))
        {
            format!(
                "{message} — The requested model is currently unavailable on this provider. Try switching to another model or provider and retry."
            )
        } else {
            format!(
                "{message} — The upstream model service is temporarily unavailable (503). Retry shortly, or switch to another model or provider."
            )
        };
        return AgentError::Runtime(enriched);
    }

    AgentError::Runtime(message)
}

pub(in crate::manager) fn parse_cache_tier(tier: Option<&str>) -> CacheTier {
    match tier {
        Some(t) if t.eq_ignore_ascii_case("1h") || t.eq_ignore_ascii_case("one_hour") => {
            CacheTier::OneHour
        }
        _ => CacheTier::FiveMinute,
    }
}

pub(super) fn format_file_change_diff_preview(input: &Value) -> Option<String> {
    let changes = input.get("changes")?.as_array()?;
    let mut sections = Vec::new();
    for change in changes {
        let path = change
            .get("path")
            .or_else(|| change.get("filePath"))
            .and_then(Value::as_str)
            .unwrap_or("file");
        if let Some(diff) = change
            .get("diff")
            .or_else(|| change.get("patch"))
            .and_then(Value::as_str)
            .filter(|d| !d.trim().is_empty())
        {
            sections.push(format!("--- {path}\n{diff}"));
        } else {
            let kind = change
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("modified");
            sections.push(format!("{kind}: {path}"));
        }
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

fn has_structured_tool_result_metadata(obj: &Map<String, Value>) -> bool {
    obj.contains_key("exitCode")
        || obj.contains_key("exit_code")
        || obj.contains_key("stderr")
        || obj.contains_key("timedOut")
        || obj.contains_key("timed_out")
        || obj.contains_key("status")
        || obj.contains_key("denied")
        || obj.contains_key("reason")
        || obj.contains_key("error")
        || matches!(
            obj.get("type").and_then(Value::as_str),
            Some("commandExecution" | "mcpToolCall")
        )
}

fn has_non_empty_output_text(obj: &Map<String, Value>) -> bool {
    [
        "aggregatedOutput",
        "aggregated_output",
        "stdout",
        "stderr",
        "output",
        "text",
    ]
    .into_iter()
    .any(|key| {
        obj.get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    })
}

pub(super) fn derive_native_tool_result_status(is_error: bool, content: &Value) -> String {
    if let Some(obj) = content.as_object() {
        if obj
            .get("timedOut")
            .or_else(|| obj.get("timed_out"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return "timed_out".to_string();
        }
        if obj.get("denied").and_then(Value::as_bool).unwrap_or(false) {
            return "denied".to_string();
        }
        if let Some(status) = obj.get("status").and_then(Value::as_str) {
            match status.trim().to_ascii_lowercase().as_str() {
                "denied" | "declined" => return "denied".to_string(),
                "timed_out" | "timedout" => return "timed_out".to_string(),
                "cancelled" | "canceled" => return "cancelled".to_string(),
                "failed" | "error" => return "failed".to_string(),
                "completed" if !is_error => return "completed".to_string(),
                "completed" => return "failed".to_string(),
                _ => {}
            }
        }
        if obj
            .get("error")
            .and_then(|err| err.get("code"))
            .and_then(Value::as_str)
            .is_some_and(|code| code.eq_ignore_ascii_case("ETIMEDOUT"))
        {
            return "timed_out".to_string();
        }
    }
    if is_error {
        "failed".to_string()
    } else {
        "completed".to_string()
    }
}

pub(super) fn format_tool_result_content(
    tool_name: Option<&str>,
    content: &Value,
    buffered: Option<String>,
) -> Option<String> {
    if let Some(s) = content.as_str() {
        return Some(s.to_string());
    }
    if tool_name == Some("fileChange")
        && let Some(diff) = format_file_change_diff_preview(content)
    {
        return Some(diff);
    }
    if let Some(obj) = content.as_object() {
        if has_structured_tool_result_metadata(obj) {
            if let Some(buf) = buffered.filter(|b| !b.is_empty())
                && !has_non_empty_output_text(obj)
            {
                let mut merged = obj.clone();
                merged.insert("aggregatedOutput".to_string(), Value::String(buf));
                return Some(Value::Object(merged).to_string());
            }
            return Some(content.to_string());
        }
        if let Some(out) = obj
            .get("aggregatedOutput")
            .or_else(|| obj.get("stdout"))
            .or_else(|| obj.get("output"))
            .or_else(|| obj.get("text"))
            .and_then(Value::as_str)
        {
            return if out.is_empty() {
                buffered.or_else(|| Some(String::new()))
            } else {
                Some(out.to_string())
            };
        }
        if content.is_null() || obj.is_empty() {
            return buffered;
        }
    }
    if content.is_null() {
        buffered
    } else {
        Some(content.to_string())
    }
}

pub(crate) fn build_permission_details(
    driver: &dyn NativeEngineDriver,
    permission_id: &str,
    tool_name: &str,
    input: &Value,
    decision_reason: Option<&str>,
    blocked_path: Option<&str>,
) -> Value {
    let cls = driver.classify_tool_call(tool_name, input, None);
    let mut details = Map::new();
    details.insert("kind".to_string(), Value::String(cls.semantic_kind));
    details.insert("title".to_string(), Value::String(cls.title));
    details.insert("toolName".to_string(), Value::String(tool_name.to_string()));
    let correlated_tool_id = input
        .get("itemId")
        .or_else(|| input.get("callId"))
        .or_else(|| input.get("toolCallId"))
        .or_else(|| input.get("toolUseId"))
        .or_else(|| input.get("toolUseID"))
        .or_else(|| input.get("tool_use_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(permission_id);
    if !correlated_tool_id.is_empty() {
        details.insert(
            "toolCallId".to_string(),
            Value::String(correlated_tool_id.to_string()),
        );
    }
    details.insert("rawInput".to_string(), input.clone());
    details.insert("input".to_string(), input.clone());
    if let Some(reason) = decision_reason.filter(|r| !r.trim().is_empty()) {
        details.insert("reason".to_string(), Value::String(reason.to_string()));
    }
    if let Some(path) = blocked_path.map(str::trim).filter(|p| !p.is_empty()) {
        details.insert("blockedPath".to_string(), Value::String(path.to_string()));
    }
    if let Some(diff) = format_file_change_diff_preview(input) {
        details.insert("content".to_string(), Value::String(diff));
    }
    Value::Object(details)
}

pub(super) fn build_question_elicitation_payload(
    questions: &Value,
) -> (String, Value, Vec<(String, String)>, bool) {
    if questions
        .get("elicitationForm")
        .and_then(Value::as_bool)
        == Some(true)
        && let Some(schema) = questions.get("requestedSchema").filter(|v| v.is_object())
    {
        let message = questions
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Agent requested user input")
            .to_string();
        return (message, schema.clone(), Vec::new(), true);
    }

    let arr = questions.as_array().cloned().unwrap_or_default();
    let mut schema_items = Vec::new();
    let mut prompt_texts = Vec::new();
    // Maps `(question_id, question_text)` for encoding answers back via the active driver.
    let mut question_keys = Vec::new();

    for (idx, item) in arr.iter().enumerate() {
        let q_text = item
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let q_id = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if q_text.is_empty() {
                    format!("q_{idx}")
                } else {
                    q_text.clone()
                }
            });
        let header = item
            .get("header")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| crate::ext_question::question_header(&q_text, idx));
        let multi_select = item
            .get("multiSelect")
            .or_else(|| item.get("isMultiSelect"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let options: Vec<Value> = item
            .get("options")
            .and_then(Value::as_array)
            .map(|opts| {
                opts.iter()
                    .filter_map(|opt| {
                        let label = opt
                            .get("label")
                            .and_then(Value::as_str)
                            .or_else(|| opt.as_str())?
                            .trim();
                        if label.is_empty() {
                            return None;
                        }
                        let mut o = Map::new();
                        o.insert("label".to_string(), Value::String(label.to_string()));
                        if let Some(desc) = opt
                            .get("description")
                            .and_then(Value::as_str)
                            .filter(|d| !d.trim().is_empty())
                        {
                            o.insert("description".to_string(), Value::String(desc.to_string()));
                        }
                        Some(Value::Object(o))
                    })
                    .collect()
            })
            .unwrap_or_default();

        if !q_text.is_empty() {
            prompt_texts.push(q_text.clone());
        }
        question_keys.push((q_id.clone(), q_text.clone()));
        schema_items.push(json!({
            "id": q_id,
            "header": header,
            "question": q_text,
            "multiSelect": multi_select,
            "options": options,
        }));
    }

    let prompt_refs: Vec<&str> = prompt_texts.iter().map(String::as_str).collect();
    let message = {
        let joined = crate::ext_question::prompt_from_texts(prompt_refs);
        if joined.is_empty() {
            "Agent requested user input".to_string()
        } else {
            joined
        }
    };
    let schema = crate::ext_question::question_schema(schema_items);
    (message, schema, question_keys, false)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{build_permission_details, classify_native_turn_error};
    use crate::{AgentError, engine::ClaudeNativeDriver};

    #[test]
    fn classifies_403_insufficient_balance_and_quota_as_runtime_not_auth() {
        for raw in [
            "HTTP 403 Forbidden: insufficient balance",
            "403 authentication_error: insufficient_quota",
            "403: Your credit balance is too low to access the API",
        ] {
            let err = classify_native_turn_error(raw.to_string());
            match err {
                AgentError::Runtime(msg) => {
                    assert!(
                        msg.contains("account balance"),
                        "expected balance guidance for `{raw}`, got: {msg}"
                    );
                    assert!(
                        msg.contains("switch to another provider"),
                        "expected provider guidance for `{raw}`, got: {msg}"
                    );
                }
                other => panic!("expected AgentError::Runtime for `{raw}`, got {other:?}"),
            }
        }
    }

    #[test]
    fn classifies_503_and_model_unavailable_with_switch_model_guidance() {
        for raw in [
            "HTTP 503 Service Unavailable: model_not_found",
            "503: no available channel for model gpt-5.4",
            "503 Service Temporarily Unavailable",
        ] {
            let err = classify_native_turn_error(raw.to_string());
            match err {
                AgentError::Runtime(msg) => {
                    assert!(
                        msg.contains("switch to another model")
                            || msg.contains("switching to another model"),
                        "expected switch-model guidance for `{raw}`, got: {msg}"
                    );
                }
                other => panic!("expected AgentError::Runtime for `{raw}`, got {other:?}"),
            }
        }
    }

    #[test]
    fn enriches_codex_skills_traversal_limit_errors_with_skills_dir_guidance() {
        let err = classify_native_turn_error(
            "failed to load skills: skills scan reached its traversal limit".to_string(),
        );
        match err {
            AgentError::Runtime(msg) => {
                assert!(msg.contains("skills scan reached its traversal limit"));
                assert!(
                    msg.contains("~/.agents/skills"),
                    "expected ~/.agents/skills guidance, got: {msg}"
                );
            }
            other => panic!("expected AgentError::Runtime, got {other:?}"),
        }
    }

    #[test]
    fn genuine_401_auth_errors_remain_authentication_required() {
        let err = classify_native_turn_error("401 Unauthorized: invalid_api_key".to_string());
        assert!(matches!(err, AgentError::AuthenticationRequired(_)));
    }

    #[test]
    fn build_permission_details_attaches_blocked_path_for_bash_without_file_path() {
        let driver = ClaudeNativeDriver::new();
        let details = build_permission_details(
            &driver,
            "perm-bash-blocked",
            "Bash",
            &json!({ "command": "cat /other/repo/config.toml" }),
            Some("Path is outside allowed directories"),
            Some("/other/repo/config.toml"),
        );

        assert_eq!(details["blockedPath"], "/other/repo/config.toml");
        assert_eq!(details["toolName"], "Bash");
        assert!(details["input"].get("file_path").is_none());
    }
}
