//! `dimo` — Unified Native CLI for Dimo Host, Workbench, Agents, Bots, Browser, Connectors & Plugins.

mod args;
mod client;
mod commands;
mod output;
mod skills;
mod spec;

#[cfg(test)]
mod tests;

use std::time::Instant;

use client::{HostClient, HostConfig};
use commands::CommandOutput;
use output::{ExitCode, OutputFormat, ResponseMeta};

#[tokio::main]
async fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let exit_code = run_cli(&raw_args).await;
    std::process::exit(exit_code);
}

async fn run_cli(raw_args: &[String]) -> i32 {
    let started = Instant::now();
    let fallback_json = raw_args
        .iter()
        .any(|a| a == "--json" || a.starts_with("--json="));
    let fallback_pretty = raw_args
        .iter()
        .any(|a| a == "--pretty" || a.starts_with("--pretty="));

    let parsed = match args::parse_args(raw_args) {
        Ok(parsed) => parsed,
        Err(err) => {
            let format = OutputFormat::resolve(fallback_json, fallback_pretty);
            emit_error(&err, format, &[]);
            return err.exit_code.as_i32();
        }
    };

    let format = OutputFormat::resolve(parsed.global.json, parsed.global.pretty);
    let config = HostConfig::discover(&parsed.global);
    let extra_secrets: Vec<String> = config.bearer_token.iter().cloned().collect();
    let secret_refs: Vec<&str> = extra_secrets.iter().map(String::as_str).collect();
    let meta = ResponseMeta {
        operation_id: config.operation_id.clone(),
        host_id: config.host_id.clone(),
        duration_ms: 0,
    };
    let client = HostClient::new(config);

    match commands::dispatch(&parsed, &client).await {
        Ok(CommandOutput::RawMarkdown(markdown)) => {
            let redacted = output::redact_output(&markdown, &secret_refs);
            print!("{redacted}");
            if !redacted.ends_with('\n') {
                println!();
            }
            ExitCode::Success.as_i32()
        }
        Ok(CommandOutput::Structured(data)) => {
            let final_meta = ResponseMeta {
                duration_ms: started.elapsed().as_millis() as u64,
                ..meta
            };
            let rendered = output::format_success(data, &final_meta, format, &secret_refs);
            println!("{rendered}");
            ExitCode::Success.as_i32()
        }
        Ok(CommandOutput::ForwardedExit(code)) => code,
        Err(err) => {
            emit_error(&err, format, &secret_refs);
            err.exit_code.as_i32()
        }
    }
}

fn emit_error(err: &output::CliError, format: OutputFormat, extra_secrets: &[&str]) {
    let rendered = output::format_error(err, format, extra_secrets);
    match format {
        OutputFormat::Json => {
            println!("{rendered}");
            if err.sandbox_blocked {
                let stderr_msg = output::redact_output(&err.message, extra_secrets);
                eprintln!("{stderr_msg}");
            }
        }
        OutputFormat::Pretty => {
            eprintln!("{rendered}");
        }
    }
}
