//! Per-agent native MCP configuration dispatch.

use std::collections::BTreeMap;

use serde_json::Value;

use super::{error::McpError, types::McpAppType};

pub(super) mod json_agents;
pub(super) mod structured;

use json_agents::{
    read_antigravity_servers, read_auggie_servers, read_claude_servers, read_cline_servers,
    read_codebuddy_servers, read_command_code_servers, read_cursor_servers, read_deepseek_servers,
    read_kimi_code_servers, read_kiro_servers, read_omp_servers, read_openclaw_servers,
    read_pi_servers, read_qoder_servers, read_zcode_servers, remove_antigravity_server,
    remove_auggie_server, remove_claude_server, remove_cline_server, remove_codebuddy_server,
    remove_command_code_server, remove_cursor_server, remove_deepseek_server,
    remove_kimi_code_server, remove_kiro_server, remove_omp_server, remove_openclaw_server,
    remove_pi_server, remove_qoder_server, remove_zcode_server, upsert_antigravity_server,
    upsert_auggie_server, upsert_claude_server, upsert_cline_server, upsert_codebuddy_server,
    upsert_command_code_server, upsert_cursor_server, upsert_deepseek_server,
    upsert_kimi_code_server, upsert_kiro_server, upsert_omp_server, upsert_openclaw_server,
    upsert_pi_server, upsert_qoder_server, upsert_zcode_server,
};
pub(super) use structured::is_stored_twice;
pub use structured::patch_grok_product_mcp_startup_timeout;
use structured::{
    read_codex_servers, read_grok_servers, read_hermes_servers, read_muse_servers,
    read_opencode_servers, read_trae_servers, remove_codex_server, remove_grok_server,
    remove_hermes_server, remove_muse_server, remove_opencode_server, remove_trae_server,
    upsert_codex_server, upsert_grok_server, upsert_hermes_server, upsert_muse_server,
    upsert_opencode_server, upsert_trae_server,
};

/// Read stored MCP servers for agents whose ACP bridge mounts servers exclusively
/// from `session/new.mcpServers` rather than reading the config file on disk.
pub fn read_session_forwarded_servers_sync(agent_id: &str) -> BTreeMap<String, Value> {
    match agent_id {
        "deepseek_harness" | "deepseek" => read_deepseek_servers().unwrap_or_default(),
        "zcode" | "z_code" => read_zcode_servers().unwrap_or_default(),
        _ => BTreeMap::new(),
    }
}

pub(super) fn upsert_server_for_app(
    app: McpAppType,
    id: &str,
    spec: &Value,
) -> Result<(), McpError> {
    match app {
        McpAppType::ClaudeCode => upsert_claude_server(id, spec),
        McpAppType::Codex => upsert_codex_server(id, spec),
        McpAppType::OpenCode => upsert_opencode_server(id, spec),
        McpAppType::Antigravity => upsert_antigravity_server(id, spec),
        McpAppType::OpenClaw => upsert_openclaw_server(id, spec),
        McpAppType::Cline => upsert_cline_server(id, spec),
        McpAppType::Hermes => upsert_hermes_server(id, spec),
        McpAppType::CodeBuddy => upsert_codebuddy_server(id, spec),
        McpAppType::KimiCode => upsert_kimi_code_server(id, spec),
        McpAppType::Pi => upsert_pi_server(id, spec),
        McpAppType::Grok => upsert_grok_server(id, spec),
        McpAppType::Cursor => upsert_cursor_server(id, spec),
        McpAppType::DeepseekHarness => upsert_deepseek_server(id, spec),
        McpAppType::Qoder => upsert_qoder_server(id, spec),
        McpAppType::Kiro => upsert_kiro_server(id, spec),
        McpAppType::Auggie => upsert_auggie_server(id, spec),
        McpAppType::Trae => upsert_trae_server(id, spec),
        McpAppType::CommandCode => upsert_command_code_server(id, spec),
        McpAppType::ZCode => upsert_zcode_server(id, spec),
        McpAppType::Omp => upsert_omp_server(id, spec),
        McpAppType::MuseCode => upsert_muse_server(id, spec),
    }
}

pub(super) fn remove_server_for_app(app: McpAppType, id: &str) -> Result<bool, McpError> {
    match app {
        McpAppType::ClaudeCode => remove_claude_server(id),
        McpAppType::Codex => remove_codex_server(id),
        McpAppType::OpenCode => remove_opencode_server(id),
        McpAppType::Antigravity => remove_antigravity_server(id),
        McpAppType::OpenClaw => remove_openclaw_server(id),
        McpAppType::Cline => remove_cline_server(id),
        McpAppType::Hermes => remove_hermes_server(id),
        McpAppType::CodeBuddy => remove_codebuddy_server(id),
        McpAppType::KimiCode => remove_kimi_code_server(id),
        McpAppType::Pi => remove_pi_server(id),
        McpAppType::Grok => remove_grok_server(id),
        McpAppType::Cursor => remove_cursor_server(id),
        McpAppType::DeepseekHarness => remove_deepseek_server(id),
        McpAppType::Qoder => remove_qoder_server(id),
        McpAppType::Kiro => remove_kiro_server(id),
        McpAppType::Auggie => remove_auggie_server(id),
        McpAppType::Trae => remove_trae_server(id),
        McpAppType::CommandCode => remove_command_code_server(id),
        McpAppType::ZCode => remove_zcode_server(id),
        McpAppType::Omp => remove_omp_server(id),
        McpAppType::MuseCode => remove_muse_server(id),
    }
}

pub(super) fn read_servers_for_app(app: McpAppType) -> Result<BTreeMap<String, Value>, McpError> {
    match app {
        McpAppType::ClaudeCode => read_claude_servers(),
        McpAppType::Codex => read_codex_servers(),
        McpAppType::OpenCode => read_opencode_servers(),
        McpAppType::Antigravity => read_antigravity_servers(),
        McpAppType::OpenClaw => read_openclaw_servers(),
        McpAppType::Cline => read_cline_servers(),
        McpAppType::Hermes => read_hermes_servers(),
        McpAppType::CodeBuddy => read_codebuddy_servers(),
        McpAppType::KimiCode => read_kimi_code_servers(),
        McpAppType::Pi => read_pi_servers(),
        McpAppType::Grok => read_grok_servers(),
        McpAppType::Cursor => read_cursor_servers(),
        McpAppType::DeepseekHarness => read_deepseek_servers(),
        McpAppType::Qoder => read_qoder_servers(),
        McpAppType::Kiro => read_kiro_servers(),
        McpAppType::Auggie => read_auggie_servers(),
        McpAppType::Trae => read_trae_servers(),
        McpAppType::CommandCode => read_command_code_servers(),
        McpAppType::ZCode => read_zcode_servers(),
        McpAppType::Omp => read_omp_servers(),
        McpAppType::MuseCode => read_muse_servers(),
    }
}
