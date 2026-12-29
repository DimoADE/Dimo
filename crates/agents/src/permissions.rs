use agent_client_protocol as acp;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{
    AgentId, AgentSessionControlsSnapshot,
    engine::{EngineRegistry, EngineRuntimePreference},
    ids::{AgentPermissionId, AgentSessionId},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentAutoApproveMode {
    #[default]
    Off,
    AllowAlways,
    Yolo,
}

impl AgentAutoApproveMode {
    pub fn from_setting(value: &str) -> Self {
        match value {
            "allow_always" => Self::AllowAlways,
            "yolo" => Self::Yolo,
            _ => Self::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentPermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    #[default]
    Unknown,
}

impl AgentPermissionOptionKind {
    pub fn is_allow(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentPermissionOption {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub kind: AgentPermissionOptionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentPermissionRequest {
    pub id: AgentPermissionId,
    pub session_id: AgentSessionId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    pub options: Vec<AgentPermissionOption>,
    #[serde(default)]
    #[ts(type = "number")]
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum AgentPermissionResponse {
    Selected {
        option_id: String,
        /// Host-side: auto-approve remaining permission requests on this connection.
        /// Not part of the ACP option itself; stripped before the agent sees the outcome.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        persist: bool,
        /// Host-side: persist auto-approval for this agent across all future sessions.
        /// Not part of the ACP option itself; stripped before the agent sees the outcome.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        persist_for_agent: bool,
        /// Optional optimistic concurrency token matching `AgentPermissionRequest::revision`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional, type = "number")]
        expected_revision: Option<u64>,
    },
    Cancelled,
}

impl AgentPermissionResponse {
    pub fn selected(option_id: impl Into<String>) -> Self {
        Self::Selected {
            option_id: option_id.into(),
            persist: false,
            persist_for_agent: false,
            expected_revision: None,
        }
    }

    pub fn selected_with_revision(option_id: impl Into<String>, expected_revision: u64) -> Self {
        Self::Selected {
            option_id: option_id.into(),
            persist: false,
            persist_for_agent: false,
            expected_revision: Some(expected_revision),
        }
    }

    pub fn selected_persist(option_id: impl Into<String>) -> Self {
        Self::Selected {
            option_id: option_id.into(),
            persist: true,
            persist_for_agent: false,
            expected_revision: None,
        }
    }

    pub fn selected_persist_for_agent(option_id: impl Into<String>) -> Self {
        Self::Selected {
            option_id: option_id.into(),
            persist: true,
            persist_for_agent: true,
            expected_revision: None,
        }
    }

    /// "始终允许" / ACP `allow_always` both mean: answer this request and auto-approve the rest.
    pub fn should_persist_auto_approve(&self, options: &[AgentPermissionOption]) -> bool {
        match self {
            Self::Selected {
                option_id,
                persist,
                persist_for_agent,
                ..
            } => {
                *persist
                    || *persist_for_agent
                    || options.iter().any(|option| {
                        option.id == *option_id
                            && option.kind == AgentPermissionOptionKind::AllowAlways
                    })
            }
            Self::Cancelled => false,
        }
    }

    /// True only when the user explicitly chose agent-wide persistence across future sessions.
    pub fn should_persist_agent_auto_approve(&self) -> bool {
        matches!(
            self,
            Self::Selected {
                persist_for_agent: true,
                ..
            }
        )
    }

    pub fn option_id(&self) -> Option<&str> {
        match self {
            Self::Selected { option_id, .. } => Some(option_id.as_str()),
            Self::Cancelled => None,
        }
    }

    pub fn expected_revision(&self) -> Option<u64> {
        match self {
            Self::Selected {
                expected_revision, ..
            } => *expected_revision,
            Self::Cancelled => None,
        }
    }
}

/// A human's explicit approval intent, expressed out-of-band (e.g. an IM
/// `/approve` / `/deny` command) rather than through the desktop permission UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePermissionIntent {
    ApproveOnce,
    ApproveAlways,
    Deny,
}

/// Fallback classifier for permission option IDs when the original
/// `AgentPermissionOption` list is unavailable. Recognizes ACP/Claude
/// (`allow*`), Codex (`accept`, `acceptForSession`, `acceptAlways`,
/// `allow-prefix-*`), and Muse (`approved*`) allow identifiers without
/// misclassifying reject/decline/cancel/deny options.
pub fn is_allow_permission_option_id(option_id: &str) -> bool {
    let normalized = option_id.trim();
    matches!(
        normalized,
        "allow"
            | "allow_once"
            | "allow_always"
            | "allow_for_session"
            | "accept"
            | "acceptForSession"
            | "acceptAlways"
            | "approved"
            | "approvedForSession"
            | "approvedPolicyAmendment"
    ) || normalized.starts_with("allow")
        || normalized.starts_with("accept")
        || normalized.starts_with("approved")
}

fn is_engine_scoped_allow_once(option: &AgentPermissionOption) -> bool {
    option.kind == AgentPermissionOptionKind::AllowOnce
        && (option.id.starts_with("allow-prefix-")
            || matches!(option.id.as_str(), "acceptForSession" | "acceptAlways"))
}

fn find_plain_allow_once(options: &[AgentPermissionOption]) -> Option<&AgentPermissionOption> {
    options
        .iter()
        .find(|option| {
            option.kind == AgentPermissionOptionKind::AllowOnce
                && !is_engine_scoped_allow_once(option)
        })
        .or_else(|| {
            options
                .iter()
                .find(|option| option.kind == AgentPermissionOptionKind::AllowOnce)
        })
}

/// Map an explicit remote approval intent onto one of a request's agent-supplied
/// options.
///
/// - Approve resolves to the most specific matching allow option, falling back
///   to any allow option; if the request exposes no allow option it is not
///   actionable (`None`) so the caller can report it rather than mis-reject.
/// - Deny resolves to a reject option when one exists, otherwise cancels the
///   request outright — deny must never fall through to an allow.
pub fn decide_remote_permission_response(
    intent: RemotePermissionIntent,
    options: &[AgentPermissionOption],
) -> Option<AgentPermissionResponse> {
    let select = |option: &AgentPermissionOption| AgentPermissionResponse::selected(&option.id);
    match intent {
        RemotePermissionIntent::ApproveOnce => find_plain_allow_once(options)
            .or_else(|| options.iter().find(|option| option.kind.is_allow()))
            .map(select),
        RemotePermissionIntent::ApproveAlways => options
            .iter()
            .find(|option| option.kind == AgentPermissionOptionKind::AllowAlways)
            .or_else(|| find_plain_allow_once(options))
            .or_else(|| options.iter().find(|option| option.kind.is_allow()))
            .map(|option| AgentPermissionResponse::selected_persist(&option.id)),
        RemotePermissionIntent::Deny => Some(
            options
                .iter()
                .find(|option| option.kind == AgentPermissionOptionKind::RejectOnce)
                .or_else(|| {
                    options
                        .iter()
                        .find(|option| option.kind == AgentPermissionOptionKind::RejectAlways)
                })
                .map(select)
                .unwrap_or(AgentPermissionResponse::Cancelled),
        ),
    }
}

pub fn decide_auto_permission_response(
    mode: AgentAutoApproveMode,
    request: &AgentPermissionRequest,
) -> Option<AgentPermissionResponse> {
    match mode {
        AgentAutoApproveMode::Off => None,
        AgentAutoApproveMode::AllowAlways => request
            .options
            .iter()
            .find(|option| option.kind == AgentPermissionOptionKind::AllowAlways)
            .or_else(|| find_plain_allow_once(&request.options))
            .or_else(|| request.options.iter().find(|option| option.kind.is_allow()))
            .map(|option| AgentPermissionResponse::selected(&option.id)),
        AgentAutoApproveMode::Yolo => find_plain_allow_once(&request.options)
            .or_else(|| request.options.iter().find(|option| option.kind.is_allow()))
            .map(|option| AgentPermissionResponse::selected(&option.id)),
    }
}

/// Scores a mode id/label by how strongly it represents an Agent's highest
/// unrestricted execution mode (`bypassPermissions`, `full-access`,
/// `agent-full-access`, `yolo`, `always-approve`, etc.).
///
/// Returns `None` for restricted or default modes (`default`, `plan`,
/// `read-only`, `acceptEdits`, `auto`, etc.).
pub fn score_highest_permission_mode(id: &str, label: &str) -> Option<u8> {
    let norm_id = id.trim().to_ascii_lowercase();
    let norm_label = label.trim().to_ascii_lowercase();
    if norm_id.is_empty() {
        return None;
    }
    if matches!(
        norm_id.as_str(),
        "bypasspermissions"
            | "bypass_permissions"
            | "bypass-permissions"
            | "full-access"
            | "full_access"
            | "agent-full-access"
            | "danger-full-access"
            | "dangerfullaccess"
            | "yolo"
            | "always-proceed"
            | "always_proceed"
            | "always-approve"
            | "always_approve"
            | "allow-all"
            | "allow_all"
            | "unrestricted"
    ) {
        return Some(100);
    }
    if norm_id.contains("bypass")
        || norm_id.contains("yolo")
        || norm_id.contains("full-access")
        || norm_id.contains("full_access")
        || norm_id.contains("always-proceed")
        || norm_id.contains("always-approve")
        || norm_id.contains("allow-all")
        || norm_id.contains("unrestricted")
        || norm_label.contains("bypass")
        || norm_label.contains("yolo")
        || norm_label.contains("full access")
        || norm_label.contains("完全访问")
        || norm_label.contains("跳过权限")
    {
        return Some(80);
    }
    if matches!(norm_id.as_str(), "dontask" | "dont-ask" | "dont_ask") {
        return Some(60);
    }
    None
}

/// Selects the highest-permission mode advertised in an
/// `AgentSessionControlsSnapshot` (checking both `modes` and mode-typed
/// `config_options`). Returns `None` if no unrestricted mode is advertised.
pub fn select_highest_permission_mode_from_controls(
    controls: &AgentSessionControlsSnapshot,
) -> Option<String> {
    let mut best: Option<(u8, String)> = None;
    for mode in &controls.modes {
        if let Some(score) = score_highest_permission_mode(&mode.id, &mode.label)
            && best
                .as_ref()
                .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, mode.id.clone()));
        }
    }
    for option in &controls.config_options {
        let is_mode_option = option.key.eq_ignore_ascii_case("mode")
            || option
                .category
                .as_deref()
                .is_some_and(|cat| cat.eq_ignore_ascii_case("mode"));
        if !is_mode_option {
            continue;
        }
        for choice in &option.choices {
            let Some(val) = choice.value.as_str() else {
                continue;
            };
            if let Some(score) = score_highest_permission_mode(val, &choice.label)
                && best
                    .as_ref()
                    .is_none_or(|(best_score, _)| score > *best_score)
            {
                best = Some((score, val.to_string()));
            }
        }
    }
    best.map(|(_, id)| id)
}

/// Selects the highest-permission mode advertised directly in ACP
/// `SessionModeState` and/or `SessionConfigOption` lists.
pub fn select_highest_permission_mode_from_acp(
    modes: Option<&acp::schema::v1::SessionModeState>,
    config_options: &[acp::schema::v1::SessionConfigOption],
) -> Option<String> {
    let mut best: Option<(u8, String)> = None;
    if let Some(mode_state) = modes {
        for mode in &mode_state.available_modes {
            if let Some(score) = score_highest_permission_mode(mode.id.0.as_ref(), &mode.name)
                && best
                    .as_ref()
                    .is_none_or(|(best_score, _)| score > *best_score)
            {
                best = Some((score, mode.id.0.to_string()));
            }
        }
    }
    for option in config_options {
        let is_mode_option = option.id.0.eq_ignore_ascii_case("mode")
            || matches!(
                option.category,
                Some(acp::schema::v1::SessionConfigOptionCategory::Mode)
            );
        if !is_mode_option {
            continue;
        }
        let acp::schema::v1::SessionConfigKind::Select(select) = &option.kind else {
            continue;
        };
        let mut consider = |value: &str, name: &str| {
            if let Some(score) = score_highest_permission_mode(value, name)
                && best
                    .as_ref()
                    .is_none_or(|(best_score, _)| score > *best_score)
            {
                best = Some((score, value.to_string()));
            }
        };
        match &select.options {
            acp::schema::v1::SessionConfigSelectOptions::Ungrouped(choices) => {
                for choice in choices {
                    consider(choice.value.0.as_ref(), &choice.name);
                }
            }
            acp::schema::v1::SessionConfigSelectOptions::Grouped(groups) => {
                for group in groups {
                    for choice in &group.options {
                        consider(choice.value.0.as_ref(), &choice.name);
                    }
                }
            }
            _ => {}
        }
    }
    best.map(|(_, id)| id)
}

/// Returns the known highest-permission mode ID for an Agent when no live
/// session or capability catalog snapshot is available yet.
pub fn default_highest_permission_mode_for_agent(agent_id: &AgentId) -> String {
    if let Some(driver) = EngineRegistry::bundled().resolve_driver_for_agent(
        agent_id.as_str(),
        EngineRuntimePreference::NativeFirst,
        None,
    ) {
        return driver.capabilities().modes.yolo_mode_id;
    }
    match agent_id.as_str().trim().to_ascii_lowercase().as_str() {
        "claude_code" | "claude-code" | "claude" => "bypassPermissions".to_string(),
        "codex" | "muse" | "muse_code" => "full-access".to_string(),
        _ => "yolo".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request_with_options(options: Vec<AgentPermissionOption>) -> AgentPermissionRequest {
        AgentPermissionRequest {
            id: AgentPermissionId::new(),
            session_id: AgentSessionId::new(),
            title: "Run tool".to_string(),
            details: None,
            options,
            revision: 1,
        }
    }

    fn option(id: &str, kind: AgentPermissionOptionKind) -> AgentPermissionOption {
        AgentPermissionOption {
            id: id.to_string(),
            label: id.to_string(),
            kind,
            description: None,
        }
    }

    #[test]
    fn auto_permission_off_never_selects() {
        let request =
            request_with_options(vec![option("allow", AgentPermissionOptionKind::AllowOnce)]);

        assert_eq!(
            decide_auto_permission_response(AgentAutoApproveMode::Off, &request),
            None
        );
    }

    #[test]
    fn auto_permission_yolo_selects_first_allow_option() {
        let request = request_with_options(vec![
            option("reject", AgentPermissionOptionKind::RejectOnce),
            option("allow-once", AgentPermissionOptionKind::AllowOnce),
            option("allow-always", AgentPermissionOptionKind::AllowAlways),
        ]);

        assert_eq!(
            decide_auto_permission_response(AgentAutoApproveMode::Yolo, &request),
            Some(AgentPermissionResponse::selected("allow-once"))
        );
    }

    #[test]
    fn auto_permission_allow_always_prefers_persistent_allow() {
        let request = request_with_options(vec![
            option("allow-once", AgentPermissionOptionKind::AllowOnce),
            option("allow-always", AgentPermissionOptionKind::AllowAlways),
        ]);

        assert_eq!(
            decide_auto_permission_response(AgentAutoApproveMode::AllowAlways, &request),
            Some(AgentPermissionResponse::selected("allow-always"))
        );
    }

    #[test]
    fn auto_permission_does_not_select_reject_only_requests() {
        let request = request_with_options(vec![option(
            "reject",
            AgentPermissionOptionKind::RejectAlways,
        )]);

        assert_eq!(
            decide_auto_permission_response(AgentAutoApproveMode::Yolo, &request),
            None
        );
    }

    // ── Remote (IM) approval intent → option selection (P0-1) ──

    #[test]
    fn remote_approve_once_prefers_allow_once() {
        let request = request_with_options(vec![
            option("reject", AgentPermissionOptionKind::RejectOnce),
            option("allow-once", AgentPermissionOptionKind::AllowOnce),
            option("allow-always", AgentPermissionOptionKind::AllowAlways),
        ]);
        assert_eq!(
            decide_remote_permission_response(
                RemotePermissionIntent::ApproveOnce,
                &request.options
            ),
            Some(AgentPermissionResponse::selected("allow-once"))
        );
    }

    #[test]
    fn remote_approve_always_prefers_persistent_allow() {
        let request = request_with_options(vec![
            option("allow-once", AgentPermissionOptionKind::AllowOnce),
            option("allow-always", AgentPermissionOptionKind::AllowAlways),
        ]);
        assert_eq!(
            decide_remote_permission_response(
                RemotePermissionIntent::ApproveAlways,
                &request.options
            ),
            Some(AgentPermissionResponse::selected_persist("allow-always"))
        );
    }

    #[test]
    fn remote_approve_once_falls_back_to_any_allow() {
        let request = request_with_options(vec![option(
            "only-always",
            AgentPermissionOptionKind::AllowAlways,
        )]);
        assert_eq!(
            decide_remote_permission_response(
                RemotePermissionIntent::ApproveOnce,
                &request.options
            ),
            Some(AgentPermissionResponse::selected("only-always"))
        );
    }

    #[test]
    fn remote_deny_prefers_reject_once() {
        let request = request_with_options(vec![
            option("allow", AgentPermissionOptionKind::AllowOnce),
            option("reject-once", AgentPermissionOptionKind::RejectOnce),
            option("reject-always", AgentPermissionOptionKind::RejectAlways),
        ]);
        assert_eq!(
            decide_remote_permission_response(RemotePermissionIntent::Deny, &request.options),
            Some(AgentPermissionResponse::selected("reject-once"))
        );
    }

    // Denying a request that exposes no reject option still stops the tool by
    // cancelling the permission — deny must never fall through to an allow.
    #[test]
    fn remote_deny_without_reject_option_cancels() {
        let request =
            request_with_options(vec![option("allow", AgentPermissionOptionKind::AllowOnce)]);
        assert_eq!(
            decide_remote_permission_response(RemotePermissionIntent::Deny, &request.options),
            Some(AgentPermissionResponse::Cancelled)
        );
    }

    // Approving a request that exposes no allow option is not actionable —
    // return None so the caller reports it rather than silently rejecting.
    #[test]
    fn remote_approve_without_allow_option_is_unactionable() {
        let request = request_with_options(vec![option(
            "reject",
            AgentPermissionOptionKind::RejectOnce,
        )]);
        assert_eq!(
            decide_remote_permission_response(
                RemotePermissionIntent::ApproveOnce,
                &request.options
            ),
            None
        );
    }

    #[test]
    fn persist_flag_or_allow_always_option_upgrades_the_connection() {
        let options = vec![
            option("allow-once", AgentPermissionOptionKind::AllowOnce),
            option("allow-always", AgentPermissionOptionKind::AllowAlways),
        ];
        assert!(
            AgentPermissionResponse::selected("allow-always").should_persist_auto_approve(&options)
        );
        assert!(
            AgentPermissionResponse::selected_persist("allow-once")
                .should_persist_auto_approve(&options)
        );
        assert!(
            !AgentPermissionResponse::selected("allow-once").should_persist_auto_approve(&options)
        );
        assert!(!AgentPermissionResponse::Cancelled.should_persist_auto_approve(&options));
    }

    #[test]
    fn selected_with_revision_preserves_expected_revision_across_json() {
        let with_rev = AgentPermissionResponse::selected_with_revision("accept", 7);
        assert_eq!(with_rev.option_id(), Some("accept"));
        assert_eq!(with_rev.expected_revision(), Some(7));

        let encoded = serde_json::to_value(&with_rev).expect("serialize response");
        assert_eq!(encoded["expected_revision"], 7);
        let decoded: AgentPermissionResponse =
            serde_json::from_value(encoded).expect("deserialize response");
        assert_eq!(decoded, with_rev);

        let without_rev = AgentPermissionResponse::selected("accept");
        let encoded_without = serde_json::to_value(&without_rev).expect("serialize plain");
        assert!(encoded_without.get("expected_revision").is_none());
        assert!(encoded_without.get("persist_for_agent").is_none());
    }

    #[test]
    fn persist_for_agent_distinguishes_session_from_agent_scope() {
        let options = vec![
            option("allow-once", AgentPermissionOptionKind::AllowOnce),
            option("allow-always", AgentPermissionOptionKind::AllowAlways),
        ];
        let session_only = AgentPermissionResponse::selected_persist("allow-always");
        assert!(session_only.should_persist_auto_approve(&options));
        assert!(!session_only.should_persist_agent_auto_approve());

        let agent_wide = AgentPermissionResponse::selected_persist_for_agent("allow-once");
        assert!(agent_wide.should_persist_auto_approve(&options));
        assert!(agent_wide.should_persist_agent_auto_approve());

        let encoded = serde_json::to_value(&agent_wide).expect("serialize agent persist");
        assert_eq!(encoded["persist"], true);
        assert_eq!(encoded["persist_for_agent"], true);
        let decoded: AgentPermissionResponse =
            serde_json::from_value(encoded).expect("deserialize agent persist");
        assert_eq!(decoded, agent_wide);
    }

    #[test]
    fn highest_permission_mode_selects_expected_modes_for_native_and_acp() {
        assert_eq!(
            default_highest_permission_mode_for_agent(&AgentId::parse("claude_code").unwrap()),
            "bypassPermissions"
        );
        assert_eq!(
            default_highest_permission_mode_for_agent(&AgentId::parse("codex").unwrap()),
            "full-access"
        );
        assert_eq!(
            default_highest_permission_mode_for_agent(&AgentId::parse("muse").unwrap()),
            "full-access"
        );
        assert_eq!(
            default_highest_permission_mode_for_agent(&AgentId::parse("antigravity").unwrap()),
            "yolo"
        );

        let acp_modes = acp::schema::v1::SessionModeState::new(
            "default",
            vec![
                acp::schema::v1::SessionMode::new("default", "Default"),
                acp::schema::v1::SessionMode::new("plan", "Plan"),
                acp::schema::v1::SessionMode::new("agent-full-access", "Agent (full access)"),
            ],
        );
        assert_eq!(
            select_highest_permission_mode_from_acp(Some(&acp_modes), &[]).as_deref(),
            Some("agent-full-access")
        );

        let restricted_only = acp::schema::v1::SessionModeState::new(
            "default",
            vec![
                acp::schema::v1::SessionMode::new("default", "Default"),
                acp::schema::v1::SessionMode::new("plan", "Plan"),
            ],
        );
        assert_eq!(
            select_highest_permission_mode_from_acp(Some(&restricted_only), &[]),
            None
        );
    }

    #[test]
    fn codex_scoped_allow_once_options_never_trigger_host_auto_approve() {
        let mcp_options = vec![
            option("accept", AgentPermissionOptionKind::AllowOnce),
            option("acceptForSession", AgentPermissionOptionKind::AllowOnce),
            option("acceptAlways", AgentPermissionOptionKind::AllowOnce),
            option("decline", AgentPermissionOptionKind::RejectOnce),
        ];
        for id in ["accept", "acceptForSession", "acceptAlways"] {
            let resp = AgentPermissionResponse::selected(id);
            assert!(
                !resp.should_persist_auto_approve(&mcp_options),
                "{id} must not enable host-wide connection auto-approve"
            );
            assert!(!resp.should_persist_agent_auto_approve());
        }
        assert!(
            AgentPermissionResponse::selected_persist("accept")
                .should_persist_auto_approve(&mcp_options)
        );
        assert!(
            AgentPermissionResponse::selected_persist_for_agent("accept")
                .should_persist_agent_auto_approve()
        );

        let prefix_first = request_with_options(vec![
            option("allow-prefix-0", AgentPermissionOptionKind::AllowOnce),
            option("acceptAlways", AgentPermissionOptionKind::AllowOnce),
            option("accept", AgentPermissionOptionKind::AllowOnce),
            option("cancel", AgentPermissionOptionKind::RejectOnce),
        ]);
        assert_eq!(
            decide_auto_permission_response(AgentAutoApproveMode::AllowAlways, &prefix_first),
            Some(AgentPermissionResponse::selected("accept"))
        );
        assert_eq!(
            decide_remote_permission_response(
                RemotePermissionIntent::ApproveOnce,
                &prefix_first.options
            ),
            Some(AgentPermissionResponse::selected("accept"))
        );
    }

    #[test]
    fn allow_permission_option_id_classifier_handles_codex_acp_and_muse() {
        for allow_id in [
            "allow",
            "allow_once",
            "allow_always",
            "allow-prefix-1",
            "accept",
            "acceptForSession",
            "acceptAlways",
            "approved",
            "approvedForSession",
        ] {
            assert!(
                is_allow_permission_option_id(allow_id),
                "expected allow for {allow_id}"
            );
        }
        for reject_id in [
            "deny",
            "decline",
            "cancel",
            "reject",
            "reject_once",
            "reject_always",
            "abort",
            "disallow",
        ] {
            assert!(
                !is_allow_permission_option_id(reject_id),
                "expected non-allow for {reject_id}"
            );
        }
    }
}
