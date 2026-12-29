//! Standardized CLI response envelopes, `--pretty` formatting, deterministic
//! exit codes, and `SecretScanner` output redaction.

use std::io::IsTerminal;

use serde_json::{Value, json};
use utils::secret_scanner::SecretScanner;

/// Deterministic stderr/message marker emitted when both local IPC and
/// loopback HTTP are blocked or unreachable (exit code 10).
pub const SANDBOX_TRANSPORT_BLOCKED_MARKER: &str = "DIMO_SANDBOX_TRANSPORT_BLOCKED";

/// Deterministic exit codes per `docs/specs/cli-first-agent-tooling.md §5.1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCode {
    Success = 0,
    RuntimeError = 1,
    InvalidArgs = 2,
    Forbidden = 3,
    NotFound = 4,
    Conflict = 5,
    TransportBlocked = 10,
}

impl ExitCode {
    pub fn as_i32(self) -> i32 {
        self as i32
    }
}

/// Output rendering mode selected by global flags (`--json`, `--pretty`) and TTY.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Json,
    Pretty,
}

impl OutputFormat {
    pub fn resolve(json_flag: bool, pretty_flag: bool) -> Self {
        if json_flag {
            Self::Json
        } else if pretty_flag || std::io::stdout().is_terminal() {
            Self::Pretty
        } else {
            Self::Json
        }
    }
}

/// Metadata included in every successful `--json` response envelope.
#[derive(Debug, Clone)]
pub struct ResponseMeta {
    pub operation_id: String,
    pub host_id: String,
    pub duration_ms: u64,
}

/// Structured CLI error mapped deterministically to exit codes and JSON envelopes.
#[derive(Debug, Clone)]
pub struct CliError {
    pub exit_code: ExitCode,
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub hint: Option<String>,
    pub violations: Vec<Value>,
    pub sandbox_blocked: bool,
}

impl CliError {
    pub fn invalid_args(message: impl Into<String>) -> Self {
        Self {
            exit_code: ExitCode::InvalidArgs,
            code: "invalid_args".to_string(),
            message: message.into(),
            retryable: false,
            hint: Some("Run with `--help` to inspect required flags and arguments.".to_string()),
            violations: Vec::new(),
            sandbox_blocked: false,
        }
    }

    pub fn invalid_args_with_hint(message: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            exit_code: ExitCode::InvalidArgs,
            code: "invalid_args".to_string(),
            message: message.into(),
            retryable: false,
            hint: Some(hint.into()),
            violations: Vec::new(),
            sandbox_blocked: false,
        }
    }

    pub fn not_found(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            exit_code: ExitCode::NotFound,
            code: code.into(),
            message: message.into(),
            retryable: false,
            hint: None,
            violations: Vec::new(),
            sandbox_blocked: false,
        }
    }

    pub fn conflict(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            exit_code: ExitCode::Conflict,
            code: code.into(),
            message: message.into(),
            retryable: true,
            hint: None,
            violations: Vec::new(),
            sandbox_blocked: false,
        }
    }

    pub fn runtime(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            exit_code: ExitCode::RuntimeError,
            code: code.into(),
            message: message.into(),
            retryable: false,
            hint: None,
            violations: Vec::new(),
            sandbox_blocked: false,
        }
    }

    pub fn transport_blocked(message: impl Into<String>, hint: impl Into<String>) -> Self {
        let raw = message.into();
        let message = if raw.contains(SANDBOX_TRANSPORT_BLOCKED_MARKER) {
            raw
        } else {
            format!("{SANDBOX_TRANSPORT_BLOCKED_MARKER}: {raw}")
        };
        Self {
            exit_code: ExitCode::TransportBlocked,
            code: "transport_blocked".to_string(),
            message,
            retryable: true,
            hint: Some(hint.into()),
            violations: Vec::new(),
            sandbox_blocked: true,
        }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn from_host_error(
        status: Option<u16>,
        code: impl Into<String>,
        message: impl Into<String>,
        violations: Vec<Value>,
    ) -> Self {
        let code = code.into();
        let message = message.into();
        let exit_code = classify_exit_code(status, &code);
        let retryable = matches!(exit_code, ExitCode::Conflict | ExitCode::TransportBlocked)
            || matches!(status, Some(408 | 429 | 502 | 503 | 504))
            || code.eq_ignore_ascii_case("host_starting")
            || code.eq_ignore_ascii_case("timeout");
        let hint = default_hint_for_exit(exit_code, &code);
        let sandbox_blocked = exit_code == ExitCode::TransportBlocked;
        Self {
            exit_code,
            code,
            message,
            retryable,
            hint,
            violations,
            sandbox_blocked,
        }
    }

    pub fn to_json_envelope(&self) -> Value {
        let mut error_obj = serde_json::Map::new();
        error_obj.insert("code".to_string(), json!(self.code));
        error_obj.insert("message".to_string(), json!(self.message));
        error_obj.insert("retryable".to_string(), json!(self.retryable));
        if let Some(hint) = &self.hint {
            error_obj.insert("hint".to_string(), json!(hint));
        } else {
            error_obj.insert("hint".to_string(), Value::Null);
        }
        error_obj.insert(
            "violations".to_string(),
            Value::Array(self.violations.clone()),
        );
        json!({
            "ok": false,
            "error": Value::Object(error_obj),
        })
    }
}

/// Map an HTTP status code and/or Host error code to a deterministic CLI exit code.
pub fn classify_exit_code(status: Option<u16>, code: &str) -> ExitCode {
    let lower = code.trim().to_ascii_lowercase();

    if lower.contains("sandbox")
        || lower.contains("transport_blocked")
        || lower == "host_transport_error"
        || lower == "host_unreachable"
    {
        return ExitCode::TransportBlocked;
    }

    if lower.contains("conflict")
        || lower.contains("optimistic_lock")
        || lower.contains("version_mismatch")
        || lower.contains("stale_revision")
        || lower.contains("already_exists")
        || lower.contains("duplicate")
    {
        return ExitCode::Conflict;
    }

    if lower.contains("not_found") || lower == "missing_resource" {
        return ExitCode::NotFound;
    }

    if lower.contains("unauthorized")
        || lower.contains("forbidden")
        || lower.contains("permission_denied")
        || lower.contains("scope_violation")
        || lower.contains("role_denied")
        || lower.contains("mandate")
        || lower.contains("bot_archived")
    {
        return ExitCode::Forbidden;
    }

    if lower.contains("invalid")
        || lower.contains("validation")
        || lower.contains("schema")
        || lower.contains("bad_request")
        || lower.contains("missing_argument")
    {
        return ExitCode::InvalidArgs;
    }

    match status {
        Some(400 | 422) => ExitCode::InvalidArgs,
        Some(401 | 403) => ExitCode::Forbidden,
        Some(404) => ExitCode::NotFound,
        Some(409 | 412) => ExitCode::Conflict,
        _ => ExitCode::RuntimeError,
    }
}

fn default_hint_for_exit(exit_code: ExitCode, code: &str) -> Option<String> {
    match exit_code {
        ExitCode::InvalidArgs => Some(
            "Check flag syntax or inspect `error.violations`; run with `--help` for usage."
                .to_string(),
        ),
        ExitCode::Forbidden => Some(
            "Caller lacks required scope or role for this command. Do not retry without elevated authorization."
                .to_string(),
        ),
        ExitCode::NotFound => {
            Some("Re-list resources to confirm the target ID exists on this Host.".to_string())
        }
        ExitCode::Conflict => {
            if code.contains("lock") || code.contains("version") {
                Some(
                    "Re-fetch the latest resource version (e.g. `dimo item list --json`) and retry with updated `--version`."
                        .to_string(),
                )
            } else {
                Some("Re-fetch the current state before retrying this mutation.".to_string())
            }
        }
        ExitCode::TransportBlocked => Some(
            "Ensure `dimo-server` is running or verify OS sandbox rules allow local IPC / loopback access."
                .to_string(),
        ),
        _ => None,
    }
}

/// Build the standard success JSON envelope.
pub fn build_success_envelope(data: Value, meta: &ResponseMeta) -> Value {
    json!({
        "ok": true,
        "data": data,
        "meta": {
            "operationId": meta.operation_id,
            "hostId": meta.host_id,
            "durationMs": meta.duration_ms,
        }
    })
}

/// Collect runtime bearer/session tokens so `SecretScanner` always strips them
/// from CLI output even if they do not match generic regex shapes.
pub fn runtime_known_secrets() -> Vec<String> {
    ["DIMO_SESSION_TOKEN", "DIMO_SERVER_TOKEN", "DIMO_TOKEN"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .map(|v| v.trim().to_string())
        .filter(|v| v.len() >= 6)
        .collect()
}

/// Redact any detected or known secrets in rendered CLI output.
pub fn redact_output(text: &str, extra_known_secrets: &[&str]) -> String {
    let runtime = runtime_known_secrets();
    let mut known: Vec<&str> = runtime.iter().map(String::as_str).collect();
    known.extend_from_slice(extra_known_secrets);
    SecretScanner::redact_text(text, &known)
}

/// Render a successful response according to `format`, with secret redaction applied.
pub fn format_success(
    data: Value,
    meta: &ResponseMeta,
    format: OutputFormat,
    extra_known_secrets: &[&str],
) -> String {
    let raw = match format {
        OutputFormat::Json => {
            let envelope = build_success_envelope(data, meta);
            serde_json::to_string(&envelope).unwrap_or_else(|_| "{\"ok\":true}".to_string())
        }
        OutputFormat::Pretty => render_pretty_value(&data, 0),
    };
    redact_output(&raw, extra_known_secrets)
}

/// Render an error response according to `format`, with secret redaction applied.
pub fn format_error(
    error: &CliError,
    format: OutputFormat,
    extra_known_secrets: &[&str],
) -> String {
    let raw = match format {
        OutputFormat::Json => {
            let envelope = error.to_json_envelope();
            serde_json::to_string(&envelope)
                .unwrap_or_else(|_| "{\"ok\":false,\"error\":{\"code\":\"internal\"}}".to_string())
        }
        OutputFormat::Pretty => {
            let mut lines = vec![format!("Error [{}]: {}", error.code, error.message)];
            if !error.violations.is_empty() {
                lines.push("Violations:".to_string());
                for v in &error.violations {
                    lines.push(format!("  - {}", compact_inline(v)));
                }
            }
            if let Some(hint) = &error.hint {
                lines.push(format!("Hint: {hint}"));
            }
            lines.join("\n")
        }
    };
    redact_output(&raw, extra_known_secrets)
}

fn render_pretty_value(value: &Value, indent: usize) -> String {
    let pad = " ".repeat(indent);
    match value {
        Value::Null => format!("{pad}(none)"),
        Value::Bool(b) => format!("{pad}{b}"),
        Value::Number(n) => format!("{pad}{n}"),
        Value::String(s) => format!("{pad}{s}"),
        Value::Array(items) => {
            if items.is_empty() {
                return format!("{pad}(empty)");
            }
            if indent == 0
                && items.iter().all(Value::is_object)
                && let Some(table) = try_render_table(items)
            {
                return table;
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if item.is_object() || item.is_array() {
                    out.push(format!("{pad}-"));
                    out.push(render_pretty_value(item, indent + 2));
                } else {
                    out.push(format!("{pad}- {}", compact_inline(item)));
                }
            }
            out.join("\n")
        }
        Value::Object(map) => {
            if map.is_empty() {
                return format!("{pad}{{}}");
            }
            let mut out = Vec::with_capacity(map.len());
            for (k, v) in map {
                match v {
                    Value::Object(inner) if !inner.is_empty() => {
                        out.push(format!("{pad}{k}:"));
                        out.push(render_pretty_value(v, indent + 2));
                    }
                    Value::Array(inner) if !inner.is_empty() => {
                        out.push(format!("{pad}{k}:"));
                        out.push(render_pretty_value(v, indent + 2));
                    }
                    _ => {
                        out.push(format!("{pad}{k}: {}", compact_inline(v)));
                    }
                }
            }
            out.join("\n")
        }
    }
}

fn try_render_table(items: &[Value]) -> Option<String> {
    let first_obj = items.first()?.as_object()?;
    if first_obj.is_empty() || first_obj.len() > 6 {
        return None;
    }
    let columns: Vec<&str> = first_obj.keys().map(String::as_str).collect();
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(items.len());
    for item in items {
        let obj = item.as_object()?;
        let mut row = Vec::with_capacity(columns.len());
        for col in &columns {
            let cell = obj.get(*col).map(compact_inline).unwrap_or_default();
            if cell.contains('\n') || cell.len() > 80 {
                return None;
            }
            row.push(cell);
        }
        rows.push(row);
    }

    let mut widths: Vec<usize> = columns.iter().map(|c| c.len()).collect();
    for row in &rows {
        for (idx, cell) in row.iter().enumerate() {
            if cell.len() > widths[idx] {
                widths[idx] = cell.len();
            }
        }
    }

    let mut lines = Vec::with_capacity(rows.len() + 2);
    let header: Vec<String> = columns
        .iter()
        .enumerate()
        .map(|(i, c)| format!("{:width$}", c, width = widths[i]))
        .collect();
    lines.push(header.join("  "));
    let sep: Vec<String> = widths.iter().map(|w| "-".repeat(*w)).collect();
    lines.push(sep.join("  "));
    for row in rows {
        let line: Vec<String> = row
            .iter()
            .enumerate()
            .map(|(i, cell)| format!("{:width$}", cell, width = widths[i]))
            .collect();
        lines.push(line.join("  "));
    }
    Some(lines.join("\n"))
}

fn compact_inline(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => serde_json::to_string(value).unwrap_or_default(),
    }
}
