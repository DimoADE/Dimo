use conversations::collaboration;
use plugins::CollaborationHostError;
use serde_json::Value;
use uuid::Uuid;

pub(super) fn host_error(error: collaboration::CollaborationError) -> CollaborationHostError {
    CollaborationHostError::new(stable_code(error.code), error.message)
}

fn stable_code(code: &str) -> &'static str {
    match code {
        "not_found" => "not_found",
        "out_of_scope" => "out_of_scope",
        "steer_unsupported" => "steer_unsupported",
        "steer_no_active_turn" => "steer_no_active_turn",
        "steer_conflict" => "steer_conflict",
        "delay_exceeds_cap" => "delay_exceeds_cap",
        "nickname_taken" => "nickname_taken",
        "not_a_member" => "not_a_member",
        "limit_exceeded" => "limit_exceeded",
        "conversation_missing_agent" => "conversation_missing_agent",
        _ => "conversation_control_failed",
    }
}

pub(super) fn text(input: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| input.get(*key).and_then(Value::as_str))
        .unwrap_or("")
        .trim()
        .to_string()
}

pub(super) fn optional_text(input: &Value, keys: &[&str]) -> Option<String> {
    let value = text(input, keys);
    (!value.is_empty()).then_some(value)
}

pub(super) fn required_text(
    input: &Value,
    keys: &[&str],
) -> Result<String, CollaborationHostError> {
    let value = text(input, keys);
    if value.is_empty() {
        return Err(CollaborationHostError::new(
            "not_found",
            format!("{} is required", keys[0]),
        ));
    }
    Ok(value)
}

pub(super) fn required_uuid(input: &Value, keys: &[&str]) -> Result<Uuid, CollaborationHostError> {
    let raw = text(input, keys);
    Uuid::parse_str(&raw)
        .map_err(|_| CollaborationHostError::new("not_found", format!("{} is required", keys[0])))
}

pub(super) fn truthy(input: &Value, keys: &[&str]) -> bool {
    keys.iter().any(|key| match input.get(*key) {
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_i64().is_some_and(|value| value != 0),
        Some(Value::String(value)) => value == "true" || value == "1",
        _ => false,
    })
}

pub(super) fn string_list(input: &Value, keys: &[&str]) -> Vec<String> {
    keys.iter()
        .find_map(|key| input.get(*key).and_then(Value::as_array))
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}
