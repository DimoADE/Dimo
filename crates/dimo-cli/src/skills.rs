//! Embedded progressive skill Markdown guides (`dimo skills list`, `dimo skills get <topic>`,
//! and `dimo skills installed`).
//!
//! Guides are compiled directly into the binary via `include_str!` so CLI help
//! and topic guides are always 100% version-locked to the active binary.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use crate::output::CliError;

#[derive(Debug, Clone, Copy)]
pub struct SkillTopic {
    pub topic: &'static str,
    pub title: &'static str,
    pub triggers: &'static str,
    pub markdown: &'static str,
}

const TOPICS: &[SkillTopic] = &[
    SkillTopic {
        topic: "orchestration",
        title: "Multi-Agent Orchestration, Sessions, Projects & Worktrees",
        triggers: "status, search, agent-context, env capabilities/links/topology, task delegate/status/cancel, session launch/list/read/send/wait/cancel/info/create/pending, project, worktree",
        markdown: include_str!("../skills/orchestration.md"),
    },
    SkillTopic {
        topic: "workspace",
        title: "Host Lifecycle, Coding Agents, Worktrees, Editor Files & PTY Terminals",
        triggers: "open, serve, host login/logout/status/pairing/tunnel, agent list/models/detail/install, worktree list/show/create/rm/git-status/diff/ps, file open/diff/open-changed, terminal list/create/read/send/wait/close",
        markdown: include_str!("../skills/workspace.md"),
    },
    SkillTopic {
        topic: "bots",
        title: "Bot v2 Items, Workers, Memory, Automations & Groups",
        triggers: "item create/update/list/resolve, worker dispatch/batch-dispatch/inspect/steer/respond/cancel, bot memory/automation/list/get/create/update, group, space",
        markdown: include_str!("../skills/bots.md"),
    },
    SkillTopic {
        topic: "handoffs",
        title: "Cross-Agent, Bot-to-Bot & Session-to-Bot Handoffs",
        triggers: "session hand-to-bot, worker transfer, session transfer (fork / merge_back)",
        markdown: include_str!("../skills/handoffs.md"),
    },
    SkillTopic {
        topic: "browser",
        title: "Built-in Browser Automation (22 Operations)",
        triggers: "browser tabs/open/navigate/close/snapshot/console/screenshot/prefer/click/hover/type/press/select/eval/upload/dialog/wait/storage/cookie/pdf/profile/annotations",
        markdown: include_str!("../skills/browser.md"),
    },
    SkillTopic {
        topic: "pulse",
        title: "Pulse Event Automation",
        triggers: "pulse catalog/event-define/event-emit/timer/rule-save/rule-dry-run/subscribe",
        markdown: include_str!("../skills/pulse.md"),
    },
    SkillTopic {
        topic: "workflow",
        title: "Dual-Primitive Workflow DAGs",
        triggers: "workflow catalog/read/write/patch/validate/publish/start/inspect/debug/pause/resume/cancel/step/approve",
        markdown: include_str!("../skills/workflow.md"),
    },
    SkillTopic {
        topic: "connectors",
        title: "Built-in SaaS Connectors, Google Guided Setup, Approvals & Async Secrets",
        triggers: "connector list/tools/call, google, slack, linear, github, bot offer, bot google-setup, ask, secret offer, approval request, feedback check/commit",
        markdown: include_str!("../skills/connectors.md"),
    },
    SkillTopic {
        topic: "plugins",
        title: "Unified Plugin Runtime, Authoring & Isolated `dimo x` Extensions",
        triggers: "plugin list/info/enable/disable/install/update/uninstall/logs/doctor/marketplace/mcp-status/invoke/cli-alias/init/validate/build/test/dev/pack, dimo x",
        markdown: include_str!("../skills/plugins.md"),
    },
];

#[cfg(test)]
pub fn all_topics() -> &'static [SkillTopic] {
    TOPICS
}

pub fn list_topics_value() -> Value {
    let rows: Vec<Value> = TOPICS
        .iter()
        .map(|entry| {
            json!({
                "topic": entry.topic,
                "title": entry.title,
                "triggers": entry.triggers,
                "command": format!("dimo skills get {}", entry.topic),
            })
        })
        .collect();
    Value::Array(rows)
}

pub fn get_topic(raw_topic: &str) -> Result<&'static SkillTopic, CliError> {
    let normalized = raw_topic.trim().to_ascii_lowercase();
    let canonical = match normalized.as_str() {
        "bot" | "bot_v2" | "workers" | "worker" | "items" | "item" => "bots",
        "handoff" | "transfer" => "handoffs",
        "sessions" | "session" | "tasks" | "task" | "projects" => "orchestration",
        "agent" | "agents" | "worktrees" | "worktree" | "file" | "files" | "terminal"
        | "terminals" | "host" | "serve" | "open" | "workbench" => "workspace",
        "workflows" | "dag" => "workflow",
        "connector" | "secrets" | "secret" | "google" | "slack" | "linear" | "github" | "ask" => {
            "connectors"
        }
        "plugin" | "x" | "ext" => "plugins",
        other => other,
    };

    TOPICS
        .iter()
        .find(|entry| entry.topic == canonical)
        .ok_or_else(|| {
            let valid: Vec<&str> = TOPICS.iter().map(|t| t.topic).collect();
            CliError::not_found(
                "skill_topic_not_found",
                format!("Unknown skill topic `{raw_topic}`."),
            )
            .with_hint(format!(
                "Available topics: {}. Run `dimo skills list` for details.",
                valid.join(", ")
            ))
        })
}

/// List built-in embedded CLI skill topics together with installed skills discovered
/// in `~/.dimo/skills` and common agent skill directories.
pub fn list_installed_skills_value() -> Value {
    let dirs = default_skill_search_dirs();
    list_installed_skills_in(&dirs)
}

pub fn list_installed_skills_in(search_dirs: &[(String, PathBuf)]) -> Value {
    let mut installed = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let mut searched = Vec::with_capacity(search_dirs.len());

    for (source, dir) in search_dirs {
        searched.push(json!({
            "source": source,
            "path": dir.display().to_string(),
            "exists": dir.is_dir(),
        }));
        if !dir.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for child in children {
            let skill_file = if child.is_dir() {
                let candidate = child.join("SKILL.md");
                if candidate.is_file() {
                    Some(candidate)
                } else {
                    None
                }
            } else if child
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            {
                Some(child.clone())
            } else {
                None
            };

            let Some(skill_md) = skill_file else {
                continue;
            };
            let canonical_key = skill_md
                .canonicalize()
                .unwrap_or_else(|_| skill_md.clone())
                .display()
                .to_string();
            if !seen_paths.insert(canonical_key) {
                continue;
            }
            let fallback_name = if skill_md.file_name().and_then(|n| n.to_str()) == Some("SKILL.md")
            {
                skill_md
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .unwrap_or("unnamed")
                    .to_string()
            } else {
                skill_md
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or("unnamed")
                    .to_string()
            };
            let (name, description) = parse_skill_frontmatter(&skill_md, &fallback_name);
            installed.push(json!({
                "name": name,
                "description": description,
                "source": source,
                "path": skill_md.display().to_string(),
            }));
        }
    }

    json!({
        "builtIn": list_topics_value(),
        "installed": installed,
        "searchDirs": searched,
    })
}

fn default_skill_search_dirs() -> Vec<(String, PathBuf)> {
    let mut dirs = Vec::new();
    if let Some(home) = dirs::home_dir() {
        dirs.push(("dimo".to_string(), home.join(".dimo").join("skills")));
        dirs.push(("agents".to_string(), home.join(".agents").join("skills")));
        dirs.push(("claude".to_string(), home.join(".claude").join("skills")));
        dirs.push(("codex".to_string(), home.join(".codex").join("skills")));
        dirs.push(("cursor".to_string(), home.join(".cursor").join("skills")));
    }
    if let Ok(cwd) = std::env::current_dir() {
        let project_agents = cwd.join(".agents").join("skills");
        if project_agents.is_dir() {
            dirs.push(("project-agents".to_string(), project_agents));
        }
        let project_claude = cwd.join(".claude").join("skills");
        if project_claude.is_dir() {
            dirs.push(("project-claude".to_string(), project_claude));
        }
    }
    dirs
}

fn parse_skill_frontmatter(path: &Path, fallback_name: &str) -> (String, Option<String>) {
    let Ok(text) = fs::read_to_string(path) else {
        return (fallback_name.to_string(), None);
    };
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (fallback_name.to_string(), None);
    }
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v
                .trim()
                .trim_matches(|c| c == '"' || c == '\'')
                .trim()
                .to_string();
            if val.is_empty() {
                continue;
            }
            match key.as_str() {
                "name" if name.is_none() => name = Some(val),
                "description" if description.is_none() => description = Some(val),
                _ => {}
            }
        }
    }
    (
        name.unwrap_or_else(|| fallback_name.to_string()),
        description,
    )
}
