//! Host command handlers for the plugin `cli.command` capability seam (`dimo x`).
//!
//! Zero plugin-ID special cases (ADR-0069): every installed and enabled v4 plugin
//! declaring `kind: "cli.command"` is indexed through [`plugins::CliExtensionRegistry`]
//! and invoked strictly against its own Managed MCP runtime or Worker handler.

use std::{collections::BTreeMap, process::Stdio, sync::OnceLock, time::Duration};

use application::{ApplicationError, Principal};
use plugins::{
    CliAliasStore, CliExtensionBinding, CliExtensionCommandSpec, CliExtensionFlagType,
    CliExtensionResolveError, CliExtensionTarget, InstalledPlugin, NamespaceResolution,
    PluginActivation, admit_plugin_mcp,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
};
use utils::secret_scanner::SecretScanner;

use super::ServerApplicationDomains;

const MCP_STDIO_CALL_TIMEOUT: Duration = Duration::from_secs(45);
const MCP_HTTP_CALL_TIMEOUT: Duration = Duration::from_secs(45);

static PLUGIN_MCP_HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn plugin_mcp_http_client() -> &'static reqwest::Client {
    PLUGIN_MCP_HTTP_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(MCP_HTTP_CALL_TIMEOUT)
            .no_proxy()
            .build()
            .expect("plugin MCP HTTP client")
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginCliInvokeArgs {
    target: CliExtensionTarget,
    subcommand: String,
    #[serde(default)]
    arguments: Value,
    #[serde(default)]
    conversation_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginCliAliasSetArgs {
    namespace: String,
    plugin: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginCliAliasClearArgs {
    namespace: String,
}

impl ServerApplicationDomains {
    pub(super) fn cli_alias_store(&self) -> CliAliasStore {
        CliAliasStore::new(&self.data_dir)
    }

    pub(super) async fn plugin_cli_catalog(&self) -> Result<Value, ApplicationError> {
        let aliases = self
            .cli_alias_store()
            .list()
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        let registry = self
            .plugin_control_plane()
            .await?
            .cli_extension_registry(&aliases)
            .await
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        Ok(registry.catalog_json())
    }

    pub(super) async fn plugin_cli_alias_list(&self) -> Result<Value, ApplicationError> {
        let aliases = self
            .cli_alias_store()
            .list()
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        let registry = self
            .plugin_control_plane()
            .await?
            .cli_extension_registry(&aliases)
            .await
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        let catalog = registry.catalog_json();
        Ok(json!({
            "aliases": aliases,
            "namespaces": catalog.get("namespaces").cloned().unwrap_or_else(|| json!({})),
            "conflicts": catalog.get("conflicts").cloned().unwrap_or_else(|| json!([])),
        }))
    }

    pub(super) async fn plugin_cli_alias_set(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let parsed: PluginCliAliasSetArgs = serde_json::from_value(args)
            .map_err(|err| ApplicationError::bad_request(format!("invalid args: {err}")))?;
        let store = self.cli_alias_store();
        let aliases = store
            .set(parsed.namespace.trim(), parsed.plugin.trim())
            .map_err(|err| ApplicationError::bad_request(err.to_string()))?;
        let registry = self
            .plugin_control_plane()
            .await?
            .cli_extension_registry(&aliases)
            .await
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        let resolution = registry
            .get_namespace(parsed.namespace.trim())
            .map(namespace_resolution_json);
        Ok(json!({
            "namespace": parsed.namespace.trim(),
            "plugin": parsed.plugin.trim(),
            "resolution": resolution,
            "aliases": aliases,
        }))
    }

    pub(super) async fn plugin_cli_alias_clear(
        &self,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let parsed: PluginCliAliasClearArgs = serde_json::from_value(args)
            .map_err(|err| ApplicationError::bad_request(format!("invalid args: {err}")))?;
        let store = self.cli_alias_store();
        let removed = store
            .clear(parsed.namespace.trim())
            .map_err(|err| ApplicationError::bad_request(err.to_string()))?;
        let aliases = store
            .list()
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        let registry = self
            .plugin_control_plane()
            .await?
            .cli_extension_registry(&aliases)
            .await
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        let resolution = registry
            .get_namespace(parsed.namespace.trim())
            .map(namespace_resolution_json);
        Ok(json!({
            "namespace": parsed.namespace.trim(),
            "removed": removed,
            "resolution": resolution,
            "aliases": aliases,
        }))
    }

    pub(super) async fn plugin_cli_invoke(
        &self,
        principal: &Principal,
        args: Value,
    ) -> Result<Value, ApplicationError> {
        let parsed: PluginCliInvokeArgs = serde_json::from_value(args)
            .map_err(|err| ApplicationError::bad_request(format!("invalid args: {err}")))?;
        let subcommand = parsed.subcommand.trim();
        if subcommand.is_empty() {
            return Err(ApplicationError::bad_request(
                "plugin_cli_invoke requires a non-empty subcommand",
            ));
        }

        let aliases = self
            .cli_alias_store()
            .list()
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        let control_plane = self.plugin_control_plane().await?;
        let installed = control_plane
            .catalog()
            .await
            .map_err(|err| ApplicationError::internal(err.to_string()))?;
        let registry =
            plugins::CliExtensionRegistry::from_installed_plugins(&installed, &aliases);

        let resolved = registry
            .resolve_invocation(parsed.target, subcommand)
            .map_err(map_resolve_error)?;

        let mapped_args = map_cli_arguments(&resolved.command, &parsed.arguments)?;

        let raw_result = match &resolved.command.binding {
            CliExtensionBinding::Worker { handler } => {
                let mut worker_input = mapped_args;
                if let Some(conv_id) = parsed
                    .conversation_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    && let Some(obj) = worker_input.as_object_mut()
                {
                    obj.insert("_dimoConversationId".to_string(), json!(conv_id));
                }
                let mut invoke_args = json!({
                    "pluginId": resolved.plugin_id,
                    "command": handler,
                    "input": worker_input,
                });
                if let Some(timeout_secs) = resolved.command.timeout_seconds {
                    invoke_args["timeoutSeconds"] = json!(timeout_secs);
                }
                self.plugin_command_invoke(principal, invoke_args).await?
            }
            CliExtensionBinding::Mcp { tool } => {
                let plugin = installed
                    .iter()
                    .find(|p| {
                        p.id() == resolved.plugin_id
                            && p.activation == PluginActivation::Enabled
                    })
                    .ok_or_else(|| {
                        ApplicationError::not_found(format!(
                            "plugin `{}` is not installed or enabled",
                            resolved.canonical_key
                        ))
                    })?;
                self.invoke_plugin_owned_mcp_tool(plugin, tool, mapped_args)
                    .await?
            }
        };

        Ok(json!({
            "plugin": resolved.canonical_key,
            "namespace": resolved.namespace,
            "subcommand": resolved.command.name,
            "viaCanonical": resolved.via_canonical,
            "result": redact_json_value(raw_result),
        }))
    }

    async fn invoke_plugin_owned_mcp_tool(
        &self,
        plugin: &InstalledPlugin,
        tool_name: &str,
        arguments: Value,
    ) -> Result<Value, ApplicationError> {
        let (server_id, raw_spec) = find_plugin_mcp_spec_for_tool(plugin, tool_name).ok_or_else(
            || {
                ApplicationError::not_found(format!(
                    "plugin `{}` does not declare MCP tool `{tool_name}` in its enabled content.mcp",
                    plugin.id()
                ))
            },
        )?;

        let projected_id = plugins::projected_mcp_server_id(plugin.id(), &server_id, &raw_spec);
        let materialized = crate::host::plugin_projections::materialize_plugin_mcp_spec(
            self.plugin_control_plane.as_ref(),
            self.worker_runtime.as_ref(),
            self.host_call.as_ref(),
            plugin,
            &server_id,
            &projected_id,
            raw_spec,
        )
        .await?
        .ok_or_else(|| {
            ApplicationError::not_found(format!(
                "managed MCP runtime `{server_id}` for plugin `{}` is not available",
                plugin.id()
            ))
        })?;

        let transport_type = materialized
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("stdio");
        if transport_type.eq_ignore_ascii_case("http")
            || materialized.get("url").and_then(Value::as_str).is_some()
        {
            call_http_mcp_tool(&materialized, tool_name, arguments).await
        } else {
            call_stdio_mcp_tool(&materialized, tool_name, arguments).await
        }
    }
}

fn find_plugin_mcp_spec_for_tool(
    plugin: &InstalledPlugin,
    tool_name: &str,
) -> Option<(String, Value)> {
    let mcp_map = plugin.package.mcp.as_object()?;
    let mut fallback: Option<(String, Value)> = None;
    for (server_id, spec) in mcp_map {
        let admitted = admit_plugin_mcp(plugin.id(), server_id, spec, &plugin.config);
        if admitted.tools.iter().any(|t| t.name == tool_name) {
            return Some((server_id.clone(), spec.clone()));
        }
        if fallback.is_none() && admitted.tools.is_empty() {
            fallback = Some((server_id.clone(), spec.clone()));
        }
    }
    fallback
}

fn namespace_resolution_json(resolution: &NamespaceResolution) -> Value {
    match resolution {
        NamespaceResolution::Unique(plugin) => json!({ "status": "unique", "plugin": plugin }),
        NamespaceResolution::Pinned(plugin) => json!({ "status": "pinned", "plugin": plugin }),
        NamespaceResolution::Conflict(candidates) => {
            json!({ "status": "conflict", "candidates": candidates })
        }
    }
}

fn map_resolve_error(error: CliExtensionResolveError) -> ApplicationError {
    match error {
        CliExtensionResolveError::Conflict {
            namespace,
            candidates,
        } => {
            let list = candidates
                .iter()
                .map(|c| format!("`dimo x {c} <subcommand>`"))
                .collect::<Vec<_>>()
                .join(", ");
            let example_pin = candidates
                .first()
                .map(|c| format!("dimo plugin cli-alias set {namespace} {c}"))
                .unwrap_or_else(|| {
                    format!("dimo plugin cli-alias set {namespace} <publisher>/<plugin-id>")
                });
            ApplicationError::conflict(format!(
                "cli_namespace_conflict: CLI namespace `{namespace}` is claimed by multiple enabled plugins ({list}). Use a canonical address or pin a default owner with `{example_pin}`."
            ))
        }
        CliExtensionResolveError::NotFound { message, .. } => ApplicationError::not_found(message),
    }
}

fn map_cli_arguments(
    command: &CliExtensionCommandSpec,
    raw_arguments: &Value,
) -> Result<Value, ApplicationError> {
    let mut out = Map::new();
    let incoming = match raw_arguments {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        other => {
            return Err(ApplicationError::bad_request(format!(
                "arguments must be a JSON object, got {other}"
            )));
        }
    };

    // Map positional arguments if supplied in `positionals` (or legacy `_positionals`) array.
    if let Some(pos_values) = incoming
        .get("positionals")
        .or_else(|| incoming.get("_positionals"))
        .and_then(Value::as_array)
    {
        for (idx, pos_spec) in command.positionals.iter().enumerate() {
            if let Some(val) = pos_values.get(idx) {
                let coerced =
                    coerce_flag_value(&pos_spec.name, CliExtensionFlagType::String, val)?;
                out.insert(pos_spec.name.clone(), coerced);
            }
        }
    }

    // Build lookup from both CLI flag name and target param key -> FlagSpec.
    let mut flag_by_name: BTreeMap<&str, &plugins::CliExtensionFlagSpec> = BTreeMap::new();
    for flag in &command.flags {
        flag_by_name.insert(flag.name.as_str(), flag);
        flag_by_name.insert(flag.target_param_key(), flag);
    }

    for (key, value) in &incoming {
        if key == "positionals" || key == "_positionals" {
            continue;
        }
        if let Some(flag_spec) = flag_by_name.get(key.as_str()) {
            let coerced = coerce_flag_value(&flag_spec.name, flag_spec.flag_type, value)?;
            out.insert(flag_spec.target_param_key().to_owned(), coerced);
        } else {
            out.insert(key.clone(), value.clone());
        }
    }

    for pos_spec in &command.positionals {
        if pos_spec.required && !out.contains_key(&pos_spec.name) {
            return Err(ApplicationError::bad_request(format!(
                "missing required positional argument `<{}>` for `{}`",
                pos_spec.name, command.name
            )));
        }
    }

    for flag_spec in &command.flags {
        if flag_spec.required && !out.contains_key(flag_spec.target_param_key()) {
            return Err(ApplicationError::bad_request(format!(
                "missing required flag `--{}` for `{}`",
                flag_spec.name, command.name
            )));
        }
    }

    Ok(Value::Object(out))
}

fn coerce_flag_value(
    name: &str,
    flag_type: CliExtensionFlagType,
    value: &Value,
) -> Result<Value, ApplicationError> {
    match flag_type {
        CliExtensionFlagType::Bool => match value {
            Value::Bool(b) => Ok(Value::Bool(*b)),
            Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => Ok(Value::Bool(true)),
                "false" | "0" | "no" => Ok(Value::Bool(false)),
                other => Err(ApplicationError::bad_request(format!(
                    "flag `--{name}` expects boolean, got `{other}`"
                ))),
            },
            _ => Err(ApplicationError::bad_request(format!(
                "flag `--{name}` expects boolean"
            ))),
        },
        CliExtensionFlagType::U64 => match value {
            Value::Number(n) if n.as_u64().is_some() => Ok(value.clone()),
            Value::String(s) => s
                .trim()
                .parse::<u64>()
                .map(|v| json!(v))
                .map_err(|_| {
                    ApplicationError::bad_request(format!(
                        "flag `--{name}` expects unsigned integer, got `{s}`"
                    ))
                }),
            _ => Err(ApplicationError::bad_request(format!(
                "flag `--{name}` expects unsigned integer"
            ))),
        },
        CliExtensionFlagType::I64 => match value {
            Value::Number(n) if n.as_i64().is_some() => Ok(value.clone()),
            Value::String(s) => s
                .trim()
                .parse::<i64>()
                .map(|v| json!(v))
                .map_err(|_| {
                    ApplicationError::bad_request(format!(
                        "flag `--{name}` expects integer, got `{s}`"
                    ))
                }),
            _ => Err(ApplicationError::bad_request(format!(
                "flag `--{name}` expects integer"
            ))),
        },
        CliExtensionFlagType::Number => match value {
            Value::Number(_) => Ok(value.clone()),
            Value::String(s) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| {
                    ApplicationError::bad_request(format!(
                        "flag `--{name}` expects number, got `{s}`"
                    ))
                }),
            _ => Err(ApplicationError::bad_request(format!(
                "flag `--{name}` expects number"
            ))),
        },
        CliExtensionFlagType::String | CliExtensionFlagType::Payload => match value {
            Value::String(_) => Ok(value.clone()),
            other => Ok(Value::String(other.to_string())),
        },
        CliExtensionFlagType::StringList => match value {
            Value::Array(_) => Ok(value.clone()),
            Value::String(s) => {
                let items: Vec<Value> = s
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(|item| Value::String(item.to_owned()))
                    .collect();
                Ok(Value::Array(items))
            }
            _ => Err(ApplicationError::bad_request(format!(
                "flag `--{name}` expects list of strings"
            ))),
        },
        CliExtensionFlagType::Json => match value {
            Value::String(s) => serde_json::from_str::<Value>(s).map_err(|err| {
                ApplicationError::bad_request(format!(
                    "flag `--{name}` expects valid JSON: {err}"
                ))
            }),
            other => Ok(other.clone()),
        },
    }
}

async fn call_http_mcp_tool(
    spec: &Value,
    tool_name: &str,
    arguments: Value,
) -> Result<Value, ApplicationError> {
    let url = spec
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| ApplicationError::internal("HTTP MCP spec missing `url`"))?;
    let client = plugin_mcp_http_client();

    let mut req = client.post(url).json(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments,
        }
    }));
    if let Some(headers) = spec.get("headers").and_then(Value::as_object) {
        for (k, v) in headers {
            if let Some(val) = v.as_str() {
                req = req.header(k, val);
            }
        }
    }
    let resp = req
        .send()
        .await
        .map_err(|err| ApplicationError::internal(format!("MCP HTTP request failed: {err}")))?;
    let status = resp.status();
    let payload: Value = resp
        .json()
        .await
        .map_err(|err| ApplicationError::internal(format!("invalid MCP HTTP JSON: {err}")))?;
    if !status.is_success() {
        return Err(ApplicationError::internal(format!(
            "MCP HTTP returned status {status}: {payload}"
        )));
    }
    extract_mcp_rpc_result(payload, tool_name)
}

async fn call_stdio_mcp_tool(
    spec: &Value,
    tool_name: &str,
    arguments: Value,
) -> Result<Value, ApplicationError> {
    let command_str = spec
        .get("command")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| ApplicationError::internal("stdio MCP spec missing `command`"))?;

    let mut cmd = Command::new(command_str);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    if let Some(args) = spec.get("args").and_then(Value::as_array) {
        for arg in args.iter().filter_map(Value::as_str) {
            cmd.arg(arg);
        }
    }
    if let Some(env_map) = spec.get("env").and_then(Value::as_object) {
        for (k, v) in env_map {
            if let Some(val) = v.as_str() {
                cmd.env(k, val);
            }
        }
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd.spawn().map_err(|err| {
        ApplicationError::internal(format!(
            "failed to spawn plugin MCP process `{command_str}`: {err}"
        ))
    })?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| ApplicationError::internal("plugin MCP stdin unavailable"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ApplicationError::internal("plugin MCP stdout unavailable"))?;
    let mut reader = BufReader::new(stdout).lines();

    let call_fut = async {
        let init = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "dimo-host-cli", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        write_json_line(&mut stdin, &init).await?;
        let _init_resp = read_json_rpc_response(&mut reader, 1).await?;

        let initialized = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        });
        write_json_line(&mut stdin, &initialized).await?;

        let call = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments,
            }
        });
        write_json_line(&mut stdin, &call).await?;
        let call_resp = read_json_rpc_response(&mut reader, 2).await?;
        extract_mcp_rpc_result(call_resp, tool_name)
    };

    let outcome = tokio::time::timeout(MCP_STDIO_CALL_TIMEOUT, call_fut)
        .await
        .map_err(|_| {
            ApplicationError::internal(format!(
                "plugin MCP tool `{tool_name}` timed out after {}s",
                MCP_STDIO_CALL_TIMEOUT.as_secs()
            ))
        })?;
    let _ = child.kill().await;
    let _ = child.wait().await;
    outcome
}

async fn write_json_line(
    stdin: &mut tokio::process::ChildStdin,
    payload: &Value,
) -> Result<(), ApplicationError> {
    let mut line = serde_json::to_string(payload)
        .map_err(|err| ApplicationError::internal(format!("JSON encode error: {err}")))?;
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|err| ApplicationError::internal(format!("MCP stdin write failed: {err}")))?;
    stdin
        .flush()
        .await
        .map_err(|err| ApplicationError::internal(format!("MCP stdin flush failed: {err}")))?;
    Ok(())
}

async fn read_json_rpc_response(
    lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    expected_id: i64,
) -> Result<Value, ApplicationError> {
    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|err| ApplicationError::internal(format!("MCP stdout read failed: {err}")))?
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if parsed.get("id").and_then(Value::as_i64) == Some(expected_id) {
            return Ok(parsed);
        }
    }
    Err(ApplicationError::internal(
        "plugin MCP process closed stdout before answering JSON-RPC request",
    ))
}

fn extract_mcp_rpc_result(payload: Value, tool_name: &str) -> Result<Value, ApplicationError> {
    if let Some(error) = payload.get("error") {
        let msg = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("plugin MCP error");
        return Err(ApplicationError::internal(format!(
            "MCP tool `{tool_name}` failed: {msg}"
        )));
    }
    let result = payload.get("result").cloned().unwrap_or(payload);
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        let err_text = result
            .get("content")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find_map(|item| item.get("text").and_then(Value::as_str))
            })
            .unwrap_or("plugin MCP tool returned error");
        return Err(ApplicationError::bad_request(err_text.to_owned()));
    }
    Ok(result)
}

fn redact_json_value(value: Value) -> Value {
    match value {
        Value::String(s) => Value::String(SecretScanner::redact_text(&s, &[])),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_json_value).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, redact_json_value(v)))
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use plugins::{CliExtensionBinding, CliExtensionCommandSpec, CliExtensionFlagSpec};
    use serde_json::json;

    use super::{map_cli_arguments, map_resolve_error, redact_json_value};

    fn sample_command() -> CliExtensionCommandSpec {
        CliExtensionCommandSpec {
            name: "snapshot".to_string(),
            summary: "Capture snapshot".to_string(),
            binding: CliExtensionBinding::Mcp {
                tool: "sample_snapshot".to_string(),
            },
            positionals: Vec::new(),
            flags: vec![
                CliExtensionFlagSpec {
                    name: "window".to_string(),
                    param: Some("target_id".to_string()),
                    flag_type: plugins::CliExtensionFlagType::String,
                    required: true,
                    repeatable: false,
                    allowed_values: Vec::new(),
                    description: None,
                },
                CliExtensionFlagSpec {
                    name: "max-chars".to_string(),
                    param: Some("max_chars".to_string()),
                    flag_type: plugins::CliExtensionFlagType::U64,
                    required: false,
                    repeatable: false,
                    allowed_values: Vec::new(),
                    description: None,
                },
                CliExtensionFlagSpec {
                    name: "verbose".to_string(),
                    param: None,
                    flag_type: plugins::CliExtensionFlagType::Bool,
                    required: false,
                    repeatable: false,
                    allowed_values: Vec::new(),
                    description: None,
                },
            ],
            examples: Vec::new(),
            timeout_seconds: None,
        }
    }

    #[test]
    fn map_cli_arguments_coerces_types_and_renames_params() {
        let mapped = map_cli_arguments(
            &sample_command(),
            &json!({
                "window": "win-42",
                "max-chars": "12000",
                "verbose": "true"
            }),
        )
        .expect("valid arguments should map");
        assert_eq!(
            mapped,
            json!({
                "target_id": "win-42",
                "max_chars": 12000,
                "verbose": true
            })
        );
    }

    #[test]
    fn map_cli_arguments_rejects_missing_required_and_bad_types() {
        let missing = map_cli_arguments(&sample_command(), &json!({}));
        assert!(missing.is_err());

        let bad_int = map_cli_arguments(
            &sample_command(),
            &json!({ "window": "w1", "max-chars": "not-a-number" }),
        );
        assert!(bad_int.is_err());
    }

    #[test]
    fn conflict_error_includes_canonical_addresses_and_pin_hint() {
        let err = map_resolve_error(plugins::CliExtensionResolveError::Conflict {
            namespace: "tools".to_string(),
            candidates: vec![
                "acme/tools-a".to_string(),
                "beta/tools-b".to_string(),
            ],
        });
        let msg = err.to_string();
        assert!(msg.contains("cli_namespace_conflict"));
        assert!(msg.contains("dimo x acme/tools-a"));
        assert!(msg.contains("dimo plugin cli-alias set tools acme/tools-a"));
    }

    #[test]
    fn redact_json_value_masks_nested_secrets() {
        let token = format!("ghp_{}", "A".repeat(36));
        let input = json!({
            "nested": {
                "token": token,
                "items": ["ok", format!("sk-{}", "B".repeat(48))]
            }
        });
        let redacted = redact_json_value(input);
        let serialized = redacted.to_string();
        assert!(!serialized.contains(&"A".repeat(36)));
        assert!(!serialized.contains(&"B".repeat(48)));
    }
}
