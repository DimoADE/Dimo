use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use api_types::AgentKind;

use super::{AgentHistoryError, AgentHistorySource};

pub fn default_history_sources(agent_type: AgentKind) -> Vec<AgentHistorySource> {
    match agent_type {
        AgentKind::ClaudeCode => env_or_home_sources(agent_type, "CLAUDE_CONFIG_DIR", ".claude")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("projects"),
                ..source
            })
            .collect(),
        AgentKind::Codex => env_or_home_sources(agent_type, "CODEX_HOME", ".codex")
            .into_iter()
            .flat_map(|source| codex_history_roots(source.path, agent_type))
            .collect(),
        AgentKind::MuseCode => xdg_data_or_home_sources(agent_type, "muse")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("sessions"),
                ..source
            })
            .collect(),
        AgentKind::Opencode => xdg_data_or_home_sources(agent_type, "opencode")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("opencode.db"),
                ..source
            })
            .collect(),
        AgentKind::Antigravity => env_or_home_sources(agent_type, "GEMINI_HOME", ".gemini")
            .into_iter()
            .flat_map(|source| antigravity_history_roots(source.path))
            .map(|path| AgentHistorySource { agent_type, path })
            .collect(),
        AgentKind::Openclaw => env_or_home_sources(agent_type, "OPENCLAW_HOME", ".openclaw")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("agents"),
                ..source
            })
            .collect(),
        AgentKind::Cline => env_or_home_sources(agent_type, "CLINE_DIR", ".cline/data")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("tasks"),
                ..source
            })
            .collect(),
        AgentKind::Hermes => env_or_home_sources(agent_type, "HERMES_HOME", ".hermes")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("state.db"),
                ..source
            })
            .collect(),
        AgentKind::Codebuddy => {
            env_or_home_sources(agent_type, "CODEBUDDY_CONFIG_DIR", ".codebuddy")
                .into_iter()
                .map(|source| AgentHistorySource {
                    path: source.path.join("projects"),
                    ..source
                })
                .collect()
        }
        AgentKind::KimiCode => env_or_home_sources(agent_type, "KIMI_CODE_HOME", ".kimi-code")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("sessions"),
                ..source
            })
            .collect(),
        AgentKind::Pi => pi_history_sources(agent_type),
        AgentKind::Grok => env_or_home_sources(agent_type, "GROK_HOME", ".grok")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("sessions"),
                ..source
            })
            .collect(),
        AgentKind::Cursor => cursor_history_sources(agent_type),
        AgentKind::DeepseekHarness => env_or_home_sources(agent_type, "DSH_HOME", ".dsh")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("sessions"),
                ..source
            })
            .collect(),
        AgentKind::Qoder => env_or_home_sources(agent_type, "QODER_CONFIG_DIR", ".qoder")
            .into_iter()
            .map(|source| AgentHistorySource {
                path: source.path.join("projects"),
                ..source
            })
            .collect(),
        AgentKind::Omp => omp_history_sources(agent_type),
        // No verified on-disk history layout. An invented parser would import
        // the wrong files, so these agents stay empty until a format is known.
        AgentKind::Kiro
        | AgentKind::Auggie
        | AgentKind::Trae
        | AgentKind::CommandCode
        | AgentKind::ZCode
        | AgentKind::QaMock => Vec::new(),
    }
}

/// Resolve history locations from both the current process and Dimo's saved
/// per-Agent environment. Saved settings are considered first so custom homes
/// selected in Settings are immediately reflected by the import picker.
pub fn configured_history_sources(
    agent_type: AgentKind,
    configured_env: &HashMap<String, String>,
) -> Vec<AgentHistorySource> {
    let configured =
        match agent_type {
            AgentKind::ClaudeCode => configured_root(configured_env, "CLAUDE_CONFIG_DIR")
                .map(|path| path.join("projects")),
            AgentKind::Codex => None,
            AgentKind::MuseCode => configured_root(configured_env, "XDG_DATA_HOME")
                .map(|path| path.join("muse").join("sessions")),
            AgentKind::Opencode => configured_root(configured_env, "XDG_DATA_HOME")
                .map(|path| path.join("opencode").join("opencode.db")),
            AgentKind::Antigravity => configured_root(configured_env, "GEMINI_HOME"),
            AgentKind::Openclaw => {
                configured_root(configured_env, "OPENCLAW_HOME").map(|path| path.join("agents"))
            }
            AgentKind::Cline => {
                configured_root(configured_env, "CLINE_DIR").map(|path| path.join("tasks"))
            }
            AgentKind::Hermes => {
                configured_root(configured_env, "HERMES_HOME").map(|path| path.join("state.db"))
            }
            AgentKind::Codebuddy => configured_root(configured_env, "CODEBUDDY_CONFIG_DIR")
                .map(|path| path.join("projects")),
            AgentKind::KimiCode => {
                configured_root(configured_env, "KIMI_CODE_HOME").map(|path| path.join("sessions"))
            }
            AgentKind::Pi => configured_root(configured_env, "PI_CODING_AGENT_SESSION_DIR")
                .or_else(|| {
                    configured_root(configured_env, "PI_CODING_AGENT_DIR")
                        .map(|path| path.join("sessions"))
                }),
            AgentKind::Grok => {
                configured_root(configured_env, "GROK_HOME").map(|path| path.join("sessions"))
            }
            AgentKind::Cursor => configured_root(configured_env, "CURSOR_CONFIG_DIR"),
            AgentKind::DeepseekHarness => {
                configured_root(configured_env, "DEEPSEEK_ACP_SESSIONS_ROOT").or_else(|| {
                    configured_root(configured_env, "DSH_HOME").map(|path| path.join("sessions"))
                })
            }
            AgentKind::Qoder => configured_root(configured_env, "QODER_CONFIG_DIR")
                .map(|path| path.join("projects")),
            AgentKind::Omp => omp_sessions_dir(configured_env),
            AgentKind::Kiro
            | AgentKind::Auggie
            | AgentKind::Trae
            | AgentKind::CommandCode
            | AgentKind::ZCode
            | AgentKind::QaMock => None,
        }
        .into_iter()
        .collect::<Vec<_>>();

    let configured = if agent_type == AgentKind::Antigravity {
        configured
            .into_iter()
            .flat_map(antigravity_history_roots)
            .collect()
    } else if agent_type == AgentKind::Codex {
        configured_root(configured_env, "CODEX_HOME")
            .map(|path| {
                codex_history_roots(path, agent_type)
                    .into_iter()
                    .map(|source| source.path)
                    .collect()
            })
            .unwrap_or_default()
    } else {
        configured
    };

    let mut seen = BTreeSet::new();
    configured
        .into_iter()
        .map(|path| AgentHistorySource { agent_type, path })
        .chain(default_history_sources(agent_type))
        .filter(|source| seen.insert(source.path.clone()))
        .collect()
}

fn antigravity_history_roots(root: PathBuf) -> impl Iterator<Item = PathBuf> {
    [
        "antigravity-cli",
        "dimo-antigravity/antigravity-cli",
        "dimo-antigravity-api/antigravity-cli",
        "dimo-antigravity-account/antigravity-cli",
        "antigravity-acp",
    ]
    .into_iter()
    .map(move |folder| root.join(folder).join("conversations"))
}

fn codex_history_roots(home: PathBuf, agent_type: AgentKind) -> Vec<AgentHistorySource> {
    ["sessions", "archived_sessions"]
        .into_iter()
        .map(|folder| AgentHistorySource {
            agent_type,
            path: home.join(folder),
        })
        .collect()
}

fn configured_root(configured_env: &HashMap<String, String>, key: &str) -> Option<PathBuf> {
    configured_env
        .get(key)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .map(|path| expand_configured_history_path(path, dirs::home_dir().as_deref()))
}

pub(super) fn expand_configured_history_path(path: PathBuf, home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return path;
    };
    if path == Path::new("~") {
        return home.to_path_buf();
    }
    if let Ok(relative) = path.strip_prefix("~/") {
        return home.join(relative);
    }
    if path.is_relative() && !path.has_root() {
        return home.join(path);
    }
    path
}

fn env_or_home_sources(
    agent_type: AgentKind,
    env_var: &str,
    home_relative: &str,
) -> Vec<AgentHistorySource> {
    let mut sources = Vec::new();
    if let Ok(value) = std::env::var(env_var)
        && !value.trim().is_empty()
    {
        sources.push(AgentHistorySource {
            agent_type,
            path: expand_configured_history_path(PathBuf::from(value), dirs::home_dir().as_deref()),
        });
    }
    if let Some(source) = home_source(agent_type, home_relative) {
        sources.push(source);
    }
    sources
}

fn xdg_data_or_home_sources(agent_type: AgentKind, app_dir: &str) -> Vec<AgentHistorySource> {
    let mut sources = Vec::new();
    if let Ok(value) = std::env::var("XDG_DATA_HOME")
        && !value.trim().is_empty()
    {
        sources.push(AgentHistorySource {
            agent_type,
            path: PathBuf::from(value).join(app_dir),
        });
    }
    if let Some(data_dir) = dirs::home_dir().map(|home| home.join(".local").join("share")) {
        sources.push(AgentHistorySource {
            agent_type,
            path: data_dir.join(app_dir),
        });
    }
    sources
}

fn pi_history_sources(agent_type: AgentKind) -> Vec<AgentHistorySource> {
    pi_history_sources_from(
        std::env::var_os("PI_CODING_AGENT_SESSION_DIR"),
        std::env::var_os("PI_CODING_AGENT_DIR"),
        dirs::home_dir(),
        agent_type,
    )
}

pub(super) fn pi_history_sources_from(
    session_dir_env: Option<std::ffi::OsString>,
    agent_dir_env: Option<std::ffi::OsString>,
    home_dir: Option<PathBuf>,
    agent_type: AgentKind,
) -> Vec<AgentHistorySource> {
    if let Some(raw) = session_dir_env
        .filter(|value| !value.is_empty())
        .and_then(|value| value.into_string().ok())
    {
        let path = match home_dir.as_deref() {
            Some(home) => crate::pi_trust::expand_pi_home(&raw, home),
            None => PathBuf::from(raw),
        };
        return vec![AgentHistorySource { agent_type, path }];
    }
    let agent_dir = match agent_dir_env
        .filter(|value| !value.is_empty())
        .and_then(|value| value.into_string().ok())
    {
        Some(dir) => match home_dir.as_deref() {
            Some(home) => crate::pi_trust::expand_pi_home(&dir, home),
            None => PathBuf::from(dir),
        },
        None => match &home_dir {
            Some(home) => home.join(".pi/agent"),
            None => return Vec::new(),
        },
    };
    let path = pi_session_dir_from_settings(&agent_dir, home_dir.as_deref())
        .unwrap_or_else(|| agent_dir.join("sessions"));
    vec![AgentHistorySource { agent_type, path }]
}

fn omp_history_sources(agent_type: AgentKind) -> Vec<AgentHistorySource> {
    let mut environment = HashMap::new();
    if let Ok(value) = std::env::var("HOME") {
        environment.insert("HOME".to_string(), value);
    }
    if let Ok(value) = std::env::var("USERPROFILE") {
        environment.insert("USERPROFILE".to_string(), value);
    }
    if let Ok(value) = std::env::var("PI_CODING_AGENT_DIR") {
        environment.insert("PI_CODING_AGENT_DIR".to_string(), value);
    }
    let Some(path) = omp_sessions_dir(&environment) else {
        return Vec::new();
    };
    vec![AgentHistorySource { agent_type, path }]
}

fn omp_sessions_dir(environment: &HashMap<String, String>) -> Option<PathBuf> {
    let home = environment
        .get("HOME")
        .or_else(|| environment.get("USERPROFILE"))
        .map(PathBuf::from)
        .or_else(dirs::home_dir)?;
    let map = environment
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    Some(crate::omp_agent_dir(&home, &map).join("sessions"))
}

/// Honor `settings.json` `sessionDir` only when it is absolute after tilde
/// expansion. A relative value is resolved by Pi against the workspace cwd,
/// which this scanner does not have.
fn pi_session_dir_from_settings(agent_dir: &Path, home_dir: Option<&Path>) -> Option<PathBuf> {
    let raw = std::fs::read_to_string(agent_dir.join("settings.json")).ok()?;
    let settings: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let configured = settings
        .get("sessionDir")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let expanded = match home_dir {
        Some(home) => crate::pi_trust::expand_pi_home(configured, home),
        None => PathBuf::from(configured),
    };
    expanded.is_absolute().then_some(expanded)
}

fn cursor_history_sources(agent_type: AgentKind) -> Vec<AgentHistorySource> {
    let mut sources = Vec::new();
    if let Ok(value) = std::env::var("CURSOR_CONFIG_DIR")
        && !value.trim().is_empty()
    {
        sources.push(AgentHistorySource {
            agent_type,
            path: expand_configured_history_path(PathBuf::from(value), dirs::home_dir().as_deref()),
        });
    }
    if let Ok(value) = std::env::var("XDG_CONFIG_HOME")
        && !value.trim().is_empty()
    {
        sources.push(AgentHistorySource {
            agent_type,
            path: PathBuf::from(value).join("cursor"),
        });
    }
    if let Some(source) = home_source(agent_type, ".cursor") {
        sources.push(source);
    }
    sources
}

fn home_source(agent_type: AgentKind, home_relative: &str) -> Option<AgentHistorySource> {
    dirs::home_dir().map(|home| AgentHistorySource {
        agent_type,
        path: home.join(home_relative),
    })
}

pub(super) fn history_files(
    agent_type: AgentKind,
    path: &Path,
) -> Result<Vec<PathBuf>, AgentHistoryError> {
    if path.is_file() {
        return Ok(is_direct_text_history_file(agent_type, path)
            .then(|| path.to_path_buf())
            .into_iter()
            .collect());
    }

    let mut files = Vec::new();
    let mut visited = BTreeSet::new();
    collect_history_files(agent_type, path, &mut files, &mut visited)?;
    if agent_type == AgentKind::DeepseekHarness {
        files.retain(|file| {
            file.file_name().and_then(|name| name.to_str()) != Some("session.jsonl")
                || !file.with_file_name("session.jsonl.zstd").is_file()
        });
    }
    files.sort();
    Ok(files)
}

fn is_direct_text_history_file(agent_type: AgentKind, path: &Path) -> bool {
    if agent_type == AgentKind::Antigravity {
        return path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("session-"))
            && matches!(
                path.extension().and_then(|extension| extension.to_str()),
                Some("json") | Some("jsonl")
            );
    }
    is_text_history_file(agent_type, path)
}

fn collect_history_files(
    agent_type: AgentKind,
    path: &Path,
    files: &mut Vec<PathBuf>,
    visited: &mut BTreeSet<PathBuf>,
) -> Result<(), AgentHistoryError> {
    let canonical = std::fs::canonicalize(path).map_err(|error| AgentHistoryError::Read {
        path: path.to_path_buf(),
        error: error.to_string(),
    })?;
    if !visited.insert(canonical) {
        return Ok(());
    }
    let entries = std::fs::read_dir(path).map_err(|error| AgentHistoryError::Read {
        path: path.to_path_buf(),
        error: error.to_string(),
    })?;

    for entry in entries {
        let entry = entry.map_err(|error| AgentHistoryError::Read {
            path: path.to_path_buf(),
            error: error.to_string(),
        })?;
        let path = entry.path();
        let metadata =
            std::fs::symlink_metadata(&path).map_err(|error| AgentHistoryError::Read {
                path: path.clone(),
                error: error.to_string(),
            })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_history_files(agent_type, &path, files, visited)?;
        } else if is_text_history_file(agent_type, &path) {
            files.push(path);
        }
    }

    Ok(())
}

fn is_text_history_file(agent_type: AgentKind, path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    if agent_type == AgentKind::KimiCode {
        return name == Some("wire.jsonl");
    }
    if agent_type == AgentKind::Grok {
        return name == Some("updates.jsonl");
    }
    if agent_type == AgentKind::DeepseekHarness {
        return name == Some("session.jsonl") || name == Some("session.jsonl.zstd");
    }
    if agent_type == AgentKind::MuseCode {
        return name == Some("session.jsonl");
    }
    if agent_type == AgentKind::Antigravity {
        return name.is_some_and(|name| name.starts_with("session-"))
            && matches!(
                path.extension().and_then(|extension| extension.to_str()),
                Some("json") | Some("jsonl")
            )
            && path
                .parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                == Some("chats");
    }
    matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("json") | Some("jsonl")
    )
}
