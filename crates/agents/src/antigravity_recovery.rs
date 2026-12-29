//! Antigravity (`agy acp`) dialect failure classification and recovery rules.
//!
//! Aligned with Orca's `antigravity-executor-error.ts` and `antigravity-dialect.ts`:
//! - Stale model catalogs (`Unknown model ID`, `MODEL_PLACEHOLDER_*`, missing plan model)
//!   retire the long-lived `agy` process so the next turn reopens the **same** saved
//!   session in a fresh process.
//! - Poisoned session history (over-budget inline media `mediaresolve` or corrupted
//!   thought signatures on a resumed session) invalidates the native thread binding
//!   so Dimo's portable continuation starts a clean thread carrying text history.
//! - Standalone `⚠ ...` provider failure chunks that `agy` emits before returning
//!   `end_turn` are peeled out as turn failures rather than recorded as normal replies.

use std::collections::HashMap;

const MAX_PARSED_LENGTH: usize = 16_384;
const MIB: u64 = 1024 * 1024;
const WARNING_SIGN: char = '\u{26a0}';

const NETWORK_ISSUE_NOTICE: &str =
    "\u{26a0} There was a network issue connecting to the server, please try again.";

const GOOGLE_RPC_STATUSES: &[&str] = &[
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AntigravityFailureKind {
    /// Stale model catalog inside a long-lived `agy` process; recycle the process
    /// and reopen the same saved session ID.
    StaleModel { model_id: Option<String> },
    /// Irreversibly poisoned session history on disk; invalidate the native binding
    /// so portable continuation starts a fresh thread with text history only.
    PoisonedSession {
        reason: &'static str,
        limit_bytes: Option<u64>,
    },
    /// Standalone provider/executor error chunk emitted before `end_turn`.
    ProviderNotice { raw: String },
}

pub fn is_antigravity_placeholder_model(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.starts_with("MODEL_PLACEHOLDER_")
        && trimmed.len() > "MODEL_PLACEHOLDER_".len()
        && trimmed["MODEL_PLACEHOLDER_".len()..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn has_blank_line_paragraph_break(text: &str) -> bool {
    let mut saw_newline = false;
    for line in text.lines() {
        if saw_newline && line.trim().is_empty() {
            return true;
        }
        saw_newline = true;
    }
    false
}

fn extract_unknown_model_id(text: &str) -> Option<String> {
    let marker = "Unknown model ID:";
    let idx = text.find(marker)?;
    let rest = text[idx + marker.len()..].trim();
    let token = rest.split_whitespace().next()?;
    let cleaned = token.trim_matches(|c: char| matches!(c, '"' | '\'' | '.' | ',' | ';'));
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

fn extract_media_budget_limit(text: &str) -> Option<u64> {
    let marker = "exceeds limit ";
    let idx = text.rfind(marker)?;
    let rest = text[idx + marker.len()..].trim();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 15 {
        return None;
    }
    digits.parse::<u64>().ok()
}

pub fn is_antigravity_media_budget_error(text: &str) -> bool {
    if text.len() > MAX_PARSED_LENGTH {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    lower.contains("mediaresolve: request inline media budget exceeded")
        || lower.contains("request inline media budget exceeded")
}

pub fn is_antigravity_corrupted_thought_signature(text: &str) -> bool {
    if text.len() > MAX_PARSED_LENGTH {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    lower.contains("corrupted thought signature")
        || lower.contains("invalid thought_signature")
        || lower.contains("invalid thought signature")
        || lower.contains("thought signature is corrupted")
}

pub fn is_antigravity_stale_model_error(text: &str) -> bool {
    if text.len() > MAX_PARSED_LENGTH {
        return false;
    }
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    extract_unknown_model_id(trimmed).is_some()
        || lower.contains("unknown model key model_placeholder_")
        || lower.contains("failed to construct executor: plan model not specified")
        || is_antigravity_placeholder_model(trimmed)
}

/// Returns `true` when `chunk_text` is a standalone `⚠ ...` provider failure
/// notice emitted by `agy` right before closing a prompt with `end_turn`.
pub fn is_antigravity_provider_failure_chunk(chunk_text: &str) -> bool {
    let trimmed = chunk_text.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_PARSED_LENGTH
        || has_blank_line_paragraph_break(trimmed)
    {
        return false;
    }
    if trimmed == NETWORK_ISSUE_NOTICE
        || is_antigravity_media_budget_error(trimmed)
        || is_antigravity_corrupted_thought_signature(trimmed)
        || is_antigravity_stale_model_error(trimmed)
    {
        return true;
    }
    let Some(after_warn) = trimmed.strip_prefix(WARNING_SIGN).map(str::trim_start) else {
        return false;
    };
    if after_warn.starts_with("agent executor error:")
        || after_warn.starts_with("failed to construct executor:")
        || after_warn.starts_with("request failed (code ")
        || after_warn.starts_with("request failed with status ")
        || after_warn.starts_with("request failed with empty body (code ")
    {
        return true;
    }
    GOOGLE_RPC_STATUSES.iter().any(|status| {
        after_warn
            .strip_prefix(status)
            .is_some_and(|rest| rest.starts_with(" (code "))
    })
}

/// Classifies an Antigravity error or warning notice into its recovery strategy.
pub fn classify_antigravity_failure(text: &str) -> Option<AntigravityFailureKind> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_PARSED_LENGTH {
        return None;
    }
    if is_antigravity_media_budget_error(trimmed) {
        return Some(AntigravityFailureKind::PoisonedSession {
            reason: "antigravity_media_budget_exceeded",
            limit_bytes: extract_media_budget_limit(trimmed),
        });
    }
    if is_antigravity_corrupted_thought_signature(trimmed) {
        return Some(AntigravityFailureKind::PoisonedSession {
            reason: "antigravity_corrupted_thought_signature",
            limit_bytes: None,
        });
    }
    if is_antigravity_stale_model_error(trimmed) {
        return Some(AntigravityFailureKind::StaleModel {
            model_id: extract_unknown_model_id(trimmed),
        });
    }
    if is_antigravity_provider_failure_chunk(trimmed) {
        return Some(AntigravityFailureKind::ProviderNotice {
            raw: trimmed.to_string(),
        });
    }
    None
}

pub fn format_antigravity_failure_message(kind: &AntigravityFailureKind) -> String {
    match kind {
        AntigravityFailureKind::StaleModel { model_id } => match model_id {
            Some(id) => workspace_utils::ui_text!(
                "Antigravity's model list was out of date (it did not recognize model {id}), so the old process was closed. Send your message again to continue in this conversation.",
                "Antigravity 进程的模型列表已过期（无法识别模型 {id}），已自动回收旧进程。请重发消息以在原会话中继续。"
            ),
            None => workspace_utils::ui_text!(
                "Antigravity's model list was out of date, so the old process was closed. Send your message again to continue in this conversation.",
                "Antigravity 进程的模型列表已过期，已自动回收旧进程。请重发消息以在原会话中继续。"
            ),
        },
        AntigravityFailureKind::PoisonedSession {
            reason: "antigravity_media_budget_exceeded",
            limit_bytes,
        } => {
            let limit = limit_bytes
                .filter(|&bytes| bytes >= MIB)
                .map(|bytes| format!("{:.1} MiB ", bytes as f64 / MIB as f64))
                .unwrap_or_default();
            workspace_utils::ui_text!(
                "The images and videos in this conversation exceed Antigravity's {limit}inline media limit for one request. Send your message again to continue in a new session with the text history.",
                "当前会话历史中的图片或视频附件已超过 Antigravity 单次请求的 {limit}内联媒体上限。请重发消息，系统将自动携带文字历史在新会话中继续。"
            )
        }
        AntigravityFailureKind::PoisonedSession { .. } => {
            workspace_utils::ui_text!(
                "Antigravity's saved session is damaged (invalid thought signature). Send your message again to continue in a new session with the text history.",
                "Antigravity 历史会话状态已损坏（thought signature 异常）。请重发消息，系统将自动携带文字历史在新会话中继续。"
            )
        }
        AntigravityFailureKind::ProviderNotice { raw } => raw.clone(),
    }
}

/// Disables `agy`'s background auto-updater on Dimo-managed sessions so `agy`
/// never replaces its own binary mid-turn (matching Orca's launch contract).
pub fn disable_antigravity_auto_update_env(env: &mut HashMap<String, String>) {
    env.entry("AGY_DISABLE_AUTO_UPDATE".to_string())
        .or_insert_with(|| "1".to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_media_budget_and_thought_signature_as_poisoned_session() {
        let media = "\u{26a0} agent executor error: resolving message[52] media: mediaresolve: request inline media budget exceeded: request media exceeds limit 25165824";
        let kind = classify_antigravity_failure(media).expect("poisoned media budget");
        assert_eq!(
            kind,
            AntigravityFailureKind::PoisonedSession {
                reason: "antigravity_media_budget_exceeded",
                limit_bytes: Some(25_165_824),
            }
        );
        let msg = format_antigravity_failure_message(&kind);
        assert!(msg.contains("24.0 MiB"), "msg={msg}");

        let sig = "Internal error: corrupted thought signature on turn 14";
        assert_eq!(
            classify_antigravity_failure(sig),
            Some(AntigravityFailureKind::PoisonedSession {
                reason: "antigravity_corrupted_thought_signature",
                limit_bytes: None,
            })
        );
    }

    #[test]
    fn classifies_stale_model_errors_and_placeholder_models() {
        assert!(is_antigravity_placeholder_model("MODEL_PLACEHOLDER_M26"));
        assert!(!is_antigravity_placeholder_model("gemini-4-neon-high"));

        assert_eq!(
            classify_antigravity_failure("Unknown model ID: gemini-4-neon-high"),
            Some(AntigravityFailureKind::StaleModel {
                model_id: Some("gemini-4-neon-high".to_string()),
            })
        );
        assert_eq!(
            classify_antigravity_failure(
                "\u{26a0} failed to construct executor: plan model not specified"
            ),
            Some(AntigravityFailureKind::StaleModel { model_id: None })
        );
    }

    #[test]
    fn peels_standalone_warning_chunks_but_ignores_quoted_multiline_prose() {
        assert!(is_antigravity_provider_failure_chunk(
            "\u{26a0} RESOURCE_EXHAUSTED (code 429): quota exceeded"
        ));
        assert!(is_antigravity_provider_failure_chunk(NETWORK_ISSUE_NOTICE));
        assert!(!is_antigravity_provider_failure_chunk(
            "\u{26a0} RESOURCE_EXHAUSTED (code 429): example\n\nHere is how you handle that error."
        ));
    }
}
