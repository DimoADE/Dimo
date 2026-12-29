use super::*;

// ============= Claude Sessions Scanning =============

pub(super) fn parse_claude_session(path: &Path) -> Result<Option<VendorLogUsage>, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };

    let reader = BufReader::new(file);
    let mut usage = ProjectUsageTokenCounts::default();
    let mut total_cost = 0.0;
    let mut has_cost = false;
    let mut turns = 0_i64;
    let mut model = String::new();
    let mut first_timestamp = 0_i64;
    let mut summary: Option<String> = None;
    let mut session_id = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();

    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => continue,
        };
        if line.len() > 512_000 {
            continue;
        }
        if first_timestamp != 0 && !session_id.is_empty() {
            let needs_summary = summary.is_none() && line.contains("\"summary\"");
            let maybe_assistant =
                line.contains("\"assistant\"") && (model.is_empty() || line.contains("\"usage\""));
            if !needs_summary && !maybe_assistant {
                continue;
            }
        }

        let value = match serde_json::from_str::<Value>(&line) {
            Ok(value) => value,
            Err(_) => continue,
        };

        if first_timestamp == 0 {
            first_timestamp = read_claude_timestamp(&value).unwrap_or(0);
        }
        if session_id.is_empty()
            && let Some(id) = string_at(&value, &["sessionId", "session_id"])
        {
            session_id = id;
        }

        let entry_type = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
        if summary.is_none()
            && entry_type == "summary"
            && let Some(text) = value.get("summary").and_then(|v| v.as_str())
        {
            summary = truncate_summary(text);
        }

        if entry_type != "assistant" {
            continue;
        }

        let Some(message) = value.get("message").and_then(|v| v.as_object()) else {
            continue;
        };

        let message_model = message.get("model").and_then(|v| v.as_str());
        if model.is_empty()
            && let Some(message_model) = message_model.and_then(concrete_model_id)
        {
            model = message_model;
        }

        let Some(usage_map) = message.get("usage").and_then(|v| v.as_object()) else {
            continue;
        };

        let input_tokens = read_i64(usage_map, &["input_tokens"]);
        let output_tokens = read_i64(usage_map, &["output_tokens"]);
        let cache_write_tokens = read_i64(usage_map, &["cache_creation_input_tokens"]);
        let cache_read_tokens = read_i64(usage_map, &["cache_read_input_tokens"]);

        if input_tokens == 0
            && output_tokens == 0
            && cache_write_tokens == 0
            && cache_read_tokens == 0
        {
            continue;
        }
        turns += 1;

        let message_usage = ProjectUsageTokenCounts {
            input_tokens: Some(input_tokens),
            output_tokens: Some(output_tokens),
            cache_write_tokens: Some(cache_write_tokens),
            cache_read_tokens: Some(cache_read_tokens),
            total_tokens: Some(
                input_tokens + output_tokens + cache_write_tokens + cache_read_tokens,
            ),
        };

        add_optional_i64(&mut usage.input_tokens, message_usage.input_tokens);
        add_optional_i64(&mut usage.output_tokens, message_usage.output_tokens);
        add_optional_i64(
            &mut usage.cache_write_tokens,
            message_usage.cache_write_tokens,
        );
        add_optional_i64(
            &mut usage.cache_read_tokens,
            message_usage.cache_read_tokens,
        );

        let pricing_model = message_model.unwrap_or(if model.is_empty() {
            "claude"
        } else {
            model.as_str()
        });
        if let Some(cost) = calculate_usage_cost(&message_usage, claude_cost_rates(pricing_model)) {
            total_cost += cost;
            has_cost = true;
        }
    }

    usage.total_tokens = match (
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_write_tokens,
        usage.cache_read_tokens,
    ) {
        (Some(input), Some(output), cache_write, cache_read) => {
            Some(input + output + cache_write.unwrap_or(0) + cache_read.unwrap_or(0))
        }
        _ => None,
    };

    if usage.total_tokens.unwrap_or(0) == 0 {
        return Ok(None);
    }

    let timestamp = if first_timestamp > 0 {
        first_timestamp
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    };

    Ok(Some(VendorLogUsage {
        external_session_id: session_id,
        timestamp,
        model,
        tokens: usage,
        cost: has_cost.then_some(total_cost),
        summary,
        provider: "claude".to_string(),
        turns: Some(turns),
    }))
}

// ============= Incremental vendor log scan =============

/// Walk vendor jsonl trees and parse only files whose mtime or size changed.
pub fn scan_changed_vendor_logs(
    roots: &VendorLogRoots,
    known: &HashMap<String, (i64, i64)>,
) -> VendorLogScan {
    let mut scan = VendorLogScan::default();

    match collect_claude_files(roots.claude_projects.as_deref()) {
        Ok(files) => {
            scan_provider_files("claude", &files, known, parse_claude_session, &mut scan);
            scan.successful_providers.push("claude".to_string());
        }
        Err(error) => {
            scan.provider_status.push(ProjectUsageProviderStatus {
                provider: "claude".to_string(),
                success: false,
                error: Some(error),
                sessions_scanned: 0,
            });
        }
    }

    match collect_codex_files(roots.codex_sessions.as_deref()) {
        Ok(files) => {
            scan_provider_files("codex", &files, known, parse_codex_session, &mut scan);
            scan.successful_providers.push("codex".to_string());
        }
        Err(error) => {
            scan.provider_status.push(ProjectUsageProviderStatus {
                provider: "codex".to_string(),
                success: false,
                error: Some(error),
                sessions_scanned: 0,
            });
        }
    }

    match collect_grok_files(roots.grok_sessions.as_deref()) {
        Ok(files) => {
            scan_provider_files("grok", &files, known, parse_grok_session, &mut scan);
            scan.successful_providers.push("grok".to_string());
        }
        Err(error) => {
            scan.provider_status.push(ProjectUsageProviderStatus {
                provider: "grok".to_string(),
                success: false,
                error: Some(error),
                sessions_scanned: 0,
            });
        }
    }

    scan_extra_provider(
        "acp",
        roots.acp_transcripts.as_deref(),
        known,
        collect_jsonl_tree,
        native_token_usage::parse_acp_transcript,
        &mut scan,
    );
    scan_extra_provider(
        "kimi_code",
        roots.kimi_sessions.as_deref(),
        known,
        collect_kimi_wires,
        native_token_usage::parse_kimi_wire,
        &mut scan,
    );
    scan_extra_provider(
        "qoder",
        roots.qoder_projects.as_deref(),
        known,
        collect_jsonl_tree,
        native_token_usage::parse_qoder_session,
        &mut scan,
    );
    scan_extra_provider(
        "codebuddy",
        roots.codebuddy_projects.as_deref(),
        known,
        collect_jsonl_tree,
        native_token_usage::parse_codebuddy_session,
        &mut scan,
    );
    scan_extra_provider(
        "muse_code",
        roots.muse_sessions.as_deref(),
        known,
        collect_jsonl_tree,
        native_token_usage::parse_muse_session,
        &mut scan,
    );

    for provider in &scan.successful_providers {
        let sessions_scanned = scan
            .updates
            .iter()
            .filter(|update| update.provider == *provider && update.session.is_some())
            .count() as i64;
        scan.provider_status.push(ProjectUsageProviderStatus {
            provider: provider.clone(),
            success: true,
            error: None,
            sessions_scanned,
        });
    }

    scan
}

pub(super) fn scan_extra_provider(
    provider: &str,
    root: Option<&Path>,
    known: &HashMap<String, (i64, i64)>,
    collect: fn(Option<&Path>) -> Result<Vec<PathBuf>, String>,
    parse: fn(&Path) -> Result<Option<VendorLogUsage>, String>,
    scan: &mut VendorLogScan,
) {
    match collect(root) {
        Ok(files) => {
            scan_provider_files(provider, &files, known, parse, scan);
            scan.successful_providers.push(provider.to_string());
        }
        Err(error) => {
            scan.provider_status.push(ProjectUsageProviderStatus {
                provider: provider.to_string(),
                success: false,
                error: Some(error),
                sessions_scanned: 0,
            });
        }
    }
}

pub(super) fn collect_jsonl_tree(root: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let Some(root) = root.filter(|dir| dir.exists()) else {
        return Ok(Vec::new());
    };
    let mut files = Vec::new();
    walk_jsonl(root, &mut files);
    Ok(files)
}

pub(super) fn entry_is_dir(entry: &fs::DirEntry, path: &Path) -> bool {
    match entry.file_type() {
        Ok(ft) if ft.is_dir() => true,
        Ok(ft) if ft.is_symlink() => path.is_dir(),
        Ok(_) => false,
        Err(_) => path.is_dir(),
    }
}

pub(super) fn walk_jsonl(dir: &Path, files: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry_is_dir(&entry, &path) {
            walk_jsonl(&path, files);
            continue;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if name.ends_with(".jsonl") && !name.starts_with("agent-") {
            files.push(path);
        }
    }
}

pub(super) fn collect_kimi_wires(root: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let Some(root) = root.filter(|dir| dir.exists()) else {
        return Ok(Vec::new());
    };
    let mut files = Vec::new();
    walk_kimi_wires(root, &mut files);
    Ok(files)
}

pub(super) fn walk_kimi_wires(dir: &Path, files: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry_is_dir(&entry, &path) {
            walk_kimi_wires(&path, files);
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some("wire.jsonl")
            && path
                .parent()
                .and_then(|parent| parent.file_name())
                .and_then(|name| name.to_str())
                == Some("main")
        {
            files.push(path);
        }
    }
}

pub(super) fn scan_provider_files(
    provider: &str,
    files: &[PathBuf],
    known: &HashMap<String, (i64, i64)>,
    parse: fn(&Path) -> Result<Option<VendorLogUsage>, String>,
    scan: &mut VendorLogScan,
) {
    for path in files {
        let path_key = path.to_string_lossy().into_owned();
        scan.live_paths.push(path_key.clone());
        let Some((mtime_ms, size)) = file_stamp(path) else {
            continue;
        };
        if known.get(&path_key) == Some(&(mtime_ms, size)) {
            continue;
        }
        let session = match parse(path) {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    provider,
                    error,
                    "skipping unreadable vendor log"
                );
                None
            }
        };
        scan.updates.push(VendorLogFileUpdate {
            path: path_key,
            provider: provider.to_string(),
            mtime_ms,
            size,
            session,
        });
    }
}

pub(super) fn file_stamp(path: &Path) -> Option<(i64, i64)> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata.modified().ok()?;
    let mtime_ms = modified.duration_since(UNIX_EPOCH).ok()?.as_millis() as i64;
    Some((mtime_ms, metadata.len() as i64))
}

pub(super) fn collect_claude_files(projects_dir: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let Some(projects_dir) = projects_dir.filter(|dir| dir.exists()) else {
        return Ok(Vec::new());
    };
    let entries = fs::read_dir(projects_dir).map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry_is_dir(&entry, &path) {
            continue;
        }
        collect_claude_project_files(&path, &mut files);
    }
    Ok(files)
}

pub(super) fn collect_claude_project_files(project_dir: &Path, files: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(project_dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.ends_with(".jsonl") || name.starts_with("agent-") {
            continue;
        }
        files.push(path);
    }
}

pub(super) fn collect_grok_files(sessions_dir: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let Some(sessions_dir) = sessions_dir.filter(|dir| dir.exists()) else {
        return Ok(Vec::new());
    };
    let mut files = Vec::new();
    collect_grok_session_files(sessions_dir, &mut files);
    Ok(files)
}

pub(super) fn collect_grok_session_files(root: &Path, files: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry_is_dir(&entry, &path) {
            let updates = path.join("updates.jsonl");
            if updates.is_file() {
                files.push(updates);
                continue;
            }
            collect_grok_session_files(&path, files);
        }
    }
}

pub(super) fn parse_grok_session(path: &Path) -> Result<Option<VendorLogUsage>, String> {
    let session_dir = path.parent().unwrap_or(path);
    let summary_json = grok_summary_json(session_dir);
    if grok_summary_is_subagent(&summary_json) {
        return Ok(None);
    }

    let file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };
    let reader = BufReader::new(file);
    let mut usage = ProjectUsageTokenCounts::default();
    let mut model = grok_summary_model(&summary_json);
    let mut first_timestamp = 0_i64;
    let dir_name = session_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let mut session_id = grok_summary_session_id(&summary_json)
        .or_else(|| uuid_suffix(dir_name))
        .unwrap_or_else(|| dir_name.to_string());
    let mut turns = 0_i64;

    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => continue,
        };
        if line.len() > 512_000 {
            continue;
        }
        if first_timestamp != 0
            && !session_id.is_empty()
            && model.is_some()
            && !line.contains("\"turn_completed\"")
        {
            continue;
        }
        let value = match serde_json::from_str::<Value>(&line) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if first_timestamp == 0 {
            first_timestamp = grok_line_timestamp_ms(&value).unwrap_or(0);
        }
        let params = value.get("params").unwrap_or(&value);
        if session_id.is_empty()
            && let Some(id) = string_at(params, &["sessionId", "session_id"])
                .and_then(|raw| uuid_suffix(&raw).or(Some(raw)))
        {
            session_id = id;
        }
        if model.is_none() {
            model = grok_model_from_params(params);
        }
        let Some(parsed) = agents::usage_from_session_notification_params(params) else {
            continue;
        };
        turns += 1;
        add_optional_i64(
            &mut usage.input_tokens,
            parsed.input_tokens.map(|value| value as i64),
        );
        add_optional_i64(
            &mut usage.output_tokens,
            parsed.output_tokens.map(|value| value as i64),
        );
        add_optional_i64(
            &mut usage.cache_write_tokens,
            parsed.cache_write_tokens.map(|value| value as i64),
        );
        add_optional_i64(
            &mut usage.cache_read_tokens,
            parsed.cache_read_tokens.map(|value| value as i64),
        );
        if model.is_none() {
            model = parsed.model;
        }
    }

    usage.total_tokens = match (
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_write_tokens,
        usage.cache_read_tokens,
    ) {
        (None, None, None, None) => None,
        (input, output, cache_write, cache_read) => Some(
            input.unwrap_or(0)
                + output.unwrap_or(0)
                + cache_write.unwrap_or(0)
                + cache_read.unwrap_or(0),
        ),
    };

    if let Some(session_usage) = grok_usage_session_value(session_dir) {
        if session_id.is_empty()
            && let Some(id) = string_at(&session_usage, &["sessionId", "session_id"])
                .and_then(|raw| uuid_suffix(&raw).or(Some(raw)))
        {
            session_id = id;
        }
        if model.is_none() {
            model = session_usage
                .get("primaryModelId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned);
        }
        if let Some(parsed) = agents::prompt_usage_from_value(&session_usage) {
            let fallback_input = parsed.input_tokens.map(|value| value as i64);
            let fallback_output = parsed.output_tokens.map(|value| value as i64);
            let fallback_cache_write = parsed.cache_write_tokens.map(|value| value as i64);
            let fallback_cache_read = parsed.cache_read_tokens.map(|value| value as i64);
            let fallback_total = fallback_input.unwrap_or(0)
                + fallback_output.unwrap_or(0)
                + fallback_cache_write.unwrap_or(0)
                + fallback_cache_read.unwrap_or(0);
            if fallback_total > usage.total_tokens.unwrap_or(0) {
                usage = ProjectUsageTokenCounts {
                    input_tokens: fallback_input,
                    output_tokens: fallback_output,
                    cache_write_tokens: fallback_cache_write,
                    cache_read_tokens: fallback_cache_read,
                    total_tokens: Some(fallback_total),
                };
            }
        }
    }

    if usage.total_tokens.unwrap_or(0) == 0 && model.is_none() {
        return Ok(None);
    }

    let timestamp = if first_timestamp > 0 {
        first_timestamp
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    };

    let model = model.unwrap_or_default();
    let cost_model = if model.is_empty() {
        "grok-4.6"
    } else {
        model.as_str()
    };
    let cost = calculate_usage_cost(&usage, grok_cost_rates(cost_model));

    Ok(Some(VendorLogUsage {
        external_session_id: session_id,
        timestamp,
        model,
        tokens: usage,
        cost,
        summary: grok_summary_title(&summary_json),
        provider: "grok".to_string(),
        turns: (turns > 0).then_some(turns),
    }))
}

pub(super) fn grok_summary_is_subagent(summary: &Value) -> bool {
    summary.get("session_kind").and_then(Value::as_str) == Some("subagent")
}

pub(super) fn grok_summary_session_id(summary: &Value) -> Option<String> {
    summary
        .get("session_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .and_then(|id| uuid_suffix(id).or_else(|| Some(id.to_string())))
}

pub(super) fn grok_usage_session_value(session_dir: &Path) -> Option<Value> {
    fs::read_to_string(session_dir.join("usage.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| value.get("session").cloned())
}

pub(super) fn grok_summary_model(summary: &Value) -> Option<String> {
    summary
        .get("current_model_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(ToOwned::to_owned)
}

pub(super) fn grok_summary_title(summary: &Value) -> Option<String> {
    summary
        .get("generated_title")
        .and_then(Value::as_str)
        .or_else(|| summary.get("session_summary").and_then(Value::as_str))
        .and_then(truncate_summary)
}

pub(super) fn grok_summary_json(session_dir: &Path) -> Value {
    fs::read_to_string(session_dir.join("summary.json"))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or(Value::Null)
}

pub(super) fn grok_model_from_params(params: &Value) -> Option<String> {
    agents::model_id_from_meta(params.get("_meta")).or_else(|| {
        params
            .get("update")
            .and_then(|update| agents::model_id_from_meta(update.get("_meta")))
    })
}

pub(super) fn grok_line_timestamp_ms(value: &Value) -> Option<i64> {
    if let Some(ms) = read_timestamp_ms(value) {
        return Some(ms);
    }
    let raw = value.get("timestamp")?;
    let numeric = raw
        .as_i64()
        .or_else(|| raw.as_f64().map(|value| value as i64))?;
    if numeric > 0 && numeric < 4_000_000_000 {
        return Some(numeric * 1000);
    }
    Some(numeric)
}

pub(super) fn collect_codex_files(sessions_dir: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let Some(sessions_dir) = sessions_dir.filter(|dir| dir.exists()) else {
        return Ok(Vec::new());
    };
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    collect_jsonl_files(sessions_dir, &mut files, &mut seen);
    Ok(files)
}

pub(super) fn collect_jsonl_files(
    root: &Path,
    output: &mut Vec<PathBuf>,
    seen: &mut HashSet<PathBuf>,
) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if entry_is_dir(&entry, &path) {
            collect_jsonl_files(&path, output, seen);
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        if seen.insert(path.clone()) {
            output.push(path);
        }
    }
}

pub(super) fn parse_codex_session(path: &Path) -> Result<Option<VendorLogUsage>, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return Ok(None),
    };

    let reader = BufReader::new(file);
    let mut usage = ProjectUsageTokenCounts::default();
    let mut summary: Option<String> = None;
    let mut model: Option<String> = None;
    let mut first_timestamp = 0_i64;
    let mut previous_totals: Option<UsageTotals> = None;
    let mut session_id = session_id_from_codex_path(path);
    let mut turns = 0_i64;

    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => continue,
        };
        if line.len() > 512_000 {
            continue;
        }
        if first_timestamp != 0 {
            let needs_parse = line.contains("\"token_count\"")
                || line.contains("\"session_id\"")
                || line.contains("\"sessionId\"")
                || (model.is_none() && line.contains("\"turn_context\""))
                || (summary.is_none() && line.contains("\"user_message\""));
            if !needs_parse {
                continue;
            }
        }

        let value = match serde_json::from_str::<Value>(&line) {
            Ok(value) => value,
            Err(_) => continue,
        };

        if first_timestamp == 0 {
            first_timestamp = read_timestamp_ms(&value).unwrap_or(0);
        }
        if let Some(id) = extract_codex_session_id(&value) {
            session_id = id;
        }

        let entry_type = value
            .get("type")
            .and_then(|value| value.as_str())
            .unwrap_or("");

        if entry_type == "turn_context" {
            if model.is_none() {
                model = extract_model_from_turn_context(&value);
            }
            continue;
        }

        if summary.is_none()
            && entry_type == "event_msg"
            && let Some(payload) = value.get("payload").and_then(|payload| payload.as_object())
        {
            let payload_type = payload
                .get("type")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            if payload_type == "user_message"
                && let Some(message) = payload.get("message").and_then(|value| value.as_str())
            {
                summary = truncate_summary(message);
            }
        }

        if !(entry_type == "event_msg" || entry_type.is_empty()) {
            continue;
        }

        let payload = value.get("payload").and_then(|value| value.as_object());
        let payload_type = payload
            .and_then(|payload| payload.get("type"))
            .and_then(|value| value.as_str());
        if payload_type != Some("token_count") {
            continue;
        }

        let info = payload
            .and_then(|payload| payload.get("info"))
            .and_then(|value| value.as_object());
        let (input, cached, output, used_total) = if let Some(info) = info {
            if let Some(total) = find_usage_map(info, &["total_token_usage", "totalTokenUsage"]) {
                (
                    read_i64(total, &["input_tokens", "inputTokens"]),
                    read_i64(
                        total,
                        &[
                            "cached_input_tokens",
                            "cache_read_input_tokens",
                            "cachedInputTokens",
                            "cacheReadInputTokens",
                        ],
                    ),
                    read_i64(total, &["output_tokens", "outputTokens"]),
                    true,
                )
            } else if let Some(last) = find_usage_map(info, &["last_token_usage", "lastTokenUsage"])
            {
                (
                    read_i64(last, &["input_tokens", "inputTokens"]),
                    read_i64(
                        last,
                        &[
                            "cached_input_tokens",
                            "cache_read_input_tokens",
                            "cachedInputTokens",
                            "cacheReadInputTokens",
                        ],
                    ),
                    read_i64(last, &["output_tokens", "outputTokens"]),
                    false,
                )
            } else {
                continue;
            }
        } else {
            continue;
        };

        let mut delta = UsageTotals {
            input,
            cached,
            output,
        };

        if used_total {
            let prev = previous_totals.unwrap_or_default();
            delta = UsageTotals {
                input: (input - prev.input).max(0),
                cached: (cached - prev.cached).max(0),
                output: (output - prev.output).max(0),
            };
            previous_totals = Some(UsageTotals {
                input,
                cached,
                output,
            });
        } else {
            let mut next = previous_totals.unwrap_or_default();
            next.input += delta.input;
            next.cached += delta.cached;
            next.output += delta.output;
            previous_totals = Some(next);
        }

        // Codex `input_tokens` already includes the cached prefix.
        delta.input = delta.input.saturating_sub(delta.cached);
        if delta.input == 0 && delta.cached == 0 && delta.output == 0 {
            continue;
        }
        turns += 1;

        add_optional_i64(&mut usage.input_tokens, Some(delta.input.max(0)));
        add_optional_i64(&mut usage.output_tokens, Some(delta.output.max(0)));
        add_optional_i64(&mut usage.cache_read_tokens, Some(delta.cached.max(0)));
        if model.is_none() {
            model = extract_model_from_token_count(&value);
        }
    }

    usage.total_tokens = match (usage.input_tokens, usage.output_tokens) {
        (Some(input), Some(output)) => Some(
            input
                + output
                + usage.cache_write_tokens.unwrap_or(0)
                + usage.cache_read_tokens.unwrap_or(0),
        ),
        _ => None,
    };

    if summary.is_none() && usage.total_tokens.unwrap_or(0) == 0 {
        return Ok(None);
    }

    let model = model
        .and_then(|value| concrete_model_id(&value))
        .unwrap_or_default();
    let cost = (!model.is_empty())
        .then(|| calculate_usage_cost(&usage, openai_cost_rates(&model)))
        .flatten();
    let timestamp = if first_timestamp > 0 {
        first_timestamp
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64
    };

    Ok(Some(VendorLogUsage {
        external_session_id: session_id,
        timestamp,
        model,
        tokens: usage,
        cost,
        summary,
        provider: "codex".to_string(),
        turns: Some(turns),
    }))
}

// ============= Helper Functions =============

pub(super) fn truncate_summary(text: &str) -> Option<String> {
    let cleaned = text.replace('\n', " ").trim().to_string();
    if cleaned.is_empty() {
        return None;
    }
    let limit = 45;
    let truncated = if cleaned.chars().count() > limit {
        format!("{}...", cleaned.chars().take(limit).collect::<String>())
    } else {
        cleaned
    };
    Some(truncated)
}

pub(super) fn find_usage_map<'a>(
    info: &'a serde_json::Map<String, Value>,
    keys: &[&str],
) -> Option<&'a serde_json::Map<String, Value>> {
    keys.iter()
        .find_map(|key| info.get(*key).and_then(|value| value.as_object()))
}

pub(super) fn read_i64(map: &serde_json::Map<String, Value>, keys: &[&str]) -> i64 {
    keys.iter()
        .find_map(|key| map.get(*key))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_f64().map(|value| value as i64))
        })
        .unwrap_or(0)
}

pub(super) fn read_timestamp_ms(value: &Value) -> Option<i64> {
    let raw = value.get("timestamp")?;
    if let Some(text) = raw.as_str() {
        return DateTime::parse_from_rfc3339(text)
            .map(|value| value.timestamp_millis())
            .ok();
    }
    let numeric = raw
        .as_i64()
        .or_else(|| raw.as_f64().map(|value| value as i64))?;
    if numeric > 0 && numeric < 1_000_000_000_000 {
        return Some(numeric * 1000);
    }
    Some(numeric)
}

pub(super) fn read_claude_timestamp(value: &Value) -> Option<i64> {
    value
        .get("timestamp")
        .and_then(|v| v.as_str())
        .and_then(|ts| {
            DateTime::parse_from_rfc3339(ts)
                .ok()
                .map(|dt| dt.timestamp_millis())
        })
}

pub(super) fn day_key_for_timestamp_ms(timestamp_ms: i64) -> Option<String> {
    let utc = Utc.timestamp_millis_opt(timestamp_ms).single()?;
    Some(utc.with_timezone(&Local).format("%Y-%m-%d").to_string())
}

pub(super) fn string_at(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(|candidate| candidate.as_str())
            .map(str::to_string)
    })
}

pub(super) fn extract_codex_session_id(value: &Value) -> Option<String> {
    if let Some(id) = string_at(value, &["session_id", "sessionId"]) {
        return Some(id);
    }
    let payload = value.get("payload")?;
    string_at(payload, &["session_id", "sessionId"])
}

pub(super) fn session_id_from_codex_path(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    uuid_suffix(stem).unwrap_or_else(|| stem.to_string())
}

pub(super) fn uuid_suffix(stem: &str) -> Option<String> {
    const UUID_LEN: usize = 36;
    if stem.len() < UUID_LEN {
        return None;
    }
    let candidate = &stem[stem.len() - UUID_LEN..];
    looks_like_uuid(candidate).then(|| candidate.to_string())
}

pub(super) fn looks_like_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes[8] == b'-'
        && bytes[13] == b'-'
        && bytes[18] == b'-'
        && bytes[23] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 8 | 13 | 18 | 23) || byte.is_ascii_hexdigit())
}

pub(super) fn extract_model_from_turn_context(value: &Value) -> Option<String> {
    let payload = value.get("payload").and_then(|value| value.as_object())?;
    if let Some(model) = payload.get("model").and_then(|value| value.as_str()) {
        return Some(model.to_string());
    }
    let info = payload.get("info").and_then(|value| value.as_object())?;
    info.get("model")
        .and_then(|value| value.as_str())
        .map(|value| value.to_string())
}

pub(super) fn extract_model_from_token_count(value: &Value) -> Option<String> {
    let payload = value.get("payload").and_then(|value| value.as_object())?;
    let info = payload.get("info").and_then(|value| value.as_object());
    let model = info
        .and_then(|info| {
            info.get("model")
                .or_else(|| info.get("model_name"))
                .and_then(|value| value.as_str())
        })
        .or_else(|| payload.get("model").and_then(|value| value.as_str()))
        .or_else(|| value.get("model").and_then(|value| value.as_str()));
    model.map(|value| value.to_string())
}
