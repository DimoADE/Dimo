//! Markdown-aware `@mention` router for global multi-Bot `GroupSpace` messages.
//!
//! Parses `@slug` and `@name` mentions deterministically while strictly skipping
//! fenced code blocks (```` ``` ```` / `~~~`), inline code spans (`` `...` ``),
//! and blockquote lines (`> ...`).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

const BROADCAST_ALIASES: &[&str] = &["所有人", "全体成员", "everyone", "all"];

/// Member identity candidate used by the Markdown `@mention` router.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MentionCandidate {
    pub bot_id: String,
    pub slug: String,
    pub name: String,
}

impl MentionCandidate {
    pub fn new(
        bot_id: impl Into<String>,
        slug: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            bot_id: bot_id.into(),
            slug: slug.into(),
            name: name.into(),
        }
    }
}

/// Detailed match record for a single resolved `@mention`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MentionMatch {
    pub bot_id: String,
    pub matched_alias: String,
    pub byte_offset: usize,
}

/// Deterministic output of parsing Markdown text for `@mention`s and broadcast directives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedMentions {
    /// Matched member `bot_id`s in deterministic order of first valid appearance,
    /// strictly deduplicated.
    pub bot_ids: Vec<String>,
    /// First match details corresponding 1:1 with `bot_ids`.
    pub matches: Vec<MentionMatch>,
    /// True when a broadcast alias (`@all`, `@everyone`, `@所有人`, `@全体成员`) appears
    /// outside ignored Markdown regions.
    pub is_broadcast: bool,
}

/// Mask ignored Markdown regions (fenced code blocks, blockquotes, and inline code spans)
/// with ASCII spaces while preserving newlines and exact byte offsets into `markdown`.
pub fn strip_ignored_markdown_regions(markdown: &str) -> String {
    let mut out = vec![b' '; markdown.len()];
    let mut paragraph_ranges: Vec<(usize, usize)> = Vec::new();
    let mut open_fence: Option<(u8, usize)> = None;
    let mut active_para_start: Option<usize> = None;

    let mut offset = 0usize;
    for segment in markdown.split_inclusive('\n') {
        let seg_start = offset;
        let seg_end = offset + segment.len();
        offset = seg_end;

        let (line, has_newline) = match segment.strip_suffix('\n') {
            Some(stripped) => (stripped.strip_suffix('\r').unwrap_or(stripped), true),
            None => (segment.strip_suffix('\r').unwrap_or(segment), false),
        };
        if has_newline {
            out[seg_end - 1] = b'\n';
            if segment.ends_with("\r\n") {
                out[seg_end - 2] = b'\r';
            }
        }

        if let Some((fence_char, fence_len)) = open_fence {
            if is_closing_fence(line, fence_char, fence_len) {
                open_fence = None;
            }
            flush_paragraph(&mut paragraph_ranges, &mut active_para_start, seg_start);
            continue;
        }

        if is_blockquote_line(line) {
            flush_paragraph(&mut paragraph_ranges, &mut active_para_start, seg_start);
            continue;
        }

        if let Some(fence) = parse_opening_fence(line) {
            open_fence = Some(fence);
            flush_paragraph(&mut paragraph_ranges, &mut active_para_start, seg_start);
            continue;
        }

        if line.trim().is_empty() {
            flush_paragraph(&mut paragraph_ranges, &mut active_para_start, seg_start);
            continue;
        }

        // Copy visible line bytes verbatim; inline code spans are masked per paragraph below.
        let content_len = line.len();
        out[seg_start..seg_start + content_len].copy_from_slice(line.as_bytes());
        if active_para_start.is_none() {
            active_para_start = Some(seg_start);
        }
    }
    flush_paragraph(
        &mut paragraph_ranges,
        &mut active_para_start,
        markdown.len(),
    );

    // Mask CommonMark inline code spans inside each non-ignored paragraph while preserving
    // `\r` and `\n` bytes and exact byte offsets.
    let raw_bytes = markdown.as_bytes();
    for (para_start, para_end) in paragraph_ranges {
        mask_inline_code_spans(&mut out, raw_bytes, para_start, para_end);
    }

    // SAFETY: Every byte in `out` is either an unchanged valid UTF-8 slice copied from
    // `markdown` or an ASCII space/CR/LF replacing whole characters/lines.
    String::from_utf8(out).expect("masked markdown must remain valid UTF-8")
}

/// Parse `@slug` and `@name` mentions from `markdown`, skipping fenced code blocks,
/// inline code spans, and blockquotes.
///
/// Matches are returned in deterministic order of first appearance and strictly deduplicated
/// by `bot_id`. Longer aliases match before shorter prefixes at the same `@` offset.
pub fn parse_markdown_mentions(markdown: &str, candidates: &[MentionCandidate]) -> ParsedMentions {
    let visible = strip_ignored_markdown_regions(markdown);
    let is_broadcast = contains_broadcast_alias(&visible);

    if candidates.is_empty() {
        return ParsedMentions {
            bot_ids: Vec::new(),
            matches: Vec::new(),
            is_broadcast,
        };
    }

    let aliases = build_sorted_aliases(candidates);
    if aliases.is_empty() {
        return ParsedMentions {
            bot_ids: Vec::new(),
            matches: Vec::new(),
            is_broadcast,
        };
    }

    let mut seen_bot_ids: HashSet<String> = HashSet::new();
    let mut bot_ids: Vec<String> = Vec::new();
    let mut matches: Vec<MentionMatch> = Vec::new();

    let mut cursor = 0usize;
    while let Some(rel_idx) = visible[cursor..].find('@') {
        let at_idx = cursor + rel_idx;
        cursor = at_idx + 1;

        if !is_valid_mention_before(&visible[..at_idx]) {
            continue;
        }

        let after_at = &visible[at_idx + 1..];
        let Some(matched) = aliases.iter().find_map(|entry| {
            let matched_len = prefix_match_len_ci(after_at, &entry.alias)?;
            let next_char = after_at[matched_len..].chars().next();
            if !is_valid_mention_after(&entry.alias, next_char) {
                return None;
            }
            Some((entry, matched_len))
        }) else {
            continue;
        };

        let (entry, matched_len) = matched;
        cursor = at_idx + 1 + matched_len;

        if seen_bot_ids.insert(entry.bot_id.clone()) {
            bot_ids.push(entry.bot_id.clone());
            matches.push(MentionMatch {
                bot_id: entry.bot_id.clone(),
                matched_alias: entry.alias.clone(),
                byte_offset: at_idx,
            });
        }
    }

    ParsedMentions {
        bot_ids,
        matches,
        is_broadcast,
    }
}

/// Convenience helper returning deduplicated mentioned `bot_id`s, optionally excluding
/// the speaking Bot itself (`exclude_bot_id`).
pub fn resolve_mentioned_bot_ids(
    markdown: &str,
    candidates: &[MentionCandidate],
    exclude_bot_id: Option<&str>,
) -> Vec<String> {
    parse_markdown_mentions(markdown, candidates)
        .bot_ids
        .into_iter()
        .filter(|id| exclude_bot_id != Some(id.as_str()))
        .collect()
}

#[derive(Debug, Clone)]
struct CandidateAlias {
    bot_id: String,
    alias: String,
    is_slug: bool,
}

fn build_sorted_aliases(candidates: &[MentionCandidate]) -> Vec<CandidateAlias> {
    let mut aliases = Vec::with_capacity(candidates.len() * 2);
    for candidate in candidates {
        let slug = candidate.slug.trim();
        if !slug.is_empty() {
            aliases.push(CandidateAlias {
                bot_id: candidate.bot_id.clone(),
                alias: slug.to_string(),
                is_slug: true,
            });
        }
        let name = candidate.name.trim();
        if !name.is_empty() && !name.eq_ignore_ascii_case(slug) {
            aliases.push(CandidateAlias {
                bot_id: candidate.bot_id.clone(),
                alias: name.to_string(),
                is_slug: false,
            });
        }
    }
    // Longest alias first (by character count, then byte count), preferring slug on exact ties,
    // and finally breaking ties deterministically by `bot_id`.
    aliases.sort_by(|a, b| {
        b.alias
            .chars()
            .count()
            .cmp(&a.alias.chars().count())
            .then_with(|| b.alias.len().cmp(&a.alias.len()))
            .then_with(|| b.is_slug.cmp(&a.is_slug))
            .then_with(|| a.bot_id.cmp(&b.bot_id))
    });
    aliases
}

fn contains_broadcast_alias(visible: &str) -> bool {
    let mut cursor = 0usize;
    while let Some(rel_idx) = visible[cursor..].find('@') {
        let at_idx = cursor + rel_idx;
        cursor = at_idx + 1;
        if !is_valid_mention_before(&visible[..at_idx]) {
            continue;
        }
        let after_at = &visible[at_idx + 1..];
        for alias in BROADCAST_ALIASES {
            if let Some(matched_len) = prefix_match_len_ci(after_at, alias) {
                let next_char = after_at[matched_len..].chars().next();
                if is_valid_mention_after(alias, next_char) {
                    return true;
                }
            }
        }
    }
    false
}

fn is_valid_mention_before(before: &str) -> bool {
    let Some(prev) = before.chars().next_back() else {
        return true;
    };
    !(prev.is_ascii_alphanumeric() || prev == '_' || prev == '-' || prev == '.' || prev == '@')
}

fn is_valid_mention_after(alias: &str, after: Option<char>) -> bool {
    let Some(next) = after else {
        return true;
    };
    let ends_ascii_word = alias
        .chars()
        .next_back()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    if ends_ascii_word && (next.is_ascii_alphanumeric() || next == '_' || next == '-') {
        return false;
    }
    true
}

/// Case-insensitive prefix match returning the matched byte length in `haystack`.
fn prefix_match_len_ci(haystack: &str, needle: &str) -> Option<usize> {
    let mut h_chars = haystack.char_indices();
    let mut matched_end = 0usize;
    for n_ch in needle.chars() {
        let (idx, h_ch) = h_chars.next()?;
        if n_ch.is_ascii() {
            if !h_ch.is_ascii() || !h_ch.eq_ignore_ascii_case(&n_ch) {
                return None;
            }
        } else if h_ch != n_ch {
            return None;
        }
        matched_end = idx + h_ch.len_utf8();
    }
    Some(matched_end)
}

fn flush_paragraph(ranges: &mut Vec<(usize, usize)>, active_start: &mut Option<usize>, end: usize) {
    if let Some(start) = active_start.take()
        && start < end
    {
        ranges.push((start, end));
    }
}

fn leading_indent_and_rest(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && bytes[spaces] == b' ' {
        spaces += 1;
        if spaces > 3 {
            return None;
        }
    }
    Some(&line[spaces..])
}

fn is_blockquote_line(line: &str) -> bool {
    leading_indent_and_rest(line).is_some_and(|rest| rest.starts_with('>'))
}

fn parse_opening_fence(line: &str) -> Option<(u8, usize)> {
    let rest = leading_indent_and_rest(line)?;
    let first = *rest.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = rest.bytes().take_while(|&b| b == first).count();
    if count < 3 {
        return None;
    }
    let info = &rest[count..];
    // Per CommonMark, backtick fence info strings cannot contain backticks.
    if first == b'`' && info.contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(line: &str, fence_char: u8, min_len: usize) -> bool {
    let Some(rest) = leading_indent_and_rest(line) else {
        return false;
    };
    let count = rest.bytes().take_while(|&b| b == fence_char).count();
    if count < min_len {
        return false;
    }
    rest[count..].trim().is_empty()
}

fn mask_inline_code_spans(out: &mut [u8], raw: &[u8], start: usize, end: usize) {
    let mut i = start;
    while i < end {
        if raw[i] != b'`' {
            i += 1;
            continue;
        }
        let open_start = i;
        while i < end && raw[i] == b'`' {
            i += 1;
        }
        let tick_len = i - open_start;

        // Scan forward for a matching closing run of exact length `tick_len`.
        let mut j = i;
        let mut closed_end: Option<usize> = None;
        while j < end {
            if raw[j] == b'`' {
                let run_start = j;
                while j < end && raw[j] == b'`' {
                    j += 1;
                }
                if j - run_start == tick_len {
                    closed_end = Some(j);
                    break;
                }
            } else {
                j += 1;
            }
        }

        if let Some(close_end) = closed_end {
            for byte in &mut out[open_start..close_end] {
                if *byte != b'\n' && *byte != b'\r' {
                    *byte = b' ';
                }
            }
            i = close_end;
        }
        // If unclosed, leave literal backticks intact per CommonMark and continue after open run.
    }
}
