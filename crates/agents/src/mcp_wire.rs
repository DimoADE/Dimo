//! Wire-level helpers for the `session/new` `mcpServers` list.
//!
//! The Host assembles that list from independent sources — the global remote
//! server list, the injected companion, and the Agent's own config projection
//! (`~/.omp/agent/mcp.json`, `~/.dsh/mcp.json`, …). ACP adapters reject two
//! entries that normalize to the same name, so every merged list goes through
//! [`dedupe_by_name`] before it reaches the adapter.

use agent_client_protocol::schema::v1::McpServer;

/// The name an ACP adapter keys a `session/new.mcpServers` entry by.
pub(crate) fn server_name(server: &McpServer) -> &str {
    match server {
        McpServer::Stdio(server) => &server.name,
        McpServer::Http(server) => &server.name,
        McpServer::Sse(server) => &server.name,
        #[allow(unreachable_patterns)]
        _ => "",
    }
}

/// Keep the first entry for each name, preserving order. An entry without a
/// name cannot collide, so it survives.
pub(crate) fn dedupe_by_name(servers: Vec<McpServer>) -> Vec<McpServer> {
    let mut seen = std::collections::HashSet::new();
    servers
        .into_iter()
        .filter(|server| {
            let name = server_name(server);
            name.is_empty() || seen.insert(name.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::schema::v1::{McpServerHttp, McpServerSse, McpServerStdio};

    #[test]
    fn first_entry_wins_for_a_repeated_name() {
        let deduped = dedupe_by_name(vec![
            McpServer::Http(McpServerHttp::new("shared", "https://global")),
            McpServer::Stdio(McpServerStdio::new("shared", "agent-config")),
            McpServer::Sse(McpServerSse::new("events", "https://events")),
        ]);

        assert_eq!(deduped.len(), 2);
        assert!(
            matches!(&deduped[0], McpServer::Http(_)),
            "the global source keeps its entry"
        );
        assert!(matches!(&deduped[1], McpServer::Sse(server) if server.name == "events"));
    }

    #[test]
    fn distinct_names_survive_in_order() {
        let deduped = dedupe_by_name(vec![
            McpServer::Stdio(McpServerStdio::new("a", "a")),
            McpServer::Stdio(McpServerStdio::new("b", "b")),
        ]);

        assert_eq!(deduped.len(), 2);
        assert!(matches!(&deduped[0], McpServer::Stdio(server) if server.name == "a"));
        assert!(matches!(&deduped[1], McpServer::Stdio(server) if server.name == "b"));
    }
}
