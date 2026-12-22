//! MCP marketplace + per-agent native configuration.
//!
//! "Global" means writing an entry to every compatible agent's native MCP
//! config file (Claude `~/.claude.json`, Codex `~/.codex/config.toml`, Hermes
//! `~/.hermes/config.yaml`, …). Dimo does not keep a separate registry.
//!
//! All server specs are stored in a single canonical JSON shape
//! (`{type: "stdio"|"http"|"sse", …}`); per-agent writers translate that to
//! each agent's native format (TOML for Codex, YAML for Hermes, the
//! `local`/`remote` variant for OpenCode).

mod catalog;
mod config_io;
mod error;
mod local_servers;
mod marketplace;
mod official_registry;
mod paths;
mod smithery;
mod spec;
mod tools;
mod types;

#[cfg(test)]
mod tests;

// Internal re-exports consumed by `catalog.rs` via `super::*`.
pub use catalog::{
    CONNECTOR_CATEGORIES, MARKETPLACE_BUILTIN, MARKETPLACE_CONNECTOR_CATALOG,
    MARKETPLACE_OPEN_CONNECTOR, catalog_total_count, normalize_connector_category,
};
pub use config_io::{patch_grok_product_mcp_startup_timeout, read_session_forwarded_servers_sync};
pub use error::McpError;
use error::{bad, not_found};
pub use local_servers::{
    scan_local, scan_local_sync, uninstall_owned_servers, uninstall_server,
    uninstall_servers_best_effort, upsert_local_server,
};
pub use marketplace::{
    get_marketplace_server_detail, install_marketplace_server, list_marketplaces,
    search_marketplace_with_category,
};
pub use paths::with_saved_agent_environment;
use spec::canonicalize_spec;
pub use types::{
    LocalMcpServer, McpAppType, McpMarketplaceInstallOption, McpMarketplaceInstallParameter,
    McpMarketplaceItem, McpMarketplaceProvider, McpMarketplaceServerDetail,
};
use types::{
    collect_protocols_from_options, select_default_install_option, select_install_option,
    value_as_text,
};
