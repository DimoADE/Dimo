//! Declarative `CommandSpec` single source of truth for `dimo` CLI.
//!
//! Three consumers read from this single registry with zero drift:
//! 1. Argument Parser (`args.rs`) — resolves command-aware boolean vs value flags.
//! 2. Help Renderer (`--help` / `dimo help <domain> [subcmd]`).
//! 3. Machine Discovery (`dimo agent-context --json [--domain <name>]`).

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};

use crate::skills;

/// Official top-level `dimo <domain>` slots reserved exclusively for built-in CLI commands.
/// Plugins can NEVER register, modify, or shadow any of these domains; plugin CLI commands
/// execute strictly under `dimo x`.
pub const RESERVED_OFFICIAL_DOMAINS: &[&str] = &[
    "status",
    "open",
    "serve",
    "host",
    "agent",
    "search",
    "ask",
    "agent-context",
    "skills",
    "cli",
    "item",
    "worker",
    "bot",
    "group",
    "session",
    "task",
    "worktree",
    "file",
    "terminal",
    "project",
    "env",
    "space",
    "feedback",
    "approval",
    "secret",
    "browser",
    "pulse",
    "workflow",
    "connector",
    "google",
    "slack",
    "linear",
    "github",
    "plugin",
    "x",
    "ext",
    "help",
    "version",
];

/// Local authoring subcommands under `dimo plugin` delegated to bundled `plugin-cli`.
pub const PLUGIN_AUTHORING_SUBCOMMANDS: &[&str] = &[
    "init",
    "validate",
    "build",
    "test",
    "dev",
    "reload",
    "pack",
    "toolchain",
    "run",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagType {
    Bool,
    String,
    U64,
    Payload,
}

impl FlagType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::String => "string",
            Self::U64 => "u64",
            Self::Payload => "payload",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FlagSpec {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub kind: FlagType,
    pub required: bool,
    pub repeatable: bool,
    pub description: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct PositionalSpec {
    pub name: &'static str,
    pub required: bool,
    pub description: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct CommandSpec {
    pub domain: &'static str,
    pub subcommand: &'static str,
    pub aliases: &'static [&'static str],
    pub summary: &'static str,
    pub usage: &'static str,
    pub positionals: &'static [PositionalSpec],
    pub flags: &'static [FlagSpec],
    pub examples: &'static [&'static str],
    pub notes: &'static [&'static str],
}

#[derive(Debug, Clone, Copy)]
pub struct DomainMeta {
    pub domain: &'static str,
    pub summary: &'static str,
    pub skill_topic: Option<&'static str>,
}

#[derive(Debug, Clone, Copy)]
pub struct GlobalFlagSpec {
    pub flag: &'static str,
    pub aliases: &'static [&'static str],
    pub description: &'static str,
}

pub const GLOBAL_FLAGS: &[GlobalFlagSpec] = &[
    GlobalFlagSpec {
        flag: "--json",
        aliases: &[],
        description: "Emit structured JSON envelope { ok, data, meta } (default when stdout is non-TTY).",
    },
    GlobalFlagSpec {
        flag: "--pretty",
        aliases: &[],
        description: "Emit human-readable output (default on TTY).",
    },
    GlobalFlagSpec {
        flag: "--env <environment-id>",
        aliases: &[],
        description: "Target a paired remote Dimo Host (default: local).",
    },
    GlobalFlagSpec {
        flag: "--idempotency-key <id>",
        aliases: &["--retry-launch"],
        description: "Replay-safe OperationId for mutating calls.",
    },
    GlobalFlagSpec {
        flag: "--timeout <seconds>",
        aliases: &[],
        description: "Override HTTP or wait timeout in seconds.",
    },
    GlobalFlagSpec {
        flag: "-h, --help",
        aliases: &[],
        description: "Show top-level, domain, or subcommand help.",
    },
    GlobalFlagSpec {
        flag: "-V, --version",
        aliases: &[],
        description: "Show CLI version.",
    },
];

pub const DOMAIN_METAS: &[DomainMeta] = &[
    // Host lifecycle, discovery & agent inspection
    DomainMeta {
        domain: "status",
        summary: "Host connectivity, runtime-endpoint.json, CLI PATH install & active caller context",
        skill_topic: Some("workspace"),
    },
    DomainMeta {
        domain: "open",
        summary: "Launch Dimo Desktop (or headless dimo-server) if unreachable and wait until healthy",
        skill_topic: Some("workspace"),
    },
    DomainMeta {
        domain: "serve",
        summary: "Start headless Dimo Host via sibling dimo-server (forwards stdio & exit code)",
        skill_topic: Some("workspace"),
    },
    DomainMeta {
        domain: "host",
        summary: "Cloud relay login/logout, host status, device pairing & custom tunnels",
        skill_topic: Some("workspace"),
    },
    DomainMeta {
        domain: "agent",
        summary: "Inspect installed coding agents, exact model catalogs, diagnostics & registry installs",
        skill_topic: Some("workspace"),
    },
    DomainMeta {
        domain: "search",
        summary: "Full-text search across conversation history",
        skill_topic: Some("orchestration"),
    },
    DomainMeta {
        domain: "ask",
        summary: "Ask the user 1..=4 structured multiple-choice questions and wait for answers",
        skill_topic: Some("connectors"),
    },
    DomainMeta {
        domain: "agent-context",
        summary: "Full machine-readable JSON schema of official & active plugin CLI commands",
        skill_topic: Some("orchestration"),
    },
    DomainMeta {
        domain: "skills",
        summary: "Progressive version-locked CLI Markdown guides & installed disk skills",
        skill_topic: None,
    },
    DomainMeta {
        domain: "cli",
        summary: "Global terminal PATH installation management",
        skill_topic: None,
    },
    // Workbench: worktrees, files, terminals & projects
    DomainMeta {
        domain: "worktree",
        summary: "Managed git worktree lifecycle, status, switch, diffs & ps overview",
        skill_topic: Some("workspace"),
    },
    DomainMeta {
        domain: "file",
        summary: "Open files, diffs & changed files as Workbench editor tabs",
        skill_topic: Some("workspace"),
    },
    DomainMeta {
        domain: "terminal",
        summary: "Live Host-managed PTY terminals (list, create, read, send, wait, close)",
        skill_topic: Some("workspace"),
    },
    DomainMeta {
        domain: "project",
        summary: "Registered Dimo projects (list, read, create, clone)",
        skill_topic: Some("orchestration"),
    },
    // Multi-agent orchestration & Bot v2
    DomainMeta {
        domain: "env",
        summary: "Host capabilities, paired remote links & workspace topology",
        skill_topic: Some("orchestration"),
    },
    DomainMeta {
        domain: "session",
        summary: "Durable agent sessions, history inspection, steering, waiting & handoffs",
        skill_topic: Some("orchestration"),
    },
    DomainMeta {
        domain: "task",
        summary: "One-shot delegated tasks (delegate, status, cancel)",
        skill_topic: Some("orchestration"),
    },
    DomainMeta {
        domain: "item",
        summary: "Bot v2 persistent work items with optimistic locking",
        skill_topic: Some("bots"),
    },
    DomainMeta {
        domain: "worker",
        summary: "Observable Bot Workers (dispatch, batch-dispatch, inspect, steer, respond, cancel, transfer)",
        skill_topic: Some("bots"),
    },
    DomainMeta {
        domain: "bot",
        summary: "Bot v2 records, connector offers, Google guided setup, memory & automations",
        skill_topic: Some("bots"),
    },
    DomainMeta {
        domain: "group",
        summary: "Multi-Bot GroupSpaces (list, get, create, update)",
        skill_topic: Some("bots"),
    },
    DomainMeta {
        domain: "space",
        summary: "BotSpace and GroupSpace messaging via companion broker",
        skill_topic: Some("bots"),
    },
    DomainMeta {
        domain: "feedback",
        summary: "Real-time user steering notes for the active turn",
        skill_topic: Some("connectors"),
    },
    DomainMeta {
        domain: "approval",
        summary: "Human approval gate request",
        skill_topic: Some("connectors"),
    },
    DomainMeta {
        domain: "secret",
        summary: "Async non-blocking masked secret collection card",
        skill_topic: Some("connectors"),
    },
    // Built-in browser
    DomainMeta {
        domain: "browser",
        summary: "Built-in browser automation (22 operations: tabs, snapshot, DOM actions, storage, cookies, PDF)",
        skill_topic: Some("browser"),
    },
    // Pulse & Workflows
    DomainMeta {
        domain: "pulse",
        summary: "Pulse event automation (catalog, event-define, event-emit, timer, rule-save, rule-dry-run, subscribe)",
        skill_topic: Some("pulse"),
    },
    DomainMeta {
        domain: "workflow",
        summary: "Dual-Primitive Workflow DAGs (local CAS authoring + Host validation, publishing, runs & approvals)",
        skill_topic: Some("workflow"),
    },
    // Built-in SaaS connectors
    DomainMeta {
        domain: "connector",
        summary: "Universal Host SaaS connector gateway (list, tools, call)",
        skill_topic: Some("connectors"),
    },
    DomainMeta {
        domain: "google",
        summary: "Google Workspace CLI shortcut (Gmail, Calendar, Drive, Docs, Sheets, Contacts)",
        skill_topic: Some("connectors"),
    },
    DomainMeta {
        domain: "slack",
        summary: "Slack CLI shortcut (channels, users, read, post, search)",
        skill_topic: Some("connectors"),
    },
    DomainMeta {
        domain: "linear",
        summary: "Linear CLI shortcut (teams, search, get, create, update, comment)",
        skill_topic: Some("connectors"),
    },
    DomainMeta {
        domain: "github",
        summary: "GitHub CLI shortcut (repos, file, issues, issue-get, issue-create, comment, prs, runs)",
        skill_topic: Some("connectors"),
    },
    // Plugins & isolated plugin CLI seam
    DomainMeta {
        domain: "plugin",
        summary: "Plugin runtime management (Host) & local plugin authoring toolchain",
        skill_topic: Some("plugins"),
    },
    DomainMeta {
        domain: "x",
        summary: "Isolated plugin-contributed CLI commands (dimo x <namespace|publisher/id> <subcmd>)",
        skill_topic: Some("plugins"),
    },
];

const fn fl(
    name: &'static str,
    aliases: &'static [&'static str],
    kind: FlagType,
    required: bool,
    repeatable: bool,
    description: &'static str,
) -> FlagSpec {
    FlagSpec {
        name,
        aliases,
        kind,
        required,
        repeatable,
        description,
    }
}

const fn pos(name: &'static str, required: bool, description: &'static str) -> PositionalSpec {
    PositionalSpec {
        name,
        required,
        description,
    }
}

pub const COMMAND_SPECS: &[CommandSpec] = &[
    // ── Host Lifecycle, Discovery & Meta ─────────────────────────────────────
    CommandSpec {
        domain: "status",
        subcommand: "",
        aliases: &[],
        summary: "Check Host connectivity, runtime-endpoint.json, CLI PATH install & active caller context.",
        usage: "dimo status [--json]",
        positionals: &[],
        flags: &[],
        examples: &["dimo status --json"],
        notes: &["Never leaks raw bearer or session tokens."],
    },
    CommandSpec {
        domain: "open",
        subcommand: "",
        aliases: &[],
        summary: "Launch Dimo Desktop (or headless dimo-server) if Host is unreachable and wait until healthy.",
        usage: "dimo open [--headless] [--wait-timeout <seconds>]",
        positionals: &[],
        flags: &[
            fl("headless", &[], FlagType::Bool, false, false, "Launch sibling dimo-server headless instead of Desktop UI."),
            fl("wait-timeout", &[], FlagType::U64, false, false, "Seconds to wait for Host health (default: 15)."),
        ],
        examples: &["dimo open --json", "dimo open --headless --wait-timeout 20 --json"],
        notes: &["Returns exit code 10 if Host does not become healthy before timeout."],
    },
    CommandSpec {
        domain: "serve",
        subcommand: "",
        aliases: &[],
        summary: "Start headless Dimo Host via sibling dimo-server (forwards stdio and exact exit code).",
        usage: "dimo serve [--port <n>] [--lan | --local] [--rotate-token]",
        positionals: &[],
        flags: &[
            fl("port", &[], FlagType::U64, false, false, "HTTP listen port (default: 17891)."),
            fl("lan", &[], FlagType::Bool, false, false, "Bind to LAN interfaces."),
            fl("local", &[], FlagType::Bool, false, false, "Bind strictly to 127.0.0.1."),
            fl("rotate-token", &[], FlagType::Bool, false, false, "Rotate the server access token on startup."),
        ],
        examples: &["dimo serve --local --port 17891"],
        notes: &["Transparently forwards all remaining args to sibling dimo-server."],
    },
    CommandSpec {
        domain: "host",
        subcommand: "login",
        aliases: &[],
        summary: "Sign this Host into Dimo cloud relay via sibling dimo-server.",
        usage: "dimo host login",
        positionals: &[],
        flags: &[],
        examples: &["dimo host login"],
        notes: &[],
    },
    CommandSpec {
        domain: "host",
        subcommand: "logout",
        aliases: &[],
        summary: "Sign out of Dimo cloud relay via sibling dimo-server.",
        usage: "dimo host logout",
        positionals: &[],
        flags: &[],
        examples: &["dimo host logout"],
        notes: &[],
    },
    CommandSpec {
        domain: "host",
        subcommand: "status",
        aliases: &[],
        summary: "Show Host connectivity and cloud-relay identity via sibling dimo-server.",
        usage: "dimo host status [--json]",
        positionals: &[],
        flags: &[],
        examples: &["dimo host status"],
        notes: &[],
    },
    CommandSpec {
        domain: "host",
        subcommand: "pairing",
        aliases: &[],
        summary: "Generate a device pairing code via sibling dimo-server.",
        usage: "dimo host pairing [--preset companion|workstation] [--ttl 30m|1h|6h|1d|7d|30d]",
        positionals: &[],
        flags: &[
            fl("preset", &[], FlagType::String, false, false, "Device permission preset (companion|workstation)."),
            fl("ttl", &[], FlagType::String, false, false, "Pairing lifetime (5m, 15m, 30m, 1h, 6h, 1d, 7d, 30d)."),
        ],
        examples: &["dimo host pairing --preset workstation --ttl 1h"],
        notes: &[],
    },
    CommandSpec {
        domain: "host",
        subcommand: "tunnel",
        aliases: &[],
        summary: "Manage custom Host tunnel endpoints (list, add-url, remove-url).",
        usage: "dimo host tunnel <list | add-url <url> [--label <name>] [--skip-probe] | remove-url <id|url>>",
        positionals: &[pos("action", true, "Tunnel action: list, add-url, or remove-url.")],
        flags: &[
            fl("label", &[], FlagType::String, false, false, "Optional label for add-url."),
            fl("skip-probe", &[], FlagType::Bool, false, false, "Skip reachability probe when adding URL."),
        ],
        examples: &["dimo host tunnel list", "dimo host tunnel add-url https://host.example.com --label prod"],
        notes: &[],
    },
    // ── Agent Discovery & Management ─────────────────────────────────────────
    CommandSpec {
        domain: "agent",
        subcommand: "list",
        aliases: &[],
        summary: "List available/installed coding agents, engine mode (Native/ACP), and auth status.",
        usage: "dimo agent list [--all] [--refresh]",
        positionals: &[],
        flags: &[
            fl("all", &[], FlagType::Bool, false, false, "Include retired or uninstalled agents."),
            fl("refresh", &[], FlagType::Bool, false, false, "Refresh local runtime detection."),
        ],
        examples: &["dimo agent list --json", "dimo agent list --all --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "agent",
        subcommand: "models",
        aliases: &[],
        summary: "List exact provider model IDs, default model, and reasoning/effort controls for an agent.",
        usage: "dimo agent models <agent-id> [--refresh] [--provider <id>]",
        positionals: &[pos("agent-id", true, "Agent ID (e.g. codex, claude_code, antigravity).")],
        flags: &[
            fl("refresh", &[], FlagType::Bool, false, false, "Check freshness / force live model catalog refresh."),
            fl("provider", &["provider-instance-id"], FlagType::String, false, false, "Optional provider instance ID."),
        ],
        examples: &["dimo agent models codex --json", "dimo agent models claude_code --refresh --json"],
        notes: &["Use exact returned model IDs when passing --model to session launch or worker dispatch."],
    },
    CommandSpec {
        domain: "agent",
        subcommand: "detail",
        aliases: &[],
        summary: "Inspect binary path, version, runtime mode, and diagnostics for a coding agent.",
        usage: "dimo agent detail <agent-id>",
        positionals: &[pos("agent-id", true, "Agent ID.")],
        flags: &[],
        examples: &["dimo agent detail claude_code --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "agent",
        subcommand: "install",
        aliases: &[],
        summary: "Install a coding agent CLI via Host Registry (falls back to sibling dimo-server offline).",
        usage: "dimo agent install <agent-id> [--yes]",
        positionals: &[pos("agent-id", true, "Agent ID to install.")],
        flags: &[fl("yes", &[], FlagType::Bool, false, false, "Auto-confirm installation prompts.")],
        examples: &["dimo agent install codex --yes --json"],
        notes: &[],
    },
    // ── Search, Ask, Agent Context, Skills, CLI ──────────────────────────────
    CommandSpec {
        domain: "search",
        subcommand: "",
        aliases: &[],
        summary: "Full-text search across conversation history.",
        usage: "dimo search <query> [--project <id>] [--workspace <id>] [--limit <n>] [--offset <n>]",
        positionals: &[pos("query", true, "Search query string.")],
        flags: &[
            fl("query", &[], FlagType::String, false, false, "Search query (alternative to positional)."),
            fl("project", &["project-id"], FlagType::String, false, false, "Filter by project ID."),
            fl("workspace", &["workspace-id"], FlagType::String, false, false, "Filter by workspace ID."),
            fl("limit", &[], FlagType::U64, false, false, "Maximum number of results."),
            fl("offset", &[], FlagType::U64, false, false, "Pagination offset."),
        ],
        examples: &["dimo search \"migration\" --limit 10 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "ask",
        subcommand: "",
        aliases: &[],
        summary: "Ask the user 1..=4 structured multiple-choice questions and wait for answers.",
        usage: "dimo ask --question <text> [--header <label>] --option <label[::desc]> --option <label[::desc]> [--multi-select] | --file <questions.json|->",
        positionals: &[pos("question", false, "Question text (alternative to --question).")],
        flags: &[
            fl("question", &[], FlagType::Payload, false, false, "Question text (literal, @file, or -)."),
            fl("header", &[], FlagType::String, false, false, "Short chip label (<= 12 chars)."),
            fl("option", &[], FlagType::String, false, true, "Choice option (`Label` or `Label::Description`, 2..=4)."),
            fl("multi-select", &[], FlagType::Bool, false, false, "Allow selecting multiple options."),
            fl("file", &[], FlagType::Payload, false, false, "JSON questions payload file, @file, or -."),
        ],
        examples: &["dimo ask --question \"Deploy now?\" --header \"Deploy\" --option \"Yes\" --option \"No\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "agent-context",
        subcommand: "",
        aliases: &[],
        summary: "Emit full machine-readable JSON schema of official & active plugin CLI commands.",
        usage: "dimo agent-context [--domain <name>] [--json]",
        positionals: &[],
        flags: &[fl("domain", &[], FlagType::String, false, false, "Filter output to a single CLI domain.")],
        examples: &["dimo agent-context --json", "dimo agent-context --domain browser --json"],
        notes: &["Dynamically merges active `dimo x` plugin commands when Host is reachable."],
    },
    CommandSpec {
        domain: "skills",
        subcommand: "list",
        aliases: &[],
        summary: "List embedded version-locked progressive skill topics.",
        usage: "dimo skills list [--json]",
        positionals: &[],
        flags: &[],
        examples: &["dimo skills list --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "skills",
        subcommand: "installed",
        aliases: &[],
        summary: "List built-in topics and installed disk skills across Dimo and Agent directories.",
        usage: "dimo skills installed [--json]",
        positionals: &[],
        flags: &[],
        examples: &["dimo skills installed --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "skills",
        subcommand: "get",
        aliases: &[],
        summary: "Print a version-locked Markdown guide for a topic (raw Markdown, never JSON-wrapped).",
        usage: "dimo skills get <topic>",
        positionals: &[pos("topic", true, "Topic name (orchestration, workspace, bots, handoffs, browser, pulse, workflow, connectors, plugins).")],
        flags: &[],
        examples: &["dimo skills get workspace", "dimo skills get plugins"],
        notes: &[],
    },
    CommandSpec {
        domain: "cli",
        subcommand: "status",
        aliases: &[],
        summary: "Inspect global PATH installation status of the `dimo` binary.",
        usage: "dimo cli status [--dir <path>]",
        positionals: &[],
        flags: &[fl("dir", &[], FlagType::String, false, false, "Target installation directory override.")],
        examples: &["dimo cli status --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "cli",
        subcommand: "install",
        aliases: &[],
        summary: "Install `dimo` into the global user bin directory and register PATH.",
        usage: "dimo cli install [--dir <path>] [--force] [--no-path]",
        positionals: &[],
        flags: &[
            fl("dir", &[], FlagType::String, false, false, "Target installation directory."),
            fl("force", &[], FlagType::Bool, false, false, "Overwrite conflicting non-Dimo binary."),
            fl("no-path", &[], FlagType::Bool, false, false, "Skip modifying user PATH."),
        ],
        examples: &["dimo cli install --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "cli",
        subcommand: "uninstall",
        aliases: &[],
        summary: "Remove the installed `dimo` link/copy from the user bin directory.",
        usage: "dimo cli uninstall [--dir <path>]",
        positionals: &[],
        flags: &[fl("dir", &[], FlagType::String, false, false, "Target installation directory.")],
        examples: &["dimo cli uninstall --json"],
        notes: &[],
    },
    // ── Workbench: Worktrees ─────────────────────────────────────────────────
    CommandSpec {
        domain: "worktree",
        subcommand: "status",
        aliases: &[],
        summary: "Inspect current conversation worktree status.",
        usage: "dimo worktree status",
        positionals: &[],
        flags: &[],
        examples: &["dimo worktree status --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worktree",
        subcommand: "switch",
        aliases: &[],
        summary: "Switch the current conversation to a new, existing, or root worktree at turn end.",
        usage: "dimo worktree switch [<branch|path|root>] [--strategy <kind>] [--branch <b>] [--base-ref <r>] [--workspace-id <id>] [--worktree-path <p>] [--start-from-origin] [--include-uncommitted] [--prompt <text|@file|->]",
        positionals: &[pos("target", false, "Branch name, existing worktree path, or `root`.")],
        flags: &[
            fl("strategy", &[], FlagType::String, false, false, "Switch strategy (new_worktree|existing_worktree|root)."),
            fl("branch", &[], FlagType::String, false, false, "Target branch name."),
            fl("base-ref", &[], FlagType::String, false, false, "Base git ref."),
            fl("title", &[], FlagType::String, false, false, "Optional title."),
            fl("workspace-id", &[], FlagType::String, false, false, "Existing workspace UUID."),
            fl("worktree-path", &[], FlagType::String, false, false, "Existing worktree filesystem path."),
            fl("start-from-origin", &[], FlagType::Bool, false, false, "Create branch from origin/<base-ref>."),
            fl("include-uncommitted", &[], FlagType::Bool, false, false, "Carry uncommitted changes into the new worktree."),
            fl("prompt", &[], FlagType::Payload, false, false, "Continuation prompt for the switched turn."),
        ],
        examples: &["dimo worktree switch feat/auth --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worktree",
        subcommand: "list",
        aliases: &[],
        summary: "List managed worktrees (all or filtered by project).",
        usage: "dimo worktree list [--project <id>] [--limit <n>]",
        positionals: &[],
        flags: &[
            fl("project", &["project-id"], FlagType::String, false, false, "Filter workspaces by project ID."),
            fl("limit", &[], FlagType::U64, false, false, "Maximum workspaces to return."),
        ],
        examples: &["dimo worktree list --json", "dimo worktree list --project proj_1 --limit 10 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worktree",
        subcommand: "show",
        aliases: &[],
        summary: "Inspect a managed worktree by ID or `current`.",
        usage: "dimo worktree show <id|current>",
        positionals: &[pos("id", true, "Workspace UUID or `current`.")],
        flags: &[],
        examples: &["dimo worktree show current --json", "dimo worktree show ws_123 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worktree",
        subcommand: "create",
        aliases: &[],
        summary: "Create a managed worktree (optionally starting an agent session in one call).",
        usage: "dimo worktree create --project <id> --branch <b> [--base-ref <r>] [--agent <a>] [--prompt <text|@file|->]",
        positionals: &[],
        flags: &[
            fl("project", &["project-id"], FlagType::String, true, false, "Project UUID."),
            fl("branch", &[], FlagType::String, true, false, "Branch name for the new worktree."),
            fl("base-ref", &[], FlagType::String, false, false, "Base git ref to branch from."),
            fl("agent", &["agent-id"], FlagType::String, false, false, "Optional agent ID to create a conversation immediately."),
            fl("prompt", &[], FlagType::Payload, false, false, "Optional initial prompt when --agent is provided."),
            fl("title", &[], FlagType::String, false, false, "Optional workspace/session title."),
        ],
        examples: &["dimo worktree create --project proj_1 --branch feat/cli --agent codex --prompt \"Add tests\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worktree",
        subcommand: "rm",
        aliases: &["remove", "delete"],
        summary: "Archive and remove a managed worktree.",
        usage: "dimo worktree rm <id> [--force]",
        positionals: &[pos("id", true, "Workspace UUID to remove.")],
        flags: &[fl("force", &[], FlagType::Bool, false, false, "Force removal and delete associated local branch.")],
        examples: &["dimo worktree rm ws_123 --force --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worktree",
        subcommand: "git-status",
        aliases: &[],
        summary: "Show structured modified/staged/untracked git status for a worktree.",
        usage: "dimo worktree git-status [id|current] [--repo <id>]",
        positionals: &[pos("id", false, "Workspace UUID or `current` (default: current).")],
        flags: &[fl("repo", &["repo-id"], FlagType::String, false, false, "Optional repo ID for multi-repo workspaces.")],
        examples: &["dimo worktree git-status current --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worktree",
        subcommand: "diff",
        aliases: &[],
        summary: "Show workspace file diff summary or single-file diff.",
        usage: "dimo worktree diff [id|current] [--file <path>] [--repo <id>]",
        positionals: &[pos("id", false, "Workspace UUID or `current` (default: current).")],
        flags: &[
            fl("file", &["path"], FlagType::String, false, false, "Filter diff to a specific file path."),
            fl("repo", &["repo-id"], FlagType::String, false, false, "Optional repo ID for multi-repo workspaces."),
        ],
        examples: &["dimo worktree diff current --file src/main.rs --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worktree",
        subcommand: "ps",
        aliases: &[],
        summary: "Compact orchestration overview across active worktrees, sessions, workers & terminals.",
        usage: "dimo worktree ps [--limit <n>] [--project <id>]",
        positionals: &[],
        flags: &[
            fl("limit", &[], FlagType::U64, false, false, "Maximum entries to return."),
            fl("project", &["project-id"], FlagType::String, false, false, "Optional project ID filter."),
        ],
        examples: &["dimo worktree ps --limit 20 --json"],
        notes: &[],
    },
    // ── Workbench: Files ─────────────────────────────────────────────────────
    CommandSpec {
        domain: "file",
        subcommand: "open",
        aliases: &[],
        summary: "Open a file tab in Workbench UI (background by default; --focus activates).",
        usage: "dimo file open <path> [--line <n>] [--column <n>] [--workspace <id>] [--focus]",
        positionals: &[pos("path", true, "Workspace-relative or absolute file path.")],
        flags: &[
            fl("line", &[], FlagType::U64, false, false, "1-based line number to reveal."),
            fl("column", &[], FlagType::U64, false, false, "1-based column number."),
            fl("workspace", &["workspace-id"], FlagType::String, false, false, "Target workspace UUID."),
            fl("focus", &[], FlagType::Bool, false, false, "Activate the opened editor tab."),
        ],
        examples: &["dimo file open crates/dimo-cli/src/main.rs --line 42 --focus --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "file",
        subcommand: "diff",
        aliases: &[],
        summary: "Open a file diff tab in Workbench UI.",
        usage: "dimo file diff <path> [--staged] [--workspace <id>] [--focus]",
        positionals: &[pos("path", true, "File path to diff.")],
        flags: &[
            fl("staged", &[], FlagType::Bool, false, false, "Show staged index diff instead of working tree."),
            fl("workspace", &["workspace-id"], FlagType::String, false, false, "Target workspace UUID."),
            fl("focus", &[], FlagType::Bool, false, false, "Activate the opened diff tab."),
        ],
        examples: &["dimo file diff src/lib.rs --staged --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "file",
        subcommand: "open-changed",
        aliases: &[],
        summary: "Open all changed files in the workspace for human review.",
        usage: "dimo file open-changed [--mode edit|diff|both] [--workspace <id>] [--focus]",
        positionals: &[],
        flags: &[
            fl("mode", &[], FlagType::String, false, false, "Tab open mode: edit, diff, or both (default: diff)."),
            fl("workspace", &["workspace-id"], FlagType::String, false, false, "Target workspace UUID."),
            fl("focus", &[], FlagType::Bool, false, false, "Activate the opened tabs."),
        ],
        examples: &["dimo file open-changed --mode diff --focus --json"],
        notes: &[],
    },
    // ── Workbench: Terminals ─────────────────────────────────────────────────
    CommandSpec {
        domain: "terminal",
        subcommand: "list",
        aliases: &[],
        summary: "List live Host-managed PTY terminals.",
        usage: "dimo terminal list [--workspace <id>]",
        positionals: &[],
        flags: &[fl("workspace", &["workspace-id"], FlagType::String, false, false, "Filter by workspace UUID.")],
        examples: &["dimo terminal list --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "terminal",
        subcommand: "create",
        aliases: &[],
        summary: "Create a persistent Host-managed PTY terminal in a workspace.",
        usage: "dimo terminal create [--workspace <id>] [--title <t>] [--command <cmd>] [--cwd <path>]",
        positionals: &[],
        flags: &[
            fl("workspace", &["workspace-id"], FlagType::String, false, false, "Workspace UUID."),
            fl("title", &[], FlagType::String, false, false, "Optional terminal title."),
            fl("command", &["initial-command"], FlagType::Payload, false, false, "Initial command to execute."),
            fl("cwd", &[], FlagType::String, false, false, "Optional working directory override."),
        ],
        examples: &["dimo terminal create --workspace ws_1 --title \"Dev Server\" --command \"pnpm dev\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "terminal",
        subcommand: "read",
        aliases: &[],
        summary: "Read bounded, SecretScanner-redacted output snapshot from a terminal.",
        usage: "dimo terminal read <terminal-id> [--lines <n>]",
        positionals: &[pos("terminal-id", true, "Terminal session UUID.")],
        flags: &[fl("lines", &[], FlagType::U64, false, false, "Maximum trailing lines to return.")],
        examples: &["dimo terminal read term_123 --lines 80 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "terminal",
        subcommand: "send",
        aliases: &[],
        summary: "Send text input, Enter, or Ctrl+C interrupt to a live terminal.",
        usage: "dimo terminal send <terminal-id> [--text <str|@file|->] [--enter] [--interrupt]",
        positionals: &[pos("terminal-id", true, "Terminal session UUID.")],
        flags: &[
            fl("text", &[], FlagType::Payload, false, false, "Text payload to write (literal, @file, or -)."),
            fl("enter", &[], FlagType::Bool, false, false, "Append a newline/Enter after text."),
            fl("interrupt", &[], FlagType::Bool, false, false, "Send Ctrl+C (SIGINT)."),
        ],
        examples: &["dimo terminal send term_123 --text \"cargo test\" --enter --json", "dimo terminal send term_123 --interrupt --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "terminal",
        subcommand: "wait",
        aliases: &[],
        summary: "Wait until a live terminal exits, goes idle, or matches a regex pattern.",
        usage: "dimo terminal wait <terminal-id> --for exit|idle|pattern [--pattern <re>] [--timeout <s>]",
        positionals: &[pos("terminal-id", true, "Terminal session UUID.")],
        flags: &[
            fl("for", &[], FlagType::String, true, false, "Wait condition: exit, idle, or pattern."),
            fl("pattern", &[], FlagType::String, false, false, "Regex pattern (required when --for pattern)."),
        ],
        examples: &["dimo terminal wait term_123 --for pattern --pattern \"Listening on\" --timeout 30 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "terminal",
        subcommand: "close",
        aliases: &[],
        summary: "Close a Host-managed PTY terminal.",
        usage: "dimo terminal close <terminal-id>",
        positionals: &[pos("terminal-id", true, "Terminal session UUID.")],
        flags: &[],
        examples: &["dimo terminal close term_123 --json"],
        notes: &[],
    },
    // ── Projects & Env ───────────────────────────────────────────────────────
    CommandSpec {
        domain: "project",
        subcommand: "list",
        aliases: &[],
        summary: "List registered Dimo projects.",
        usage: "dimo project list [--query <q>]",
        positionals: &[],
        flags: &[fl("query", &[], FlagType::String, false, false, "Optional name/path filter.")],
        examples: &["dimo project list --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "project",
        subcommand: "read",
        aliases: &[],
        summary: "Inspect a registered Dimo project.",
        usage: "dimo project read <project-id>",
        positionals: &[pos("project-id", true, "Project UUID.")],
        flags: &[],
        examples: &["dimo project read proj_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "project",
        subcommand: "create",
        aliases: &[],
        summary: "Register a local folder/repository as a Dimo project.",
        usage: "dimo project create --path <dir> [--name <name>] [--branch <default-branch>]",
        positionals: &[],
        flags: &[
            fl("path", &[], FlagType::String, true, false, "Absolute directory path."),
            fl("name", &[], FlagType::String, false, false, "Display name."),
            fl("branch", &["default-main-branch"], FlagType::String, false, false, "Default main branch."),
        ],
        examples: &["dimo project create --path /repo/app --name App --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "project",
        subcommand: "clone",
        aliases: &[],
        summary: "Clone a remote git repository and register it as a Dimo project.",
        usage: "dimo project clone --url <git-url> [--dest <dir>] [--name <name>] [--branch <b>]",
        positionals: &[],
        flags: &[
            fl("url", &[], FlagType::String, true, false, "Git repository URL."),
            fl("dest", &["destination", "path"], FlagType::String, false, false, "Destination directory."),
            fl("name", &[], FlagType::String, false, false, "Project display name."),
            fl("branch", &[], FlagType::String, false, false, "Branch to check out."),
        ],
        examples: &["dimo project clone --url https://github.com/org/repo.git --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "env",
        subcommand: "capabilities",
        aliases: &[],
        summary: "Inspect Host orchestrator capabilities and installed agent readiness.",
        usage: "dimo env capabilities [--query <q>] [--refresh]",
        positionals: &[],
        flags: &[
            fl("query", &[], FlagType::String, false, false, "Optional capability filter."),
            fl("refresh", &[], FlagType::Bool, false, false, "Refresh capability cache."),
        ],
        examples: &["dimo env capabilities --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "env",
        subcommand: "links",
        aliases: &[],
        summary: "List paired remote Host environments.",
        usage: "dimo env links [--query <q>]",
        positionals: &[],
        flags: &[fl("query", &[], FlagType::String, false, false, "Optional search filter.")],
        examples: &["dimo env links --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "env",
        subcommand: "topology",
        aliases: &[],
        summary: "Inspect multi-host and Bot workspace topology.",
        usage: "dimo env topology [--include-offline] [--include-unavailable]",
        positionals: &[],
        flags: &[
            fl("include-offline", &[], FlagType::Bool, false, false, "Include offline remote Hosts."),
            fl("include-unavailable", &[], FlagType::Bool, false, false, "Include unavailable agents."),
        ],
        examples: &["dimo env topology --json"],
        notes: &[],
    },
    // ── Orchestration: Sessions & Tasks ──────────────────────────────────────
    CommandSpec {
        domain: "session",
        subcommand: "launch",
        aliases: &[],
        summary: "Launch a durable agent session (or batch via --batch-file).",
        usage: "dimo session launch --agent <id> [--project <id>] [--worktree new|existing|root] [--model <m>] [--prompt <t|@file|->] | --batch-file <spec.json>",
        positionals: &[],
        flags: &[
            fl("agent", &[], FlagType::String, false, false, "Target agent ID."),
            fl("provider", &["provider-instance-id"], FlagType::String, false, false, "Provider instance ID."),
            fl("model", &[], FlagType::String, false, false, "Exact model ID."),
            fl("options", &[], FlagType::Payload, false, false, "JSON model/engine options."),
            fl("project", &["project-id"], FlagType::String, false, false, "Project UUID."),
            fl("scratch", &[], FlagType::Bool, false, false, "Launch in a scratch workspace."),
            fl("title", &[], FlagType::String, false, false, "Session title."),
            fl("worktree", &[], FlagType::String, false, false, "Worktree mode: new, existing, or root."),
            fl("base-ref", &[], FlagType::String, false, false, "Base git ref."),
            fl("branch", &[], FlagType::String, false, false, "Branch name."),
            fl("worktree-path", &[], FlagType::String, false, false, "Existing worktree path."),
            fl("start-from-origin", &[], FlagType::Bool, false, false, "Start branch from origin."),
            fl("runtime-mode", &[], FlagType::String, false, false, "Runtime mode."),
            fl("interaction-mode", &[], FlagType::String, false, false, "Interaction mode."),
            fl("prompt", &["message"], FlagType::Payload, false, false, "Initial prompt (literal, @file, or -)."),
            fl("attachment", &[], FlagType::String, false, true, "Attachment file path (repeatable)."),
            fl("batch-file", &[], FlagType::Payload, false, false, "Batch threads JSON spec file."),
        ],
        examples: &["dimo session launch --agent codex --worktree new --prompt \"Audit auth\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "list",
        aliases: &[],
        summary: "List durable agent sessions.",
        usage: "dimo session list [--project <id>] [--workspace <id>] [--parent <id>] [--status <s>] [--query <q>] [--since-days <n>] [--limit <n>]",
        positionals: &[],
        flags: &[
            fl("project", &["project-id"], FlagType::String, false, false, "Filter by project ID."),
            fl("workspace", &["workspace-id"], FlagType::String, false, false, "Filter by workspace ID."),
            fl("parent", &["parent-conversation-id"], FlagType::String, false, false, "Filter by parent conversation ID."),
            fl("status", &[], FlagType::String, false, false, "Filter by status."),
            fl("query", &[], FlagType::String, false, false, "Search filter."),
            fl("since-days", &[], FlagType::U64, false, false, "Limit to sessions updated within N days."),
            fl("limit", &[], FlagType::U64, false, false, "Maximum sessions to return."),
        ],
        examples: &["dimo session list --limit 10 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "read",
        aliases: &[],
        summary: "Read transcript/messages from a durable session.",
        usage: "dimo session read <conversation-id> [--tail] [--limit <n>] [--max-chars <n>] [--item-id <id>...]",
        positionals: &[pos("conversation-id", true, "Conversation UUID.")],
        flags: &[
            fl("tail", &[], FlagType::Bool, false, false, "Read trailing messages."),
            fl("limit", &[], FlagType::U64, false, false, "Maximum messages to return."),
            fl("max-chars", &[], FlagType::U64, false, false, "Character budget."),
            fl("item-id", &[], FlagType::String, false, true, "Specific timeline item ID (repeatable)."),
        ],
        examples: &["dimo session read conv_123 --tail --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "send",
        aliases: &[],
        summary: "Send or steer a message into an existing session.",
        usage: "dimo session send <conversation-id> --message <text|@file|-> [--mode enqueue|steer]",
        positionals: &[pos("conversation-id", true, "Conversation UUID.")],
        flags: &[
            fl("message", &["prompt"], FlagType::Payload, true, false, "Message payload."),
            fl("mode", &[], FlagType::String, false, false, "Delivery mode: enqueue (default) or steer."),
        ],
        examples: &["dimo session send conv_123 --message \"Run unit tests\" --mode steer --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "wait",
        aliases: &[],
        summary: "Wait for a session turn or sequence update.",
        usage: "dimo session wait <conversation-id> [--after-sequence <n>] [--timeout <s>]",
        positionals: &[pos("conversation-id", true, "Conversation UUID.")],
        flags: &[fl("after-sequence", &[], FlagType::U64, false, false, "Wait until sequence exceeds N.")],
        examples: &["dimo session wait conv_123 --timeout 30 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "cancel",
        aliases: &[],
        summary: "Interrupt/cancel a running session turn.",
        usage: "dimo session cancel <conversation-id> [--reason <text>]",
        positionals: &[pos("conversation-id", true, "Conversation UUID.")],
        flags: &[fl("reason", &[], FlagType::Payload, false, false, "Optional cancellation reason.")],
        examples: &["dimo session cancel conv_123 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "transfer",
        aliases: &[],
        summary: "Fork or merge-back context across sessions/agents.",
        usage: "dimo session transfer <conversation-id> [--to-agent <id> | --to-session <id>] [--action fork|merge_back] [--title <t>] [--summary <s|@file>]",
        positionals: &[pos("conversation-id", true, "Source conversation UUID.")],
        flags: &[
            fl("to-agent", &["agent"], FlagType::String, false, false, "Target agent ID (fork)."),
            fl("to-session", &["target-conversation-id"], FlagType::String, false, false, "Target session UUID (merge_back)."),
            fl("action", &[], FlagType::String, false, false, "Transfer action (fork|merge_back)."),
            fl("title", &[], FlagType::String, false, false, "Optional title."),
            fl("summary", &[], FlagType::Payload, false, false, "Handoff summary."),
        ],
        examples: &["dimo session transfer conv_1 --to-agent claude_code --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "hand-to-bot",
        aliases: &[],
        summary: "Hand off a session to a Bot v2 Coordinator.",
        usage: "dimo session hand-to-bot <conversation-id> --bot <bot-id> [--title <t>] [--note <text|@file>]",
        positionals: &[pos("conversation-id", true, "Conversation UUID.")],
        flags: &[
            fl("bot", &["to-bot", "target-bot"], FlagType::String, true, false, "Target Bot ID."),
            fl("title", &[], FlagType::String, false, false, "Optional work item title."),
            fl("note", &[], FlagType::Payload, false, false, "Handoff note."),
        ],
        examples: &["dimo session hand-to-bot conv_1 --bot bot_alpha --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "info",
        aliases: &[],
        summary: "Inspect low-level companion session info and paginated history.",
        usage: "dimo session info [<conversation-id>] [--max-messages <n>] [--item-id <id>] [--after-item-id <id>] [--text-offset <n>] [--max-chars <n>] [--history-revision <n>]",
        positionals: &[pos("conversation-id", false, "Conversation UUID (defaults to current).")],
        flags: &[
            fl("max-messages", &[], FlagType::U64, false, false, "Maximum messages (1..=200)."),
            fl("item-id", &[], FlagType::String, false, false, "Fetch specific item ID."),
            fl("after-item-id", &[], FlagType::String, false, false, "Cursor item ID."),
            fl("text-offset", &[], FlagType::U64, false, false, "Character offset into item text."),
            fl("max-chars", &[], FlagType::U64, false, false, "Maximum characters."),
            fl("history-revision", &[], FlagType::U64, false, false, "Expected history revision."),
        ],
        examples: &["dimo session info conv_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "create",
        aliases: &[],
        summary: "Create a conversation via companion broker.",
        usage: "dimo session create [--agent <id>] [--role <id>] [--workspace <id>] [--title <t>] [--prompt <t|@file>] [--mode <id>] [--config <json>]",
        positionals: &[],
        flags: &[
            fl("agent", &["agent-id"], FlagType::String, false, false, "Agent ID."),
            fl("role", &["role-id"], FlagType::String, false, false, "Role ID."),
            fl("workspace", &["workspace-id"], FlagType::String, false, false, "Workspace UUID."),
            fl("title", &[], FlagType::String, false, false, "Title."),
            fl("prompt", &[], FlagType::Payload, false, false, "Initial prompt."),
            fl("mode", &["mode-id"], FlagType::String, false, false, "Mode ID."),
            fl("config", &[], FlagType::Payload, false, false, "JSON config values."),
        ],
        examples: &["dimo session create --agent codex --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "session",
        subcommand: "pending",
        aliases: &[],
        summary: "Read or respond to a session's pending permission/question request.",
        usage: "dimo session pending <conversation-id> [--respond <json|@file>] [--request-id <id>] [--decision <d>] [--option-id <id>]",
        positionals: &[pos("conversation-id", true, "Conversation UUID.")],
        flags: &[
            fl("respond", &[], FlagType::Payload, false, false, "JSON response payload."),
            fl("request-id", &[], FlagType::String, false, false, "Pending request ID."),
            fl("decision", &[], FlagType::String, false, false, "Decision string."),
            fl("option-id", &[], FlagType::String, false, false, "Selected option ID."),
        ],
        examples: &["dimo session pending conv_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "task",
        subcommand: "delegate",
        aliases: &[],
        summary: "Delegate a one-shot task to a coding agent.",
        usage: "dimo task delegate --agent <id> --prompt <text|@file|-> [--project <id>] [--isolation <kind>] [--branch <b>] [--base-ref <r>] [--model <m>]",
        positionals: &[],
        flags: &[
            fl("agent", &[], FlagType::String, true, false, "Target agent ID."),
            fl("prompt", &[], FlagType::Payload, true, false, "Task prompt."),
            fl("provider", &["provider-instance-id"], FlagType::String, false, false, "Provider instance ID."),
            fl("model", &[], FlagType::String, false, false, "Model ID."),
            fl("project", &["project-id"], FlagType::String, false, false, "Project UUID."),
            fl("options", &[], FlagType::Payload, false, false, "JSON target options."),
            fl("role", &[], FlagType::String, false, false, "Role label."),
            fl("isolation", &[], FlagType::String, false, false, "Isolation mode."),
            fl("worktree", &[], FlagType::String, false, false, "Worktree setting."),
            fl("branch", &[], FlagType::String, false, false, "Branch name."),
            fl("base-ref", &[], FlagType::String, false, false, "Base ref."),
            fl("mode", &[], FlagType::String, false, false, "Execution mode."),
        ],
        examples: &["dimo task delegate --agent codex --prompt \"Check CI logs\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "task",
        subcommand: "status",
        aliases: &[],
        summary: "Check status (or wait) for a delegated task run.",
        usage: "dimo task status <task-id> [--wait] [--timeout <s>]",
        positionals: &[pos("task-id", true, "Delegated run ID.")],
        flags: &[fl("wait", &[], FlagType::Bool, false, false, "Block until task completes.")],
        examples: &["dimo task status run_1 --wait --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "task",
        subcommand: "cancel",
        aliases: &[],
        summary: "Cancel a running delegated task.",
        usage: "dimo task cancel <task-id> [--reason <text>]",
        positionals: &[pos("task-id", true, "Delegated run ID.")],
        flags: &[fl("reason", &[], FlagType::Payload, false, false, "Optional cancellation reason.")],
        examples: &["dimo task cancel run_1 --json"],
        notes: &[],
    },
    // ── Bot v2: Item, Worker, Bot, Group, Space, Feedback, Approval, Secret ──
    CommandSpec {
        domain: "item",
        subcommand: "create",
        aliases: &[],
        summary: "Create a Bot v2 persistent work item.",
        usage: "dimo item create --title <t> [--summary <s|@file>] [--priority <p>] [--status <s>] [--bot <id>]",
        positionals: &[],
        flags: &[
            fl("title", &[], FlagType::String, true, false, "Work item title."),
            fl("summary", &[], FlagType::Payload, false, false, "Work item summary."),
            fl("priority", &[], FlagType::String, false, false, "Priority level."),
            fl("status", &[], FlagType::String, false, false, "Initial status."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
            fl("group", &["group-id"], FlagType::String, false, false, "Group ID."),
            fl("parent", &["parent-item-id"], FlagType::String, false, false, "Parent item ID."),
            fl("source-kind", &[], FlagType::String, false, false, "Source kind."),
            fl("source-ref", &[], FlagType::String, false, false, "Source reference."),
            fl("needs-you-reason", &[], FlagType::Payload, false, false, "Needs-you reason."),
            fl("needs-you-payload", &[], FlagType::Payload, false, false, "Needs-you JSON payload."),
            fl("waiting-until", &[], FlagType::String, false, false, "Waiting timestamp."),
            fl("waiting-event-topic", &[], FlagType::String, false, false, "Waiting event topic."),
        ],
        examples: &["dimo item create --title \"Fix CI\" --priority high --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "item",
        subcommand: "update",
        aliases: &[],
        summary: "Update a Bot v2 work item with optimistic locking (--version).",
        usage: "dimo item update <item-id> --version <n> [--status <s>] [--title <t>] [--summary <s|@file>] [--priority <p>]",
        positionals: &[pos("item-id", true, "Work item ID.")],
        flags: &[
            fl("version", &[], FlagType::U64, true, false, "Expected item version for optimistic lock."),
            fl("title", &[], FlagType::String, false, false, "Updated title."),
            fl("summary", &[], FlagType::Payload, false, false, "Updated summary."),
            fl("status", &[], FlagType::String, false, false, "Updated status."),
            fl("priority", &[], FlagType::String, false, false, "Updated priority."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
            fl("needs-you-reason", &[], FlagType::Payload, false, false, "Needs-you reason."),
            fl("needs-you-payload", &[], FlagType::Payload, false, false, "Needs-you JSON payload."),
            fl("waiting-until", &[], FlagType::String, false, false, "Waiting timestamp."),
            fl("waiting-event-topic", &[], FlagType::String, false, false, "Waiting event topic."),
        ],
        examples: &["dimo item update itm_1 --version 1 --status working --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "item",
        subcommand: "list",
        aliases: &[],
        summary: "List Bot v2 work items.",
        usage: "dimo item list [--status <s>] [--limit <n>] [--bot <id>]",
        positionals: &[],
        flags: &[
            fl("status", &[], FlagType::String, false, false, "Status filter."),
            fl("limit", &[], FlagType::U64, false, false, "Maximum items."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo item list --status open --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "item",
        subcommand: "resolve",
        aliases: &[],
        summary: "Resolve a Bot v2 work item (defaults status to `done`).",
        usage: "dimo item resolve <item-id> --version <n> [--status <s>] [--summary <s|@file>]",
        positionals: &[pos("item-id", true, "Work item ID.")],
        flags: &[
            fl("version", &[], FlagType::U64, true, false, "Expected item version."),
            fl("status", &[], FlagType::String, false, false, "Terminal status (default: done)."),
            fl("summary", &[], FlagType::Payload, false, false, "Resolution summary."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo item resolve itm_1 --version 2 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worker",
        subcommand: "dispatch",
        aliases: &[],
        summary: "Dispatch an observable Bot Worker for a work item.",
        usage: "dimo worker dispatch --item <id> --prompt <t|@file|-> [--worktree new|existing|root|scratch] [--agent <a>] [--model <m>] [--grant <slug>...]",
        positionals: &[],
        flags: &[
            fl("item", &["item-id"], FlagType::String, true, false, "Work item ID."),
            fl("prompt", &[], FlagType::Payload, true, false, "Worker prompt."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
            fl("role", &["role-label"], FlagType::String, false, false, "Worker role label."),
            fl("project", &["project-id"], FlagType::String, false, false, "Project ID."),
            fl("worktree", &[], FlagType::String, false, false, "Worktree mode."),
            fl("worktree-path", &[], FlagType::String, false, false, "Existing worktree path."),
            fl("branch", &["git-branch"], FlagType::String, false, false, "Git branch name."),
            fl("agent", &["agent-id"], FlagType::String, false, false, "Agent ID."),
            fl("model", &["model-id"], FlagType::String, false, false, "Model ID."),
            fl("wake", &["completion-wake"], FlagType::String, false, false, "Completion wake policy."),
            fl("grant", &[], FlagType::String, false, true, "Connector grant slug (repeatable)."),
        ],
        examples: &["dimo worker dispatch --item itm_1 --prompt \"Run tests\" --worktree new --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worker",
        subcommand: "batch-dispatch",
        aliases: &[],
        summary: "Batch-dispatch multiple Bot Workers from a JSON spec file.",
        usage: "dimo worker batch-dispatch --file <spec.json|-> [--bot <id>]",
        positionals: &[],
        flags: &[
            fl("file", &[], FlagType::Payload, true, false, "JSON batch workers spec file or -."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo worker batch-dispatch --file workers.json --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worker",
        subcommand: "inspect",
        aliases: &[],
        summary: "Inspect a Bot Worker run status and output.",
        usage: "dimo worker inspect <worker-run-id>",
        positionals: &[pos("worker-run-id", true, "Worker run ID.")],
        flags: &[],
        examples: &["dimo worker inspect wrk_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worker",
        subcommand: "steer",
        aliases: &[],
        summary: "Send a live steering instruction to a running Bot Worker.",
        usage: "dimo worker steer <worker-run-id> --message <text|@file|->",
        positionals: &[pos("worker-run-id", true, "Worker run ID.")],
        flags: &[fl("message", &["instruction"], FlagType::Payload, true, false, "Steering instruction.")],
        examples: &["dimo worker steer wrk_1 --message \"Focus on unit tests\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worker",
        subcommand: "respond",
        aliases: &[],
        summary: "Respond to a Worker's pending permission/question request.",
        usage: "dimo worker respond <worker-run-id> --payload <json|@file|->",
        positionals: &[pos("worker-run-id", true, "Worker run ID.")],
        flags: &[fl("payload", &["response"], FlagType::Payload, true, false, "JSON response payload.")],
        examples: &["dimo worker respond wrk_1 --payload '{\"decision\":\"allow_once\"}' --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worker",
        subcommand: "cancel",
        aliases: &[],
        summary: "Cancel a running Bot Worker.",
        usage: "dimo worker cancel <worker-run-id> [--reason <text>]",
        positionals: &[pos("worker-run-id", true, "Worker run ID.")],
        flags: &[fl("reason", &[], FlagType::Payload, false, false, "Cancellation reason.")],
        examples: &["dimo worker cancel wrk_1 --reason \"superseded\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "worker",
        subcommand: "transfer",
        aliases: &[],
        summary: "Transfer a Worker run to another Bot.",
        usage: "dimo worker transfer <worker-run-id> --to-bot <bot-id> [--note <text|@file>]",
        positionals: &[pos("worker-run-id", true, "Worker run ID.")],
        flags: &[
            fl("to-bot", &["bot", "target-bot"], FlagType::String, true, false, "Target Bot ID."),
            fl("note", &[], FlagType::Payload, false, false, "Transfer note."),
        ],
        examples: &["dimo worker transfer wrk_1 --to-bot bot_beta --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "bot",
        subcommand: "list",
        aliases: &[],
        summary: "List Bot v2 records.",
        usage: "dimo bot list",
        positionals: &[],
        flags: &[],
        examples: &["dimo bot list --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "bot",
        subcommand: "get",
        aliases: &[],
        summary: "Get details of a Bot v2 record.",
        usage: "dimo bot get <bot-id>",
        positionals: &[pos("bot-id", true, "Bot ID.")],
        flags: &[],
        examples: &["dimo bot get bot_alpha --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "bot",
        subcommand: "create",
        aliases: &[],
        summary: "Create a Bot v2 record.",
        usage: "dimo bot create --name <name> [--slug <s>] [--agent <a>] [--model <m>] [--persona <p|@file>] [--file <spec.json>]",
        positionals: &[],
        flags: &[
            fl("name", &[], FlagType::String, false, false, "Bot display name."),
            fl("slug", &[], FlagType::String, false, false, "Bot slug."),
            fl("agent", &["agent-id", "default-agent-id"], FlagType::String, false, false, "Default agent ID."),
            fl("model", &["default-model"], FlagType::String, false, false, "Default model ID."),
            fl("persona", &[], FlagType::Payload, false, false, "Persona prompt."),
            fl("file", &[], FlagType::Payload, false, false, "Full JSON create request."),
        ],
        examples: &["dimo bot create --name \"SecBot\" --agent codex --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "bot",
        subcommand: "update",
        aliases: &[],
        summary: "Update a Bot v2 record.",
        usage: "dimo bot update <bot-id> [--name <n>] [--status <s>] [--agent <a>] [--model <m>] [--persona <p|@file>]",
        positionals: &[pos("bot-id", true, "Bot ID.")],
        flags: &[
            fl("name", &[], FlagType::String, false, false, "Updated name."),
            fl("status", &[], FlagType::String, false, false, "Updated status."),
            fl("agent", &["agent-id", "default-agent-id"], FlagType::String, false, false, "Default agent ID."),
            fl("model", &["default-model"], FlagType::String, false, false, "Default model ID."),
            fl("persona", &[], FlagType::Payload, false, false, "Persona prompt."),
            fl("file", &[], FlagType::Payload, false, false, "JSON update payload."),
        ],
        examples: &["dimo bot update bot_alpha --status paused --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "bot",
        subcommand: "offer",
        aliases: &[],
        summary: "Emit an async non-blocking connector connection card for a Bot.",
        usage: "dimo bot offer --provider <p> [--reason <r>] [--binding <b>] [--kind <k>] [--allow-tool <t>...] [--inheritable]",
        positionals: &[],
        flags: &[
            fl("provider", &[], FlagType::String, true, false, "Connector provider (google, slack, linear, github, mcp, ...)."),
            fl("reason", &[], FlagType::Payload, false, false, "Explanation shown to the user."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
            fl("kind", &["connector-kind"], FlagType::String, false, false, "Connector kind."),
            fl("binding", &["suggested-binding-id"], FlagType::String, false, false, "Suggested binding slug."),
            fl("name", &[], FlagType::String, false, false, "Display label."),
            fl("endpoint", &["endpoint-url"], FlagType::String, false, false, "Endpoint URL."),
            fl("config", &[], FlagType::Payload, false, false, "JSON suggested config."),
            fl("account", &["account-id"], FlagType::String, false, false, "Suggested account ID."),
            fl("allow-tool", &[], FlagType::String, false, true, "Allowed tool name (repeatable)."),
            fl("inheritable", &[], FlagType::Bool, false, false, "Allow Bot Workers to inherit this binding."),
        ],
        examples: &["dimo bot offer --provider google --reason \"Read Gmail\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "bot",
        subcommand: "google-setup",
        aliases: &[],
        summary: "Drive the 8-step Host-persisted Google Workspace guided setup.",
        usage: "dimo bot google-setup <status|start|step|need-user|set|check|stop> [flags...]",
        positionals: &[pos("action", false, "Action: status, start, step, need-user, set, check, stop.")],
        flags: &[
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
            fl("step", &[], FlagType::String, false, false, "Setup step ID."),
            fl("status", &[], FlagType::String, false, false, "Step status."),
            fl("note", &[], FlagType::Payload, false, false, "Status note."),
            fl("account", &[], FlagType::String, false, false, "Google account email."),
            fl("accounts", &[], FlagType::Payload, false, false, "JSON accounts array."),
            fl("kind", &[], FlagType::String, false, false, "Account kind (personal|work)."),
            fl("project-id", &["project"], FlagType::String, false, false, "Google Cloud project ID."),
            fl("browser-page-id", &[], FlagType::String, false, false, "Associated browser tab ID."),
            fl("service", &[], FlagType::String, false, true, "Google service (gmail|calendar|drive)."),
            fl("new-app", &[], FlagType::Bool, false, false, "Start a new OAuth app setup."),
            fl("error", &[], FlagType::Payload, false, false, "Failure detail for stop."),
        ],
        examples: &["dimo bot google-setup status --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "bot",
        subcommand: "memory",
        aliases: &[],
        summary: "Read, write, or search file-first Bot memory.",
        usage: "dimo bot memory <read|write|search> [flags...]",
        positionals: &[pos("op", true, "Operation: read, write, or search.")],
        flags: &[
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
            fl("target", &[], FlagType::String, false, false, "Memory target (memory|soul|journal|archive|topic|snapshot)."),
            fl("path", &[], FlagType::String, false, false, "Relative memory path (e.g. MEMORY.md)."),
            fl("topic", &[], FlagType::String, false, false, "Topic slug."),
            fl("op", &[], FlagType::String, false, false, "Write operation."),
            fl("content", &[], FlagType::Payload, false, false, "Content to write."),
            fl("section", &[], FlagType::String, false, false, "Section heading."),
            fl("match", &["match-text"], FlagType::String, false, false, "Match text."),
            fl("reason", &[], FlagType::Payload, false, false, "Write reason."),
            fl("query", &[], FlagType::String, false, false, "Search query."),
            fl("limit", &[], FlagType::U64, false, false, "Search result limit."),
            fl("max-journal-lines", &[], FlagType::U64, false, false, "Journal line limit."),
            fl("dated", &[], FlagType::Bool, false, false, "Include date prefix."),
            fl("undated", &[], FlagType::Bool, false, false, "Omit date prefix."),
            fl("fenced", &[], FlagType::Bool, false, false, "Fence output."),
            fl("unfenced", &[], FlagType::Bool, false, false, "Return unfenced output."),
        ],
        examples: &["dimo bot memory read --path MEMORY.md --json", "dimo bot memory search ci --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "bot",
        subcommand: "automation",
        aliases: &[],
        summary: "List, upsert, or delete Bot scheduled/event automations.",
        usage: "dimo bot automation <list|upsert|delete> [flags...]",
        positionals: &[pos("op", true, "Operation: list, upsert, or delete.")],
        flags: &[
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
            fl("file", &[], FlagType::Payload, false, false, "JSON automation spec."),
            fl("id", &["automation-id"], FlagType::String, false, false, "Automation ID."),
            fl("name", &[], FlagType::String, false, false, "Automation name."),
            fl("description", &[], FlagType::Payload, false, false, "Description."),
            fl("prompt", &[], FlagType::Payload, false, false, "Automation prompt."),
            fl("trigger-kind", &[], FlagType::String, false, false, "Trigger kind."),
            fl("cron", &[], FlagType::String, false, false, "Cron schedule."),
            fl("timezone", &[], FlagType::String, false, false, "IANA timezone."),
            fl("every-seconds", &[], FlagType::U64, false, false, "Interval seconds."),
            fl("fire-at", &[], FlagType::String, false, false, "One-shot RFC3339 fire time."),
            fl("source-kind", &[], FlagType::String, false, false, "Event source kind."),
            fl("event-type", &[], FlagType::String, false, true, "Event type filter (repeatable)."),
            fl("weekdays-only", &[], FlagType::Bool, false, false, "Run on weekdays only."),
            fl("enabled", &[], FlagType::Bool, false, false, "Enable automation."),
            fl("disabled", &[], FlagType::Bool, false, false, "Disable automation."),
            fl("scope", &[], FlagType::String, false, false, "Conversation scope."),
        ],
        examples: &["dimo bot automation list --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "group",
        subcommand: "list",
        aliases: &[],
        summary: "List Multi-Bot GroupSpaces.",
        usage: "dimo group list",
        positionals: &[],
        flags: &[],
        examples: &["dimo group list --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "group",
        subcommand: "get",
        aliases: &[],
        summary: "Get details of a Multi-Bot GroupSpace.",
        usage: "dimo group get <group-id>",
        positionals: &[pos("group-id", true, "Group ID.")],
        flags: &[],
        examples: &["dimo group get grp_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "group",
        subcommand: "create",
        aliases: &[],
        summary: "Create a Multi-Bot GroupSpace.",
        usage: "dimo group create --name <name> [--description <d>] [--members <json>] [--file <spec.json>]",
        positionals: &[],
        flags: &[
            fl("name", &[], FlagType::String, false, false, "Group name."),
            fl("description", &[], FlagType::Payload, false, false, "Group description."),
            fl("members", &[], FlagType::Payload, false, false, "JSON member list."),
            fl("file", &[], FlagType::Payload, false, false, "Full JSON create payload."),
        ],
        examples: &["dimo group create --name \"Core Team\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "group",
        subcommand: "update",
        aliases: &[],
        summary: "Update a Multi-Bot GroupSpace.",
        usage: "dimo group update <group-id> [--name <name>] [--description <d>] [--members <json>]",
        positionals: &[pos("group-id", true, "Group ID.")],
        flags: &[
            fl("name", &[], FlagType::String, false, false, "Updated name."),
            fl("description", &[], FlagType::Payload, false, false, "Updated description."),
            fl("members", &[], FlagType::Payload, false, false, "Updated JSON member list."),
            fl("file", &[], FlagType::Payload, false, false, "JSON update payload."),
        ],
        examples: &["dimo group update grp_1 --name \"Core Platform\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "space",
        subcommand: "list",
        aliases: &[],
        summary: "List accessible BotSpaces and GroupSpaces.",
        usage: "dimo space list [<space-id>]",
        positionals: &[pos("space-id", false, "Optional space ID filter.")],
        flags: &[fl("space", &["space-id"], FlagType::String, false, false, "Space ID filter.")],
        examples: &["dimo space list --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "space",
        subcommand: "read",
        aliases: &[],
        summary: "Read messages from a BotSpace or GroupSpace.",
        usage: "dimo space read <space-id> [--since-seq <n>] [--limit <n>]",
        positionals: &[pos("space-id", true, "Space ID.")],
        flags: &[
            fl("since-seq", &[], FlagType::U64, false, false, "Read messages after sequence N."),
            fl("limit", &[], FlagType::U64, false, false, "Maximum messages."),
        ],
        examples: &["dimo space read grp_1 --limit 20 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "space",
        subcommand: "post",
        aliases: &[],
        summary: "Post a message to a BotSpace or GroupSpace.",
        usage: "dimo space post <space-id> --message <text|@file|-> [--to <id>...] [--reply-to <msg-id>] [--delay-seconds <n>]",
        positionals: &[pos("space-id", true, "Space ID.")],
        flags: &[
            fl("message", &["content"], FlagType::Payload, true, false, "Message text."),
            fl("to", &[], FlagType::String, false, true, "Mention/recipient ID (repeatable)."),
            fl("reply-to", &[], FlagType::String, false, false, "Parent message ID."),
            fl("delay-seconds", &[], FlagType::U64, false, false, "Optional delivery delay."),
        ],
        examples: &["dimo space post grp_1 --message \"Ready for review\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "feedback",
        subcommand: "check",
        aliases: &[],
        summary: "Check pending real-time user steering notes for the active turn.",
        usage: "dimo feedback check",
        positionals: &[],
        flags: &[],
        examples: &["dimo feedback check --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "feedback",
        subcommand: "commit",
        aliases: &[],
        summary: "Acknowledge processed user steering feedback IDs.",
        usage: "dimo feedback commit --id <id>...",
        positionals: &[pos("ids", false, "Feedback IDs (alternative to --id).")],
        flags: &[fl("id", &[], FlagType::String, false, true, "Feedback ID to commit (repeatable).")],
        examples: &["dimo feedback commit --id fb_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "approval",
        subcommand: "request",
        aliases: &[],
        summary: "Request human user approval before a privileged or destructive action.",
        usage: "dimo approval request --title <t> --summary <s|@file> [--space <id>] [--command <cmd>] [--async]",
        positionals: &[],
        flags: &[
            fl("title", &[], FlagType::String, true, false, "Action title."),
            fl("summary", &["reason"], FlagType::Payload, true, false, "Approval summary/justification."),
            fl("space", &["space-id"], FlagType::String, false, false, "Target space/conversation ID."),
            fl("command", &[], FlagType::String, false, false, "Command to be approved."),
            fl("async", &[], FlagType::Bool, false, false, "Return immediately without blocking."),
        ],
        examples: &["dimo approval request --title \"Deploy\" --summary \"Push v1\" --async --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "secret",
        subcommand: "offer",
        aliases: &[],
        summary: "Emit an async non-blocking masked secret collection card.",
        usage: "dimo secret offer --key <id> --label <label> [--title <t>] [--reason <r>] [--scope bot|project] [--delivery secret_ref|file] [--optional] | --file <spec.json>",
        positionals: &[],
        flags: &[
            fl("key", &[], FlagType::String, false, false, "Secret field ID."),
            fl("label", &[], FlagType::String, false, false, "Human-readable field label."),
            fl("title", &[], FlagType::String, false, false, "Card title."),
            fl("reason", &[], FlagType::Payload, false, false, "Why the secret is needed."),
            fl("description", &[], FlagType::Payload, false, false, "Field description."),
            fl("placeholder", &[], FlagType::String, false, false, "Input placeholder."),
            fl("scope", &[], FlagType::String, false, false, "Vault scope (bot|project)."),
            fl("delivery", &[], FlagType::String, false, false, "Delivery mechanism (secret_ref|file)."),
            fl("optional", &[], FlagType::Bool, false, false, "Mark field optional."),
            fl("required", &[], FlagType::Bool, false, false, "Mark field required (default)."),
            fl("file", &[], FlagType::Payload, false, false, "Multi-field JSON request spec."),
        ],
        examples: &["dimo secret offer --key api_key --label \"API Key\" --scope bot --json"],
        notes: &["Plaintext secrets never enter model context or CLI stdout."],
    },
    // ── Built-in Browser (22 operations) ─────────────────────────────────────
    CommandSpec {
        domain: "browser",
        subcommand: "tabs",
        aliases: &[],
        summary: "List open built-in browser tabs.",
        usage: "dimo browser tabs",
        positionals: &[],
        flags: &[],
        examples: &["dimo browser tabs --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "open",
        aliases: &[],
        summary: "Open a new http(s) tab in the built-in browser.",
        usage: "dimo browser open <url> [--profile <id>] [--no-wait]",
        positionals: &[pos("url", true, "URL to open.")],
        flags: &[
            fl("profile", &["profile-id"], FlagType::String, false, false, "Browser profile ID."),
            fl("no-wait", &[], FlagType::Bool, false, false, "Do not wait for initial page load."),
        ],
        examples: &["dimo browser open https://example.com --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "navigate",
        aliases: &[],
        summary: "Navigate an existing tab to a new URL.",
        usage: "dimo browser navigate <url> [--tab <id>] [--no-wait]",
        positionals: &[pos("url", true, "Target URL.")],
        flags: &[
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
            fl("no-wait", &[], FlagType::Bool, false, false, "Do not wait for page load."),
        ],
        examples: &["dimo browser navigate https://example.com/docs --tab t1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "close",
        aliases: &[],
        summary: "Close a built-in browser tab.",
        usage: "dimo browser close [<tab-id>]",
        positionals: &[pos("tab-id", false, "Tab ID to close.")],
        flags: &[fl("tab", &["tab-id"], FlagType::String, false, false, "Tab ID.")],
        examples: &["dimo browser close t1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "snapshot",
        aliases: &[],
        summary: "Capture ARIA accessibility tree snapshot, element refs, and generation token.",
        usage: "dimo browser snapshot [--tab <id>] [--max-chars <n>]",
        positionals: &[],
        flags: &[
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
            fl("max-chars", &[], FlagType::U64, false, false, "Character budget."),
        ],
        examples: &["dimo browser snapshot --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "console",
        aliases: &[],
        summary: "Read browser console messages and uncaught page errors.",
        usage: "dimo browser console [--tab <id>] [--since <n>] [--min-level <lvl>] [--limit <n>]",
        positionals: &[],
        flags: &[
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
            fl("since", &[], FlagType::U64, false, false, "Cursor sequence number."),
            fl("min-level", &[], FlagType::String, false, false, "Minimum log level (debug|log|info|warn|error)."),
            fl("limit", &[], FlagType::U64, false, false, "Maximum messages."),
        ],
        examples: &["dimo browser console --min-level warn --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "screenshot",
        aliases: &[],
        summary: "Capture viewport, element, or animation contact-sheet screenshot.",
        usage: "dimo browser screenshot [--tab <id>] [--ref <eN>] [--generation <g>] [--max-width <px>] [--format png|jpeg] [--out <path>]",
        positionals: &[],
        flags: &[
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
            fl("generation", &[], FlagType::String, false, false, "Snapshot generation token."),
            fl("ref", &[], FlagType::String, false, false, "Element ref to crop."),
            fl("max-width", &[], FlagType::U64, false, false, "Max image width in pixels."),
            fl("format", &[], FlagType::String, false, false, "Image format (png|jpeg)."),
            fl("over-ms", &[], FlagType::U64, false, false, "Capture animation span in ms."),
            fl("every-ms", &[], FlagType::U64, false, false, "Capture frame interval in ms."),
            fl("reduced-motion", &[], FlagType::Bool, false, false, "Prefer reduced motion."),
            fl("color-scheme", &[], FlagType::String, false, false, "Color scheme (light|dark|no-preference)."),
            fl("out", &[], FlagType::String, false, false, "Output image file path."),
        ],
        examples: &["dimo browser screenshot --out page.png --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "prefer",
        aliases: &[],
        summary: "Apply deterministic rendering preferences (reduced-motion, color-scheme).",
        usage: "dimo browser prefer [<tab-id>] [--reduced-motion] [--color-scheme <scheme>] [--no-settle]",
        positionals: &[pos("tab-id", false, "Target tab ID.")],
        flags: &[
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
            fl("reduced-motion", &[], FlagType::Bool, false, false, "Enable prefers-reduced-motion."),
            fl("color-scheme", &[], FlagType::String, false, false, "Color scheme (light|dark|no-preference)."),
            fl("no-settle", &[], FlagType::Bool, false, false, "Skip waiting for layout settle."),
        ],
        examples: &["dimo browser prefer t1 --reduced-motion --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "click",
        aliases: &[],
        summary: "Click an element ref from the latest snapshot.",
        usage: "dimo browser click <ref> [--generation <g>] [--tab <id>] [--button left|middle|right] [--double-click] [--expect-url <url>]",
        positionals: &[pos("ref", true, "Element ref (e.g. e1).")],
        flags: &[
            fl("generation", &[], FlagType::String, false, false, "Snapshot generation token."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
            fl("button", &[], FlagType::String, false, false, "Mouse button (left|middle|right)."),
            fl("double-click", &[], FlagType::Bool, false, false, "Double click."),
            fl("expect-url", &[], FlagType::String, false, false, "URL or prefix guard (returns exit 5 on mismatch)."),
        ],
        examples: &["dimo browser click e4 --generation g1 --expect-url https://app.example.com --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "hover",
        aliases: &[],
        summary: "Hover pointer over an element ref.",
        usage: "dimo browser hover <ref> [--generation <g>] [--tab <id>]",
        positionals: &[pos("ref", true, "Element ref.")],
        flags: &[
            fl("generation", &[], FlagType::String, false, false, "Snapshot generation token."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser hover e2 --generation g1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "type",
        aliases: &[],
        summary: "Type text, stdin value, or Vault secretRef into an input ref.",
        usage: "dimo browser type <ref> [<text>] [--text <t|@file|->] [--value-stdin] [--secret-ref <ref>] [--generation <g>] [--submit] [--expect-url <url>] [--tab <id>]",
        positionals: &[
            pos("ref", true, "Element ref."),
            pos("text", false, "Literal text (or use --text, --value-stdin, --secret-ref)."),
        ],
        flags: &[
            fl("text", &[], FlagType::Payload, false, false, "Text payload (literal, @file, or -)."),
            fl("value-stdin", &[], FlagType::Bool, false, false, "Read sensitive input text from stdin without exposing it in argv."),
            fl("secret-ref", &[], FlagType::String, false, false, "Opaque Host Vault secret reference handle."),
            fl("generation", &[], FlagType::String, false, false, "Snapshot generation token."),
            fl("submit", &[], FlagType::Bool, false, false, "Press Enter after typing."),
            fl("expect-url", &[], FlagType::String, false, false, "URL or prefix guard."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser type e3 \"hello\" --generation g1 --submit --json"],
        notes: &["Use --secret-ref or --value-stdin for sensitive fields."],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "press",
        aliases: &[],
        summary: "Press a keyboard key on the active page or element ref.",
        usage: "dimo browser press <key> [--ref <eN>] [--generation <g>] [--expect-url <url>] [--tab <id>]",
        positionals: &[pos("key", true, "Key name (Enter, Escape, Tab, ArrowDown, etc.).")],
        flags: &[
            fl("generation", &[], FlagType::String, false, false, "Snapshot generation token."),
            fl("ref", &[], FlagType::String, false, false, "Optional element ref to focus first."),
            fl("expect-url", &[], FlagType::String, false, false, "URL or prefix guard."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser press Enter --generation g1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "select",
        aliases: &[],
        summary: "Select an option on a `<select>` element.",
        usage: "dimo browser select <ref> <value> [--generation <g>] [--expect-url <url>] [--tab <id>]",
        positionals: &[
            pos("ref", true, "Element ref."),
            pos("value", true, "Option value or label."),
        ],
        flags: &[
            fl("value", &[], FlagType::String, false, false, "Option value (alternative to positional)."),
            fl("generation", &[], FlagType::String, false, false, "Snapshot generation token."),
            fl("expect-url", &[], FlagType::String, false, false, "URL or prefix guard."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser select e4 opt1 --generation g1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "eval",
        aliases: &[],
        summary: "Evaluate JavaScript in the page context.",
        usage: "dimo browser eval <js|@file|-> [--expect-url <url>] [--tab <id>]",
        positionals: &[pos("code", true, "JavaScript expression or @file / -.")],
        flags: &[
            fl("code", &[], FlagType::Payload, false, false, "JavaScript payload (alternative to positional)."),
            fl("expect-url", &[], FlagType::String, false, false, "URL or prefix guard."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser eval \"document.title\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "upload",
        aliases: &[],
        summary: "Upload one or more local files to a file-input element ref.",
        usage: "dimo browser upload --ref <eN> --files <p1,p2,...> [--generation <g>] [--expect-url <url>] [--tab <id>]",
        positionals: &[pos("ref", false, "File input element ref (alternative to --ref).")],
        flags: &[
            fl("ref", &[], FlagType::String, false, false, "File input element ref."),
            fl("files", &["file"], FlagType::String, true, true, "Comma-separated or repeatable file paths."),
            fl("generation", &[], FlagType::String, false, false, "Snapshot generation token."),
            fl("expect-url", &[], FlagType::String, false, false, "URL or prefix guard."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser upload --ref e7 --files ./report.pdf --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "dialog",
        aliases: &[],
        summary: "Accept or dismiss a JavaScript alert/confirm/prompt dialog.",
        usage: "dimo browser dialog <accept|dismiss> [--text <str>] [--tab <id>]",
        positionals: &[pos("action", true, "Dialog action: accept or dismiss.")],
        flags: &[
            fl("text", &[], FlagType::Payload, false, false, "Prompt input text when accepting a prompt dialog."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser dialog accept --text \"confirmed\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "wait",
        aliases: &[],
        summary: "Wait for a CSS selector, text, URL, or network idle state.",
        usage: "dimo browser wait [--selector <css>] [--text <str>] [--url <url>] [--idle] [--timeout <ms>] [--tab <id>]",
        positionals: &[],
        flags: &[
            fl("selector", &[], FlagType::String, false, false, "CSS selector to wait for."),
            fl("text", &[], FlagType::String, false, false, "Visible text substring to wait for."),
            fl("url", &[], FlagType::String, false, false, "URL or prefix to wait for."),
            fl("idle", &[], FlagType::Bool, false, false, "Wait for network/DOM idle."),
            fl("timeout-ms", &[], FlagType::U64, false, false, "Timeout in milliseconds (or use --timeout)."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser wait --selector \"#ready\" --timeout 5000 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "storage",
        aliases: &[],
        summary: "Read, set, or clear localStorage / sessionStorage.",
        usage: "dimo browser storage <local|session> <get|set|clear> [--key <k>] [--value <v>] [--tab <id>]",
        positionals: &[
            pos("scope", true, "Storage scope: local or session."),
            pos("action", true, "Action: get, set, or clear."),
        ],
        flags: &[
            fl("key", &[], FlagType::String, false, false, "Storage key."),
            fl("value", &[], FlagType::Payload, false, false, "Value to write (for set)."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser storage local get --key theme --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "cookie",
        aliases: &[],
        summary: "List, get, set, or clear browser cookies.",
        usage: "dimo browser cookie <list|get|set|clear> [--domain <d>] [--name <n>] [--value <v>] [--url <u>] [--tab <id>]",
        positionals: &[pos("action", true, "Action: list, get, set, or clear.")],
        flags: &[
            fl("domain", &[], FlagType::String, false, false, "Cookie domain filter."),
            fl("name", &[], FlagType::String, false, false, "Cookie name."),
            fl("value", &[], FlagType::Payload, false, false, "Cookie value (for set)."),
            fl("url", &[], FlagType::String, false, false, "Cookie URL scope."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser cookie list --domain example.com --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "pdf",
        aliases: &[],
        summary: "Export the active browser tab as a PDF.",
        usage: "dimo browser pdf [--out <path>] [--tab <id>]",
        positionals: &[],
        flags: &[
            fl("out", &[], FlagType::String, false, false, "Output PDF file path."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser pdf --out ./page.pdf --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "profile",
        aliases: &[],
        summary: "Manage built-in browser profiles (list, create, set, delete).",
        usage: "dimo browser profile <list|create|set|delete> [--name <id>] [--tab <id>]",
        positionals: &[
            pos("action", true, "Action: list, create, set, or delete."),
            pos("name", false, "Profile name/ID (alternative to --name)."),
        ],
        flags: &[
            fl("name", &["profile", "profile-id"], FlagType::String, false, false, "Profile name or ID."),
            fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID."),
        ],
        examples: &["dimo browser profile list --json", "dimo browser profile create --name work --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "browser",
        subcommand: "annotations",
        aliases: &[],
        summary: "Read user-drawn visual annotations on a browser tab.",
        usage: "dimo browser annotations [--tab <id>]",
        positionals: &[],
        flags: &[fl("tab", &["tab-id"], FlagType::String, false, false, "Target tab ID.")],
        examples: &["dimo browser annotations --json"],
        notes: &[],
    },
    // ── Pulse Event Automation ───────────────────────────────────────────────
    CommandSpec {
        domain: "pulse",
        subcommand: "catalog",
        aliases: &[],
        summary: "Inspect Pulse deck snapshot, event schemas, sources, rules, subscriptions & presets.",
        usage: "dimo pulse catalog [--project <id>] [--category all|schemas|sources|presets]",
        positionals: &[],
        flags: &[
            fl("project", &["project-id"], FlagType::String, false, false, "Optional project filter."),
            fl("category", &[], FlagType::String, false, false, "Category filter (all|schemas|sources|presets)."),
        ],
        examples: &["dimo pulse catalog --json"],
        notes: &["Signing secrets are automatically redacted."],
    },
    CommandSpec {
        domain: "pulse",
        subcommand: "event-define",
        aliases: &[],
        summary: "Register or update a Pulse custom event schema.",
        usage: "dimo pulse event-define --event-type <type> [--summary <s>] --schema <json|@file> | --file <spec.json>",
        positionals: &[],
        flags: &[
            fl("event-type", &[], FlagType::String, false, false, "Namespaced event type (e.g. ci.build.failed)."),
            fl("summary", &[], FlagType::Payload, false, false, "Event summary."),
            fl("schema", &["json-schema"], FlagType::Payload, false, false, "JSON Schema payload."),
            fl("file", &[], FlagType::Payload, false, false, "Full JSON spec file."),
        ],
        examples: &["dimo pulse event-define --event-type ci.build.failed --summary \"CI fail\" --schema '{\"type\":\"object\"}' --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "pulse",
        subcommand: "event-emit",
        aliases: &[],
        summary: "Emit a Pulse event with anti-loop hop count guard (max 5).",
        usage: "dimo pulse event-emit --event-type <type> [--payload <json|@file>] [--thread-key <k>] [--hop-count <n>]",
        positionals: &[],
        flags: &[
            fl("event-type", &[], FlagType::String, false, false, "Event type."),
            fl("payload", &[], FlagType::Payload, false, false, "JSON event payload."),
            fl("thread-key", &[], FlagType::String, false, false, "Thread correlation key."),
            fl("correlation", &[], FlagType::String, false, true, "Correlation token (repeatable)."),
            fl("delivery-id", &[], FlagType::String, false, false, "Idempotent delivery ID."),
            fl("source", &[], FlagType::String, false, false, "Source instance ID."),
            fl("hop-count", &[], FlagType::U64, false, false, "Anti-loop hop count (<= 5)."),
            fl("file", &[], FlagType::Payload, false, false, "Full JSON spec file."),
        ],
        examples: &["dimo pulse event-emit --event-type ci.build.failed --payload '{\"repo\":\"dimo\"}' --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "pulse",
        subcommand: "timer",
        aliases: &[],
        summary: "Create or update a Pulse temporal timer/SLA rule.",
        usage: "dimo pulse timer --name <n> --temporal <json> --targets <json> [--enabled|--disabled] | --file <spec.json>",
        positionals: &[],
        flags: &[
            fl("id", &[], FlagType::String, false, false, "Existing rule ID."),
            fl("name", &[], FlagType::String, false, false, "Timer rule name."),
            fl("description", &[], FlagType::Payload, false, false, "Description."),
            fl("eval-mode", &[], FlagType::String, false, false, "Evaluation mode (active|observe)."),
            fl("temporal", &[], FlagType::Payload, false, false, "JSON temporal spec."),
            fl("targets", &[], FlagType::Payload, false, false, "JSON target array."),
            fl("enabled", &[], FlagType::Bool, false, false, "Enable timer rule."),
            fl("disabled", &[], FlagType::Bool, false, false, "Disable timer rule."),
            fl("file", &[], FlagType::Payload, false, false, "Full JSON spec file."),
        ],
        examples: &["dimo pulse timer --name \"Daily\" --temporal '{\"kind\":\"cron\"}' --targets '[]' --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "pulse",
        subcommand: "rule-save",
        aliases: &[],
        summary: "Save a Pulse automation rule (enforcing untrusted mandate draft coercion).",
        usage: "dimo pulse rule-save --file <rule.json|->",
        positionals: &[],
        flags: &[fl("file", &[], FlagType::Payload, true, false, "JSON rule spec file, inline JSON, or -.")],
        examples: &["dimo pulse rule-save --file rule.json --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "pulse",
        subcommand: "rule-dry-run",
        aliases: &[],
        summary: "Dry-run a Pulse rule against a sample event without side effects.",
        usage: "dimo pulse rule-dry-run --file <spec.json|-> [--event <json>]",
        positionals: &[],
        flags: &[
            fl("file", &[], FlagType::Payload, true, false, "Rule/dry-run JSON file."),
            fl("event", &[], FlagType::Payload, false, false, "Sample event JSON override."),
        ],
        examples: &["dimo pulse rule-dry-run --file dry-run.json --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "pulse",
        subcommand: "subscribe",
        aliases: &[],
        summary: "Subscribe or unsubscribe a target on a Pulse thread key.",
        usage: "dimo pulse subscribe --thread-key <k> [--action subscribe|unsubscribe] [--subscriber-kind <k>] [--subscriber-id <id>] [--subscription-id <id>]",
        positionals: &[],
        flags: &[
            fl("action", &[], FlagType::String, false, false, "subscribe (default) or unsubscribe."),
            fl("thread-key", &[], FlagType::String, false, false, "Thread key."),
            fl("subscription-id", &["subscription"], FlagType::String, false, false, "Subscription ID."),
            fl("subscriber-kind", &["kind"], FlagType::String, false, false, "Subscriber kind."),
            fl("subscriber-id", &["subscriber", "rule", "rule-id"], FlagType::String, false, false, "Subscriber ID."),
            fl("target", &[], FlagType::Payload, false, false, "JSON subscriber target."),
            fl("file", &[], FlagType::Payload, false, false, "Full JSON spec."),
        ],
        examples: &["dimo pulse subscribe --thread-key github:org/repo#1 --json"],
        notes: &[],
    },
    // ── Dual-Primitive Workflows ─────────────────────────────────────────────
    CommandSpec {
        domain: "workflow",
        subcommand: "catalog",
        aliases: &[],
        summary: "List published workflow definitions or versions of a definition.",
        usage: "dimo workflow catalog [--definition-id <id>]",
        positionals: &[],
        flags: &[fl("definition-id", &["definition"], FlagType::String, false, false, "List versions for a definition ID.")],
        examples: &["dimo workflow catalog --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "read",
        aliases: &[],
        summary: "Read a local `*.dimo-workflow.json` file with its CAS revision hash.",
        usage: "dimo workflow read <path>",
        positionals: &[pos("path", true, "Workflow JSON file path.")],
        flags: &[],
        examples: &["dimo workflow read demo.dimo-workflow.json --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "write",
        aliases: &[],
        summary: "Validate against Host and atomically CAS-write a local workflow JSON file.",
        usage: "dimo workflow write <path> --file <def.json|-> [--expected-revision <sha256:...>]",
        positionals: &[pos("path", true, "Destination workflow file path.")],
        flags: &[
            fl("file", &[], FlagType::Payload, true, false, "Workflow JSON definition."),
            fl("expected-revision", &["revision"], FlagType::String, false, false, "Expected CAS sha256 revision."),
        ],
        examples: &["dimo workflow write demo.dimo-workflow.json --file def.json --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "patch",
        aliases: &[],
        summary: "Apply local graph patch operations with CAS revision protection.",
        usage: "dimo workflow patch [<path>] --file <ops.json|-> [--expected-revision <rev>] [--write|--no-write]",
        positionals: &[pos("path", false, "Workflow file path.")],
        flags: &[
            fl("file", &[], FlagType::Payload, true, false, "Patch operations or request JSON."),
            fl("path", &[], FlagType::String, false, false, "Workflow file path."),
            fl("expected-revision", &["revision"], FlagType::String, false, false, "Expected CAS revision."),
            fl("name", &[], FlagType::String, false, false, "Workflow name."),
            fl("write", &[], FlagType::Bool, false, false, "Write patched graph to disk."),
            fl("no-write", &[], FlagType::Bool, false, false, "Dry-run patch without writing."),
        ],
        examples: &["dimo workflow patch demo.dimo-workflow.json --file ops.json --write --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "validate",
        aliases: &[],
        summary: "Validate a workflow DAG definition on the Host.",
        usage: "dimo workflow validate [<path>] [--file <def.json|->]",
        positionals: &[pos("path", false, "Workflow file path.")],
        flags: &[fl("file", &[], FlagType::Payload, false, false, "Workflow definition JSON.")],
        examples: &["dimo workflow validate demo.dimo-workflow.json --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "publish",
        aliases: &[],
        summary: "Publish a workflow definition to the Host.",
        usage: "dimo workflow publish <path> [--file <def.json|->]",
        positionals: &[pos("path", true, "Workflow source path.")],
        flags: &[fl("file", &[], FlagType::Payload, false, false, "Workflow definition JSON.")],
        examples: &["dimo workflow publish flow.dimo-workflow.json --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "start",
        aliases: &[],
        summary: "Start a published workflow version.",
        usage: "dimo workflow start <version-id> [--input <json|@file>]",
        positionals: &[pos("version-id", true, "Definition version ID.")],
        flags: &[fl("input", &[], FlagType::Payload, false, false, "Initial run input JSON.")],
        examples: &["dimo workflow start ver_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "inspect",
        aliases: &[],
        summary: "Inspect a workflow run (run metadata, definition, steps, events).",
        usage: "dimo workflow inspect <run-id>",
        positionals: &[pos("run-id", true, "Workflow run ID.")],
        flags: &[],
        examples: &["dimo workflow inspect run_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "debug",
        aliases: &[],
        summary: "Debug a workflow file or fork a run from a step.",
        usage: "dimo workflow debug <path|run-id> [--file <def.json>] [--from-step <step-id>]",
        positionals: &[pos("target", true, "Workflow path or run ID (with --from-step).")],
        flags: &[
            fl("file", &[], FlagType::Payload, false, false, "Workflow definition JSON."),
            fl("from-step", &[], FlagType::String, false, false, "Fork an existing run from step ID."),
        ],
        examples: &["dimo workflow debug run_1 --from-step step_2 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "pause",
        aliases: &[],
        summary: "Pause a running workflow.",
        usage: "dimo workflow pause <run-id>",
        positionals: &[pos("run-id", true, "Workflow run ID.")],
        flags: &[],
        examples: &["dimo workflow pause run_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "resume",
        aliases: &[],
        summary: "Resume a paused workflow run.",
        usage: "dimo workflow resume <run-id>",
        positionals: &[pos("run-id", true, "Workflow run ID.")],
        flags: &[],
        examples: &["dimo workflow resume run_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "cancel",
        aliases: &[],
        summary: "Cancel a workflow run.",
        usage: "dimo workflow cancel <run-id> [--reason <text>]",
        positionals: &[pos("run-id", true, "Workflow run ID.")],
        flags: &[fl("reason", &[], FlagType::Payload, false, false, "Cancellation reason.")],
        examples: &["dimo workflow cancel run_1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "step",
        aliases: &[],
        summary: "Control an individual workflow step (pause, continue, accept, review).",
        usage: "dimo workflow step <pause|continue|accept|review> <run-id> --step <step-id> [flags...]",
        positionals: &[
            pos("action", true, "Action: pause, continue, accept, or review."),
            pos("run-id", true, "Workflow run ID."),
        ],
        flags: &[
            fl("step", &[], FlagType::String, true, false, "Step ID."),
            fl("candidate", &[], FlagType::String, false, false, "Candidate ID (for accept)."),
            fl("decision", &[], FlagType::String, false, false, "Review decision (for review)."),
            fl("input", &["payload"], FlagType::Payload, false, false, "Step input payload."),
        ],
        examples: &["dimo workflow step review run_1 --step step_1 --decision accept --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "workflow",
        subcommand: "approve",
        aliases: &[],
        summary: "Decide a pending workflow UserGate approval.",
        usage: "dimo workflow approve <run-id> --approval <id> --decision <approve|reject> [--reason <text>]",
        positionals: &[pos("run-id", true, "Workflow run ID.")],
        flags: &[
            fl("approval", &[], FlagType::String, true, false, "Approval ID."),
            fl("decision", &[], FlagType::String, true, false, "Decision (approve|reject)."),
            fl("reason", &[], FlagType::Payload, false, false, "Optional decision reason."),
        ],
        examples: &["dimo workflow approve run_1 --approval app_1 --decision approve --json"],
        notes: &[],
    },
    // ── Built-in SaaS Connectors ─────────────────────────────────────────────
    CommandSpec {
        domain: "connector",
        subcommand: "list",
        aliases: &[],
        summary: "List connected SaaS providers, accounts, enabled services, and granted tools.",
        usage: "dimo connector list [--bot <id>] [--provider <p>]",
        positionals: &[],
        flags: &[
            fl("bot", &["bot-id"], FlagType::String, false, false, "Resolve bindings for a specific Bot ID."),
            fl("provider", &[], FlagType::String, false, false, "Filter to one provider (google|slack|linear|github)."),
        ],
        examples: &["dimo connector list --json", "dimo connector list --provider google --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "connector",
        subcommand: "tools",
        aliases: &[],
        summary: "List granted tools and schemas for a connected provider.",
        usage: "dimo connector tools <provider> [--bot <id>]",
        positionals: &[pos("provider", true, "Provider name (google, slack, linear, github).")],
        flags: &[fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID.")],
        examples: &["dimo connector tools github --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "connector",
        subcommand: "call",
        aliases: &[],
        summary: "Invoke any built-in Host SaaS connector tool directly.",
        usage: "dimo connector call <provider> <tool> [--payload <json|@file|->] [--bot <id>]",
        positionals: &[
            pos("provider", true, "Provider name."),
            pos("tool", true, "Native connector tool name."),
        ],
        flags: &[
            fl("payload", &["args"], FlagType::Payload, false, false, "JSON tool arguments (literal, @file, or -)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo connector call slack slack_list_channels --payload '{\"limit\":20}' --json"],
        notes: &["Credentials remain inside Host CredentialVault and responses are redacted via SecretScanner."],
    },
    // ── Google Shortcut ──────────────────────────────────────────────────────
    CommandSpec {
        domain: "google",
        subcommand: "status",
        aliases: &[],
        summary: "Show connected Google Workspace account, services, and tools.",
        usage: "dimo google status [--bot <id>]",
        positionals: &[],
        flags: &[fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID.")],
        examples: &["dimo google status --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "google",
        subcommand: "mail",
        aliases: &["gmail"],
        summary: "Search, read, draft, or send Gmail messages.",
        usage: "dimo google mail <search|read|draft|send> [args...] [flags...]",
        positionals: &[pos("action", true, "Action: search, read, draft, or send.")],
        flags: &[
            fl("query", &[], FlagType::String, false, false, "Gmail search query."),
            fl("max-results", &["limit"], FlagType::U64, false, false, "Max messages (1..=25)."),
            fl("to", &[], FlagType::String, false, false, "Recipient email(s)."),
            fl("subject", &[], FlagType::String, false, false, "Email subject."),
            fl("body", &[], FlagType::Payload, false, false, "Email body (literal, @file, or -)."),
            fl("cc", &[], FlagType::String, false, false, "CC recipients."),
            fl("thread-id", &[], FlagType::String, false, false, "Gmail thread ID."),
            fl("draft-id", &[], FlagType::String, false, false, "Existing draft ID to send."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo google mail search \"is:unread\" --max-results 10 --json", "dimo google mail read msg_123 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "google",
        subcommand: "calendar",
        aliases: &["cal"],
        summary: "List, create, update, or delete Google Calendar events.",
        usage: "dimo google calendar <list|create|update|delete> [args...] [flags...]",
        positionals: &[pos("action", true, "Action: list, create, update, or delete.")],
        flags: &[
            fl("calendar", &["calendar-id"], FlagType::String, false, false, "Calendar ID (default: primary)."),
            fl("time-min", &[], FlagType::String, false, false, "RFC3339 lower bound."),
            fl("time-max", &[], FlagType::String, false, false, "RFC3339 upper bound."),
            fl("query", &[], FlagType::String, false, false, "Free-text filter."),
            fl("max-results", &["limit"], FlagType::U64, false, false, "Max events."),
            fl("summary", &["title"], FlagType::String, false, false, "Event title."),
            fl("start", &[], FlagType::String, false, false, "Start RFC3339 or YYYY-MM-DD."),
            fl("end", &[], FlagType::String, false, false, "End RFC3339 or YYYY-MM-DD."),
            fl("description", &[], FlagType::Payload, false, false, "Event description."),
            fl("location", &[], FlagType::String, false, false, "Event location."),
            fl("attendee", &[], FlagType::String, false, true, "Attendee email (repeatable)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo google calendar list --max-results 10 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "google",
        subcommand: "drive",
        aliases: &[],
        summary: "Search or read Google Drive files.",
        usage: "dimo google drive <search|read> [args...] [flags...]",
        positionals: &[pos("action", true, "Action: search or read.")],
        flags: &[
            fl("query", &[], FlagType::String, false, false, "Drive search query."),
            fl("max-results", &["limit"], FlagType::U64, false, false, "Max files."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo google drive search \"Q4\" --json", "dimo google drive read file_123 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "google",
        subcommand: "docs",
        aliases: &[],
        summary: "Append plain text to a Google Doc.",
        usage: "dimo google docs append <document-id> --text <str|@file|->",
        positionals: &[
            pos("action", true, "Action: append."),
            pos("document-id", true, "Google Doc ID."),
        ],
        flags: &[
            fl("text", &[], FlagType::Payload, true, false, "Text to append."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo google docs append doc_123 --text \"Meeting notes\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "google",
        subcommand: "sheets",
        aliases: &[],
        summary: "Read or update cell ranges in a Google Sheet.",
        usage: "dimo google sheets <read|update> <spreadsheet-id> <range> [--values <json|@file|->]",
        positionals: &[
            pos("action", true, "Action: read or update."),
            pos("spreadsheet-id", true, "Spreadsheet ID."),
            pos("range", true, "A1 notation range (e.g. Sheet1!A1:D20)."),
        ],
        flags: &[
            fl("range", &[], FlagType::String, false, false, "A1 notation range (alternative to positional)."),
            fl("values", &[], FlagType::Payload, false, false, "2D JSON array of row values (required for update)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo google sheets read sheet_1 \"Sheet1!A1:D10\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "google",
        subcommand: "contacts",
        aliases: &[],
        summary: "Search Google Contacts by name or email.",
        usage: "dimo google contacts search <query> [--limit <n>]",
        positionals: &[
            pos("action", true, "Action: search."),
            pos("query", true, "Name or email query."),
        ],
        flags: &[
            fl("limit", &[], FlagType::U64, false, false, "Max contacts (1..=30)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo google contacts search \"alice\" --json"],
        notes: &[],
    },
    // ── Slack Shortcut ───────────────────────────────────────────────────────
    CommandSpec {
        domain: "slack",
        subcommand: "channels",
        aliases: &[],
        summary: "List accessible Slack channels.",
        usage: "dimo slack channels [--limit <n>] [--bot <id>]",
        positionals: &[],
        flags: &[
            fl("limit", &[], FlagType::U64, false, false, "Max channels (1..=200)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo slack channels --limit 50 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "slack",
        subcommand: "users",
        aliases: &[],
        summary: "List Slack workspace members.",
        usage: "dimo slack users [--limit <n>] [--bot <id>]",
        positionals: &[],
        flags: &[
            fl("limit", &[], FlagType::U64, false, false, "Max users (1..=200)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo slack users --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "slack",
        subcommand: "read",
        aliases: &[],
        summary: "Read recent message history from a Slack channel.",
        usage: "dimo slack read <channel-id> [--limit <n>] [--bot <id>]",
        positionals: &[pos("channel-id", true, "Slack channel ID.")],
        flags: &[
            fl("limit", &[], FlagType::U64, false, false, "Max messages (1..=100)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo slack read C0123456 --limit 20 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "slack",
        subcommand: "post",
        aliases: &[],
        summary: "Post a message to a Slack channel or thread.",
        usage: "dimo slack post <channel-id> --text <str|@file|-> [--thread-ts <ts>] [--bot <id>]",
        positionals: &[pos("channel-id", true, "Slack channel ID.")],
        flags: &[
            fl("text", &["message"], FlagType::Payload, true, false, "Message text."),
            fl("thread-ts", &[], FlagType::String, false, false, "Parent message timestamp for thread reply."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo slack post C0123456 --text \"Build green!\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "slack",
        subcommand: "search",
        aliases: &[],
        summary: "Search Slack workspace messages.",
        usage: "dimo slack search <query> [--count <n>] [--bot <id>]",
        positionals: &[pos("query", true, "Search query.")],
        flags: &[
            fl("count", &["limit"], FlagType::U64, false, false, "Max results (1..=50)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo slack search \"release\" --count 15 --json"],
        notes: &[],
    },
    // ── Linear Shortcut ──────────────────────────────────────────────────────
    CommandSpec {
        domain: "linear",
        subcommand: "teams",
        aliases: &[],
        summary: "List Linear teams and workflow states.",
        usage: "dimo linear teams [--bot <id>]",
        positionals: &[],
        flags: &[fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID.")],
        examples: &["dimo linear teams --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "linear",
        subcommand: "search",
        aliases: &[],
        summary: "Search Linear issues or list recent issues.",
        usage: "dimo linear search [query] [--limit <n>] [--bot <id>]",
        positionals: &[pos("query", false, "Search term (omit for recent issues).")],
        flags: &[
            fl("query", &[], FlagType::String, false, false, "Search term."),
            fl("limit", &[], FlagType::U64, false, false, "Max issues (1..=50)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo linear search \"auth\" --limit 10 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "linear",
        subcommand: "get",
        aliases: &[],
        summary: "Fetch full details and comments for a Linear issue.",
        usage: "dimo linear get <issue-id> [--bot <id>]",
        positionals: &[pos("issue-id", true, "Linear UUID or identifier (e.g. ENG-123).")],
        flags: &[fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID.")],
        examples: &["dimo linear get ENG-123 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "linear",
        subcommand: "create",
        aliases: &[],
        summary: "Create a new Linear issue.",
        usage: "dimo linear create --team <team-id> --title <t> [--description <d|@file>] [--priority <0..4>]",
        positionals: &[],
        flags: &[
            fl("team", &["team-id"], FlagType::String, true, false, "Linear team UUID."),
            fl("title", &[], FlagType::String, true, false, "Issue title."),
            fl("description", &[], FlagType::Payload, false, false, "Markdown description."),
            fl("priority", &[], FlagType::U64, false, false, "Priority 0..4 (0=None, 1=Urgent, 4=Low)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo linear create --team team_1 --title \"Fix login\" --priority 2 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "linear",
        subcommand: "update",
        aliases: &[],
        summary: "Update an existing Linear issue.",
        usage: "dimo linear update <issue-id> [--title <t>] [--description <d|@file>] [--state <state-id>] [--priority <0..4>]",
        positionals: &[pos("issue-id", true, "Linear issue UUID or identifier.")],
        flags: &[
            fl("title", &[], FlagType::String, false, false, "Updated title."),
            fl("description", &[], FlagType::Payload, false, false, "Updated description."),
            fl("state", &["state-id"], FlagType::String, false, false, "Workflow state UUID."),
            fl("priority", &[], FlagType::U64, false, false, "Priority 0..4."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo linear update ENG-123 --priority 1 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "linear",
        subcommand: "comment",
        aliases: &[],
        summary: "Post a comment on a Linear issue.",
        usage: "dimo linear comment <issue-id> --body <text|@file|->",
        positionals: &[pos("issue-id", true, "Linear issue UUID or identifier.")],
        flags: &[
            fl("body", &["message"], FlagType::Payload, true, false, "Markdown comment body."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo linear comment ENG-123 --body \"Shipped in #42\" --json"],
        notes: &[],
    },
    // ── GitHub Shortcut ──────────────────────────────────────────────────────
    CommandSpec {
        domain: "github",
        subcommand: "repos",
        aliases: &[],
        summary: "List accessible GitHub repositories sorted by recent updates.",
        usage: "dimo github repos [--per-page <n>] [--bot <id>]",
        positionals: &[],
        flags: &[
            fl("per-page", &["limit"], FlagType::U64, false, false, "Repositories per page (1..=50)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo github repos --per-page 20 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "github",
        subcommand: "file",
        aliases: &[],
        summary: "Read a text file from a GitHub repository.",
        usage: "dimo github file <owner/repo> <path> [--ref <git-ref>]",
        positionals: &[
            pos("repo", true, "Repository (`owner/repo`)."),
            pos("path", true, "File path in repository."),
        ],
        flags: &[
            fl("owner", &[], FlagType::String, false, false, "Repo owner (alternative to owner/repo)."),
            fl("repo", &[], FlagType::String, false, false, "Repo name (alternative to owner/repo)."),
            fl("path", &[], FlagType::String, false, false, "File path."),
            fl("ref", &["git-ref"], FlagType::String, false, false, "Branch, tag, or commit SHA."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo github file acme/app README.md --ref main --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "github",
        subcommand: "issues",
        aliases: &[],
        summary: "Search GitHub issues and pull requests.",
        usage: "dimo github issues <query> [--per-page <n>]",
        positionals: &[pos("query", true, "GitHub search query.")],
        flags: &[
            fl("per-page", &["limit"], FlagType::U64, false, false, "Results per page (1..=30)."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo github issues \"repo:acme/app is:open is:issue\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "github",
        subcommand: "issue-get",
        aliases: &[],
        summary: "Get details of a GitHub issue or PR by number.",
        usage: "dimo github issue-get <owner/repo> <number>",
        positionals: &[
            pos("repo", true, "Repository (`owner/repo`)."),
            pos("number", true, "Issue or PR number."),
        ],
        flags: &[
            fl("owner", &[], FlagType::String, false, false, "Repo owner."),
            fl("repo", &[], FlagType::String, false, false, "Repo name."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo github issue-get acme/app 42 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "github",
        subcommand: "issue-create",
        aliases: &[],
        summary: "Create a new GitHub issue.",
        usage: "dimo github issue-create <owner/repo> --title <t> [--body <text|@file>] [--label <l>...]",
        positionals: &[pos("repo", true, "Repository (`owner/repo`).")],
        flags: &[
            fl("title", &[], FlagType::String, true, false, "Issue title."),
            fl("body", &[], FlagType::Payload, false, false, "Issue body."),
            fl("label", &[], FlagType::String, false, true, "Label (repeatable)."),
            fl("owner", &[], FlagType::String, false, false, "Repo owner."),
            fl("repo", &[], FlagType::String, false, false, "Repo name."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo github issue-create acme/app --title \"Bug\" --label bug --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "github",
        subcommand: "comment",
        aliases: &[],
        summary: "Post a comment on a GitHub issue or pull request.",
        usage: "dimo github comment <owner/repo> <number> --body <text|@file|->",
        positionals: &[
            pos("repo", true, "Repository (`owner/repo`)."),
            pos("number", true, "Issue or PR number."),
        ],
        flags: &[
            fl("body", &["message"], FlagType::Payload, true, false, "Comment body."),
            fl("owner", &[], FlagType::String, false, false, "Repo owner."),
            fl("repo", &[], FlagType::String, false, false, "Repo name."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo github comment acme/app 42 --body \"LGTM\" --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "github",
        subcommand: "prs",
        aliases: &[],
        summary: "List pull requests in a GitHub repository.",
        usage: "dimo github prs <owner/repo> [--state open|closed|all] [--per-page <n>]",
        positionals: &[pos("repo", true, "Repository (`owner/repo`).")],
        flags: &[
            fl("state", &[], FlagType::String, false, false, "PR state: open, closed, or all."),
            fl("per-page", &["limit"], FlagType::U64, false, false, "Results per page (1..=30)."),
            fl("owner", &[], FlagType::String, false, false, "Repo owner."),
            fl("repo", &[], FlagType::String, false, false, "Repo name."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo github prs acme/app --state open --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "github",
        subcommand: "runs",
        aliases: &[],
        summary: "List recent GitHub Actions workflow runs for a repository.",
        usage: "dimo github runs <owner/repo> [--per-page <n>]",
        positionals: &[pos("repo", true, "Repository (`owner/repo`).")],
        flags: &[
            fl("per-page", &["limit"], FlagType::U64, false, false, "Runs per page (1..=30)."),
            fl("owner", &[], FlagType::String, false, false, "Repo owner."),
            fl("repo", &[], FlagType::String, false, false, "Repo name."),
            fl("bot", &["bot-id"], FlagType::String, false, false, "Bot ID."),
        ],
        examples: &["dimo github runs acme/app --per-page 10 --json"],
        notes: &[],
    },
    // ── Plugin Runtime Management & Authoring ────────────────────────────────
    CommandSpec {
        domain: "plugin",
        subcommand: "list",
        aliases: &[],
        summary: "List installed plugins and managed runtimes.",
        usage: "dimo plugin list",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin list --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "info",
        aliases: &[],
        summary: "Show detailed metadata, README summary, and contributions of an installed plugin.",
        usage: "dimo plugin info <plugin-id>",
        positionals: &[pos("plugin-id", true, "Plugin ID.")],
        flags: &[],
        examples: &["dimo plugin info acme.notes --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "enable",
        aliases: &[],
        summary: "Enable an installed plugin.",
        usage: "dimo plugin enable <plugin-id>",
        positionals: &[pos("plugin-id", true, "Plugin ID.")],
        flags: &[],
        examples: &["dimo plugin enable acme.notes --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "disable",
        aliases: &[],
        summary: "Disable an installed plugin.",
        usage: "dimo plugin disable <plugin-id>",
        positionals: &[pos("plugin-id", true, "Plugin ID.")],
        flags: &[],
        examples: &["dimo plugin disable acme.notes --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "install",
        aliases: &[],
        summary: "Install a plugin from a local package path or Marketplace (<owner>/<name>).",
        usage: "dimo plugin install <path|owner/name> [--tag <tag>] [--conflict <mode>]",
        positionals: &[pos("source", true, "Local package directory/archive or marketplace `<owner>/<plugin-name>`.")],
        flags: &[
            fl("tag", &[], FlagType::String, false, false, "Optional marketplace version tag."),
            fl("conflict", &[], FlagType::String, false, false, "Conflict policy (replace|keep)."),
        ],
        examples: &["dimo plugin install ./my-plugin --json", "dimo plugin install acme/notes --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "update",
        aliases: &[],
        summary: "Update an installed plugin.",
        usage: "dimo plugin update <plugin-id>",
        positionals: &[pos("plugin-id", true, "Plugin ID.")],
        flags: &[],
        examples: &["dimo plugin update acme.notes --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "uninstall",
        aliases: &[],
        summary: "Uninstall a plugin (retains plugin data by default unless --delete-data is set).",
        usage: "dimo plugin uninstall <plugin-id> [--delete-data]",
        positionals: &[pos("plugin-id", true, "Plugin ID.")],
        flags: &[fl("delete-data", &[], FlagType::Bool, false, false, "Delete persisted plugin data.")],
        examples: &["dimo plugin uninstall acme.notes --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "logs",
        aliases: &[],
        summary: "Read recent runtime logs for an installed plugin.",
        usage: "dimo plugin logs <plugin-id> [--tail <n>] [--after <cursor>]",
        positionals: &[pos("plugin-id", true, "Plugin ID.")],
        flags: &[
            fl("tail", &[], FlagType::U64, false, false, "Return only the last N log lines."),
            fl("after", &[], FlagType::U64, false, false, "Cursor timestamp/sequence."),
        ],
        examples: &["dimo plugin logs acme.notes --tail 50 --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "doctor",
        aliases: &[],
        summary: "Run runtime diagnostics (worker state, quarantine, missing runtimes, crashes) for a plugin.",
        usage: "dimo plugin doctor <plugin-id>",
        positionals: &[pos("plugin-id", true, "Plugin ID.")],
        flags: &[],
        examples: &["dimo plugin doctor acme.notes --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "marketplace",
        aliases: &[],
        summary: "Browse or search the Dimo plugin marketplace catalog.",
        usage: "dimo plugin marketplace [query]",
        positionals: &[pos("query", false, "Optional search query.")],
        flags: &[fl("query", &[], FlagType::String, false, false, "Search query.")],
        examples: &["dimo plugin marketplace --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "mcp-status",
        aliases: &[],
        summary: "Inspect Managed MCP runtime status across plugins (or one plugin).",
        usage: "dimo plugin mcp-status [plugin-id]",
        positionals: &[pos("plugin-id", false, "Optional plugin ID filter.")],
        flags: &[],
        examples: &["dimo plugin mcp-status --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "invoke",
        aliases: &[],
        summary: "Invoke a plugin worker command handler directly.",
        usage: "dimo plugin invoke <plugin-id> <command> [--payload <json|@file|->]",
        positionals: &[
            pos("plugin-id", true, "Plugin ID."),
            pos("command", true, "Command/handler name."),
        ],
        flags: &[fl("payload", &["input"], FlagType::Payload, false, false, "JSON input payload.")],
        examples: &["dimo plugin invoke acme.notes sync --payload '{}' --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "cli-alias",
        aliases: &[],
        summary: "List, pin, or clear disambiguating `dimo x <namespace>` plugin CLI aliases.",
        usage: "dimo plugin cli-alias <list | set <namespace> <publisher/plugin-id> | clear <namespace>>",
        positionals: &[
            pos("action", true, "Action: list, set, or clear."),
            pos("namespace", false, "Short namespace under `dimo x`."),
            pos("plugin", false, "Canonical `<publisher>/<plugin-id>` (for set)."),
        ],
        flags: &[],
        examples: &[
            "dimo plugin cli-alias list --json",
            "dimo plugin cli-alias set notes acme/notes --json",
            "dimo plugin cli-alias clear notes --json",
        ],
        notes: &["Resolves Fail-Closed ExitCode::Conflict (5) when two plugins claim the same short namespace."],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "init",
        aliases: &[],
        summary: "Scaffold a new v4 Dimo plugin package (delegated to bundled plugin-cli).",
        usage: "dimo plugin init [args...]",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin init my-plugin"],
        notes: &["Authoring subcommands (init, validate, build, test, dev, reload, pack, toolchain, run) delegate to bundled plugin-cli."],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "validate",
        aliases: &[],
        summary: "Validate a v4 plugin manifest & contributions (delegated to bundled plugin-cli).",
        usage: "dimo plugin validate [args...]",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin validate ."],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "build",
        aliases: &[],
        summary: "Build a v4 plugin package (delegated to bundled plugin-cli).",
        usage: "dimo plugin build [args...]",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin build"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "test",
        aliases: &[],
        summary: "Run a v4 plugin's test suite (delegated to bundled plugin-cli).",
        usage: "dimo plugin test [args...]",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin test"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "dev",
        aliases: &[],
        summary: "Run local plugin dev watch/link loop (delegated to bundled plugin-cli).",
        usage: "dimo plugin dev [args...]",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin dev"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "reload",
        aliases: &[],
        summary: "Reload a linked plugin on the running Host (delegated to bundled plugin-cli).",
        usage: "dimo plugin reload [args...]",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin reload"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "pack",
        aliases: &[],
        summary: "Pack a v4 plugin archive (delegated to bundled plugin-cli).",
        usage: "dimo plugin pack [args...]",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin pack"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "toolchain",
        aliases: &[],
        summary: "Inspect or manage plugin authoring toolchain (delegated to bundled plugin-cli).",
        usage: "dimo plugin toolchain [args...]",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin toolchain"],
        notes: &[],
    },
    CommandSpec {
        domain: "plugin",
        subcommand: "run",
        aliases: &[],
        summary: "Run a plugin authoring script/entrypoint (delegated to bundled plugin-cli).",
        usage: "dimo plugin run [args...]",
        positionals: &[],
        flags: &[],
        examples: &["dimo plugin run"],
        notes: &[],
    },
    // ── Isolated Plugin CLI Extension Seam (`dimo x`) ────────────────────────
    CommandSpec {
        domain: "x",
        subcommand: "list",
        aliases: &[],
        summary: "List active plugin-contributed CLI namespaces, canonical keys, commands, and conflicts.",
        usage: "dimo x [list]",
        positionals: &[],
        flags: &[],
        examples: &["dimo x list --json"],
        notes: &[],
    },
    CommandSpec {
        domain: "x",
        subcommand: "<target>",
        aliases: &[],
        summary: "Invoke a plugin-contributed CLI command by short namespace or canonical <publisher>/<plugin-id>.",
        usage: "dimo x <namespace|publisher/plugin-id> <subcommand> [flags...]",
        positionals: &[
            pos("target", true, "Plugin short namespace or canonical `<publisher>/<plugin-id>`."),
            pos("subcommand", true, "Plugin-declared subcommand name."),
        ],
        flags: &[
            fl("payload", &[], FlagType::Payload, false, false, "Optional JSON arguments object."),
            fl("value-stdin", &[], FlagType::Bool, false, false, "Read sensitive text argument from stdin."),
        ],
        examples: &[
            "dimo x list --json",
            "dimo x <namespace> <subcommand> --json",
            "dimo x <publisher>/<plugin-id> <subcommand> --json",
        ],
        notes: &[
            "Plugin CLI commands are strictly isolated under `dimo x` and never shadow official domains.",
            "On namespace conflict (exit 5), call canonical `dimo x <publisher>/<plugin-id>` or pin via `dimo plugin cli-alias set`.",
        ],
    },
];

/// Return all declarative command specs.
#[cfg(test)]
pub fn all_commands() -> &'static [CommandSpec] {
    COMMAND_SPECS
}

/// Return all command specs belonging to `domain`.
pub fn commands_for_domain(domain: &str) -> Vec<&'static CommandSpec> {
    COMMAND_SPECS
        .iter()
        .filter(|spec| spec.domain == domain)
        .collect()
}

/// Find a specific command spec by domain and subcommand (or alias).
pub fn find_command(domain: &str, subcommand: &str) -> Option<&'static CommandSpec> {
    COMMAND_SPECS.iter().find(|spec| {
        spec.domain == domain
            && (spec.subcommand == subcommand || spec.aliases.contains(&subcommand))
    })
}

/// Returns true if the parsed positionals indicate a passthrough command whose
/// child flags are forwarded verbatim to `dimo-server` or `plugin-cli`.
pub fn is_passthrough_command(positionals: &[String]) -> bool {
    match positionals.first().map(String::as_str) {
        Some("serve" | "host") => true,
        Some("plugin") => positionals
            .get(1)
            .map(String::as_str)
            .is_some_and(|sub| PLUGIN_AUTHORING_SUBCOMMANDS.contains(&sub)),
        _ => false,
    }
}

/// Command-aware boolean flag check backed directly by [`COMMAND_SPECS`].
///
/// Handles flags like `--tail` that are `Bool` in `session read` yet `U64` in
/// `plugin logs`, while preserving 100% backwards compatibility for all existing
/// boolean flags when parsed before a subcommand is known.
pub fn is_boolean_flag_for(positionals: &[String], name: &str) -> bool {
    if matches!(name, "json" | "pretty" | "help") {
        return true;
    }

    // 1. Exact command match: authoritative flag type from CommandSpec.
    if let Some(domain) = positionals.first().map(String::as_str) {
        let sub = positionals.get(1).map(String::as_str).unwrap_or("");
        if let Some(spec) = find_command(domain, sub)
            && let Some(flag) = spec
                .flags
                .iter()
                .find(|f| f.name == name || f.aliases.contains(&name))
        {
            return flag.kind == FlagType::Bool;
        }
    }

    // 2. Fallback: any boolean flag declared in COMMAND_SPECS (plus legacy compatibility).
    if COMMAND_SPECS.iter().any(|spec| {
        spec.flags
            .iter()
            .any(|f| f.kind == FlagType::Bool && (f.name == name || f.aliases.contains(&name)))
    }) {
        return true;
    }

    // 3. Legacy boolean flags not bound to a single subcommand yet (backwards compat).
    matches!(name, "dry-run")
}

/// Render top-level `dimo --help` directly from [`DOMAIN_METAS`] and [`GLOBAL_FLAGS`].
pub fn render_top_level_help() -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "dimo {} — Unified Native CLI for Dimo Host, Workbench, Agents, Bots, Browser, Connectors & Plugins",
        env!("CARGO_PKG_VERSION")
    ));
    lines.push(String::new());
    lines.push("USAGE:".to_string());
    lines.push("  dimo <domain> [subcommand] [args...] [flags...]".to_string());
    lines.push("  dimo x <namespace|publisher/plugin-id> <subcommand> [flags...]".to_string());
    lines.push(String::new());
    lines.push("GLOBAL FLAGS (accepted before or after subcommand):".to_string());
    for gf in GLOBAL_FLAGS {
        lines.push(format!("  {:<26} {}", gf.flag, gf.description));
    }
    lines.push(String::new());
    lines.push("PAYLOAD SAFETY:".to_string());
    lines.push(
        "  Text/JSON flags (--prompt, --message, --content, --payload, --text, --body, --file)"
            .to_string(),
    );
    lines.push(
        "  accept @<file-path> or - (stdin) to safely carry multiline UTF-8 payloads.".to_string(),
    );
    lines.push(String::new());
    lines.push("DOMAINS:".to_string());
    for meta in DOMAIN_METAS {
        lines.push(format!("  {:<15} {}", meta.domain, meta.summary));
    }
    lines.push(String::new());
    lines.push(
        "Run `dimo help <domain> [subcommand]`, `dimo agent-context --json`, or `dimo skills get <topic>` for details."
            .to_string(),
    );
    lines.join("\n")
}

/// Render help for a specific domain (and optional subcommand) directly from [`COMMAND_SPECS`].
pub fn render_domain_help(domain: &str, subcommand: Option<&str>) -> String {
    if let Some(sub) = subcommand
        && !sub.is_empty()
        && let Some(spec) = find_command(domain, sub)
    {
        return render_command_help(spec);
    }

    let specs = commands_for_domain(domain);
    if specs.is_empty() {
        return render_top_level_help();
    }

    if specs.len() == 1 && specs[0].subcommand.is_empty() {
        return render_command_help(specs[0]);
    }

    let summary = DOMAIN_METAS
        .iter()
        .find(|m| m.domain == domain)
        .map(|m| m.summary)
        .unwrap_or("");

    let mut lines = Vec::new();
    if summary.is_empty() {
        lines.push(format!("dimo {domain}"));
    } else {
        lines.push(format!("dimo {domain} — {summary}"));
    }
    lines.push(String::new());
    lines.push("SUBCOMMANDS:".to_string());
    for spec in &specs {
        let name = if spec.subcommand.is_empty() {
            spec.domain
        } else {
            spec.subcommand
        };
        lines.push(format!("  {:<18} {}", name, spec.summary));
    }
    lines.push(String::new());
    lines.push("USAGE:".to_string());
    for spec in &specs {
        lines.push(format!("  {}", spec.usage));
    }
    if let Some(topic) = DOMAIN_METAS
        .iter()
        .find(|m| m.domain == domain)
        .and_then(|m| m.skill_topic)
    {
        lines.push(String::new());
        lines.push(format!(
            "Run `dimo help {domain} <subcommand>` or `dimo skills get {topic}` for detailed examples."
        ));
    }
    lines.join("\n")
}

/// Render detailed help for a single [`CommandSpec`].
pub fn render_command_help(spec: &CommandSpec) -> String {
    let mut lines = Vec::new();
    let title = if spec.subcommand.is_empty() {
        format!("dimo {}", spec.domain)
    } else {
        format!("dimo {} {}", spec.domain, spec.subcommand)
    };
    lines.push(format!("{title} — {}", spec.summary));
    lines.push(String::new());
    lines.push("USAGE:".to_string());
    lines.push(format!("  {}", spec.usage));

    if !spec.positionals.is_empty() {
        lines.push(String::new());
        lines.push("ARGUMENTS:".to_string());
        for p in spec.positionals {
            let req = if p.required { "required" } else { "optional" };
            lines.push(format!("  {:<18} ({}) {}", p.name, req, p.description));
        }
    }

    if !spec.flags.is_empty() {
        lines.push(String::new());
        lines.push("FLAGS:".to_string());
        for f in spec.flags {
            let mut label = format!("--{}", f.name);
            if f.kind != FlagType::Bool {
                label.push_str(&format!(" <{}>", f.kind.as_str()));
            }
            let mut tags = Vec::new();
            if f.required {
                tags.push("required");
            }
            if f.repeatable {
                tags.push("repeatable");
            }
            let tag_str = if tags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", tags.join(", "))
            };
            lines.push(format!("  {:<28} {}{}", label, f.description, tag_str));
        }
    }

    if !spec.examples.is_empty() {
        lines.push(String::new());
        lines.push("EXAMPLES:".to_string());
        for ex in spec.examples {
            lines.push(format!("  {ex}"));
        }
    }

    if !spec.notes.is_empty() {
        lines.push(String::new());
        lines.push("NOTES:".to_string());
        for note in spec.notes {
            lines.push(format!("  - {note}"));
        }
    }

    lines.join("\n")
}

/// Render `dimo x --help` combining static `CommandSpec` info with live active plugin
/// namespaces/commands/conflicts when Host is reachable.
pub fn render_x_help(plugin_catalog: Option<&Value>) -> String {
    let mut out = render_domain_help("x", None);
    let Some(catalog) = plugin_catalog else {
        return out;
    };
    let active_section = format_plugin_catalog_summary(catalog);
    if !active_section.is_empty() {
        out.push_str("\n\n");
        out.push_str(&active_section);
    }
    out
}

fn format_plugin_catalog_summary(catalog: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(namespaces) = catalog.get("namespaces").and_then(Value::as_array)
        && !namespaces.is_empty()
    {
        lines.push("ACTIVE PLUGIN NAMESPACES (dimo x):".to_string());
        for entry in namespaces {
            let ns = entry
                .get("namespace")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let status = entry
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("active");
            let plugin = entry
                .get("plugin")
                .or_else(|| entry.get("canonical"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if status == "conflict" {
                let candidates = entry
                    .get("candidates")
                    .or_else(|| entry.get("plugins"))
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                lines.push(format!("  {:<18} [CONFLICT] {}", ns, candidates));
            } else {
                lines.push(format!("  {:<18} -> {}", ns, plugin));
            }
        }
    }

    if let Some(cmds) = catalog.get("commands").and_then(Value::as_array)
        && !cmds.is_empty()
    {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push("ACTIVE PLUGIN COMMANDS:".to_string());
        for cmd in cmds {
            let ns = cmd
                .get("namespace")
                .and_then(Value::as_str)
                .or_else(|| cmd.get("plugin").and_then(Value::as_str))
                .unwrap_or("plugin");
            let name = cmd
                .get("name")
                .or_else(|| cmd.get("subcommand"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let summary = cmd.get("summary").and_then(Value::as_str).unwrap_or("");
            if !name.is_empty() {
                lines.push(format!("  dimo x {ns} {name:<18} {summary}"));
            }
        }
    }

    lines.join("\n")
}

/// Build the full machine-readable `dimo agent-context` schema from [`COMMAND_SPECS`],
/// optionally filtered to a single domain and merged with active `dimo x` plugin commands.
pub fn build_agent_context_json(
    domain_filter: Option<&str>,
    plugin_catalog: Option<&Value>,
) -> Value {
    let filter = domain_filter
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut commands: Vec<Value> = COMMAND_SPECS
        .iter()
        .filter(|spec| filter.is_none_or(|d| spec.domain == d))
        .map(command_spec_to_json)
        .collect();

    // Merge active `dimo x` plugin commands when Host returned `plugin_cli_catalog`.
    let mut plugin_cli_meta = None;
    if let Some(catalog) = plugin_catalog
        && filter.is_none_or(|d| d == "x")
    {
        if let Some(plugin_cmds) = catalog.get("commands").and_then(Value::as_array) {
            for pcmd in plugin_cmds {
                if let Some(entry) = plugin_command_to_agent_context_json(pcmd) {
                    commands.push(entry);
                }
            }
        }
        if catalog.get("commands").is_some()
            || catalog.get("namespaces").is_some()
            || catalog.get("conflicts").is_some()
        {
            plugin_cli_meta = Some(catalog.clone());
        }
    }

    let domains: Vec<Value> = DOMAIN_METAS
        .iter()
        .filter(|m| filter.is_none_or(|d| m.domain == d))
        .map(|meta| {
            let domain_cmds = commands_for_domain(meta.domain);
            let subcommands: Vec<&str> = domain_cmds
                .iter()
                .filter(|c| !c.subcommand.is_empty())
                .map(|c| c.subcommand)
                .collect();
            let mut key_flags = BTreeSet::new();
            for cmd in &domain_cmds {
                for flag in cmd.flags {
                    key_flags.insert(format!("--{}", flag.name));
                }
            }
            json!({
                "domain": meta.domain,
                "summary": meta.summary,
                "subcommands": subcommands,
                "keyFlags": key_flags.into_iter().collect::<Vec<_>>(),
            })
        })
        .collect();

    let global_flags: Vec<Value> = GLOBAL_FLAGS
        .iter()
        .map(|gf| {
            let mut obj = Map::new();
            obj.insert("flag".to_string(), json!(gf.flag));
            if !gf.aliases.is_empty() {
                obj.insert("aliases".to_string(), json!(gf.aliases));
            }
            obj.insert("description".to_string(), json!(gf.description));
            Value::Object(obj)
        })
        .collect();

    let mut root = Map::new();
    root.insert("schemaVersion".to_string(), json!(1));
    root.insert("commandCount".to_string(), json!(commands.len()));
    root.insert(
        "cli".to_string(),
        json!({
            "name": "dimo",
            "version": env!("CARGO_PKG_VERSION"),
            "recommendedFlag": "--json",
            "payloadSafety": "Pass large or multiline UTF-8 text/JSON via @<file-path> or - (stdin) on --prompt, --message, --content, --payload, --text, --body, and --file.",
        }),
    );
    root.insert("reservedDomains".to_string(), json!(RESERVED_OFFICIAL_DOMAINS));
    root.insert("commands".to_string(), Value::Array(commands));
    root.insert("domains".to_string(), Value::Array(domains));
    root.insert("globalFlags".to_string(), Value::Array(global_flags));
    root.insert(
        "exitCodes".to_string(),
        json!({
            "0": "success",
            "1": "runtime_error",
            "2": "invalid_args",
            "3": "forbidden",
            "4": "not_found",
            "5": "conflict (retryable after re-reading latest version/revision, URL mismatch, or dimo x namespace collision)",
            "10": "transport_blocked (DIMO_SANDBOX_TRANSPORT_BLOCKED)"
        }),
    );
    root.insert("skillTopics".to_string(), skills::list_topics_value());
    if let Some(pcli) = plugin_cli_meta {
        root.insert("pluginCli".to_string(), pcli);
    }
    Value::Object(root)
}

fn command_spec_to_json(spec: &CommandSpec) -> Value {
    let command = if spec.subcommand.is_empty() {
        format!("dimo {}", spec.domain)
    } else {
        format!("dimo {} {}", spec.domain, spec.subcommand)
    };
    let mut path = vec![spec.domain];
    if !spec.subcommand.is_empty() {
        path.push(spec.subcommand);
    }

    let flags: Vec<Value> = spec
        .flags
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "aliases": f.aliases,
                "type": f.kind.as_str(),
                "required": f.required,
                "repeatable": f.repeatable,
                "description": f.description,
            })
        })
        .collect();

    let repeatable_flags: Vec<&str> = spec
        .flags
        .iter()
        .filter(|f| f.repeatable)
        .map(|f| f.name)
        .collect();

    let positionals: Vec<Value> = spec
        .positionals
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "required": p.required,
                "description": p.description,
            })
        })
        .collect();

    json!({
        "command": command,
        "domain": spec.domain,
        "subcommand": spec.subcommand,
        "path": path,
        "aliases": spec.aliases,
        "summary": spec.summary,
        "usage": spec.usage,
        "positionalArgs": positionals,
        "flags": flags,
        "repeatableFlags": repeatable_flags,
        "examples": spec.examples,
        "notes": spec.notes,
        "source": "official",
    })
}

fn plugin_command_to_agent_context_json(pcmd: &Value) -> Option<Value> {
    let name = pcmd
        .get("name")
        .or_else(|| pcmd.get("subcommand"))
        .and_then(Value::as_str)?
        .trim();
    if name.is_empty() {
        return None;
    }
    let canonical = pcmd
        .get("plugin")
        .or_else(|| pcmd.get("canonical"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let namespace = pcmd
        .get("namespace")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let target = namespace.unwrap_or(canonical);
    let command = if target.is_empty() {
        format!("dimo x {name}")
    } else {
        format!("dimo x {target} {name}")
    };
    let summary = pcmd.get("summary").and_then(Value::as_str).unwrap_or("");
    let usage = pcmd
        .get("usage")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{command} [flags...]"));
    let flags = pcmd.get("flags").cloned().unwrap_or_else(|| json!([]));
    let positionals = pcmd
        .get("positionals")
        .or_else(|| pcmd.get("positionalArgs"))
        .cloned()
        .unwrap_or_else(|| json!([]));
    let examples = pcmd.get("examples").cloned().unwrap_or_else(|| json!([]));

    Some(json!({
        "command": command,
        "domain": "x",
        "subcommand": name,
        "path": ["x", target, name],
        "aliases": [],
        "summary": summary,
        "usage": usage,
        "positionalArgs": positionals,
        "flags": flags,
        "repeatableFlags": [],
        "examples": examples,
        "notes": [],
        "source": "plugin",
        "plugin": canonical,
        "namespace": namespace,
    }))
}
