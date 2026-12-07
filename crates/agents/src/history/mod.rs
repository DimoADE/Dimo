use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use api_types::AgentKind;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use ts_rs::TS;

mod codex;
mod common;
mod cursor;
mod deepseek;
mod jsonl;
mod muse;
mod providers;
mod scan;
mod sources;
mod sqlite;
mod structured;
#[cfg(test)]
mod tests;

pub(crate) use codex::is_codex_hidden_user_text;
use common::{image_placeholder, parse_jsonl_history, session_id_from_value, title_from_content};
pub use scan::{
    HistoryPathDestination, HistoryScanEntry, LocalHistoryDestination,
    LocalHistoryImportJobSnapshot, LocalHistoryImportJobStatus, LocalHistoryImportLogEntry,
    LocalHistoryImportPhase, LocalHistoryImportProgress, LocalHistoryImportResult,
    LocalHistoryImportSelection, LocalHistoryScanFolder, LocalHistoryScanPage,
    LocalHistoryScanProgress, LocalHistoryScanSession, LocalHistorySessionStatus,
    build_local_history_scan_page, history_folder_name, load_configured_history_session,
    match_history_destination, merge_history_sources, normalize_history_path,
    scan_configured_history, scan_configured_history_with_progress,
};
pub use sources::{configured_history_sources, default_history_sources};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
#[ts(export)]
pub enum ImportedAgentMessageRole {
    User,
    Assistant,
    System,
    Tool,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImportedAgentMessage {
    pub role: ImportedAgentMessageRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
    #[serde(
        default,
        skip_serializing_if = "ImportedAgentMessageMetadata::is_empty"
    )]
    pub metadata: ImportedAgentMessageMetadata,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImportedAgentMessageMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_input: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_output: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// Log identity the agent accepts as an AIR fork `messageId`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_message_id: Option<String>,
}

impl ImportedAgentMessage {
    pub fn imported_agent_message_id(&self, index: usize) -> String {
        self.metadata
            .agent_message_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("imported-message-{index}"))
    }
}

impl ImportedAgentMessageMetadata {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ImportedAgentSession {
    pub source_agent: AgentKind,
    pub external_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<PathBuf>,
    pub messages: Vec<ImportedAgentMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_source_path: Option<PathBuf>,
}

impl ImportedAgentSession {
    pub fn cap_payloads(&mut self) {
        if self.messages.len() > jsonl::MAX_HISTORY_MESSAGES {
            self.messages.truncate(jsonl::MAX_HISTORY_MESSAGES);
        }
        for message in &mut self.messages {
            message.content = match message.role {
                ImportedAgentMessageRole::Tool => {
                    crate::conversation::cap_preview_bytes(std::mem::take(&mut message.content))
                }
                _ => jsonl::cap_history_text(std::mem::take(&mut message.content)),
            };
            message.metadata.raw_input = message
                .metadata
                .raw_input
                .take()
                .map(crate::conversation::cap_json_value);
            message.metadata.raw_output = message
                .metadata
                .raw_output
                .take()
                .map(crate::conversation::cap_json_value);
        }
    }

    pub fn activity_times(&self) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let mut earliest = None;
        let mut latest = None;
        for timestamp in self
            .messages
            .iter()
            .filter_map(|message| message.created_at)
        {
            earliest =
                Some(earliest.map_or(timestamp, |current: DateTime<Utc>| current.min(timestamp)));
            latest =
                Some(latest.map_or(timestamp, |current: DateTime<Utc>| current.max(timestamp)));
        }
        match (earliest, latest) {
            (Some(created_at), Some(updated_at)) => Some((created_at, updated_at)),
            _ => source_file_mtime(self.raw_source_path.as_deref()).map(|time| (time, time)),
        }
    }
}

fn source_file_mtime(path: Option<&Path>) -> Option<DateTime<Utc>> {
    let modified = path?.metadata().ok()?.modified().ok()?;
    Some(DateTime::<Utc>::from(modified))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AgentHistorySource {
    pub agent_type: AgentKind,
    pub path: PathBuf,
}

#[derive(Debug, Error)]
pub enum AgentHistoryError {
    #[error("history source does not exist: {0}")]
    MissingSource(PathBuf),
    #[error("failed to read history source {path}: {error}")]
    Read { path: PathBuf, error: String },
    #[error("failed to parse history source {path}: {error}")]
    Parse { path: PathBuf, error: String },
}

pub fn import_history_source(
    source: &AgentHistorySource,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let mut sessions = Vec::new();
    visit_imported_sessions(source, |session| {
        sessions.push(session);
        true
    })?;
    Ok(sessions)
}

/// Yield one imported session at a time so scan/load never retain the whole
/// transcript tree. Database-backed agents still materialize their store once.
pub(super) fn visit_imported_sessions(
    source: &AgentHistorySource,
    mut on_session: impl FnMut(ImportedAgentSession) -> bool,
) -> Result<(), AgentHistoryError> {
    if !source.path.exists() {
        return Err(AgentHistoryError::MissingSource(source.path.clone()));
    }

    if is_database_history_source(source) {
        for session in import_database_history(source)? {
            if !on_session(session) {
                break;
            }
        }
        return Ok(());
    }

    let mut post = SessionPostProcess::new(source);
    for file in sources::history_files(source.agent_type, &source.path)? {
        let mut grouped: BTreeMap<String, ImportedAgentSession> = BTreeMap::new();
        for record in parse_history_file(source.agent_type, &file)? {
            grouped
                .entry(record.external_session_id.clone())
                .and_modify(|session| session.messages.extend(record.messages.clone()))
                .or_insert(record);
        }
        for session in grouped.into_values() {
            let Some(session) = post.finalize(session) else {
                continue;
            };
            if !on_session(session) {
                return Ok(());
            }
        }
    }
    Ok(())
}

fn is_database_history_source(source: &AgentHistorySource) -> bool {
    (matches!(source.agent_type, AgentKind::Opencode | AgentKind::Hermes) && source.path.is_file())
        || source.agent_type == AgentKind::Cursor
        || source.agent_type == AgentKind::Antigravity
}

fn import_database_history(
    source: &AgentHistorySource,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    let sessions = if matches!(source.agent_type, AgentKind::Opencode | AgentKind::Hermes)
        && source.path.is_file()
    {
        sqlite::import_agent_database(source.agent_type, &source.path)?
    } else if source.agent_type == AgentKind::Cursor {
        cursor::import_cursor_stores(&source.path)?
    } else {
        sqlite::import_antigravity_conversations(&source.path)?
    };
    Ok(cap_imported_sessions(sessions))
}

struct SessionPostProcess {
    agent_type: AgentKind,
    source_path: PathBuf,
    kimi_workspaces: Option<BTreeMap<String, PathBuf>>,
    codex_titles: BTreeMap<PathBuf, BTreeMap<String, String>>,
}

impl SessionPostProcess {
    fn new(source: &AgentHistorySource) -> Self {
        Self {
            agent_type: source.agent_type,
            source_path: source.path.clone(),
            kimi_workspaces: None,
            codex_titles: BTreeMap::new(),
        }
    }

    fn finalize(&mut self, mut session: ImportedAgentSession) -> Option<ImportedAgentSession> {
        session.cap_payloads();
        match self.agent_type {
            AgentKind::KimiCode => providers::apply_kimi_workspace(
                &self.source_path,
                &mut session,
                &mut self.kimi_workspaces,
            ),
            AgentKind::Grok => {
                if !providers::apply_grok_summary(&mut session) {
                    return None;
                }
                providers::apply_grok_ask_answers(&mut session);
            }
            AgentKind::Codex => {
                codex::apply_codex_session_index_title(&mut session, &mut self.codex_titles)
            }
            _ => {}
        }
        Some(session)
    }
}

fn cap_imported_sessions(mut sessions: Vec<ImportedAgentSession>) -> Vec<ImportedAgentSession> {
    for session in &mut sessions {
        session.cap_payloads();
    }
    sessions
}

pub(super) fn parse_history_file(
    agent_type: AgentKind,
    path: &Path,
) -> Result<Vec<ImportedAgentSession>, AgentHistoryError> {
    if agent_type == AgentKind::Codex
        && path.extension().and_then(|extension| extension.to_str()) == Some("jsonl")
    {
        return codex::parse_codex_rollout(path);
    }
    if agent_type == AgentKind::MuseCode {
        return muse::parse_muse_session_jsonl(path);
    }
    if agent_type == AgentKind::DeepseekHarness
        && path.file_name().and_then(|name| name.to_str()) == Some("session.jsonl.zstd")
    {
        let raw = deepseek::read_zstd_prefix(path)?;
        return deepseek::parse_deepseek_history(path, &raw);
    }
    let raw = std::fs::read_to_string(path).map_err(|error| AgentHistoryError::Read {
        path: path.to_path_buf(),
        error: error.to_string(),
    })?;
    match (
        agent_type,
        path.extension().and_then(|extension| extension.to_str()),
    ) {
        (AgentKind::DeepseekHarness, Some("jsonl")) => deepseek::parse_deepseek_history(path, &raw),
        (AgentKind::Pi, Some("jsonl")) => providers::parse_pi_session(path, &raw),
        (AgentKind::Omp, Some("jsonl")) => providers::parse_omp_session(path, &raw),
        (
            AgentKind::ClaudeCode | AgentKind::Openclaw | AgentKind::Codebuddy | AgentKind::Qoder,
            Some("jsonl"),
        ) => structured::parse_structured_jsonl(agent_type, path, &raw),
        (AgentKind::Antigravity, Some("jsonl")) => providers::parse_gemini_jsonl_chat(path, &raw),
        (AgentKind::Antigravity, Some("json")) => providers::parse_gemini_chat(path, &raw),
        (AgentKind::Cline, Some("json")) => providers::parse_cline_task(path, &raw),
        (_, Some("jsonl")) => common::parse_jsonl_history(agent_type, path, &raw),
        _ => common::parse_json_history(agent_type, path, &raw),
    }
}
