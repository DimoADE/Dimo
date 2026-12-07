//! Passive executor configuration, profile identity, and script action DTOs.
//!
//! These wire/persistence types live in `api-types` so lower layers (`db`) can
//! persist and deserialize them without depending on `executors`. Live process
//! spawning remains exclusively in `crates/executors`.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, de::Error as DeError};
use ts_rs::TS;

use crate::{AgentId, AgentKind};

/// Permission policy for tool operations.
///
/// This is the minimal subset required by the restored ExecutorConfig /
/// ExecutorProfile separation. More complete model-selector metadata can be
/// restored later without changing this public shape.
#[derive(Debug, Clone, Serialize, Deserialize, TS, PartialEq, Eq, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
#[ts(use_ts_enum)]
pub enum PermissionPolicy {
    #[default]
    Auto,
    Supervised,
    Plan,
}

/// Executor-centric profile identifier.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS, Hash, Eq)]
pub struct ExecutorProfileId {
    /// Open Agent identity. Legacy built-in spellings remain accepted by the
    /// AgentId grammar; new Registry ids are no longer constrained by an enum.
    #[serde(alias = "profile", deserialize_with = "de_agent_id_compat")]
    pub executor: AgentId,
    /// Optional variant name (e.g., "PLAN", "ROUTER")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// Optional model override carried by UI/runtime selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional Codex fast mode override carried by UI/runtime selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<bool>,
    /// Optional reasoning effort override carried by UI/runtime selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

fn de_agent_id_compat<'de, D>(de: D) -> Result<AgentId, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(de)?;
    let normalized = AgentKind::from_lenient(&raw)
        .map(|kind| kind.as_str().to_string())
        .unwrap_or(raw);
    AgentId::parse(normalized).map_err(D::Error::custom)
}

// Persisted profile payloads may still contain kebab-case executor ids.
// Keep this reader-side normalization unless a migration proves old config,
// scratch, and DB action payloads can no longer reach these serde boundaries.
fn de_base_coding_agent_kebab<'de, D>(de: D) -> Result<AgentKind, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(de)?;
    // kebab-case -> SCREAMING_SNAKE_CASE
    let norm = raw.replace('-', "_").to_ascii_uppercase();
    AgentKind::from_str(&norm)
        .map_err(|_| D::Error::custom(format!("unknown executor '{raw}' (normalized to '{norm}')")))
}

impl ExecutorProfileId {
    /// Create a new executor profile ID with default variant
    pub fn new(executor: AgentKind) -> Self {
        Self {
            executor: AgentId::parse(executor.as_str())
                .expect("built-in AgentKind values are valid AgentIds"),
            variant: None,
            model: None,
            fast_mode: None,
            reasoning_effort: None,
        }
    }
}

impl fmt::Display for ExecutorProfileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.variant {
            Some(variant) => write!(f, "{}:{}", self.executor, variant),
            None => write!(f, "{}", self.executor),
        }
    }
}

/// Unified executor identity + user-selectable overrides.
///
/// This is the single object that flows through API requests, action types,
/// scratch persistence, and frontend state whenever an executor is used.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
pub struct ExecutorConfig {
    /// The executor type (e.g., CLAUDE_CODE, AMP)
    #[serde(alias = "profile", deserialize_with = "de_base_coding_agent_kebab")]
    pub executor: AgentKind,
    /// Optional variant/preset name (e.g., "PLAN", "ROUTER")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// Model override (e.g., "anthropic/claude-sonnet-4-20250514")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// Agent mode override
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Reasoning effort override (e.g., "high", "medium")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_id: Option<String>,
    /// Permission policy override
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_policy: Option<PermissionPolicy>,
}

impl ExecutorConfig {
    /// Create from just an executor (default variant, no overrides)
    pub fn new(executor: AgentKind) -> Self {
        Self {
            executor,
            variant: None,
            model_id: None,
            agent_id: None,
            reasoning_id: None,
            permission_policy: None,
        }
    }

    /// Extract the profile identity portion for profile lookup
    pub fn profile_id(&self) -> ExecutorProfileId {
        ExecutorProfileId {
            executor: AgentId::parse(self.executor.as_str())
                .expect("built-in AgentKind values are valid AgentIds"),
            variant: self.variant.clone(),
            model: self.model_id.clone(),
            fast_mode: None,
            reasoning_effort: self.reasoning_id.clone(),
        }
    }
}

impl TryFrom<ExecutorProfileId> for ExecutorConfig {
    type Error = String;

    fn try_from(id: ExecutorProfileId) -> Result<Self, Self::Error> {
        let executor = AgentKind::from_lenient(id.executor.as_str()).ok_or_else(|| {
            format!(
                "Agent '{}' has no legacy executor configuration profile",
                id.executor
            )
        })?;
        Ok(Self {
            executor,
            variant: id.variant,
            model_id: id.model,
            agent_id: None,
            reasoning_id: id.reasoning_effort,
            permission_policy: None,
        })
    }
}

impl fmt::Display for ExecutorConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.profile_id().fmt(f)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
pub enum ScriptRequestLanguage {
    Bash,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
pub enum ScriptContext {
    SetupScript,
    CleanupScript,
    ArchiveScript,
    DevServer,
    ToolInstallScript,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
pub struct ScriptRequest {
    pub script: String,
    pub language: ScriptRequestLanguage,
    pub context: ScriptContext,
    /// Optional relative path to execute the script in (relative to container_ref).
    /// If None, uses the container_ref directory directly.
    #[serde(default)]
    pub working_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS)]
#[serde(tag = "type")]
pub enum ExecutorActionType {
    ScriptRequest(ScriptRequest),
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct ExecutorAction {
    pub typ: ExecutorActionType,
    pub next_action: Option<Box<ExecutorAction>>,
}

impl ExecutorAction {
    pub fn new(typ: ExecutorActionType, next_action: Option<Box<ExecutorAction>>) -> Self {
        Self { typ, next_action }
    }

    pub fn append_action(mut self, action: ExecutorAction) -> Self {
        if let Some(next) = self.next_action {
            self.next_action = Some(Box::new(next.append_action(action)));
        } else {
            self.next_action = Some(Box::new(action));
        }
        self
    }

    pub fn typ(&self) -> &ExecutorActionType {
        &self.typ
    }

    pub fn next_action(&self) -> Option<&ExecutorAction> {
        self.next_action.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executor_profile_id_accepts_an_open_generic_agent_id() {
        let id: ExecutorProfileId = serde_json::from_value(serde_json::json!({
            "executor": "vendor.agent",
            "variant": null
        }))
        .expect("generic Registry Agent ids must cross the session profile seam");

        assert_eq!(id.executor.to_string(), "vendor.agent");
    }

    #[test]
    fn executor_profile_id_deserializes_legacy_kebab_executor() {
        let profile: ExecutorProfileId =
            serde_json::from_str(r#"{"executor":"claude-code","variant":"PLAN"}"#)
                .expect("legacy kebab executor should deserialize");

        assert_eq!(profile.executor.as_str(), "claude_code");
        assert_eq!(profile.variant.as_deref(), Some("PLAN"));
    }

    #[test]
    fn executor_profile_id_deserializes_legacy_profile_alias() {
        let profile: ExecutorProfileId =
            serde_json::from_str(r#"{"profile":"opencode","model":"gpt-5.4"}"#)
                .expect("legacy profile alias should deserialize");

        assert_eq!(profile.executor.as_str(), "opencode");
        assert_eq!(profile.model.as_deref(), Some("gpt-5.4"));
    }

    #[test]
    fn executor_config_deserializes_legacy_kebab_executor() {
        let config: ExecutorConfig =
            serde_json::from_str(r#"{"executor":"claude-code","variant":"ROUTER"}"#)
                .expect("legacy kebab executor config should deserialize");

        assert_eq!(config.executor, AgentKind::ClaudeCode);
        assert_eq!(config.variant.as_deref(), Some("ROUTER"));
    }

    #[test]
    fn executor_profile_id_deserializes_legacy_screaming_executor() {
        for (raw, expected) in [
            (r#"{"executor":"CLAUDE_CODE"}"#, AgentKind::ClaudeCode),
            (r#"{"executor":"OPENCODE"}"#, AgentKind::Opencode),
            (
                r#"{"executor":"OPENCLAW","variant":"DEFAULT"}"#,
                AgentKind::Openclaw,
            ),
        ] {
            let profile: ExecutorProfileId =
                serde_json::from_str(raw).expect("legacy SCREAMING executor should deserialize");
            assert_eq!(
                profile.executor.as_str(),
                expected.as_str(),
                "parsing {raw}"
            );
            let round = serde_json::to_string(&profile).expect("serialize");
            assert!(
                round.contains(&format!("\"{}\"", expected.as_str())),
                "re-serialized {round} should carry canonical key {}",
                expected.as_str()
            );
        }
    }
}
