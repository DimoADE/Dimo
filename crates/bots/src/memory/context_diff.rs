//! Live Turn-Context Diff Tracker (ADR-0096).
//!
//! Persists hashes and line snapshots of `SOUL.md`, `MEMORY.md`, `connectors.json`,
//! and workspace topology in `.dimo/context-state.json`. Unchanged turns return
//! `Ok(None)` (0 tokens); modified files emit a compact `<bot_context_delta>` XML
//! block without restarting the Bot session.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{
    TurnContextDelta,
    store::{atomic_write_str, fence_memory_for_prompt, sha256_hex},
};
use crate::{
    error::BotResult,
    home::{
        CONNECTORS_FILE, MEMORY_FILE, RUNTIME_STATE_DIR, SOUL_FILE, compute_bot_skills_hash,
        discover_bot_home_skills,
    },
};

pub const CONTEXT_STATE_FILE: &str = ".dimo/context-state.json";
pub const TOPOLOGY_STATE_FILE: &str = ".dimo/topology.json";
const MAX_DIFF_LINES_PER_SECTION: usize = 40;

static DELTA_TAG_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)</?\s*(?:bot_context_delta|system)\b[^>]*>").expect("valid delta tag regex")
});

/// Snapshot stored in `.dimo/context-state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextState {
    #[serde(alias = "soulHash")]
    pub soul_hash: String,
    #[serde(alias = "memoryHash")]
    pub memory_hash: String,
    #[serde(alias = "connectorsHash")]
    pub connectors_hash: String,
    #[serde(alias = "topologyHash")]
    pub topology_hash: String,
    #[serde(default, alias = "skillsHash")]
    pub skills_hash: String,
    #[serde(default, alias = "soulLines")]
    pub soul_lines: Vec<String>,
    #[serde(default, alias = "memoryLines")]
    pub memory_lines: Vec<String>,
}

impl ContextState {
    pub fn composite_hash(&self) -> String {
        let combined = format!(
            "{}:{}:{}:{}:{}",
            self.soul_hash,
            self.memory_hash,
            self.connectors_hash,
            self.topology_hash,
            self.skills_hash
        );
        sha256_hex(combined.as_bytes())
    }
}

/// Tracks changes across `SOUL.md`, `MEMORY.md`, `connectors.json`, `skills/`, and topology
/// state for a Bot Home directory.
#[derive(Debug, Clone)]
pub struct LiveTurnContextTracker {
    home_dir: PathBuf,
}

impl LiveTurnContextTracker {
    pub fn new(home_dir: impl Into<PathBuf>) -> Self {
        Self {
            home_dir: home_dir.into(),
        }
    }

    pub fn state_path(&self) -> PathBuf {
        self.home_dir
            .join(RUNTIME_STATE_DIR)
            .join("context-state.json")
    }

    /// Reads the current on-disk `SOUL.md`, `MEMORY.md`, `connectors.json`, `skills/`, and
    /// topology snapshot into a `ContextState`.
    pub fn capture_current(&self, topology_override: Option<&str>) -> BotResult<ContextState> {
        let soul = read_optional(&self.home_dir.join(SOUL_FILE))?;
        let memory = read_optional(&self.home_dir.join(MEMORY_FILE))?;
        let connectors = read_optional(&self.home_dir.join(CONNECTORS_FILE))?;
        let topology = match topology_override {
            Some(raw) => raw.to_string(),
            None => read_optional(&self.home_dir.join(TOPOLOGY_STATE_FILE))?,
        };
        let skills = discover_bot_home_skills(&self.home_dir);

        Ok(ContextState {
            soul_hash: sha256_hex(soul.as_bytes()),
            memory_hash: sha256_hex(memory.as_bytes()),
            connectors_hash: sha256_hex(connectors.as_bytes()),
            topology_hash: sha256_hex(topology.as_bytes()),
            skills_hash: compute_bot_skills_hash(&skills),
            soul_lines: soul.lines().map(ToString::to_string).collect(),
            memory_lines: memory.lines().map(ToString::to_string).collect(),
        })
    }

    /// Loads previously persisted `.dimo/context-state.json` if present.
    pub fn load_state(&self) -> BotResult<Option<ContextState>> {
        let path = self.state_path();
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path)?;
        if raw.trim().is_empty() {
            return Ok(None);
        }
        let state: ContextState = serde_json::from_str(&raw)?;
        Ok(Some(state))
    }

    /// Persists `.dimo/context-state.json` atomically.
    pub fn save_state(&self, state: &ContextState) -> BotResult<()> {
        let serialized = serde_json::to_string_pretty(state)?;
        atomic_write_str(&self.state_path(), &format!("{serialized}\n"))
    }

    /// Captures and stores the turn-1 baseline state without emitting a delta.
    pub fn record_baseline(&self, topology_override: Option<&str>) -> BotResult<ContextState> {
        let current = self.capture_current(topology_override)?;
        self.save_state(&current)?;
        Ok(current)
    }

    /// Compares current Bot Home files against `.dimo/context-state.json`.
    ///
    /// - If no state exists yet, initializes `.dimo/context-state.json` (turn-1 baseline)
    ///   and returns `Ok(None)` (0 tokens).
    /// - If all tracked hashes match, returns `Ok(None)` (0 tokens).
    /// - If any section changed, updates `.dimo/context-state.json` and emits a compact
    ///   `<bot_context_delta>` XML payload.
    pub fn compute_turn_context_delta(&self, bot_id: &str) -> BotResult<Option<TurnContextDelta>> {
        self.compute_turn_context_delta_with_topology(bot_id, None)
    }

    /// Variant accepting an explicit serialized topology snapshot string.
    pub fn compute_turn_context_delta_with_topology(
        &self,
        bot_id: &str,
        topology_override: Option<&str>,
    ) -> BotResult<Option<TurnContextDelta>> {
        let current = self.capture_current(topology_override)?;
        let Some(previous) = self.load_state()? else {
            self.save_state(&current)?;
            return Ok(None);
        };

        let mut changed_sections = Vec::new();
        let mut rendered_sections = Vec::new();

        if current.soul_hash != previous.soul_hash {
            changed_sections.push("soul".to_string());
            let diff_body = sanitize_delta_text(&compact_line_diff(
                &previous.soul_lines,
                &current.soul_lines,
                MAX_DIFF_LINES_PER_SECTION,
            ));
            rendered_sections.push(format!("<section name=\"soul\">\n{diff_body}\n</section>"));
        }

        if current.memory_hash != previous.memory_hash {
            changed_sections.push("memory".to_string());
            let diff_body = compact_line_diff(
                &previous.memory_lines,
                &current.memory_lines,
                MAX_DIFF_LINES_PER_SECTION,
            );
            let fenced = fence_memory_for_prompt(&sanitize_delta_text(&diff_body));
            rendered_sections.push(format!("<section name=\"memory\">\n{fenced}\n</section>"));
        }

        if current.connectors_hash != previous.connectors_hash {
            changed_sections.push("connectors".to_string());
            let short = &current.connectors_hash[..12.min(current.connectors_hash.len())];
            rendered_sections.push(format!(
                "<section name=\"connectors\">connectors.json updated (sha256:{short})</section>"
            ));
        }

        if current.topology_hash != previous.topology_hash {
            changed_sections.push("topology".to_string());
            let short = &current.topology_hash[..12.min(current.topology_hash.len())];
            rendered_sections.push(format!(
                "<section name=\"topology\">workspace topology updated (sha256:{short})</section>"
            ));
        }

        if current.skills_hash != previous.skills_hash {
            changed_sections.push("skills".to_string());
            let discovered = discover_bot_home_skills(&self.home_dir);
            let summary = if discovered.is_empty() {
                "per-Bot skills cleared (builtin `dimo-bot` Skill remains active)".to_string()
            } else {
                discovered
                    .iter()
                    .map(|skill| match skill.description.as_deref() {
                        Some(desc) => format!(
                            "- `{}`: {} (`{}`)",
                            sanitize_delta_text(&skill.name),
                            sanitize_delta_text(desc),
                            skill.relative_path
                        ),
                        None => format!(
                            "- `{}` (`{}`)",
                            sanitize_delta_text(&skill.name),
                            skill.relative_path
                        ),
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            rendered_sections.push(format!("<section name=\"skills\">\n{summary}\n</section>"));
        }

        if changed_sections.is_empty() {
            return Ok(None);
        }

        self.save_state(&current)?;
        let state_hash = current.composite_hash();
        let rendered_xml = format!(
            "<bot_context_delta bot_id=\"{}\" state_hash=\"{}\">\n<changed_sections>{}</changed_sections>\n{}\n</bot_context_delta>",
            escape_xml_attr(bot_id),
            state_hash,
            changed_sections.join(","),
            rendered_sections.join("\n")
        );

        Ok(Some(TurnContextDelta {
            bot_id: bot_id.to_string(),
            changed_sections,
            rendered_xml,
            state_hash,
        }))
    }
}

fn read_optional(path: &Path) -> BotResult<String> {
    if !path.exists() {
        return Ok(String::new());
    }
    Ok(fs::read_to_string(path)?)
}

fn escape_xml_attr(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn sanitize_delta_text(raw: &str) -> String {
    let mut out = raw.to_string();
    loop {
        let next = DELTA_TAG_RE.replace_all(&out, "").into_owned();
        if next == out {
            break;
        }
        out = next;
    }
    out
}

const MAX_LCS_LINES: usize = 500;
const MAX_LCS_CELLS: usize = 250_000;

/// Computes a compact line-level `-` / `+` diff, using exact LCS for small files
/// and a linear-memory line-multiset fallback when the middle delta exceeds safe DP bounds.
pub(crate) fn compact_line_diff(
    old_lines: &[String],
    new_lines: &[String],
    max_lines: usize,
) -> String {
    // Trim common prefix and suffix first so small edits in large files remain tiny.
    let mut prefix = 0usize;
    let min_len = old_lines.len().min(new_lines.len());
    while prefix < min_len && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < (old_lines.len() - prefix).min(new_lines.len() - prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mid_old = &old_lines[prefix..old_lines.len() - suffix];
    let mid_new = &new_lines[prefix..new_lines.len() - suffix];
    let n = mid_old.len();
    let m = mid_new.len();

    let mut diff_lines = if n == 0 && m == 0 {
        Vec::new()
    } else if n > MAX_LCS_LINES || m > MAX_LCS_LINES || n.saturating_mul(m) > MAX_LCS_CELLS {
        linear_memory_line_diff(mid_old, mid_new)
    } else {
        lcs_line_diff(mid_old, mid_new)
    };

    if diff_lines.is_empty() {
        return "(whitespace/line-ending change only)".to_string();
    }

    if diff_lines.len() > max_lines {
        let omitted = diff_lines.len() - max_lines;
        diff_lines.truncate(max_lines);
        diff_lines.push(format!("... (+{omitted} more diff lines)"));
    }
    diff_lines.join("\n")
}

fn lcs_line_diff(old_lines: &[String], new_lines: &[String]) -> Vec<String> {
    let n = old_lines.len();
    let m = new_lines.len();

    let mut dp = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            if old_lines[i] == new_lines[j] {
                dp[i][j] = dp[i + 1][j + 1] + 1;
            } else {
                dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
            }
        }
    }

    let mut diff_lines = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < n && j < m {
        if old_lines[i] == new_lines[j] {
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            diff_lines.push(format!("- {}", old_lines[i]));
            i += 1;
        } else {
            diff_lines.push(format!("+ {}", new_lines[j]));
            j += 1;
        }
    }
    while i < n {
        diff_lines.push(format!("- {}", old_lines[i]));
        i += 1;
    }
    while j < m {
        diff_lines.push(format!("+ {}", new_lines[j]));
        j += 1;
    }
    diff_lines
}

fn linear_memory_line_diff(old_lines: &[String], new_lines: &[String]) -> Vec<String> {
    use std::collections::HashMap;

    let mut new_counts: HashMap<&str, usize> = HashMap::with_capacity(new_lines.len());
    for line in new_lines {
        *new_counts.entry(line.as_str()).or_insert(0) += 1;
    }

    let mut old_counts: HashMap<&str, usize> = HashMap::with_capacity(old_lines.len());
    for line in old_lines {
        *old_counts.entry(line.as_str()).or_insert(0) += 1;
    }

    let mut diff_lines = Vec::new();
    for line in old_lines {
        if let Some(count) = new_counts.get_mut(line.as_str())
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        diff_lines.push(format!("- {line}"));
    }
    for line in new_lines {
        if let Some(count) = old_counts.get_mut(line.as_str())
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        diff_lines.push(format!("+ {line}"));
    }
    diff_lines
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::memory::{UNTRUSTED_MEMORY_CLOSE_TAG, UNTRUSTED_MEMORY_OPEN_TAG};

    #[test]
    fn unchanged_turns_incur_zero_tokens_and_edits_emit_compact_delta() {
        let tmp = TempDir::new().expect("tempdir");
        fs::write(tmp.path().join(SOUL_FILE), "# Soul\nBe concise.\n").unwrap();
        fs::write(
            tmp.path().join(MEMORY_FILE),
            "# Memory\n- Always run tests\n- [2026-11-29] Fact A\n",
        )
        .unwrap();
        fs::write(tmp.path().join(CONNECTORS_FILE), "{}\n").unwrap();

        let tracker = LiveTurnContextTracker::new(tmp.path());

        // Turn 1 initializes .dimo/context-state.json and returns None (0 tokens).
        assert!(
            tracker
                .compute_turn_context_delta("bot-1")
                .unwrap()
                .is_none()
        );
        assert!(tracker.state_path().exists());

        // Turn 2 with no edits -> None (0 tokens).
        assert!(
            tracker
                .compute_turn_context_delta("bot-1")
                .unwrap()
                .is_none()
        );

        // Edit SOUL.md and MEMORY.md -> Turn 3 emits compact <bot_context_delta>.
        fs::write(
            tmp.path().join(SOUL_FILE),
            "# Soul\nBe concise.\nNever expose secrets.\n",
        )
        .unwrap();
        fs::write(
            tmp.path().join(MEMORY_FILE),
            "# Memory\n- Always run tests\n- [2026-11-30] Fact B\n",
        )
        .unwrap();

        let delta = tracker
            .compute_turn_context_delta("bot-1")
            .unwrap()
            .expect("delta emitted after SOUL/MEMORY edit");
        assert_eq!(delta.bot_id, "bot-1");
        assert_eq!(delta.changed_sections, vec!["soul", "memory"]);
        assert!(delta.rendered_xml.starts_with("<bot_context_delta "));
        assert!(delta.rendered_xml.ends_with("</bot_context_delta>"));
        assert!(delta.rendered_xml.contains("+ Never expose secrets."));
        assert!(delta.rendered_xml.contains("- - [2026-11-29] Fact A"));
        assert!(delta.rendered_xml.contains("+ - [2026-11-30] Fact B"));
        assert!(delta.rendered_xml.contains(UNTRUSTED_MEMORY_OPEN_TAG));
        assert!(delta.rendered_xml.contains(UNTRUSTED_MEMORY_CLOSE_TAG));

        // Turn 4 with no further edits -> back to None (0 tokens).
        assert!(
            tracker
                .compute_turn_context_delta("bot-1")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn detects_connectors_and_topology_changes() {
        let tmp = TempDir::new().expect("tempdir");
        let tracker = LiveTurnContextTracker::new(tmp.path());
        tracker
            .record_baseline(Some(r#"{"hosts":["local"]}"#))
            .unwrap();

        fs::write(
            tmp.path().join(CONNECTORS_FILE),
            r#"{"bindings":[{"id":"github"}]}"#,
        )
        .unwrap();
        let delta = tracker
            .compute_turn_context_delta_with_topology(
                "bot-1",
                Some(r#"{"hosts":["local","mac-studio"]}"#),
            )
            .unwrap()
            .expect("delta for connectors + topology");
        assert_eq!(delta.changed_sections, vec!["connectors", "topology"]);
        assert!(delta.rendered_xml.contains("connectors.json updated"));
        assert!(delta.rendered_xml.contains("workspace topology updated"));

        // Verify .dimo/context-state.json persists the expected schema keys.
        let raw_json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(tracker.state_path()).unwrap()).unwrap();
        for key in [
            "soul_hash",
            "memory_hash",
            "connectors_hash",
            "topology_hash",
            "soul_lines",
            "memory_lines",
        ] {
            assert!(
                raw_json.get(key).is_some(),
                "expected key `{key}` in .dimo/context-state.json"
            );
        }
    }

    #[test]
    fn large_file_diff_falls_back_to_linear_memory_without_oom() {
        let mut old_lines: Vec<String> = (0..1200).map(|i| format!("line-{i}")).collect();
        let mut new_lines = old_lines.clone();
        // Force a large middle window (> MAX_LCS_LINES) by mutating near both ends.
        old_lines[0] = "old-first".to_string();
        new_lines[0] = "new-first".to_string();
        old_lines[1199] = "old-last".to_string();
        new_lines[1199] = "new-last".to_string();
        new_lines.insert(600, "inserted-middle".to_string());

        let diff = compact_line_diff(&old_lines, &new_lines, 10);
        assert!(diff.contains("- old-first"));
        assert!(diff.contains("- old-last"));
        assert!(diff.contains("+ new-first"));
        assert!(diff.contains("+ inserted-middle"));
        assert!(diff.contains("+ new-last"));
        assert!(!diff.contains("line-500"));
    }
}
