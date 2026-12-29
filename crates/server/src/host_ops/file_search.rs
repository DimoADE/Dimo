use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use application::ApplicationError;
use ignore::{WalkBuilder, WalkState};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use super::file_listing::{is_special_dir, normalize_path, should_skip_dir};

#[derive(Debug, Serialize, Clone)]
pub struct TextSearchMatch {
    pub line: usize,
    pub column: usize,
    pub end_column: usize,
    pub preview: String,
}

#[derive(Debug, Serialize, Clone)]
pub struct TextSearchFileResult {
    pub path: String,
    pub match_count: usize,
    pub matches: Vec<TextSearchMatch>,
}

#[derive(Debug, Serialize, Clone)]
pub struct TextSearchResponse {
    pub files: Vec<TextSearchFileResult>,
    pub file_count: usize,
    pub total_matches: usize,
    pub truncated: bool,
}

#[derive(Debug, Deserialize)]
pub struct TextSearchOptions {
    pub query: String,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub whole_word: bool,
    #[serde(default)]
    pub is_regex: bool,
    pub include_pattern: Option<String>,
    pub exclude_pattern: Option<String>,
}

const MAX_SEARCH_MATCHES: usize = 1_000;
const MAX_SEARCH_FILE_BYTES: u64 = 1_024 * 1_024;
const MAX_PREVIEW_CHARS: usize = 180;
const BINARY_SNIFF_BYTES: usize = 8192;

#[derive(Default)]
struct CollectedSearchResults {
    files: Vec<TextSearchFileResult>,
    total_matches: usize,
    truncated: bool,
}

pub fn search_workspace_text_at_path(
    root: &Path,
    options: TextSearchOptions,
) -> Result<TextSearchResponse, ApplicationError> {
    if !root.is_dir() {
        return Err(ApplicationError::bad_request(format!(
            "Root path is not a directory: {}",
            root.display()
        )));
    }

    let regex =
        compile_search_regex(&options.query, &options).map_err(ApplicationError::bad_request)?;
    let include_patterns =
        compile_globs(options.include_pattern.as_deref()).map_err(ApplicationError::bad_request)?;
    let exclude_patterns =
        compile_globs(options.exclude_pattern.as_deref()).map_err(ApplicationError::bad_request)?;

    let root_for_filter = root.to_path_buf();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 8));
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .follow_links(false)
        .require_git(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .threads(threads)
        .filter_entry(move |entry| {
            if entry.depth() == 0 {
                return true;
            }
            let name = entry.file_name().to_string_lossy();
            if entry
                .file_type()
                .is_some_and(|file_type| file_type.is_dir())
            {
                if should_skip_dir(&name) {
                    return false;
                }
                if let Ok(rel) = entry.path().strip_prefix(&root_for_filter) {
                    let normalized = normalize_path(&rel.to_string_lossy());
                    if !normalized.is_empty()
                        && is_special_dir(normalized.rsplit('/').next().unwrap_or(""))
                    {
                        return false;
                    }
                }
            }
            name != ".DS_Store"
        });

    let remaining_budget = AtomicUsize::new(MAX_SEARCH_MATCHES);
    let truncated_flag = AtomicBool::new(false);
    let collected = Mutex::new(CollectedSearchResults::default());

    let regex_ref = &regex;
    let include_ref = include_patterns.as_slice();
    let exclude_ref = exclude_patterns.as_slice();
    let remaining_ref = &remaining_budget;
    let truncated_ref = &truncated_flag;
    let collected_ref = &collected;

    builder.build_parallel().run(|| {
        Box::new(move |entry_res| {
            if truncated_ref.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(entry) = entry_res else {
                return WalkState::Continue;
            };
            if !entry
                .file_type()
                .is_some_and(|file_type| file_type.is_file())
            {
                return WalkState::Continue;
            }
            let Ok(rel_path) = entry.path().strip_prefix(root) else {
                return WalkState::Continue;
            };
            let normalized = normalize_path(&rel_path.to_string_lossy());
            if normalized.is_empty() {
                return WalkState::Continue;
            }
            if !include_ref.is_empty() && !matches_any(&normalized, include_ref) {
                return WalkState::Continue;
            }
            if !exclude_ref.is_empty() && matches_any(&normalized, exclude_ref) {
                return WalkState::Continue;
            }
            let Ok(metadata) = entry.metadata() else {
                return WalkState::Continue;
            };
            if metadata.len() > MAX_SEARCH_FILE_BYTES {
                return WalkState::Continue;
            }
            if truncated_ref.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(bytes) = std::fs::read(entry.path()) else {
                return WalkState::Continue;
            };
            let sniff_len = bytes.len().min(BINARY_SNIFF_BYTES);
            if bytes[..sniff_len].contains(&0) {
                return WalkState::Continue;
            }

            let budget_hint = remaining_ref.load(Ordering::Relaxed);
            if budget_hint == 0 {
                truncated_ref.store(true, Ordering::Relaxed);
                return WalkState::Quit;
            }

            let content = String::from_utf8_lossy(&bytes);
            let mut file_matches = Vec::new();
            let mut file_match_count = 0usize;

            'lines: for (line_idx, line) in content.lines().enumerate() {
                for capture in regex_ref.find_iter(line) {
                    file_match_count += 1;
                    if file_matches.len() < 50 {
                        file_matches.push(TextSearchMatch {
                            line: line_idx + 1,
                            column: line[..capture.start()].chars().count() + 1,
                            end_column: line[..capture.end()].chars().count() + 1,
                            preview: build_preview(line, capture.start(), capture.end()),
                        });
                    }
                    if file_match_count >= budget_hint {
                        break 'lines;
                    }
                }
            }

            if file_match_count == 0 {
                return WalkState::Continue;
            }

            let mut state = collected_ref
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let remaining = MAX_SEARCH_MATCHES.saturating_sub(state.total_matches);
            if remaining == 0 {
                state.truncated = true;
                truncated_ref.store(true, Ordering::Relaxed);
                remaining_ref.store(0, Ordering::Relaxed);
                return WalkState::Quit;
            }

            if file_match_count >= remaining {
                file_match_count = remaining;
                file_matches.truncate(remaining.min(50));
                state.total_matches += file_match_count;
                state.truncated = true;
                state.files.push(TextSearchFileResult {
                    path: normalized,
                    match_count: file_match_count,
                    matches: file_matches,
                });
                truncated_ref.store(true, Ordering::Relaxed);
                remaining_ref.store(0, Ordering::Relaxed);
                return WalkState::Quit;
            }

            state.total_matches += file_match_count;
            remaining_ref.store(
                MAX_SEARCH_MATCHES.saturating_sub(state.total_matches),
                Ordering::Relaxed,
            );
            state.files.push(TextSearchFileResult {
                path: normalized,
                match_count: file_match_count,
                matches: file_matches,
            });
            WalkState::Continue
        })
    });

    let mut state = collected
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    state
        .files
        .sort_by(|left, right| left.path.cmp(&right.path));
    let file_count = state.files.len();

    Ok(TextSearchResponse {
        files: state.files,
        file_count,
        total_matches: state.total_matches,
        truncated: state.truncated,
    })
}

fn compile_search_regex(query: &str, options: &TextSearchOptions) -> Result<Regex, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err("Search query cannot be empty.".to_string());
    }
    if trimmed.len() > 1000 {
        return Err("Search pattern too long (max 1000 characters).".to_string());
    }
    let pattern = if options.is_regex {
        trimmed.to_string()
    } else {
        regex::escape(trimmed)
    };
    let pattern = if options.whole_word {
        format!(r"\b(?:{pattern})\b")
    } else {
        pattern
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .size_limit(1 << 20)
        .build()
        .map_err(|error| format!("Invalid search pattern: {error}"))
}

fn glob_to_regex(pattern: &str) -> Result<Regex, String> {
    let normalized = pattern
        .replace('\\', "/")
        .trim()
        .trim_matches('/')
        .to_string();
    if normalized.is_empty() {
        return Err("Glob pattern cannot be empty.".to_string());
    }
    let mut regex_src = String::from("^");
    let chars: Vec<char> = normalized.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let current = chars[index];
        if current == '*' {
            if chars.get(index + 1).copied() == Some('*') {
                regex_src.push_str(".*");
                index += 2;
                continue;
            }
            regex_src.push_str("[^/]*");
            index += 1;
            continue;
        }
        if current == '?' {
            regex_src.push_str("[^/]");
            index += 1;
            continue;
        }
        if matches!(
            current,
            '.' | '+' | '(' | ')' | '|' | '^' | '$' | '{' | '}' | '[' | ']' | '\\'
        ) {
            regex_src.push('\\');
        }
        regex_src.push(current);
        index += 1;
    }
    regex_src.push('$');
    Regex::new(&regex_src).map_err(|error| format!("Invalid glob `{pattern}`: {error}"))
}

fn compile_globs(input: Option<&str>) -> Result<Vec<Regex>, String> {
    match input {
        None => Ok(Vec::new()),
        Some(value) => value
            .split([',', '\n'])
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(glob_to_regex)
            .collect(),
    }
}

fn matches_any(path: &str, patterns: &[Regex]) -> bool {
    patterns.iter().any(|pattern| pattern.is_match(path))
}

fn build_preview(line: &str, start: usize, end: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= MAX_PREVIEW_CHARS {
        return line.trim().to_string();
    }
    let start_char = line[..start].chars().count();
    let end_char = line[..end].chars().count();
    let context = MAX_PREVIEW_CHARS / 2;
    let slice_start = start_char.saturating_sub(context / 2);
    let slice_end = (end_char + context).min(chars.len());
    let mut preview: String = chars[slice_start..slice_end].iter().collect();
    if slice_start > 0 {
        preview = format!("...{preview}");
    }
    if slice_end < chars.len() {
        preview.push_str("...");
    }
    preview.trim().to_string()
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{TextSearchOptions, search_workspace_text_at_path};

    fn create_temp_dir(prefix: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("dimo-host-search-{prefix}-{unique}"));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn options(query: &str) -> TextSearchOptions {
        TextSearchOptions {
            query: query.to_string(),
            case_sensitive: false,
            whole_word: false,
            is_regex: false,
            include_pattern: None,
            exclude_pattern: None,
        }
    }

    fn path_string(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn search_rejects_empty_query() {
        let root = create_temp_dir("empty-query");
        let error = search_workspace_text_at_path(Path::new(&path_string(&root)), options("   "))
            .unwrap_err();
        let _ = fs::remove_dir_all(&root);
        assert!(error.to_string().contains("Search query cannot be empty"));
    }

    #[test]
    fn search_finds_text_and_reports_total_matches() {
        let root = create_temp_dir("find-text");
        fs::write(root.join("readme.md"), "hello vibe\nsecond vibe line").unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src").join("main.rs"), "fn vibe() {}").unwrap();

        let result = search_workspace_text_at_path(&root, options("vibe")).unwrap();
        let _ = fs::remove_dir_all(&root);

        assert_eq!(result.file_count, 2);
        assert_eq!(result.total_matches, 3);
        assert!(!result.truncated);
        assert!(
            result
                .files
                .iter()
                .any(|file| file.path == "readme.md" && file.match_count == 2)
        );
        assert!(result.files.iter().any(|file| file.path == "src/main.rs"
            && file.matches[0].line == 1
            && file.matches[0].column > 0));
    }
}
