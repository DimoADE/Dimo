//! Per-session delivery of conversation-scoped plugin MCP servers.
//!
//! A managed-runtime `content.mcp` server that declares a `conversation` /
//! `conversation.*` host scope acts on the Conversation it runs in, so it is not
//! projected into native Agent MCP config (shared by every session and blind to
//! the session's Conversation). Instead the Host adds it to each Agent session's
//! MCP list with that session's `DIMO_CONVERSATION_ID`, and binds the
//! Conversation to the plugin at that moment so the plugin's `conversation.*`
//! host calls work for that Conversation only.

use std::{collections::BTreeSet, path::PathBuf, sync::Arc};

use agents::{AgentId, AgentKind, InjectedMcpServer};
use db::{DbPool, models::plugin_host_store::PluginHostStore};
use serde_json::{Value, json};
use uuid::Uuid;

use super::plugin_projections::materialize_plugin_mcp_spec;

pub(crate) const CONVERSATION_ID_ENV: &str = "DIMO_CONVERSATION_ID";

pub(crate) fn with_session_bindings(
    plane: plugins::PluginControlPlane,
    pool: DbPool,
) -> plugins::PluginControlPlane {
    let store = PluginHostStore::from_pool(pool);
    plane.with_session_binding_revoker(move |id| {
        let store = store.clone();
        async move {
            store
                .revoke_mcp_session_conversation_bindings(&id)
                .await
                .map_err(|error| error.to_string())
        }
    })
}

/// A `managedRuntime.entrypoint` MCP server (a package stdio script) that
/// declares a `conversation` / `conversation.*` host scope acts on the
/// Conversation it runs in. Other shapes (`workerHttp`, host-family binaries,
/// static commands) are never conversation-scoped.
pub(crate) fn plugin_mcp_is_conversation_scoped(spec: &Value) -> bool {
    let Some(managed) = spec.get("managedRuntime") else {
        return false;
    };
    let entrypoint_runtime = managed.get("entrypoint").and_then(Value::as_str).is_some()
        && !matches!(
            managed.get("kind").and_then(Value::as_str),
            Some("workerHttp" | "hostFamilyBinary")
        );
    let mut scopes = managed
        .get("hostScopes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    entrypoint_runtime
        && scopes.any(|scope| scope == "conversation" || scope.starts_with("conversation."))
}

fn mcp_servers(plugin: &plugins::InstalledPlugin) -> impl Iterator<Item = (&String, &Value)> {
    plugin
        .mcp
        .get("mcpServers")
        .unwrap_or(&plugin.mcp)
        .as_object()
        .into_iter()
        .flatten()
}

fn enabled(catalog: Vec<plugins::InstalledPlugin>) -> Vec<plugins::InstalledPlugin> {
    catalog
        .into_iter()
        .filter(|plugin| plugin.activation == plugins::PluginActivation::Enabled)
        .collect()
}

/// Enabled plugins with their conversation-scoped MCP servers. Agents know a
/// server only by its projected name. A shared server keeps its name, and of
/// several scoped servers the first in catalog order gets it. The others are
/// left out before they can be granted a Conversation.
fn scoped_servers(
    catalog: Vec<plugins::InstalledPlugin>,
) -> Vec<(plugins::InstalledPlugin, Vec<(String, Value)>)> {
    let catalog = enabled(catalog);
    let mut names = catalog
        .iter()
        .flat_map(|plugin| super::plugin_projections::package_mcp_server_ids(&plugin.package))
        .map(|name| name.to_ascii_lowercase())
        .collect::<BTreeSet<_>>();
    let mut result = Vec::new();
    for plugin in catalog {
        let mut scoped = Vec::new();
        for (server_id, spec) in mcp_servers(&plugin) {
            if !plugin_mcp_is_conversation_scoped(spec) {
                continue;
            }
            let name = plugins::projected_mcp_server_id(plugin.id(), server_id, spec);
            if names.insert(name.to_ascii_lowercase()) {
                scoped.push((server_id.clone(), spec.clone()));
            } else {
                tracing::warn!(
                    plugin_id = plugin.id(),
                    mcp_id = %server_id,
                    %name,
                    "conversation-scoped plugin MCP not delivered: its name is taken"
                );
            }
        }
        if !scoped.is_empty() {
            result.push((plugin, scoped));
        }
    }
    result
}

/// Remove copies that an earlier version of these plugins left in native Agent
/// configs or the shared relay, under any name: sessions would still get one
/// that does not know its Conversation. Only entries that name the plugin as
/// their owner are removed.
fn remove_shared_copies(catalog: Vec<plugins::InstalledPlugin>) {
    let relay = crate::bot_mcp_relay::global_shared_plugin_mcp_relay();
    for plugin in enabled(catalog) {
        if !mcp_servers(&plugin).any(|(_, spec)| plugin_mcp_is_conversation_scoped(spec)) {
            continue;
        }
        let shared = super::plugin_projections::package_mcp_server_ids(&plugin.package);
        for name in relay.server_keys_of_plugin(plugin.id()) {
            if !shared.contains(&name) {
                relay.unregister_stateless_server(&name);
            }
        }
        services::services::mcp::uninstall_owned_servers(|name, spec| {
            !shared.iter().any(|shared| shared == name)
                && super::plugin_projections::spec_plugin_id(spec).as_deref() == Some(plugin.id())
        });
    }
}

/// Remove shared copies at startup and after every catalog change, because a
/// linked reload does not refresh its plugin's projections.
pub(crate) fn watch_shared_copies(
    control_plane: Arc<plugins::PluginControlPlane>,
) -> tokio::task::JoinHandle<()> {
    let mut changes = control_plane.subscribe_catalog_changes();
    tokio::spawn(async move {
        loop {
            if let Ok(catalog) = control_plane.catalog().await {
                remove_shared_copies(catalog);
            }
            if let Err(tokio::sync::broadcast::error::RecvError::Closed) = changes.recv().await {
                break;
            }
        }
    })
}

/// Add this session's own servers. One replaces a forwarded server of the same
/// name, which is an earlier shared copy that does not know its Conversation.
pub(crate) fn add_session_servers(
    forwarded: &mut Vec<(InjectedMcpServer, Vec<(String, String)>)>,
    session: Vec<(InjectedMcpServer, Vec<(String, String)>)>,
) {
    forwarded.retain(|(shared, _)| !session.iter().any(|(own, _)| own.name == shared.name));
    forwarded.extend(session);
}

pub struct PluginSessionMcp {
    store: PluginHostStore,
    control_plane: Arc<plugins::PluginControlPlane>,
    worker_runtime: Arc<plugins::PluginWorkerRuntimeProvider>,
    host_call: Arc<plugins::PluginHostCall>,
}

impl PluginSessionMcp {
    pub fn new(
        pool: DbPool,
        control_plane: Arc<plugins::PluginControlPlane>,
        worker_runtime: Arc<plugins::PluginWorkerRuntimeProvider>,
        host_call: Arc<plugins::PluginHostCall>,
    ) -> Self {
        Self {
            store: PluginHostStore::from_pool(pool),
            control_plane,
            worker_runtime,
            host_call,
        }
    }

    /// Conversation-scoped plugin MCP servers for one Agent session, each bound
    /// to `conversation_id`. Called while the executing Host assembles the
    /// session's MCP list; a server that fails to materialize is skipped.
    pub async fn servers_for_session(
        &self,
        conversation_id: Uuid,
        agent_id: &AgentId,
    ) -> Vec<(InjectedMcpServer, Vec<(String, String)>)> {
        if conversation_id.is_nil() {
            return Vec::new();
        }
        let mut servers = Vec::new();
        for (plugin, server_id, spec) in self.candidates(agent_id).await {
            if self
                .control_plane
                .active_generation(plugin.id())
                .await
                .is_none()
            {
                continue;
            }
            let projected_id = plugins::projected_mcp_server_id(plugin.id(), &server_id, &spec);
            let materialized = match materialize_plugin_mcp_spec(
                &self.control_plane,
                &self.worker_runtime,
                &self.host_call,
                &plugin,
                &server_id,
                &projected_id,
                spec,
            )
            .await
            {
                Ok(Some(materialized)) => materialized,
                Ok(None) => continue,
                Err(error) => {
                    tracing::warn!(
                        plugin_id = plugin.id(),
                        mcp_id = %server_id,
                        %conversation_id,
                        %error,
                        "conversation-scoped plugin MCP not delivered to session"
                    );
                    continue;
                }
            };
            if let Some(server) = self
                .admit(
                    &plugin,
                    &server_id,
                    &projected_id,
                    &materialized,
                    conversation_id,
                    agent_id,
                )
                .await
            {
                servers.push(server);
            }
        }
        servers
    }

    /// Enabled plugins' conversation-scoped MCP servers selected for `agent_id`.
    pub(crate) async fn candidates(
        &self,
        agent_id: &AgentId,
    ) -> Vec<(plugins::InstalledPlugin, String, Value)> {
        let Ok(catalog) = self.control_plane.catalog().await else {
            return Vec::new();
        };
        let mut candidates = Vec::new();
        for (plugin, scoped) in scoped_servers(catalog) {
            let desired = match self.desired_servers(plugin.id(), agent_id).await {
                Ok(desired) => desired,
                Err(error) => {
                    tracing::warn!(plugin_id = plugin.id(), %error, "plugin MCP binding read failed");
                    continue;
                }
            };
            for (server_id, spec) in scoped {
                if desired.allows(&server_id) {
                    candidates.push((plugin.clone(), server_id, spec));
                }
            }
        }
        candidates
    }

    /// Turn a materialized spec into the session's stdio server and bind the
    /// Conversation to the plugin. Returns `None` (and grants nothing) when the
    /// spec is not a stdio command or the plugin stopped being enabled.
    pub(crate) async fn admit(
        &self,
        plugin: &plugins::InstalledPlugin,
        server_id: &str,
        projected_id: &str,
        materialized: &Value,
        conversation_id: Uuid,
        agent_id: &AgentId,
    ) -> Option<(InjectedMcpServer, Vec<(String, String)>)> {
        let server = stdio_server(projected_id, materialized, conversation_id)?;
        let plugin_id = plugin.id();
        // Keep the activation stable until the grant is committed.
        let (_guard, generation) = self.control_plane.lock_mcp_delivery(plugin).await?;
        let token = materialized["env"][plugins::HOST_CALL_TOKEN_ENV].as_str()?;
        if !self.host_call.token_matches(token, plugin_id, generation) {
            return None;
        }
        let evidence = json!({
            "conversationId": conversation_id.to_string(),
            "mcpId": server_id,
            "agentId": agent_id.as_str(),
            "origin": "mcp_session",
        });
        if let Err(error) = self
            .store
            .bind_conversation_for_mcp_session(plugin_id, conversation_id, generation, &evidence)
            .await
        {
            tracing::warn!(plugin_id, %conversation_id, %error, "plugin conversation bind failed");
            return None;
        }
        Some(server)
    }

    async fn desired_servers(
        &self,
        plugin_id: &str,
        agent_id: &AgentId,
    ) -> Result<DesiredServers, String> {
        let rows = self
            .store
            .list_plugin_mcp_bindings(plugin_id)
            .await
            .map_err(|error| error.to_string())?;
        let configured = rows
            .iter()
            .map(|row| row.mcp_id.clone())
            .collect::<BTreeSet<_>>();
        // Agents outside the known list, such as ACP Registry agents, have no
        // rows and can't be chosen one by one. They follow "all Agents".
        let known = agents::skills::skill_capable_agent_ids();
        let listed = known.iter().any(|known| same_agent(known, agent_id));
        let selected = configured
            .iter()
            .filter(|server_id| {
                let chosen = |agent: &dyn Fn(&str) -> bool| {
                    rows.iter()
                        .any(|row| row.desired && row.mcp_id == **server_id && agent(&row.agent_id))
                };
                if listed {
                    chosen(&|row_agent| same_agent(row_agent, agent_id))
                } else {
                    known
                        .iter()
                        .all(|known| chosen(&|row_agent| row_agent == known))
                }
            })
            .cloned()
            .collect();
        Ok(DesiredServers {
            configured,
            selected,
        })
    }
}

/// Agent selection saved for a plugin's MCP servers. A plugin with no saved
/// rows has never been configured and its servers go to every Agent, like a
/// native projection with the default all-agents selection. A server that is
/// new to a configured plugin, as after a linked reload, goes to the Agents
/// selected for the plugin's other servers, like a projection refresh.
struct DesiredServers {
    configured: BTreeSet<String>,
    selected: BTreeSet<String>,
}

impl DesiredServers {
    fn allows(&self, server_id: &str) -> bool {
        if self.configured.contains(server_id) {
            self.selected.contains(server_id)
        } else {
            self.configured.is_empty() || !self.selected.is_empty()
        }
    }
}

fn same_agent(saved: &str, agent_id: &AgentId) -> bool {
    if saved == agent_id.as_str() {
        return true;
    }
    match (
        AgentKind::from_lenient(saved),
        AgentKind::from_lenient(agent_id.as_str()),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn stdio_server(
    name: &str,
    spec: &Value,
    conversation_id: Uuid,
) -> Option<(InjectedMcpServer, Vec<(String, String)>)> {
    let command = spec.get("command")?.as_str()?.trim();
    if command.is_empty() {
        return None;
    }
    let args = spec
        .get("args")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let mut env = spec
        .get("env")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(key, _)| key.as_str() != CONVERSATION_ID_ENV)
        .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_owned())))
        .collect::<Vec<_>>();
    env.push((CONVERSATION_ID_ENV.to_owned(), conversation_id.to_string()));
    Some((
        InjectedMcpServer {
            name: name.to_owned(),
            command: PathBuf::from(command),
            args,
        },
        env,
    ))
}

#[cfg(test)]
#[path = "plugin_session_mcp_tests.rs"]
mod tests;
