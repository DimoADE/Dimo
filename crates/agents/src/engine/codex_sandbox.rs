//! Codex OS sandbox cross-directory denial detection and structured diagnostics.
//!
//! When Codex runs in `workspaceWrite` mode, its OS sandbox (Seatbelt / Landlock /
//! Windows Restricted Token) rejects writes to paths outside `working_dir` and
//! `additional_directories` with OS-level permission / read-only errors. Detecting
//! these denials lets the host and UI surface a one-click "Link directory & retry"
//! recovery action without false positives on ordinary workspace errors.

use std::{
    borrow::Cow,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Diagnostic `kind` emitted on `AgentEvent::RawAcpDiagnostic` when a Codex tool
/// call is blocked by the OS sandbox on a path outside the active workspace roots.
pub const CROSS_DIRECTORY_SANDBOX_BLOCKED_KIND: &str = "CrossDirectorySandboxBlocked";

/// Deterministic stderr/stdout marker emitted by the `dimo` CLI (exit code 10)
/// when the OS sandbox blocks both Local IPC (Named Pipe / Unix socket) and
/// loopback HTTP access to `dimo-server`.
pub const DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER: &str = "DIMO_SANDBOX_TRANSPORT_BLOCKED";

/// Diagnostic `kind` emitted on `AgentEvent::RawAcpDiagnostic` when a `dimo` CLI
/// invocation inside a sandboxed shell cannot reach `dimo-server`.
pub const DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_KIND: &str = "DimoCliSandboxTransportBlocked";

/// Actionable recovery hint surfaced when `DIMO_SANDBOX_TRANSPORT_BLOCKED` is
/// detected in a failed shell tool result.
pub const DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_HINT: &str = "The OS sandbox blocked `dimo` CLI from reaching Dimo Host over local IPC and loopback HTTP. Allow local IPC/loopback access in sandbox policy or switch to a less restrictive sandbox mode.";

/// Structured payload describing a `dimo` CLI call blocked by the OS sandbox
/// from reaching Dimo Host over Local IPC and loopback HTTP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DimoCliSandboxTransportBlocked {
    pub marker: String,
    pub reason: String,
    pub hint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

/// Returns `true` when `text` contains the deterministic
/// [`DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER`] emitted by `dimo` CLI on sandbox
/// transport refusal (exit code 10).
pub fn is_dimo_cli_sandbox_transport_blocked(text: &str) -> bool {
    text.contains(DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER)
}

/// Formats a [`DimoCliSandboxTransportBlocked`] finding into the canonical
/// `AgentEvent::RawAcpDiagnostic` JSON payload.
pub fn dimo_cli_sandbox_transport_blocked_diagnostic(
    blocked: &DimoCliSandboxTransportBlocked,
) -> Value {
    json!({
        "kind": DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_KIND,
        "marker": blocked.marker,
        "reason": blocked.reason,
        "hint": blocked.hint,
        "toolName": blocked.tool_name,
        "toolCallId": blocked.tool_call_id,
    })
}

/// Inspects a failed shell tool result (`commandExecution`, etc.) and returns
/// [`DimoCliSandboxTransportBlocked`] when stderr/stdout/output contains the
/// [`DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER`] marker.
pub fn detect_dimo_cli_sandbox_transport_blocked(
    tool_name: Option<&str>,
    tool_call_id: Option<&str>,
    content: &Value,
    buffered_output: Option<&str>,
) -> Option<DimoCliSandboxTransportBlocked> {
    let mut diagnostic_text = collect_diagnostic_text(content, buffered_output);
    if !is_dimo_cli_sandbox_transport_blocked(&diagnostic_text)
        && let Some(stdout) = content.as_object().and_then(|obj| obj.get("stdout"))
    {
        let mut stdout_parts = Vec::new();
        push_value_text(stdout, &mut stdout_parts);
        if !stdout_parts.is_empty() {
            if !diagnostic_text.is_empty() {
                diagnostic_text.push('\n');
            }
            diagnostic_text.push_str(&stdout_parts.join("\n"));
        }
    }
    if !is_dimo_cli_sandbox_transport_blocked(&diagnostic_text) {
        return None;
    }
    let reason = diagnostic_text
        .lines()
        .map(str::trim)
        .find(|line| is_dimo_cli_sandbox_transport_blocked(line))
        .unwrap_or(DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER)
        .chars()
        .take(240)
        .collect();
    Some(DimoCliSandboxTransportBlocked {
        marker: DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER.to_string(),
        reason,
        hint: DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_HINT.to_string(),
        tool_name: tool_name.map(str::to_string),
        tool_call_id: tool_call_id.map(str::to_string),
    })
}

const HTTP_METHOD_VERBS: &[&str] = &[
    "get", "post", "put", "patch", "delete", "head", "options", "connect", "trace",
];

/// Structured payload describing a Codex OS sandbox denial on a path outside
/// `working_dir` and `additional_directories`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrossDirectorySandboxBlocked {
    pub target_path: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

/// Formats a [`CrossDirectorySandboxBlocked`] finding into the canonical
/// `AgentEvent::RawAcpDiagnostic` JSON payload.
pub fn cross_directory_sandbox_blocked_diagnostic(blocked: &CrossDirectorySandboxBlocked) -> Value {
    json!({
        "kind": CROSS_DIRECTORY_SANDBOX_BLOCKED_KIND,
        "targetPath": blocked.target_path,
        "reason": blocked.reason,
        "toolName": blocked.tool_name,
        "toolCallId": blocked.tool_call_id,
    })
}

/// Inspects a failed/denied Codex tool result (`commandExecution`, `fileChange`, etc.)
/// and returns [`CrossDirectorySandboxBlocked`] when the failure indicates an OS
/// sandbox / read-only / permission denial targeting a path outside `working_dir`
/// and `additional_directories`.
pub fn detect_codex_cross_directory_sandbox_blocked(
    tool_name: Option<&str>,
    tool_call_id: Option<&str>,
    content: &Value,
    buffered_output: Option<&str>,
    working_dir: &Path,
    additional_directories: &[PathBuf],
) -> Option<CrossDirectorySandboxBlocked> {
    let diagnostic_text = collect_diagnostic_text(content, buffered_output);
    if is_dimo_cli_sandbox_transport_blocked(&diagnostic_text) {
        return None;
    }
    let reason = extract_sandbox_denial_reason(&diagnostic_text)?;

    let allowed_roots: Vec<PathBuf> = std::iter::once(working_dir.to_path_buf())
        .chain(additional_directories.iter().cloned())
        .filter(|path| !path.as_os_str().is_empty())
        .collect();

    let error_candidates: Vec<String> = collect_error_candidate_paths(content, &diagnostic_text)
        .into_iter()
        .filter(|candidate| {
            !is_ignored_system_binary_path(candidate) && !is_runtime_binary_path(candidate)
        })
        .collect();

    let target_path = if !error_candidates.is_empty() {
        // Error output / structured target paths explicitly named at least one non-binary path.
        // Do NOT fall back to `command`/`cmd` when those error-output paths were all inside the
        // workspace (avoids false positives on command args / runtime binaries).
        error_candidates
            .into_iter()
            .find(|candidate| !is_path_within_any_root(candidate, &allowed_roots))?
    } else {
        let fallback_candidates = collect_command_fallback_paths(content);
        fallback_candidates.into_iter().find(|candidate| {
            !is_ignored_system_binary_path(candidate)
                && !is_runtime_binary_path(candidate)
                && !is_path_within_any_root(candidate, &allowed_roots)
        })?
    };

    Some(CrossDirectorySandboxBlocked {
        target_path,
        reason,
        tool_name: tool_name.map(str::to_string),
        tool_call_id: tool_call_id.map(str::to_string),
    })
}

fn collect_diagnostic_text(content: &Value, buffered_output: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    match content {
        Value::String(s) if !s.trim().is_empty() => parts.push(s.clone()),
        Value::Object(obj) => {
            for key in [
                "stderr",
                "aggregatedOutput",
                "aggregated_output",
                "output",
                "text",
                "reason",
                "message",
                "error",
            ] {
                if let Some(val) = obj.get(key) {
                    push_value_text(val, &mut parts);
                }
            }
        }
        _ => {}
    }
    if let Some(buf) = buffered_output
        && !buf.trim().is_empty()
    {
        parts.push(buf.to_string());
    }
    parts.join("\n")
}

fn push_value_text(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::String(s) if !s.trim().is_empty() => out.push(s.clone()),
        Value::Object(obj) => {
            for key in ["message", "reason", "code", "stderr", "detail"] {
                if let Some(Value::String(s)) = obj.get(key)
                    && !s.trim().is_empty()
                {
                    out.push(s.clone());
                }
            }
        }
        _ => {}
    }
}

fn extract_sandbox_denial_reason(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    // Pass 1: unambiguous OS / filesystem sandbox signals always win even if URLs or HTTP logs
    // also appear elsewhere in the output.
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if is_strong_fs_sandbox_signal(&lower) {
            return Some(trimmed.chars().take(240).collect());
        }
    }
    let lower_all = text.to_ascii_lowercase();
    if is_strong_fs_sandbox_signal(&lower_all) {
        return Some(text.trim().chars().take(240).collect());
    }

    // Pass 2: suppress generic "permission denied" / "access denied" lines when the diagnostic
    // describes an HTTP 403/401, SSH/Git remote auth, or API/token failure.
    if is_non_fs_auth_or_http_signal(&lower_all) {
        return None;
    }

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if is_sandbox_denial_signal(&lower) {
            return Some(trimmed.chars().take(240).collect());
        }
    }
    if is_sandbox_denial_signal(&lower_all) {
        return Some(text.trim().chars().take(240).collect());
    }
    None
}

fn has_word_token(lower: &str, token: &str) -> bool {
    let bytes = lower.as_bytes();
    let tok_len = token.len();
    let mut start = 0;
    while let Some(rel) = lower[start..].find(token) {
        let idx = start + rel;
        let before_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let after_idx = idx + tok_len;
        let after_ok = after_idx == bytes.len() || !bytes[after_idx].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn is_http_verb_token(token: &str) -> bool {
    let trimmed = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    HTTP_METHOD_VERBS
        .iter()
        .any(|verb| trimmed.eq_ignore_ascii_case(verb))
}

fn has_http_verb_path(lower: &str) -> bool {
    let mut prev_is_verb = false;
    for token in lower.split_whitespace() {
        let candidate = token.trim_start_matches(['"', '\'', '`', '(', '[', '{']);
        if prev_is_verb && candidate.starts_with('/') {
            return true;
        }
        prev_is_verb = is_http_verb_token(token);
    }
    false
}

fn is_strong_fs_sandbox_signal(lower: &str) -> bool {
    if lower.contains("read-only file system")
        || lower.contains("readonly file system")
        || has_word_token(lower, "erofs")
        || lower.contains("operation not permitted")
        || has_word_token(lower, "eperm")
        || has_word_token(lower, "eacces")
        || lower.contains("outside the workspace")
        || lower.contains("outside workspace")
        || lower.contains("outside allowed")
        || lower.contains("outside writable")
        || lower.contains("not in writable")
        || lower.contains("not writable")
    {
        return true;
    }
    lower.contains("sandbox")
        && (lower.contains("denied")
            || lower.contains("blocked")
            || lower.contains("read-only")
            || lower.contains("readonly")
            || lower.contains("not allowed")
            || lower.contains("outside")
            || lower.contains("writable")
            || lower.contains("write"))
}

fn is_non_fs_auth_or_http_signal(lower: &str) -> bool {
    has_word_token(lower, "403")
        || has_word_token(lower, "401")
        || has_word_token(lower, "http")
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("http/")
        || has_word_token(lower, "forbidden")
        || has_word_token(lower, "unauthorized")
        || has_http_verb_path(lower)
        || lower.contains("permission denied (publickey")
        || lower.contains("permission denied (password")
        || lower.contains("permission denied (keyboard-interactive")
        || lower.contains("permission denied (gssapi")
        || lower.contains("could not read from remote repository")
        || lower.contains("authentication failed")
        || lower.contains("authentication_failed")
        || lower.contains("authentication_error")
        || lower.contains("host key verification failed")
        || lower.contains("remote: permission to ")
        || lower.contains("invalid credentials")
        || lower.contains("bad credentials")
        || lower.contains("invalid api key")
        || lower.contains("invalid_api_key")
        || lower.contains("api key")
        || lower.contains("api_key")
        || lower.contains("invalid token")
        || lower.contains("token expired")
        || lower.contains("token has expired")
        || lower.contains("bearer ")
        || has_word_token(lower, "oauth")
}

fn is_sandbox_denial_signal(lower: &str) -> bool {
    if is_strong_fs_sandbox_signal(lower) {
        return true;
    }
    if is_non_fs_auth_or_http_signal(lower) {
        return false;
    }
    lower.contains("permission denied")
        || lower.contains("access is denied")
        || lower.contains("access denied")
}

fn collect_error_candidate_paths(content: &Value, diagnostic_text: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(obj) = content.as_object() {
        for key in ["targetPath", "target_path", "filePath", "file_path", "path"] {
            if let Some(Value::String(s)) = obj.get(key) {
                push_if_absolute_path(s, &mut out);
            }
        }
        if let Some(Value::Array(changes)) = obj.get("changes") {
            for change in changes {
                if let Some(change_obj) = change.as_object() {
                    for key in ["path", "filePath", "file_path", "targetPath"] {
                        if let Some(Value::String(s)) = change_obj.get(key) {
                            push_if_absolute_path(s, &mut out);
                        }
                    }
                }
            }
        }
    }

    extract_absolute_paths_from_text(diagnostic_text, &mut out);
    out
}

fn collect_command_fallback_paths(content: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(obj) = content.as_object() {
        for key in ["command", "cmd"] {
            if let Some(val) = obj.get(key) {
                match val {
                    Value::String(s) => {
                        let args_only = strip_leading_argv0(s);
                        extract_absolute_paths_from_text(args_only, &mut out);
                    }
                    Value::Array(args) => {
                        let mut prev_shell_flag = false;
                        // Skip argv[0] (the executable itself)
                        for arg in args.iter().skip(1) {
                            if let Some(s) = arg.as_str() {
                                if prev_shell_flag {
                                    let inner = strip_leading_argv0(s);
                                    extract_absolute_paths_from_text(inner, &mut out);
                                    prev_shell_flag = false;
                                } else {
                                    let trimmed = s.trim();
                                    prev_shell_flag =
                                        matches!(trimmed, "-c" | "-lc" | "-cl" | "/c" | "/C");
                                    extract_absolute_paths_from_text(s, &mut out);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some(Value::String(cwd)) = obj.get("cwd") {
            push_if_absolute_path(cwd, &mut out);
        }
    }
    out
}

fn strip_leading_argv0(cmd: &str) -> &str {
    let trimmed = cmd.trim_start();
    if let Some(quote) = trimmed.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let after_open = &trimmed[quote.len_utf8()..];
        if let Some(end) = after_open.find(quote) {
            return after_open[end + quote.len_utf8()..].trim_start();
        }
        return "";
    }
    match trimmed.find(char::is_whitespace) {
        Some(idx) => trimmed[idx..].trim_start(),
        None => "",
    }
}

fn push_if_absolute_path(raw: &str, out: &mut Vec<String>) {
    let trimmed = trim_path_delimiters(raw);
    if is_absolute_path_str(trimmed) && !out.iter().any(|existing| existing == trimmed) {
        out.push(trimmed.to_string());
    }
}

fn extract_absolute_paths_from_text(text: &str, out: &mut Vec<String>) {
    // Capture quoted paths first (supports paths containing spaces).
    for quote in ['"', '\'', '`'] {
        let mut rest = text;
        while let Some(start) = rest.find(quote) {
            let after_open = &rest[start + 1..];
            let Some(end) = after_open.find(quote) else {
                break;
            };
            let segment = &after_open[..end];
            if is_absolute_path_str(segment) {
                push_if_absolute_path(segment, out);
            }
            rest = &after_open[end + 1..];
        }
    }

    let mut prev_is_http_verb = false;
    for token in text.split_whitespace() {
        // Strip leading shell redirections or key=value prefixes like `>path` or `--dir=/path`.
        let candidate = token.trim_start_matches(['>', '<', '(', '[', '{', '"', '\'', '`']);
        if prev_is_http_verb && candidate.starts_with('/') {
            prev_is_http_verb = is_http_verb_token(token);
            continue;
        }
        // Skip URLs before `split_once('=')` so query params like `?next=/admin` never leak as paths.
        if candidate.contains("://") {
            prev_is_http_verb = false;
            continue;
        }
        let candidate = if let Some((_, rhs)) = candidate.split_once('=') {
            rhs
        } else {
            candidate
        };
        let cleaned = trim_path_delimiters(candidate);
        if is_absolute_path_str(cleaned) {
            push_if_absolute_path(cleaned, out);
        }
        prev_is_http_verb = is_http_verb_token(token);
    }
}

fn trim_path_delimiters(raw: &str) -> &str {
    raw.trim()
        .trim_matches(['"', '\'', '`', ',', ';', ')', ']', '}'])
        .trim_end_matches(':')
        .trim_end_matches('.')
}

fn is_windows_drive_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn is_valid_unc_remainder(rest: &str) -> bool {
    let mut parts = rest.split(['\\', '/']).filter(|seg| !seg.is_empty());
    let Some(server) = parts.next() else {
        return false;
    };
    let Some(share) = parts.next() else {
        return false;
    };
    server.chars().any(|c| c.is_ascii_alphanumeric())
        && share.chars().any(|c| c.is_ascii_alphanumeric())
        && !server.chars().any(char::is_whitespace)
        && !share.chars().any(char::is_whitespace)
}

fn is_absolute_path_str(s: &str) -> bool {
    if s.len() < 2 {
        return false;
    }
    if s.contains("://") || s.contains(" HTTP/") || s.contains(" http/") {
        return false;
    }
    // Reject HTTP verb + path strings such as `GET /api/v1/users`.
    if let Some((first, rest)) = s.split_once(char::is_whitespace)
        && is_http_verb_token(first)
        && rest.trim_start().starts_with('/')
    {
        return false;
    }

    // Windows extended-length path: `\\?\C:\...` or `\\?\UNC\server\share\...`
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if rest.contains('?') {
            return false;
        }
        if rest.len() >= 4
            && rest[..3].eq_ignore_ascii_case("unc")
            && matches!(rest.as_bytes()[3], b'\\' | b'/')
        {
            return is_valid_unc_remainder(&rest[4..]);
        }
        return is_windows_drive_path(rest);
    }

    // Reject URL query strings everywhere outside the Windows `\\?\` prefix.
    if s.contains('?') {
        return false;
    }

    // Windows UNC path: `\\server\share\...`
    if let Some(rest) = s.strip_prefix(r"\\") {
        return !rest.starts_with('\\') && is_valid_unc_remainder(rest);
    }

    // POSIX absolute path: `/foo/bar` (require at least one non-slash char and avoid `//` comments)
    if let Some(rest) = s.strip_prefix('/') {
        return !rest.is_empty()
            && !rest.starts_with('/')
            && rest.chars().any(|c| c.is_ascii_alphanumeric());
    }

    // Windows drive-qualified path: `C:\foo` or `C:/foo`
    is_windows_drive_path(s)
}

fn is_ignored_system_binary_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    matches!(
        normalized.as_str(),
        "/bin/sh"
            | "/bin/bash"
            | "/bin/zsh"
            | "/usr/bin/env"
            | "/usr/bin/sh"
            | "/usr/bin/bash"
            | "/dev/null"
    )
}

fn is_runtime_binary_path(path: &str) -> bool {
    let lower = normalize_comparable_path(path).to_ascii_lowercase();
    if lower.starts_with("/bin/")
        || lower.starts_with("/sbin/")
        || lower.starts_with("/usr/bin/")
        || lower.starts_with("/usr/sbin/")
        || lower.starts_with("/usr/local/bin/")
        || lower.starts_with("/usr/local/sbin/")
        || lower.starts_with("/opt/homebrew/bin/")
        || lower.starts_with("/opt/homebrew/sbin/")
        || lower.starts_with("/opt/local/bin/")
        || lower.starts_with("/dev/")
        || lower.starts_with("c:/program files/")
        || lower.starts_with("c:/program files (x86)/")
        || lower.starts_with("c:/windows/system32/")
        || lower.starts_with("c:/windows/syswow64/")
    {
        return true;
    }

    let file_name = lower.rsplit('/').next().unwrap_or("");
    if matches!(
        file_name,
        "node.exe"
            | "npm.cmd"
            | "npx.cmd"
            | "pnpm.cmd"
            | "bun.exe"
            | "deno.exe"
            | "python.exe"
            | "python3.exe"
            | "uv.exe"
            | "cargo.exe"
            | "rustc.exe"
            | "rustup.exe"
            | "git.exe"
            | "go.exe"
            | "java.exe"
            | "pwsh.exe"
            | "powershell.exe"
            | "cmd.exe"
    ) {
        return true;
    }

    let in_binary_dir = lower.contains("/bin/")
        || lower.contains("/sbin/")
        || lower.contains("/scripts/")
        || lower.contains("/libexec/");
    in_binary_dir
        && matches!(
            file_name,
            "sh" | "bash"
                | "zsh"
                | "fish"
                | "dash"
                | "env"
                | "pwsh"
                | "node"
                | "npm"
                | "npx"
                | "pnpm"
                | "yarn"
                | "bun"
                | "deno"
                | "python"
                | "python3"
                | "pip"
                | "pip3"
                | "uv"
                | "cargo"
                | "rustc"
                | "rustup"
                | "git"
                | "go"
                | "java"
                | "ruby"
                | "perl"
                | "php"
                | "make"
                | "cmake"
        )
}

fn is_path_within_any_root(candidate: &str, roots: &[PathBuf]) -> bool {
    let norm_candidate = normalize_comparable_path(candidate);
    roots.iter().any(|root| {
        let norm_root = normalize_comparable_path(&root.to_string_lossy());
        if norm_root.is_empty() {
            return false;
        }
        if norm_candidate == norm_root {
            return true;
        }
        let prefix = if norm_root.ends_with('/') {
            norm_root
        } else {
            format!("{norm_root}/")
        };
        norm_candidate.starts_with(&prefix)
    })
}

fn strip_windows_extended_prefix(raw: &str) -> Cow<'_, str> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        if rest.len() >= 4
            && rest[..3].eq_ignore_ascii_case("unc")
            && matches!(rest.as_bytes()[3], b'\\' | b'/')
        {
            return Cow::Owned(format!(r"\\{}", &rest[4..]));
        }
        return Cow::Borrowed(rest);
    }
    Cow::Borrowed(trimmed)
}

fn normalize_relative_segments(rel: &str) -> Vec<String> {
    let mut stack: Vec<String> = Vec::new();
    for comp in Path::new(rel).components() {
        match comp {
            // Prefix and RootDir live outside `stack` so ParentDir can NEVER pop them.
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => {
                stack.pop();
            }
            Component::Normal(seg) => {
                stack.push(seg.to_string_lossy().into_owned());
            }
        }
    }
    stack
}

fn normalize_comparable_path(raw: &str) -> String {
    let unprefixed = strip_windows_extended_prefix(raw);
    let replaced = unprefixed.replace('\\', "/");

    // 1. Windows UNC path: `//server/share/...`
    if let Some(rest) = replaced.strip_prefix("//") {
        let mut parts = rest.split('/').filter(|seg| !seg.is_empty());
        if let (Some(server), Some(share)) = (parts.next(), parts.next()) {
            let tail: String = parts.collect::<Vec<_>>().join("/");
            let stack = normalize_relative_segments(&tail);
            let joined = if stack.is_empty() {
                format!("//{server}/{share}")
            } else {
                format!("//{server}/{share}/{}", stack.join("/"))
            };
            return joined.to_ascii_lowercase();
        }
    }

    // 2. Windows drive path: `C:/...` or `C:`
    let bytes = replaced.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = &replaced[..2];
        let stack = normalize_relative_segments(&replaced[2..]);
        let joined = if stack.is_empty() {
            format!("{drive}/")
        } else {
            format!("{drive}/{}", stack.join("/"))
        };
        return joined.to_ascii_lowercase();
    }

    // 3. POSIX absolute path: `/...`
    if let Some(rest) = replaced.strip_prefix('/') {
        let stack = normalize_relative_segments(rest);
        let joined = if stack.is_empty() {
            "/".to_string()
        } else {
            format!("/{}", stack.join("/"))
        };
        return if cfg!(windows) {
            joined.to_ascii_lowercase()
        } else {
            joined
        };
    }

    // 4. Relative fallback
    let stack = normalize_relative_segments(&replaced);
    let joined = stack.join("/");
    if cfg!(windows) {
        joined.to_ascii_lowercase()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_codex_command_execution_erofs_outside_working_dir() {
        let item = json!({
            "type": "commandExecution",
            "id": "call-1",
            "status": "failed",
            "command": "/bin/sh -lc 'touch /Users/dev/backend/hello.txt'",
            "stderr": "touch: /Users/dev/backend/hello.txt: Read-only file system"
        });
        let detected = detect_codex_cross_directory_sandbox_blocked(
            Some("commandExecution"),
            Some("call-1"),
            &item,
            None,
            Path::new("/Users/dev/frontend"),
            &[],
        )
        .expect("should detect cross-directory sandbox block");

        assert_eq!(detected.target_path, "/Users/dev/backend/hello.txt");
        assert!(detected.reason.contains("Read-only file system"));
        assert_eq!(detected.tool_name.as_deref(), Some("commandExecution"));
        assert_eq!(detected.tool_call_id.as_deref(), Some("call-1"));
    }

    #[test]
    fn detects_codex_file_change_permission_denied_outside_working_dir() {
        let item = json!({
            "type": "fileChange",
            "id": "fc-1",
            "status": "failed",
            "error": "EACCES: permission denied while applying patch outside workspace",
            "changes": [
                { "path": "/workspace/shared-lib/src/lib.rs", "kind": "update" }
            ]
        });
        let detected = detect_codex_cross_directory_sandbox_blocked(
            Some("fileChange"),
            Some("fc-1"),
            &item,
            None,
            Path::new("/workspace/app"),
            &[],
        )
        .expect("should detect fileChange block");

        assert_eq!(detected.target_path, "/workspace/shared-lib/src/lib.rs");
    }

    #[test]
    fn ignores_errors_inside_working_dir_or_already_linked_additional_directory() {
        let item = json!({
            "type": "commandExecution",
            "status": "failed",
            "stderr": "cat: /workspace/linked-lib/secret.txt: Permission denied"
        });
        assert!(
            detect_codex_cross_directory_sandbox_blocked(
                Some("commandExecution"),
                Some("call-2"),
                &item,
                None,
                Path::new("/workspace/app"),
                &[PathBuf::from("/workspace/linked-lib")],
            )
            .is_none()
        );

        let in_cwd = json!({
            "type": "commandExecution",
            "status": "failed",
            "stderr": "rm: /workspace/app/locked.txt: Operation not permitted"
        });
        assert!(
            detect_codex_cross_directory_sandbox_blocked(
                Some("commandExecution"),
                Some("call-3"),
                &in_cwd,
                None,
                Path::new("/workspace/app"),
                &[],
            )
            .is_none()
        );
    }

    #[test]
    fn ignores_non_sandbox_command_failures() {
        let item = json!({
            "type": "commandExecution",
            "status": "failed",
            "stderr": "error[E0425]: cannot find value `foo` in /workspace/other/src/main.rs"
        });
        assert!(
            detect_codex_cross_directory_sandbox_blocked(
                Some("commandExecution"),
                Some("call-4"),
                &item,
                None,
                Path::new("/workspace/app"),
                &[],
            )
            .is_none()
        );
    }

    #[test]
    fn detects_windows_drive_path_with_spaces_in_quotes() {
        let item = json!({
            "type": "commandExecution",
            "status": "failed",
            "stderr": "Access is denied: \"D:\\Other Repo\\src\\index.ts\""
        });
        let detected = detect_codex_cross_directory_sandbox_blocked(
            Some("commandExecution"),
            Some("call-5"),
            &item,
            None,
            Path::new("C:\\Projects\\MainApp"),
            &[],
        )
        .expect("should detect Windows cross-directory block");

        assert_eq!(detected.target_path, "D:\\Other Repo\\src\\index.ts");
    }

    #[test]
    fn ignores_http_403_access_denied_and_url_verb_paths() {
        let item = json!({
            "type": "commandExecution",
            "status": "failed",
            "command": "curl -i https://api.example.com/api/v1/users?next=/admin/panel",
            "stderr": "GET /api/v1/users -> 403 Access Denied"
        });
        assert!(
            detect_codex_cross_directory_sandbox_blocked(
                Some("commandExecution"),
                Some("call-http-403"),
                &item,
                None,
                Path::new("/workspace/app"),
                &[],
            )
            .is_none()
        );
        assert!(!is_absolute_path_str("GET /api/v1/users"));
        assert!(!is_absolute_path_str(
            "https://api.example.com/api/v1/users"
        ));
        assert!(!is_absolute_path_str("/api/v1/users?page=1"));
    }

    #[test]
    fn ignores_ssh_publickey_permission_denied() {
        let item = json!({
            "type": "commandExecution",
            "status": "failed",
            "command": "git fetch origin",
            "stderr": "git@github.com:org/repo.git: Permission denied (publickey).\nfatal: Could not read from remote repository."
        });
        assert!(
            detect_codex_cross_directory_sandbox_blocked(
                Some("commandExecution"),
                Some("call-ssh"),
                &item,
                None,
                Path::new("/workspace/app"),
                &[],
            )
            .is_none()
        );
    }

    #[test]
    fn ignores_inside_workspace_error_even_when_command_has_homebrew_node_or_external_arg() {
        let item = json!({
            "type": "commandExecution",
            "status": "failed",
            "command": "/opt/homebrew/bin/node /workspace/app/script.js --config=/Users/dev/other/cfg.json",
            "stderr": "Error: EACCES: permission denied, open '/workspace/app/locked.txt'"
        });
        assert!(
            detect_codex_cross_directory_sandbox_blocked(
                Some("commandExecution"),
                Some("call-homebrew"),
                &item,
                None,
                Path::new("/workspace/app"),
                &[],
            )
            .is_none()
        );

        // Even when stderr has no path at all, runtime binary argv[0] must not false-positive.
        let no_stderr_path = json!({
            "type": "commandExecution",
            "status": "failed",
            "command": ["/opt/homebrew/bin/node", "/workspace/app/script.js"],
            "stderr": "EACCES: permission denied"
        });
        assert!(
            detect_codex_cross_directory_sandbox_blocked(
                Some("commandExecution"),
                Some("call-homebrew-fallback"),
                &no_stderr_path,
                None,
                Path::new("/workspace/app"),
                &[],
            )
            .is_none()
        );
    }

    #[test]
    fn windows_extended_length_path_inside_repo_does_not_false_positive() {
        let item = json!({
            "type": "commandExecution",
            "status": "failed",
            "stderr": "Access is denied: \\\\?\\C:\\repo\\src\\lib.rs"
        });
        assert!(
            detect_codex_cross_directory_sandbox_blocked(
                Some("commandExecution"),
                Some("call-win-verbatim"),
                &item,
                None,
                Path::new(r"C:\repo"),
                &[],
            )
            .is_none()
        );

        // UNC extended-length path inside UNC root also matches cleanly.
        assert!(is_absolute_path_str(r"\\?\C:\repo\src\lib.rs"));
        assert!(is_absolute_path_str(
            r"\\?\UNC\fileserver\share\repo\src\lib.rs"
        ));
        assert!(is_absolute_path_str(r"\\fileserver\share\repo\src\lib.rs"));
        assert!(is_path_within_any_root(
            r"\\?\UNC\fileserver\share\repo\src\lib.rs",
            &[PathBuf::from(r"\\fileserver\share\repo")],
        ));

        // ParentDir must never pop drive prefix, UNC server/share, or POSIX root.
        assert_eq!(normalize_comparable_path(r"C:\..\..\.."), "c:/");
        assert_eq!(
            normalize_comparable_path(r"\\?\C:\repo\..\..\..\other\file.rs"),
            "c:/other/file.rs"
        );
        assert_eq!(
            normalize_comparable_path(r"\\fileserver\share\..\..\.."),
            "//fileserver/share"
        );
        assert_eq!(normalize_comparable_path("/../../.."), "/");
    }

    #[test]
    fn detects_real_outside_workspace_sandbox_error() {
        let item = json!({
            "type": "commandExecution",
            "id": "call-real-block",
            "status": "failed",
            "command": "/opt/homebrew/bin/node /workspace/app/write.js /Users/dev/outside-repo/data.json",
            "stderr": "Error: EROFS: read-only file system, open '/Users/dev/outside-repo/data.json'"
        });
        let detected = detect_codex_cross_directory_sandbox_blocked(
            Some("commandExecution"),
            Some("call-real-block"),
            &item,
            None,
            Path::new("/workspace/app"),
            &[],
        )
        .expect("real outside-workspace sandbox error should be detected");

        assert_eq!(detected.target_path, "/Users/dev/outside-repo/data.json");
        assert!(detected.reason.contains("EROFS"));
    }

    #[test]
    fn detects_dimo_cli_sandbox_transport_blocked_marker_and_formats_diagnostic() {
        assert!(is_dimo_cli_sandbox_transport_blocked(
            "error: DIMO_SANDBOX_TRANSPORT_BLOCKED: IPC and loopback blocked"
        ));
        assert!(!is_dimo_cli_sandbox_transport_blocked(
            "generic connection refused error"
        ));

        let item = json!({
            "type": "commandExecution",
            "id": "call-dimo-blocked",
            "status": "failed",
            "command": "dimo env capabilities --json",
            "stderr": "DIMO_SANDBOX_TRANSPORT_BLOCKED: unable to reach /run/user/1000/dimo-host.sock (Operation not permitted) or 127.0.0.1:4123"
        });
        let detected = detect_dimo_cli_sandbox_transport_blocked(
            Some("commandExecution"),
            Some("call-dimo-blocked"),
            &item,
            None,
        )
        .expect("should detect dimo CLI sandbox transport refusal");

        assert_eq!(detected.marker, DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER);
        assert!(
            detected
                .reason
                .contains(DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER)
        );
        assert!(detected.hint.contains("Dimo Host"));
        assert_eq!(detected.tool_name.as_deref(), Some("commandExecution"));
        assert_eq!(detected.tool_call_id.as_deref(), Some("call-dimo-blocked"));

        let diag = dimo_cli_sandbox_transport_blocked_diagnostic(&detected);
        assert_eq!(diag["kind"], DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_KIND);
        assert_eq!(diag["marker"], DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER);
        assert_eq!(diag["hint"], DIMO_CLI_SANDBOX_TRANSPORT_BLOCKED_HINT);

        // Must NOT false-positive as a CrossDirectorySandboxBlocked ("Link directory") prompt.
        assert!(
            detect_codex_cross_directory_sandbox_blocked(
                Some("commandExecution"),
                Some("call-dimo-blocked"),
                &item,
                None,
                Path::new("/workspace/app"),
                &[],
            )
            .is_none()
        );
    }

    #[test]
    fn detects_dimo_cli_sandbox_transport_blocked_from_stdout_json_or_buffer() {
        let stdout_item = json!({
            "type": "commandExecution",
            "status": "failed",
            "stdout": r#"{"ok":false,"error":{"code":"DIMO_SANDBOX_TRANSPORT_BLOCKED","message":"sandbox denied"}}"#
        });
        let detected = detect_dimo_cli_sandbox_transport_blocked(
            Some("commandExecution"),
            Some("call-stdout"),
            &stdout_item,
            None,
        )
        .expect("should detect marker in stdout JSON envelope");
        assert_eq!(detected.marker, DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER);

        let buffered_item = json!({
            "type": "commandExecution",
            "status": "failed"
        });
        let from_buf = detect_dimo_cli_sandbox_transport_blocked(
            Some("commandExecution"),
            Some("call-buf"),
            &buffered_item,
            Some("stderr: DIMO_SANDBOX_TRANSPORT_BLOCKED\nexit code 10"),
        )
        .expect("should detect marker in buffered output");
        assert!(
            from_buf
                .reason
                .contains(DIMO_SANDBOX_TRANSPORT_BLOCKED_MARKER)
        );

        let normal_fail = json!({
            "type": "commandExecution",
            "status": "failed",
            "stderr": "cargo test failed with exit status 101"
        });
        assert!(
            detect_dimo_cli_sandbox_transport_blocked(
                Some("commandExecution"),
                Some("call-normal"),
                &normal_fail,
                None,
            )
            .is_none()
        );
    }
}
