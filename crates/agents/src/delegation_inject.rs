//! Host hook for injecting a per-connection companion MCP server into an agent's
//! ACP `session/new`.
//!
//! The delegation feature needs to launch a small companion MCP server alongside
//! a parent agent (so the parent's LLM gets the `delegate_to_agent` tools). The
//! companion must be minted a per-launch auth token, which lives in the app's
//! token registry — code this crate must not depend on. So `agents` only defines
//! the hook; the app installs a concrete [`DelegationInjector`] on the runtime.

use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::AgentId;

/// A stdio MCP server the host wants spliced into an agent's `session/new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectedMcpServer {
    pub name: String,
    pub command: PathBuf,
    pub args: Vec<String>,
}

/// Runtime-negotiated capabilities relevant to the Dimo companion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompanionCapabilities {
    pub accepts_session_mcp_servers: bool,
}

/// Public input seam for deciding whether and how to inject the companion.
#[derive(Debug, Clone, Copy)]
pub struct CompanionInjectionContext<'a> {
    pub parent_connection_id: &'a str,
    pub parent_conversation_id: Uuid,
    pub agent_id: &'a AgentId,
    pub working_root: &'a Path,
    pub capabilities: CompanionCapabilities,
}

/// Observable injection decision. Unsupported parents keep their normal ACP
/// session but expose a stable capability diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompanionInjection {
    Injected(InjectedMcpServer),
    Unsupported { code: &'static str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectedRemoteMcpTransport {
    Http,
    Sse,
}

#[derive(Debug, Clone)]
pub struct InjectedRemoteMcpServer {
    pub name: String,
    pub transport: InjectedRemoteMcpTransport,
    pub url: String,
    pub headers: Vec<(String, String)>,
}

/// Zero or more Host-owned stdio MCP servers for one ACP session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompanionInjectionList {
    Injected(Vec<InjectedMcpServer>),
    Unsupported { code: &'static str },
}

/// CLI binary path, `PATH` prefix directory, and scoped environment variables
/// injected into spawned agent child processes so `dimo` is available with zero
/// user configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InjectedCliEnvironment {
    pub cli_bin: Option<PathBuf>,
    pub prepend_path_dir: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

impl InjectedCliEnvironment {
    pub fn is_empty(&self) -> bool {
        self.cli_bin.is_none() && self.prepend_path_dir.is_none() && self.env.is_empty()
    }
}

/// A forwarded stdio MCP server paired with its resolved `(KEY, VALUE)` environment entries.
pub type ForwardedStdioServerEntry = (InjectedMcpServer, Vec<(String, String)>);

/// Boxed future returning conversation-scoped forwarded stdio MCP servers.
pub type ForwardedStdioServersFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Vec<ForwardedStdioServerEntry>> + Send + 'a>,
>;

/// Boxed future returning conversation-scoped remote MCP servers.
pub type RemoteMcpServersFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Vec<InjectedRemoteMcpServer>> + Send + 'a>>;

/// Asked, per new ACP session, for companion MCP servers to inject.
///
/// Implementations may mint + register a per-launch token as a side
/// effect; they must be cheap and non-blocking (called on the connection runner).
pub trait DelegationInjector: std::fmt::Debug + Send + Sync {
    fn companion(&self, context: CompanionInjectionContext<'_>) -> CompanionInjection;

    fn injected_stdio_servers(
        &self,
        context: CompanionInjectionContext<'_>,
    ) -> CompanionInjectionList {
        match self.companion(context) {
            CompanionInjection::Injected(server) => CompanionInjectionList::Injected(vec![server]),
            CompanionInjection::Unsupported { code } => {
                CompanionInjectionList::Unsupported { code }
            }
        }
    }

    fn injected_stdio_servers_async<'a>(
        &'a self,
        context: CompanionInjectionContext<'a>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = CompanionInjectionList> + Send + 'a>>
    {
        Box::pin(std::future::ready(self.injected_stdio_servers(context)))
    }

    fn forwarded_stdio_servers(&self, _agent_id: &AgentId) -> Vec<ForwardedStdioServerEntry> {
        Vec::new()
    }

    fn forwarded_stdio_servers_for_conversation(
        &self,
        _conversation_id: Uuid,
        agent_id: &AgentId,
    ) -> Vec<ForwardedStdioServerEntry> {
        self.forwarded_stdio_servers(agent_id)
    }

    fn forwarded_stdio_servers_for_conversation_async<'a>(
        &'a self,
        conversation_id: Uuid,
        _working_root: &'a Path,
        agent_id: &'a AgentId,
    ) -> ForwardedStdioServersFuture<'a> {
        Box::pin(std::future::ready(
            self.forwarded_stdio_servers_for_conversation(conversation_id, agent_id),
        ))
    }

    fn remote_servers(&self) -> Vec<InjectedRemoteMcpServer> {
        Vec::new()
    }

    fn remote_servers_for_agent(&self, _agent_id: &AgentId) -> Vec<InjectedRemoteMcpServer> {
        self.remote_servers()
    }

    fn remote_servers_for_conversation(
        &self,
        _conversation_id: Uuid,
    ) -> Vec<InjectedRemoteMcpServer> {
        self.remote_servers()
    }

    fn remote_servers_for_conversation_async<'a>(
        &'a self,
        conversation_id: Uuid,
        _working_root: &'a Path,
        _agent_id: &'a AgentId,
    ) -> RemoteMcpServersFuture<'a> {
        Box::pin(std::future::ready(
            self.remote_servers_for_conversation(conversation_id),
        ))
    }

    fn cli_environment(
        &self,
        _conversation_id: Uuid,
        _working_root: &Path,
        _agent_id: &AgentId,
    ) -> InjectedCliEnvironment {
        InjectedCliEnvironment::default()
    }
}
