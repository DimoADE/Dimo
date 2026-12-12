//! Zero-dependency CLI argument parser and UTF-8 / `@file` / `-` stdin payload loader.
//!
//! Accepts global flags (`--json`, `--pretty`, `--env`, `--idempotency-key`,
//! `--retry-launch`, `--timeout`, `--help`, `--version`) either before or after
//! subcommands, supports `--flag val`, `--flag=val`, repeatable flags (e.g.
//! `--grant`), and loads `@<path>` / `-` payloads verbatim so large multiline
//! UTF-8 prompts never hit Windows 32 KB `CreateProcess` limits or shell quoting.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
};

use serde_json::Value;

use crate::{output::CliError, spec};

/// Global flags accepted anywhere in the command line.
#[derive(Debug, Clone, Default)]
pub struct GlobalOptions {
    pub json: bool,
    pub pretty: bool,
    pub env: Option<String>,
    pub idempotency_key: Option<String>,
    pub timeout_secs: Option<u64>,
    pub help: bool,
    pub version: bool,
}

/// Parsed command-line tokens split into global options, positional args,
/// value flags (repeatable), boolean presence flags, and original raw argv.
#[derive(Debug, Clone, Default)]
pub struct ParsedArgs {
    pub global: GlobalOptions,
    pub positionals: Vec<String>,
    pub flags: BTreeMap<String, Vec<String>>,
    pub bools: BTreeSet<String>,
    pub raw_args: Vec<String>,
}

/// Parse an argument slice (excluding argv[0]) into [`ParsedArgs`].
pub fn parse_args<S: AsRef<str>>(raw_args: &[S]) -> Result<ParsedArgs, CliError> {
    let mut parsed = ParsedArgs {
        raw_args: raw_args.iter().map(|s| s.as_ref().to_string()).collect(),
        ..Default::default()
    };
    let mut i = 0;
    let mut after_double_dash = false;

    while i < raw_args.len() {
        let token = raw_args[i].as_ref();
        if after_double_dash {
            parsed.positionals.push(token.to_string());
            i += 1;
            continue;
        }
        if token == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if token == "-h" {
            parsed.global.help = true;
            i += 1;
            continue;
        }
        if token == "-V" {
            parsed.global.version = true;
            i += 1;
            continue;
        }
        if token == "-y" {
            parsed.bools.insert("yes".to_string());
            i += 1;
            continue;
        }

        let is_plugin_x = parsed.positionals.first().map(String::as_str) == Some("x");
        let is_passthrough = spec::is_passthrough_command(&parsed.positionals);

        if let Some(long) = token.strip_prefix("--") {
            let (raw_name, inline_val) = match long.split_once('=') {
                Some((name, val)) => (name, Some(val)),
                None => (long, None),
            };
            if raw_name.is_empty() {
                return Err(CliError::invalid_args("Empty flag name `--` encountered."));
            }
            let name = raw_name.to_string();

            // Handle global flags first.
            match name.as_str() {
                "json" => {
                    if let Some(v) = inline_val {
                        parsed.global.json = parse_bool_literal(&name, v)?;
                    } else {
                        parsed.global.json = true;
                    }
                    i += 1;
                    continue;
                }
                "pretty" => {
                    if let Some(v) = inline_val {
                        parsed.global.pretty = parse_bool_literal(&name, v)?;
                    } else {
                        parsed.global.pretty = true;
                    }
                    i += 1;
                    continue;
                }
                "help" => {
                    parsed.global.help = true;
                    i += 1;
                    continue;
                }
                "version" if parsed.positionals.is_empty() && inline_val.is_none() => {
                    parsed.global.version = true;
                    i += 1;
                    continue;
                }
                "env" if !is_passthrough => {
                    let val = take_flag_value(&name, inline_val, raw_args, &mut i)?;
                    parsed.global.env = Some(val.clone());
                    // Also record in flags so subcommands that inspect `--env` directly see it.
                    parsed.flags.entry(name).or_default().push(val);
                    continue;
                }
                "idempotency-key" | "retry-launch" if !is_passthrough => {
                    let val = take_flag_value(&name, inline_val, raw_args, &mut i)?;
                    parsed.global.idempotency_key = Some(val);
                    continue;
                }
                "timeout" if !is_passthrough => {
                    let val = take_flag_value(&name, inline_val, raw_args, &mut i)?;
                    let is_browser_wait = parsed.positionals.first().map(String::as_str)
                        == Some("browser")
                        && parsed.positionals.get(1).map(String::as_str) == Some("wait");
                    if is_browser_wait {
                        // `dimo browser wait --timeout <ms>` accepts page-wait milliseconds
                        // without polluting the global HTTP timeout (seconds).
                        val.parse::<u64>().map_err(|_| {
                            CliError::invalid_args(format!(
                                "Invalid value for `--timeout`: expected positive integer milliseconds, got `{val}`"
                            ))
                        })?;
                    } else {
                        let secs = val.parse::<u64>().map_err(|_| {
                            CliError::invalid_args(format!(
                                "Invalid value for `--timeout`: expected positive integer seconds, got `{val}`"
                            ))
                        })?;
                        parsed.global.timeout_secs = Some(secs);
                    }
                    parsed.flags.entry(name).or_default().push(val);
                    continue;
                }
                _ => {}
            }

            let known_bool = spec::is_boolean_flag_for(&parsed.positionals, &name);

            if let Some(val) = inline_val {
                if known_bool && !is_plugin_x && !is_passthrough {
                    if parse_bool_literal(&name, val)? {
                        parsed.bools.insert(name);
                    } else {
                        parsed.bools.remove(&name);
                    }
                } else {
                    parsed.flags.entry(name).or_default().push(val.to_string());
                }
                i += 1;
                continue;
            }

            if known_bool {
                parsed.bools.insert(name);
                i += 1;
                continue;
            }

            // For dynamic `dimo x` plugin commands and passthrough commands (`serve`,
            // `host`, `plugin <authoring>`), treat a trailing `--flag` (or one followed
            // immediately by another `--...` flag) as a boolean presence flag rather than
            // failing with "Flag requires a value".
            if (is_plugin_x || is_passthrough)
                && (i + 1 >= raw_args.len() || raw_args[i + 1].as_ref().starts_with("--"))
            {
                parsed.bools.insert(name);
                i += 1;
                continue;
            }

            let val = take_flag_value(&name, None, raw_args, &mut i)?;
            parsed.flags.entry(name).or_default().push(val);
            continue;
        }

        parsed.positionals.push(token.to_string());
        i += 1;
    }

    Ok(parsed)
}

fn take_flag_value<S: AsRef<str>>(
    name: &str,
    inline_val: Option<&str>,
    raw_args: &[S],
    index: &mut usize,
) -> Result<String, CliError> {
    if let Some(val) = inline_val {
        *index += 1;
        return Ok(val.to_string());
    }
    let next = *index + 1;
    if next >= raw_args.len() {
        return Err(CliError::invalid_args(format!(
            "Flag `--{name}` requires a value."
        )));
    }
    let val = raw_args[next].as_ref().to_string();
    *index += 2;
    Ok(val)
}

fn parse_bool_literal(name: &str, raw: &str) -> Result<bool, CliError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        other => Err(CliError::invalid_args(format!(
            "Invalid boolean for `--{name}`: `{other}` (expected true|false)."
        ))),
    }
}

impl ParsedArgs {
    /// Return positional argument at `index` (relative to the full positional slice).
    pub fn pos(&self, index: usize) -> Option<&str> {
        self.positionals.get(index).map(String::as_str)
    }

    /// Require positional argument at `index`.
    pub fn req_pos(&self, index: usize, label: &str) -> Result<&str, CliError> {
        self.pos(index).ok_or_else(|| {
            CliError::invalid_args(format!("Missing required argument `<{label}>`."))
        })
    }

    /// Return the last value for `--<name>` (standard CLI override semantics).
    pub fn flag(&self, name: &str) -> Option<&str> {
        self.flags
            .get(name)
            .and_then(|vals| vals.last())
            .map(String::as_str)
    }

    /// Return the first matching flag across alias names.
    pub fn flag_any(&self, names: &[&str]) -> Option<&str> {
        names.iter().find_map(|name| self.flag(name))
    }

    /// Return all values for a repeatable flag (e.g. `--grant`).
    pub fn flag_all(&self, name: &str) -> Vec<String> {
        self.flags.get(name).cloned().unwrap_or_default()
    }

    /// Require a flag value.
    pub fn req_flag(&self, name: &str) -> Result<&str, CliError> {
        self.flag(name)
            .ok_or_else(|| CliError::invalid_args(format!("Missing required flag `--{name}`.")))
    }

    /// Return whether a boolean flag was set.
    pub fn has_bool(&self, name: &str) -> bool {
        self.bools.contains(name)
    }

    /// Parse an optional integer flag.
    pub fn flag_u64(&self, name: &str) -> Result<Option<u64>, CliError> {
        let Some(raw) = self.flag(name) else {
            return Ok(None);
        };
        let parsed = raw.parse::<u64>().map_err(|_| {
            CliError::invalid_args(format!(
                "Flag `--{name}` expects an unsigned integer, got `{raw}`."
            ))
        })?;
        Ok(Some(parsed))
    }

    /// Parse a required integer flag.
    pub fn req_flag_u64(&self, name: &str) -> Result<u64, CliError> {
        let raw = self.req_flag(name)?;
        raw.parse::<u64>().map_err(|_| {
            CliError::invalid_args(format!(
                "Flag `--{name}` expects an unsigned integer, got `{raw}`."
            ))
        })
    }

    /// Resolve a text payload flag supporting `@<file-path>` and `-` (stdin).
    pub fn payload_flag(&self, name: &str) -> Result<Option<String>, CliError> {
        let Some(raw) = self.flag(name) else {
            return Ok(None);
        };
        resolve_payload(raw, name).map(Some)
    }

    /// Resolve a required text payload flag supporting `@<file-path>` and `-` (stdin).
    pub fn req_payload_flag(&self, name: &str) -> Result<String, CliError> {
        let raw = self.req_flag(name)?;
        resolve_payload(raw, name)
    }

    /// Resolve a JSON payload flag supporting inline JSON, `@<file-path>`, or `-` (stdin).
    pub fn json_flag(&self, name: &str) -> Result<Option<Value>, CliError> {
        let Some(raw) = self.flag(name) else {
            return Ok(None);
        };
        resolve_json_payload(raw, name).map(Some)
    }

    /// Resolve a file-oriented JSON spec flag (`--file <path|->`), where a bare
    /// path (with or without leading `@`) is read from disk, `-` reads stdin,
    /// and raw `{...}` / `[...]` JSON is also accepted directly.
    pub fn spec_file_flag(&self, name: &str) -> Result<Option<Value>, CliError> {
        let Some(raw) = self.flag(name) else {
            return Ok(None);
        };
        resolve_spec_file(raw, name).map(Some)
    }

    /// Resolve a required `--file <path|->` JSON spec flag.
    pub fn req_spec_file_flag(&self, name: &str) -> Result<Value, CliError> {
        let raw = self.req_flag(name)?;
        resolve_spec_file(raw, name)
    }
}

/// Resolve a payload value:
/// - `"-"` reads UTF-8 text from stdin.
/// - `"@<path>"` reads UTF-8 text from `<path>`.
/// - anything else is returned verbatim.
pub fn resolve_payload(raw: &str, flag_name: &str) -> Result<String, CliError> {
    if raw == "-" {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).map_err(|err| {
            CliError::invalid_args(format!("Failed to read stdin for `--{flag_name}`: {err}"))
        })?;
        return Ok(buf);
    }
    if let Some(path) = raw.strip_prefix('@') {
        if path.trim().is_empty() {
            return Err(CliError::invalid_args(format!(
                "Empty file path after `@` in `--{flag_name}`."
            )));
        }
        return fs::read_to_string(path).map_err(|err| {
            CliError::invalid_args(format!(
                "Failed to read file `{path}` for `--{flag_name}`: {err}"
            ))
        });
    }
    Ok(raw.to_string())
}

/// Resolve a JSON value from inline JSON, `@<file-path>`, or `-` (stdin).
pub fn resolve_json_payload(raw: &str, flag_name: &str) -> Result<Value, CliError> {
    let text = resolve_payload(raw, flag_name)?;
    serde_json::from_str(&text).map_err(|err| {
        CliError::invalid_args(format!(
            "Invalid JSON payload for `--{flag_name}`: {err}"
        ))
    })
}

/// Resolve a JSON spec from `--file <path|->` (accepting bare file paths, `@path`,
/// `-` for stdin, or inline JSON objects/arrays).
pub fn resolve_spec_file(raw: &str, flag_name: &str) -> Result<Value, CliError> {
    let trimmed = raw.trim();
    if trimmed == "-" || trimmed.starts_with('@') {
        return resolve_json_payload(trimmed, flag_name);
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return serde_json::from_str(trimmed).map_err(|err| {
            CliError::invalid_args(format!(
                "Invalid inline JSON for `--{flag_name}`: {err}"
            ))
        });
    }
    let text = fs::read_to_string(trimmed).map_err(|err| {
        CliError::invalid_args(format!(
            "Failed to read spec file `{trimmed}` for `--{flag_name}`: {err}"
        ))
    })?;
    serde_json::from_str(&text).map_err(|err| {
        CliError::invalid_args(format!(
            "Invalid JSON in spec file `{trimmed}` for `--{flag_name}`: {err}"
        ))
    })
}
