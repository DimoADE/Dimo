use super::*;

pub(super) async fn handle_memory_read(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let target = optional_non_empty_str(args, "target").unwrap_or("memory");
    let fenced = args.get("fenced").and_then(Value::as_bool).unwrap_or(true);

    match target {
        "memory" => {
            let snapshot = ctx.memory.get_memory_snapshot(&claims.bot_id).await?;
            let content = if fenced {
                fence_memory_for_prompt(&snapshot.memory_markdown)
            } else {
                snapshot.memory_markdown
            };
            Ok(json!({
                "target": "memory",
                "relativePath": MEMORY_FILE,
                "fenced": fenced,
                "sha256": snapshot.memory_sha256,
                "lineCount": snapshot.memory_line_count,
                "content": content,
            }))
        }
        "soul" => {
            let snapshot = ctx.memory.get_memory_snapshot(&claims.bot_id).await?;
            Ok(json!({
                "target": "soul",
                "relativePath": SOUL_FILE,
                "fenced": false,
                "content": snapshot.soul_markdown,
            }))
        }
        "snapshot" => {
            let mut snapshot = ctx.memory.get_memory_snapshot(&claims.bot_id).await?;
            if fenced {
                snapshot.memory_markdown = fence_memory_for_prompt(&snapshot.memory_markdown);
            }
            Ok(json!({
                "target": "snapshot",
                "fenced": fenced,
                "snapshot": snapshot,
            }))
        }
        "topic" => {
            let slug = validate_safe_slug(required_non_empty_str(args, "topic")?)?;
            let relative_path = format!("{MEMORY_TOPICS_DIR}/{slug}.md");
            let file = ctx
                .homes
                .read_home_file(&claims.bot_id, &relative_path)
                .await?;
            let content = if fenced {
                fence_memory_for_prompt(&file.content)
            } else {
                file.content
            };
            Ok(json!({
                "target": "topic",
                "topic": slug,
                "relativePath": file.relative_path,
                "sha256": file.sha256,
                "fenced": fenced,
                "content": content,
            }))
        }
        "archive" => {
            let raw = match ctx
                .homes
                .read_home_file(&claims.bot_id, MEMORY_ARCHIVE_FILE)
                .await
            {
                Ok(file) => file.content,
                Err(BotError::NotFound(_)) => String::new(),
                Err(other) => return Err(other.into()),
            };
            let content = if fenced {
                fence_memory_for_prompt(&raw)
            } else {
                raw
            };
            Ok(json!({
                "target": "archive",
                "relativePath": MEMORY_ARCHIVE_FILE,
                "fenced": fenced,
                "content": content,
            }))
        }
        "journal" => {
            let max_lines = args
                .get("max_journal_lines")
                .and_then(Value::as_u64)
                .map(|n| (n as usize).clamp(1, 200))
                .unwrap_or(30);
            let bot = ctx.homes.get_bot(&claims.bot_id).await?;
            let home_path = Path::new(&bot.home_path);
            let raw_lines = if home_path.exists() {
                BotMemoryStore::new(home_path).read_recent_journal_entries(max_lines)?
            } else {
                Vec::new()
            };
            let joined = raw_lines.join("\n");
            let content = if fenced {
                fence_memory_for_prompt(&joined)
            } else {
                joined
            };
            Ok(json!({
                "target": "journal",
                "fenced": fenced,
                "lineCount": raw_lines.len(),
                "content": content,
            }))
        }
        other => Err(BotMcpToolError::InvalidInput(format!(
            "invalid memory_read target `{other}`"
        ))),
    }
}

pub(super) const MAX_BOT_MEMORY_WRITE_LOCKS: usize = 1024;

pub(super) type BotMemoryWriteLockMap =
    HashMap<String, (Arc<tokio::sync::Mutex<()>>, std::time::Instant)>;

pub(super) fn bot_memory_write_lock(bot_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<std::sync::Mutex<BotMemoryWriteLockMap>> =
        std::sync::OnceLock::new();
    let map = LOCKS.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = std::time::Instant::now();
    if let Some((lock, last_used)) = guard.get_mut(bot_id) {
        *last_used = now;
        return Arc::clone(lock);
    }
    if guard.len() >= MAX_BOT_MEMORY_WRITE_LOCKS {
        // Evict the oldest idle (uncontended) entries first so active locks stay intact.
        while guard.len() >= MAX_BOT_MEMORY_WRITE_LOCKS {
            let Some(oldest_idle) = guard
                .iter()
                .filter(|(_, (lock, _))| Arc::strong_count(lock) == 1)
                .min_by_key(|(_, (_, last_used))| *last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            guard.remove(&oldest_idle);
        }
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    guard.insert(bot_id.to_string(), (Arc::clone(&lock), now));
    lock
}

pub(super) async fn handle_memory_write(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let target = optional_non_empty_str(args, "target").unwrap_or("memory");
    let op = optional_non_empty_str(args, "op").unwrap_or("add");

    if let Some(content) = optional_non_empty_str(args, "content") {
        let findings = SecretScanner::scan_text(content);
        if let Some(first) = findings.first() {
            return Err(BotMcpToolError::GuardRejected {
                guard: "secret_scanner".to_string(),
                reason: format!(
                    "refusing to write secret material into Bot memory (rule `{}`)",
                    first.rule_id
                ),
            });
        }
    }

    // Serialize all memory read-modify-write operations per bot to prevent lost updates.
    let write_lock = bot_memory_write_lock(&claims.bot_id);
    let _write_guard = write_lock.lock().await;

    let now = Utc::now();

    match target {
        "memory" => {
            let snapshot = ctx.memory.get_memory_snapshot(&claims.bot_id).await?;
            let mut lines: Vec<String> = snapshot
                .memory_markdown
                .lines()
                .map(ToString::to_string)
                .collect();

            match op {
                "add" | "append" => {
                    let content = required_non_empty_str(args, "content")?;
                    ensure_not_readd_guarded(ctx, &claims.bot_id, content, now).await?;
                    let dated = args.get("dated").and_then(Value::as_bool).unwrap_or(true);
                    let formatted = format_memory_bullet(content, dated, now);
                    let section = optional_non_empty_str(args, "section");
                    insert_memory_line(&mut lines, section, formatted);
                }
                "replace" => {
                    let match_text = required_non_empty_str(args, "match_text")?;
                    let content = required_non_empty_str(args, "content")?;
                    ensure_not_readd_guarded(ctx, &claims.bot_id, content, now).await?;
                    let dated = args.get("dated").and_then(Value::as_bool).unwrap_or(true);
                    let formatted = format_memory_bullet(content, dated, now);
                    let needle = match_text.to_lowercase();
                    let Some(idx) = lines
                        .iter()
                        .position(|line| line.to_lowercase().contains(&needle))
                    else {
                        return Err(BotMcpToolError::NotFound(format!(
                            "no line matching `{match_text}` found in MEMORY.md"
                        )));
                    };
                    lines[idx] = formatted;
                }
                "remove" => {
                    let match_text = optional_non_empty_str(args, "match_text")
                        .or_else(|| optional_non_empty_str(args, "content"))
                        .ok_or_else(|| {
                            BotMcpToolError::InvalidInput(
                                "`match_text` or `content` is required for op='remove'".to_string(),
                            )
                        })?;
                    let needle = match_text.to_lowercase();
                    let Some(idx) = lines
                        .iter()
                        .position(|line| line.to_lowercase().contains(&needle))
                    else {
                        return Err(BotMcpToolError::NotFound(format!(
                            "no line matching `{match_text}` found in MEMORY.md"
                        )));
                    };
                    let removed_line = lines.remove(idx);
                    let reason = optional_non_empty_str(args, "reason")
                        .unwrap_or("removed via memory_write");
                    record_removal_in_bot_home(ctx, &claims.bot_id, &removed_line, reason, now)
                        .await;
                }
                other => {
                    return Err(BotMcpToolError::InvalidInput(format!(
                        "invalid memory_write op `{other}`"
                    )));
                }
            }

            if lines.len() > MEMORY_HARD_LINE_CAP {
                return Err(BotMcpToolError::GuardRejected {
                    guard: "memory_hard_line_cap".to_string(),
                    reason: format!(
                        "MEMORY.md would reach {} lines, exceeding hard cap of {MEMORY_HARD_LINE_CAP}; move details into a topic file (`target='topic'`)",
                        lines.len()
                    ),
                });
            }

            let next_content = if lines.is_empty() {
                String::new()
            } else {
                format!("{}\n", lines.join("\n"))
            };
            let written = ctx
                .homes
                .write_home_file(&claims.bot_id, MEMORY_FILE, &next_content)
                .await?;
            let line_count = lines.len();
            Ok(json!({
                "written": true,
                "target": "memory",
                "op": op,
                "relativePath": written.relative_path,
                "sha256": written.sha256,
                "lineCount": line_count,
                "softCapWarning": line_count > MEMORY_SOFT_LINE_CAP,
            }))
        }
        "topic" => {
            let slug = validate_safe_slug(required_non_empty_str(args, "topic")?)?;
            let relative_path = format!("{MEMORY_TOPICS_DIR}/{slug}.md");
            match op {
                "remove" => {
                    let reason = optional_non_empty_str(args, "reason")
                        .unwrap_or("removed via memory_write");
                    if let Some(match_text) = optional_non_empty_str(args, "match_text") {
                        let existing = ctx
                            .homes
                            .read_home_file(&claims.bot_id, &relative_path)
                            .await?;
                        let mut lines: Vec<String> =
                            existing.content.lines().map(ToString::to_string).collect();
                        let needle = match_text.to_lowercase();
                        let Some(idx) = lines
                            .iter()
                            .position(|line| line.to_lowercase().contains(&needle))
                        else {
                            return Err(BotMcpToolError::NotFound(format!(
                                "no line matching `{match_text}` found in topic `{slug}`"
                            )));
                        };
                        let removed_line = lines.remove(idx);
                        record_removal_in_bot_home(ctx, &claims.bot_id, &removed_line, reason, now)
                            .await;
                        let next_content = if lines.is_empty() {
                            String::new()
                        } else {
                            format!("{}\n", lines.join("\n"))
                        };
                        let written = ctx
                            .homes
                            .write_home_file(&claims.bot_id, &relative_path, &next_content)
                            .await?;
                        return Ok(json!({
                            "written": true,
                            "removed": true,
                            "deletedFile": false,
                            "target": "topic",
                            "op": "remove",
                            "topic": slug,
                            "relativePath": written.relative_path,
                            "sha256": written.sha256,
                        }));
                    }

                    // No `match_text`: delete the entire topic file safely within Bot Home.
                    let bot = ctx.homes.get_bot(&claims.bot_id).await?;
                    let home_path = Path::new(&bot.home_path);
                    let resolved = bots::home::resolve_safe_path(home_path, &relative_path)?;
                    if !resolved.exists() {
                        return Err(BotMcpToolError::NotFound(format!(
                            "topic file `{relative_path}` does not exist"
                        )));
                    }
                    let previous_content = std::fs::read_to_string(&resolved).unwrap_or_default();
                    std::fs::remove_file(&resolved).map_err(|err| {
                        BotMcpToolError::Internal(format!(
                            "failed to remove topic file `{relative_path}`: {err}"
                        ))
                    })?;
                    if !previous_content.trim().is_empty() {
                        record_removal_in_bot_home(
                            ctx,
                            &claims.bot_id,
                            &format!("topic:{slug}"),
                            reason,
                            now,
                        )
                        .await;
                    }
                    Ok(json!({
                        "written": false,
                        "removed": true,
                        "deletedFile": true,
                        "target": "topic",
                        "op": "remove",
                        "topic": slug,
                        "relativePath": relative_path,
                    }))
                }
                "append" => {
                    let content = required_non_empty_str(args, "content")?;
                    let existing = match ctx
                        .homes
                        .read_home_file(&claims.bot_id, &relative_path)
                        .await
                    {
                        Ok(file) => file.content,
                        Err(BotError::NotFound(_)) => format!("# {slug}\n\n"),
                        Err(other) => return Err(other.into()),
                    };
                    let next_content = if existing.ends_with('\n') {
                        format!("{existing}{content}\n")
                    } else {
                        format!("{existing}\n{content}\n")
                    };
                    let written = ctx
                        .homes
                        .write_home_file(&claims.bot_id, &relative_path, &next_content)
                        .await?;
                    Ok(json!({
                        "written": true,
                        "target": "topic",
                        "op": op,
                        "topic": slug,
                        "relativePath": written.relative_path,
                        "sha256": written.sha256,
                    }))
                }
                "add" | "replace" => {
                    let content = required_non_empty_str(args, "content")?;
                    let next_content = if op == "replace"
                        && let Some(match_text) = optional_non_empty_str(args, "match_text")
                    {
                        let existing = ctx
                            .homes
                            .read_home_file(&claims.bot_id, &relative_path)
                            .await?;
                        let mut lines: Vec<String> =
                            existing.content.lines().map(ToString::to_string).collect();
                        let needle = match_text.to_lowercase();
                        let Some(idx) = lines
                            .iter()
                            .position(|line| line.to_lowercase().contains(&needle))
                        else {
                            return Err(BotMcpToolError::NotFound(format!(
                                "no line matching `{match_text}` found in topic `{slug}`"
                            )));
                        };
                        lines[idx] = content.to_string();
                        format!("{}\n", lines.join("\n"))
                    } else {
                        format!("{content}\n")
                    };
                    let written = ctx
                        .homes
                        .write_home_file(&claims.bot_id, &relative_path, &next_content)
                        .await?;
                    Ok(json!({
                        "written": true,
                        "target": "topic",
                        "op": op,
                        "topic": slug,
                        "relativePath": written.relative_path,
                        "sha256": written.sha256,
                    }))
                }
                other => Err(BotMcpToolError::InvalidInput(format!(
                    "invalid memory_write op `{other}` for target `topic`"
                ))),
            }
        }
        "journal" => {
            let content = required_non_empty_str(args, "content")?;
            let month = now.format("%Y-%m");
            let stamp = now.format("%Y-%m-%d %H:%M UTC");
            let relative_path = format!("{MEMORY_JOURNAL_DIR}/{month}.md");
            let existing = match ctx
                .homes
                .read_home_file(&claims.bot_id, &relative_path)
                .await
            {
                Ok(file) => file.content,
                Err(BotError::NotFound(_)) => format!("# Journal {month}\n\n"),
                Err(other) => return Err(other.into()),
            };
            let mut next_content = existing;
            if !next_content.is_empty() && !next_content.ends_with('\n') {
                next_content.push('\n');
            }
            next_content.push_str(&format!("- [{stamp}] {content}\n"));
            let written = ctx
                .homes
                .write_home_file(&claims.bot_id, &relative_path, &next_content)
                .await?;
            Ok(json!({
                "written": true,
                "target": "journal",
                "relativePath": written.relative_path,
                "sha256": written.sha256,
            }))
        }
        other => Err(BotMcpToolError::InvalidInput(format!(
            "invalid memory_write target `{other}`"
        ))),
    }
}

pub(super) async fn ensure_not_readd_guarded(
    ctx: &BotMcpToolsContext,
    bot_id: &str,
    content: &str,
    now: chrono::DateTime<Utc>,
) -> Result<(), BotMcpToolError> {
    let entries = ctx.memory.list_readd_guard_entries(bot_id).await?;
    let guard = ReaddGuard::new(entries);
    if guard.is_blocked(content, now) {
        return Err(BotMcpToolError::GuardRejected {
            guard: "readd_guard".to_string(),
            reason: "entry matches an archived/deleted memory fingerprint blocked by the 14-day Re-add Guard".to_string(),
        });
    }
    Ok(())
}

pub(super) async fn record_removal_in_bot_home(
    ctx: &BotMcpToolsContext,
    bot_id: &str,
    removed_line: &str,
    reason: &str,
    now: chrono::DateTime<Utc>,
) {
    let Ok(bot) = ctx.homes.get_bot(bot_id).await else {
        return;
    };
    let home_dir = Path::new(&bot.home_path);
    if !home_dir.exists() {
        return;
    }
    if let Ok(mut guard) = ReaddGuard::load_from_home(home_dir, now) {
        guard.record_removed(removed_line, reason, now);
        let _ = guard.save_to_home(home_dir);
    }
    let _ = BotMemoryStore::new(home_dir).append_archive(removed_line, reason, now);
}

pub(super) fn format_memory_bullet(
    content: &str,
    dated: bool,
    now: chrono::DateTime<Utc>,
) -> String {
    let trimmed = content.trim();
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
        return trimmed.to_string();
    }
    if dated {
        format!("- [{}] {trimmed}", now.format("%Y-%m-%d"))
    } else {
        format!("- {trimmed}")
    }
}

pub(super) fn insert_memory_line(lines: &mut Vec<String>, section: Option<&str>, new_line: String) {
    if let Some(section_heading) = section {
        let target_heading = if section_heading.starts_with('#') {
            section_heading.to_string()
        } else {
            format!("## {section_heading}")
        };
        if let Some(heading_idx) = lines
            .iter()
            .position(|l| l.trim().eq_ignore_ascii_case(target_heading.trim()))
        {
            let mut insert_at = heading_idx + 1;
            while insert_at < lines.len() && !lines[insert_at].trim().starts_with('#') {
                insert_at += 1;
            }
            lines.insert(insert_at, new_line);
            return;
        }
        if !lines.is_empty() && !lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(target_heading);
    }
    lines.push(new_line);
}

pub(super) async fn handle_memory_search(
    ctx: &BotMcpToolsContext,
    claims: &BotMcpCallerClaims,
    args: &Value,
) -> Result<Value, BotMcpToolError> {
    let query = required_non_empty_str(args, "query")?;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| (n as usize).clamp(1, 50))
        .unwrap_or(10);
    let fenced = args.get("fenced").and_then(Value::as_bool).unwrap_or(true);
    let topic_filter = match optional_non_empty_str(args, "topic") {
        Some(slug) => Some(validate_safe_slug(slug)?.to_string()),
        None => None,
    };

    let bot = ctx.homes.get_bot(&claims.bot_id).await?;
    let home_dir = Path::new(&bot.home_path);

    let mut hits: Vec<MemorySearchHit> = if home_dir.exists() {
        BotMemoryStore::new(home_dir).search_memory(query, limit * 2)?
    } else {
        search_via_snapshot(ctx, &claims.bot_id, query, limit * 2).await?
    };

    if let Some(slug) = topic_filter.as_deref() {
        let expected_path = format!("{MEMORY_TOPICS_DIR}/{slug}.md");
        hits.retain(|hit| hit.relative_path == expected_path);
    }
    hits.truncate(limit);

    let rendered_hits: Vec<Value> = hits
        .into_iter()
        .map(|hit| {
            let line = if fenced {
                fence_memory_for_prompt(&hit.line)
            } else {
                hit.line
            };
            json!({
                "relativePath": hit.relative_path,
                "lineNumber": hit.line_number,
                "line": line,
                "score": hit.score,
            })
        })
        .collect();

    Ok(json!({
        "query": query,
        "fenced": fenced,
        "count": rendered_hits.len(),
        "hits": rendered_hits,
    }))
}

pub(super) async fn search_via_snapshot(
    ctx: &BotMcpToolsContext,
    bot_id: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<MemorySearchHit>, BotMcpToolError> {
    let query_lower = query.trim().to_lowercase();
    let terms: Vec<&str> = query_lower.split_whitespace().collect();
    let snapshot = ctx.memory.get_memory_snapshot(bot_id).await?;

    let mut sources = vec![(MEMORY_FILE.to_string(), snapshot.memory_markdown)];
    for topic in snapshot.topic_files {
        if let Ok(file) = ctx.homes.read_home_file(bot_id, &topic.relative_path).await {
            sources.push((file.relative_path, file.content));
        }
    }

    let mut hits = Vec::new();
    for (relative_path, content) in sources {
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if !terms.iter().all(|term| lower.contains(term)) {
                continue;
            }
            let mut score = terms.len();
            if lower.contains(&query_lower) {
                score += 10;
            }
            hits.push(MemorySearchHit {
                relative_path: relative_path.clone(),
                line_number: idx + 1,
                line: trimmed.to_string(),
                score,
            });
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.relative_path.cmp(&b.relative_path))
            .then_with(|| a.line_number.cmp(&b.line_number))
    });
    hits.truncate(limit);
    Ok(hits)
}
