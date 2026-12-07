//! Canonical MCP server spec normalization and bidirectional converters for
//! each agent's native configuration schema.

use serde_json::{Map, Value};

use super::{
    error::{McpError, bad},
    types::{normalize_mcp_type, obj_as_string_map},
};

// ---------------------------------------------------------------------------
// Canonical spec + per-format converters
// ---------------------------------------------------------------------------

pub(super) fn canonicalize_spec(spec: &Value, source: &str) -> Result<Value, McpError> {
    let obj = spec
        .as_object()
        .ok_or_else(|| bad(format!("{source}: MCP spec must be a JSON object")))?;

    let raw_type = obj
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default()
        .to_string();

    let resolved_type: &'static str = if raw_type.is_empty() {
        if obj.get("command").is_some() {
            "stdio"
        } else if obj.get("url").is_some() {
            "http"
        } else {
            return Err(bad(format!(
                "{source}: MCP spec missing 'type'; provide one of stdio, http, sse"
            )));
        }
    } else {
        match normalize_mcp_type(&raw_type) {
            Some(value) => value,
            None => {
                return Err(bad(format!(
                    "{source}: unsupported MCP server type '{raw_type}'; supported: stdio, http (aliases: streamable-http), sse"
                )));
            }
        }
    };

    let mut normalized = Map::new();

    match resolved_type {
        "stdio" => {
            let command = obj
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    bad(format!(
                        "{source}: stdio MCP spec requires a non-empty command"
                    ))
                })?;

            normalized.insert("type".to_string(), Value::String("stdio".to_string()));
            normalized.insert("command".to_string(), Value::String(command.to_string()));

            if let Some(args) = obj.get("args").and_then(Value::as_array) {
                let values = args
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(|value| Value::String(value.to_string()))
                    .collect::<Vec<_>>();
                if !values.is_empty() {
                    normalized.insert("args".to_string(), Value::Array(values));
                }
            }

            if let Some(env) = obj_as_string_map(obj.get("env")) {
                normalized.insert("env".to_string(), Value::Object(env));
            }

            if let Some(cwd) = obj
                .get("cwd")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                normalized.insert("cwd".to_string(), Value::String(cwd.to_string()));
            }
        }
        "http" | "sse" => {
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    bad(format!(
                        "{source}: remote MCP spec requires a non-empty url"
                    ))
                })?;

            normalized.insert("type".to_string(), Value::String(resolved_type.to_string()));
            normalized.insert("url".to_string(), Value::String(url.to_string()));

            if let Some(headers) = obj_as_string_map(obj.get("headers")) {
                normalized.insert("headers".to_string(), Value::Object(headers));
            }
        }
        "local" | "remote" => {
            return canonicalize_opencode_spec(spec, source);
        }
        _ => unreachable!("normalize_mcp_type returns one of stdio/http/sse/local/remote"),
    }

    for (key, value) in obj {
        if normalized.contains_key(key) {
            continue;
        }
        if matches!(
            key.as_str(),
            "type"
                | "command"
                | "args"
                | "env"
                | "cwd"
                | "url"
                | "headers"
                | "tools"
                | "name"
                | "transport"
                | "managedRuntime"
        ) {
            continue;
        }
        if !value.is_null() {
            normalized.insert(key.clone(), value.clone());
        }
    }

    Ok(Value::Object(normalized))
}

pub(super) fn canonicalize_opencode_spec(spec: &Value, source: &str) -> Result<Value, McpError> {
    let obj = spec
        .as_object()
        .ok_or_else(|| bad(format!("{source}: OpenCode MCP spec must be a JSON object")))?;

    let typ = obj
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("local");

    match typ {
        "local" => {
            let mut converted = Map::new();
            converted.insert("type".to_string(), Value::String("stdio".to_string()));

            if let Some(command) = obj.get("command") {
                if let Some(arr) = command.as_array() {
                    let first = arr
                        .first()
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .ok_or_else(|| {
                            bad(format!(
                                "{source}: local MCP command array must include executable"
                            ))
                        })?;
                    converted.insert("command".to_string(), Value::String(first.to_string()));

                    if arr.len() > 1 {
                        let args = arr[1..]
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|item| !item.is_empty())
                            .map(|item| Value::String(item.to_string()))
                            .collect::<Vec<_>>();
                        if !args.is_empty() {
                            converted.insert("args".to_string(), Value::Array(args));
                        }
                    }
                } else if let Some(raw) = command.as_str() {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Err(bad(format!(
                            "{source}: local MCP command must be non-empty"
                        )));
                    }
                    converted.insert("command".to_string(), Value::String(trimmed.to_string()));
                }
            }

            if let Some(env) = obj_as_string_map(obj.get("environment")) {
                converted.insert("env".to_string(), Value::Object(env));
            }

            canonicalize_spec(&Value::Object(converted), source)
        }
        "remote" => {
            let mut converted = Map::new();
            let remote_type = obj
                .get("transport")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| *value == "sse")
                .map(|_| "sse")
                .unwrap_or("http");
            converted.insert("type".to_string(), Value::String(remote_type.to_string()));

            if let Some(url) = obj
                .get("url")
                .or_else(|| obj.get("deploymentUrl"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                converted.insert("url".to_string(), Value::String(url.to_string()));
            }

            if let Some(headers) = obj_as_string_map(obj.get("headers")) {
                converted.insert("headers".to_string(), Value::Object(headers));
            }

            canonicalize_spec(&Value::Object(converted), source)
        }
        _ => canonicalize_spec(spec, source),
    }
}

pub(super) fn canonical_to_opencode_spec(spec: &Value) -> Result<Value, McpError> {
    let canonical = canonicalize_spec(spec, "OpenCode conversion")?;
    let obj = canonical
        .as_object()
        .ok_or_else(|| bad("OpenCode conversion: canonical spec must be an object"))?;
    let typ = obj.get("type").and_then(Value::as_str).unwrap_or("stdio");

    let mut out = Map::new();
    match typ {
        "stdio" => {
            let cmd = obj
                .get("command")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("OpenCode conversion: stdio MCP spec missing command"))?;
            out.insert("type".to_string(), Value::String("local".to_string()));

            let mut command = vec![Value::String(cmd.to_string())];
            if let Some(args) = obj.get("args").and_then(Value::as_array) {
                for arg in args {
                    if let Some(raw) = arg.as_str() {
                        let trimmed = raw.trim();
                        if !trimmed.is_empty() {
                            command.push(Value::String(trimmed.to_string()));
                        }
                    }
                }
            }
            out.insert("command".to_string(), Value::Array(command));

            if let Some(env) = obj_as_string_map(obj.get("env")) {
                out.insert("environment".to_string(), Value::Object(env));
            }
        }
        "http" | "sse" => {
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("OpenCode conversion: remote MCP spec missing url"))?;
            out.insert("type".to_string(), Value::String("remote".to_string()));
            out.insert("url".to_string(), Value::String(url.to_string()));
            if typ == "sse" {
                out.insert("transport".to_string(), Value::String("sse".to_string()));
            }
            if let Some(headers) = obj_as_string_map(obj.get("headers")) {
                out.insert("headers".to_string(), Value::Object(headers));
            }
        }
        _ => {
            return Err(bad(format!(
                "OpenCode conversion: unsupported MCP type '{typ}'"
            )));
        }
    }

    out.insert("enabled".to_string(), Value::Bool(true));
    Ok(Value::Object(out))
}

pub(super) fn json_to_toml_value(value: &Value) -> Option<toml::Value> {
    match value {
        Value::Null => None,
        Value::Bool(v) => Some(toml::Value::Boolean(*v)),
        Value::Number(v) => {
            if let Some(i) = v.as_i64() {
                Some(toml::Value::Integer(i))
            } else {
                v.as_f64().map(toml::Value::Float)
            }
        }
        Value::String(v) => Some(toml::Value::String(v.clone())),
        Value::Array(values) => {
            let mut converted = Vec::with_capacity(values.len());
            for item in values {
                converted.push(json_to_toml_value(item)?);
            }
            Some(toml::Value::Array(converted))
        }
        Value::Object(map) => {
            let mut table = toml::map::Map::new();
            for (key, val) in map {
                let Some(next) = json_to_toml_value(val) else {
                    continue;
                };
                table.insert(key.clone(), next);
            }
            Some(toml::Value::Table(table))
        }
    }
}

pub(super) fn toml_to_json_value(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(v) => Value::String(v.clone()),
        toml::Value::Integer(v) => Value::Number((*v).into()),
        toml::Value::Float(v) => serde_json::Number::from_f64(*v)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        toml::Value::Boolean(v) => Value::Bool(*v),
        toml::Value::Datetime(v) => Value::String(v.to_string()),
        toml::Value::Array(values) => Value::Array(values.iter().map(toml_to_json_value).collect()),
        toml::Value::Table(table) => {
            let mut out = Map::new();
            for (key, item) in table {
                out.insert(key.to_string(), toml_to_json_value(item));
            }
            Value::Object(out)
        }
    }
}

pub(super) fn codex_entry_to_canonical(id: &str, value: &toml::Value) -> Result<Value, McpError> {
    let table = value
        .as_table()
        .ok_or_else(|| bad(format!("Codex MCP entry '{id}' must be a table")))?;

    let has_command = table.get("command").is_some();
    let has_url = table.get("url").is_some();
    if has_command == has_url {
        return Err(bad(format!(
            "Codex MCP entry '{id}' must contain exactly one of command or url"
        )));
    }
    let raw_type = table
        .get("type")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(if has_url { "http" } else { "stdio" })
        .to_string();
    let canonical_type = normalize_mcp_type(&raw_type).ok_or_else(|| {
        bad(format!(
            "Codex MCP entry '{id}' has unsupported type '{raw_type}'"
        ))
    })?;

    let mut spec = Map::new();
    spec.insert(
        "type".to_string(),
        Value::String(canonical_type.to_string()),
    );

    match canonical_type {
        "stdio" => {
            if let Some(command) = table
                .get("command")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                spec.insert("command".to_string(), Value::String(command.to_string()));
            }
            if let Some(args) = table.get("args").and_then(toml::Value::as_array) {
                let values = args
                    .iter()
                    .filter_map(toml::Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(|value| Value::String(value.to_string()))
                    .collect::<Vec<_>>();
                if !values.is_empty() {
                    spec.insert("args".to_string(), Value::Array(values));
                }
            }
            if let Some(env) = table.get("env").and_then(toml::Value::as_table) {
                let mut env_map = Map::new();
                for (key, value) in env {
                    let Some(text) = value.as_str() else { continue };
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    env_map.insert(key.to_string(), Value::String(trimmed.to_string()));
                }
                if !env_map.is_empty() {
                    spec.insert("env".to_string(), Value::Object(env_map));
                }
            }
            if let Some(cwd) = table
                .get("cwd")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                spec.insert("cwd".to_string(), Value::String(cwd.to_string()));
            }
        }
        "http" | "sse" => {
            if let Some(url) = table
                .get("url")
                .and_then(toml::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                spec.insert("url".to_string(), Value::String(url.to_string()));
            }
            let headers_table = table
                .get("http_headers")
                .and_then(toml::Value::as_table)
                .or_else(|| table.get("headers").and_then(toml::Value::as_table));
            if let Some(headers) = headers_table {
                let mut mapped = Map::new();
                for (key, value) in headers {
                    let Some(text) = value.as_str() else { continue };
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    mapped.insert(key.to_string(), Value::String(trimmed.to_string()));
                }
                if !mapped.is_empty() {
                    spec.insert("headers".to_string(), Value::Object(mapped));
                }
            }
        }
        _ => {
            return Err(bad(format!(
                "Codex MCP entry '{id}' has unsupported type '{raw_type}'"
            )));
        }
    }

    for (key, value) in table {
        if matches!(
            key.as_str(),
            "type" | "command" | "args" | "env" | "cwd" | "url" | "headers" | "http_headers"
        ) {
            continue;
        }
        spec.insert(key.to_string(), toml_to_json_value(value));
    }

    canonicalize_spec(&Value::Object(spec), "Codex config")
}

pub(super) fn canonical_to_codex_entry(spec: &Value) -> Result<toml::Value, McpError> {
    let canonical = canonicalize_spec(spec, "Codex conversion")?;
    let obj = canonical
        .as_object()
        .ok_or_else(|| bad("Codex conversion: canonical spec must be an object"))?;
    let typ = obj.get("type").and_then(Value::as_str).unwrap_or("stdio");
    if typ == "sse" {
        return Err(bad(
            "Codex conversion: SSE is unsupported; use streamable HTTP instead",
        ));
    }

    let mut table = toml::map::Map::new();
    match typ {
        "stdio" => {
            let command = obj
                .get("command")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("Codex conversion: stdio MCP spec missing command"))?;
            if command.contains("dimo-mcp") && !command.contains("dimo-workflow-mcp") {
                table.insert(
                    "env_vars".to_string(),
                    toml::Value::Array(vec![toml::Value::String(
                        "DIMO_CONVERSATION_ID".to_string(),
                    )]),
                );
            }
            table.insert(
                "command".to_string(),
                toml::Value::String(command.to_string()),
            );

            if let Some(args) = obj.get("args").and_then(Value::as_array) {
                let values = args
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(|value| toml::Value::String(value.to_string()))
                    .collect::<Vec<_>>();
                if !values.is_empty() {
                    table.insert("args".to_string(), toml::Value::Array(values));
                }
            }
            if let Some(env) = obj.get("env").and_then(Value::as_object) {
                let mut env_table = toml::map::Map::new();
                for (key, value) in env {
                    let Some(text) = value.as_str() else { continue };
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    env_table.insert(key.to_string(), toml::Value::String(trimmed.to_string()));
                }
                if !env_table.is_empty() {
                    table.insert("env".to_string(), toml::Value::Table(env_table));
                }
            }
            if let Some(cwd) = obj.get("cwd").and_then(Value::as_str) {
                table.insert("cwd".to_string(), toml::Value::String(cwd.to_string()));
            }
        }
        "http" | "sse" => {
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("Codex conversion: remote MCP spec missing url"))?;
            table.insert("url".to_string(), toml::Value::String(url.to_string()));

            if let Some(headers) = obj.get("headers").and_then(Value::as_object) {
                let mut headers_table = toml::map::Map::new();
                for (key, value) in headers {
                    let Some(text) = value.as_str() else { continue };
                    let trimmed = text.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    headers_table.insert(key.to_string(), toml::Value::String(trimmed.to_string()));
                }
                if !headers_table.is_empty() {
                    table.insert(
                        "http_headers".to_string(),
                        toml::Value::Table(headers_table),
                    );
                }
            }
        }
        _ => {
            return Err(bad(format!(
                "Codex conversion: unsupported MCP type '{typ}'"
            )));
        }
    }

    // Codex strict config rejects foreign or incorrectly typed fields. Only
    // pass through the two transport-independent RawMcpServerConfig booleans.
    for (key, value) in obj {
        if matches!(key.as_str(), "enabled" | "required")
            && value.is_boolean()
            && let Some(converted) = json_to_toml_value(value)
        {
            table.insert(key.to_string(), converted);
        }
    }

    Ok(toml::Value::Table(table))
}

pub(super) fn hermes_entry_to_canonical(
    entry: &serde_yaml::Value,
    id: &str,
) -> Result<Value, McpError> {
    let source = format!("Hermes mcp_servers '{id}'");
    let mut json = serde_json::to_value(entry)
        .map_err(|e| bad(format!("{source}: cannot read entry: {e}")))?;
    let obj = json
        .as_object_mut()
        .ok_or_else(|| bad(format!("{source}: entry must be a mapping")))?;
    if obj
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .is_empty()
        && obj.get("url").is_some()
    {
        let is_sse = obj
            .get("transport")
            .and_then(Value::as_str)
            .map(|t| t.eq_ignore_ascii_case("sse"))
            .unwrap_or(false);
        obj.insert(
            "type".to_string(),
            Value::String(if is_sse { "sse" } else { "http" }.to_string()),
        );
    }
    obj.remove("transport");
    canonicalize_spec(&json, &source)
}

pub(super) fn canonical_to_hermes_entry(spec: &Value) -> Result<serde_yaml::Value, McpError> {
    let canonical = canonicalize_spec(spec, "Hermes conversion")?;
    let obj = canonical
        .as_object()
        .ok_or_else(|| bad("Hermes conversion: canonical spec must be an object"))?;
    let typ = obj.get("type").and_then(Value::as_str).unwrap_or("stdio");

    let mut out = Map::new();
    match typ {
        "stdio" => {
            for key in ["command", "args", "env"] {
                if let Some(value) = obj.get(key) {
                    out.insert(key.to_string(), value.clone());
                }
            }
        }
        "http" | "sse" => {
            if let Some(url) = obj.get("url") {
                out.insert("url".to_string(), url.clone());
            }
            if typ == "sse" {
                out.insert("transport".to_string(), Value::String("sse".to_string()));
            }
            if let Some(headers) = obj.get("headers") {
                out.insert("headers".to_string(), headers.clone());
            }
        }
        other => {
            return Err(bad(format!(
                "Hermes conversion: unsupported MCP type '{other}'"
            )));
        }
    }

    for (key, value) in obj {
        if matches!(
            key.as_str(),
            "type" | "command" | "args" | "env" | "cwd" | "url" | "headers" | "transport"
        ) {
            continue;
        }
        if !value.is_null() {
            out.insert(key.clone(), value.clone());
        }
    }

    serde_yaml::to_value(Value::Object(out))
        .map_err(|e| bad(format!("Hermes conversion: serialize entry failed: {e}")))
}

pub(super) fn kimi_code_entry_to_canonical(spec: &Value, id: &str) -> Result<Value, McpError> {
    let Some(obj) = spec.as_object() else {
        return canonicalize_spec(spec, "Kimi Code config");
    };
    let mut obj = obj.clone();
    obj.remove("type");
    if obj.contains_key("transport") {
        let canonical_type = match obj.get("transport").and_then(Value::as_str) {
            Some("stdio") => "stdio",
            Some("http") => "http",
            Some("sse") => "sse",
            other => {
                return Err(bad(format!(
                    "Kimi Code config '{id}': unsupported transport '{}'",
                    other.unwrap_or("<non-string>")
                )));
            }
        };
        obj.insert(
            "type".to_string(),
            Value::String(canonical_type.to_string()),
        );
    }
    obj.remove("transport");
    canonicalize_spec(&Value::Object(obj), &format!("Kimi Code config '{id}'"))
}

pub(super) fn canonical_to_kimi_code_entry(spec: &Value) -> Result<Value, McpError> {
    let canonical = canonicalize_spec(spec, "Kimi Code write")?;
    let obj = canonical
        .as_object()
        .ok_or_else(|| bad("Kimi Code write: canonical spec must be an object"))?;
    let transport = match obj.get("type").and_then(Value::as_str) {
        Some("http") => Some("http"),
        Some("sse") => Some("sse"),
        _ => None,
    };
    let mut out = Map::new();
    for (key, value) in obj {
        let keep = match key.as_str() {
            "type" | "command" | "args" | "env" | "cwd" | "url" | "headers" => true,
            "enabled" => value.is_boolean(),
            _ => false,
        };
        if keep {
            out.insert(key.clone(), value.clone());
        }
    }
    if let Some(transport) = transport {
        out.insert(
            "transport".to_string(),
            Value::String(transport.to_string()),
        );
    }
    Ok(Value::Object(out))
}

pub(super) fn canonical_to_grok_entry(spec: &Value) -> Result<toml::Value, McpError> {
    let canonical = canonicalize_spec(spec, "Grok conversion")?;
    let obj = canonical
        .as_object()
        .ok_or_else(|| bad("Grok conversion: canonical spec must be an object"))?;
    let typ = obj.get("type").and_then(Value::as_str).unwrap_or("stdio");
    let mut table = toml::map::Map::new();

    match typ {
        "stdio" => {
            let command = obj
                .get("command")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("Grok conversion: stdio MCP spec missing command"))?;
            table.insert(
                "command".to_string(),
                toml::Value::String(command.to_string()),
            );
            if let Some(args) = obj.get("args").and_then(Value::as_array) {
                let values = args
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(|value| toml::Value::String(value.to_string()))
                    .collect::<Vec<_>>();
                if !values.is_empty() {
                    table.insert("args".to_string(), toml::Value::Array(values));
                }
            }
            if let Some(env) = obj_as_string_map(obj.get("env")) {
                let values = env
                    .into_iter()
                    .map(|(key, value)| {
                        let value = value.as_str().unwrap_or_default().to_string();
                        (key, toml::Value::String(value))
                    })
                    .collect();
                table.insert("env".to_string(), toml::Value::Table(values));
            }
            if let Some(cwd) = obj.get("cwd").and_then(Value::as_str) {
                table.insert("cwd".to_string(), toml::Value::String(cwd.to_string()));
            }
        }
        "http" | "sse" => {
            table.insert(
                "type".to_string(),
                toml::Value::String(if typ == "sse" { "sse" } else { "http" }.to_string()),
            );
            let url = obj
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("Grok conversion: remote MCP spec missing url"))?;
            table.insert("url".to_string(), toml::Value::String(url.to_string()));
            if let Some(headers) = obj_as_string_map(obj.get("headers")) {
                let values = headers
                    .into_iter()
                    .map(|(key, value)| {
                        let value = value.as_str().unwrap_or_default().to_string();
                        (key, toml::Value::String(value))
                    })
                    .collect();
                table.insert("headers".to_string(), toml::Value::Table(values));
            }
        }
        other => {
            return Err(bad(format!(
                "Grok conversion: unsupported MCP type '{other}'"
            )));
        }
    }

    for (key, value) in obj {
        if matches!(
            key.as_str(),
            "type"
                | "command"
                | "args"
                | "env"
                | "cwd"
                | "url"
                | "headers"
                | "tools"
                | "name"
                | "transport"
                | "managedRuntime"
        ) {
            continue;
        }
        if let Some(value) = json_to_toml_value(value) {
            table.insert(key.clone(), value);
        }
    }
    Ok(toml::Value::Table(table))
}

pub(super) fn grok_entry_to_canonical(id: &str, value: &toml::Value) -> Result<Value, McpError> {
    let table = value
        .as_table()
        .ok_or_else(|| bad(format!("Grok MCP entry '{id}' must be a table")))?;
    let explicit_type = table
        .get("type")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let has_url = table
        .get("url")
        .and_then(toml::Value::as_str)
        .is_some_and(|value| !value.trim().is_empty());
    let is_remote = matches!(explicit_type, Some("http") | Some("sse"))
        || (has_url && explicit_type != Some("stdio"));
    let mut spec = Map::new();

    if is_remote {
        let typ = if explicit_type == Some("sse") {
            "sse"
        } else {
            "http"
        };
        spec.insert("type".to_string(), Value::String(typ.to_string()));
        if let Some(url) = table.get("url").and_then(toml::Value::as_str) {
            spec.insert("url".to_string(), Value::String(url.trim().to_string()));
        }
        if let Some(headers) = table.get("headers").and_then(toml::Value::as_table) {
            let headers = headers
                .iter()
                .filter_map(|(key, value)| {
                    value
                        .as_str()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(|value| (key.clone(), Value::String(value.to_string())))
                })
                .collect();
            spec.insert("headers".to_string(), Value::Object(headers));
        }
    } else {
        spec.insert("type".to_string(), Value::String("stdio".to_string()));
        if let Some(command) = table.get("command").and_then(toml::Value::as_str) {
            spec.insert(
                "command".to_string(),
                Value::String(command.trim().to_string()),
            );
        }
        if let Some(args) = table.get("args").and_then(toml::Value::as_array) {
            let args = args
                .iter()
                .filter_map(toml::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| Value::String(value.to_string()))
                .collect();
            spec.insert("args".to_string(), Value::Array(args));
        }
        if let Some(env) = table.get("env").and_then(toml::Value::as_table) {
            let env = env
                .iter()
                .filter_map(|(key, value)| {
                    value
                        .as_str()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(|value| (key.clone(), Value::String(value.to_string())))
                })
                .collect();
            spec.insert("env".to_string(), Value::Object(env));
        }
        if let Some(cwd) = table.get("cwd").and_then(toml::Value::as_str) {
            spec.insert("cwd".to_string(), Value::String(cwd.trim().to_string()));
        }
    }
    for (key, value) in table {
        if !matches!(
            key.as_str(),
            "type"
                | "command"
                | "args"
                | "env"
                | "cwd"
                | "url"
                | "headers"
                | "tools"
                | "name"
                | "transport"
                | "managedRuntime"
        ) {
            spec.insert(key.clone(), toml_to_json_value(value));
        }
    }
    canonicalize_spec(&Value::Object(spec), "Grok config")
}

pub(super) fn canonical_to_cursor_entry(spec: &Value) -> Result<Value, McpError> {
    let canonical = canonicalize_spec(spec, "Cursor write")?;
    let obj = canonical
        .as_object()
        .ok_or_else(|| bad("Cursor write: canonical spec must be an object"))?;
    let out = obj
        .iter()
        .filter(|(key, _)| {
            matches!(
                key.as_str(),
                "command" | "args" | "env" | "cwd" | "url" | "headers"
            )
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Ok(Value::Object(out))
}

pub(super) fn canonical_to_cline_entry(spec: &Value) -> Result<Value, McpError> {
    let mut canonical = canonicalize_spec(spec, "Cline write")?;
    if canonical.get("type").and_then(Value::as_str) == Some("http") {
        canonical["type"] = Value::String("streamableHttp".to_string());
    }
    Ok(canonical)
}

fn is_kiro_extension_field(key: &str, value: &Value, stdio: bool) -> bool {
    let is_string_array = |v: &Value| {
        v.as_array()
            .is_some_and(|items| items.iter().all(Value::is_string))
    };
    match key {
        "disabled" => value.is_boolean(),
        "autoApprove" | "disabledTools" => is_string_array(value),
        "timeout" => value.as_u64().is_some(),
        "oauth" => !stdio && value.is_object(),
        "oauthScopes" => !stdio && is_string_array(value),
        _ => false,
    }
}

pub(super) fn canonical_to_kiro_entry(spec: &Value) -> Result<Value, McpError> {
    let canonical = canonicalize_spec(spec, "Kiro write")?;
    let Some(obj) = canonical.as_object() else {
        return Ok(canonical);
    };
    let stdio = obj.get("type").and_then(Value::as_str) == Some("stdio");
    let mut out = Map::new();
    for (key, value) in obj {
        let base = if stdio {
            matches!(key.as_str(), "command" | "args" | "env")
        } else {
            matches!(key.as_str(), "url" | "headers")
        };
        if base || is_kiro_extension_field(key, value, stdio) {
            out.insert(key.clone(), value.clone());
        }
    }
    Ok(Value::Object(out))
}

pub(super) fn command_code_entry_to_canonical(spec: &Value, id: &str) -> Result<Value, McpError> {
    let source = format!("Command Code config '{id}'");
    let Some(obj) = spec.as_object() else {
        return canonicalize_spec(spec, &source);
    };
    let mut obj = obj.clone();
    let transport = obj.remove("transport");
    let alias = obj.remove("type");
    if let Some(declared) = transport.or(alias) {
        match declared.as_str() {
            Some(kind @ ("stdio" | "http")) => {
                obj.insert("type".to_string(), Value::String(kind.to_string()));
            }
            other => {
                return Err(bad(format!(
                    "{source}: unsupported transport '{}' (Command Code accepts only \"stdio\" or \"http\")",
                    other.unwrap_or("<non-string>")
                )));
            }
        }
    }
    if obj
        .get("enabled")
        .is_some_and(|enabled| !enabled.is_boolean())
    {
        return Err(bad(format!("{source}: `enabled` must be a boolean")));
    }
    obj.remove("cwd");
    canonicalize_spec(&Value::Object(obj), &source)
}

pub(super) fn canonical_to_command_code_entry(spec: &Value) -> Result<Value, McpError> {
    let canonical = canonicalize_spec(spec, "Command Code write")?;
    let obj = canonical
        .as_object()
        .ok_or_else(|| bad("Command Code write: canonical spec must be an object"))?;
    let transport = match obj.get("type").and_then(Value::as_str) {
        Some(kind @ ("stdio" | "http")) => kind,
        other => {
            return Err(bad(format!(
                "Command Code write: unsupported MCP type '{}'; Command Code accepts only stdio and http",
                other.unwrap_or("<missing>")
            )));
        }
    };
    let stdio = transport == "stdio";
    let mut out = Map::new();
    out.insert(
        "transport".to_string(),
        Value::String(transport.to_string()),
    );
    for (key, value) in obj {
        let keep = match key.as_str() {
            "command" | "args" | "env" => stdio,
            "url" | "headers" => !stdio,
            "enabled" => value.is_boolean(),
            "oauth" => !stdio && value.is_object(),
            _ => false,
        };
        if keep {
            out.insert(key.clone(), value.clone());
        }
    }
    Ok(Value::Object(out))
}

pub(super) fn muse_entry_to_canonical(spec: &Value, id: &str) -> Result<Value, McpError> {
    let source = format!("Muse Code config '{id}'");
    let obj = spec
        .as_object()
        .ok_or_else(|| bad(format!("{source} must be a JSON object")))?;
    let mut normalized = obj.clone();
    if !normalized.contains_key("type")
        && let Some(transport) = obj.get("transport").and_then(Value::as_str)
    {
        let mapped = match transport {
            "stdio" => "stdio",
            "streamableHttp" | "streamable_http" | "http" => "http",
            other => other,
        };
        normalized.insert("type".to_string(), Value::String(mapped.to_string()));
    }
    normalized.remove("transport");
    canonicalize_spec(&Value::Object(normalized), &source)
}

pub(super) fn canonical_to_muse_entry(spec: &Value) -> Result<Value, McpError> {
    let obj = spec
        .as_object()
        .ok_or_else(|| bad("Muse Code MCP write: spec must be a JSON object"))?;
    let kind = match obj.get("type").and_then(Value::as_str) {
        Some(kind @ ("stdio" | "http")) => kind,
        other => {
            return Err(bad(format!(
                "Muse Code write: unsupported MCP type '{}'; Muse Code accepts only stdio and http",
                other.unwrap_or("<missing>")
            )));
        }
    };
    let stdio = kind == "stdio";
    let mut out = Map::new();
    out.insert(
        "transport".to_string(),
        Value::String(if stdio { "stdio" } else { "streamableHttp" }.to_string()),
    );
    for (key, value) in obj {
        let keep = match key.as_str() {
            "command" | "args" | "env" | "cwd" => stdio,
            "url" | "headers" => !stdio,
            "enabled" | "disabled" => value.is_boolean(),
            _ => false,
        };
        if keep {
            out.insert(key.clone(), value.clone());
        }
    }
    Ok(Value::Object(out))
}
