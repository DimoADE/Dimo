//! 14-day Re-Add Guard for deleted or archived memory entries (ADR-0096).
//!
//! Normalizes memory text (lowercase, collapsed whitespace, stripped bullet and
//! `[YYYY-MM-DD]` date prefix), hashes it with SHA-256, and persists active
//! block entries in `memory/readd-guard.json` with a 14-day TTL.

use std::{path::Path, sync::LazyLock};

use api_types::bot_v2::MemoryReaddGuardEntry;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{
    READD_GUARD_TTL_DAYS,
    store::{atomic_write_str, sha256_hex},
};
use crate::{error::BotResult, home::MEMORY_READD_GUARD_FILE};

const MAX_EXCERPT_CHARS: usize = 160;

static LEADING_BULLET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[-*+•]|\d+[.)])\s+").expect("valid bullet regex"));

static LEADING_DATE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[\d{4}-\d{2}-\d{2}\]\s*").expect("valid date regex"));

/// On-disk JSON wrapper for `memory/readd-guard.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReaddGuardFile {
    #[serde(default)]
    entries: Vec<MemoryReaddGuardEntry>,
}

/// Deserializes either `{ "entries": [...] }` or a bare `[...]` JSON array.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ReaddGuardDiskFormat {
    Wrapped(ReaddGuardFile),
    Bare(Vec<MemoryReaddGuardEntry>),
}

/// Normalizes memory entry text for deterministic fingerprinting:
/// strips leading bullet markers and `[YYYY-MM-DD]` date prefixes, lowercases,
/// and collapses all runs of whitespace to single spaces.
pub fn normalize_memory_text(raw: &str) -> String {
    let mut s = raw.trim();
    loop {
        if let Some(m) = LEADING_BULLET_RE.find(s) {
            s = s[m.end()..].trim_start();
            continue;
        }
        if let Some(m) = LEADING_DATE_RE.find(s) {
            s = s[m.end()..].trim_start();
            continue;
        }
        break;
    }

    s.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Computes the canonical SHA-256 fingerprint for a memory entry.
pub fn memory_fingerprint(raw: &str) -> String {
    let normalized = normalize_memory_text(raw);
    sha256_hex(normalized.as_bytes())
}

fn format_rfc3339(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_rfc3339(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn truncate_excerpt(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= MAX_EXCERPT_CHARS {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(MAX_EXCERPT_CHARS - 1).collect();
    out.push('…');
    out
}

/// In-memory view of `memory/readd-guard.json` with automatic TTL pruning.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReaddGuard {
    entries: Vec<MemoryReaddGuardEntry>,
}

impl ReaddGuard {
    pub fn new(entries: Vec<MemoryReaddGuardEntry>) -> Self {
        Self { entries }
    }

    /// Loads `memory/readd-guard.json` from a Bot Home directory and prunes expired entries.
    pub fn load_from_home(home_dir: &Path, now: DateTime<Utc>) -> BotResult<Self> {
        Self::load(&home_dir.join(MEMORY_READD_GUARD_FILE), now)
    }

    /// Loads a guard file from `path` and automatically prunes expired entries.
    /// If the file does not exist, returns an empty `ReaddGuard`.
    pub fn load(path: &Path, now: DateTime<Utc>) -> BotResult<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)?;
        if raw.trim().is_empty() {
            return Ok(Self::default());
        }
        let parsed: ReaddGuardDiskFormat = serde_json::from_str(&raw)?;
        let entries = match parsed {
            ReaddGuardDiskFormat::Wrapped(file) => file.entries,
            ReaddGuardDiskFormat::Bare(list) => list,
        };
        let mut guard = Self { entries };
        let pruned = guard.prune_expired(now);
        if pruned > 0 {
            guard.save(path)?;
        }
        Ok(guard)
    }

    /// Persists active guard entries atomically into `<home_dir>/memory/readd-guard.json`.
    pub fn save_to_home(&self, home_dir: &Path) -> BotResult<()> {
        self.save(&home_dir.join(MEMORY_READD_GUARD_FILE))
    }

    /// Persists guard entries atomically to `path`.
    pub fn save(&self, path: &Path) -> BotResult<()> {
        let payload = ReaddGuardFile {
            entries: self.entries.clone(),
        };
        let serialized = serde_json::to_string_pretty(&payload)?;
        atomic_write_str(path, &format!("{serialized}\n"))
    }

    /// Removes all entries whose `expires_at <= now` (or have unparseable timestamps).
    /// Returns the number of pruned entries.
    pub fn prune_expired(&mut self, now: DateTime<Utc>) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|entry| parse_rfc3339(&entry.expires_at).is_some_and(|exp| exp > now));
        before - self.entries.len()
    }

    /// Returns `true` if `entry_text` matches an active (non-expired) guard fingerprint.
    pub fn is_blocked(&self, entry_text: &str, now: DateTime<Utc>) -> bool {
        let normalized = normalize_memory_text(entry_text);
        if normalized.is_empty() {
            return false;
        }
        let fp = sha256_hex(normalized.as_bytes());
        self.entries.iter().any(|entry| {
            entry.fingerprint == fp && parse_rfc3339(&entry.expires_at).is_some_and(|exp| exp > now)
        })
    }

    /// Records a removed or archived memory entry with `expires_at = now + 14 days`.
    /// Replaces any existing entry sharing the same normalized fingerprint.
    pub fn record_removed(
        &mut self,
        text: &str,
        reason: impl Into<String>,
        now: DateTime<Utc>,
    ) -> MemoryReaddGuardEntry {
        self.prune_expired(now);
        let fingerprint = memory_fingerprint(text);
        let expires_at = now + Duration::days(READD_GUARD_TTL_DAYS);
        let entry = MemoryReaddGuardEntry {
            fingerprint: fingerprint.clone(),
            excerpt: truncate_excerpt(text),
            reason: reason.into(),
            archived_at: format_rfc3339(now),
            expires_at: format_rfc3339(expires_at),
        };
        self.entries
            .retain(|existing| existing.fingerprint != fingerprint);
        self.entries.push(entry.clone());
        entry
    }

    pub fn entries(&self) -> &[MemoryReaddGuardEntry] {
        &self.entries
    }

    pub fn into_entries(self) -> Vec<MemoryReaddGuardEntry> {
        self.entries
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn normalizes_bullets_dates_case_and_whitespace() {
        let a = "  - [2026-11-30]   Always   use   UTC   timestamps  ";
        let b = "* always use utc timestamps";
        let c = "ALWAYS USE UTC TIMESTAMPS";
        assert_eq!(normalize_memory_text(a), "always use utc timestamps");
        assert_eq!(normalize_memory_text(a), normalize_memory_text(b));
        assert_eq!(memory_fingerprint(a), memory_fingerprint(c));
    }

    #[test]
    fn blocks_within_14_days_and_expires_after_ttl() {
        let tmp = TempDir::new().expect("tempdir");
        let t0 = Utc.with_ymd_and_hms(2026, 11, 1, 12, 0, 0).unwrap();

        let mut guard = ReaddGuard::load_from_home(tmp.path(), t0).expect("load empty");
        guard.record_removed("- [2026-10-15] Use legacy v1 endpoint", "deprecated", t0);
        guard.save_to_home(tmp.path()).expect("save guard");

        // Day 13: still blocked even with different date/case/bullet.
        let day_13 = t0 + Duration::days(13);
        let loaded = ReaddGuard::load_from_home(tmp.path(), day_13).expect("reload day 13");
        assert!(loaded.is_blocked("* [2026-11-14] USE LEGACY   V1 ENDPOINT", day_13));
        assert!(!loaded.is_blocked("- Use v2 endpoint", day_13));

        // Exact day 14 boundary: expired and pruned automatically on load.
        let day_14 = t0 + Duration::days(READD_GUARD_TTL_DAYS);
        assert!(!loaded.is_blocked("Use legacy v1 endpoint", day_14));

        let reloaded_expired =
            ReaddGuard::load_from_home(tmp.path(), day_14).expect("reload expired");
        assert!(reloaded_expired.entries().is_empty());
        assert!(!reloaded_expired.is_blocked("Use legacy v1 endpoint", day_14));
    }
}
