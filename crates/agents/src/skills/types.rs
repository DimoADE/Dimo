use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::AgentKind;

/// Error surface for the per-agent skills logic. Command handlers map this onto
/// their own `AppError`.
#[derive(Debug, thiserror::Error)]
pub enum SkillError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentSkillsStrategy {
    Unsupported,
    Directory,
    AgentCommand,
    AcpExtension,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentSkillsSurface {
    pub agent_type: AgentKind,
    pub strategy: AgentSkillsStrategy,
    pub global_supported: bool,
    pub project_supported: bool,
}

pub fn skills_surface(agent_type: AgentKind) -> AgentSkillsSurface {
    match agent_type {
        AgentKind::ClaudeCode
        | AgentKind::Codex
        | AgentKind::MuseCode
        | AgentKind::Antigravity
        | AgentKind::Openclaw
        | AgentKind::Opencode
        | AgentKind::Cline
        | AgentKind::Codebuddy
        | AgentKind::KimiCode
        | AgentKind::Pi
        | AgentKind::Grok
        | AgentKind::Cursor
        | AgentKind::DeepseekHarness
        | AgentKind::Qoder
        | AgentKind::Kiro
        | AgentKind::Auggie
        | AgentKind::Trae
        | AgentKind::CommandCode
        | AgentKind::ZCode
        | AgentKind::Omp => AgentSkillsSurface {
            agent_type,
            strategy: AgentSkillsStrategy::Directory,
            global_supported: true,
            project_supported: true,
        },
        AgentKind::Hermes => AgentSkillsSurface {
            agent_type,
            strategy: AgentSkillsStrategy::Directory,
            global_supported: true,
            project_supported: false,
        },
        AgentKind::QaMock => AgentSkillsSurface {
            agent_type,
            strategy: AgentSkillsStrategy::Unsupported,
            global_supported: false,
            project_supported: false,
        },
    }
}

/// Every agent Dimo manages. Order is used for stable scan/display output.
pub(super) const ALL_AGENTS: [AgentKind; 21] = [
    AgentKind::ClaudeCode,
    AgentKind::Codex,
    AgentKind::MuseCode,
    AgentKind::Antigravity,
    AgentKind::Openclaw,
    AgentKind::Opencode,
    AgentKind::Cline,
    AgentKind::Hermes,
    AgentKind::Codebuddy,
    AgentKind::KimiCode,
    AgentKind::Pi,
    AgentKind::Grok,
    AgentKind::Cursor,
    AgentKind::DeepseekHarness,
    AgentKind::Qoder,
    AgentKind::Kiro,
    AgentKind::Auggie,
    AgentKind::Trae,
    AgentKind::CommandCode,
    AgentKind::ZCode,
    AgentKind::Omp,
];

pub fn skill_capable_agent_ids() -> Vec<String> {
    crate::contribution_capability::skill_projectable_agent_ids()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSkillScope {
    Global,
    Project,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSkillItem {
    pub id: String,
    pub scope: AgentSkillScope,
    pub path: String,
    pub description: Option<String>,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSkillLocation {
    pub scope: AgentSkillScope,
    pub path: String,
    pub exists: bool,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSkillsListResult {
    pub supported: bool,
    pub global_supported: bool,
    pub project_supported: bool,
    pub locations: Vec<AgentSkillLocation>,
    pub skills: Vec<AgentSkillItem>,
}

/// User-declared skills storage for an arbitrary ACP Agent. Unknown Agents are
/// intentionally excluded until the user declares either the shared
/// `.agents/skills` convention, a dedicated absolute directory, or both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomAgentSkillStorage {
    pub agent_id: String,
    pub shared_store: bool,
    pub directory: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSkillContent {
    pub skill: AgentSkillItem,
    pub content: String,
}

pub(super) struct SkillDir {
    pub(super) scope: AgentSkillScope,
    pub(super) path: PathBuf,
    pub(super) read_only: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalSkill {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    /// Prefix group (text before the first '-'); UI may collapse same-prefix
    /// skills (e.g. `minimax-search`, `minimax-tts` → group `minimax`).
    pub group: String,
    /// Recorded in the global store (~/.dimo/skills).
    pub global: bool,
    /// Agents whose skill dirs currently carry this skill (snake_case keys).
    pub apps: Vec<String>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillMarketItem {
    pub id: String,
    pub skill_id: String,
    pub name: String,
    pub installs: Option<u64>,
    pub source: String,
    #[serde(default)]
    pub weekly_installs: Vec<u64>,
    #[serde(default)]
    pub is_official: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalSkillContent {
    pub id: String,
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum PluginSkillProjectionStatus {
    Projected,
    Removed,
    Collision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct PluginSkillProjectionResult {
    pub skill_id: String,
    pub agent_id: String,
    pub status: PluginSkillProjectionStatus,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillMarketDetail {
    pub description: Option<String>,
    pub content: Option<String>,
    pub installs: Option<u64>,
    #[serde(default)]
    pub weekly_installs: Vec<u64>,
    #[serde(default)]
    pub is_official: bool,
}
