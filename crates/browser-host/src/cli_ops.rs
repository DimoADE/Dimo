//! Extended browser operations powering the unified `dimo browser` CLI surface
//! (`browser_upload`, `browser_dialog`, `browser_wait`, `browser_storage`,
//! `browser_cookie`, `browser_pdf`, `browser_profile`, `browser_annotations`)
//! and the `--expect-url` action safety guard.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Value, json};

use crate::{
    agent,
    error::BrowserHostError,
    grant::GrantLevel,
    service::{BrowserService, slugify_profile_id},
    types::BrowserProfileRecord,
};

const MAX_UPLOAD_TOTAL_BYTES: u64 = 25 * 1024 * 1024;
const DEFAULT_WAIT_TIMEOUT_MS: u64 = 10_000;
const MIN_WAIT_TIMEOUT_MS: u64 = 100;
const MAX_WAIT_TIMEOUT_MS: u64 = 120_000;

/// Extracts either `camelCase` or `snake_case` tab ID from an input payload.
pub(crate) fn extract_tab_id(input: &Value) -> Option<&str> {
    input
        .get("tabId")
        .or_else(|| input.get("tab_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Checks whether `current_url` matches `expected` (exact match or prefix match).
pub fn url_matches_expected(current_url: &str, expected: &str) -> bool {
    let current = current_url.trim();
    let expected = expected.trim();
    if expected.is_empty() {
        return true;
    }
    if current == expected || current.starts_with(expected) {
        return true;
    }
    if let Some(stripped) = expected.strip_suffix('/')
        && current == stripped
    {
        return true;
    }
    false
}

/// Enforces the optional `expect_url` / `expectUrl` action safety guard.
///
/// When provided and the active tab URL does not match (exact or prefix),
/// rejects with `browser_url_mismatch` so Host maps it to HTTP 409 Conflict
/// (`ExitCode::Conflict (5)` in `dimo`).
pub(crate) async fn enforce_expect_url(
    service: &BrowserService,
    tab_id: &str,
    input: &Value,
) -> Result<(), BrowserHostError> {
    let Some(expected) = input
        .get("expectUrl")
        .or_else(|| input.get("expect_url"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(());
    };
    let tab = service.get_tab(tab_id)?;
    let live_url = service
        .native_handle()
        .current_url(tab_id)
        .await
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s != "about:blank")
        .unwrap_or_else(|| tab.url.clone());

    if !url_matches_expected(&live_url, expected) {
        service.note_activity(tab_id, "expect_url", "refused");
        return Err(BrowserHostError::new(
            "browser_url_mismatch",
            format!("expected active tab URL to match `{expected}`, but found `{live_url}`"),
        ));
    }
    Ok(())
}

/// `browser_upload`: `{ tab_id?, ref, generation?, files: Vec<String>, expect_url? }`
pub(crate) async fn upload(
    service: &BrowserService,
    input: &Value,
) -> Result<Value, BrowserHostError> {
    service.ensure_tools()?;
    let tab_id = service.resolve_tab_id(extract_tab_id(input))?;
    let tab = service.get_tab(&tab_id)?;
    service.require_grant(&tab, GrantLevel::Control, "upload")?;
    enforce_expect_url(service, &tab_id, input).await?;

    let target_ref = input
        .get("ref")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| BrowserHostError::new("browser_invalid", "upload requires non-empty `ref`"))?
        .to_owned();
    let generation = input
        .get("generation")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let files_raw = input
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            BrowserHostError::new("browser_invalid", "upload requires non-empty `files` array")
        })?;
    if files_raw.is_empty() {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "upload requires at least one file path in `files`",
        ));
    }

    let mut total_bytes: u64 = 0;
    let mut prepared_files = Vec::with_capacity(files_raw.len());
    let mut metadata_out = Vec::with_capacity(files_raw.len());

    for item in files_raw {
        let raw_path = item
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                BrowserHostError::new("browser_invalid", "each entry in `files` must be a string path")
            })?;
        let path = Path::new(raw_path);
        let meta = std::fs::metadata(path).map_err(|err| {
            BrowserHostError::new(
                "browser_invalid",
                format!("upload file `{raw_path}` is not accessible: {err}"),
            )
        })?;
        if !meta.is_file() {
            return Err(BrowserHostError::new(
                "browser_invalid",
                format!("upload path `{raw_path}` is not a regular file"),
            ));
        }
        total_bytes = total_bytes.saturating_add(meta.len());
        if total_bytes > MAX_UPLOAD_TOTAL_BYTES {
            return Err(BrowserHostError::new(
                "browser_invalid",
                format!(
                    "total upload size exceeds maximum allowed {} bytes",
                    MAX_UPLOAD_TOTAL_BYTES
                ),
            ));
        }
        let bytes = std::fs::read(path).map_err(|err| {
            BrowserHostError::new(
                "browser_read_failed",
                format!("failed to read upload file `{raw_path}`: {err}"),
            )
        })?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let mime = guess_mime_type(&file_name).to_owned();
        prepared_files.push(json!({
            "name": file_name,
            "mime": mime,
            "base64": BASE64.encode(&bytes),
        }));
        metadata_out.push(json!({
            "path": raw_path,
            "name": file_name,
            "size": bytes.len(),
            "mime": mime,
        }));
    }

    let files_json = serde_json::to_string(&prepared_files)
        .map_err(|err| BrowserHostError::new("browser_invalid", err.to_string()))?;
    let ref_json = serde_json::to_string(&target_ref)
        .map_err(|err| BrowserHostError::new("browser_invalid", err.to_string()))?;
    let gen_json = match generation.as_deref() {
        Some(g) => serde_json::to_string(g)
            .map_err(|err| BrowserHostError::new("browser_invalid", err.to_string()))?,
        None => "null".to_owned(),
    };

    let script = format!(
        r#"(function(gen, ref, files) {{
  try {{
    var el = null;
    if (globalThis.__codegAgent && typeof globalThis.__codegAgent.elementForRef === "function" && gen) {{
      el = globalThis.__codegAgent.elementForRef(gen, ref);
    }}
    if (!el) {{
      try {{ el = document.querySelector(ref); }} catch (e) {{}}
    }}
    if (!el && /^e\d+$/i.test(ref)) {{
      var inputs = document.querySelectorAll('input[type="file"]');
      if (inputs.length === 1) el = inputs[0];
    }}
    if (!el) {{
      return JSON.stringify({{ ok: false, error: "not_found", detail: "file input not found for ref " + ref }});
    }}
    if (el.tagName !== "INPUT" || String(el.type || "").toLowerCase() !== "file") {{
      var nested = el.querySelector && el.querySelector('input[type="file"]');
      if (nested) el = nested;
    }}
    if (el.tagName !== "INPUT" || String(el.type || "").toLowerCase() !== "file") {{
      return JSON.stringify({{ ok: false, error: "not_file_input", detail: "target element is not a file input" }});
    }}
    var dt = new DataTransfer();
    for (var i = 0; i < files.length; i++) {{
      var f = files[i];
      var bin = atob(f.base64);
      var buf = new Uint8Array(bin.length);
      for (var j = 0; j < bin.length; j++) buf[j] = bin.charCodeAt(j);
      dt.items.add(new File([buf], f.name, {{ type: f.mime || "application/octet-stream" }}));
    }}
    el.files = dt.files;
    el.dispatchEvent(new Event("input", {{ bubbles: true }}));
    el.dispatchEvent(new Event("change", {{ bubbles: true }}));
    return JSON.stringify({{ ok: true, count: dt.files.length, url: String(location.href || "") }});
  }} catch (err) {{
    return JSON.stringify({{ ok: false, error: "upload_failed", detail: String(err) }});
  }}
}})({gen_json}, {ref_json}, {files_json})"#
    );

    let raw = service.native_handle().eval(&tab_id, &script).await?;
    let decoded = agent::decode_eval_result(&raw);
    let parsed: Value = serde_json::from_str(&decoded).unwrap_or_else(|_| json!({ "ok": true }));
    if parsed.get("ok").and_then(Value::as_bool) == Some(false) {
        let detail = parsed
            .get("detail")
            .and_then(Value::as_str)
            .unwrap_or("file upload failed");
        service.note_activity(&tab_id, "upload", "failed");
        return Err(BrowserHostError::new("browser_action_failed", detail));
    }

    let url = parsed
        .get("url")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or(tab.url);
    service.note_activity(&tab_id, "upload", "done");
    Ok(json!({
        "tabId": tab_id,
        "ok": true,
        "ref": target_ref,
        "files": metadata_out,
        "url": url,
    }))
}

/// `browser_dialog`: `{ tab_id?, action: "accept" | "dismiss", text? }`
pub(crate) async fn dialog(
    service: &BrowserService,
    input: &Value,
) -> Result<Value, BrowserHostError> {
    service.ensure_tools()?;
    let tab_id = service.resolve_tab_id(extract_tab_id(input))?;
    let tab = service.get_tab(&tab_id)?;
    service.require_grant(&tab, GrantLevel::Control, "dialog")?;

    let action = input
        .get("action")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| {
            BrowserHostError::new(
                "browser_invalid",
                "dialog requires `action` (\"accept\" or \"dismiss\")",
            )
        })?;
    if !matches!(action.as_str(), "accept" | "dismiss") {
        return Err(BrowserHostError::new(
            "browser_invalid",
            format!("dialog `action` must be \"accept\" or \"dismiss\", got {action:?}"),
        ));
    }
    let text = input
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_owned);

    service.set_dialog_disposition(&tab_id, action.clone(), text.clone());

    let action_json = serde_json::to_string(&action)
        .map_err(|err| BrowserHostError::new("browser_invalid", err.to_string()))?;
    let text_json = match text.as_deref() {
        Some(t) => serde_json::to_string(t)
            .map_err(|err| BrowserHostError::new("browser_invalid", err.to_string()))?,
        None => "null".to_owned(),
    };

    let script = format!(
        r#"(function(action, promptText) {{
  try {{
    var st = window.__dimoDialogState = window.__dimoDialogState || {{ lastDialog: null }};
    st.action = action;
    st.text = promptText;
    if (!window.__dimoDialogInstalled) {{
      window.__dimoDialogInstalled = true;
      window.alert = function(msg) {{
        window.__dimoDialogState.lastDialog = {{ type: "alert", message: String(msg || ""), action: window.__dimoDialogState.action }};
      }};
      window.confirm = function(msg) {{
        var accepted = window.__dimoDialogState.action === "accept";
        window.__dimoDialogState.lastDialog = {{ type: "confirm", message: String(msg || ""), action: window.__dimoDialogState.action, result: accepted }};
        return accepted;
      }};
      window.prompt = function(msg, defVal) {{
        var accepted = window.__dimoDialogState.action === "accept";
        var value = accepted ? (window.__dimoDialogState.text !== null ? window.__dimoDialogState.text : String(defVal || "")) : null;
        window.__dimoDialogState.lastDialog = {{ type: "prompt", message: String(msg || ""), action: window.__dimoDialogState.action, result: value }};
        return value;
      }};
    }}
    return JSON.stringify({{ ok: true, lastDialog: st.lastDialog }});
  }} catch (err) {{
    return JSON.stringify({{ ok: false, error: String(err) }});
  }}
}})({action_json}, {text_json})"#
    );

    let last_dialog = match service.native_handle().eval(&tab_id, &script).await {
        Ok(raw) => {
            let decoded = agent::decode_eval_result(&raw);
            serde_json::from_str::<Value>(&decoded)
                .ok()
                .and_then(|v| v.get("lastDialog").cloned())
                .unwrap_or(Value::Null)
        }
        Err(_) => Value::Null,
    };

    service.native_handle().notify(json!({
        "kind": "dialog.respond",
        "tabId": tab_id,
        "action": action,
        "text": text,
    }));
    service.note_activity(&tab_id, "dialog", "done");

    Ok(json!({
        "tabId": tab_id,
        "ok": true,
        "action": action,
        "text": text,
        "lastDialog": last_dialog,
    }))
}

/// `browser_wait`: `{ tab_id?, selector?, text?, url?, idle?, timeout_ms? }`
pub(crate) async fn wait(
    service: &BrowserService,
    input: &Value,
) -> Result<Value, BrowserHostError> {
    service.ensure_tools()?;
    let tab_id = service.resolve_tab_id(extract_tab_id(input))?;
    let tab = service.get_tab(&tab_id)?;
    service.require_grant(&tab, GrantLevel::Read, "wait")?;

    let selector = input
        .get("selector")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let text = input
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let url_target = input
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let idle = input.get("idle").and_then(Value::as_bool).unwrap_or(false);

    if selector.is_none() && text.is_none() && url_target.is_none() && !idle {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "wait requires at least one of `selector`, `text`, `url`, or `idle: true`",
        ));
    }

    let timeout_ms = input
        .get("timeoutMs")
        .or_else(|| input.get("timeout_ms"))
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_WAIT_TIMEOUT_MS)
        .clamp(MIN_WAIT_TIMEOUT_MS, MAX_WAIT_TIMEOUT_MS);

    let started = Instant::now();
    let deadline = started + Duration::from_millis(timeout_ms);
    let mut idle_streak: u8 = 0;

    let sel_json = serde_json::to_string(&selector).unwrap_or_else(|_| "null".to_owned());
    let text_json = serde_json::to_string(&text).unwrap_or_else(|_| "null".to_owned());
    let probe_script = format!(
        r#"(function(sel, txt) {{
  try {{
    var selOk = sel === null ? true : Boolean(document.querySelector(sel));
    var bodyText = document.body ? String(document.body.innerText || document.body.textContent || "") : "";
    var txtOk = txt === null ? true : bodyText.indexOf(txt) !== -1;
    var ready = String(document.readyState || "");
    return JSON.stringify({{
      selectorMatched: selOk,
      textMatched: txtOk,
      readyState: ready,
      url: String(location.href || "")
    }});
  }} catch (err) {{
    return JSON.stringify({{ selectorMatched: false, textMatched: false, readyState: "loading", error: String(err) }});
  }}
}})({sel_json}, {text_json})"#
    );

    loop {
        let current_tab = service.get_tab(&tab_id)?;
        let live_url = service
            .native_handle()
            .current_url(&tab_id)
            .await
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s != "about:blank")
            .unwrap_or_else(|| current_tab.url.clone());

        let url_ok = match url_target.as_deref() {
            Some(target) => {
                url_matches_expected(&live_url, target) || live_url.contains(target)
            }
            None => true,
        };

        let (dom_ok, final_url) = if selector.is_some() || text.is_some() || idle {
            match service.native_handle().eval(&tab_id, &probe_script).await {
                Ok(raw) => {
                    let decoded = agent::decode_eval_result(&raw);
                    let parsed: Value = serde_json::from_str(&decoded).unwrap_or_else(|_| json!({}));
                    let sel_ok = parsed
                        .get("selectorMatched")
                        .and_then(Value::as_bool)
                        .unwrap_or(selector.is_none());
                    let txt_ok = parsed
                        .get("textMatched")
                        .and_then(Value::as_bool)
                        .unwrap_or(text.is_none());
                    let ready_complete = parsed
                        .get("readyState")
                        .and_then(Value::as_str)
                        .is_none_or(|state| state == "complete" || state == "interactive");
                    let eval_url = parsed
                        .get("url")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or(live_url.clone());
                    let idle_ok = if idle {
                        if !current_tab.loading && ready_complete {
                            idle_streak = idle_streak.saturating_add(1);
                            idle_streak >= 2
                        } else {
                            idle_streak = 0;
                            false
                        }
                    } else {
                        true
                    };
                    (sel_ok && txt_ok && idle_ok, eval_url)
                }
                Err(_) => (false, live_url.clone()),
            }
        } else {
            (true, live_url.clone())
        };

        let url_ok = url_ok
            || url_target
                .as_deref()
                .is_some_and(|t| url_matches_expected(&final_url, t) || final_url.contains(t));

        if url_ok && dom_ok {
            service.note_activity(&tab_id, "wait", "done");
            return Ok(json!({
                "tabId": tab_id,
                "ok": true,
                "matched": true,
                "url": final_url,
                "elapsedMs": started.elapsed().as_millis() as u64,
            }));
        }

        let now = Instant::now();
        if now >= deadline {
            service.note_activity(&tab_id, "wait", "timeout");
            return Err(BrowserHostError::new(
                "browser_timeout",
                format!("browser_wait timed out after {timeout_ms}ms"),
            ));
        }

        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(remaining.min(Duration::from_millis(100))).await;
    }
}

/// `browser_storage`: `{ tab_id?, area: "local" | "session", action: "get" | "set" | "clear", key?, value? }`
pub(crate) async fn storage(
    service: &BrowserService,
    input: &Value,
) -> Result<Value, BrowserHostError> {
    service.ensure_tools()?;
    let tab_id = service.resolve_tab_id(extract_tab_id(input))?;
    let tab = service.get_tab(&tab_id)?;

    let area = input
        .get("area")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| {
            BrowserHostError::new(
                "browser_invalid",
                "storage requires `area` (\"local\" or \"session\")",
            )
        })?;
    let js_store = match area.as_str() {
        "local" => "window.localStorage",
        "session" => "window.sessionStorage",
        other => {
            return Err(BrowserHostError::new(
                "browser_invalid",
                format!("storage `area` must be \"local\" or \"session\", got {other:?}"),
            ));
        }
    };

    let action = input
        .get("action")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| {
            BrowserHostError::new(
                "browser_invalid",
                "storage requires `action` (\"get\", \"set\", or \"clear\")",
            )
        })?;
    let required_grant = match action.as_str() {
        "get" => GrantLevel::Read,
        "set" | "clear" => GrantLevel::Control,
        other => {
            return Err(BrowserHostError::new(
                "browser_invalid",
                format!("storage `action` must be \"get\", \"set\", or \"clear\", got {other:?}"),
            ));
        }
    };
    service.require_grant(&tab, required_grant, "storage")?;

    let key = input
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let value = input.get("value").map(|v| match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    });

    if action == "set" && (key.is_none() || value.is_none()) {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "storage action \"set\" requires both `key` and `value`",
        ));
    }

    let key_json = serde_json::to_string(&key).unwrap_or_else(|_| "null".to_owned());
    let val_json = serde_json::to_string(&value).unwrap_or_else(|_| "null".to_owned());
    let action_json = serde_json::to_string(&action).unwrap_or_else(|_| "\"get\"".to_owned());

    let script = format!(
        r#"(function(action, key, val) {{
  try {{
    var store = {js_store};
    if (!store) return JSON.stringify({{ ok: false, error: "storage unavailable" }});
    if (action === "get") {{
      if (key !== null) {{
        return JSON.stringify({{ ok: true, key: key, value: store.getItem(key) }});
      }}
      var entries = {{}};
      for (var i = 0; i < store.length; i++) {{
        var k = store.key(i);
        if (k !== null) entries[k] = store.getItem(k);
      }}
      return JSON.stringify({{ ok: true, entries: entries }});
    }}
    if (action === "set") {{
      store.setItem(key, val);
      return JSON.stringify({{ ok: true, key: key }});
    }}
    if (action === "clear") {{
      if (key !== null) {{
        store.removeItem(key);
      }} else {{
        store.clear();
      }}
      return JSON.stringify({{ ok: true, key: key }});
    }}
    return JSON.stringify({{ ok: false, error: "unknown action" }});
  }} catch (err) {{
    return JSON.stringify({{ ok: false, error: String(err) }});
  }}
}})({action_json}, {key_json}, {val_json})"#
    );

    let raw = service.native_handle().eval(&tab_id, &script).await?;
    let decoded = agent::decode_eval_result(&raw);
    let parsed: Value = serde_json::from_str(&decoded).map_err(|err| {
        BrowserHostError::new(
            "browser_read_failed",
            format!("storage eval response was not JSON: {err}"),
        )
    })?;
    if parsed.get("ok").and_then(Value::as_bool) == Some(false) {
        let err = parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("storage operation failed");
        return Err(BrowserHostError::new("browser_action_failed", err));
    }

    service.note_activity(&tab_id, "storage", "done");
    let mut response = json!({
        "tabId": tab_id,
        "area": area,
        "action": action,
        "ok": true,
    });
    if let (Some(out), Some(src)) = (response.as_object_mut(), parsed.as_object()) {
        for field in ["key", "value", "entries"] {
            if let Some(val) = src.get(field) {
                out.insert(field.to_owned(), val.clone());
            }
        }
    }
    Ok(response)
}

/// `browser_cookie`: `{ tab_id?, action: "list" | "get" | "set" | "clear", domain?, name?, value?, url? }`
pub(crate) async fn cookie(
    service: &BrowserService,
    input: &Value,
) -> Result<Value, BrowserHostError> {
    service.ensure_tools()?;
    let tab_id = service.resolve_tab_id(extract_tab_id(input))?;
    let tab = service.get_tab(&tab_id)?;

    let action = input
        .get("action")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| {
            BrowserHostError::new(
                "browser_invalid",
                "cookie requires `action` (\"list\", \"get\", \"set\", or \"clear\")",
            )
        })?;
    let required_grant = match action.as_str() {
        "list" | "get" => GrantLevel::Read,
        "set" | "clear" => GrantLevel::Control,
        other => {
            return Err(BrowserHostError::new(
                "browser_invalid",
                format!(
                    "cookie `action` must be \"list\", \"get\", \"set\", or \"clear\", got {other:?}"
                ),
            ));
        }
    };
    service.require_grant(&tab, required_grant, "cookie")?;

    let name = input
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let value = input
        .get("value")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let domain = input
        .get("domain")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let url_hint = input
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if action == "get" && name.is_none() {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "cookie action \"get\" requires `name`",
        ));
    }
    if action == "set" && (name.is_none() || value.is_none()) {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "cookie action \"set\" requires both `name` and `value`",
        ));
    }

    // Prefer the native Chromium `session.cookies` bridge when available (supports
    // HttpOnly, Secure, SameSite, and profile-scoped cookies without JS limitations).
    let effective_url = url_hint.as_deref().unwrap_or(tab.url.as_str());
    let native_req = json!({
        "action": action,
        "name": name,
        "value": value,
        "domain": domain,
        "url": effective_url,
    });
    if let Some(native_res) = service
        .native_handle()
        .cookies_op(&tab_id, native_req)
        .await?
    {
        if native_res.get("ok").and_then(Value::as_bool) == Some(false) {
            let err = native_res
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("cookie operation failed");
            return Err(BrowserHostError::new("browser_action_failed", err));
        }
        service.note_activity(&tab_id, "cookie", "done");
        let mut response = json!({
            "tabId": tab_id,
            "action": action,
            "ok": true,
            "source": "session",
            "url": native_res
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(effective_url),
        });
        if let (Some(out), Some(src)) = (response.as_object_mut(), native_res.as_object()) {
            for field in ["cookies", "name", "value", "cookie", "found", "cleared"] {
                if let Some(val) = src.get(field) {
                    out.insert(field.to_owned(), val.clone());
                }
            }
        }
        return Ok(response);
    }

    let action_json = serde_json::to_string(&action).unwrap_or_else(|_| "\"list\"".to_owned());
    let name_json = serde_json::to_string(&name).unwrap_or_else(|_| "null".to_owned());
    let value_json = serde_json::to_string(&value).unwrap_or_else(|_| "null".to_owned());
    let domain_json = serde_json::to_string(&domain).unwrap_or_else(|_| "null".to_owned());

    let script = format!(
        r#"(function(action, name, value, domain) {{
  try {{
    var host = String(location.hostname || "");
    function parseCookies() {{
      var raw = String(document.cookie || "");
      if (!raw.trim()) return [];
      return raw.split(";").map(function(part) {{
        var idx = part.indexOf("=");
        if (idx === -1) return {{ name: part.trim(), value: "", domain: host }};
        return {{
          name: part.slice(0, idx).trim(),
          value: part.slice(idx + 1).trim(),
          domain: host
        }};
      }}).filter(function(c) {{ return c.name.length > 0; }});
    }}
    if (action === "list") {{
      var list = parseCookies();
      if (domain) {{
        var d = domain.replace(/^\./, "").toLowerCase();
        list = list.filter(function(c) {{
          var ch = String(c.domain || "").toLowerCase();
          return ch === d || ch.endsWith("." + d);
        }});
      }}
      return JSON.stringify({{ ok: true, cookies: list, url: String(location.href || "") }});
    }}
    if (action === "get") {{
      var list = parseCookies();
      var found = list.find(function(c) {{ return c.name === name; }}) || null;
      return JSON.stringify({{ ok: true, name: name, found: found !== null, value: found ? found.value : null, url: String(location.href || "") }});
    }}
    if (action === "set") {{
      var cookieStr = encodeURIComponent(name) + "=" + encodeURIComponent(value) + "; path=/";
      if (domain) cookieStr += "; domain=" + domain;
      document.cookie = cookieStr;
      return JSON.stringify({{ ok: true, name: name, url: String(location.href || "") }});
    }}
    if (action === "clear") {{
      var targets = name ? [name] : parseCookies().map(function(c) {{ return c.name; }});
      for (var i = 0; i < targets.length; i++) {{
        var exp = targets[i] + "=; expires=Thu, 01 Jan 1970 00:00:00 GMT; path=/";
        if (domain) exp += "; domain=" + domain;
        document.cookie = exp;
      }}
      return JSON.stringify({{ ok: true, name: name, cleared: targets.length, url: String(location.href || "") }});
    }}
    return JSON.stringify({{ ok: false, error: "unknown action" }});
  }} catch (err) {{
    return JSON.stringify({{ ok: false, error: String(err) }});
  }}
}})({action_json}, {name_json}, {value_json}, {domain_json})"#
    );

    let raw = service.native_handle().eval(&tab_id, &script).await?;
    let decoded = agent::decode_eval_result(&raw);
    let parsed: Value = serde_json::from_str(&decoded).map_err(|err| {
        BrowserHostError::new(
            "browser_read_failed",
            format!("cookie eval response was not JSON: {err}"),
        )
    })?;
    if parsed.get("ok").and_then(Value::as_bool) == Some(false) {
        let err = parsed
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("cookie operation failed");
        return Err(BrowserHostError::new("browser_action_failed", err));
    }

    service.note_activity(&tab_id, "cookie", "done");
    let mut response = json!({
        "tabId": tab_id,
        "action": action,
        "ok": true,
        "url": url_hint.unwrap_or_else(|| {
            parsed
                .get("url")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&tab.url)
                .to_owned()
        }),
    });
    if let (Some(out), Some(src)) = (response.as_object_mut(), parsed.as_object()) {
        for field in ["cookies", "name", "value", "found", "cleared"] {
            if let Some(val) = src.get(field) {
                out.insert(field.to_owned(), val.clone());
            }
        }
    }
    Ok(response)
}

/// `browser_pdf`: `{ tab_id?, out_path? }`
pub(crate) async fn pdf(
    service: &BrowserService,
    input: &Value,
) -> Result<Value, BrowserHostError> {
    service.ensure_tools()?;
    let tab_id = service.resolve_tab_id(extract_tab_id(input))?;
    let tab = service.get_tab(&tab_id)?;
    service.require_grant(&tab, GrantLevel::Read, "pdf")?;

    let out_path = input
        .get("outPath")
        .or_else(|| input.get("out_path"))
        .or_else(|| input.get("out"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let pdf_bytes = if let Some(native_pdf) = service.native_handle().print_to_pdf(&tab_id).await? {
        native_pdf
    } else if let Ok(png_bytes) = service.native_handle().capture_png(&tab_id).await {
        build_pdf_from_png(&png_bytes).unwrap_or_else(|_| build_text_pdf(&tab.title, &tab.url))
    } else {
        build_text_pdf(&tab.title, &tab.url)
    };

    service.note_activity(&tab_id, "pdf", "done");

    if let Some(path_str) = out_path {
        let path = Path::new(&path_str);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|err| {
                BrowserHostError::new(
                    "browser_action_failed",
                    format!("failed to create PDF output directory: {err}"),
                )
            })?;
        }
        std::fs::write(path, &pdf_bytes).map_err(|err| {
            BrowserHostError::new(
                "browser_action_failed",
                format!("failed to write PDF to `{path_str}`: {err}"),
            )
        })?;
        Ok(json!({
            "tabId": tab_id,
            "ok": true,
            "outPath": path_str,
            "bytes": pdf_bytes.len(),
            "url": tab.url,
        }))
    } else {
        Ok(json!({
            "tabId": tab_id,
            "ok": true,
            "mime": "application/pdf",
            "bytes": pdf_bytes.len(),
            "data": BASE64.encode(&pdf_bytes),
            "url": tab.url,
        }))
    }
}

/// `browser_profile`: `{ action: "list" | "create" | "set" | "delete", name?, tab_id? }`
pub(crate) async fn profile(
    service: &BrowserService,
    input: &Value,
) -> Result<Value, BrowserHostError> {
    service.ensure_tools()?;
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .ok_or_else(|| {
            BrowserHostError::new(
                "browser_invalid",
                "profile requires `action` (\"list\", \"create\", \"set\", or \"delete\")",
            )
        })?;

    let name_or_id = input
        .get("name")
        .or_else(|| input.get("profileId"))
        .or_else(|| input.get("profile_id"))
        .or_else(|| input.get("label"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    match action.as_str() {
        "list" => {
            let settings = service.settings();
            Ok(json!({
                "ok": true,
                "profiles": settings.profiles,
                "activeProfile": settings.new_tab_profile,
                "newTabProfile": settings.new_tab_profile,
            }))
        }
        "create" => {
            let label = name_or_id.ok_or_else(|| {
                BrowserHostError::new("browser_invalid", "profile create requires `name`")
            })?;
            let mut settings = service.settings();
            let base_slug = slugify_profile_id(
                input
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(label.as_str()),
            );
            let mut candidate = base_slug.clone();
            let mut seq = 2usize;
            while settings.profiles.iter().any(|p| p.id == candidate) {
                candidate = format!("{base_slug}-{seq}");
                seq += 1;
            }
            let record = BrowserProfileRecord {
                id: candidate,
                label,
            };
            settings.profiles.push(record.clone());
            let saved = service.apply_settings(settings);
            Ok(json!({
                "ok": true,
                "created": true,
                "profile": record,
                "profiles": saved.profiles,
                "newTabProfile": saved.new_tab_profile,
            }))
        }
        "set" => {
            let target = name_or_id.ok_or_else(|| {
                BrowserHostError::new("browser_invalid", "profile set requires `name`")
            })?;
            let mut settings = service.settings();
            let matched_id = if target.eq_ignore_ascii_case("ephemeral") {
                "ephemeral".to_owned()
            } else {
                settings
                    .profiles
                    .iter()
                    .find(|p| p.id == target || p.label.eq_ignore_ascii_case(&target))
                    .map(|p| p.id.clone())
                    .ok_or_else(|| {
                        BrowserHostError::new(
                            "browser_invalid",
                            format!("browser profile `{target}` not found"),
                        )
                    })?
            };
            settings.new_tab_profile = matched_id.clone();
            let saved = service.apply_settings(settings);
            let updated_tab = if let Some(tab_id) = extract_tab_id(input) {
                service.set_tab_profile(tab_id, &matched_id)?;
                Some(tab_id.to_owned())
            } else {
                None
            };
            Ok(json!({
                "ok": true,
                "profileId": matched_id,
                "activeProfile": saved.new_tab_profile,
                "newTabProfile": saved.new_tab_profile,
                "tabId": updated_tab,
            }))
        }
        "delete" => {
            let target = name_or_id.ok_or_else(|| {
                BrowserHostError::new("browser_invalid", "profile delete requires `name`")
            })?;
            let mut settings = service.settings();
            let matched_id = settings
                .profiles
                .iter()
                .find(|p| p.id == target || p.label.eq_ignore_ascii_case(&target))
                .map(|p| p.id.clone())
                .ok_or_else(|| {
                    BrowserHostError::new(
                        "browser_invalid",
                        format!("browser profile `{target}` not found"),
                    )
                })?;
            if matched_id == "default" {
                return Err(BrowserHostError::new(
                    "browser_invalid",
                    "the default profile cannot be removed",
                ));
            }
            service.remove_tabs_for_profile(&matched_id).await;
            settings.profiles.retain(|p| p.id != matched_id);
            let saved = service.apply_settings(settings);
            service.native_handle().remove_profile(&matched_id).await?;
            let _ = service.userdata().remove_profile_data(&matched_id);
            Ok(json!({
                "ok": true,
                "deleted": true,
                "profileId": matched_id,
                "profiles": saved.profiles,
                "newTabProfile": saved.new_tab_profile,
            }))
        }
        other => Err(BrowserHostError::new(
            "browser_invalid",
            format!("profile `action` must be \"list\", \"create\", \"set\", or \"delete\", got {other:?}"),
        )),
    }
}

/// `browser_annotations`: `{ tab_id? }`
pub(crate) async fn annotations(
    service: &BrowserService,
    input: &Value,
) -> Result<Value, BrowserHostError> {
    service.ensure_tools()?;
    let tab_id = service.resolve_tab_id(extract_tab_id(input))?;
    let tab = service.get_tab(&tab_id)?;
    service.require_grant(&tab, GrantLevel::Read, "annotations")?;

    let mut collected = service.tab_annotations(&tab_id);

    let script = r#"(function() {
  try {
    var out = [];
    var raw = window.__dimoAnnotations || window.__codegAnnotations || [];
    if (Array.isArray(raw)) {
      for (var i = 0; i < raw.length; i++) out.push(raw[i]);
    }
    var nodes = document.querySelectorAll("[data-dimo-annotation]");
    for (var j = 0; j < nodes.length; j++) {
      var n = nodes[j];
      var rect = n.getBoundingClientRect ? n.getBoundingClientRect() : null;
      out.push({
        id: n.getAttribute("data-dimo-annotation-id") || ("dom-" + j),
        text: n.getAttribute("data-dimo-annotation") || String(n.textContent || "").trim(),
        selector: n.tagName ? n.tagName.toLowerCase() : "",
        rect: rect ? { x: rect.x, y: rect.y, width: rect.width, height: rect.height } : null
      });
    }
    return JSON.stringify({ annotations: out, url: String(location.href || ""), title: String(document.title || "") });
  } catch (err) {
    return JSON.stringify({ annotations: [], error: String(err) });
  }
})()"#;

    let mut page_url = tab.url.clone();
    let mut page_title = tab.title.clone();
    if let Ok(raw) = service.native_handle().eval(&tab_id, script).await {
        let decoded = agent::decode_eval_result(&raw);
        if let Ok(parsed) = serde_json::from_str::<Value>(&decoded) {
            if let Some(arr) = parsed.get("annotations").and_then(Value::as_array) {
                collected.extend(arr.iter().cloned());
            }
            if let Some(u) = parsed.get("url").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                page_url = u.to_owned();
            }
            if let Some(t) = parsed.get("title").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                page_title = t.to_owned();
            }
        }
    }

    service.note_activity(&tab_id, "annotations", "done");
    Ok(json!({
        "tabId": tab_id,
        "url": page_url,
        "title": page_title,
        "annotations": collected,
        "count": collected.len(),
    }))
}

fn guess_mime_type(file_name: &str) -> &'static str {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        Some("json") => "application/json",
        Some("txt" | "md" | "log") => "text/plain",
        Some("html" | "htm") => "text/html",
        Some("csv") => "text/csv",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

/// Encodes a PNG screenshot into a valid single-page PDF 1.4 document with an RGB image XObject.
fn build_pdf_from_png(png_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(png_bytes)
        .map_err(|err| format!("failed to decode PNG for PDF export: {err}"))?;
    let rgb = img.to_rgb8();
    let (width, height) = rgb.dimensions();
    if width == 0 || height == 0 {
        return Err("empty image dimensions".to_owned());
    }
    let raw_rgb = rgb.into_raw();

    // Scale page dimensions in points (72 pt/in) capped to reasonable letter/screen proportions.
    let page_w = f64::from(width).min(1440.0);
    let page_h = page_w * (f64::from(height) / f64::from(width));

    let content_stream = format!("q\n{page_w:.2} 0 0 {page_h:.2} 0 0 cm\n/Im0 Do\nQ\n");

    let mut pdf = Vec::new();
    let mut offsets = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    // 1: Catalog
    offsets.push(pdf.len());
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    // 2: Pages
    offsets.push(pdf.len());
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");

    // 3: Page
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!(
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.2} {page_h:.2}] \
             /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>\nendobj\n"
        )
        .as_bytes(),
    );

    // 4: Image XObject
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!(
            "4 0 obj\n<< /Type /XObject /Subtype /Image /Width {width} /Height {height} \
             /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {} >>\nstream\n",
            raw_rgb.len()
        )
        .as_bytes(),
    );
    pdf.extend_from_slice(&raw_rgb);
    pdf.extend_from_slice(b"\nendstream\nendobj\n");

    // 5: Page Content Stream
    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{content_stream}endstream\nendobj\n",
            content_stream.len()
        )
        .as_bytes(),
    );

    write_pdf_trailer(&mut pdf, &offsets);
    Ok(pdf)
}

/// Fallback minimal valid PDF 1.4 text document containing the page title and URL.
fn build_text_pdf(title: &str, url: &str) -> Vec<u8> {
    let escape = |s: &str| {
        s.chars()
            .filter(|c| c.is_ascii() && !c.is_ascii_control())
            .map(|c| match c {
                '\\' => "\\\\".to_owned(),
                '(' => "\\(".to_owned(),
                ')' => "\\)".to_owned(),
                other => other.to_string(),
            })
            .collect::<String>()
    };
    let line1 = escape(if title.trim().is_empty() { "Browser Page" } else { title });
    let line2 = escape(url);
    let content = format!(
        "BT\n/F1 14 Tf\n50 740 Td\n({line1}) Tj\n0 -22 Td\n/F1 10 Tf\n({line2}) Tj\nET\n"
    );

    let mut pdf = Vec::new();
    let mut offsets = Vec::new();
    pdf.extend_from_slice(b"%PDF-1.4\n");

    offsets.push(pdf.len());
    pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    offsets.push(pdf.len());
    pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");

    offsets.push(pdf.len());
    pdf.extend_from_slice(
        b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n",
    );

    offsets.push(pdf.len());
    pdf.extend_from_slice(
        b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    );

    offsets.push(pdf.len());
    pdf.extend_from_slice(
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{content}endstream\nendobj\n",
            content.len()
        )
        .as_bytes(),
    );

    write_pdf_trailer(&mut pdf, &offsets);
    pdf
}

fn write_pdf_trailer(pdf: &mut Vec<u8>, offsets: &[usize]) {
    let xref_offset = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", offsets.len() + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            offsets.len() + 1
        )
        .as_bytes(),
    );
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use serde_json::{Value, json};

    use crate::{
        BrowserBounds, BrowserHostError, BrowserService, BrowserSettings, EvalApprovalMode,
        NativeTabs, dispatch,
    };

    use super::url_matches_expected;

    struct DeepeningMockNative {
        url: Mutex<String>,
        eval_log: Mutex<Vec<String>>,
        notifications: Mutex<Vec<Value>>,
        png: Option<Vec<u8>>,
    }

    impl DeepeningMockNative {
        fn new(url: &str) -> Self {
            const VALID_1X1_PNG: &[u8] = &[
                0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
                0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
                0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
                0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
                0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
            ];
            Self {
                url: Mutex::new(url.to_owned()),
                eval_log: Mutex::new(Vec::new()),
                notifications: Mutex::new(Vec::new()),
                png: Some(VALID_1X1_PNG.to_vec()),
            }
        }
    }

    #[async_trait]
    impl NativeTabs for DeepeningMockNative {
        async fn open(
            &self,
            _tab_id: &str,
            url: &str,
            _bounds: &BrowserBounds,
            _profile_id: &str,
        ) -> Result<(), BrowserHostError> {
            *self.url.lock().unwrap() = url.to_owned();
            Ok(())
        }
        async fn navigate(&self, _tab_id: &str, url: &str) -> Result<(), BrowserHostError> {
            *self.url.lock().unwrap() = url.to_owned();
            Ok(())
        }
        async fn close(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn set_bounds(
            &self,
            _tab_id: &str,
            _bounds: &BrowserBounds,
        ) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn eval(&self, _tab_id: &str, expression: &str) -> Result<String, BrowserHostError> {
            self.eval_log.lock().unwrap().push(expression.to_owned());
            let current = self.url.lock().unwrap().clone();
            if expression.contains(".act(") {
                return Ok(json!({ "ok": true, "url": current }).to_string());
            }
            if expression.contains("DataTransfer") {
                return Ok(json!({ "ok": true, "count": 1, "url": current }).to_string());
            }
            if expression.contains("__dimoDialogState") {
                return Ok(json!({ "ok": true, "lastDialog": null }).to_string());
            }
            if expression.contains("selectorMatched") {
                return Ok(json!({
                    "selectorMatched": true,
                    "textMatched": true,
                    "readyState": "complete",
                    "url": current,
                })
                .to_string());
            }
            if expression.contains("localStorage") || expression.contains("sessionStorage") {
                return Ok(json!({ "ok": true, "key": "theme", "value": "dark" }).to_string());
            }
            if expression.contains("document.cookie") {
                return Ok(json!({
                    "ok": true,
                    "cookies": [{ "name": "sid", "value": "abc", "domain": "example.test" }],
                    "url": current,
                })
                .to_string());
            }
            if expression.contains("__dimoAnnotations") {
                return Ok(json!({
                    "annotations": [{ "id": "a1", "text": "check header" }],
                    "url": current,
                    "title": "Example",
                })
                .to_string());
            }
            Ok(json!({ "ok": true, "kind": "string", "value": "42" }).to_string())
        }
        async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
            Ok(self.url.lock().unwrap().clone())
        }
        async fn go_back(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn go_forward(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn reload(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn set_zoom(&self, _tab_id: &str, _factor: f64) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn open_devtools(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn set_device(&self, _tab_id: &str, _device: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn inject(&self, _tab_id: &str, _script: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn capture_png(&self, _tab_id: &str) -> Result<Vec<u8>, BrowserHostError> {
            self.png.clone().ok_or_else(|| {
                BrowserHostError::new("browser_unavailable", "no png")
            })
        }
        fn notify(&self, payload: Value) {
            self.notifications.lock().unwrap().push(payload);
        }
    }

    #[test]
    fn expect_url_exact_and_prefix_matching() {
        assert!(url_matches_expected(
            "https://example.test/app/settings",
            "https://example.test/app/settings"
        ));
        assert!(url_matches_expected(
            "https://example.test/app/settings?tab=1",
            "https://example.test/app"
        ));
        assert!(url_matches_expected(
            "https://example.test",
            "https://example.test/"
        ));
        assert!(!url_matches_expected(
            "https://evil.test/phish",
            "https://example.test/"
        ));
    }

    #[tokio::test]
    async fn expect_url_guard_rejects_mismatched_act_eval_and_upload() {
        let native = Arc::new(DeepeningMockNative::new("https://example.test/dashboard"));
        let service = BrowserService::new(native, true);
        service.apply_settings(BrowserSettings {
            eval_approval: EvalApprovalMode::Silent,
            ..Default::default()
        });
        let tab = dispatch(
            &service,
            "dimo.browser",
            "tab.create",
            json!({ "url": "https://example.test/dashboard", "waitForLoad": false }),
        )
        .await
        .expect("create tab");
        let tab_id = tab["tabId"].as_str().unwrap().to_owned();

        // Matching prefix succeeds on act.
        let ok_act = dispatch(
            &service,
            "dimo.browser",
            "act",
            json!({
                "tab_id": tab_id,
                "kind": "click",
                "generation": "doc.1.1.0",
                "ref": "e1",
                "expect_url": "https://example.test/"
            }),
        )
        .await
        .expect("matching prefix");
        assert_eq!(ok_act["ok"], true);

        // Mismatched expectUrl fails with browser_url_mismatch.
        let err_act = dispatch(
            &service,
            "dimo.browser",
            "act",
            json!({
                "tabId": tab_id,
                "kind": "type",
                "generation": "doc.1.1.0",
                "ref": "e2",
                "text": "hi",
                "expectUrl": "https://other.test/login"
            }),
        )
        .await
        .expect_err("must reject mismatch");
        assert_eq!(err_act.code(), "browser_url_mismatch");

        // Mismatched expect_url fails on eval.run.
        let err_eval = dispatch(
            &service,
            "dimo.browser",
            "eval.run",
            json!({
                "tab_id": tab_id,
                "code": "1+1",
                "expect_url": "https://other.test/"
            }),
        )
        .await
        .expect_err("must reject mismatch on eval");
        assert_eq!(err_eval.code(), "browser_url_mismatch");

        // Mismatched expect_url fails on browser_upload.
        let tmp = tempfile::NamedTempFile::new().expect("tmp");
        std::fs::write(tmp.path(), b"hello").expect("write");
        let err_upload = dispatch(
            &service,
            "dimo.browser",
            "browser_upload",
            json!({
                "tab_id": tab_id,
                "ref": "e3",
                "files": [tmp.path().to_string_lossy()],
                "expect_url": "https://other.test/"
            }),
        )
        .await
        .expect_err("must reject mismatch on upload");
        assert_eq!(err_upload.code(), "browser_url_mismatch");
    }

    #[tokio::test]
    async fn all_eight_deepened_browser_operations_work_through_dispatch() {
        let native = Arc::new(DeepeningMockNative::new("https://example.test/form"));
        let service = BrowserService::new(native.clone(), true);
        let tab = dispatch(
            &service,
            "dimo.browser",
            "tab.create",
            json!({ "url": "https://example.test/form", "waitForLoad": false }),
        )
        .await
        .expect("open");
        let tab_id = tab["tabId"].as_str().unwrap().to_owned();
        service.commit_url(&tab_id, "https://example.test/form");

        // 1. browser_upload
        let tmp = tempfile::NamedTempFile::new().expect("tmp");
        std::fs::write(tmp.path(), b"sample-file-content").expect("write");
        let uploaded = dispatch(
            &service,
            "dimo.browser",
            "browser_upload",
            json!({
                "tab_id": tab_id,
                "ref": "e1",
                "files": [tmp.path().to_string_lossy()],
                "expect_url": "https://example.test/"
            }),
        )
        .await
        .expect("upload");
        assert_eq!(uploaded["ok"], true);
        assert_eq!(uploaded["files"].as_array().unwrap().len(), 1);

        // 2. browser_dialog
        let dialog = dispatch(
            &service,
            "dimo.browser",
            "browser_dialog",
            json!({ "tab_id": tab_id, "action": "accept", "text": "confirmed" }),
        )
        .await
        .expect("dialog");
        assert_eq!(dialog["ok"], true);
        assert_eq!(dialog["action"], "accept");

        // 3. browser_wait
        let waited = dispatch(
            &service,
            "dimo.browser",
            "browser_wait",
            json!({
                "tab_id": tab_id,
                "selector": "#submit",
                "text": "Submit",
                "url": "https://example.test/",
                "idle": true,
                "timeout_ms": 2000
            }),
        )
        .await
        .expect("wait");
        assert_eq!(waited["matched"], true);

        // 4. browser_storage
        let storage = dispatch(
            &service,
            "dimo.browser",
            "browser_storage",
            json!({ "tab_id": tab_id, "area": "local", "action": "get", "key": "theme" }),
        )
        .await
        .expect("storage");
        assert_eq!(storage["value"], "dark");

        // 5. browser_cookie
        let cookie = dispatch(
            &service,
            "dimo.browser",
            "browser_cookie",
            json!({ "tab_id": tab_id, "action": "list" }),
        )
        .await
        .expect("cookie");
        assert_eq!(cookie["cookies"][0]["name"], "sid");

        // 6. browser_pdf (to disk and inline base64)
        let pdf_dir = tempfile::tempdir().expect("pdf dir");
        let pdf_path = pdf_dir.path().join("out.pdf");
        let pdf = dispatch(
            &service,
            "dimo.browser",
            "browser_pdf",
            json!({ "tab_id": tab_id, "out_path": pdf_path.to_string_lossy() }),
        )
        .await
        .expect("pdf");
        assert_eq!(pdf["ok"], true);
        let written = std::fs::read(&pdf_path).expect("read pdf");
        assert!(written.starts_with(b"%PDF-1.4"));
        assert!(written.ends_with(b"%%EOF\n"));

        // 7. browser_profile (create -> list -> set -> delete)
        let created = dispatch(
            &service,
            "dimo.browser",
            "browser_profile",
            json!({ "action": "create", "name": "Work" }),
        )
        .await
        .expect("create profile");
        assert_eq!(created["profile"]["id"], "work");
        let set_res = dispatch(
            &service,
            "dimo.browser",
            "browser_profile",
            json!({ "action": "set", "name": "work", "tab_id": tab_id }),
        )
        .await
        .expect("set profile");
        assert_eq!(set_res["profileId"], "work");
        let deleted = dispatch(
            &service,
            "dimo.browser",
            "browser_profile",
            json!({ "action": "delete", "name": "work" }),
        )
        .await
        .expect("delete profile");
        assert_eq!(deleted["deleted"], true);

        // 8. browser_annotations (reopen tab since profile delete closed the work tab)
        let tab2 = dispatch(
            &service,
            "dimo.browser",
            "tab.create",
            json!({ "url": "https://example.test/form", "waitForLoad": false }),
        )
        .await
        .expect("reopen");
        let tab2_id = tab2["tabId"].as_str().unwrap().to_owned();
        service.push_tab_annotation(&tab2_id, json!({ "id": "host-1", "text": "pin note" }));
        let ann = dispatch(
            &service,
            "dimo.browser",
            "browser_annotations",
            json!({ "tab_id": tab2_id }),
        )
        .await
        .expect("annotations");
        assert_eq!(ann["count"], 2);
    }
}
