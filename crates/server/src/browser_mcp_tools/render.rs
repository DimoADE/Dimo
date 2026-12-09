//! Markdown and multimodal content renderers for built-in `browser_*` MCP tool outputs.

use serde_json::{Value, json};

pub(super) fn format_tool_output(tool_name: &str, result: &Value) -> Result<Vec<Value>, String> {
    match tool_name {
        "browser_list_tabs" => Ok(render_tabs_result(result)),
        "browser_open_tab" => Ok(render_tab_op_result("opened", result)),
        "browser_navigate" => Ok(render_tab_op_result("navigated", result)),
        "browser_close_tab" => Ok(render_tab_op_result("closed", result)),
        "browser_snapshot" => Ok(render_snapshot_result(result)),
        "browser_console_messages" => Ok(render_console_result(result)),
        "browser_screenshot" => Ok(render_capture_result(result)),
        "browser_prefer" => Ok(render_prefer_result(result)),
        "browser_click" => render_act_result("click", result),
        "browser_hover" => render_act_result("hover", result),
        "browser_type" => render_act_result("type", result),
        "browser_press_key" => render_act_result("press", result),
        "browser_select_option" => render_act_result("select", result),
        "browser_eval" => Ok(render_eval_result(result)),
        _ => Ok(vec![json!({ "type": "text", "text": result.to_string() })]),
    }
}

fn render_tabs_result(result: &Value) -> Vec<Value> {
    let tabs = result
        .get("tabs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut lines = vec![format!("### Open tabs ({})", tabs.len())];
    if tabs.is_empty() {
        lines.push("(no built-in browser tabs are open)".to_owned());
    } else {
        for tab in &tabs {
            let tab_id = tab.get("tabId").and_then(Value::as_str).unwrap_or("");
            let share = tab
                .pointer("/grant/level")
                .and_then(Value::as_str)
                .unwrap_or("not shared");
            let state = if tab.get("loading").and_then(Value::as_bool) == Some(true) {
                "loading"
            } else {
                "ready"
            };
            let title = tab
                .get("title")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .map(|t| serde_json::to_string(t).unwrap_or_else(|_| format!("\"{t}\"")))
                .unwrap_or_else(|| "\"(untitled)\"".to_owned());
            let url = tab.get("url").and_then(Value::as_str).unwrap_or("");
            lines.push(format!("- `{tab_id}` [{share}, {state}] {title} — {url}"));
        }
    }
    lines.push(String::new());
    lines.push("```json".to_owned());
    lines.push(result.to_string());
    lines.push("```".to_owned());
    vec![json!({ "type": "text", "text": lines.join("\n") })]
}

fn render_tab_op_result(verb: &str, result: &Value) -> Vec<Value> {
    if let (Some(tab_id), Some(url)) = (
        result.get("tabId").and_then(Value::as_str),
        result.get("url").and_then(Value::as_str),
    ) {
        let share = result
            .pointer("/grant/level")
            .and_then(Value::as_str)
            .unwrap_or("not shared");
        let state = if result.get("loading").and_then(Value::as_bool) == Some(true) {
            "loading"
        } else {
            "ready"
        };
        let title = result
            .get("title")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .unwrap_or("(untitled)");
        let profile = result
            .get("profileId")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .unwrap_or("default");
        let text = format!(
            "### Tab {verb}\n- Tab: `{tab_id}` [{share}, {state}]\n- URL: {url}\n- Title: {title}\n- Profile: `{profile}`\n\n```json\n{}\n```",
            result
        );
        return vec![json!({ "type": "text", "text": text })];
    }
    vec![json!({ "type": "text", "text": result.to_string() })]
}

fn render_snapshot_result(result: &Value) -> Vec<Value> {
    let tab_id = result.get("tabId").and_then(Value::as_str).unwrap_or("");
    let url = result.get("url").and_then(Value::as_str).unwrap_or("");
    let title = result
        .get("title")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .unwrap_or("(untitled)");
    let generation = result
        .get("generation")
        .and_then(Value::as_str)
        .unwrap_or("");
    let vp_w = result
        .pointer("/viewport/width")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let vp_h = result
        .pointer("/viewport/height")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let dpr = result
        .pointer("/viewport/dpr")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    let refs_count = result
        .get("refsCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let truncated_note = if result.get("truncated").and_then(Value::as_bool) == Some(true) {
        " (tree truncated to budget)"
    } else {
        ""
    };
    let tree = result
        .get("snapshot")
        .or_else(|| result.get("tree"))
        .and_then(Value::as_str)
        .unwrap_or("(empty document)")
        .trim_end();
    let meta = json!({
        "tabId": result.get("tabId"),
        "generation": result.get("generation"),
        "url": result.get("url"),
        "title": result.get("title"),
        "viewport": result.get("viewport"),
        "refsCount": result.get("refsCount"),
        "truncated": result.get("truncated"),
    });
    let text = format!(
        "### Page\n- Tab: `{tab_id}`\n- URL: {url}\n- Title: {title}\n- Generation: `{generation}` (pass this to click / hover / type / press_key / select_option / screenshot)\n- Viewport: {vp_w}x{vp_h} (dpr {dpr})\n- Interactive refs: {refs_count}{truncated_note}\n\n### Accessibility tree\n```text\n{tree}\n```\n\n```json\n{meta}\n```"
    );
    vec![json!({ "type": "text", "text": text })]
}

fn render_console_result(result: &Value) -> Vec<Value> {
    let entries = result
        .get("entries")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let url = result.get("url").and_then(Value::as_str).unwrap_or("");
    let next_seq = result.get("nextSeq").and_then(Value::as_u64).unwrap_or(0);
    let dropped = result.get("dropped").and_then(Value::as_u64).unwrap_or(0);
    let cross_origin_dropped = result
        .get("crossOriginDropped")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let plural = if entries.len() == 1 { "" } else { "s" };
    let mut lines = vec![
        format!("### Console ({} message{plural})", entries.len()),
        format!("- URL: {url}"),
        format!("- Next cursor: `{next_seq}` (pass as `since` to read only newer messages)"),
    ];
    if dropped > 0 {
        lines.push(format!(
            "- Note: {dropped} older message(s) were evicted from the ring buffer"
        ));
    }
    if cross_origin_dropped > 0 {
        lines.push(format!(
            "- Note: {cross_origin_dropped} cross-origin frame message(s) were redacted"
        ));
    }
    lines.push(String::new());
    if entries.is_empty() {
        lines.push("(no matching console messages)".to_owned());
    } else {
        lines.push("```text".to_owned());
        for entry in &entries {
            let source = entry.get("source").and_then(Value::as_str).unwrap_or("");
            let tag = match source {
                "pageerror" => "pageerror",
                "unhandledrejection" => "rejection",
                _ => entry.get("level").and_then(Value::as_str).unwrap_or("log"),
            };
            let entry_url = entry.get("url").and_then(Value::as_str).unwrap_or("");
            let where_str = if !entry_url.is_empty() {
                if let Some(line) = entry.get("line").and_then(Value::as_u64) {
                    format!(" ({entry_url}:{line})")
                } else {
                    format!(" ({entry_url})")
                }
            } else {
                String::new()
            };
            let seq = entry.get("seq").and_then(Value::as_u64).unwrap_or(0);
            let msg = entry.get("text").and_then(Value::as_str).unwrap_or("");
            lines.push(format!("#{seq} [{tag}]{where_str} {msg}"));
        }
        lines.push("```".to_owned());
    }
    lines.push(String::new());
    lines.push("```json".to_owned());
    lines.push(result.to_string());
    lines.push("```".to_owned());
    vec![json!({ "type": "text", "text": lines.join("\n") })]
}

fn render_capture_result(result: &Value) -> Vec<Value> {
    let scope = result
        .get("target")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| format!("ref={s}"))
        .unwrap_or_else(|| "viewport".to_owned());
    let width = result.get("width").and_then(Value::as_u64).unwrap_or(0);
    let height = result.get("height").and_then(Value::as_u64).unwrap_or(0);
    let mime = result
        .get("mime")
        .and_then(Value::as_str)
        .unwrap_or("image/png");
    let url = result.get("url").and_then(Value::as_str).unwrap_or("");
    let timestamps = result
        .get("timestampsMs")
        .or_else(|| result.get("timestamps_ms"))
        .and_then(Value::as_array);
    let frames_count = result
        .get("framesCount")
        .or_else(|| result.get("frames_count"))
        .and_then(Value::as_u64)
        .unwrap_or_else(|| timestamps.map(|arr| arr.len() as u64).unwrap_or(1));

    let mut lines = vec![
        format!("### Screenshot ({scope}, {width}x{height}, {mime})"),
        format!("- URL: {url}"),
    ];
    if frames_count > 1 || timestamps.is_some_and(|arr| !arr.is_empty()) {
        let over_ms = result
            .get("overMs")
            .or_else(|| result.get("over_ms"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let every_ms = result
            .get("everyMs")
            .or_else(|| result.get("every_ms"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let ts_formatted = timestamps
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_u64)
                    .map(|t| format!("{t}ms"))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let grid = match (
            result.get("columns").and_then(Value::as_u64),
            result.get("rows").and_then(Value::as_u64),
        ) {
            (Some(c), Some(r)) => format!(", grid={c}x{r}"),
            _ => String::new(),
        };
        lines.push(format!(
            "- Contact sheet: frames={frames_count}, over={over_ms}ms, every={every_ms}ms, timestamps=[{ts_formatted}]{grid}"
        ));
    }

    let mut blocks = vec![json!({ "type": "text", "text": lines.join("\n") })];
    if let Some(data) = result
        .get("data")
        .and_then(Value::as_str)
        .filter(|d| !d.is_empty())
    {
        blocks.push(json!({
            "type": "image",
            "data": data,
            "mimeType": mime,
        }));
    }
    blocks
}

fn render_prefer_result(result: &Value) -> Vec<Value> {
    let tab_id = result.get("tabId").and_then(Value::as_str).unwrap_or("");
    let reduced_motion = result
        .get("reducedMotion")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let color_scheme = result
        .get("colorScheme")
        .and_then(Value::as_str)
        .unwrap_or("no-preference");
    let text = format!(
        "### Browser preferences applied\n- Tab: `{tab_id}`\n- Reduced motion: `{reduced_motion}`\n- Color scheme: `{color_scheme}`\n\n```json\n{}\n```",
        result
    );
    vec![json!({ "type": "text", "text": text })]
}

fn render_act_result(verb: &str, result: &Value) -> Result<Vec<Value>, String> {
    if result.get("ok").and_then(Value::as_bool) != Some(true) {
        if let Some(err) = result.get("error").and_then(Value::as_str) {
            return Err(format!("browser_act_failed: {err}"));
        }
        return Err(format!("browser_{verb}_failed"));
    }
    let scroll_note = result
        .get("scrolled")
        .filter(|v| v.is_object())
        .map(|s| {
            let by = s.get("by").and_then(Value::as_i64).unwrap_or(0);
            let top = s.get("top").and_then(Value::as_i64).unwrap_or(0);
            let max = s.get("max").and_then(Value::as_i64).unwrap_or(0);
            format!(" (scrolled by={by}, top={top}/{max})")
        })
        .unwrap_or_default();
    let fidelity = result
        .get("fidelity")
        .and_then(Value::as_str)
        .unwrap_or("synthetic");
    let url = result.get("url").and_then(Value::as_str).unwrap_or("");
    let text = format!("{verb}: ok [{fidelity}]{scroll_note} — {url}\n\n```json\n{result}\n```");
    Ok(vec![json!({ "type": "text", "text": text })])
}

pub(super) fn render_eval_result(result: &Value) -> Vec<Value> {
    let tab_id = result.get("tabId").and_then(Value::as_str).unwrap_or("");
    let inner = result.get("result").unwrap_or(result);
    let kind = inner.get("kind").and_then(Value::as_str).unwrap_or("unknown");
    let url = inner.get("url").and_then(Value::as_str).unwrap_or("");
    let truncated = inner
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let value_str = inner
        .get("value")
        .map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .unwrap_or_else(|| "undefined".to_owned());
    let truncated_note = if truncated { " (truncated)" } else { "" };
    let text = format!(
        "### Eval result\n- Tab: `{tab_id}`\n- URL: {url}\n- Kind: `{kind}`{truncated_note}\n- Value: {value_str}\n\n```json\n{}\n```",
        result
    );
    vec![json!({ "type": "text", "text": text })]
}
