//! Top-level command routing across all Dimo CLI domains.

pub mod automation;
pub mod bots;
pub mod browser;
pub mod cli_install;
pub mod collab;
pub mod connectors;
pub mod host_ops;
pub mod meta;
pub mod orchestration;
pub mod plugins;
pub mod workbench;
pub mod workflow_local;

use serde_json::{Map, Value, json};

use crate::{args::ParsedArgs, client::HostClient, output::CliError, skills, spec};

/// Output produced by executing a CLI command.
#[derive(Debug, Clone)]
pub enum CommandOutput {
    /// Structured JSON payload rendered either as `--json` envelope or `--pretty`.
    Structured(Value),
    /// Raw Markdown output (used by `dimo skills get <topic>` and `--help`),
    /// never wrapped in a JSON envelope.
    RawMarkdown(String),
    /// Exit code returned directly by a delegated child process (`dimo-server` or `plugin-cli`)
    /// whose stdio was inherited verbatim.
    ForwardedExit(i32),
}

/// Dispatch a parsed command line against the discovered Host client.
pub async fn dispatch(args: &ParsedArgs, client: &HostClient) -> Result<CommandOutput, CliError> {
    if args.global.version {
        return Ok(CommandOutput::Structured(json!({
            "name": "dimo",
            "version": env!("CARGO_PKG_VERSION"),
        })));
    }

    let Some(domain) = args.pos(0) else {
        return Ok(CommandOutput::RawMarkdown(spec::render_top_level_help()));
    };

    let is_plugin_authoring_help = domain == "plugin"
        && args
            .pos(1)
            .is_some_and(|sub| spec::PLUGIN_AUTHORING_SUBCOMMANDS.contains(&sub));

    if args.global.help && !is_plugin_authoring_help {
        if domain == "x" {
            let catalog = plugins::fetch_plugin_cli_catalog_best_effort(client).await;
            return Ok(CommandOutput::RawMarkdown(spec::render_x_help(
                catalog.as_ref(),
            )));
        }
        return Ok(CommandOutput::RawMarkdown(spec::render_domain_help(
            domain,
            args.pos(1),
        )));
    }

    match domain {
        // Phase 1: Host lifecycle, discovery & agent inspection
        "status" => meta::dispatch_status(client).await,
        "open" => host_ops::dispatch_open(args, client).await,
        "serve" => host_ops::dispatch_serve(args),
        "host" => host_ops::dispatch_host(args),
        "agent" => host_ops::dispatch_agent(args, client).await,
        "search" => meta::dispatch_search(args, client).await,
        "ask" => collab::dispatch_ask(args, client).await,
        "agent-context" => Ok(meta::dispatch_agent_context(args, client).await),
        "skills" => dispatch_skills(args),
        "cli" => cli_install::dispatch_cli(args),
        "version" => Ok(CommandOutput::Structured(json!({
            "name": "dimo",
            "version": env!("CARGO_PKG_VERSION"),
        }))),
        // Phase 2: Workbench (worktree, file, terminal, project) & Browser
        "worktree" => orchestration::dispatch_worktree(args, client).await,
        "file" => workbench::dispatch_file(args, client).await,
        "terminal" => workbench::dispatch_terminal(args, client).await,
        "project" => orchestration::dispatch_project(args, client).await,
        "browser" => browser::dispatch_browser(args, client).await,
        // Multi-agent orchestration & Bot v2
        "env" => orchestration::dispatch_env(args, client).await,
        "session" => orchestration::dispatch_session(args, client).await,
        "task" => orchestration::dispatch_task(args, client).await,
        "item" => bots::dispatch_item(args, client).await,
        "worker" => bots::dispatch_worker(args, client).await,
        "bot" => bots::dispatch_bot(args, client).await,
        "group" => bots::dispatch_group(args, client).await,
        "space" => collab::dispatch_space(args, client).await,
        "feedback" => collab::dispatch_feedback(args, client).await,
        "approval" => collab::dispatch_approval(args, client).await,
        "secret" => collab::dispatch_secret(args, client).await,
        // Pulse & Workflows
        "pulse" => automation::dispatch_pulse(args, client).await,
        "workflow" => automation::dispatch_workflow(args, client).await,
        // Phase 3: Built-in SaaS Connectors
        "connector" => connectors::dispatch_connector(args, client).await,
        "google" => connectors::dispatch_google(args, client).await,
        "slack" => connectors::dispatch_slack(args, client).await,
        "linear" => connectors::dispatch_linear(args, client).await,
        "github" => connectors::dispatch_github(args, client).await,
        // Phase 4: Unified Plugins & Isolated `dimo x` Seam
        "plugin" => plugins::dispatch_plugin(args, client).await,
        "x" => plugins::dispatch_x(args, client).await,
        "ext" => Err(CliError::invalid_args_with_hint(
            "`ext` is reserved; use `dimo x` to invoke plugin CLI extensions.",
            "Run `dimo x list --json` or `dimo x --help` to inspect active plugin commands.",
        )),
        "help" => {
            let topic = args.pos(1).unwrap_or("");
            if topic.is_empty() {
                Ok(CommandOutput::RawMarkdown(spec::render_top_level_help()))
            } else if topic == "x" {
                let catalog = plugins::fetch_plugin_cli_catalog_best_effort(client).await;
                Ok(CommandOutput::RawMarkdown(spec::render_x_help(
                    catalog.as_ref(),
                )))
            } else {
                Ok(CommandOutput::RawMarkdown(spec::render_domain_help(
                    topic,
                    args.pos(2),
                )))
            }
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown command `{other}`."),
            "Run `dimo --help`, `dimo agent-context --json`, or `dimo skills list` to see available commands.",
        )),
    }
}

fn dispatch_skills(args: &ParsedArgs) -> Result<CommandOutput, CliError> {
    let sub = args.pos(1).unwrap_or("list");
    match sub {
        "list" => Ok(CommandOutput::Structured(skills::list_topics_value())),
        "installed" => Ok(CommandOutput::Structured(
            skills::list_installed_skills_value(),
        )),
        "get" => {
            let topic = args.req_pos(2, "topic")?;
            let guide = skills::get_topic(topic)?;
            Ok(CommandOutput::RawMarkdown(guide.markdown.to_string()))
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `skills` subcommand `{other}`."),
            "Use `dimo skills list`, `dimo skills installed`, or `dimo skills get <topic>`.",
        )),
    }
}

/// Helper: insert optional string field into a JSON object map.
pub fn insert_opt_str(map: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(val) = value {
        map.insert(key.to_string(), json!(val));
    }
}

/// Helper: insert optional owned string field into a JSON object map.
pub fn insert_opt_string(map: &mut Map<String, Value>, key: &str, value: Option<String>) {
    if let Some(val) = value {
        map.insert(key.to_string(), json!(val));
    }
}

/// Helper: insert optional u64 field into a JSON object map.
pub fn insert_opt_u64(map: &mut Map<String, Value>, key: &str, value: Option<u64>) {
    if let Some(val) = value {
        map.insert(key.to_string(), json!(val));
    }
}

/// Helper: insert `environment_id` when `--env` is set to a non-local Host ID.
pub fn insert_env_id(map: &mut Map<String, Value>, args: &ParsedArgs) {
    if let Some(env_id) = args
        .global
        .env
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty() && *e != "local")
    {
        map.insert("environment_id".to_string(), json!(env_id));
    }
}

/// Helper: insert `bot_id` from `--bot` flag or `DIMO_BOT_ID` context if present.
pub fn insert_bot_id(map: &mut Map<String, Value>, args: &ParsedArgs, client: &HostClient) {
    if let Some(bot_id) = args
        .flag_any(&["bot", "bot-id"])
        .or(client.config().bot_id.as_deref())
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        map.insert("bot_id".to_string(), json!(bot_id));
    }
}
