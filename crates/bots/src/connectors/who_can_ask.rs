//! Inbound IM `WhoCanAsk` access-control policy evaluator (ADR-0095).

use api_types::bot_v2::{WhoCanAskConfig, WhoCanAskPolicy};
use serde::{Deserialize, Serialize};

/// Decision produced by [`evaluate_who_can_ask`] for an inbound IM request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum WhoCanAskDecision {
    /// Request may proceed directly to the Bot or GroupSpace.
    Allow,
    /// Request must be escalated to the owner as a `BotItem(needs_you)` approval.
    RequireApproval { reason: String },
    /// Request is rejected without invoking the Bot.
    Deny { reason: String },
}

/// Evaluates whether `sender_id` may invoke a Bot or GroupSpace under `config`.
///
/// The Bot/Host owner (`is_owner == true`) is always permitted regardless of policy.
pub fn evaluate_who_can_ask(
    config: &WhoCanAskConfig,
    sender_id: &str,
    is_owner: bool,
) -> WhoCanAskDecision {
    if is_owner {
        return WhoCanAskDecision::Allow;
    }

    let sender = sender_id.trim();
    let in_allowlist = !sender.is_empty()
        && config
            .allowlist
            .iter()
            .map(|entry| entry.trim())
            .any(|entry| !entry.is_empty() && entry == sender);

    match config.policy {
        WhoCanAskPolicy::OwnerOnly => WhoCanAskDecision::Deny {
            reason: format!("sender `{sender}` is not permitted under owner_only policy"),
        },
        WhoCanAskPolicy::Allowlist => {
            if in_allowlist {
                WhoCanAskDecision::Allow
            } else {
                WhoCanAskDecision::Deny {
                    reason: format!("sender `{sender}` is not in the connector allowlist"),
                }
            }
        }
        WhoCanAskPolicy::AllowlistWithApproval => {
            if in_allowlist {
                WhoCanAskDecision::Allow
            } else {
                WhoCanAskDecision::RequireApproval {
                    reason: format!(
                        "sender `{sender}` is not in the allowlist and requires owner approval"
                    ),
                }
            }
        }
        WhoCanAskPolicy::Open => WhoCanAskDecision::Allow,
    }
}
