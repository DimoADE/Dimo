use anyhow::Error;
use executors::{executors::AgentKind, profile::ExecutorProfileId};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
pub use v8::{
    EditorConfig, EditorType, GitHubConfig, NotificationConfig, SendMessageShortcut, SoundFile,
    ThemeMode, UiLanguage,
};

pub use super::v2::NotificationWhen;
use crate::services::config::versions::v8;

fn default_git_branch_prefix() -> String {
    "vx".to_string()
}

fn default_pr_auto_description_enabled() -> bool {
    true
}

fn default_commit_reminder_enabled() -> bool {
    true
}

fn default_commit_reminder_line_threshold() -> u32 {
    10_000
}

fn default_prompt_enhancement_enabled() -> bool {
    false
}

fn default_prompt_enhancement_model() -> String {
    String::new()
}

fn default_prompt_enhancement_prompt() -> Option<String> {
    None
}

fn default_files_changed_default_collapsed() -> bool {
    true
}

fn default_ai_message_default_collapsed() -> bool {
    true
}

fn default_hide_model_thinking() -> bool {
    false
}

fn default_auto_update_enabled() -> bool {
    true
}

fn default_continue_conversations_after_restart() -> bool {
    true
}

fn default_multi_agent_enabled() -> bool {
    true
}

fn default_multi_agent_depth_limit() -> u32 {
    1
}

fn default_multi_agent_completed_cache_max_mb() -> u64 {
    512
}

fn default_multi_agent_conversation_list_default_days() -> u32 {
    7
}

fn default_multi_agent_delay_max_hours() -> u32 {
    24
}

/// Session options applied only when `delegate_to_agent` starts a child.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct MultiAgentAgentDefault {
    #[serde(default, alias = "modeId", skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    #[serde(
        default,
        alias = "configValues",
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub config_values: std::collections::BTreeMap<String, String>,
}

/// How links clicked inside conversation content are opened.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, TS, PartialEq, Eq)]
pub enum LinkOpenBehavior {
    /// Open with the system default browser.
    #[default]
    ExternalBrowser,
    /// Open inside the built-in Web Preview panel.
    BuiltinPreview,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CommitReminderMode {
    SeparateTurn,
    #[default]
    Smart,
}

/// Controls how Dimo exposes its built-in MCP tool catalog to agent sessions.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum McpExposureMode {
    #[default]
    Auto,
    Full,
    DeferredProxy,
}

impl McpExposureMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Full => "full",
            Self::DeferredProxy => "deferred_proxy",
        }
    }
}

/// Controls whether Dimo exposes internal product tooling via the native `dimo`
/// CLI + progressive skills or legacy internal MCP servers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AgentToolingMode {
    #[default]
    HybridCliFirst,
    McpLegacy,
    CliOnlyInternal,
}

impl AgentToolingMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::HybridCliFirst => "hybrid_cli_first",
            Self::McpLegacy => "mcp_legacy",
            Self::CliOnlyInternal => "cli_only_internal",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mcp_legacy" => Self::McpLegacy,
            "cli_only_internal" => Self::CliOnlyInternal,
            "hybrid_cli_first" => Self::HybridCliFirst,
            _ => Self::default(),
        }
    }
}

/// Controls how a newly submitted message is handled while the target
/// conversation already has an active running turn.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, TS, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum MessageSendMode {
    #[default]
    Queue,
    Insert,
}

impl MessageSendMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Insert => "insert",
        }
    }
}

fn default_auto_select_linked_repo_limit() -> Option<u32> {
    Some(16)
}

fn default_auto_cleanup_inactive_days() -> u32 {
    3
}

fn default_true() -> bool {
    true
}

/// Global settings controlling multi-project worktree isolation, auto-cleanup, and protection.
#[derive(Clone, Debug, Serialize, Deserialize, TS, PartialEq, Eq)]
#[ts(export)]
pub struct MultiRepoWorktreeSettings {
    /// Max number of linked git projects to auto-select when creating a new worktree session.
    /// `None` means never auto-select (manual selection only). Default: `Some(16)`.
    #[serde(default = "default_auto_select_linked_repo_limit")]
    pub auto_select_linked_repo_limit: Option<u32>,
    /// When true (default), worktree sessions may access member repos' original primary checkouts.
    #[serde(default = "default_true")]
    pub allow_primary_checkout_access: bool,
    /// When true (default), deleting a worktree bundle preserves local branches that still have
    /// unmerged commits relative to their base branch.
    #[serde(default = "default_true")]
    pub keep_unmerged_branches_on_cleanup: bool,
    /// When true (default), completed or archived workspaces are automatically cleaned after 1 hour.
    #[serde(default = "default_true")]
    pub auto_cleanup_completed_enabled: bool,
    /// When true (default), inactive workspaces are automatically cleaned after `auto_cleanup_inactive_days`.
    #[serde(default = "default_true")]
    pub auto_cleanup_inactive_enabled: bool,
    /// Inactivity window in days before an active workspace becomes eligible for auto-cleanup. Default: `3`.
    #[serde(default = "default_auto_cleanup_inactive_days")]
    pub auto_cleanup_inactive_days: u32,
    /// When true (default), automatic cleanup skips workspaces that still have uncommitted changes.
    #[serde(default = "default_true")]
    pub protect_uncommitted_changes: bool,
}

impl Default for MultiRepoWorktreeSettings {
    fn default() -> Self {
        Self {
            auto_select_linked_repo_limit: default_auto_select_linked_repo_limit(),
            allow_primary_checkout_access: true,
            keep_unmerged_branches_on_cleanup: true,
            auto_cleanup_completed_enabled: true,
            auto_cleanup_inactive_enabled: true,
            auto_cleanup_inactive_days: default_auto_cleanup_inactive_days(),
            protect_uncommitted_changes: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, TS)]
pub struct Config {
    pub config_version: String,
    pub theme: ThemeMode,
    pub executor_profile: ExecutorProfileId,
    pub disclaimer_acknowledged: bool,
    pub onboarding_acknowledged: bool,
    pub notifications: NotificationConfig,
    pub editor: EditorConfig,
    pub github: GitHubConfig,
    pub workspace_dir: Option<String>,
    pub last_app_version: Option<String>,
    pub show_release_notes: bool,
    #[serde(default)]
    pub language: UiLanguage,
    #[serde(default = "default_git_branch_prefix")]
    pub git_branch_prefix: String,
    #[serde(default = "default_pr_auto_description_enabled")]
    pub pr_auto_description_enabled: bool,
    #[serde(default)]
    pub pr_auto_description_prompt: Option<String>,
    #[serde(default)]
    pub pr_auto_description_agent_id: String,
    #[serde(default)]
    pub pr_auto_description_mode: Option<String>,
    #[serde(default)]
    pub pr_auto_description_session_config: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_commit_reminder_enabled")]
    pub commit_reminder_enabled: bool,
    #[serde(default)]
    pub commit_reminder_mode: CommitReminderMode,
    #[serde(default = "default_commit_reminder_line_threshold")]
    pub commit_reminder_line_threshold: u32,
    #[serde(default)]
    pub send_message_shortcut: SendMessageShortcut,
    #[serde(default = "default_prompt_enhancement_enabled")]
    pub prompt_enhancement_enabled: bool,
    #[serde(default = "default_prompt_enhancement_model")]
    pub prompt_enhancement_model: String,
    #[serde(default)]
    pub prompt_enhancement_agent_id: String,
    #[serde(default)]
    pub prompt_enhancement_mode: Option<String>,
    #[serde(default)]
    pub prompt_enhancement_session_config: std::collections::BTreeMap<String, String>,
    #[serde(default = "default_prompt_enhancement_prompt")]
    pub prompt_enhancement_prompt: Option<String>,
    /// Opt-in: show the compact-context action in the session input box.
    #[serde(default)]
    pub compact_context_enabled: bool,
    #[serde(default)]
    pub default_terminal_shell: Option<String>,
    #[serde(default = "default_files_changed_default_collapsed")]
    pub files_changed_default_collapsed: bool,
    #[serde(default = "default_ai_message_default_collapsed")]
    pub ai_message_default_collapsed: bool,
    /// Hide model thinking / reasoning blocks in conversation transcripts.
    #[serde(default = "default_hide_model_thinking")]
    pub hide_model_thinking: bool,
    /// Opt-in entry for connecting a newly created Dimo conversation to an
    /// existing Agent-managed ACP session in the selected workspace.
    #[serde(default)]
    pub previous_session_continuation_enabled: bool,
    /// Automatically reconnect and continue conversations whose active turn was
    /// interrupted by an app exit or crash when the host restarts.
    #[serde(default = "default_continue_conversations_after_restart")]
    pub continue_conversations_after_restart: bool,
    /// Automatically check for app releases on startup.
    #[serde(default = "default_auto_update_enabled")]
    pub auto_update_enabled: bool,
    /// Opt-in: surface locally captured crash reports on startup so the user
    /// can review the full content and choose to file a GitHub issue.
    /// Capture itself is always local-only; nothing is sent automatically.
    #[serde(default)]
    pub crash_reports_enabled: bool,
    /// How links clicked in conversation content open: system browser or the
    /// built-in Web Preview panel.
    #[serde(default)]
    pub link_open_behavior: LinkOpenBehavior,
    /// Host collaboration space. Default on. Only new sessions pick up
    /// the MCP tools and skill.
    #[serde(default = "default_multi_agent_enabled")]
    pub multi_agent_enabled: bool,
    #[serde(default = "default_multi_agent_depth_limit")]
    pub multi_agent_depth_limit: u32,
    #[serde(default = "default_multi_agent_completed_cache_max_mb")]
    #[ts(type = "number")]
    pub multi_agent_completed_cache_max_mb: u64,
    #[serde(default = "default_multi_agent_conversation_list_default_days")]
    pub multi_agent_conversation_list_default_days: u32,
    #[serde(default = "default_multi_agent_delay_max_hours")]
    pub multi_agent_delay_max_hours: u32,
    #[serde(default)]
    pub multi_agent_agent_defaults: std::collections::BTreeMap<String, MultiAgentAgentDefault>,
    #[serde(default)]
    pub mcp_exposure_mode: McpExposureMode,
    #[serde(default)]
    pub agent_tooling_mode: AgentToolingMode,
    /// How newly submitted messages behave while a normal conversation turn is running.
    #[serde(default)]
    pub message_send_mode: MessageSendMode,
    /// Optional override for collaboration spaces (Bot DMs and group chats).
    /// When `None`, follows `message_send_mode`.
    #[serde(default)]
    pub collaboration_message_send_mode: Option<MessageSendMode>,
    /// Global settings controlling multi-project worktree isolation and cleanup.
    #[serde(default)]
    pub worktree_settings: MultiRepoWorktreeSettings,
}

impl Config {
    fn from_v8_config(old_config: v8::Config) -> Self {
        Self {
            config_version: "v9".to_string(),
            theme: old_config.theme,
            executor_profile: old_config.executor_profile,
            disclaimer_acknowledged: old_config.disclaimer_acknowledged,
            onboarding_acknowledged: old_config.onboarding_acknowledged,
            notifications: old_config.notifications,
            editor: old_config.editor,
            github: old_config.github,
            workspace_dir: old_config.workspace_dir,
            last_app_version: old_config.last_app_version,
            show_release_notes: old_config.show_release_notes,
            language: old_config.language,
            git_branch_prefix: old_config.git_branch_prefix,
            pr_auto_description_enabled: old_config.pr_auto_description_enabled,
            pr_auto_description_prompt: old_config.pr_auto_description_prompt,
            pr_auto_description_agent_id: String::new(),
            pr_auto_description_mode: None,
            pr_auto_description_session_config: std::collections::BTreeMap::new(),
            commit_reminder_enabled: old_config.commit_reminder_enabled,
            commit_reminder_mode: CommitReminderMode::default(),
            commit_reminder_line_threshold: default_commit_reminder_line_threshold(),
            send_message_shortcut: old_config.send_message_shortcut,
            prompt_enhancement_enabled: default_prompt_enhancement_enabled(),
            prompt_enhancement_model: default_prompt_enhancement_model(),
            prompt_enhancement_agent_id: String::new(),
            prompt_enhancement_mode: None,
            prompt_enhancement_session_config: std::collections::BTreeMap::new(),
            prompt_enhancement_prompt: default_prompt_enhancement_prompt(),
            compact_context_enabled: false,
            default_terminal_shell: None,
            files_changed_default_collapsed: default_files_changed_default_collapsed(),
            ai_message_default_collapsed: default_ai_message_default_collapsed(),
            hide_model_thinking: default_hide_model_thinking(),
            previous_session_continuation_enabled: false,
            continue_conversations_after_restart: default_continue_conversations_after_restart(),
            auto_update_enabled: default_auto_update_enabled(),
            crash_reports_enabled: false,
            link_open_behavior: LinkOpenBehavior::default(),
            multi_agent_enabled: default_multi_agent_enabled(),
            multi_agent_depth_limit: default_multi_agent_depth_limit(),
            multi_agent_completed_cache_max_mb: default_multi_agent_completed_cache_max_mb(),
            multi_agent_conversation_list_default_days:
                default_multi_agent_conversation_list_default_days(),
            multi_agent_delay_max_hours: default_multi_agent_delay_max_hours(),
            multi_agent_agent_defaults: std::collections::BTreeMap::new(),
            mcp_exposure_mode: McpExposureMode::default(),
            agent_tooling_mode: AgentToolingMode::default(),
            message_send_mode: MessageSendMode::default(),
            collaboration_message_send_mode: None,
            worktree_settings: MultiRepoWorktreeSettings::default(),
        }
    }

    pub fn effective_collaboration_message_send_mode(&self) -> MessageSendMode {
        self.collaboration_message_send_mode
            .unwrap_or(self.message_send_mode)
    }

    pub fn clamp_multi_agent(&mut self) {
        self.multi_agent_depth_limit = self.multi_agent_depth_limit.clamp(1, 8);
        self.multi_agent_completed_cache_max_mb =
            self.multi_agent_completed_cache_max_mb.min(1_000_000);
        self.multi_agent_conversation_list_default_days =
            self.multi_agent_conversation_list_default_days.clamp(1, 90);
        self.multi_agent_delay_max_hours = self.multi_agent_delay_max_hours.clamp(1, 168);
        self.multi_agent_agent_defaults.retain(|_, defaults| {
            defaults
                .mode_id
                .as_ref()
                .is_some_and(|mode| !mode.is_empty())
                || !defaults.config_values.is_empty()
        });
    }

    pub fn from_previous_version(raw_config: &str) -> Result<Self, Error> {
        let old_config = v8::Config::from(raw_config.to_string());
        Ok(Self::from_v8_config(old_config))
    }
}

impl From<String> for Config {
    fn from(raw_config: String) -> Self {
        if let Ok(mut config) = serde_json::from_str::<Config>(&raw_config)
            && config.config_version == "v9"
        {
            config.clamp_multi_agent();
            return config;
        }

        match Self::from_previous_version(&raw_config) {
            Ok(config) => {
                tracing::info!("Config upgraded to v9");
                config
            }
            Err(e) => {
                tracing::warn!("Config migration failed: {}, using default", e);
                Self::default()
            }
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: "v9".to_string(),
            theme: ThemeMode::System,
            executor_profile: ExecutorProfileId::new(AgentKind::ClaudeCode),
            disclaimer_acknowledged: false,
            onboarding_acknowledged: false,
            notifications: NotificationConfig::default(),
            editor: EditorConfig::default(),
            github: GitHubConfig::default(),
            workspace_dir: None,
            last_app_version: None,
            show_release_notes: false,
            language: UiLanguage::default(),
            git_branch_prefix: default_git_branch_prefix(),
            pr_auto_description_enabled: true,
            pr_auto_description_prompt: None,
            pr_auto_description_agent_id: String::new(),
            pr_auto_description_mode: None,
            pr_auto_description_session_config: std::collections::BTreeMap::new(),
            commit_reminder_enabled: true,
            commit_reminder_mode: CommitReminderMode::default(),
            commit_reminder_line_threshold: default_commit_reminder_line_threshold(),
            send_message_shortcut: SendMessageShortcut::default(),
            prompt_enhancement_enabled: default_prompt_enhancement_enabled(),
            prompt_enhancement_model: default_prompt_enhancement_model(),
            prompt_enhancement_agent_id: String::new(),
            prompt_enhancement_mode: None,
            prompt_enhancement_session_config: std::collections::BTreeMap::new(),
            prompt_enhancement_prompt: default_prompt_enhancement_prompt(),
            compact_context_enabled: false,
            default_terminal_shell: None,
            files_changed_default_collapsed: default_files_changed_default_collapsed(),
            ai_message_default_collapsed: default_ai_message_default_collapsed(),
            hide_model_thinking: default_hide_model_thinking(),
            previous_session_continuation_enabled: false,
            continue_conversations_after_restart: default_continue_conversations_after_restart(),
            auto_update_enabled: default_auto_update_enabled(),
            crash_reports_enabled: false,
            link_open_behavior: LinkOpenBehavior::default(),
            multi_agent_enabled: default_multi_agent_enabled(),
            multi_agent_depth_limit: default_multi_agent_depth_limit(),
            multi_agent_completed_cache_max_mb: default_multi_agent_completed_cache_max_mb(),
            multi_agent_conversation_list_default_days:
                default_multi_agent_conversation_list_default_days(),
            multi_agent_delay_max_hours: default_multi_agent_delay_max_hours(),
            multi_agent_agent_defaults: std::collections::BTreeMap::new(),
            mcp_exposure_mode: McpExposureMode::default(),
            agent_tooling_mode: AgentToolingMode::default(),
            message_send_mode: MessageSendMode::default(),
            collaboration_message_send_mode: None,
            worktree_settings: MultiRepoWorktreeSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CommitReminderMode, Config};

    #[test]
    fn commit_reminders_default_to_a_ten_thousand_line_smart_mode() {
        let config = Config::default();

        assert_eq!(config.commit_reminder_mode, CommitReminderMode::Smart);
        assert_eq!(config.commit_reminder_line_threshold, 10_000);
    }

    #[test]
    fn older_v9_configs_receive_prompt_enhancement_agent_and_notify_when() {
        let mut saved = serde_json::to_value(Config::default()).expect("serialize config");
        let saved = saved.as_object_mut().expect("config object");
        saved.remove("prompt_enhancement_agent_id");
        saved.remove("prompt_enhancement_mode");
        saved.remove("prompt_enhancement_session_config");
        if let Some(notifications) = saved
            .get_mut("notifications")
            .and_then(|value| value.as_object_mut())
        {
            notifications.remove("notify_when");
        }

        let loaded: Config =
            serde_json::from_value(serde_json::Value::Object(saved.clone())).expect("load config");

        assert!(loaded.prompt_enhancement_agent_id.is_empty());
        assert!(loaded.prompt_enhancement_mode.is_none());
        assert!(loaded.prompt_enhancement_session_config.is_empty());
        assert_eq!(
            loaded.notifications.notify_when,
            super::NotificationWhen::Unfocused
        );
    }

    #[test]
    fn older_v9_configs_receive_commit_reminder_defaults() {
        let mut saved = serde_json::to_value(Config::default()).expect("serialize config");
        let saved = saved.as_object_mut().expect("config object");
        saved.remove("commit_reminder_mode");
        saved.remove("commit_reminder_line_threshold");

        let loaded: Config =
            serde_json::from_value(serde_json::Value::Object(saved.clone())).expect("load config");

        assert_eq!(loaded.commit_reminder_mode, CommitReminderMode::Smart);
        assert_eq!(loaded.commit_reminder_line_threshold, 10_000);
    }

    #[test]
    fn conversation_content_defaults_to_collapsed_with_visible_thinking() {
        let config = Config::default();

        assert!(config.files_changed_default_collapsed);
        assert!(config.ai_message_default_collapsed);
        assert!(!config.hide_model_thinking);
    }

    #[test]
    fn missing_conversation_preferences_keep_thinking_visible() {
        let mut saved = serde_json::to_value(Config::default()).expect("serialize config");
        let saved_object = saved.as_object_mut().expect("config object");
        saved_object.remove("files_changed_default_collapsed");
        saved_object.remove("ai_message_default_collapsed");
        saved_object.remove("hide_model_thinking");

        let loaded: Config = serde_json::from_value(saved).expect("load older v9 config");

        assert!(loaded.files_changed_default_collapsed);
        assert!(loaded.ai_message_default_collapsed);
        assert!(!loaded.hide_model_thinking);
    }

    #[test]
    fn compact_context_remains_off_by_default_and_when_absent_from_saved_config() {
        assert!(!Config::default().compact_context_enabled);

        let mut saved = serde_json::to_value(Config::default()).expect("serialize config");
        saved
            .as_object_mut()
            .expect("config object")
            .remove("compact_context_enabled");

        let loaded: Config = serde_json::from_value(saved).expect("load older v9 config");

        assert!(!loaded.compact_context_enabled);
    }

    #[test]
    fn previous_session_continuation_remains_off_when_absent_from_saved_config() {
        let mut saved = serde_json::to_value(Config::default()).expect("serialize config");
        saved
            .as_object_mut()
            .expect("config object")
            .remove("previous_session_continuation_enabled");

        let loaded: Config = serde_json::from_value(saved).expect("load older v9 config");

        assert!(!loaded.previous_session_continuation_enabled);
    }

    #[test]
    fn continue_conversations_after_restart_defaults_on_for_new_and_older_v9_configs() {
        assert!(Config::default().continue_conversations_after_restart);

        let mut saved = serde_json::to_value(Config::default()).expect("serialize config");
        saved
            .as_object_mut()
            .expect("config object")
            .remove("continue_conversations_after_restart");

        let loaded: Config = serde_json::from_value(saved).expect("load older v9 config");

        assert!(loaded.continue_conversations_after_restart);
    }

    #[test]
    fn older_v9_configs_receive_pr_description_agent_defaults() {
        let mut saved = serde_json::to_value(Config::default()).expect("serialize config");
        let saved = saved.as_object_mut().expect("config object");
        saved.remove("pr_auto_description_agent_id");
        saved.remove("pr_auto_description_mode");
        saved.remove("pr_auto_description_session_config");

        let loaded: Config =
            serde_json::from_value(serde_json::Value::Object(saved.clone())).expect("load config");

        assert!(loaded.pr_auto_description_agent_id.is_empty());
        assert!(loaded.pr_auto_description_mode.is_none());
        assert!(loaded.pr_auto_description_session_config.is_empty());
    }

    #[test]
    fn multi_agent_defaults_on_and_clamps_scalars() {
        let config = Config::default();
        assert!(config.multi_agent_enabled);
        assert_eq!(config.multi_agent_depth_limit, 1);
        assert_eq!(config.multi_agent_completed_cache_max_mb, 512);
        assert_eq!(config.multi_agent_conversation_list_default_days, 7);
        assert_eq!(config.multi_agent_delay_max_hours, 24);

        let mut saved = serde_json::to_value(Config::default()).expect("serialize");
        saved
            .as_object_mut()
            .expect("object")
            .remove("multi_agent_enabled");
        let loaded: Config = serde_json::from_value(saved).expect("load");
        assert!(loaded.multi_agent_enabled);
        assert_eq!(loaded.multi_agent_depth_limit, 1);

        let mut wide = Config {
            multi_agent_depth_limit: 99,
            multi_agent_completed_cache_max_mb: 2_000_000,
            multi_agent_conversation_list_default_days: 0,
            multi_agent_delay_max_hours: 999,
            ..Default::default()
        };
        wide.clamp_multi_agent();
        assert_eq!(wide.multi_agent_depth_limit, 8);
        assert_eq!(wide.multi_agent_completed_cache_max_mb, 1_000_000);
        assert_eq!(wide.multi_agent_conversation_list_default_days, 1);
        assert_eq!(wide.multi_agent_delay_max_hours, 168);
    }

    #[test]
    fn mcp_exposure_mode_defaults_to_auto_and_roundtrips_snake_case() {
        assert_eq!(
            Config::default().mcp_exposure_mode,
            super::McpExposureMode::Auto
        );

        let mut saved = serde_json::to_value(Config::default()).expect("serialize");
        saved
            .as_object_mut()
            .expect("object")
            .remove("mcp_exposure_mode");
        let loaded: Config = serde_json::from_value(saved).expect("load");
        assert_eq!(loaded.mcp_exposure_mode, super::McpExposureMode::Auto);

        let deferred: super::McpExposureMode =
            serde_json::from_str("\"deferred_proxy\"").expect("parse deferred_proxy");
        assert_eq!(deferred, super::McpExposureMode::DeferredProxy);
        assert_eq!(deferred.as_str(), "deferred_proxy");
        assert_eq!(
            serde_json::to_string(&super::McpExposureMode::Full).expect("serialize full"),
            "\"full\""
        );
    }

    #[test]
    fn agent_tooling_mode_defaults_to_hybrid_cli_first_and_roundtrips_snake_case() {
        assert_eq!(
            Config::default().agent_tooling_mode,
            super::AgentToolingMode::HybridCliFirst
        );

        let mut saved = serde_json::to_value(Config::default()).expect("serialize");
        saved
            .as_object_mut()
            .expect("object")
            .remove("agent_tooling_mode");
        let loaded: Config = serde_json::from_value(saved).expect("load older v9 config");
        assert_eq!(
            loaded.agent_tooling_mode,
            super::AgentToolingMode::HybridCliFirst
        );

        for (variant, expected) in [
            (super::AgentToolingMode::HybridCliFirst, "hybrid_cli_first"),
            (super::AgentToolingMode::McpLegacy, "mcp_legacy"),
            (
                super::AgentToolingMode::CliOnlyInternal,
                "cli_only_internal",
            ),
        ] {
            assert_eq!(variant.as_str(), expected);
            let quoted = format!("\"{expected}\"");
            assert_eq!(
                serde_json::to_string(&variant).expect("serialize mode"),
                quoted
            );
            let parsed: super::AgentToolingMode =
                serde_json::from_str(&quoted).expect("deserialize mode");
            assert_eq!(parsed, variant);
            assert_eq!(super::AgentToolingMode::from_str_lossy(expected), variant);
        }

        assert_eq!(
            super::AgentToolingMode::from_str_lossy("  MCP_LEGACY "),
            super::AgentToolingMode::McpLegacy
        );
        assert_eq!(
            super::AgentToolingMode::from_str_lossy("unknown_mode"),
            super::AgentToolingMode::HybridCliFirst
        );
    }

    #[test]
    fn message_send_mode_defaults_to_queue_and_collaboration_inherits_until_overridden() {
        let mut config = Config::default();
        assert_eq!(config.message_send_mode, super::MessageSendMode::Queue);
        assert_eq!(config.collaboration_message_send_mode, None);
        assert_eq!(
            config.effective_collaboration_message_send_mode(),
            super::MessageSendMode::Queue
        );

        // Changing main mode propagates to collaboration when no explicit override exists.
        config.message_send_mode = super::MessageSendMode::Insert;
        assert_eq!(
            config.effective_collaboration_message_send_mode(),
            super::MessageSendMode::Insert
        );

        // Setting an explicit collaboration override decouples it from main mode.
        config.collaboration_message_send_mode = Some(super::MessageSendMode::Queue);
        assert_eq!(
            config.effective_collaboration_message_send_mode(),
            super::MessageSendMode::Queue
        );

        // Older v9 configs without the new keys deserialize cleanly with defaults.
        let mut saved = serde_json::to_value(Config::default()).expect("serialize");
        let obj = saved.as_object_mut().expect("object");
        obj.remove("message_send_mode");
        obj.remove("collaboration_message_send_mode");
        let loaded: Config = serde_json::from_value(saved).expect("load");
        assert_eq!(loaded.message_send_mode, super::MessageSendMode::Queue);
        assert_eq!(loaded.collaboration_message_send_mode, None);
        assert_eq!(
            serde_json::to_string(&super::MessageSendMode::Insert).expect("serialize insert"),
            "\"insert\""
        );
    }

    #[test]
    fn multi_repo_worktree_settings_defaults_and_null_vs_omitted_roundtrip() {
        let defaults = Config::default();
        assert_eq!(
            defaults.worktree_settings,
            super::MultiRepoWorktreeSettings {
                auto_select_linked_repo_limit: Some(16),
                allow_primary_checkout_access: true,
                keep_unmerged_branches_on_cleanup: true,
                auto_cleanup_completed_enabled: true,
                auto_cleanup_inactive_enabled: true,
                auto_cleanup_inactive_days: 3,
                protect_uncommitted_changes: true,
            }
        );

        // Older v9 config without `worktree_settings` receives defaults.
        let mut saved = serde_json::to_value(&defaults).expect("serialize config");
        saved
            .as_object_mut()
            .expect("config object")
            .remove("worktree_settings");
        let loaded_missing_section: Config =
            serde_json::from_value(saved).expect("load older v9 config");
        assert_eq!(
            loaded_missing_section.worktree_settings,
            super::MultiRepoWorktreeSettings::default()
        );

        // Empty `worktree_settings` object applies each field's default.
        let from_empty_obj: super::MultiRepoWorktreeSettings =
            serde_json::from_str("{}").expect("deserialize empty object");
        assert_eq!(from_empty_obj.auto_select_linked_repo_limit, Some(16));
        assert!(from_empty_obj.allow_primary_checkout_access);
        assert!(from_empty_obj.keep_unmerged_branches_on_cleanup);
        assert!(from_empty_obj.auto_cleanup_completed_enabled);
        assert!(from_empty_obj.auto_cleanup_inactive_enabled);
        assert_eq!(from_empty_obj.auto_cleanup_inactive_days, 3);
        assert!(from_empty_obj.protect_uncommitted_changes);

        // Explicit `null` for `auto_select_linked_repo_limit` MUST produce `None`, NOT `Some(16)`.
        let from_explicit_null: super::MultiRepoWorktreeSettings =
            serde_json::from_str(r#"{"auto_select_linked_repo_limit": null}"#)
                .expect("deserialize explicit null");
        assert_eq!(from_explicit_null.auto_select_linked_repo_limit, None);
        assert!(from_explicit_null.allow_primary_checkout_access);
        assert!(from_explicit_null.keep_unmerged_branches_on_cleanup);

        // Full JSON round-trip preserves both `None` and explicit custom values.
        let custom_none = Config {
            worktree_settings: super::MultiRepoWorktreeSettings {
                auto_select_linked_repo_limit: None,
                allow_primary_checkout_access: true,
                keep_unmerged_branches_on_cleanup: false,
                auto_cleanup_completed_enabled: false,
                auto_cleanup_inactive_enabled: true,
                auto_cleanup_inactive_days: 14,
                protect_uncommitted_changes: false,
            },
            ..Config::default()
        };
        let raw_none = serde_json::to_string(&custom_none).expect("serialize custom_none");
        let roundtripped_none: Config =
            serde_json::from_str(&raw_none).expect("deserialize custom_none");
        assert_eq!(
            roundtripped_none.worktree_settings,
            custom_none.worktree_settings
        );

        let custom_limit = Config {
            worktree_settings: super::MultiRepoWorktreeSettings {
                auto_select_linked_repo_limit: Some(16),
                allow_primary_checkout_access: false,
                keep_unmerged_branches_on_cleanup: true,
                auto_cleanup_completed_enabled: true,
                auto_cleanup_inactive_enabled: false,
                auto_cleanup_inactive_days: 30,
                protect_uncommitted_changes: true,
            },
            ..Config::default()
        };
        let raw_limit = serde_json::to_string(&custom_limit).expect("serialize custom_limit");
        let roundtripped_limit: Config =
            serde_json::from_str(&raw_limit).expect("deserialize custom_limit");
        assert_eq!(
            roundtripped_limit.worktree_settings,
            custom_limit.worktree_settings
        );
    }
}
