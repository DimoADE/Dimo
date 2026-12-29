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

mod commands_a;
mod commands_b;
mod commands_c;
mod commands_d;
mod commands_e;
mod commands_f;

static ALL_COMMAND_SPECS: std::sync::LazyLock<Vec<CommandSpec>> = std::sync::LazyLock::new(|| {
    let mut specs = Vec::with_capacity(
        commands_a::COMMAND_SPECS_A.len()
            + commands_d::COMMAND_SPECS_D.len()
            + commands_b::COMMAND_SPECS_B.len()
            + commands_e::COMMAND_SPECS_E.len()
            + commands_c::COMMAND_SPECS_C.len()
            + commands_f::COMMAND_SPECS_F.len(),
    );
    specs.extend_from_slice(commands_a::COMMAND_SPECS_A);
    specs.extend_from_slice(commands_d::COMMAND_SPECS_D);
    specs.extend_from_slice(commands_b::COMMAND_SPECS_B);
    specs.extend_from_slice(commands_e::COMMAND_SPECS_E);
    specs.extend_from_slice(commands_c::COMMAND_SPECS_C);
    specs.extend_from_slice(commands_f::COMMAND_SPECS_F);
    specs
});

/// Return all declarative command specs.
// Exposed for runtime spec queries and tests.
pub fn all_commands() -> &'static [CommandSpec] {
    &ALL_COMMAND_SPECS
}

/// Return all command specs belonging to `domain`.
pub fn commands_for_domain(domain: &str) -> Vec<&'static CommandSpec> {
    all_commands()
        .iter()
        .filter(|spec| spec.domain == domain)
        .collect()
}

/// Find a specific command spec by domain and subcommand (or alias).
pub fn find_command(domain: &str, subcommand: &str) -> Option<&'static CommandSpec> {
    all_commands().iter().find(|spec| {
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

/// Command-aware boolean flag check backed directly by [`all_commands()`].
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

    // 2. Fallback: any boolean flag declared in all_commands() (plus legacy compatibility).
    if all_commands().iter().any(|spec| {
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

/// Render help for a specific domain (and optional subcommand) directly from [`all_commands()`].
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

/// Build the full machine-readable `dimo agent-context` schema from [`all_commands()`],
/// optionally filtered to a single domain and merged with active `dimo x` plugin commands.
pub fn build_agent_context_json(
    domain_filter: Option<&str>,
    plugin_catalog: Option<&Value>,
) -> Value {
    let filter = domain_filter.map(str::trim).filter(|s| !s.is_empty());

    let mut commands: Vec<Value> = all_commands()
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
    root.insert(
        "reservedDomains".to_string(),
        json!(RESERVED_OFFICIAL_DOMAINS),
    );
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
