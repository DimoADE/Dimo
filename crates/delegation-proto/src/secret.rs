//! Shared `request_secret` argument contract used by the companion and Host.
//!
//! Validation is exhaustive (no fail-fast): every structural and field-level
//! defect is collected in a single pass so callers receive all actionable
//! errors at once.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAX_SECRET_FIELDS: usize = 8;
pub const MAX_SECRET_TITLE_CHARS: usize = 256;
pub const MAX_SECRET_FIELD_ID_CHARS: usize = 64;
pub const MAX_SECRET_LABEL_CHARS: usize = 128;
pub const MAX_SECRET_TEXT_CHARS: usize = 2048;

/// How a collected secret is delivered without exposing plaintext in model
/// conversation context.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretDeliveryMode {
    /// Store in Host memory under an opaque `sec_<uuid>` handle resolved
    /// out-of-band by trusted tools (e.g. `browser_type`).
    #[default]
    SecretRef,
    /// Write exact bytes (no trailing newline) to an owner-only temp file and
    /// return only the file path + metadata.
    File,
}

/// Specification of a single secret input field shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretFieldSpec {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default = "default_required")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub delivery: SecretDeliveryMode,
}

/// Specification of an interactive `request_secret` prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretRequestSpec {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub fields: Vec<SecretFieldSpec>,
}

fn default_required() -> bool {
    true
}

fn is_valid_field_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
        && !id.contains("..")
}

fn parse_optional_text(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    path: &str,
    max_chars: usize,
    errors: &mut Vec<String>,
) -> Option<String> {
    match obj.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                if trimmed.chars().count() > max_chars {
                    errors.push(format!("{path} exceeds {max_chars} characters"));
                }
                Some(trimmed.to_string())
            }
        }
        Some(_) => {
            errors.push(format!("{path} must be a string"));
            None
        }
    }
}

/// Exhaustively validate `request_secret` MCP arguments in a single pass.
///
/// Collects all validation errors instead of failing on the first violation.
pub fn validate_secret_request(args: &Value) -> Result<SecretRequestSpec, Vec<String>> {
    let Some(obj) = args.as_object() else {
        return Err(vec![
            "request_secret arguments must be a JSON object".to_string(),
        ]);
    };

    let mut errors = Vec::new();

    let title = match obj.get("title") {
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                errors.push("request_secret is missing a non-empty `title`".to_string());
                String::new()
            } else {
                if trimmed.chars().count() > MAX_SECRET_TITLE_CHARS {
                    errors.push(format!(
                        "request_secret `title` exceeds {MAX_SECRET_TITLE_CHARS} characters"
                    ));
                }
                trimmed.to_string()
            }
        }
        None | Some(Value::Null) => {
            errors.push("request_secret is missing a non-empty `title`".to_string());
            String::new()
        }
        Some(_) => {
            errors.push("request_secret `title` must be a string".to_string());
            String::new()
        }
    };

    let reason = parse_optional_text(
        obj,
        "reason",
        "request_secret `reason`",
        MAX_SECRET_TEXT_CHARS,
        &mut errors,
    );

    let mut fields = Vec::new();
    let mut seen_ids = HashSet::new();

    match obj.get("fields") {
        Some(Value::Array(arr)) => {
            if arr.is_empty() {
                errors.push("request_secret requires at least one field in `fields`".to_string());
            }
            if arr.len() > MAX_SECRET_FIELDS {
                errors.push(format!(
                    "request_secret supports at most {MAX_SECRET_FIELDS} fields per call (got {})",
                    arr.len()
                ));
            }
            for (idx, item) in arr.iter().enumerate() {
                let Some(field_obj) = item.as_object() else {
                    errors.push(format!("fields[{idx}] must be a JSON object"));
                    continue;
                };

                let id = match field_obj.get("id") {
                    Some(Value::String(raw)) => {
                        let trimmed = raw.trim();
                        if trimmed.is_empty() {
                            errors.push(format!("fields[{idx}] is missing a non-empty `id`"));
                            String::new()
                        } else {
                            if trimmed.chars().count() > MAX_SECRET_FIELD_ID_CHARS {
                                errors.push(format!(
                                    "fields[{idx}] `id` exceeds {MAX_SECRET_FIELD_ID_CHARS} characters"
                                ));
                            }
                            if !is_valid_field_id(trimmed) {
                                errors.push(format!(
                                    "fields[{idx}] `id` `{trimmed}` contains invalid characters (allowed: ASCII letters, digits, `_`, `-`, `.`)"
                                ));
                            }
                            if !seen_ids.insert(trimmed.to_string()) {
                                errors
                                    .push(format!("fields[{idx}] has duplicate `id` `{trimmed}`"));
                            }
                            trimmed.to_string()
                        }
                    }
                    None | Some(Value::Null) => {
                        errors.push(format!("fields[{idx}] is missing a non-empty `id`"));
                        String::new()
                    }
                    Some(_) => {
                        errors.push(format!("fields[{idx}] `id` must be a string"));
                        String::new()
                    }
                };

                let label = match field_obj.get("label") {
                    Some(Value::String(raw)) => {
                        let trimmed = raw.trim();
                        if trimmed.is_empty() {
                            errors.push(format!("fields[{idx}] is missing a non-empty `label`"));
                            String::new()
                        } else {
                            if trimmed.chars().count() > MAX_SECRET_LABEL_CHARS {
                                errors.push(format!(
                                    "fields[{idx}] `label` exceeds {MAX_SECRET_LABEL_CHARS} characters"
                                ));
                            }
                            trimmed.to_string()
                        }
                    }
                    None | Some(Value::Null) => {
                        errors.push(format!("fields[{idx}] is missing a non-empty `label`"));
                        String::new()
                    }
                    Some(_) => {
                        errors.push(format!("fields[{idx}] `label` must be a string"));
                        String::new()
                    }
                };

                let description = parse_optional_text(
                    field_obj,
                    "description",
                    &format!("fields[{idx}] `description`"),
                    MAX_SECRET_TEXT_CHARS,
                    &mut errors,
                );

                let placeholder = parse_optional_text(
                    field_obj,
                    "placeholder",
                    &format!("fields[{idx}] `placeholder`"),
                    MAX_SECRET_TEXT_CHARS,
                    &mut errors,
                );

                let required = match field_obj.get("required") {
                    None | Some(Value::Null) => true,
                    Some(Value::Bool(val)) => *val,
                    Some(_) => {
                        errors.push(format!("fields[{idx}] `required` must be a boolean"));
                        true
                    }
                };

                let delivery = match field_obj.get("delivery") {
                    None | Some(Value::Null) => SecretDeliveryMode::SecretRef,
                    Some(Value::String(raw)) => match raw.as_str() {
                        "secret_ref" => SecretDeliveryMode::SecretRef,
                        "file" => SecretDeliveryMode::File,
                        other => {
                            errors.push(format!(
                                "fields[{idx}] has invalid `delivery` `{other}` (expected \"secret_ref\" or \"file\")"
                            ));
                            SecretDeliveryMode::SecretRef
                        }
                    },
                    Some(_) => {
                        errors.push(format!(
                            "fields[{idx}] `delivery` must be \"secret_ref\" or \"file\""
                        ));
                        SecretDeliveryMode::SecretRef
                    }
                };

                fields.push(SecretFieldSpec {
                    id,
                    label,
                    description,
                    required,
                    placeholder,
                    delivery,
                });
            }
        }
        None | Some(Value::Null) => {
            errors.push("request_secret requires a `fields` array".to_string());
        }
        Some(_) => {
            errors.push("request_secret `fields` must be an array".to_string());
        }
    }

    if errors.is_empty() {
        Ok(SecretRequestSpec {
            title,
            reason,
            fields,
        })
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        MAX_SECRET_FIELDS, SecretDeliveryMode, SecretFieldSpec, SecretRequestSpec,
        validate_secret_request,
    };

    #[test]
    fn accepts_valid_request_with_defaults_and_explicit_modes() {
        let input = json!({
            "title": "GitHub Deployment Credentials",
            "reason": "Needed to authenticate CLI and login form.",
            "fields": [
                {
                    "id": "password",
                    "label": "Account Password",
                    "placeholder": "Enter password"
                },
                {
                    "id": "ssh_key",
                    "label": "Deploy Key",
                    "description": "Private PEM key",
                    "required": false,
                    "delivery": "file"
                }
            ]
        });

        let spec = validate_secret_request(&input).expect("valid spec");
        assert_eq!(
            spec,
            SecretRequestSpec {
                title: "GitHub Deployment Credentials".to_string(),
                reason: Some("Needed to authenticate CLI and login form.".to_string()),
                fields: vec![
                    SecretFieldSpec {
                        id: "password".to_string(),
                        label: "Account Password".to_string(),
                        description: None,
                        required: true,
                        placeholder: Some("Enter password".to_string()),
                        delivery: SecretDeliveryMode::SecretRef,
                    },
                    SecretFieldSpec {
                        id: "ssh_key".to_string(),
                        label: "Deploy Key".to_string(),
                        description: Some("Private PEM key".to_string()),
                        required: false,
                        placeholder: None,
                        delivery: SecretDeliveryMode::File,
                    },
                ],
            }
        );

        let round_trip = serde_json::to_value(&spec).expect("serialize");
        assert_eq!(
            validate_secret_request(&round_trip).expect("round-trip"),
            spec
        );
    }

    #[test]
    fn collects_all_validation_errors_in_single_pass() {
        let bad = json!({
            "title": "   ",
            "reason": 123,
            "fields": [
                {
                    "id": "dup_id",
                    "label": "",
                    "required": "yes",
                    "delivery": "clipboard"
                },
                {
                    "id": "dup_id",
                    "label": "Valid Label",
                    "delivery": "secret_ref"
                },
                {
                    "id": "../escape",
                    "label": "Bad ID",
                    "description": 42
                }
            ]
        });

        let errors = validate_secret_request(&bad).expect_err("should fail");
        assert!(errors.iter().any(|e| e.contains("title")));
        assert!(errors.iter().any(|e| e.contains("reason")));
        assert!(
            errors
                .iter()
                .any(|e| e.contains("fields[0]") && e.contains("label"))
        );
        assert!(
            errors
                .iter()
                .any(|e| e.contains("fields[0]") && e.contains("required"))
        );
        assert!(
            errors
                .iter()
                .any(|e| e.contains("fields[0]") && e.contains("delivery"))
        );
        assert!(
            errors
                .iter()
                .any(|e| e.contains("fields[1]") && e.contains("duplicate"))
        );
        assert!(
            errors
                .iter()
                .any(|e| e.contains("fields[2]") && e.contains("invalid characters"))
        );
        assert!(
            errors
                .iter()
                .any(|e| e.contains("fields[2]") && e.contains("description"))
        );
        assert!(
            errors.len() >= 8,
            "expected all errors in one pass, got {errors:?}"
        );
    }

    #[test]
    fn rejects_empty_and_too_many_fields() {
        let empty = json!({ "title": "Secrets", "fields": [] });
        let errs = validate_secret_request(&empty).expect_err("empty fields");
        assert!(errs.iter().any(|e| e.contains("at least one field")));

        let too_many_fields: Vec<_> = (0..=MAX_SECRET_FIELDS)
            .map(|i| json!({ "id": format!("k{i}"), "label": format!("Key {i}") }))
            .collect();
        let too_many = json!({ "title": "Too Many", "fields": too_many_fields });
        let errs = validate_secret_request(&too_many).expect_err("too many fields");
        assert!(errs.iter().any(|e| e.contains("at most 8 fields")));
    }

    #[test]
    fn rejects_non_object_root() {
        let errs =
            validate_secret_request(&json!(["not", "an", "object"])).expect_err("non-object root");
        assert_eq!(errs.len(), 1);
        assert!(errs[0].contains("JSON object"));
    }
}
