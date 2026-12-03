//! Per-Bot Home skill discovery (`<bot_home>/skills/<name>/SKILL.md`) and
//! Host-managed skill projection directory helpers.

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use super::{SKILLS_DIR, path_safety::sha256_hex};

/// Marker file placed inside Host-managed workspace skill projection root directories
/// (e.g. `<bot_home>/.agents/.dimo-bot-skill-projection`,
/// `<bot_home>/.claude/.dimo-bot-skill-projection`) so Bot Home file listings,
/// bundle exports, and watchers ignore runtime projections cleanly.
pub const BOT_SKILL_PROJECTION_MARKER: &str = ".dimo-bot-skill-projection";

/// Marker file placed inside copied projected skill directories so Host sync can
/// safely update or prune only Host-managed skill projections.
pub const BOT_SKILL_MANAGED_MARKER: &str = ".dimo-bot-skill-managed";

/// Top-level Agent workspace skill root directory names that Dimo Host may project
/// into a Bot Home so Agent CLIs natively discover `dimo-bot` and per-Bot skills.
pub const BOT_SKILL_PROJECTION_DIRS: &[&str] = &[
    ".agents",
    ".claude",
    ".codex",
    ".gemini",
    ".opencode",
    ".cursor",
    ".pi",
    ".grok",
    ".codebuddy",
    ".kimi-code",
    ".dsh",
    ".qoder",
    ".kiro",
    ".augment",
    ".trae",
    ".commandcode",
    ".zcode",
    ".cline",
    ".clinerules",
];

/// Metadata summary for a per-Bot skill stored at `<bot_home>/skills/<id>/SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotHomeSkillSummary {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub relative_path: String,
    pub content_hash: String,
}

/// Returns `true` if `dir` is a Host-managed skill projection root directory.
pub fn is_bot_skill_projection_dir(dir: &Path) -> bool {
    dir.join(BOT_SKILL_PROJECTION_MARKER).is_file()
}

/// Returns `true` if `segment` is a Host-managed skill projection directory or marker name.
pub fn is_bot_skill_projection_segment(segment: &str) -> bool {
    segment == BOT_SKILL_PROJECTION_MARKER
        || segment == BOT_SKILL_MANAGED_MARKER
        || BOT_SKILL_PROJECTION_DIRS.contains(&segment)
}

/// Discovers valid per-Bot skills under `<bot_home>/skills/<id>/SKILL.md`,
/// sorted deterministically by skill directory `id`.
pub fn discover_bot_home_skills(bot_home: &Path) -> Vec<BotHomeSkillSummary> {
    let skills_root = bot_home.join(SKILLS_DIR);
    let Ok(entries) = fs::read_dir(&skills_root) else {
        return Vec::new();
    };

    let mut skills = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() || file_type.is_symlink() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().trim().to_string();
        if id.is_empty() || id.starts_with('.') {
            continue;
        }

        let skill_md_path = entry.path().join("SKILL.md");
        if !skill_md_path.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&skill_md_path) else {
            continue;
        };

        let (fm_name, fm_description) = parse_skill_frontmatter(&raw);
        let name = fm_name.unwrap_or_else(|| id.clone());
        let relative_path = format!("{SKILLS_DIR}/{id}/SKILL.md");
        let content_hash = sha256_hex(raw.as_bytes());

        skills.push(BotHomeSkillSummary {
            id,
            name,
            description: fm_description,
            relative_path,
            content_hash,
        });
    }

    skills.sort_by(|a, b| a.id.cmp(&b.id));
    skills
}

/// Computes a deterministic fingerprint over all discovered per-Bot skills.
///
/// Returns an empty string when no per-Bot skills exist so pre-existing
/// `.dimo/context-state.json` baselines without `skills_hash` do not emit spurious diffs.
pub fn compute_bot_skills_hash(skills: &[BotHomeSkillSummary]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut payload = String::new();
    for skill in skills {
        payload.push_str(&skill.id);
        payload.push(':');
        payload.push_str(&skill.content_hash);
        payload.push('\n');
    }
    sha256_hex(payload.as_bytes())
}

fn parse_skill_frontmatter(raw: &str) -> (Option<String>, Option<String>) {
    let mut lines = raw.lines();
    let Some(first) = lines.next() else {
        return (None, None);
    };
    if first.trim() != "---" {
        return (None, None);
    }

    let mut name: Option<String> = None;
    let mut description: Option<String> = None;

    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if let Some((key, value)) = trimmed.split_once(':') {
            let key = key.trim();
            let cleaned = unquote_yaml_scalar(value.trim());
            if cleaned.is_empty() {
                continue;
            }
            match key {
                "name" if name.is_none() => name = Some(cleaned),
                "description" if description.is_none() => description = Some(cleaned),
                _ => {}
            }
        }
    }

    (name, description)
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        return trimmed[1..trimmed.len() - 1].trim().to_string();
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn discovers_per_bot_skills_and_parses_frontmatter() {
        let tmp = TempDir::new().expect("tempdir");
        let bot_home = tmp.path();

        let skill_a = bot_home.join("skills/release-helper");
        fs::create_dir_all(&skill_a).unwrap();
        fs::write(
            skill_a.join("SKILL.md"),
            "---\nname: release-helper\ndescription: \"Tag and publish releases safely.\"\n---\n\n# Release Helper\n",
        )
        .unwrap();

        let skill_b = bot_home.join("skills/alpha-audit");
        fs::create_dir_all(&skill_b).unwrap();
        fs::write(skill_b.join("SKILL.md"), "# Alpha Audit\nNo frontmatter.\n").unwrap();

        // Directory without SKILL.md is ignored.
        fs::create_dir_all(bot_home.join("skills/empty-dir")).unwrap();

        let discovered = discover_bot_home_skills(bot_home);
        assert_eq!(discovered.len(), 2);
        assert_eq!(discovered[0].id, "alpha-audit");
        assert_eq!(discovered[0].name, "alpha-audit");
        assert_eq!(discovered[0].description, None);
        assert_eq!(discovered[0].relative_path, "skills/alpha-audit/SKILL.md");

        assert_eq!(discovered[1].id, "release-helper");
        assert_eq!(discovered[1].name, "release-helper");
        assert_eq!(
            discovered[1].description.as_deref(),
            Some("Tag and publish releases safely.")
        );

        let hash1 = compute_bot_skills_hash(&discovered);
        fs::write(
            skill_a.join("SKILL.md"),
            "---\nname: release-helper\ndescription: Updated description.\n---\n",
        )
        .unwrap();
        let hash2 = compute_bot_skills_hash(&discover_bot_home_skills(bot_home));
        assert_ne!(hash1, hash2);
    }
}
