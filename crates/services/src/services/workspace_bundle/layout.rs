use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};

use uuid::Uuid;

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Sanitize a single directory segment for cross-platform filesystem safety.
pub fn sanitize_dir_segment(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
            prev_dash = ch == '-';
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.contains("..") {
        out = out.replace("..", "-");
    }
    let trimmed = out.trim_matches(|c: char| matches!(c, '.' | '-' | '_') || c.is_whitespace());
    if trimmed.is_empty() || is_windows_reserved_name(trimmed) {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_windows_reserved_name(name: &str) -> bool {
    let upper = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    WINDOWS_RESERVED_NAMES.contains(&upper.as_str())
}

pub(super) fn is_valid_single_dir_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || matches!(trimmed, "." | "..")
        || trimmed.contains(['/', '\\', ':'])
        || trimmed.contains("..")
        || trimmed.chars().any(char::is_control)
        || is_windows_reserved_name(trimmed)
    {
        return false;
    }
    let mut comps = Path::new(trimmed).components();
    matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(_)), None)
    )
}

/// Compute `<base_dir>/<sanitized-primary-project-slug>/<workspace-short-id>`,
/// avoiding collisions if that directory already exists on disk.
pub fn compute_bundle_container_dir(
    base_dir: &Path,
    primary_project_name: &str,
    workspace_id: Uuid,
) -> PathBuf {
    let project_dir =
        base_dir.join(sanitize_dir_segment(primary_project_name, "workspace").to_ascii_lowercase());
    let simple = workspace_id.simple().to_string();
    let short_id = &simple[..8];
    let first = project_dir.join(short_id);
    if !first.exists() {
        return first;
    }
    for suffix in 2..=1000 {
        let candidate = project_dir.join(format!("{short_id}-{suffix}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    project_dir.join(simple)
}

fn path_normal_segments(repo_path: &Path, fallback_name: &str) -> Vec<String> {
    let mut segments: Vec<String> = repo_path
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => {
                let s = sanitize_dir_segment(&part.to_string_lossy(), "");
                (!s.is_empty()).then_some(s)
            }
            _ => None,
        })
        .collect();
    if segments.is_empty() {
        segments.push(sanitize_dir_segment(fallback_name, "repo"));
    }
    segments
}

fn slug_for_depth(segments: &[String], depth: usize) -> String {
    let start = segments
        .len()
        .saturating_sub(depth.min(segments.len()).max(1));
    sanitize_dir_segment(&segments[start..].join("-"), "repo")
}

/// Disambiguate member worktree directory names across a batch of bundle members.
pub fn disambiguate_member_dir_names(members: &[(Uuid, PathBuf, String)]) -> HashMap<Uuid, String> {
    let mut result = HashMap::with_capacity(members.len());
    if members.is_empty() {
        return result;
    }
    let entries: Vec<(Uuid, Vec<String>)> = members
        .iter()
        .map(|(id, path, fb)| (*id, path_normal_segments(path, fb)))
        .collect();
    let mut depths = vec![1usize; entries.len()];
    let mut candidates: Vec<String> = entries
        .iter()
        .map(|(_, segs)| slug_for_depth(segs, 1))
        .collect();

    loop {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for name in &candidates {
            *counts.entry(name.to_ascii_lowercase()).or_insert(0) += 1;
        }
        let mut progressed = false;
        for idx in 0..entries.len() {
            if counts
                .get(&candidates[idx].to_ascii_lowercase())
                .copied()
                .unwrap_or(0)
                > 1
                && depths[idx] < entries[idx].1.len()
            {
                depths[idx] += 1;
                candidates[idx] = slug_for_depth(&entries[idx].1, depths[idx]);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }

    let mut used = HashSet::with_capacity(entries.len());
    for (idx, (id, _)) in entries.iter().enumerate() {
        let base = &candidates[idx];
        let assigned = if used.insert(base.to_ascii_lowercase()) {
            base.clone()
        } else {
            (2usize..)
                .map(|n| format!("{base}-{n}"))
                .find(|c| used.insert(c.to_ascii_lowercase()))
                .expect("infinite numeric suffix range")
        };
        result.insert(*id, assigned);
    }
    result
}

/// Disambiguate a single new member's directory name against existing member directory names.
pub fn disambiguate_new_member_dir_name(
    existing_names: &[String],
    repo_path: &Path,
    fallback_name: &str,
) -> String {
    let used: HashSet<String> = existing_names
        .iter()
        .map(|n| n.trim().to_ascii_lowercase())
        .filter(|n| !n.is_empty())
        .collect();
    let segments = path_normal_segments(repo_path, fallback_name);
    for depth in 1..=segments.len() {
        let candidate = slug_for_depth(&segments, depth);
        if !used.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    let base = slug_for_depth(&segments, segments.len());
    (2usize..)
        .map(|n| format!("{base}-{n}"))
        .find(|c| !used.contains(&c.to_ascii_lowercase()))
        .expect("infinite numeric suffix range")
}
