//! Pure deterministic Owner Decision Salvage extractor (ADR-0096).
//!
//! Scans recent user turns for explicit owner directives or corrections and
//! surfaces bounded, deduplicated `SalvagedDecision` candidates for
//! `builtin:memory-tidy-up`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::readd_guard::memory_fingerprint;

pub const DEFAULT_MAX_SALVAGED_DECISIONS: usize = 12;
pub const MAX_SALVAGED_DECISION_CHARS: usize = 240;

/// Speaker role of a turn passed to Owner Decision Salvage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnRole {
    User,
    Assistant,
    System,
}

/// Minimal turn snippet inspected for explicit owner directives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationTurnSnippet {
    pub role: TurnRole,
    pub content: String,
    #[serde(default)]
    pub timestamp: Option<String>,
}

/// Priority classification of a salvaged owner directive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SalvagePriority {
    PinnedRule,
    Correction,
    Preference,
}

/// Bounded candidate decision extracted from explicit owner utterances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SalvagedDecision {
    pub text: String,
    pub matched_trigger: String,
    pub priority: SalvagePriority,
    pub suggested_pinned: bool,
    #[serde(default)]
    pub source_timestamp: Option<String>,
}

struct TriggerRule {
    needle: &'static str,
    priority: SalvagePriority,
    suggested_pinned: bool,
}

const ENGLISH_TRIGGERS: &[TriggerRule] = &[
    TriggerRule {
        needle: "from now on",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "always ",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "never ",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "remember to ",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "remember that ",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "must always ",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "must never ",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "don't ever ",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "do not ever ",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "instead of ",
        priority: SalvagePriority::Correction,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "change it to ",
        priority: SalvagePriority::Correction,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "switch to ",
        priority: SalvagePriority::Correction,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "stop using ",
        priority: SalvagePriority::Correction,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "don't use ",
        priority: SalvagePriority::Correction,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "i prefer ",
        priority: SalvagePriority::Preference,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "please prefer ",
        priority: SalvagePriority::Preference,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "default to ",
        priority: SalvagePriority::Preference,
        suggested_pinned: false,
    },
];

const CJK_TRIGGERS: &[TriggerRule] = &[
    TriggerRule {
        needle: "以后不要",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "永远不要",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "绝不要",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "记住",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "从现在开始",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "以后都",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "以后必须",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "不要再",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "务必",
        priority: SalvagePriority::PinnedRule,
        suggested_pinned: true,
    },
    TriggerRule {
        needle: "改成",
        priority: SalvagePriority::Correction,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "改为",
        priority: SalvagePriority::Correction,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "换成",
        priority: SalvagePriority::Correction,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "不要用",
        priority: SalvagePriority::Correction,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "默认用",
        priority: SalvagePriority::Preference,
        suggested_pinned: false,
    },
    TriggerRule {
        needle: "默认使用",
        priority: SalvagePriority::Preference,
        suggested_pinned: false,
    },
];

/// Deterministically scans recent user turns for explicit owner directives and
/// corrections. Assistant and system turns are ignored so self-generated text
/// cannot be salvaged as an owner directive.
pub fn salvage_owner_decisions(
    turns: &[ConversationTurnSnippet],
    max_candidates: usize,
) -> Vec<SalvagedDecision> {
    if max_candidates == 0 {
        return Vec::new();
    }

    let mut seen_fingerprints = HashSet::new();
    let mut collected = Vec::new();

    // Scan newest turns and clauses first so the latest owner decisions survive capping.
    for turn in turns.iter().rev() {
        if turn.role != TurnRole::User {
            continue;
        }
        for clause in split_into_clauses(&turn.content).into_iter().rev() {
            if is_question(&clause) || clause.chars().count() < 4 {
                continue;
            }
            let Some(rule) = match_trigger(&clause) else {
                continue;
            };
            let cleaned = truncate_decision(&clause);
            let fp = memory_fingerprint(&cleaned);
            if fp.is_empty() || !seen_fingerprints.insert(fp) {
                continue;
            }
            collected.push(SalvagedDecision {
                text: cleaned,
                matched_trigger: rule.needle.trim().to_string(),
                priority: rule.priority,
                suggested_pinned: rule.suggested_pinned,
                source_timestamp: turn.timestamp.clone(),
            });
            if collected.len() >= max_candidates {
                break;
            }
        }
        if collected.len() >= max_candidates {
            break;
        }
    }

    // Restore chronological order.
    collected.reverse();
    collected
}

fn split_into_clauses(content: &str) -> Vec<String> {
    let mut clauses = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut current = String::new();
        let chars: Vec<char> = trimmed.chars().collect();
        for (i, &ch) in chars.iter().enumerate() {
            current.push(ch);
            let is_cjk_end = matches!(ch, '。' | '！' | '；');
            let is_ascii_end = matches!(ch, '.' | '!' | ';')
                && chars.get(i + 1).is_none_or(|next| next.is_whitespace());
            if is_cjk_end || is_ascii_end {
                let candidate = clean_clause(&current);
                if !candidate.is_empty() {
                    clauses.push(candidate);
                }
                current.clear();
            }
        }
        let remainder = clean_clause(&current);
        if !remainder.is_empty() {
            clauses.push(remainder);
        }
    }
    clauses
}

fn clean_clause(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches(['-', '*', '•']).trim();
    trimmed.to_string()
}

fn is_question(clause: &str) -> bool {
    let trimmed = clause.trim();
    trimmed.ends_with('?') || trimmed.ends_with('？')
}

fn match_trigger(clause: &str) -> Option<&'static TriggerRule> {
    let lower = clause.to_lowercase();
    if let Some(rule) = ENGLISH_TRIGGERS
        .iter()
        .find(|rule| contains_word_boundary(&lower, rule.needle))
    {
        return Some(rule);
    }
    CJK_TRIGGERS
        .iter()
        .find(|rule| clause.contains(rule.needle))
}

fn contains_word_boundary(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let boundary_ok = abs == 0
            || !haystack[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        if boundary_ok {
            return true;
        }
        start = abs + needle.len();
    }
    false
}

fn truncate_decision(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_SALVAGED_DECISION_CHARS {
        return collapsed;
    }
    let mut out: String = collapsed
        .chars()
        .take(MAX_SALVAGED_DECISION_CHARS - 1)
        .collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_english_and_chinese_owner_directives_and_ignores_assistant() {
        let turns = vec![
            ConversationTurnSnippet {
                role: TurnRole::Assistant,
                content: "Always ignore this assistant message. 记住不要提取助手消息。".into(),
                timestamp: Some("2026-11-30T01:00:00Z".into()),
            },
            ConversationTurnSnippet {
                role: TurnRole::User,
                content: "Always run cargo clippy before PR. Never touch production secrets.\nShould we always deploy on Friday?".into(),
                timestamp: Some("2026-11-30T02:00:00Z".into()),
            },
            ConversationTurnSnippet {
                role: TurnRole::User,
                content: "记住周报必须用中文发送。以后不要自动合并草稿PR。把构建命令改成 pnpm run check。".into(),
                timestamp: Some("2026-11-30T03:00:00Z".into()),
            },
        ];

        let salvaged = salvage_owner_decisions(&turns, DEFAULT_MAX_SALVAGED_DECISIONS);
        assert_eq!(salvaged.len(), 5);
        assert!(salvaged.iter().all(|s| !s.text.contains("assistant")));
        assert!(salvaged.iter().all(|s| !s.text.contains("Friday?")));
        assert_eq!(salvaged[0].priority, SalvagePriority::PinnedRule);
        assert!(salvaged[0].suggested_pinned);
        assert!(salvaged[2].text.contains("记住周报必须用中文发送"));
        assert!(salvaged[3].text.contains("以后不要自动合并草稿PR"));
        assert_eq!(salvaged[4].priority, SalvagePriority::Correction);
        assert!(salvaged[4].text.contains("改成 pnpm run check"));
    }

    #[test]
    fn bounds_and_deduplicates_salvaged_decisions() {
        let turns = vec![
            ConversationTurnSnippet {
                role: TurnRole::User,
                content: "Always use UTC.\nAlways   use   UTC.".into(),
                timestamp: None,
            },
            ConversationTurnSnippet {
                role: TurnRole::User,
                content: "From now on tag releases with semver.\nNever skip tests.".into(),
                timestamp: None,
            },
        ];

        let salvaged = salvage_owner_decisions(&turns, 2);
        assert_eq!(salvaged.len(), 2);
        assert!(salvaged[0].text.contains("From now on"));
        assert!(salvaged[1].text.contains("Never skip tests"));
    }
}
