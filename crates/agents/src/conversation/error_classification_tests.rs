use serde_json::json;

use super::{ConversationTurnErrorKind, classify_turn_error};

#[test]
fn classifies_403_billing_and_quota_as_rejected_not_auth_required() {
    for raw in [
        json!({ "http_status": 403, "error_code": "insufficient_balance" }),
        json!({ "http_status": 403, "error": { "code": "insufficient_quota" } }),
        json!({ "status": 402, "type": "credit_balance_too_low" }),
    ] {
        let kind = classify_turn_error(Some("auth_required"), Some(&raw));
        assert_eq!(kind, ConversationTurnErrorKind::Rejected, "raw={raw}");
    }
    assert_eq!(
        classify_turn_error(Some("insufficient_balance"), None),
        ConversationTurnErrorKind::Rejected
    );
}

#[test]
fn classifies_503_and_model_unavailable_codes_as_service_error() {
    for raw in [
        json!({ "http_status": 503, "error": { "code": "model_not_found" } }),
        json!({ "http_status": 503, "code": "no_available_channel" }),
        json!({ "error_code": "model_not_found" }),
    ] {
        let kind = classify_turn_error(Some("rpc_-32000"), Some(&raw));
        assert_eq!(kind, ConversationTurnErrorKind::ServiceError, "raw={raw}");
    }
    assert_eq!(
        classify_turn_error(Some("model_not_found"), None),
        ConversationTurnErrorKind::ServiceError
    );
}

#[test]
fn only_quota_and_rate_limit_errors_attach_plan_usage() {
    let service_err = super::ConversationError::new(
        "thread-store conflict",
        Some("internal_error".into()),
        None,
    );
    assert!(!service_err.is_quota_or_rate_limit());

    let busy_err = super::ConversationError::new(
        "thread-store conflict: already has an active writer",
        Some("session_busy".into()),
        None,
    );
    assert!(!busy_err.is_quota_or_rate_limit());

    let rate_limited = super::ConversationError::new(
        "too many requests",
        None,
        Some(json!({ "http_status": 429 })),
    );
    assert!(rate_limited.is_quota_or_rate_limit());

    let billing = super::ConversationError::new(
        "insufficient quota",
        Some("insufficient_quota".into()),
        None,
    );
    assert!(billing.is_quota_or_rate_limit());
}
