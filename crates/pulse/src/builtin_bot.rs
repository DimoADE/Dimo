//! Built-in Dimo Bot v2 Pulse automations (`builtin:memory-tidy-up`, `builtin:look-around`),
//! `UsageLimitResumePlan` one-shot timers, and `CoalescedCatchupPlanner` for power-resume wakeups
//! (`docs/specs/dimo-bot-v2.md`, `ADR-0096`).

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use api_types::{
    bot_v2::BotAutomationRecord,
    pulse::{
        BotConversationScope, BotMailboxPolicy, GateFilterAst, GateFilterCondition,
        PresetOrchestratorKind, PulseEvalMode, PulseRuleSpec, PulseRuleView, PulseTargetSpec,
        PulseTaskKind, PulseTaskLifecycleState, PulseTaskMeta, PulseTemporalSpec,
    },
};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

pub const BUILTIN_MEMORY_TIDY_UP_ID: &str = "builtin:memory-tidy-up";
pub const BUILTIN_LOOK_AROUND_ID: &str = "builtin:look-around";
pub const BUILTIN_USAGE_LIMIT_RESUME_ID: &str = "builtin:usage-limit-resume";

pub const MEMORY_TIDY_UP_RULE_PREFIX: &str = "builtin:memory-tidy-up:";
pub const LOOK_AROUND_RULE_PREFIX: &str = "builtin:look-around:";
pub const USAGE_LIMIT_RESUME_RULE_PREFIX: &str = "builtin:usage-limit-resume:";

pub const MEMORY_TIDY_UP_AUTOMATION_REL_PATH: &str = "automations/memory-tidy-up.json";
pub const LOOK_AROUND_AUTOMATION_REL_PATH: &str = "automations/look-around.json";
pub const LOOK_AROUND_STATE_REL_PATH: &str = ".dimo/look-around-state.json";

pub const DEFAULT_MEMORY_TIDY_CRON: &str = "0 3 * * *";
pub const DEFAULT_LOOK_AROUND_CRON: &str = "0 */4 * * *";
pub const DEFAULT_AUTOMATION_TIMEZONE: &str = "UTC";

pub const DEFAULT_MEMORY_SOFT_LINE_CAP: usize = 80;
pub const DEFAULT_MEMORY_HARD_LINE_CAP: usize = 120;
pub const DEFAULT_MEMORY_TIDY_MAX_LOSS_RATIO: f64 = 0.25;

pub const LOOK_AROUND_AUTO_PAUSE_THRESHOLD: u32 = 3;
pub const DEFAULT_LOOK_AROUND_DEDUP_WINDOW_SECS: i64 = 7 * 24 * 60 * 60;

pub const DEFAULT_CATCHUP_GRACE_WINDOW_SECS: i64 = 15 * 60;
pub const DAILY_CRON_CATCHUP_GRACE_WINDOW_SECS: i64 = 24 * 60 * 60;

pub const USAGE_LIMIT_RESUME_EVENT_TYPE: &str = "bot.worker.usage_limit_reset";

#[derive(Debug, Error)]
pub enum BuiltinBotError {
    #[error("builtin:look-around for bot `{bot_id}` requires strictly read-only context: {reason}")]
    ReadOnlyViolation { bot_id: String, reason: String },
    #[error("invalid built-in bot automation config: {0}")]
    InvalidConfig(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Identifies a built-in Bot v2 Pulse automation kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinBotAutomationKind {
    MemoryTidyUp,
    LookAround,
    UsageLimitResume,
}

impl BuiltinBotAutomationKind {
    pub const fn as_template_id(self) -> &'static str {
        match self {
            Self::MemoryTidyUp => BUILTIN_MEMORY_TIDY_UP_ID,
            Self::LookAround => BUILTIN_LOOK_AROUND_ID,
            Self::UsageLimitResume => BUILTIN_USAGE_LIMIT_RESUME_ID,
        }
    }

    pub fn from_template_id(raw: &str) -> Option<Self> {
        match raw.trim() {
            BUILTIN_MEMORY_TIDY_UP_ID => Some(Self::MemoryTidyUp),
            BUILTIN_LOOK_AROUND_ID => Some(Self::LookAround),
            BUILTIN_USAGE_LIMIT_RESUME_ID => Some(Self::UsageLimitResume),
            _ => None,
        }
    }
}

/// File-sync descriptor mapping a built-in Bot v2 automation to `<bot_home>/automations/*.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltinAutomationFileDescriptor {
    pub automation_id: String,
    pub relative_path: String,
    pub default_enabled: bool,
    pub default_cron: String,
    pub read_only: bool,
}

impl BuiltinAutomationFileDescriptor {
    pub fn resolve_path(&self, bot_home: &Path) -> PathBuf {
        bot_home.join(&self.relative_path)
    }
}

/// Target action descriptor invoked when a built-in Bot v2 Pulse rule fires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BuiltinBotRuleBinding {
    MemoryTidyUp {
        bot_id: String,
        #[serde(default)]
        model_override: Option<String>,
        #[serde(default)]
        dry_run: bool,
    },
    LookAround {
        bot_id: String,
        read_only: bool,
        #[serde(default)]
        model_override: Option<String>,
    },
    UsageLimitResume {
        bot_id: String,
        worker_run_id: String,
    },
}

impl BuiltinBotRuleBinding {
    pub const fn kind(&self) -> BuiltinBotAutomationKind {
        match self {
            Self::MemoryTidyUp { .. } => BuiltinBotAutomationKind::MemoryTidyUp,
            Self::LookAround { .. } => BuiltinBotAutomationKind::LookAround,
            Self::UsageLimitResume { .. } => BuiltinBotAutomationKind::UsageLimitResume,
        }
    }
}

/// Configurable specification for `builtin:memory-tidy-up`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryTidyUpAutomationConfig {
    pub bot_id: String,
    pub enabled: bool,
    pub schedule: String,
    pub timezone: String,
    #[serde(default)]
    pub model_id: Option<String>,
    pub catch_up_once: bool,
    #[serde(default)]
    pub dry_run: bool,
    pub soft_line_cap: usize,
    pub hard_line_cap: usize,
    pub max_loss_ratio: f64,
}

impl MemoryTidyUpAutomationConfig {
    pub fn default_for_bot(bot_id: impl Into<String>) -> Self {
        Self {
            bot_id: bot_id.into(),
            enabled: true,
            schedule: DEFAULT_MEMORY_TIDY_CRON.to_string(),
            timezone: DEFAULT_AUTOMATION_TIMEZONE.to_string(),
            model_id: None,
            catch_up_once: true,
            dry_run: false,
            soft_line_cap: DEFAULT_MEMORY_SOFT_LINE_CAP,
            hard_line_cap: DEFAULT_MEMORY_HARD_LINE_CAP,
            max_loss_ratio: DEFAULT_MEMORY_TIDY_MAX_LOSS_RATIO,
        }
    }

    pub fn file_descriptor() -> BuiltinAutomationFileDescriptor {
        BuiltinAutomationFileDescriptor {
            automation_id: BUILTIN_MEMORY_TIDY_UP_ID.to_string(),
            relative_path: MEMORY_TIDY_UP_AUTOMATION_REL_PATH.to_string(),
            default_enabled: true,
            default_cron: DEFAULT_MEMORY_TIDY_CRON.to_string(),
            read_only: false,
        }
    }

    pub fn rule_id_for_bot(bot_id: &str) -> String {
        format!("{MEMORY_TIDY_UP_RULE_PREFIX}{bot_id}")
    }

    pub fn rule_id(&self) -> String {
        Self::rule_id_for_bot(&self.bot_id)
    }

    pub fn from_automation_record(record: &BotAutomationRecord) -> Self {
        let mut cfg = Self::default_for_bot(record.bot_id.clone());
        cfg.enabled = record.enabled;
        if let Some(sched) = record
            .schedule
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cfg.schedule = sched.to_string();
        }
        cfg.model_id = record
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if let Some(tz) = record
            .config_json
            .get("timezone")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cfg.timezone = tz.to_string();
        }
        if let Some(catch_up) = record
            .config_json
            .get("catchUpOnce")
            .or_else(|| record.config_json.get("catch_up_once"))
            .and_then(Value::as_bool)
        {
            cfg.catch_up_once = catch_up;
        }
        if let Some(dry_run) = record
            .config_json
            .get("dryRun")
            .or_else(|| record.config_json.get("dry_run"))
            .and_then(Value::as_bool)
        {
            cfg.dry_run = dry_run;
        }
        if let Some(soft) = record
            .config_json
            .get("softLineCap")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
        {
            cfg.soft_line_cap = soft;
        }
        if let Some(hard) = record
            .config_json
            .get("hardLineCap")
            .and_then(Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
        {
            cfg.hard_line_cap = hard;
        }
        if let Some(ratio) = record
            .config_json
            .get("maxLossRatio")
            .and_then(Value::as_f64)
            .filter(|r| r.is_finite() && *r > 0.0 && *r <= 1.0)
        {
            cfg.max_loss_ratio = ratio;
        }
        cfg
    }

    pub fn to_automation_record(&self) -> BotAutomationRecord {
        BotAutomationRecord {
            id: BUILTIN_MEMORY_TIDY_UP_ID.to_string(),
            bot_id: self.bot_id.clone(),
            kind: BUILTIN_MEMORY_TIDY_UP_ID.to_string(),
            name: "Memory Tidy-Up".to_string(),
            enabled: self.enabled,
            schedule: Some(self.schedule.clone()),
            model_id: self.model_id.clone(),
            consecutive_failures: 0,
            config_json: json!({
                "timezone": self.timezone,
                "catchUpOnce": self.catch_up_once,
                "dryRun": self.dry_run,
                "softLineCap": self.soft_line_cap,
                "hardLineCap": self.hard_line_cap,
                "maxLossRatio": self.max_loss_ratio,
                "action": "MemoryTidyUpRunner",
                "filePath": MEMORY_TIDY_UP_AUTOMATION_REL_PATH,
            }),
            last_run_at: None,
            next_run_at: None,
        }
    }

    /// Builds a validated `PulseRuleSpec` that fires `time.cron.tick` for this Bot's tidy-up rule.
    pub fn to_pulse_rule_spec(&self) -> PulseRuleSpec {
        let rule_id = self.rule_id();
        let prompt_payload = json!({
            "builtin": BUILTIN_MEMORY_TIDY_UP_ID,
            "action": "MemoryTidyUpRunner",
            "botId": self.bot_id,
            "modelOverride": self.model_id,
            "dryRun": self.dry_run,
        });
        PulseRuleSpec {
            name: format!("Memory Tidy-Up ({})", self.bot_id),
            description: Some(
                "Built-in guarded, tool-free memory consolidation runner (automations/memory-tidy-up.json)."
                    .to_string(),
            ),
            project_id: None,
            workspace_id: None,
            eval_mode: if self.enabled {
                PulseEvalMode::Auto
            } else {
                PulseEvalMode::Off
            },
            orchestrator: PresetOrchestratorKind::DirectReflex,
            filter: GateFilterAst {
                source_kinds: Vec::new(),
                source_instance_ids: Vec::new(),
                event_types: vec!["time.cron.tick".to_string()],
                allowed_actors: Vec::new(),
                conditions: vec![GateFilterCondition::Eq {
                    pointer: "/ruleId".to_string(),
                    value: Value::String(rule_id),
                }],
            },
            temporal: Some(PulseTemporalSpec::Cron {
                expression: self.schedule.clone(),
                timezone: self.timezone.clone(),
                weekdays_only: false,
                catch_up_once: self.catch_up_once,
            }),
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![PulseTargetSpec::Bot {
                member_id: self.bot_id.clone(),
                thread_id: None,
                conversation_scope: BotConversationScope::FixedPrimary,
                mailbox_policy: BotMailboxPolicy::CoalesceBatch,
                subscribe_thread: false,
                prompt_template: prompt_payload.to_string(),
            }],
            callback: None,
            task_meta: Some(PulseTaskMeta {
                task_kind: Some(PulseTaskKind::ReusableRule),
                lifecycle_state: Some(PulseTaskLifecycleState::Published),
                bound_rule_template_id: Some(BUILTIN_MEMORY_TIDY_UP_ID.to_string()),
                ..Default::default()
            }),
        }
    }
}

/// Strictly read-only execution context passed to `builtin:look-around` inspectors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LookAroundExecutionContext {
    pub bot_id: String,
    pub read_only: bool,
    #[serde(default)]
    pub model_id: Option<String>,
    pub dedup_window_secs: i64,
    pub max_consecutive_failures: u32,
}

impl LookAroundExecutionContext {
    pub fn new_read_only(
        bot_id: impl Into<String>,
        model_id: Option<String>,
        dedup_window_secs: i64,
        max_consecutive_failures: u32,
    ) -> Self {
        Self {
            bot_id: bot_id.into(),
            read_only: true,
            model_id,
            dedup_window_secs: dedup_window_secs.max(60),
            max_consecutive_failures: max_consecutive_failures.max(1),
        }
    }

    pub fn ensure_read_only(&self) -> Result<(), BuiltinBotError> {
        if !self.read_only {
            return Err(BuiltinBotError::ReadOnlyViolation {
                bot_id: self.bot_id.clone(),
                reason: "mutating execution is prohibited for builtin:look-around".to_string(),
            });
        }
        Ok(())
    }
}

/// Configurable specification for `builtin:look-around` (disabled by default, strictly read-only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LookAroundAutomationConfig {
    pub bot_id: String,
    pub enabled: bool,
    pub schedule: String,
    pub timezone: String,
    #[serde(default)]
    pub model_id: Option<String>,
    pub read_only: bool,
    pub max_consecutive_failures: u32,
    pub dedup_window_secs: i64,
    pub catch_up_once: bool,
}

impl LookAroundAutomationConfig {
    pub fn default_for_bot(bot_id: impl Into<String>) -> Self {
        Self {
            bot_id: bot_id.into(),
            enabled: false,
            schedule: DEFAULT_LOOK_AROUND_CRON.to_string(),
            timezone: DEFAULT_AUTOMATION_TIMEZONE.to_string(),
            model_id: None,
            read_only: true,
            max_consecutive_failures: LOOK_AROUND_AUTO_PAUSE_THRESHOLD,
            dedup_window_secs: DEFAULT_LOOK_AROUND_DEDUP_WINDOW_SECS,
            catch_up_once: false,
        }
    }

    pub fn file_descriptor() -> BuiltinAutomationFileDescriptor {
        BuiltinAutomationFileDescriptor {
            automation_id: BUILTIN_LOOK_AROUND_ID.to_string(),
            relative_path: LOOK_AROUND_AUTOMATION_REL_PATH.to_string(),
            default_enabled: false,
            default_cron: DEFAULT_LOOK_AROUND_CRON.to_string(),
            read_only: true,
        }
    }

    pub fn rule_id_for_bot(bot_id: &str) -> String {
        format!("{LOOK_AROUND_RULE_PREFIX}{bot_id}")
    }

    pub fn rule_id(&self) -> String {
        Self::rule_id_for_bot(&self.bot_id)
    }

    pub fn from_automation_record(record: &BotAutomationRecord) -> Self {
        let mut cfg = Self::default_for_bot(record.bot_id.clone());
        cfg.enabled = record.enabled;
        if let Some(sched) = record
            .schedule
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cfg.schedule = sched.to_string();
        }
        cfg.model_id = record
            .model_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if let Some(tz) = record
            .config_json
            .get("timezone")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cfg.timezone = tz.to_string();
        }
        if let Some(read_only) = record
            .config_json
            .get("readOnly")
            .or_else(|| record.config_json.get("read_only"))
            .and_then(Value::as_bool)
        {
            cfg.read_only = read_only;
        }
        if let Some(max_failures) = record
            .config_json
            .get("maxConsecutiveFailures")
            .or_else(|| record.config_json.get("max_consecutive_failures"))
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n >= 1)
        {
            cfg.max_consecutive_failures = max_failures;
        }
        if let Some(dedup_secs) = record
            .config_json
            .get("dedupWindowSecs")
            .or_else(|| record.config_json.get("dedup_window_secs"))
            .and_then(Value::as_i64)
            .filter(|n| *n >= 60)
        {
            cfg.dedup_window_secs = dedup_secs;
        }
        if let Some(catch_up) = record
            .config_json
            .get("catchUpOnce")
            .or_else(|| record.config_json.get("catch_up_once"))
            .and_then(Value::as_bool)
        {
            cfg.catch_up_once = catch_up;
        }
        cfg
    }

    pub fn execution_context(&self) -> Result<LookAroundExecutionContext, BuiltinBotError> {
        let ctx = LookAroundExecutionContext {
            bot_id: self.bot_id.clone(),
            read_only: self.read_only,
            model_id: self.model_id.clone(),
            dedup_window_secs: self.dedup_window_secs,
            max_consecutive_failures: self.max_consecutive_failures,
        };
        ctx.ensure_read_only()?;
        Ok(ctx)
    }

    pub fn to_automation_record(&self) -> BotAutomationRecord {
        BotAutomationRecord {
            id: BUILTIN_LOOK_AROUND_ID.to_string(),
            bot_id: self.bot_id.clone(),
            kind: BUILTIN_LOOK_AROUND_ID.to_string(),
            name: "Look Around".to_string(),
            enabled: self.enabled,
            schedule: Some(self.schedule.clone()),
            model_id: self.model_id.clone(),
            consecutive_failures: 0,
            config_json: json!({
                "timezone": self.timezone,
                "readOnly": self.read_only,
                "maxConsecutiveFailures": self.max_consecutive_failures,
                "dedupWindowSecs": self.dedup_window_secs,
                "catchUpOnce": self.catch_up_once,
                "filePath": LOOK_AROUND_AUTOMATION_REL_PATH,
            }),
            last_run_at: None,
            next_run_at: None,
        }
    }

    pub fn to_pulse_rule_spec(&self) -> Result<PulseRuleSpec, BuiltinBotError> {
        let _ctx = self.execution_context()?;
        let rule_id = self.rule_id();
        let prompt_payload = json!({
            "builtin": BUILTIN_LOOK_AROUND_ID,
            "botId": self.bot_id,
            "readOnly": true,
            "modelOverride": self.model_id,
            "maxConsecutiveFailures": self.max_consecutive_failures,
            "dedupWindowSecs": self.dedup_window_secs,
        });
        Ok(PulseRuleSpec {
            name: format!("Look Around ({})", self.bot_id),
            description: Some(
                "Built-in read-only proactive inspection emitting deduplicated Suggestions; auto-pauses after 3 consecutive failures."
                    .to_string(),
            ),
            project_id: None,
            workspace_id: None,
            eval_mode: if self.enabled {
                PulseEvalMode::Auto
            } else {
                PulseEvalMode::Off
            },
            orchestrator: PresetOrchestratorKind::DirectReflex,
            filter: GateFilterAst {
                source_kinds: Vec::new(),
                source_instance_ids: Vec::new(),
                event_types: vec!["time.cron.tick".to_string()],
                allowed_actors: Vec::new(),
                conditions: vec![GateFilterCondition::Eq {
                    pointer: "/ruleId".to_string(),
                    value: Value::String(rule_id),
                }],
            },
            temporal: Some(PulseTemporalSpec::Cron {
                expression: self.schedule.clone(),
                timezone: self.timezone.clone(),
                weekdays_only: false,
                catch_up_once: self.catch_up_once,
            }),
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![PulseTargetSpec::Bot {
                member_id: self.bot_id.clone(),
                thread_id: None,
                conversation_scope: BotConversationScope::FixedPrimary,
                mailbox_policy: BotMailboxPolicy::CoalesceBatch,
                subscribe_thread: false,
                prompt_template: prompt_payload.to_string(),
            }],
            callback: None,
            task_meta: Some(PulseTaskMeta {
                task_kind: Some(PulseTaskKind::ReusableRule),
                lifecycle_state: Some(PulseTaskLifecycleState::Published),
                bound_rule_template_id: Some(BUILTIN_LOOK_AROUND_ID.to_string()),
                ..Default::default()
            }),
        })
    }
}

/// Candidate suggestion emitted by a read-only `builtin:look-around` pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionCandidate {
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub source_ref: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
}

/// Normalized SHA-256 fingerprint for deduplicating `builtin:look-around` suggestions.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SuggestionFingerprint(String);

impl SuggestionFingerprint {
    pub fn compute(bot_id: &str, candidate: &SuggestionCandidate) -> Self {
        let norm_bot = normalize_dedup_segment(bot_id);
        let norm_category = candidate
            .category
            .as_deref()
            .map(normalize_dedup_segment)
            .unwrap_or_default();
        let norm_title = normalize_dedup_segment(&candidate.title);
        let norm_anchor = candidate
            .source_ref
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(normalize_dedup_segment)
            .unwrap_or_else(|| normalize_dedup_segment(&candidate.summary));

        let mut hasher = Sha256::new();
        hasher.update(norm_bot.as_bytes());
        hasher.update(b"\0");
        hasher.update(norm_category.as_bytes());
        hasher.update(b"\0");
        hasher.update(norm_title.as_bytes());
        hasher.update(b"\0");
        hasher.update(norm_anchor.as_bytes());

        let digest = hasher.finalize();
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(hex, "{byte:02x}");
        }
        Self(hex)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn normalize_dedup_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

/// Recorded suggestion fingerprint entry stored in `<bot_home>/.dimo/look-around-state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeenSuggestionRecord {
    pub fingerprint: String,
    pub title: String,
    pub seen_at: String,
    pub expires_at: String,
}

/// Outcome of recording a `builtin:look-around` failure against the consecutive failure tracker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LookAroundFailureOutcome {
    Recorded {
        consecutive_failures: u32,
        remaining_before_pause: u32,
    },
    AutoPausedNeedsYou {
        consecutive_failures: u32,
        threshold: u32,
        reason: String,
        alert_payload: Value,
    },
}

/// Persistent runtime state for `builtin:look-around` (`<bot_home>/.dimo/look-around-state.json`).
/// Tracks deduplicated suggestion fingerprints and consecutive failures for 3-strike auto-pause.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LookAroundRuntimeState {
    pub bot_id: String,
    #[serde(default)]
    pub consecutive_failures: u32,
    #[serde(default)]
    pub auto_paused: bool,
    #[serde(default)]
    pub paused_at: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub last_run_at: Option<String>,
    #[serde(default)]
    pub seen_suggestions: Vec<SeenSuggestionRecord>,
}

impl LookAroundRuntimeState {
    pub fn new(bot_id: impl Into<String>) -> Self {
        Self {
            bot_id: bot_id.into(),
            ..Default::default()
        }
    }

    pub fn state_path(bot_home: &Path) -> PathBuf {
        bot_home.join(LOOK_AROUND_STATE_REL_PATH)
    }

    pub fn load_from_bot_home(bot_home: &Path, bot_id: &str) -> Result<Self, BuiltinBotError> {
        let path = Self::state_path(bot_home);
        if !path.exists() {
            return Ok(Self::new(bot_id));
        }
        let raw = fs::read_to_string(&path)?;
        let mut parsed: Self = serde_json::from_str(&raw)?;
        if parsed.bot_id.trim().is_empty() {
            parsed.bot_id = bot_id.to_string();
        }
        Ok(parsed)
    }

    pub fn save_to_bot_home(&self, bot_home: &Path) -> Result<(), BuiltinBotError> {
        let path = Self::state_path(bot_home);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let serialized = format!("{}\n", serde_json::to_string_pretty(self)?);
        let tmp_name = format!(
            ".{}.tmp-{}",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("look-around-state"),
            Uuid::new_v4().simple()
        );
        let tmp_path = path.with_file_name(tmp_name);
        fs::write(&tmp_path, serialized)?;
        if let Err(err) = fs::rename(&tmp_path, &path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(BuiltinBotError::Io(err));
        }
        Ok(())
    }

    /// Removes suggestion records whose `expires_at <= now`.
    pub fn prune_expired_suggestions(&mut self, now: DateTime<Utc>) -> usize {
        let before = self.seen_suggestions.len();
        self.seen_suggestions.retain(|entry| {
            DateTime::parse_from_rfc3339(&entry.expires_at)
                .map(|dt| dt.with_timezone(&Utc) > now)
                .unwrap_or(false)
        });
        before.saturating_sub(self.seen_suggestions.len())
    }

    /// Returns `true` if `fingerprint` is still active inside the dedup window at `now`.
    pub fn is_duplicate_suggestion(
        &self,
        fingerprint: &SuggestionFingerprint,
        now: DateTime<Utc>,
    ) -> bool {
        self.seen_suggestions.iter().any(|entry| {
            entry.fingerprint == fingerprint.as_str()
                && DateTime::parse_from_rfc3339(&entry.expires_at)
                    .map(|dt| dt.with_timezone(&Utc) > now)
                    .unwrap_or(false)
        })
    }

    /// Prunes expired fingerprints, filters out already-seen or intra-batch duplicate suggestions,
    /// records the accepted fingerprints with `expires_at = now + dedup_window_secs`, and returns
    /// only the novel suggestions with their computed fingerprints.
    pub fn filter_and_record_suggestions(
        &mut self,
        candidates: Vec<SuggestionCandidate>,
        dedup_window_secs: i64,
        now: DateTime<Utc>,
    ) -> Vec<(SuggestionCandidate, SuggestionFingerprint)> {
        self.prune_expired_suggestions(now);
        let window = Duration::seconds(dedup_window_secs.max(1));
        let now_iso = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let expires_iso = (now + window).to_rfc3339_opts(SecondsFormat::Millis, true);

        let mut active_fps: HashSet<String> = self
            .seen_suggestions
            .iter()
            .map(|entry| entry.fingerprint.clone())
            .collect();

        let mut accepted = Vec::new();
        for candidate in candidates {
            if candidate.title.trim().is_empty() {
                continue;
            }
            let fp = SuggestionFingerprint::compute(&self.bot_id, &candidate);
            if active_fps.insert(fp.as_str().to_string()) {
                self.seen_suggestions.push(SeenSuggestionRecord {
                    fingerprint: fp.as_str().to_string(),
                    title: candidate.title.clone(),
                    seen_at: now_iso.clone(),
                    expires_at: expires_iso.clone(),
                });
                accepted.push((candidate, fp));
            }
        }
        accepted
    }

    /// Resets consecutive failure tracking after a clean read-only inspection pass.
    pub fn record_success(&mut self, now: DateTime<Utc>) {
        self.consecutive_failures = 0;
        self.auto_paused = false;
        self.paused_at = None;
        self.last_error = None;
        self.last_run_at = Some(now.to_rfc3339_opts(SecondsFormat::Millis, true));
    }

    /// Increments consecutive failures and transitions to `AutoPausedNeedsYou` once
    /// `consecutive_failures >= threshold` (default `3`).
    pub fn record_failure(
        &mut self,
        error_message: &str,
        threshold: u32,
        now: DateTime<Utc>,
    ) -> LookAroundFailureOutcome {
        let effective_threshold = threshold.max(1);
        let now_iso = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let cleaned_error = {
            let trimmed = error_message.trim();
            if trimmed.is_empty() {
                "look-around inspection failed".to_string()
            } else {
                trimmed.to_string()
            }
        };

        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.last_error = Some(cleaned_error.clone());
        self.last_run_at = Some(now_iso.clone());

        if self.consecutive_failures >= effective_threshold {
            self.auto_paused = true;
            self.paused_at = Some(now_iso.clone());
            let reason = format!(
                "builtin:look-around auto-paused after {} consecutive failures (last error: {})",
                self.consecutive_failures, cleaned_error
            );
            LookAroundFailureOutcome::AutoPausedNeedsYou {
                consecutive_failures: self.consecutive_failures,
                threshold: effective_threshold,
                reason,
                alert_payload: json!({
                    "kind": "look_around_auto_paused",
                    "automationId": BUILTIN_LOOK_AROUND_ID,
                    "botId": self.bot_id,
                    "consecutiveFailures": self.consecutive_failures,
                    "threshold": effective_threshold,
                    "lastError": cleaned_error,
                    "pausedAt": now_iso,
                }),
            }
        } else {
            LookAroundFailureOutcome::Recorded {
                consecutive_failures: self.consecutive_failures,
                remaining_before_pause: effective_threshold
                    .saturating_sub(self.consecutive_failures),
            }
        }
    }
}

/// One-shot Pulse timer plan to resume a `usage_limit_paused` Bot worker once `reset_at` arrives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimitResumePlan {
    pub rule_id: String,
    pub bot_id: String,
    pub item_id: String,
    pub worker_run_id: String,
    #[serde(default)]
    pub conversation_id: Option<String>,
    pub reset_at: DateTime<Utc>,
    #[serde(default)]
    pub reason: Option<String>,
}

impl UsageLimitResumePlan {
    pub fn rule_id_for_worker(worker_run_id: &str) -> String {
        format!("{USAGE_LIMIT_RESUME_RULE_PREFIX}{worker_run_id}")
    }

    pub fn new(
        bot_id: impl Into<String>,
        item_id: impl Into<String>,
        worker_run_id: impl Into<String>,
        conversation_id: Option<String>,
        reset_at: DateTime<Utc>,
        reason: Option<String>,
    ) -> Self {
        let worker_run_id = worker_run_id.into();
        let rule_id = Self::rule_id_for_worker(&worker_run_id);
        Self {
            rule_id,
            bot_id: bot_id.into(),
            item_id: item_id.into(),
            worker_run_id,
            conversation_id,
            reset_at,
            reason,
        }
    }

    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.reset_at <= now
    }

    /// Builds a validated one-shot (`PulseTemporalSpec::Once`) rule spec for this resume plan.
    pub fn to_pulse_rule_spec(&self) -> PulseRuleSpec {
        let reset_iso = self.reset_at.to_rfc3339_opts(SecondsFormat::Millis, true);
        let prompt_payload = json!({
            "builtin": BUILTIN_USAGE_LIMIT_RESUME_ID,
            "eventTopic": USAGE_LIMIT_RESUME_EVENT_TYPE,
            "botId": self.bot_id,
            "itemId": self.item_id,
            "workerRunId": self.worker_run_id,
            "conversationId": self.conversation_id,
            "resetAt": reset_iso,
            "reason": self.reason,
        });
        PulseRuleSpec {
            name: format!("Usage-Limit Resume ({})", self.worker_run_id),
            description: Some(format!(
                "Auto-resume usage_limit_paused worker `{}` for item `{}` at {}.",
                self.worker_run_id, self.item_id, reset_iso
            )),
            project_id: None,
            workspace_id: None,
            eval_mode: PulseEvalMode::Auto,
            orchestrator: PresetOrchestratorKind::DirectReflex,
            filter: GateFilterAst {
                source_kinds: Vec::new(),
                source_instance_ids: Vec::new(),
                event_types: vec!["time.once.fired".to_string()],
                allowed_actors: Vec::new(),
                conditions: vec![GateFilterCondition::Eq {
                    pointer: "/ruleId".to_string(),
                    value: Value::String(self.rule_id.clone()),
                }],
            },
            temporal: Some(PulseTemporalSpec::Once { fire_at: reset_iso }),
            debounce_ms: 0,
            claim_exclusive: false,
            targets: vec![PulseTargetSpec::Bot {
                member_id: self.bot_id.clone(),
                thread_id: None,
                conversation_scope: BotConversationScope::FixedPrimary,
                mailbox_policy: BotMailboxPolicy::FifoSerial,
                subscribe_thread: false,
                prompt_template: prompt_payload.to_string(),
            }],
            callback: None,
            task_meta: Some(PulseTaskMeta {
                task_kind: Some(PulseTaskKind::FastTask),
                lifecycle_state: Some(PulseTaskLifecycleState::Published),
                bound_rule_template_id: Some(BUILTIN_USAGE_LIMIT_RESUME_ID.to_string()),
                ..Default::default()
            }),
        }
    }
}

/// Returns `(kind, entity_id)` if `rule_id` uses one of the canonical built-in Bot v2 rule prefixes.
pub fn classify_builtin_bot_rule_id(rule_id: &str) -> Option<(BuiltinBotAutomationKind, String)> {
    if let Some(bot_id) = rule_id.strip_prefix(MEMORY_TIDY_UP_RULE_PREFIX)
        && !bot_id.trim().is_empty()
    {
        return Some((BuiltinBotAutomationKind::MemoryTidyUp, bot_id.to_string()));
    }
    if let Some(bot_id) = rule_id.strip_prefix(LOOK_AROUND_RULE_PREFIX)
        && !bot_id.trim().is_empty()
    {
        return Some((BuiltinBotAutomationKind::LookAround, bot_id.to_string()));
    }
    if let Some(worker_id) = rule_id.strip_prefix(USAGE_LIMIT_RESUME_RULE_PREFIX)
        && !worker_id.trim().is_empty()
    {
        return Some((
            BuiltinBotAutomationKind::UsageLimitResume,
            worker_id.to_string(),
        ));
    }
    None
}

/// Classifies a Pulse rule into a typed `BuiltinBotRuleBinding` using its canonical rule ID,
/// `task_meta.bound_rule_template_id`, and Bot target prompt payload.
pub fn classify_builtin_bot_rule(
    rule_id: &str,
    spec: Option<&PulseRuleSpec>,
) -> Option<BuiltinBotRuleBinding> {
    let prompt_meta: Option<Value> = spec.and_then(|s| {
        s.targets.iter().find_map(|target| match target {
            PulseTargetSpec::Bot {
                prompt_template, ..
            } => serde_json::from_str::<Value>(prompt_template).ok(),
            _ => None,
        })
    });
    let target_member_id: Option<&str> = spec.and_then(|s| {
        s.targets.iter().find_map(|target| match target {
            PulseTargetSpec::Bot { member_id, .. } => Some(member_id.as_str()),
            _ => None,
        })
    });

    let kind_from_meta = spec
        .and_then(|s| s.task_meta.as_ref())
        .and_then(|m| m.bound_rule_template_id.as_deref())
        .and_then(BuiltinBotAutomationKind::from_template_id);

    let (kind, id_suffix) = match classify_builtin_bot_rule_id(rule_id) {
        Some((k, suffix)) => (k, Some(suffix)),
        None => (kind_from_meta?, None),
    };

    match kind {
        BuiltinBotAutomationKind::MemoryTidyUp => {
            let bot_id = id_suffix
                .or_else(|| {
                    prompt_meta
                        .as_ref()
                        .and_then(|m| m.get("botId"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .or_else(|| target_member_id.map(str::to_string))?;
            let model_override = prompt_meta
                .as_ref()
                .and_then(|m| m.get("modelOverride"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let dry_run = prompt_meta
                .as_ref()
                .and_then(|m| m.get("dryRun"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Some(BuiltinBotRuleBinding::MemoryTidyUp {
                bot_id,
                model_override,
                dry_run,
            })
        }
        BuiltinBotAutomationKind::LookAround => {
            let bot_id = id_suffix
                .or_else(|| {
                    prompt_meta
                        .as_ref()
                        .and_then(|m| m.get("botId"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .or_else(|| target_member_id.map(str::to_string))?;
            let read_only = prompt_meta
                .as_ref()
                .and_then(|m| m.get("readOnly"))
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let model_override = prompt_meta
                .as_ref()
                .and_then(|m| m.get("modelOverride"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            Some(BuiltinBotRuleBinding::LookAround {
                bot_id,
                read_only,
                model_override,
            })
        }
        BuiltinBotAutomationKind::UsageLimitResume => {
            let worker_run_id = id_suffix.or_else(|| {
                prompt_meta
                    .as_ref()
                    .and_then(|m| m.get("workerRunId"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })?;
            let bot_id = prompt_meta
                .as_ref()
                .and_then(|m| m.get("botId"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| target_member_id.map(str::to_string))
                .unwrap_or_default();
            Some(BuiltinBotRuleBinding::UsageLimitResume {
                bot_id,
                worker_run_id,
            })
        }
    }
}

/// Candidate missed trigger evaluated by [`CoalescedCatchupPlanner`] after machine wake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchupCandidate {
    pub rule_id: String,
    #[serde(default)]
    pub automation_kind: Option<BuiltinBotAutomationKind>,
    pub scheduled_fire_at: DateTime<Utc>,
    pub catch_up_once: bool,
    /// When `true` (e.g. expired one-shot `UsageLimitResume` timers), bypasses the grace window cap
    /// so paused workers always resume after sleep.
    #[serde(default)]
    pub always_catch_up: bool,
    #[serde(default)]
    pub grace_window_secs: Option<i64>,
    #[serde(default)]
    pub is_busy: bool,
}

/// Single coalesced catch-up execution approved for a rule after wake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchupExecution {
    pub rule_id: String,
    #[serde(default)]
    pub automation_kind: Option<BuiltinBotAutomationKind>,
    pub scheduled_fire_at: DateTime<Utc>,
    pub missed_by_secs: i64,
    /// Number of missed triggers coalesced into this single execution (`>= 1`).
    pub coalesced_count: usize,
}

/// Per-rule decision recorded by [`CoalescedCatchupPlanner`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CatchupDisposition {
    ExecuteOnce {
        rule_id: String,
        scheduled_fire_at: DateTime<Utc>,
        missed_by_secs: i64,
        coalesced_count: usize,
    },
    SkippedTooOld {
        rule_id: String,
        scheduled_fire_at: DateTime<Utc>,
        missed_by_secs: i64,
        grace_window_secs: i64,
    },
    SkippedCatchUpDisabled {
        rule_id: String,
        scheduled_fire_at: DateTime<Utc>,
    },
    SkippedBusy {
        rule_id: String,
    },
    SkippedNotDue {
        rule_id: String,
        scheduled_fire_at: DateTime<Utc>,
    },
}

/// Output of [`CoalescedCatchupPlanner::plan`], guaranteeing at most one execution per rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoalescedCatchupPlan {
    pub sleep_duration_secs: Option<u64>,
    pub evaluated_at: DateTime<Utc>,
    pub to_execute: Vec<CatchupExecution>,
    pub skipped: Vec<CatchupDisposition>,
    pub coalesced_missed_slots: usize,
}

/// Merges missed automation triggers accumulated during machine sleep into at most one catch-up
/// execution per rule within a configurable grace window (15m default, 24h for daily cron).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoalescedCatchupPlanner {
    pub default_grace_window_secs: i64,
    pub daily_cron_grace_window_secs: i64,
}

impl Default for CoalescedCatchupPlanner {
    fn default() -> Self {
        Self {
            default_grace_window_secs: DEFAULT_CATCHUP_GRACE_WINDOW_SECS,
            daily_cron_grace_window_secs: DAILY_CRON_CATCHUP_GRACE_WINDOW_SECS,
        }
    }
}

impl CoalescedCatchupPlanner {
    pub fn new(default_grace_window_secs: i64, daily_cron_grace_window_secs: i64) -> Self {
        Self {
            default_grace_window_secs: default_grace_window_secs.max(0),
            daily_cron_grace_window_secs: daily_cron_grace_window_secs.max(0),
        }
    }

    pub fn effective_grace_window_secs(&self, candidate: &CatchupCandidate) -> i64 {
        if let Some(explicit) = candidate.grace_window_secs {
            return explicit.max(0);
        }
        match candidate.automation_kind {
            Some(BuiltinBotAutomationKind::MemoryTidyUp) => self.daily_cron_grace_window_secs,
            _ => self.default_grace_window_secs,
        }
    }

    pub fn plan(
        &self,
        candidates: &[CatchupCandidate],
        sleep_duration_secs: Option<u64>,
        now: DateTime<Utc>,
    ) -> CoalescedCatchupPlan {
        let mut grouped: BTreeMap<&str, Vec<&CatchupCandidate>> = BTreeMap::new();
        for candidate in candidates {
            grouped
                .entry(candidate.rule_id.as_str())
                .or_default()
                .push(candidate);
        }

        let mut to_execute = Vec::new();
        let mut skipped = Vec::new();
        let mut coalesced_missed_slots = 0usize;

        for (rule_id, entries) in grouped {
            let due_entries: Vec<&CatchupCandidate> = entries
                .iter()
                .copied()
                .filter(|c| c.scheduled_fire_at <= now)
                .collect();

            if due_entries.is_empty() {
                if let Some(earliest_future) = entries.iter().min_by_key(|c| c.scheduled_fire_at) {
                    skipped.push(CatchupDisposition::SkippedNotDue {
                        rule_id: rule_id.to_string(),
                        scheduled_fire_at: earliest_future.scheduled_fire_at,
                    });
                }
                continue;
            }

            let coalesced_count = due_entries.len();
            coalesced_missed_slots =
                coalesced_missed_slots.saturating_add(coalesced_count.saturating_sub(1));

            // Pick the most recent missed slot so lateness reflects the freshest missed occurrence.
            let latest = *due_entries
                .iter()
                .max_by_key(|c| c.scheduled_fire_at)
                .expect("due_entries is non-empty");

            if due_entries.iter().any(|c| c.is_busy) {
                skipped.push(CatchupDisposition::SkippedBusy {
                    rule_id: rule_id.to_string(),
                });
                continue;
            }

            if !latest.always_catch_up && !latest.catch_up_once {
                skipped.push(CatchupDisposition::SkippedCatchUpDisabled {
                    rule_id: rule_id.to_string(),
                    scheduled_fire_at: latest.scheduled_fire_at,
                });
                continue;
            }

            let missed_by_secs = (now - latest.scheduled_fire_at).num_seconds().max(0);
            if !latest.always_catch_up {
                let grace_window_secs = self.effective_grace_window_secs(latest);
                if missed_by_secs > grace_window_secs {
                    skipped.push(CatchupDisposition::SkippedTooOld {
                        rule_id: rule_id.to_string(),
                        scheduled_fire_at: latest.scheduled_fire_at,
                        missed_by_secs,
                        grace_window_secs,
                    });
                    continue;
                }
            }

            to_execute.push(CatchupExecution {
                rule_id: rule_id.to_string(),
                automation_kind: latest.automation_kind,
                scheduled_fire_at: latest.scheduled_fire_at,
                missed_by_secs,
                coalesced_count,
            });
        }

        CoalescedCatchupPlan {
            sleep_duration_secs,
            evaluated_at: now,
            to_execute,
            skipped,
            coalesced_missed_slots,
        }
    }
}

/// Converts a stored `PulseRuleView` with temporal schedule into a [`CatchupCandidate`].
pub fn catchup_candidate_from_rule(
    rule: &PulseRuleView,
    is_busy: bool,
) -> Option<CatchupCandidate> {
    if !rule.enabled || rule.draft_only || rule.spec.eval_mode == PulseEvalMode::Off {
        return None;
    }
    let temporal = rule.spec.temporal.as_ref()?;
    let scheduled_fire_at = rule
        .next_fire_at
        .as_deref()
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|dt| dt.with_timezone(&Utc))?;

    let automation_kind = classify_builtin_bot_rule(&rule.id, Some(&rule.spec)).map(|b| b.kind());

    match temporal {
        PulseTemporalSpec::Cron {
            expression,
            catch_up_once,
            ..
        } => {
            let grace_window_secs = if automation_kind
                == Some(BuiltinBotAutomationKind::MemoryTidyUp)
                || is_daily_or_slower_cron(expression)
            {
                Some(DAILY_CRON_CATCHUP_GRACE_WINDOW_SECS)
            } else {
                None
            };
            Some(CatchupCandidate {
                rule_id: rule.id.clone(),
                automation_kind,
                scheduled_fire_at,
                catch_up_once: *catch_up_once,
                always_catch_up: false,
                grace_window_secs,
                is_busy,
            })
        }
        PulseTemporalSpec::Once { .. } => Some(CatchupCandidate {
            rule_id: rule.id.clone(),
            automation_kind,
            scheduled_fire_at,
            catch_up_once: true,
            always_catch_up: true,
            grace_window_secs: None,
            is_busy,
        }),
        PulseTemporalSpec::Interval { skip_if_busy, .. } => Some(CatchupCandidate {
            rule_id: rule.id.clone(),
            automation_kind,
            scheduled_fire_at,
            catch_up_once: true,
            always_catch_up: false,
            grace_window_secs: None,
            is_busy: *skip_if_busy && is_busy,
        }),
        PulseTemporalSpec::InactivitySla { .. } => None,
    }
}

fn is_daily_or_slower_cron(expression: &str) -> bool {
    let fields: Vec<&str> = expression.split_whitespace().collect();
    if fields.len() != 5 {
        return false;
    }
    let hour = fields[1];
    // Fixed hour (no `*` and no `/`) indicates daily or slower cadence (e.g. `0 3 * * *`).
    !hour.contains('*') && !hour.contains('/')
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::validation::validate_rule_spec;

    struct ScratchDir(PathBuf);

    impl ScratchDir {
        fn new(prefix: &str) -> Self {
            let path = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4().simple()));
            fs::create_dir_all(&path).expect("create scratch dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for ScratchDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn memory_tidy_up_template_defaults_and_rule_spec_validate_cleanly() {
        let cfg = MemoryTidyUpAutomationConfig::default_for_bot("bot-alpha");
        assert!(cfg.enabled);
        assert_eq!(cfg.schedule, "0 3 * * *");
        assert!(cfg.catch_up_once);
        assert_eq!(cfg.rule_id(), "builtin:memory-tidy-up:bot-alpha");

        let descriptor = MemoryTidyUpAutomationConfig::file_descriptor();
        assert_eq!(descriptor.automation_id, BUILTIN_MEMORY_TIDY_UP_ID);
        assert_eq!(descriptor.relative_path, "automations/memory-tidy-up.json");
        assert!(descriptor.default_enabled);
        assert!(!descriptor.read_only);
        assert_eq!(
            descriptor.resolve_path(Path::new("/bots/alpha")),
            PathBuf::from("/bots/alpha/automations/memory-tidy-up.json")
        );

        let spec = cfg.to_pulse_rule_spec();
        assert!(
            validate_rule_spec(&spec).is_empty(),
            "memory tidy-up PulseRuleSpec must pass validation"
        );
        let binding = classify_builtin_bot_rule(&cfg.rule_id(), Some(&spec))
            .expect("rule classifies as MemoryTidyUp");
        assert_eq!(
            binding,
            BuiltinBotRuleBinding::MemoryTidyUp {
                bot_id: "bot-alpha".to_string(),
                model_override: None,
                dry_run: false,
            }
        );

        let mut record = cfg.to_automation_record();
        record.schedule = Some("30 4 * * *".to_string());
        record.model_id = Some("claude-sonnet-4-5".to_string());
        record.enabled = false;
        let roundtrip = MemoryTidyUpAutomationConfig::from_automation_record(&record);
        assert!(!roundtrip.enabled);
        assert_eq!(roundtrip.schedule, "30 4 * * *");
        assert_eq!(roundtrip.model_id.as_deref(), Some("claude-sonnet-4-5"));
    }

    #[test]
    fn look_around_template_defaults_disabled_and_enforces_read_only() {
        let cfg = LookAroundAutomationConfig::default_for_bot("bot-beta");
        assert!(!cfg.enabled);
        assert!(cfg.read_only);
        assert_eq!(cfg.max_consecutive_failures, 3);
        assert_eq!(cfg.rule_id(), "builtin:look-around:bot-beta");

        let descriptor = LookAroundAutomationConfig::file_descriptor();
        assert_eq!(descriptor.relative_path, "automations/look-around.json");
        assert!(!descriptor.default_enabled);
        assert!(descriptor.read_only);

        let spec = cfg
            .to_pulse_rule_spec()
            .expect("read-only look-around builds valid spec");
        assert_eq!(spec.eval_mode, PulseEvalMode::Off);
        assert!(validate_rule_spec(&spec).is_empty());

        let mut mutating = cfg.clone();
        mutating.read_only = false;
        let err = mutating
            .execution_context()
            .expect_err("non-read-only look-around must be rejected");
        assert!(matches!(err, BuiltinBotError::ReadOnlyViolation { .. }));
        assert!(mutating.to_pulse_rule_spec().is_err());
    }

    #[test]
    fn suggestion_fingerprint_normalizes_and_dedup_window_expires() {
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 10, 0, 0).unwrap();
        let a = SuggestionCandidate {
            title: "  Update stale PR #42! ".to_string(),
            summary: "CI has been red for 2 days.".to_string(),
            source_ref: Some("github:org/repo#42".to_string()),
            category: Some("PR".to_string()),
        };
        let b = SuggestionCandidate {
            title: "update stale pr 42".to_string(),
            summary: "Different summary text still matches same source_ref".to_string(),
            source_ref: Some("GITHUB:org/repo#42".to_string()),
            category: Some("pr".to_string()),
        };
        let c = SuggestionCandidate {
            title: "Update stale PR #43".to_string(),
            summary: "Different PR".to_string(),
            source_ref: Some("github:org/repo#43".to_string()),
            category: Some("pr".to_string()),
        };

        let fp_a = SuggestionFingerprint::compute("bot-1", &a);
        let fp_b = SuggestionFingerprint::compute("bot-1", &b);
        let fp_c = SuggestionFingerprint::compute("bot-1", &c);
        assert_eq!(fp_a, fp_b);
        assert_ne!(fp_a, fp_c);

        let mut state = LookAroundRuntimeState::new("bot-1");
        let accepted =
            state.filter_and_record_suggestions(vec![a.clone(), b.clone(), c], 3600, now);
        assert_eq!(accepted.len(), 2);
        assert!(state.is_duplicate_suggestion(&fp_a, now + Duration::seconds(1800)));

        // Still deduplicated within 1h window
        let second = state.filter_and_record_suggestions(
            vec![a.clone()],
            3600,
            now + Duration::seconds(1800),
        );
        assert!(second.is_empty());

        // Allowed again once dedup window expires
        let after_expiry =
            state.filter_and_record_suggestions(vec![a], 3600, now + Duration::seconds(3601));
        assert_eq!(after_expiry.len(), 1);
    }

    #[test]
    fn look_around_failure_tracker_auto_pauses_at_three_consecutive_failures_and_persists() {
        let tmp = ScratchDir::new("dimo-look-around-state");
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap();
        let mut state = LookAroundRuntimeState::new("bot-gamma");

        let f1 = state.record_failure("timeout 1", LOOK_AROUND_AUTO_PAUSE_THRESHOLD, now);
        assert_eq!(
            f1,
            LookAroundFailureOutcome::Recorded {
                consecutive_failures: 1,
                remaining_before_pause: 2,
            }
        );
        assert!(!state.auto_paused);

        let f2 = state.record_failure(
            "timeout 2",
            LOOK_AROUND_AUTO_PAUSE_THRESHOLD,
            now + Duration::minutes(1),
        );
        assert_eq!(
            f2,
            LookAroundFailureOutcome::Recorded {
                consecutive_failures: 2,
                remaining_before_pause: 1,
            }
        );
        assert!(!state.auto_paused);

        let f3 = state.record_failure(
            "upstream 503",
            LOOK_AROUND_AUTO_PAUSE_THRESHOLD,
            now + Duration::minutes(2),
        );
        match f3 {
            LookAroundFailureOutcome::AutoPausedNeedsYou {
                consecutive_failures,
                threshold,
                reason,
                alert_payload,
            } => {
                assert_eq!(consecutive_failures, 3);
                assert_eq!(threshold, 3);
                assert!(reason.contains("auto-paused after 3 consecutive failures"));
                assert_eq!(alert_payload["kind"], "look_around_auto_paused");
                assert_eq!(alert_payload["botId"], "bot-gamma");
            }
            other => panic!("expected AutoPausedNeedsYou, got {other:?}"),
        }
        assert!(state.auto_paused);

        state.save_to_bot_home(tmp.path()).unwrap();
        let reloaded = LookAroundRuntimeState::load_from_bot_home(tmp.path(), "bot-gamma").unwrap();
        assert_eq!(reloaded.consecutive_failures, 3);
        assert!(reloaded.auto_paused);

        let mut recovered = reloaded;
        recovered.record_success(now + Duration::minutes(10));
        assert_eq!(recovered.consecutive_failures, 0);
        assert!(!recovered.auto_paused);
        assert!(recovered.last_error.is_none());
    }

    #[test]
    fn usage_limit_resume_plan_builds_valid_once_rule_and_classifies() {
        let reset_at = Utc.with_ymd_and_hms(2026, 11, 30, 15, 30, 0).unwrap();
        let plan = UsageLimitResumePlan::new(
            "bot-ops",
            "item-100",
            "wrk-42",
            Some("conv-99".to_string()),
            reset_at,
            Some("429 quota reset".to_string()),
        );
        assert_eq!(plan.rule_id, "builtin:usage-limit-resume:wrk-42");
        assert!(!plan.is_due(reset_at - Duration::seconds(1)));
        assert!(plan.is_due(reset_at));

        let spec = plan.to_pulse_rule_spec();
        assert!(validate_rule_spec(&spec).is_empty());
        assert!(matches!(
            spec.temporal,
            Some(PulseTemporalSpec::Once { .. })
        ));

        let binding = classify_builtin_bot_rule(&plan.rule_id, Some(&spec))
            .expect("classifies as UsageLimitResume");
        assert_eq!(
            binding,
            BuiltinBotRuleBinding::UsageLimitResume {
                bot_id: "bot-ops".to_string(),
                worker_run_id: "wrk-42".to_string(),
            }
        );
    }

    #[test]
    fn coalesced_catchup_planner_merges_missed_triggers_and_enforces_grace_windows() {
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 9, 0, 0).unwrap();
        let planner = CoalescedCatchupPlanner::default();

        let candidates = vec![
            // Rule A: 3 missed slots within 15m grace window -> coalesced to 1 execution
            CatchupCandidate {
                rule_id: "interval-fast".to_string(),
                automation_kind: None,
                scheduled_fire_at: now - Duration::minutes(12),
                catch_up_once: true,
                always_catch_up: false,
                grace_window_secs: None,
                is_busy: false,
            },
            CatchupCandidate {
                rule_id: "interval-fast".to_string(),
                automation_kind: None,
                scheduled_fire_at: now - Duration::minutes(8),
                catch_up_once: true,
                always_catch_up: false,
                grace_window_secs: None,
                is_busy: false,
            },
            CatchupCandidate {
                rule_id: "interval-fast".to_string(),
                automation_kind: None,
                scheduled_fire_at: now - Duration::minutes(4),
                catch_up_once: true,
                always_catch_up: false,
                grace_window_secs: None,
                is_busy: false,
            },
            // Rule B: memory tidy-up missed 6 hours ago -> within 24h daily grace window -> executes once
            CatchupCandidate {
                rule_id: "builtin:memory-tidy-up:bot-1".to_string(),
                automation_kind: Some(BuiltinBotAutomationKind::MemoryTidyUp),
                scheduled_fire_at: now - Duration::hours(6),
                catch_up_once: true,
                always_catch_up: false,
                grace_window_secs: None,
                is_busy: false,
            },
            // Rule C: fast rule missed 40 minutes ago -> outside 15m grace window -> skipped too old
            CatchupCandidate {
                rule_id: "stale-fast".to_string(),
                automation_kind: None,
                scheduled_fire_at: now - Duration::minutes(40),
                catch_up_once: true,
                always_catch_up: false,
                grace_window_secs: None,
                is_busy: false,
            },
            // Rule D: catch_up_once disabled -> skipped
            CatchupCandidate {
                rule_id: "no-catchup".to_string(),
                automation_kind: None,
                scheduled_fire_at: now - Duration::minutes(2),
                catch_up_once: false,
                always_catch_up: false,
                grace_window_secs: None,
                is_busy: false,
            },
            // Rule E: usage limit resume expired 5 hours ago -> always_catch_up bypasses 15m window
            CatchupCandidate {
                rule_id: "builtin:usage-limit-resume:wrk-1".to_string(),
                automation_kind: Some(BuiltinBotAutomationKind::UsageLimitResume),
                scheduled_fire_at: now - Duration::hours(5),
                catch_up_once: true,
                always_catch_up: true,
                grace_window_secs: None,
                is_busy: false,
            },
            // Rule F: busy rule -> skipped busy
            CatchupCandidate {
                rule_id: "busy-rule".to_string(),
                automation_kind: None,
                scheduled_fire_at: now - Duration::minutes(1),
                catch_up_once: true,
                always_catch_up: false,
                grace_window_secs: None,
                is_busy: true,
            },
        ];

        let plan = planner.plan(&candidates, Some(3600), now);
        assert_eq!(plan.sleep_duration_secs, Some(3600));
        assert_eq!(plan.coalesced_missed_slots, 2);
        assert_eq!(plan.to_execute.len(), 3);

        let fast_exec = plan
            .to_execute
            .iter()
            .find(|e| e.rule_id == "interval-fast")
            .expect("interval-fast executes once");
        assert_eq!(fast_exec.coalesced_count, 3);
        assert_eq!(fast_exec.missed_by_secs, 4 * 60);

        assert!(
            plan.to_execute
                .iter()
                .any(|e| e.rule_id == "builtin:memory-tidy-up:bot-1")
        );
        assert!(
            plan.to_execute
                .iter()
                .any(|e| e.rule_id == "builtin:usage-limit-resume:wrk-1")
        );

        assert!(plan.skipped.iter().any(|d| matches!(
            d,
            CatchupDisposition::SkippedTooOld { rule_id, .. } if rule_id == "stale-fast"
        )));
        assert!(plan.skipped.iter().any(|d| matches!(
            d,
            CatchupDisposition::SkippedCatchUpDisabled { rule_id, .. } if rule_id == "no-catchup"
        )));
        assert!(plan.skipped.iter().any(|d| matches!(
            d,
            CatchupDisposition::SkippedBusy { rule_id } if rule_id == "busy-rule"
        )));
    }
}
