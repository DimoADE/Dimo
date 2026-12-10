//! Tool-free `MemoryTidyUpRunner` and deterministic Host Commit Guard (ADR-0096).
//!
//! Inference runs strictly tool-free (`ToolFreeMemoryTidyModel`: text in ->
//! structured proposal out). Before any file write, Rust Host enforces:
//! 1. Stale Hash Guard (`sha256(MEMORY.md) == pre_hash`)
//! 2. Undated Rule Protection (zero undated pinned rules may be dropped)
//! 3. Loss Cap (`loss_ratio <= MEMORY_TIDY_MAX_LOSS_RATIO = 0.25`)
//! 4. 14-Day Re-Add Guard (newly proposed additions matching active fingerprints are stripped)
//! 5. Pre-run atomic Undo Snapshot (`memory/undo/<run-id>.json`, retaining latest 30)

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use api_types::bot_v2::{
    MemoryReaddGuardEntry, MemoryTidyDiffSummary, MemoryTidyRunRecord, MemoryTidyRunStatus,
};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use db::models::bot_v2::{CompleteMemoryTidyRunRow, MemoryTidyRunDb, NewMemoryTidyRunRow};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

use super::{
    MEMORY_HARD_LINE_CAP, MEMORY_SOFT_LINE_CAP, MEMORY_TIDY_MAX_LOSS_RATIO,
    MemoryTidyTriggerRequest, UNDO_SNAPSHOT_RETENTION,
    readd_guard::{ReaddGuard, memory_fingerprint},
    salvage::{
        ConversationTurnSnippet, DEFAULT_MAX_SALVAGED_DECISIONS, SalvagedDecision,
        salvage_owner_decisions,
    },
    store::{
        BotMemoryStore, MemoryEntry, atomic_write_str, fence_memory_for_prompt,
        parse_memory_markdown, sha256_hex, validate_safe_id, validate_safe_slug,
    },
};
use crate::{
    error::{BotError, BotResult},
    home::MEMORY_UNDO_DIR,
};

const MAX_RECENT_JOURNAL_LINES: usize = 50;

/// Pure text/JSON input passed to a strictly tool-free memory tidy-up model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TidyPromptInput {
    pub bot_id: String,
    pub fenced_memory_markdown: String,
    pub raw_memory_markdown: String,
    pub fenced_soul_markdown: String,
    #[serde(default)]
    pub recent_journal_entries: Vec<String>,
    #[serde(default)]
    pub salvaged_decisions: Vec<SalvagedDecision>,
    pub soft_line_cap: usize,
    pub hard_line_cap: usize,
    #[serde(default)]
    pub model_override: Option<String>,
}

/// Proposed L2 topic file update emitted by `ToolFreeMemoryTidyModel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicWriteProposal {
    pub slug: String,
    pub content: String,
}

/// Entry archived during memory consolidation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedMemoryProposal {
    pub text: String,
    pub reason: String,
}

/// Strictly structured JSON proposal returned by `ToolFreeMemoryTidyModel`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TidyProposal {
    pub proposed_memory_markdown: String,
    #[serde(default)]
    pub topic_updates: Vec<TopicWriteProposal>,
    #[serde(default)]
    pub archived_entries: Vec<ArchivedMemoryProposal>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// Strictly tool-free inference contract for `builtin:memory-tidy-up`.
///
/// Implementations MUST NOT expose tool definitions or execute filesystem/shell
/// mutations; they only transform `TidyPromptInput` into a structured `TidyProposal`.
#[async_trait]
pub trait ToolFreeMemoryTidyModel: Send + Sync {
    async fn propose_tidy(&self, input: TidyPromptInput) -> BotResult<TidyProposal>;
}

/// Deterministic no-op model preserving `MEMORY.md` verbatim. Useful as a safe
/// default when tests explicitly verify no-op preservation.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopMemoryTidyModel;

#[async_trait]
impl ToolFreeMemoryTidyModel for NoopMemoryTidyModel {
    async fn propose_tidy(&self, input: TidyPromptInput) -> BotResult<TidyProposal> {
        Ok(TidyProposal {
            proposed_memory_markdown: input.raw_memory_markdown,
            topic_updates: Vec::new(),
            archived_entries: Vec::new(),
            notes: vec!["no-op tidy model: memory preserved unchanged".into()],
        })
    }
}

/// Default age threshold (in days) after which dated `[YYYY-MM-DD]` facts are eligible
/// for deterministic consolidation into `memory/archive.md`.
pub const DEFAULT_STALE_FACT_DAYS: i64 = 30;

/// Deterministic, tool-free, zero-external-API memory consolidation engine.
///
/// Behavior:
/// - Preserves ALL undated pinned rules verbatim.
/// - Deduplicates exact/normalized duplicate dated facts (keeping the newest date,
///   or dropping dated facts already pinned as undated rules).
/// - Archives stale dated facts `[YYYY-MM-DD]` older than `stale_after_days` into
///   `archived_entries` while strictly obeying `MEMORY_TIDY_MAX_LOSS_RATIO` (`<= 0.25`).
/// - Appends non-duplicate salvaged owner decisions (bounded by `hard_line_cap`),
///   which the Host Commit Guard subsequently filters against the 14-day `ReaddGuard`.
#[derive(Debug, Clone)]
pub struct RuleBasedMemoryTidyModel {
    pub stale_after_days: i64,
    pub now_override: Option<DateTime<Utc>>,
}

impl Default for RuleBasedMemoryTidyModel {
    fn default() -> Self {
        Self::new()
    }
}

impl RuleBasedMemoryTidyModel {
    pub fn new() -> Self {
        Self {
            stale_after_days: DEFAULT_STALE_FACT_DAYS,
            now_override: None,
        }
    }

    pub fn with_stale_after_days(mut self, days: i64) -> Self {
        self.stale_after_days = days.max(1);
        self
    }

    pub fn with_clock(mut self, now: DateTime<Utc>) -> Self {
        self.now_override = Some(now);
        self
    }
}

#[async_trait]
impl ToolFreeMemoryTidyModel for RuleBasedMemoryTidyModel {
    async fn propose_tidy(&self, input: TidyPromptInput) -> BotResult<TidyProposal> {
        use super::store::MemoryEntryKind;

        let now = self.now_override.unwrap_or_else(Utc::now);
        let cutoff_date = (now - chrono::Duration::days(self.stale_after_days.max(1))).date_naive();
        let doc = parse_memory_markdown(&input.raw_memory_markdown);
        let total_entries = doc.entries.len();

        // Count how many original entries share each normalized fingerprint so we can
        // compute exact loss_ratio impact before archiving any fingerprint.
        let mut orig_fp_counts: HashMap<String, usize> = HashMap::new();
        let mut undated_fps: HashSet<String> = HashSet::new();
        for entry in &doc.entries {
            let fp = memory_fingerprint(&entry.text);
            *orig_fp_counts.entry(fp.clone()).or_insert(0) += 1;
            if entry.kind == MemoryEntryKind::UndatedRule {
                undated_fps.insert(fp);
            }
        }

        // 1. Deduplicate DatedFact entries by normalized fingerprint.
        //    - If an UndatedRule already pins the same fingerprint, drop the redundant DatedFact.
        //    - Otherwise keep the newest dated fact (breaking ties by keeping the latest line).
        let mut best_dated_by_fp: HashMap<String, (Option<chrono::NaiveDate>, usize)> =
            HashMap::new();
        let mut lines_to_remove: HashSet<usize> = HashSet::new();
        let mut deduped_count = 0usize;

        for entry in &doc.entries {
            if entry.kind != MemoryEntryKind::DatedFact {
                continue;
            }
            let fp = memory_fingerprint(&entry.text);
            if undated_fps.contains(&fp) {
                lines_to_remove.insert(entry.line_number);
                deduped_count += 1;
                continue;
            }
            let parsed_date = entry
                .date
                .as_deref()
                .and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
            match best_dated_by_fp.get(&fp).copied() {
                None => {
                    best_dated_by_fp.insert(fp, (parsed_date, entry.line_number));
                }
                Some((prev_date, prev_line)) => {
                    let is_newer = match (parsed_date, prev_date) {
                        (Some(curr), Some(prev)) => curr >= prev,
                        (Some(_), None) => true,
                        (None, Some(_)) => false,
                        (None, None) => true,
                    };
                    if is_newer {
                        lines_to_remove.insert(prev_line);
                        best_dated_by_fp.insert(fp, (parsed_date, entry.line_number));
                    } else {
                        lines_to_remove.insert(entry.line_number);
                    }
                    deduped_count += 1;
                }
            }
        }

        // 2. Identify stale DatedFact candidates (older than `stale_after_days`), oldest first,
        //    and archive within `MEMORY_TIDY_MAX_LOSS_RATIO` (<= 0.25).
        let mut stale_candidates: Vec<(chrono::NaiveDate, usize, String, String, String)> =
            Vec::new();
        for entry in &doc.entries {
            if entry.kind != MemoryEntryKind::DatedFact
                || lines_to_remove.contains(&entry.line_number)
            {
                continue;
            }
            let Some(date_str) = entry.date.as_deref() else {
                continue;
            };
            let Ok(parsed_date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else {
                continue;
            };
            if parsed_date < cutoff_date {
                let fp = memory_fingerprint(&entry.text);
                stale_candidates.push((
                    parsed_date,
                    entry.line_number,
                    fp,
                    entry.text.clone(),
                    date_str.to_string(),
                ));
            }
        }
        stale_candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        let mut archived_entries = Vec::new();
        let mut removed_orig_entry_count = 0usize;
        if total_entries > 0 {
            for (_date, line_number, fp, text, date_str) in stale_candidates {
                let fp_weight = orig_fp_counts.get(&fp).copied().unwrap_or(1);
                let next_removed = removed_orig_entry_count + fp_weight;
                if (next_removed as f64) / (total_entries as f64) <= MEMORY_TIDY_MAX_LOSS_RATIO {
                    lines_to_remove.insert(line_number);
                    removed_orig_entry_count = next_removed;
                    archived_entries.push(ArchivedMemoryProposal {
                        text,
                        reason: format!(
                            "stale dated fact older than {} days ({date_str})",
                            self.stale_after_days
                        ),
                    });
                }
            }
        }

        let mut proposed_markdown = if lines_to_remove.is_empty() {
            input.raw_memory_markdown.clone()
        } else {
            strip_lines(&input.raw_memory_markdown, &lines_to_remove)
        };

        // 3. Append non-duplicate salvaged owner decisions if room remains under hard_line_cap.
        let mut kept_fps: HashSet<String> = parse_memory_markdown(&proposed_markdown)
            .entries
            .into_iter()
            .map(|e| memory_fingerprint(&e.text))
            .collect();
        let today = now.format("%Y-%m-%d").to_string();
        let mut added_salvaged = 0usize;
        let mut current_line_count = proposed_markdown.lines().count();
        for decision in &input.salvaged_decisions {
            let trimmed = decision.text.trim();
            if trimmed.is_empty() || current_line_count >= input.hard_line_cap {
                continue;
            }
            let fp = memory_fingerprint(trimmed);
            if kept_fps.insert(fp) {
                if !proposed_markdown.is_empty() && !proposed_markdown.ends_with('\n') {
                    proposed_markdown.push('\n');
                }
                proposed_markdown.push_str(&format!("- [{today}] {trimmed}\n"));
                current_line_count += 1;
                added_salvaged += 1;
            }
        }

        let mut notes = Vec::new();
        if deduped_count > 0 {
            notes.push(format!("deduplicated {deduped_count} duplicate fact(s)"));
        }
        if !archived_entries.is_empty() {
            notes.push(format!(
                "archived {} stale dated fact(s) older than {} days",
                archived_entries.len(),
                self.stale_after_days
            ));
        }
        if added_salvaged > 0 {
            notes.push(format!(
                "salvaged {added_salvaged} owner decision(s) from recent turns"
            ));
        }
        if notes.is_empty() {
            notes.push("rule-based tidy: no consolidation needed".into());
        }

        Ok(TidyProposal {
            proposed_memory_markdown: proposed_markdown,
            topic_updates: Vec::new(),
            archived_entries,
            notes,
        })
    }
}

/// Inputs required by the deterministic Host Commit Guard (`validate_tidy_proposal`).
#[derive(Debug, Clone)]
pub struct TidyGuardInput<'a> {
    pub pre_hash: &'a str,
    pub current_disk_memory: &'a str,
    pub pre_memory_markdown: &'a str,
    pub proposal: &'a TidyProposal,
    pub readd_guard: &'a ReaddGuard,
    pub salvaged_decisions_count: u32,
    pub now: DateTime<Utc>,
}

/// Guard-approved commit plan ready for atomic persistence.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedTidyCommit {
    pub final_memory_markdown: String,
    pub post_hash: String,
    pub loss_ratio: f64,
    pub diff_summary: MemoryTidyDiffSummary,
    pub entries_to_archive: Vec<ArchivedMemoryProposal>,
    pub topic_updates: Vec<TopicWriteProposal>,
    pub blocked_additions: Vec<String>,
}

/// Enforces all four deterministic Host Commit Guards in strict order:
/// 1. Stale Hash Guard
/// 2. Undated Rule Protection
/// 3. Loss Cap (`<= 0.25`)
/// 4. 14-Day Re-Add Guard filtering
pub fn validate_tidy_proposal(input: &TidyGuardInput<'_>) -> BotResult<ValidatedTidyCommit> {
    // 1. Stale Hash Guard: ensure MEMORY.md was not modified concurrently on disk.
    let current_disk_hash = sha256_hex(input.current_disk_memory.as_bytes());
    if current_disk_hash != input.pre_hash {
        return Err(BotError::GuardRejected {
            guard: "stale_hash".into(),
            reason: format!(
                "MEMORY.md changed on disk before commit (expected {}, found {current_disk_hash})",
                input.pre_hash
            ),
        });
    }

    let pre_doc = parse_memory_markdown(input.pre_memory_markdown);
    let proposed_doc = parse_memory_markdown(&input.proposal.proposed_memory_markdown);

    // 2. Undated Rule Protection: every undated pinned rule must remain an undated rule.
    let proposed_undated_fps: HashSet<String> = proposed_doc
        .undated_rules()
        .into_iter()
        .map(|entry| memory_fingerprint(&entry.text))
        .collect();

    let missing_undated: Vec<&str> = pre_doc
        .undated_rules()
        .into_iter()
        .filter(|rule| !proposed_undated_fps.contains(&memory_fingerprint(&rule.text)))
        .map(|rule| rule.text.as_str())
        .collect();

    if !missing_undated.is_empty() {
        return Err(BotError::GuardRejected {
            guard: "undated_rule_protection".into(),
            reason: format!(
                "undated pinned rule(s) missing from proposed MEMORY.md: {}",
                missing_undated.join("; ")
            ),
        });
    }

    // 3. Loss Cap (<= 0.25): removed/archived fraction of original entries must stay bounded.
    let original_entries = &pre_doc.entries;
    let original_by_fp: HashMap<String, &MemoryEntry> = original_entries
        .iter()
        .map(|entry| (memory_fingerprint(&entry.text), entry))
        .collect();
    let proposed_fps: HashSet<String> = proposed_doc
        .entries
        .iter()
        .map(|entry| memory_fingerprint(&entry.text))
        .collect();

    let removed_entries: Vec<&MemoryEntry> = original_entries
        .iter()
        .filter(|entry| !proposed_fps.contains(&memory_fingerprint(&entry.text)))
        .collect();

    let loss_ratio = if original_entries.is_empty() {
        0.0
    } else {
        removed_entries.len() as f64 / original_entries.len() as f64
    };

    if loss_ratio > MEMORY_TIDY_MAX_LOSS_RATIO {
        return Err(BotError::GuardRejected {
            guard: "loss_cap".into(),
            reason: format!(
                "loss_ratio {loss_ratio:.4} exceeds maximum allowed {MEMORY_TIDY_MAX_LOSS_RATIO:.2} ({}/{} entries removed)",
                removed_entries.len(),
                original_entries.len()
            ),
        });
    }

    // 4. 14-Day Re-Add Guard: strip any newly proposed additions matching active fingerprints.
    let mut blocked_line_numbers = HashSet::new();
    let mut blocked_additions = Vec::new();
    for entry in &proposed_doc.entries {
        let fp = memory_fingerprint(&entry.text);
        if original_by_fp.contains_key(&fp) {
            continue;
        }
        if input.readd_guard.is_blocked(&entry.text, input.now) {
            blocked_line_numbers.insert(entry.line_number);
            blocked_additions.push(entry.text.clone());
        }
    }

    let final_memory_markdown = if blocked_line_numbers.is_empty() {
        input.proposal.proposed_memory_markdown.clone()
    } else {
        strip_lines(
            &input.proposal.proposed_memory_markdown,
            &blocked_line_numbers,
        )
    };

    // Validate proposed topic slugs before committing anything.
    for topic in &input.proposal.topic_updates {
        validate_safe_slug(&topic.slug)?;
    }

    let final_doc = parse_memory_markdown(&final_memory_markdown);
    let post_hash = sha256_hex(final_memory_markdown.as_bytes());

    let mut added_count = 0u32;
    let mut updated_count = 0u32;
    for entry in &final_doc.entries {
        let fp = memory_fingerprint(&entry.text);
        match original_by_fp.get(&fp) {
            None => added_count = added_count.saturating_add(1),
            Some(orig) if orig.raw_line.trim() != entry.raw_line.trim() => {
                updated_count = updated_count.saturating_add(1);
            }
            Some(_) => {}
        }
    }

    // Merge explicitly proposed archives with implicitly removed original entries.
    let mut archive_seen = HashSet::new();
    let mut entries_to_archive = Vec::new();
    for item in &input.proposal.archived_entries {
        let trimmed = item.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let fp = memory_fingerprint(trimmed);
        if archive_seen.insert(fp) {
            entries_to_archive.push(ArchivedMemoryProposal {
                text: trimmed.to_string(),
                reason: if item.reason.trim().is_empty() {
                    "consolidated during memory tidy-up".into()
                } else {
                    item.reason.trim().to_string()
                },
            });
        }
    }
    for removed in &removed_entries {
        let fp = memory_fingerprint(&removed.text);
        if archive_seen.insert(fp) {
            entries_to_archive.push(ArchivedMemoryProposal {
                text: removed.text.clone(),
                reason: "consolidated during memory tidy-up".into(),
            });
        }
    }

    let mut notes = input.proposal.notes.clone();
    if !blocked_additions.is_empty() {
        notes.push(format!(
            "re-add guard filtered {} blocked addition(s)",
            blocked_additions.len()
        ));
    }

    let diff_summary = MemoryTidyDiffSummary {
        added_count,
        updated_count,
        archived_count: u32::try_from(removed_entries.len()).unwrap_or(u32::MAX),
        blocked_by_readd_guard_count: u32::try_from(blocked_additions.len()).unwrap_or(u32::MAX),
        salvaged_decisions_count: input.salvaged_decisions_count,
        line_count_before: u32::try_from(pre_doc.line_count).unwrap_or(u32::MAX),
        line_count_after: u32::try_from(final_doc.line_count).unwrap_or(u32::MAX),
        notes,
    };

    Ok(ValidatedTidyCommit {
        final_memory_markdown,
        post_hash,
        loss_ratio,
        diff_summary,
        entries_to_archive,
        topic_updates: input.proposal.topic_updates.clone(),
        blocked_additions,
    })
}

fn strip_lines(raw: &str, removed_line_numbers: &HashSet<usize>) -> String {
    let kept: Vec<&str> = raw
        .lines()
        .enumerate()
        .filter(|(idx, _)| !removed_line_numbers.contains(&(idx + 1)))
        .map(|(_, line)| line)
        .collect();
    let mut out = kept.join("\n");
    if raw.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    out
}

/// Pre-run topic snapshot captured inside `memory/undo/<run-id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopicUndoSnapshot {
    pub slug: String,
    pub previous_content: Option<String>,
}

/// Pre-run atomic undo snapshot persisted in `memory/undo/<run-id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryTidyUndoSnapshot {
    pub run_id: String,
    pub bot_id: String,
    pub created_at: String,
    pub pre_hash: String,
    pub memory_markdown: String,
    #[serde(default)]
    pub archive_markdown: Option<String>,
    #[serde(default)]
    pub topic_snapshots: Vec<TopicUndoSnapshot>,
    #[serde(default)]
    pub readd_guard_entries: Vec<MemoryReaddGuardEntry>,
}

/// Orchestrates tool-free memory tidy-up runs, deterministic commit guards,
/// undo snapshot persistence/retention, SQLite ledger recording, and rollback.
#[derive(Clone)]
pub struct MemoryTidyUpRunner {
    pool: SqlitePool,
    read_pool: SqlitePool,
    model: Arc<dyn ToolFreeMemoryTidyModel>,
}

impl MemoryTidyUpRunner {
    pub fn new(pool: SqlitePool, model: Arc<dyn ToolFreeMemoryTidyModel>) -> Self {
        Self {
            read_pool: pool.clone(),
            pool,
            model,
        }
    }

    pub fn with_read_pool(mut self, read_pool: SqlitePool) -> Self {
        self.read_pool = read_pool;
        self
    }

    pub fn read_pool(&self) -> &SqlitePool {
        &self.read_pool
    }

    pub async fn run(
        &self,
        bot_id: &str,
        home_dir: &Path,
        request: &MemoryTidyTriggerRequest,
        recent_turns: &[ConversationTurnSnippet],
        now: DateTime<Utc>,
    ) -> BotResult<MemoryTidyRunRecord> {
        let store = BotMemoryStore::new(home_dir);
        let pre_memory = store.read_memory()?;
        let pre_hash = sha256_hex(pre_memory.as_bytes());
        let soul = store.read_soul()?;
        let recent_journal_entries = store.read_recent_journal_entries(MAX_RECENT_JOURNAL_LINES)?;
        let salvaged_decisions =
            salvage_owner_decisions(recent_turns, DEFAULT_MAX_SALVAGED_DECISIONS);
        let salvaged_count = u32::try_from(salvaged_decisions.len()).unwrap_or(u32::MAX);

        let prompt_input = TidyPromptInput {
            bot_id: bot_id.to_string(),
            fenced_memory_markdown: fence_memory_for_prompt(&pre_memory),
            raw_memory_markdown: pre_memory.clone(),
            fenced_soul_markdown: fence_memory_for_prompt(&soul),
            recent_journal_entries,
            salvaged_decisions,
            soft_line_cap: MEMORY_SOFT_LINE_CAP,
            hard_line_cap: MEMORY_HARD_LINE_CAP,
            model_override: request.model_override.clone(),
        };

        let run_id = format!("tidy-{}", Uuid::new_v4());
        let undo_rel_path = format!("{MEMORY_UNDO_DIR}/{run_id}.json");

        if !request.dry_run {
            MemoryTidyRunDb::insert(
                &self.pool,
                NewMemoryTidyRunRow {
                    id: run_id.clone(),
                    bot_id: bot_id.to_string(),
                    pre_hash: pre_hash.clone(),
                    undo_snapshot_path: Some(undo_rel_path.clone()),
                },
            )
            .await?;
        }

        let outcome: BotResult<MemoryTidyRunRecord> = async {
            let proposal = self.model.propose_tidy(prompt_input).await?;

            // Re-read current disk MEMORY.md right before validation for the Stale Hash Guard.
            let current_disk_memory = store.read_memory()?;
            let mut readd_guard = ReaddGuard::load_from_home(home_dir, now)?;

            let guard_input = TidyGuardInput {
                pre_hash: &pre_hash,
                current_disk_memory: &current_disk_memory,
                pre_memory_markdown: &pre_memory,
                proposal: &proposal,
                readd_guard: &readd_guard,
                salvaged_decisions_count: salvaged_count,
                now,
            };

            let validated = validate_tidy_proposal(&guard_input)?;

            if request.dry_run {
                let now_str = now.to_rfc3339_opts(SecondsFormat::Millis, true);
                return Ok(MemoryTidyRunRecord {
                    id: format!("dry-run-{run_id}"),
                    bot_id: bot_id.to_string(),
                    status: MemoryTidyRunStatus::Committed,
                    pre_hash: pre_hash.clone(),
                    post_hash: Some(validated.post_hash),
                    loss_ratio: Some(validated.loss_ratio),
                    diff_summary: Some(validated.diff_summary),
                    undo_snapshot_path: None,
                    error_message: None,
                    created_at: now_str.clone(),
                    finished_at: Some(now_str),
                });
            }

            // Persist pre-run undo snapshot atomically before mutating any memory files.
            let archive_path = store.archive_path();
            let previous_archive = if archive_path.exists() {
                Some(fs::read_to_string(&archive_path)?)
            } else {
                None
            };

            let mut topic_snapshots = Vec::with_capacity(validated.topic_updates.len());
            for topic in &validated.topic_updates {
                topic_snapshots.push(TopicUndoSnapshot {
                    slug: topic.slug.clone(),
                    previous_content: store.read_topic(&topic.slug)?,
                });
            }

            let undo_snapshot = MemoryTidyUndoSnapshot {
                run_id: run_id.clone(),
                bot_id: bot_id.to_string(),
                created_at: now.to_rfc3339_opts(SecondsFormat::Millis, true),
                pre_hash: pre_hash.clone(),
                memory_markdown: pre_memory,
                archive_markdown: previous_archive,
                topic_snapshots,
                readd_guard_entries: readd_guard.entries().to_vec(),
            };
            persist_undo_snapshot(home_dir, &undo_snapshot)?;
            prune_undo_snapshots(home_dir, UNDO_SNAPSHOT_RETENTION)?;

            // Commit validated changes atomically.
            store.write_memory(&validated.final_memory_markdown)?;
            for topic in &validated.topic_updates {
                store.write_topic(&topic.slug, &topic.content)?;
            }
            for archived in &validated.entries_to_archive {
                store.append_archive(&archived.text, &archived.reason, now)?;
                readd_guard.record_removed(&archived.text, archived.reason.clone(), now);
            }
            if !validated.entries_to_archive.is_empty() {
                readd_guard.save_to_home(home_dir)?;
            }

            let committed = MemoryTidyRunDb::complete(
                &self.pool,
                &run_id,
                CompleteMemoryTidyRunRow {
                    status: MemoryTidyRunStatus::Committed,
                    post_hash: Some(validated.post_hash),
                    loss_ratio: Some(validated.loss_ratio),
                    diff_summary: Some(validated.diff_summary),
                    error_message: None,
                },
            )
            .await?;

            Ok(committed)
        }
        .await;

        match outcome {
            Ok(record) => Ok(record),
            Err(err) => {
                if !request.dry_run {
                    let status = match &err {
                        BotError::GuardRejected { .. } => MemoryTidyRunStatus::Rejected,
                        _ => MemoryTidyRunStatus::Failed,
                    };
                    let _ = MemoryTidyRunDb::complete(
                        &self.pool,
                        &run_id,
                        CompleteMemoryTidyRunRow {
                            status,
                            post_hash: None,
                            loss_ratio: None,
                            diff_summary: None,
                            error_message: Some(err.to_string()),
                        },
                    )
                    .await;
                }
                Err(err)
            }
        }
    }

    /// Atomically restores the pre-run `MEMORY.md` snapshot (plus archive/topics/readd-guard)
    /// and marks the `memory_tidy_runs` row as `undone`.
    pub async fn undo_run(
        &self,
        bot_id: &str,
        home_dir: &Path,
        run_id: &str,
    ) -> BotResult<MemoryTidyRunRecord> {
        let run_id = validate_safe_id(run_id)?;
        let run = MemoryTidyRunDb::get_by_id(&self.read_pool, run_id)
            .await?
            .filter(|record| record.bot_id == bot_id)
            .ok_or_else(|| BotError::NotFound(format!("memory_tidy_run `{run_id}`")))?;

        if run.status != MemoryTidyRunStatus::Committed {
            return Err(BotError::InvalidInput(format!(
                "cannot undo memory_tidy_run `{run_id}` with status `{}`",
                run.status.as_str()
            )));
        }

        let snapshot_path =
            resolve_undo_snapshot_path(home_dir, run.undo_snapshot_path.as_deref(), run_id)?;
        if !snapshot_path.exists() {
            return Err(BotError::NotFound(format!(
                "undo snapshot for run `{run_id}` at {}",
                snapshot_path.display()
            )));
        }

        let raw_snapshot = fs::read_to_string(&snapshot_path)?;
        let snapshot: MemoryTidyUndoSnapshot = serde_json::from_str(&raw_snapshot)?;
        if snapshot.bot_id != bot_id || snapshot.run_id != run_id {
            return Err(BotError::InvalidInput(format!(
                "undo snapshot metadata mismatch for run `{run_id}`"
            )));
        }

        let snapshot_hash = sha256_hex(snapshot.memory_markdown.as_bytes());
        if snapshot_hash != snapshot.pre_hash {
            return Err(BotError::GuardRejected {
                guard: "undo_integrity".into(),
                reason: format!(
                    "undo snapshot hash mismatch (expected {}, found {snapshot_hash})",
                    snapshot.pre_hash
                ),
            });
        }

        let store = BotMemoryStore::new(home_dir);
        store.write_memory(&snapshot.memory_markdown)?;

        let archive_path = store.archive_path();
        match &snapshot.archive_markdown {
            Some(previous_archive) => atomic_write_str(&archive_path, previous_archive)?,
            None if archive_path.exists() => {
                fs::remove_file(&archive_path)?;
            }
            None => {}
        }

        for topic in &snapshot.topic_snapshots {
            let topic_path = store.topic_path(&topic.slug)?;
            match &topic.previous_content {
                Some(content) => {
                    store.write_topic(&topic.slug, content)?;
                }
                None if topic_path.exists() => {
                    fs::remove_file(&topic_path)?;
                }
                None => {}
            }
        }

        ReaddGuard::new(snapshot.readd_guard_entries).save_to_home(home_dir)?;

        let undone = MemoryTidyRunDb::mark_undone(&self.pool, run_id).await?;
        Ok(undone)
    }
}

fn persist_undo_snapshot(home_dir: &Path, snapshot: &MemoryTidyUndoSnapshot) -> BotResult<PathBuf> {
    let run_id = validate_safe_id(&snapshot.run_id)?;
    let path = home_dir
        .join(MEMORY_UNDO_DIR)
        .join(format!("{run_id}.json"));
    let serialized = serde_json::to_string_pretty(snapshot)?;
    atomic_write_str(&path, &format!("{serialized}\n"))?;
    Ok(path)
}

fn resolve_undo_snapshot_path(
    home_dir: &Path,
    stored_rel_path: Option<&str>,
    run_id: &str,
) -> BotResult<PathBuf> {
    let safe_run_id = validate_safe_id(run_id)?;
    let rel_owned = match stored_rel_path {
        Some(rel) => {
            if rel.contains('\\') {
                return Err(BotError::PathTraversal(format!(
                    "unsafe undo snapshot path `{rel}`"
                )));
            }
            rel.to_string()
        }
        None => format!("{MEMORY_UNDO_DIR}/{safe_run_id}.json"),
    };

    let normalized_posix = crate::home::normalize_relative_posix(&rel_owned)?;
    let expected_prefix = format!("{MEMORY_UNDO_DIR}/");
    let Some(file_segment) = normalized_posix.strip_prefix(&expected_prefix) else {
        return Err(BotError::PathTraversal(format!(
            "undo snapshot path `{rel_owned}` must reside inside `{MEMORY_UNDO_DIR}/`"
        )));
    };
    if file_segment.is_empty() || file_segment.contains('/') || !file_segment.ends_with(".json") {
        return Err(BotError::PathTraversal(format!(
            "undo snapshot path `{rel_owned}` must be a direct `.json` file inside `{MEMORY_UNDO_DIR}/`"
        )));
    }

    let undo_dir = crate::home::resolve_safe_dir(home_dir, Some(MEMORY_UNDO_DIR))?;
    let resolved = crate::home::resolve_safe_path(home_dir, &normalized_posix)?;
    if resolved.parent() != Some(undo_dir.as_path()) || !resolved.starts_with(&undo_dir) {
        return Err(BotError::PathTraversal(format!(
            "undo snapshot path `{rel_owned}` escapes `{MEMORY_UNDO_DIR}/`"
        )));
    }
    Ok(resolved)
}

/// Retains at most `retention` most recent snapshots in `memory/undo/*.json`.
pub fn prune_undo_snapshots(home_dir: &Path, retention: usize) -> BotResult<usize> {
    let undo_dir = home_dir.join(MEMORY_UNDO_DIR);
    if !undo_dir.exists() {
        return Ok(0);
    }

    let mut entries: Vec<(String, String, PathBuf)> = Vec::new();
    for entry in fs::read_dir(&undo_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".json") {
            continue;
        }
        let created_at = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<MemoryTidyUndoSnapshot>(&raw).ok())
            .map(|snap| snap.created_at)
            .unwrap_or_default();
        entries.push((created_at, name.to_string(), path));
    }

    if entries.len() <= retention {
        return Ok(0);
    }

    // Sort oldest first so we delete the prefix beyond retention.
    entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let to_remove = entries.len() - retention;
    for (_, _, path) in entries.into_iter().take(to_remove) {
        let _ = fs::remove_file(path);
    }
    Ok(to_remove)
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use api_types::bot_v2::BotStatus;
    use chrono::TimeZone;
    use db::models::bot_v2::{BotDb, NewBotRow, ensure_bot_v2_schema};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use tempfile::TempDir;

    use super::*;
    use crate::memory::salvage::TurnRole;

    struct StaticProposalModel {
        proposal: TidyProposal,
    }

    #[async_trait]
    impl ToolFreeMemoryTidyModel for StaticProposalModel {
        async fn propose_tidy(&self, _input: TidyPromptInput) -> BotResult<TidyProposal> {
            Ok(self.proposal.clone())
        }
    }

    struct MutatingDiskModel {
        memory_path: PathBuf,
        proposal: TidyProposal,
    }

    #[async_trait]
    impl ToolFreeMemoryTidyModel for MutatingDiskModel {
        async fn propose_tidy(&self, _input: TidyPromptInput) -> BotResult<TidyProposal> {
            // Simulate concurrent external edit to MEMORY.md while model is running.
            fs::write(
                &self.memory_path,
                "# Memory\n- Always verify PRs\n- [2026-11-30] External concurrent edit\n",
            )?;
            Ok(self.proposal.clone())
        }
    }

    async fn setup_test_bot() -> (SqlitePool, TempDir, String) {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .unwrap()
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        ensure_bot_v2_schema(&pool).await.unwrap();

        let tmp = TempDir::new().unwrap();
        let bot_id = "bot-tidy-1".to_string();
        BotDb::insert(
            &pool,
            NewBotRow {
                id: bot_id.clone(),
                slug: "tidy-bot".into(),
                name: "Tidy Bot".into(),
                home_path: tmp.path().to_string_lossy().into_owned(),
                default_agent_id: None,
                default_model: None,
                avatar_json: None,
                is_supervisor: false,
                status: BotStatus::Active,
            },
        )
        .await
        .unwrap();
        (pool, tmp, bot_id)
    }

    #[test]
    fn guard_rejects_missing_undated_pinned_rule() {
        let pre = "# Memory\n- Always run tests\n- [2026-11-01] Fact A\n- [2026-11-02] Fact B\n- [2026-11-03] Fact C\n";
        let proposed =
            "# Memory\n- [2026-11-01] Fact A\n- [2026-11-02] Fact B\n- [2026-11-03] Fact C\n";
        let pre_hash = sha256_hex(pre.as_bytes());
        let now = Utc::now();
        let guard = ReaddGuard::default();
        let proposal = TidyProposal {
            proposed_memory_markdown: proposed.into(),
            ..Default::default()
        };

        let err = validate_tidy_proposal(&TidyGuardInput {
            pre_hash: &pre_hash,
            current_disk_memory: pre,
            pre_memory_markdown: pre,
            proposal: &proposal,
            readd_guard: &guard,
            salvaged_decisions_count: 0,
            now,
        })
        .expect_err("must reject deleted undated pinned rule");

        assert!(matches!(
            err,
            BotError::GuardRejected { ref guard, .. } if guard == "undated_rule_protection"
        ));
    }

    #[test]
    fn guard_rejects_loss_ratio_over_25_percent() {
        let pre = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-03] Fact 3
";
        // Removing 2 of 4 entries = 50% > 25%.
        let proposed = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
";
        let pre_hash = sha256_hex(pre.as_bytes());
        let now = Utc::now();
        let guard = ReaddGuard::default();
        let proposal = TidyProposal {
            proposed_memory_markdown: proposed.into(),
            ..Default::default()
        };

        let err = validate_tidy_proposal(&TidyGuardInput {
            pre_hash: &pre_hash,
            current_disk_memory: pre,
            pre_memory_markdown: pre,
            proposal: &proposal,
            readd_guard: &guard,
            salvaged_decisions_count: 0,
            now,
        })
        .expect_err("must reject loss_ratio > 0.25");

        assert!(matches!(
            err,
            BotError::GuardRejected { ref guard, .. } if guard == "loss_cap"
        ));
    }

    #[test]
    fn guard_filters_readd_blocked_additions_while_accepting_valid_changes() {
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 3, 0, 0).unwrap();
        let pre = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-03] Fact 3
";
        let mut readd_guard = ReaddGuard::default();
        readd_guard.record_removed("Blocked old fact", "removed by owner", now);

        // Removes 1 of 4 entries (loss_ratio = 0.25 <= 0.25), tries to re-add blocked fact, adds fresh fact.
        let proposed = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-30] Blocked old fact
- [2026-11-30] Brand new fact
";
        let pre_hash = sha256_hex(pre.as_bytes());
        let proposal = TidyProposal {
            proposed_memory_markdown: proposed.into(),
            ..Default::default()
        };

        let commit = validate_tidy_proposal(&TidyGuardInput {
            pre_hash: &pre_hash,
            current_disk_memory: pre,
            pre_memory_markdown: pre,
            proposal: &proposal,
            readd_guard: &readd_guard,
            salvaged_decisions_count: 1,
            now,
        })
        .expect("guard should pass with blocked addition filtered");

        assert!((commit.loss_ratio - 0.25).abs() < f64::EPSILON);
        assert_eq!(commit.diff_summary.blocked_by_readd_guard_count, 1);
        assert_eq!(commit.diff_summary.added_count, 1);
        assert_eq!(commit.diff_summary.archived_count, 1);
        assert!(!commit.final_memory_markdown.contains("Blocked old fact"));
        assert!(commit.final_memory_markdown.contains("Brand new fact"));
    }

    #[tokio::test]
    async fn runner_rejects_stale_hash_drift_and_records_rejected_run() {
        let (pool, tmp, bot_id) = setup_test_bot().await;
        let store = BotMemoryStore::new(tmp.path());
        store
            .write_memory("# Memory\n- Always verify PRs\n- [2026-11-01] Fact 1\n")
            .unwrap();

        let model = Arc::new(MutatingDiskModel {
            memory_path: store.memory_path(),
            proposal: TidyProposal {
                proposed_memory_markdown: "# Memory\n- Always verify PRs\n- [2026-11-01] Fact 1\n"
                    .into(),
                ..Default::default()
            },
        });
        let runner = MemoryTidyUpRunner::new(pool.clone(), model);
        let req = MemoryTidyTriggerRequest {
            bot_id: bot_id.clone(),
            dry_run: false,
            model_override: None,
        };

        let err = runner
            .run(&bot_id, tmp.path(), &req, &[], Utc::now())
            .await
            .expect_err("stale hash drift must be rejected");
        assert!(matches!(
            err,
            BotError::GuardRejected { ref guard, .. } if guard == "stale_hash"
        ));

        let history = MemoryTidyRunDb::list_by_bot(&pool, &bot_id, 10)
            .await
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, MemoryTidyRunStatus::Rejected);
    }

    #[tokio::test]
    async fn runner_commits_writes_undo_snapshot_and_undoes_cleanly() {
        let (pool, tmp, bot_id) = setup_test_bot().await;
        let store = BotMemoryStore::new(tmp.path());
        let initial_memory = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-03] Stale fact to archive
";
        store.write_memory(initial_memory).unwrap();

        let updated_memory = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-30] Always use cargo clippy
";
        let model = Arc::new(StaticProposalModel {
            proposal: TidyProposal {
                proposed_memory_markdown: updated_memory.into(),
                topic_updates: vec![TopicWriteProposal {
                    slug: "ci".into(),
                    content: "# CI\n- Run clippy with -D warnings\n".into(),
                }],
                archived_entries: vec![ArchivedMemoryProposal {
                    text: "Stale fact to archive".into(),
                    reason: "superseded".into(),
                }],
                notes: vec!["archived 1 stale fact".into()],
            },
        });

        let runner = MemoryTidyUpRunner::new(pool.clone(), model);
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 3, 0, 0).unwrap();
        let turns = vec![ConversationTurnSnippet {
            role: TurnRole::User,
            content: "Always use cargo clippy before committing.".into(),
            timestamp: Some("2026-11-29T20:00:00Z".into()),
        }];
        let req = MemoryTidyTriggerRequest {
            bot_id: bot_id.clone(),
            dry_run: false,
            model_override: None,
        };

        let run = runner
            .run(&bot_id, tmp.path(), &req, &turns, now)
            .await
            .expect("commit tidy run");
        assert_eq!(run.status, MemoryTidyRunStatus::Committed);
        assert_eq!(store.read_memory().unwrap(), updated_memory);
        assert!(store.read_topic("ci").unwrap().is_some());
        assert!(
            store
                .read_archive()
                .unwrap()
                .contains("Stale fact to archive")
        );
        assert!(
            ReaddGuard::load_from_home(tmp.path(), now)
                .unwrap()
                .is_blocked("Stale fact to archive", now)
        );

        // Undo round-trip must restore exact MEMORY.md, archive, topics, and readd-guard.
        let undone = runner
            .undo_run(&bot_id, tmp.path(), &run.id)
            .await
            .expect("undo tidy run");
        assert_eq!(undone.status, MemoryTidyRunStatus::Undone);
        assert_eq!(store.read_memory().unwrap(), initial_memory);
        assert!(store.read_topic("ci").unwrap().is_none());
        assert!(!store.archive_path().exists());
        assert!(
            !ReaddGuard::load_from_home(tmp.path(), now)
                .unwrap()
                .is_blocked("Stale fact to archive", now)
        );
    }

    #[test]
    fn prunes_undo_snapshots_to_retention_cap() {
        let tmp = TempDir::new().unwrap();
        let base = Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap();
        for i in 0..35usize {
            let ts = base + chrono::Duration::minutes(i as i64);
            let snap = MemoryTidyUndoSnapshot {
                run_id: format!("tidy-{i:03}"),
                bot_id: "bot-1".into(),
                created_at: ts.to_rfc3339_opts(SecondsFormat::Millis, true),
                pre_hash: "abc".into(),
                memory_markdown: String::new(),
                archive_markdown: None,
                topic_snapshots: Vec::new(),
                readd_guard_entries: Vec::new(),
            };
            persist_undo_snapshot(tmp.path(), &snap).unwrap();
        }
        let pruned = prune_undo_snapshots(tmp.path(), UNDO_SNAPSHOT_RETENTION).unwrap();
        assert_eq!(pruned, 5);
        let remaining: Vec<_> = fs::read_dir(tmp.path().join(MEMORY_UNDO_DIR))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(remaining.len(), UNDO_SNAPSHOT_RETENTION);
    }

    #[test]
    fn tool_free_tidy_model_trait_is_object_safe() {
        fn assert_send_sync<T: ?Sized + Send + Sync>() {}
        assert_send_sync::<dyn ToolFreeMemoryTidyModel>();
    }

    #[test]
    fn guard_rejects_downgrading_undated_rule_to_dated_fact() {
        let pre = "# Memory\n- Always run tests\n- [2026-11-01] Fact 1\n- [2026-11-02] Fact 2\n- [2026-11-03] Fact 3\n";
        let proposed = "# Memory\n- [2026-11-30] Always run tests\n- [2026-11-01] Fact 1\n- [2026-11-02] Fact 2\n- [2026-11-03] Fact 3\n";
        let pre_hash = sha256_hex(pre.as_bytes());
        let proposal = TidyProposal {
            proposed_memory_markdown: proposed.into(),
            ..Default::default()
        };

        let err = validate_tidy_proposal(&TidyGuardInput {
            pre_hash: &pre_hash,
            current_disk_memory: pre,
            pre_memory_markdown: pre,
            proposal: &proposal,
            readd_guard: &ReaddGuard::default(),
            salvaged_decisions_count: 0,
            now: Utc::now(),
        })
        .expect_err("downgrading undated rule into dated fact must be rejected");

        assert!(matches!(
            err,
            BotError::GuardRejected { ref guard, .. } if guard == "undated_rule_protection"
        ));
    }

    #[tokio::test]
    async fn dry_run_leaves_disk_and_sqlite_untouched_and_double_undo_is_rejected() {
        let (pool, tmp, bot_id) = setup_test_bot().await;
        let store = BotMemoryStore::new(tmp.path());
        let initial = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-03] Old fact
";
        store.write_memory(initial).unwrap();

        let proposed = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-30] New fact
";
        let model = Arc::new(StaticProposalModel {
            proposal: TidyProposal {
                proposed_memory_markdown: proposed.into(),
                ..Default::default()
            },
        });
        let runner = MemoryTidyUpRunner::new(pool.clone(), model);
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 3, 0, 0).unwrap();

        let dry = runner
            .run(
                &bot_id,
                tmp.path(),
                &MemoryTidyTriggerRequest {
                    bot_id: bot_id.clone(),
                    dry_run: true,
                    model_override: None,
                },
                &[],
                now,
            )
            .await
            .expect("dry run");
        assert!(dry.undo_snapshot_path.is_none());
        assert_eq!(store.read_memory().unwrap(), initial);
        assert!(
            MemoryTidyRunDb::list_by_bot(&pool, &bot_id, 10)
                .await
                .unwrap()
                .is_empty()
        );

        // Real commit, then undo, then second undo must fail cleanly.
        let committed = runner
            .run(
                &bot_id,
                tmp.path(),
                &MemoryTidyTriggerRequest {
                    bot_id: bot_id.clone(),
                    dry_run: false,
                    model_override: None,
                },
                &[],
                now,
            )
            .await
            .expect("commit");
        let _ = runner
            .undo_run(&bot_id, tmp.path(), &committed.id)
            .await
            .expect("first undo");
        let second_undo = runner
            .undo_run(&bot_id, tmp.path(), &committed.id)
            .await
            .expect_err("second undo must fail");
        assert!(matches!(second_undo, BotError::InvalidInput(_)));
    }

    #[tokio::test]
    async fn rule_based_tidy_model_dedups_archives_stale_facts_and_preserves_undated_rules() {
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 3, 0, 0).unwrap();
        let pre_memory = "\
# Memory
## Pinned Rules
- Always run tests before merging
- Never leak secrets

## Dated Facts
- [2026-09-01] Stale deployment note one
- [2026-09-05] Stale deployment note two
- [2026-09-10] Stale deployment note three
- [2026-11-20] Active feature flag alpha
- [2026-11-25] active feature flag alpha
- [2026-11-26] Active feature flag beta
- [2026-11-27] Active feature flag gamma
- [2026-11-28] Active feature flag delta
- [2026-11-29] Active feature flag epsilon
";
        let model = RuleBasedMemoryTidyModel::default().with_clock(now);
        let proposal = model
            .propose_tidy(TidyPromptInput {
                bot_id: "bot-1".into(),
                fenced_memory_markdown: fence_memory_for_prompt(pre_memory),
                raw_memory_markdown: pre_memory.into(),
                fenced_soul_markdown: String::new(),
                recent_journal_entries: Vec::new(),
                salvaged_decisions: vec![crate::memory::salvage::SalvagedDecision {
                    text: "Prefer deterministic tidy consolidation".into(),
                    priority: crate::memory::salvage::SalvagePriority::PinnedRule,
                    matched_trigger: "prefer".into(),
                    suggested_pinned: true,
                    source_timestamp: Some("2026-11-29T18:00:00Z".into()),
                }],
                soft_line_cap: MEMORY_SOFT_LINE_CAP,
                hard_line_cap: MEMORY_HARD_LINE_CAP,
                model_override: None,
            })
            .await
            .expect("rule-based proposal");

        // All undated rules preserved verbatim.
        assert!(
            proposal
                .proposed_memory_markdown
                .contains("- Always run tests before merging")
        );
        assert!(
            proposal
                .proposed_memory_markdown
                .contains("- Never leak secrets")
        );
        // Duplicate dated fact collapsed to the newer timestamp (0 fingerprint loss).
        assert!(
            !proposal
                .proposed_memory_markdown
                .contains("- [2026-11-20] Active feature flag alpha")
        );
        assert!(
            proposal
                .proposed_memory_markdown
                .contains("- [2026-11-25] active feature flag alpha")
        );
        // Salvaged decision appended as a dated entry.
        assert!(
            proposal
                .proposed_memory_markdown
                .contains("Prefer deterministic tidy consolidation")
        );
        // 3 stale entries exist out of 11 entries total; obeying loss cap (<= 25% of 11 => at most 2)
        // archives the 2 oldest stale entries and keeps the 3rd.
        assert_eq!(proposal.archived_entries.len(), 2);
        assert!(
            proposal.archived_entries[0]
                .text
                .contains("Stale deployment note one")
        );
        assert!(
            proposal.archived_entries[1]
                .text
                .contains("Stale deployment note two")
        );
        assert!(
            proposal
                .proposed_memory_markdown
                .contains("Stale deployment note three")
        );

        // Must pass validate_tidy_proposal cleanly (including 14-day ReaddGuard).
        let mut readd_guard = ReaddGuard::default();
        readd_guard.record_removed("Prefer deterministic tidy consolidation", "removed", now);
        let pre_hash = sha256_hex(pre_memory.as_bytes());
        let validated = validate_tidy_proposal(&TidyGuardInput {
            pre_hash: &pre_hash,
            current_disk_memory: pre_memory,
            pre_memory_markdown: pre_memory,
            proposal: &proposal,
            readd_guard: &readd_guard,
            salvaged_decisions_count: 1,
            now,
        })
        .expect("rule-based proposal must satisfy all tidy guards");
        assert!(validated.loss_ratio <= MEMORY_TIDY_MAX_LOSS_RATIO + f64::EPSILON);
        assert_eq!(validated.diff_summary.blocked_by_readd_guard_count, 1);
        assert!(
            !validated
                .final_memory_markdown
                .contains("Prefer deterministic tidy consolidation")
        );
    }

    #[tokio::test]
    async fn runner_marks_run_failed_when_undo_snapshot_write_fails() {
        let (pool, tmp, bot_id) = setup_test_bot().await;
        let store = BotMemoryStore::new(tmp.path());
        let initial = "# Memory\n- Keep rule\n- [2026-11-29] Fresh fact\n";
        store.write_memory(initial).unwrap();

        // Block creation of `memory/undo/` by placing a regular file at `memory/undo`.
        fs::create_dir_all(tmp.path().join("memory")).unwrap();
        fs::write(tmp.path().join(MEMORY_UNDO_DIR), "not-a-directory").unwrap();

        let runner =
            MemoryTidyUpRunner::new(pool.clone(), Arc::new(RuleBasedMemoryTidyModel::default()));
        let err = runner
            .run(
                &bot_id,
                tmp.path(),
                &MemoryTidyTriggerRequest {
                    bot_id: bot_id.clone(),
                    dry_run: false,
                    model_override: None,
                },
                &[],
                Utc::now(),
            )
            .await
            .expect_err("persist_undo_snapshot failure must return error");
        assert!(matches!(err, BotError::Io(_)));

        let history = MemoryTidyRunDb::list_by_bot(&pool, &bot_id, 10)
            .await
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, MemoryTidyRunStatus::Failed);
        assert!(history[0].error_message.is_some());
    }

    #[test]
    fn resolve_undo_snapshot_path_rejects_backslashes_and_traversal() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join(MEMORY_UNDO_DIR)).unwrap();

        for bad in [
            r"memory\undo\tidy-1.json",
            "memory/undo/../MEMORY.md",
            "memory/undo/nested/tidy-1.json",
            "MEMORY.md",
            "memory/undo/tidy-1.txt",
        ] {
            let err = resolve_undo_snapshot_path(tmp.path(), Some(bad), "tidy-1")
                .expect_err(&format!("must reject unsafe path `{bad}`"));
            assert!(
                matches!(err, BotError::PathTraversal(_)),
                "expected PathTraversal for `{bad}`, got {err:?}"
            );
        }

        let ok = resolve_undo_snapshot_path(tmp.path(), Some("memory/undo/tidy-1.json"), "tidy-1")
            .expect("valid undo snapshot path");
        assert!(ok.ends_with("tidy-1.json"));
    }
}
