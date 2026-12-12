//! High-value diagnostic, search, and agent self-discovery commands:
//! `dimo status`, `dimo search`, and `dimo agent-context`.

use std::time::{Duration, Instant};

use delegation_proto::BrokerMessage;
use serde_json::{Map, Value, json};

use crate::{
    args::ParsedArgs,
    client::HostClient,
    commands::{CommandOutput, cli_install, insert_opt_str, insert_opt_u64, plugins},
    output::CliError,
    spec,
};

/// Inspect Host connectivity, `runtime-endpoint.json`, CLI PATH installation status,
/// and active session/Bot caller context. Never leaks raw bearer tokens.
pub async fn dispatch_status(client: &HostClient) -> Result<CommandOutput, CliError> {
    let cfg = client.config();
    let configured = cfg.host_url.is_some() || cfg.broker_socket.is_some();

    let started = Instant::now();
    let (reachable, latency_ms, probe_error) = if cfg
        .host_url
        .as_deref()
        .is_some_and(|u| !u.trim().is_empty())
    {
        match client.health_check(Duration::from_secs(2)).await {
            Ok(()) => (true, Some(started.elapsed().as_millis() as u64), None),
            Err(err) => (false, None, Some(err.message)),
        }
    } else if cfg.broker_socket.is_some() {
        match client
            .call_companion_with_timeout(&BrokerMessage::Ping, Some(Duration::from_secs(2)))
            .await
        {
            Ok(_) => (true, Some(started.elapsed().as_millis() as u64), None),
            Err(err) => (false, None, Some(err.message)),
        }
    } else {
        (
            false,
            None,
            Some("No Dimo Host URL or broker socket configured".to_string()),
        )
    };

    let cli_status = match std::env::current_exe() {
        Ok(exe) => cli_install::inspect_status(&exe, &cli_install::default_install_dir()),
        Err(err) => json!({ "error": err.to_string() }),
    };

    Ok(CommandOutput::Structured(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "host": {
            "configured": configured,
            "reachable": reachable,
            "latencyMs": latency_ms,
            "hostUrl": cfg.host_url,
            "ipcEndpoint": cfg.ipc_endpoint,
            "brokerSocket": cfg.broker_socket,
            "runtimeEndpointFile": cfg.runtime_endpoint_file.as_ref().map(|p| p.display().to_string()),
            "hostId": cfg.host_id,
            "error": probe_error,
        },
        "context": {
            "conversationId": cfg.conversation_id,
            "botId": cfg.bot_id,
            "product": cfg.product,
            "mandateOrigin": cfg.mandate_origin,
            "authenticated": cfg.bearer_token.as_deref().is_some_and(|t| !t.is_empty()),
        },
        "cliInstall": cli_status,
    })))
}

/// Full-text search across conversation history (`dimo search <query>`).
pub async fn dispatch_search(
    args: &ParsedArgs,
    client: &HostClient,
) -> Result<CommandOutput, CliError> {
    let query = args
        .pos(1)
        .or_else(|| args.flag("query"))
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .ok_or_else(|| {
            CliError::invalid_args_with_hint(
                "Missing required `<query>` argument for `dimo search`.",
                "Usage: dimo search <query> [--project <id>] [--workspace <id>] [--limit <n>] [--offset <n>]",
            )
        })?;

    let mut body = Map::new();
    body.insert("query".to_string(), json!(query));
    insert_opt_str(
        &mut body,
        "workspaceId",
        args.flag_any(&["workspace", "workspace-id"]),
    );
    insert_opt_str(
        &mut body,
        "projectId",
        args.flag_any(&["project", "project-id"]),
    );
    insert_opt_u64(&mut body, "limit", args.flag_u64("limit")?);
    insert_opt_u64(&mut body, "offset", args.flag_u64("offset")?);

    let data = client
        .call_command("conversation_search", Value::Object(body))
        .await?;
    Ok(CommandOutput::Structured(data))
}

/// Emit the full machine-readable JSON schema of official CLI commands from `spec.rs`,
/// optionally filtered by `--domain <name>` and dynamically merged with active `dimo x`
/// plugin commands when Host is reachable.
pub async fn dispatch_agent_context(args: &ParsedArgs, client: &HostClient) -> CommandOutput {
    let domain_filter = args.flag("domain").or_else(|| args.pos(1));
    let plugin_catalog = if domain_filter.is_none_or(|d| d == "x") {
        plugins::fetch_plugin_cli_catalog_best_effort(client).await
    } else {
        None
    };
    CommandOutput::Structured(spec::build_agent_context_json(
        domain_filter,
        plugin_catalog.as_ref(),
    ))
}
