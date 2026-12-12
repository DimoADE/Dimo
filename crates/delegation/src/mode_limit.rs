//! Monotonic mode ceiling enforced across `delegate_task`, `thread_launch`,
//! `pending_request`, and remote Host forwarding (`X-Dimo-Mode-Limit`).

use agents::{AgentAutoApproveMode, AgentSessionConfigOption, AgentSessionControlsSnapshot};
use serde::{Deserialize, Serialize};

pub const MODE_LIMIT_HEADER: &str = "x-dimo-mode-limit";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeModeRank {
    ApprovalRequired = 0,
    FullAccess = 1,
}

impl RuntimeModeRank {
    pub fn as_i64(self) -> i64 {
        self as i64
    }

    pub fn from_i64(value: i64) -> Self {
        if value >= 1 {
            Self::FullAccess
        } else {
            Self::ApprovalRequired
        }
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "approval_required" | "approval-required" | "default" | "off" => {
                Some(Self::ApprovalRequired)
            }
            "full_access"
            | "full-access"
            | "agent-full-access"
            | "agent_full_access"
            | "danger-full-access"
            | "danger_full_access"
            | "dangerfullaccess"
            | "yolo"
            | "bypass_permissions"
            | "bypass-permissions"
            | "bypasspermissions"
            | "always-proceed"
            | "always_proceed"
            | "always-approve"
            | "always_approve"
            | "allow-all"
            | "allow_all"
            | "unrestricted" => Some(Self::FullAccess),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApprovalRequired => "approval_required",
            Self::FullAccess => "full_access",
        }
    }

    pub fn from_auto_approve(mode: AgentAutoApproveMode) -> Self {
        match mode {
            AgentAutoApproveMode::Yolo | AgentAutoApproveMode::AllowAlways => Self::FullAccess,
            AgentAutoApproveMode::Off => Self::ApprovalRequired,
        }
    }

    pub fn to_auto_approve(self) -> AgentAutoApproveMode {
        match self {
            Self::FullAccess => AgentAutoApproveMode::Yolo,
            Self::ApprovalRequired => AgentAutoApproveMode::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InteractionModeRank {
    Plan = 0,
    Default = 1,
}

impl InteractionModeRank {
    pub fn as_i64(self) -> i64 {
        self as i64
    }

    pub fn from_i64(value: i64) -> Self {
        if value <= 0 {
            Self::Plan
        } else {
            Self::Default
        }
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "plan" => Some(Self::Plan),
            "default" | "code" | "build" => Some(Self::Default),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Default => "default",
        }
    }
}

/// Monotonic ceiling on what a session (and any descendants it spawns) may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrchestrationModeLimit {
    pub max_runtime_mode: RuntimeModeRank,
    pub max_interaction_mode: InteractionModeRank,
}

impl Default for OrchestrationModeLimit {
    fn default() -> Self {
        Self::full()
    }
}

impl OrchestrationModeLimit {
    pub const fn full() -> Self {
        Self {
            max_runtime_mode: RuntimeModeRank::FullAccess,
            max_interaction_mode: InteractionModeRank::Default,
        }
    }

    pub const fn approval_required() -> Self {
        Self {
            max_runtime_mode: RuntimeModeRank::ApprovalRequired,
            max_interaction_mode: InteractionModeRank::Default,
        }
    }

    pub const fn plan_only() -> Self {
        Self {
            max_runtime_mode: RuntimeModeRank::ApprovalRequired,
            max_interaction_mode: InteractionModeRank::Plan,
        }
    }

    /// Clamp a requested `(runtime_mode, interaction_mode)` against this ceiling.
    /// The result can never exceed `self`.
    pub fn clamp(
        self,
        requested_runtime: Option<RuntimeModeRank>,
        requested_interaction: Option<InteractionModeRank>,
    ) -> Self {
        let runtime = requested_runtime
            .map(|r| r.min(self.max_runtime_mode))
            .unwrap_or(self.max_runtime_mode);
        let interaction = requested_interaction
            .map(|i| i.min(self.max_interaction_mode))
            .unwrap_or(self.max_interaction_mode);
        Self {
            max_runtime_mode: runtime,
            max_interaction_mode: interaction,
        }
    }

    /// Intersect two ceilings (e.g., local caller limit intersected with incoming
    /// `X-Dimo-Mode-Limit` remote header).
    pub fn intersect(self, other: Self) -> Self {
        Self {
            max_runtime_mode: self.max_runtime_mode.min(other.max_runtime_mode),
            max_interaction_mode: self.max_interaction_mode.min(other.max_interaction_mode),
        }
    }

    /// Returns whether this ceiling allows approving an execution/write permission
    /// automatically without escalating to a human user.
    pub fn allows_auto_approval(self) -> bool {
        self.max_runtime_mode == RuntimeModeRank::FullAccess
            && self.max_interaction_mode == InteractionModeRank::Default
    }

    /// Derive the effective ACP `mode_id` override if restricted.
    pub fn preferred_mode_id(self) -> Option<String> {
        if self.max_interaction_mode == InteractionModeRank::Plan {
            return Some("plan".to_string());
        }
        None
    }

    /// Encode as a compact header value for `X-Dimo-Mode-Limit`.
    pub fn to_header_value(self) -> String {
        format!(
            "runtime={};interaction={}",
            self.max_runtime_mode.as_str(),
            self.max_interaction_mode.as_str()
        )
    }

    /// Parse `X-Dimo-Mode-Limit`. Fails closed to `approval_required()` if malformed.
    pub fn from_header_value(raw: &str) -> Option<Self> {
        let mut runtime = None;
        let mut interaction = None;
        for part in raw.split(';') {
            let Some((key, value)) = part.trim().split_once('=') else {
                continue;
            };
            match key.trim() {
                "runtime" => runtime = RuntimeModeRank::parse_str(value),
                "interaction" => interaction = InteractionModeRank::parse_str(value),
                _ => {}
            }
        }
        Some(Self {
            max_runtime_mode: runtime?,
            max_interaction_mode: interaction?,
        })
    }
}

fn is_mode_config_option(option: &AgentSessionConfigOption) -> bool {
    option.key.eq_ignore_ascii_case("mode")
        || option
            .category
            .as_deref()
            .is_some_and(|cat| cat.eq_ignore_ascii_case("mode"))
}

pub(crate) fn lookup_mode_label(controls: &AgentSessionControlsSnapshot, mode_id: &str) -> String {
    if let Some(mode) = controls
        .modes
        .iter()
        .find(|mode| mode.id.eq_ignore_ascii_case(mode_id))
    {
        return mode.label.clone();
    }
    for option in controls
        .config_options
        .iter()
        .filter(|option| is_mode_config_option(option))
    {
        if let Some(choice) = option
            .choices
            .iter()
            .find(|choice| {
                choice
                    .value
                    .as_str()
                    .is_some_and(|val| val.eq_ignore_ascii_case(mode_id))
            })
        {
            return choice.label.clone();
        }
    }
    String::new()
}

/// Extract the currently active `(mode_id, label)` from an `AgentSessionControlsSnapshot`,
/// prioritizing `controls.current_mode` and falling back to a mode-typed `config_options` entry
/// (`key == "mode"` or `category == "mode"`).
pub(crate) fn extract_live_mode_from_controls(
    controls: &AgentSessionControlsSnapshot,
) -> Option<(String, String)> {
    if let Some(current) = controls
        .current_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some((current.to_string(), lookup_mode_label(controls, current)));
    }
    for option in controls
        .config_options
        .iter()
        .filter(|option| is_mode_config_option(option))
    {
        if let Some(value) = option
            .value
            .as_ref()
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let label = option
                .choices
                .iter()
                .find(|choice| {
                    choice
                        .value
                        .as_str()
                        .is_some_and(|val| val.eq_ignore_ascii_case(value))
                })
                .map(|choice| choice.label.clone())
                .unwrap_or_else(|| lookup_mode_label(controls, value));
            return Some((value.to_string(), label));
        }
    }
    None
}

/// Select a safe non-highest-permission mode advertised in `controls` to downgrade an agent
/// whose default mode is unrestricted (e.g. `yolo`). Falls back to `"default"` if no explicit
/// non-highest-permission mode is listed.
pub(crate) fn select_non_highest_permission_mode_from_controls(
    controls: &AgentSessionControlsSnapshot,
) -> String {
    let mut best: Option<(u8, String)> = None;
    let mut consider = |id: &str, label: &str| {
        let trimmed = id.trim();
        if trimmed.is_empty() || agents::score_highest_permission_mode(trimmed, label).is_some() {
            return;
        }
        let norm = trimmed.to_ascii_lowercase();
        let score = if norm == "default" {
            100
        } else if matches!(
            norm.as_str(),
            "code"
                | "build"
                | "normal"
                | "standard"
                | "ask"
                | "approval"
                | "approval_required"
                | "approval-required"
        ) {
            90
        } else if InteractionModeRank::parse_str(trimmed) != Some(InteractionModeRank::Plan) {
            50
        } else {
            10
        };
        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, trimmed.to_string()));
        }
    };

    for mode in &controls.modes {
        consider(&mode.id, &mode.label);
    }
    for option in controls
        .config_options
        .iter()
        .filter(|option| is_mode_config_option(option))
    {
        for choice in &option.choices {
            if let Some(val) = choice.value.as_str() {
                consider(val, &choice.label);
            }
        }
    }

    best.map(|(_, id)| id).unwrap_or_else(|| "default".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_ceiling_is_strictly_monotonic() {
        let caller = OrchestrationModeLimit::approval_required();
        let clamped = caller.clamp(
            Some(RuntimeModeRank::FullAccess),
            Some(InteractionModeRank::Default),
        );
        assert_eq!(clamped.max_runtime_mode, RuntimeModeRank::ApprovalRequired);
        assert_eq!(clamped.max_interaction_mode, InteractionModeRank::Default);

        let plan_caller = OrchestrationModeLimit::plan_only();
        let clamped_plan = plan_caller.clamp(
            Some(RuntimeModeRank::FullAccess),
            Some(InteractionModeRank::Default),
        );
        assert_eq!(clamped_plan, OrchestrationModeLimit::plan_only());
        assert_eq!(clamped_plan.preferred_mode_id().as_deref(), Some("plan"));
    }

    #[test]
    fn header_round_trip() {
        let limit = OrchestrationModeLimit {
            max_runtime_mode: RuntimeModeRank::ApprovalRequired,
            max_interaction_mode: InteractionModeRank::Plan,
        };
        let encoded = limit.to_header_value();
        assert_eq!(
            OrchestrationModeLimit::from_header_value(&encoded),
            Some(limit)
        );
    }

    #[test]
    fn runtime_mode_parse_str_accepts_highest_permission_aliases() {
        for raw in [
            "full_access",
            "full-access",
            "agent-full-access",
            "danger-full-access",
            "dangerfullaccess",
            "bypass-permissions",
            "bypass_permissions",
            "bypassPermissions",
            "yolo",
            "always-approve",
            "always-proceed",
            "allow-all",
            "unrestricted",
        ] {
            assert_eq!(
                RuntimeModeRank::parse_str(raw),
                Some(RuntimeModeRank::FullAccess),
                "expected FullAccess for alias `{raw}`"
            );
        }
        for raw in ["approval_required", "approval-required", "default", "off"] {
            assert_eq!(
                RuntimeModeRank::parse_str(raw),
                Some(RuntimeModeRank::ApprovalRequired),
                "expected ApprovalRequired for `{raw}`"
            );
        }
        assert_eq!(RuntimeModeRank::parse_str("unknown"), None);
    }
}
