use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use chrono::{DateTime, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

#[path = "../native_token_usage.rs"]
mod native_token_usage;

/// Bump when a vendor parser starts emitting fields older rows do not have.
/// Files stamped with a lower generation are read once more, then skipped.
pub const VENDOR_USAGE_SCAN_GENERATION: i64 = 2;

// ============= Type Definitions =============

/// Optional token breakdown. `None` means the source did not provide the field
/// (ADR-0058 / ADR-0075). Never treat missing as zero.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export)]
pub struct ProjectUsageTokenCounts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<i64>,
}

/// Dual ledger: protocol is attribution; vendor_log is a breakdown supplement.
/// The two sources are never summed.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS, PartialEq)]
#[ts(export)]
pub struct ProjectUsageSourcedTokens {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<ProjectUsageTokenCounts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_log: Option<ProjectUsageTokenCounts>,
    pub sources_disagree: bool,
}

/// Backward-compatible alias used by daily charts. Fields stay optional.
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export)]
pub struct ProjectUsageUsageData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageDailyUsage {
    pub date: String,
    pub sessions: i64,
    pub tokens: ProjectUsageSourcedTokens,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    pub models_used: Vec<String>,
    /// Usage-bearing turns. Missing when no transcript reported a turn count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turns: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageModelUsage {
    pub model: String,
    pub session_count: i64,
    pub tokens: ProjectUsageSourcedTokens,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageFolderUsage {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub session_count: i64,
    pub tokens: ProjectUsageSourcedTokens,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageAgentUsage {
    pub agent_id: String,
    pub session_count: i64,
    pub tokens: ProjectUsageSourcedTokens,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageSessionSummary {
    pub session_id: String,
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub timestamp: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub tokens: ProjectUsageSourcedTokens,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_used: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window_max: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_session_id: Option<String>,
    /// Usage-bearing turns from a transcript. Missing when none was counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turns: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageWeekData {
    pub sessions: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageTrends {
    pub sessions: f64,
    pub cost: f64,
    pub tokens: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageWeeklyComparison {
    pub current_week: ProjectUsageWeekData,
    pub last_week: ProjectUsageWeekData,
    pub trends: ProjectUsageTrends,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageProviderStatus {
    pub provider: String,
    pub success: bool,
    pub error: Option<String>,
    pub sessions_scanned: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ProjectUsageStatistics {
    pub scope: String,
    pub project_id: String,
    pub project_name: String,
    pub total_sessions: i64,
    pub total_tokens: ProjectUsageSourcedTokens,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_estimated_cost: Option<f64>,
    pub sessions: Vec<ProjectUsageSessionSummary>,
    pub daily_usage: Vec<ProjectUsageDailyUsage>,
    pub weekly_comparison: ProjectUsageWeeklyComparison,
    pub by_model: Vec<ProjectUsageModelUsage>,
    pub by_folder: Vec<ProjectUsageFolderUsage>,
    pub by_agent: Vec<ProjectUsageAgentUsage>,
    pub provider_status: Vec<ProjectUsageProviderStatus>,
    pub unattributed_vendor_sessions: i64,
    pub last_updated: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing_notice: Option<String>,
}

/// Vendor-log breakdown keyed by the vendor's session id (aligned later by
/// `sessions.external_session_id`, never by path).
#[derive(Debug, Clone)]
pub struct VendorLogUsage {
    pub external_session_id: String,
    pub timestamp: i64,
    pub model: String,
    pub tokens: ProjectUsageTokenCounts,
    pub cost: Option<f64>,
    pub summary: Option<String>,
    pub provider: String,
    pub turns: Option<i64>,
}

/// Local directories that hold vendor transcripts.
#[derive(Debug, Clone, Default)]
pub struct VendorLogRoots {
    pub claude_projects: Option<PathBuf>,
    pub codex_sessions: Option<PathBuf>,
    pub grok_sessions: Option<PathBuf>,
    pub acp_transcripts: Option<PathBuf>,
    pub kimi_sessions: Option<PathBuf>,
    pub qoder_projects: Option<PathBuf>,
    pub codebuddy_projects: Option<PathBuf>,
    pub muse_sessions: Option<PathBuf>,
}

impl VendorLogRoots {
    pub fn local() -> Self {
        Self {
            claude_projects: env_or_home("CLAUDE_CONFIG_DIR", ".claude")
                .map(|root| root.join("projects")),
            codex_sessions: env_or_home("CODEX_HOME", ".codex").map(|root| root.join("sessions")),
            grok_sessions: agents::grok_home_dir().map(|home| home.join("sessions")),
            acp_transcripts: Some(agents::acp_transcript::dimo_acp_transcripts_root()),
            kimi_sessions: env_or_home("KIMI_CODE_HOME", ".kimi-code")
                .map(|root| root.join("sessions")),
            qoder_projects: env_or_home("QODER_CONFIG_DIR", ".qoder")
                .map(|root| root.join("projects")),
            codebuddy_projects: env_or_home("CODEBUDDY_CONFIG_DIR", ".codebuddy")
                .map(|root| root.join("projects")),
            muse_sessions: env_or_home("XDG_DATA_HOME", ".local/share")
                .map(|root| root.join("muse").join("sessions")),
        }
    }
}

fn env_or_home(env_key: &str, relative: &str) -> Option<PathBuf> {
    if let Some(value) = std::env::var_os(env_key)
        && !value.is_empty()
    {
        return Some(PathBuf::from(value));
    }
    dirs::home_dir().map(|home| home.join(relative))
}

/// One jsonl that changed (or was seen for the first time) during an incremental scan.
#[derive(Debug, Clone)]
pub struct VendorLogFileUpdate {
    pub path: String,
    pub provider: String,
    pub mtime_ms: i64,
    pub size: i64,
    pub session: Option<VendorLogUsage>,
}

/// Result of walking vendor log directories against stored file stamps.
#[derive(Debug, Clone, Default)]
pub struct VendorLogScan {
    pub updates: Vec<VendorLogFileUpdate>,
    pub live_paths: Vec<String>,
    pub successful_providers: Vec<String>,
    pub provider_status: Vec<ProjectUsageProviderStatus>,
}

// ============= Internal Types =============

#[derive(Default, Clone, Copy)]
struct UsageTotals {
    input: i64,
    cached: i64,
    output: i64,
}

#[derive(Default, Clone, Copy)]
struct CostRates {
    input: f64,
    output: f64,
    cache_write: f64,
    cache_read: f64,
}

fn model_matches(model: &str, candidates: &[&str]) -> bool {
    let model_lower = model.to_lowercase();
    candidates
        .iter()
        .any(|candidate| model_lower.contains(candidate))
}

// ============= Cost Calculation =============

fn has_token_counts(usage: &ProjectUsageTokenCounts) -> bool {
    usage.total_tokens.is_some()
        || usage.input_tokens.is_some()
        || usage.output_tokens.is_some()
        || usage.cache_write_tokens.is_some()
        || usage.cache_read_tokens.is_some()
}

fn calculate_usage_cost(usage: &ProjectUsageTokenCounts, rates: CostRates) -> Option<f64> {
    if let (Some(input), Some(output)) = (usage.input_tokens, usage.output_tokens) {
        let cache_write = usage.cache_write_tokens.unwrap_or(0);
        let cache_read = usage.cache_read_tokens.unwrap_or(0);
        let input_cost = (input as f64 / 1_000_000.0) * rates.input;
        let output_cost = (output as f64 / 1_000_000.0) * rates.output;
        let cache_write_cost = (cache_write as f64 / 1_000_000.0) * rates.cache_write;
        let cache_read_cost = (cache_read as f64 / 1_000_000.0) * rates.cache_read;
        return Some(input_cost + output_cost + cache_write_cost + cache_read_cost);
    }
    let total = usage.total_tokens?;
    Some((total as f64 / 1_000_000.0) * rates.input)
}

fn openai_cost_rates(model: &str) -> CostRates {
    if model_matches(model, &["gpt-6.1-sol", "gpt-6-sol", "gpt-6.1", "gpt-6"]) {
        return CostRates {
            input: 2.0,
            output: 10.0,
            cache_write: 2.5,
            cache_read: 0.10,
        };
    }

    if model_matches(model, &["gpt-5.6-sol", "gpt-5.6", "gpt-5-6"]) {
        return CostRates {
            input: 4.0,
            output: 20.0,
            cache_write: 5.0,
            cache_read: 0.40,
        };
    }

    if model_matches(model, &["gpt-5.5", "gpt-5-5"]) {
        return CostRates {
            input: 5.0,
            output: 30.0,
            cache_write: 0.0,
            cache_read: 0.50,
        };
    }

    if model_matches(model, &["gpt-5.4-mini"]) {
        return CostRates {
            input: 0.75,
            output: 4.50,
            cache_write: 0.0,
            cache_read: 0.075,
        };
    }

    if model_matches(model, &["gpt-5.4-nano"]) {
        return CostRates {
            input: 0.20,
            output: 1.25,
            cache_write: 0.0,
            cache_read: 0.02,
        };
    }

    if model_matches(model, &["gpt-5.4", "gpt-5-4"]) {
        return CostRates {
            input: 2.5,
            output: 15.0,
            cache_write: 0.0,
            cache_read: 0.25,
        };
    }

    if model_matches(model, &["gpt-5.2-pro"]) {
        return CostRates {
            input: 21.0,
            output: 168.0,
            cache_write: 0.0,
            cache_read: 0.0,
        };
    }

    if model_matches(model, &["gpt-5-pro"]) {
        return CostRates {
            input: 15.0,
            output: 120.0,
            cache_write: 0.0,
            cache_read: 0.0,
        };
    }

    if model_matches(model, &["gpt-5.2", "gpt-5.2-chat", "gpt-5.2-codex"]) {
        return CostRates {
            input: 1.75,
            output: 14.0,
            cache_write: 0.0,
            cache_read: 0.175,
        };
    }

    if model_matches(model, &["gpt-5.1-codex-mini", "gpt-5-mini"]) {
        return CostRates {
            input: 0.25,
            output: 2.0,
            cache_write: 0.0,
            cache_read: 0.025,
        };
    }

    if model_matches(model, &["gpt-5-nano"]) {
        return CostRates {
            input: 0.05,
            output: 0.40,
            cache_write: 0.0,
            cache_read: 0.005,
        };
    }

    if model_matches(
        model,
        &[
            "gpt-5.1",
            "gpt-5.1-chat",
            "gpt-5.1-codex-max",
            "gpt-5.1-codex",
            "gpt-5-codex",
            "gpt-5-chat",
            "gpt-5",
        ],
    ) {
        return CostRates {
            input: 1.25,
            output: 10.0,
            cache_write: 0.0,
            cache_read: 0.125,
        };
    }

    if model_matches(model, &["codex-mini-latest"]) {
        return CostRates {
            input: 1.50,
            output: 6.0,
            cache_write: 0.0,
            cache_read: 0.375,
        };
    }

    CostRates {
        input: 3.0,
        output: 15.0,
        cache_write: 0.0,
        cache_read: 0.30,
    }
}

fn claude_cost_rates(model: &str) -> CostRates {
    if model_matches(
        model,
        &[
            "claude-opus-5",
            "opus-5",
            "claude-opus-4-6",
            "claude-opus-4.6",
            "opus-4-6",
            "opus-4.6",
        ],
    ) {
        return CostRates {
            input: 5.0,
            output: 25.0,
            cache_write: 6.25,
            cache_read: 0.50,
        };
    }

    if model_matches(
        model,
        &[
            "claude-opus-4-1",
            "claude-opus-4.1",
            "claude-opus-4",
            "claude-opus-3",
            "opus-4-1",
            "opus-4",
            "opus-3",
        ],
    ) {
        return CostRates {
            input: 15.0,
            output: 75.0,
            cache_write: 18.75,
            cache_read: 1.50,
        };
    }

    if model_matches(
        model,
        &[
            "claude-sonnet-5",
            "sonnet-5",
            "claude-sonnet-4-6",
            "claude-sonnet-4.6",
            "claude-sonnet-4-5",
            "claude-sonnet-4.5",
            "claude-sonnet-4",
            "claude-3-7-sonnet",
            "claude-3-5-sonnet",
            "sonnet-4-6",
            "sonnet-4-5",
            "sonnet-4",
            "sonnet-3.7",
            "sonnet-3-7",
            "sonnet-3.5",
            "sonnet-3-5",
        ],
    ) {
        return CostRates {
            input: 3.0,
            output: 15.0,
            cache_write: 3.75,
            cache_read: 0.30,
        };
    }

    if model_matches(
        model,
        &[
            "claude-haiku-4-5",
            "claude-haiku-4.5",
            "haiku-4-5",
            "haiku-4.5",
        ],
    ) {
        return CostRates {
            input: 1.0,
            output: 5.0,
            cache_write: 1.25,
            cache_read: 0.10,
        };
    }

    if model_matches(model, &["claude-3-5-haiku", "haiku-3.5", "haiku-3-5"]) {
        return CostRates {
            input: 0.80,
            output: 4.0,
            cache_write: 1.0,
            cache_read: 0.08,
        };
    }

    if model_matches(model, &["claude-3-haiku", "haiku-3"]) {
        return CostRates {
            input: 0.25,
            output: 1.25,
            cache_write: 0.30,
            cache_read: 0.03,
        };
    }

    CostRates {
        input: 3.0,
        output: 15.0,
        cache_write: 3.75,
        cache_read: 0.30,
    }
}

fn grok_cost_rates(model: &str) -> CostRates {
    if model_matches(
        model,
        &[
            "grok-4-fast",
            "grok-4-1-fast",
            "grok-4.1-fast",
            "grok-code-fast",
        ],
    ) {
        return CostRates {
            input: 0.20,
            output: 0.50,
            cache_write: 0.0,
            cache_read: 0.05,
        };
    }

    if model_matches(model, &["grok-4.3", "grok-4-3", "grok-4.20", "grok-4-20"]) {
        return CostRates {
            input: 1.25,
            output: 2.50,
            cache_write: 0.0,
            cache_read: 0.20,
        };
    }

    if model_matches(
        model,
        &[
            "grok-4.7", "grok-4-7", "grok-4.6", "grok-4-6", "grok-4.5", "grok-4-5",
        ],
    ) {
        return CostRates {
            input: 2.00,
            output: 6.00,
            cache_write: 0.0,
            cache_read: 0.50,
        };
    }

    if model_matches(model, &["grok-build"]) {
        return CostRates {
            input: 1.00,
            output: 2.00,
            cache_write: 0.0,
            cache_read: 0.20,
        };
    }

    if model_matches(model, &["grok-3-mini", "grok-2-mini"]) {
        return CostRates {
            input: 0.30,
            output: 0.50,
            cache_write: 0.0,
            cache_read: 0.075,
        };
    }

    CostRates {
        input: 3.00,
        output: 15.00,
        cache_write: 0.0,
        cache_read: 0.75,
    }
}

fn gemini_cost_rates(model: &str) -> CostRates {
    if model_matches(model, &["flash"]) {
        return CostRates {
            input: 0.30,
            output: 2.50,
            cache_write: 0.0,
            cache_read: 0.03,
        };
    }
    CostRates {
        input: 1.25,
        output: 10.00,
        cache_write: 0.0,
        cache_read: 0.125,
    }
}

// ============= Statistics Builder =============

pub fn build_project_usage_statistics(
    scope: String,
    project_id: String,
    project_name: String,
    mut sessions: Vec<ProjectUsageSessionSummary>,
    provider_status: Vec<ProjectUsageProviderStatus>,
    unattributed_vendor_sessions: i64,
    now_ms: i64,
) -> ProjectUsageStatistics {
    let mut total_protocol = AccumulatedTokens::default();
    let mut total_vendor = AccumulatedTokens::default();
    let mut estimated_cost: Option<f64> = None;
    let mut vendor_estimated_cost: Option<f64> = None;
    let mut daily_map: HashMap<String, DailyAccumulator> = HashMap::new();
    let mut model_map: HashMap<String, DimensionAccumulator> = HashMap::new();
    let mut folder_map: HashMap<String, DimensionAccumulator> = HashMap::new();
    let mut agent_map: HashMap<String, DimensionAccumulator> = HashMap::new();
    let one_week_ago = now_ms - 7 * 24 * 60 * 60 * 1000;
    let two_weeks_ago = now_ms - 14 * 24 * 60 * 60 * 1000;
    let mut current_week = ProjectUsageWeekData::default();
    let mut last_week = ProjectUsageWeekData::default();

    for session in &mut sessions {
        if session.cost.is_none() {
            session.cost = preferred_counts(&session.tokens)
                .and_then(|tokens| vendor_cost_for_model(session.model.as_deref(), tokens));
        }
    }

    for session in &sessions {
        add_optional_tokens(&mut total_protocol, session.tokens.protocol.as_ref());
        add_optional_tokens(&mut total_vendor, session.tokens.vendor_log.as_ref());
        add_optional_cost(&mut estimated_cost, session.cost);
        add_optional_cost(
            &mut vendor_estimated_cost,
            session
                .tokens
                .vendor_log
                .as_ref()
                .and_then(|tokens| vendor_cost_for_model(session.model.as_deref(), tokens))
                .or(session.cost),
        );

        let day_key =
            day_key_for_timestamp_ms(session.timestamp).unwrap_or_else(|| "1970-01-01".to_string());
        let daily = daily_map
            .entry(day_key.clone())
            .or_insert_with(|| DailyAccumulator {
                date: day_key.clone(),
                ..DailyAccumulator::default()
            });
        daily.sessions += 1;
        add_optional_tokens(&mut daily.protocol, session.tokens.protocol.as_ref());
        add_optional_tokens(&mut daily.vendor, session.tokens.vendor_log.as_ref());
        add_optional_cost(&mut daily.cost, session.cost);
        if let Some(turns) = session.turns {
            daily.turns = Some(daily.turns.unwrap_or(0).saturating_add(turns));
            daily.turns_reported = true;
        }
        if let Some(model) = session.model.as_deref().and_then(concrete_model_id)
            && !daily.models_used.iter().any(|existing| existing == &model)
        {
            daily.models_used.push(model);
        }

        let model_key = session
            .model
            .as_deref()
            .and_then(concrete_model_id)
            .unwrap_or_else(|| "unprovided".to_string());
        accumulate_dimension(
            &mut model_map,
            &model_key,
            session.tokens.protocol.as_ref(),
            session.tokens.vendor_log.as_ref(),
            session.cost,
        );

        accumulate_dimension(
            &mut folder_map,
            &session.workspace_id,
            session.tokens.protocol.as_ref(),
            session.tokens.vendor_log.as_ref(),
            session.cost,
        );
        folder_map
            .entry(session.workspace_id.clone())
            .or_default()
            .folder
            .clone_from(&session.folder);

        let agent_key = session
            .agent_id
            .clone()
            .unwrap_or_else(|| "unprovided".to_string());
        accumulate_dimension(
            &mut agent_map,
            &agent_key,
            session.tokens.protocol.as_ref(),
            session.tokens.vendor_log.as_ref(),
            session.cost,
        );

        if session.timestamp >= one_week_ago {
            current_week.sessions += 1;
            add_optional_cost(&mut current_week.cost, session.cost);
            add_optional_i64(&mut current_week.tokens, preferred_total(&session.tokens));
        } else if session.timestamp >= two_weeks_ago {
            last_week.sessions += 1;
            add_optional_cost(&mut last_week.cost, session.cost);
            add_optional_i64(&mut last_week.tokens, preferred_total(&session.tokens));
        }
    }

    let mut daily_usage: Vec<ProjectUsageDailyUsage> = daily_map
        .into_values()
        .map(|daily| ProjectUsageDailyUsage {
            date: daily.date,
            sessions: daily.sessions,
            tokens: sourced_from_accumulated(&daily.protocol, &daily.vendor),
            cost: daily.cost,
            models_used: daily.models_used,
            turns: daily.turns_reported.then_some(daily.turns.unwrap_or(0)),
        })
        .collect();
    daily_usage.sort_by(|a, b| a.date.cmp(&b.date));

    let mut by_model: Vec<ProjectUsageModelUsage> = model_map
        .into_iter()
        .map(|(model, acc)| ProjectUsageModelUsage {
            model,
            session_count: acc.sessions,
            tokens: sourced_from_accumulated(&acc.protocol, &acc.vendor),
            cost: acc.cost,
        })
        .collect();
    by_model.sort_by(|a, b| optional_cost_cmp(b.cost, a.cost));

    let mut by_folder: Vec<ProjectUsageFolderUsage> = folder_map
        .into_iter()
        .map(|(workspace_id, acc)| ProjectUsageFolderUsage {
            workspace_id,
            folder: acc.folder,
            session_count: acc.sessions,
            tokens: sourced_from_accumulated(&acc.protocol, &acc.vendor),
            cost: acc.cost,
        })
        .collect();
    by_folder.sort_by(|a, b| b.session_count.cmp(&a.session_count));

    let mut by_agent: Vec<ProjectUsageAgentUsage> = agent_map
        .into_iter()
        .map(|(agent_id, acc)| ProjectUsageAgentUsage {
            agent_id,
            session_count: acc.sessions,
            tokens: sourced_from_accumulated(&acc.protocol, &acc.vendor),
            cost: acc.cost,
        })
        .collect();
    by_agent.sort_by(|a, b| b.session_count.cmp(&a.session_count));

    ProjectUsageStatistics {
        scope,
        project_id,
        project_name,
        total_sessions: sessions.len() as i64,
        total_tokens: sourced_from_accumulated(&total_protocol, &total_vendor),
        estimated_cost,
        vendor_estimated_cost,
        sessions,
        daily_usage,
        weekly_comparison: ProjectUsageWeeklyComparison {
            current_week: current_week.clone(),
            last_week: last_week.clone(),
            trends: ProjectUsageTrends {
                sessions: calculate_trend(current_week.sessions as f64, last_week.sessions as f64),
                cost: calculate_trend(
                    current_week.cost.unwrap_or(0.0),
                    last_week.cost.unwrap_or(0.0),
                ),
                tokens: calculate_trend(
                    current_week.tokens.unwrap_or(0) as f64,
                    last_week.tokens.unwrap_or(0) as f64,
                ),
            },
        },
        by_model,
        by_folder,
        by_agent,
        provider_status,
        unattributed_vendor_sessions,
        last_updated: now_ms,
        pricing_notice: None,
    }
}

#[derive(Default, Clone)]
struct AccumulatedTokens {
    input: Option<i64>,
    output: Option<i64>,
    cache_write: Option<i64>,
    cache_read: Option<i64>,
    total: Option<i64>,
}

#[derive(Default, Clone)]
struct DailyAccumulator {
    date: String,
    sessions: i64,
    protocol: AccumulatedTokens,
    vendor: AccumulatedTokens,
    cost: Option<f64>,
    models_used: Vec<String>,
    turns: Option<i64>,
    turns_reported: bool,
}

#[derive(Default, Clone)]
struct DimensionAccumulator {
    sessions: i64,
    protocol: AccumulatedTokens,
    vendor: AccumulatedTokens,
    cost: Option<f64>,
    folder: Option<String>,
}

fn accumulate_dimension(
    map: &mut HashMap<String, DimensionAccumulator>,
    key: &str,
    protocol: Option<&ProjectUsageTokenCounts>,
    vendor: Option<&ProjectUsageTokenCounts>,
    cost: Option<f64>,
) {
    let entry = map.entry(key.to_string()).or_default();
    entry.sessions += 1;
    add_optional_tokens(&mut entry.protocol, protocol);
    add_optional_tokens(&mut entry.vendor, vendor);
    add_optional_cost(&mut entry.cost, cost);
}

fn add_optional_tokens(target: &mut AccumulatedTokens, usage: Option<&ProjectUsageTokenCounts>) {
    let Some(usage) = usage else {
        return;
    };
    add_optional_i64(&mut target.input, usage.input_tokens);
    add_optional_i64(&mut target.output, usage.output_tokens);
    add_optional_i64(&mut target.cache_write, usage.cache_write_tokens);
    add_optional_i64(&mut target.cache_read, usage.cache_read_tokens);
    add_optional_i64(&mut target.total, usage.total_tokens);
}

fn add_optional_i64(target: &mut Option<i64>, value: Option<i64>) {
    if let Some(value) = value {
        *target = Some(target.unwrap_or(0).saturating_add(value));
    }
}

fn add_optional_cost(target: &mut Option<f64>, value: Option<f64>) {
    if let Some(value) = value {
        *target = Some(target.unwrap_or(0.0) + value);
    }
}

fn sourced_from_accumulated(
    protocol: &AccumulatedTokens,
    vendor: &AccumulatedTokens,
) -> ProjectUsageSourcedTokens {
    let protocol = finish_accumulated(protocol);
    let vendor_log = finish_accumulated(vendor);
    ProjectUsageSourcedTokens {
        sources_disagree: tokens_disagree(protocol.as_ref(), vendor_log.as_ref()),
        protocol,
        vendor_log,
    }
}

fn finish_accumulated(acc: &AccumulatedTokens) -> Option<ProjectUsageTokenCounts> {
    if acc.input.is_none()
        && acc.output.is_none()
        && acc.cache_write.is_none()
        && acc.cache_read.is_none()
        && acc.total.is_none()
    {
        return None;
    }
    Some(ProjectUsageTokenCounts {
        input_tokens: acc.input,
        output_tokens: acc.output,
        cache_write_tokens: acc.cache_write,
        cache_read_tokens: acc.cache_read,
        total_tokens: acc.total.or_else(|| match (acc.input, acc.output) {
            (Some(input), Some(output)) => Some(
                input
                    .saturating_add(output)
                    .saturating_add(acc.cache_write.unwrap_or(0))
                    .saturating_add(acc.cache_read.unwrap_or(0)),
            ),
            _ => None,
        }),
    })
}

fn tokens_disagree(
    protocol: Option<&ProjectUsageTokenCounts>,
    vendor: Option<&ProjectUsageTokenCounts>,
) -> bool {
    match (
        protocol.and_then(|tokens| tokens.total_tokens),
        vendor.and_then(|tokens| tokens.total_tokens),
    ) {
        (Some(left), Some(right)) => left != right,
        _ => false,
    }
}

pub fn concrete_model_id(model: &str) -> Option<String> {
    let trimmed = model.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("unprovided")
        || agents::is_unresolved_model_alias(trimmed)
    {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn preferred_counts(tokens: &ProjectUsageSourcedTokens) -> Option<&ProjectUsageTokenCounts> {
    tokens
        .vendor_log
        .as_ref()
        .filter(|counts| has_token_counts(counts))
        .or_else(|| {
            tokens
                .protocol
                .as_ref()
                .filter(|counts| has_token_counts(counts))
        })
        .or(tokens.protocol.as_ref())
        .or(tokens.vendor_log.as_ref())
}

pub fn preferred_total(tokens: &ProjectUsageSourcedTokens) -> Option<i64> {
    preferred_counts(tokens).and_then(|counts| counts.total_tokens)
}

fn optional_cost_cmp(left: Option<f64>, right: Option<f64>) -> std::cmp::Ordering {
    left.unwrap_or(f64::MIN)
        .total_cmp(&right.unwrap_or(f64::MIN))
}

fn vendor_cost_for_model(model: Option<&str>, tokens: &ProjectUsageTokenCounts) -> Option<f64> {
    let model = model?;
    if model_matches(model, &["claude", "sonnet", "opus", "haiku"]) {
        return calculate_usage_cost(tokens, claude_cost_rates(model));
    }
    if model_matches(model, &["gpt", "codex", "o1", "o3", "o4"]) {
        return calculate_usage_cost(tokens, openai_cost_rates(model));
    }
    if model_matches(model, &["grok"]) {
        return calculate_usage_cost(tokens, grok_cost_rates(model));
    }
    if model_matches(model, &["gemini"]) {
        return calculate_usage_cost(tokens, gemini_cost_rates(model));
    }
    if model_matches(model, &["deepseek"]) {
        return calculate_usage_cost(
            tokens,
            CostRates {
                input: 0.28,
                output: 0.42,
                cache_write: 0.0,
                cache_read: 0.028,
            },
        );
    }
    if model_matches(model, &["kimi", "moonshot"]) {
        return calculate_usage_cost(
            tokens,
            CostRates {
                input: 0.60,
                output: 2.50,
                cache_write: 0.0,
                cache_read: 0.10,
            },
        );
    }
    if model_matches(model, &["glm"]) {
        return calculate_usage_cost(
            tokens,
            CostRates {
                input: 0.60,
                output: 2.20,
                cache_write: 0.0,
                cache_read: 0.11,
            },
        );
    }
    if model_matches(model, &["minimax"]) {
        return calculate_usage_cost(
            tokens,
            CostRates {
                input: 0.30,
                output: 1.20,
                cache_write: 0.375,
                cache_read: 0.03,
            },
        );
    }
    if model_matches(model, &["qwen"]) {
        return calculate_usage_cost(
            tokens,
            CostRates {
                input: 0.40,
                output: 1.20,
                cache_write: 0.0,
                cache_read: 0.04,
            },
        );
    }
    None
}

fn remember_vendor<'a>(
    index: &mut HashMap<String, &'a VendorLogUsage>,
    key: String,
    vendor: &'a VendorLogUsage,
) {
    match index.get(&key) {
        Some(existing) if has_token_counts(&existing.tokens) => {}
        _ => {
            index.insert(key, vendor);
        }
    }
}

fn lookup_vendor<'a>(
    index: &HashMap<String, &'a VendorLogUsage>,
    id: &str,
) -> Option<&'a VendorLogUsage> {
    index
        .get(id)
        .copied()
        .or_else(|| uuid_suffix(id).and_then(|uuid| index.get(&uuid).copied()))
}

pub fn align_vendor_usage(
    sessions: &mut [ProjectUsageSessionSummary],
    vendor_logs: &[VendorLogUsage],
) -> i64 {
    let mut by_external: HashMap<String, &VendorLogUsage> = HashMap::new();
    for vendor in vendor_logs {
        remember_vendor(&mut by_external, vendor.external_session_id.clone(), vendor);
        if let Some(uuid) = uuid_suffix(&vendor.external_session_id) {
            remember_vendor(&mut by_external, uuid, vendor);
        }
    }

    let mut attributed = HashSet::new();
    for session in sessions.iter_mut() {
        let vendor = session
            .external_session_id
            .as_deref()
            .and_then(|external_id| lookup_vendor(&by_external, external_id))
            .or_else(|| lookup_vendor(&by_external, &session.session_id));
        let Some(vendor) = vendor else {
            continue;
        };
        attributed.insert(vendor.external_session_id.clone());
        if let Some(model) = concrete_model_id(&vendor.model) {
            let replace = session
                .model
                .as_deref()
                .is_none_or(|current| concrete_model_id(current).is_none());
            if replace {
                session.model = Some(model);
            }
        }
        if session.turns.is_none() {
            session.turns = vendor.turns;
        }
        if session.summary.is_none() {
            session.summary = vendor.summary.clone();
        }
        if has_token_counts(&vendor.tokens) {
            session.tokens.vendor_log = Some(vendor.tokens.clone());
        }
        session.tokens.sources_disagree = tokens_disagree(
            session.tokens.protocol.as_ref(),
            session.tokens.vendor_log.as_ref(),
        );
        if session.cost.is_none() {
            session.cost = vendor.cost.or_else(|| {
                preferred_counts(&session.tokens)
                    .and_then(|tokens| vendor_cost_for_model(session.model.as_deref(), tokens))
            });
        }
    }

    vendor_logs
        .iter()
        .filter(|vendor| !attributed.contains(&vendor.external_session_id))
        .count() as i64
}

fn calculate_trend(current: f64, last: f64) -> f64 {
    if last == 0.0 {
        return 0.0;
    }
    ((current - last) / last) * 100.0
}

mod parsers;
#[allow(unused_imports)]
use parsers::*;
#[allow(unused_imports)]
pub use parsers::*;

#[cfg(test)]
mod tests;
