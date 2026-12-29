use super::*;

/// Kimi Code CLI v2.x (`@moonshot-ai/kimi-code`) only triggers its env-var model
/// overlay (`__kimi_env__` / `__kimi_env_model__`) when both `KIMI_MODEL_NAME`
/// and `KIMI_MODEL_API_KEY` are non-empty; a bare `KIMI_API_KEY` is ignored.
/// Project `KIMI_API_KEY` (+ optional `KIMI_BASE_URL`) into `KIMI_MODEL_*`
/// without overwriting explicit user overrides.
pub(super) fn apply_kimi_native_launch_env(env: &mut HashMap<String, String>) {
    let Ok(kimi_id) = AgentId::parse("kimi_code") else {
        return;
    };
    let Some(policy) = built_in_auth_mode_policy(&kimi_id) else {
        return;
    };
    if resolved_auth_mode(&kimi_id, policy, env) != "official_api" {
        return;
    }
    let Some(api_key) = env
        .get("KIMI_API_KEY")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    else {
        return;
    };
    if env
        .get("KIMI_MODEL_API_KEY")
        .is_none_or(|value| value.trim().is_empty())
    {
        env.insert("KIMI_MODEL_API_KEY".to_string(), api_key);
    }
    if env
        .get("KIMI_MODEL_PROVIDER_TYPE")
        .is_none_or(|value| value.trim().is_empty())
    {
        env.insert("KIMI_MODEL_PROVIDER_TYPE".to_string(), "kimi".to_string());
    }
    if env
        .get("KIMI_MODEL_BASE_URL")
        .is_none_or(|value| value.trim().is_empty())
        && let Some(base_url) = env
            .get("KIMI_BASE_URL")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    {
        env.insert("KIMI_MODEL_BASE_URL".to_string(), base_url);
    }
    if env
        .get("KIMI_MODEL_NAME")
        .is_none_or(|value| value.trim().is_empty())
    {
        let model_name = kimi_config_model_name(env).unwrap_or_else(|| {
            let base_url = env
                .get("KIMI_MODEL_BASE_URL")
                .or_else(|| env.get("KIMI_BASE_URL"))
                .map(String::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            if base_url.contains("kimi.com/coding") || base_url.contains("kimi.ai/coding") {
                "kimi-for-coding".to_string()
            } else {
                "kimi-k2.5".to_string()
            }
        });
        env.insert("KIMI_MODEL_NAME".to_string(), model_name);
    }
}

pub(super) fn kimi_config_model_name(env: &HashMap<String, String>) -> Option<String> {
    let mut dirs = Vec::new();
    if let Some(home) = env
        .get("KIMI_CODE_HOME")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        dirs.push(PathBuf::from(home));
    } else if let Some(home) = std::env::var_os("KIMI_CODE_HOME").filter(|value| !value.is_empty())
    {
        dirs.push(PathBuf::from(home));
    }
    if let Some(home) = env
        .get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
    {
        dirs.push(home.join(".kimi-code"));
        dirs.push(home.join(".kimi"));
    }
    for dir in dirs {
        let Ok(text) = std::fs::read_to_string(dir.join("config.toml")) else {
            continue;
        };
        let Ok(table) = text.parse::<toml::Table>() else {
            continue;
        };
        let Some(default_model) = table
            .get("default_model")
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|value| {
                !value.is_empty() && *value != "dimo" && !value.starts_with("managed:")
            })
        else {
            continue;
        };
        if let Some(model) = table
            .get("models")
            .and_then(toml::Value::as_table)
            .and_then(|models| models.get(default_model))
            .and_then(toml::Value::as_table)
            .and_then(|entry| entry.get("model"))
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Some(model.to_string());
        }
        return Some(default_model.to_string());
    }
    None
}

pub(super) fn apply_omp_native_launch_env(env: &mut HashMap<String, String>) {
    let home = env
        .get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .map(PathBuf::from)
        .or_else(dirs::home_dir);
    let Some(home) = home else {
        return;
    };
    let map = env
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let agent_dir = crate::omp_auth::agent_dir(&home, &map);
    env.insert(
        "PI_CODING_AGENT_DIR".to_string(),
        agent_dir.to_string_lossy().into_owned(),
    );
    env.remove("PI_ACP_ENABLE_EMBEDDED_CONTEXT");
    env.remove("PI_ACP_ENABLE_EXTENSION_COMMANDS");
    env.remove("PI_ACP_PI_COMMAND");
    env.remove("PI_CODING_AGENT_SESSION_DIR");
}

pub(super) fn dsh_config_dir(env: &HashMap<String, String>) -> PathBuf {
    if let Some(home) = env
        .get("DSH_HOME")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        return PathBuf::from(home);
    }
    if let Some(home) = std::env::var_os("DSH_HOME").filter(|value| !value.is_empty()) {
        return PathBuf::from(home);
    }
    env.get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .map(|home| home.join(".dsh"))
        .unwrap_or_else(|| PathBuf::from(".dsh"))
}

pub(super) fn sanitize_and_read_dsh_credentials(dsh_dir: &Path) -> Option<String> {
    let path = dsh_dir.join(".credentials.yaml");
    let text = std::fs::read_to_string(&path).ok()?;
    let mut doc: serde_json::Value = serde_yaml::from_str(&text).ok()?;
    let root = doc.as_object_mut()?;
    let mut mutated = false;
    let stray: Vec<(String, serde_json::Value)> = root
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "version" | "records" | "refs"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if !stray.is_empty() {
        mutated = true;
        for (key, _) in &stray {
            root.remove(key);
        }
    }
    if root.get("version").and_then(serde_json::Value::as_u64) != Some(1) {
        root.insert(
            "version".to_string(),
            serde_json::Value::Number(serde_json::Number::from(1)),
        );
        mutated = true;
    }
    if !stray.is_empty() {
        let refs = root
            .entry("refs")
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        if !refs.is_object() {
            *refs = serde_json::Value::Object(serde_json::Map::new());
        }
        if let Some(refs_obj) = refs.as_object_mut() {
            for (key, value) in stray {
                if value.is_string() {
                    refs_obj.entry(key).or_insert(value);
                }
            }
        }
    }
    let api_key = root
        .get("refs")
        .and_then(serde_json::Value::as_object)
        .and_then(|refs| {
            refs.get("DEEPSEEK_API_KEY")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    refs.values()
                        .find_map(|value| value.as_str().map(str::trim))
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                })
        });
    if mutated && let Ok(serialized) = serde_yaml::to_string(&doc) {
        let _ = std::fs::write(&path, serialized);
    }
    api_key
}

pub(super) fn apply_dsh_native_launch_env(env: &mut HashMap<String, String>) {
    let dsh_dir = dsh_config_dir(env);
    let credential_key = sanitize_and_read_dsh_credentials(&dsh_dir);
    let has_env_key = env
        .get("DEEPSEEK_API_KEY")
        .map(|value| value.trim())
        .is_some_and(|value| !value.is_empty());
    if !has_env_key && let Some(api_key) = credential_key {
        env.insert("DEEPSEEK_API_KEY".to_string(), api_key);
    }
    if let Some(base_url) = env.get("DEEPSEEK_BASE_URL").cloned() {
        let normalized = base_url.trim().trim_end_matches('/').to_string();
        if normalized.is_empty() {
            env.remove("DEEPSEEK_BASE_URL");
        } else {
            env.insert("DEEPSEEK_BASE_URL".to_string(), normalized);
        }
    }
    if env.contains_key("DEEPSEEK_ACP_PROVIDER") {
        env.insert(
            "DEEPSEEK_ACP_PROVIDER".to_string(),
            "deepseek-official".to_string(),
        );
    }
}

/// Carry Grok's native `ui.permission_mode` into the launch env so new sessions
/// honor the settings UI after an auth-mode change (which rewrites env_json
/// without copying `GROK_PERMISSION_MODE`).
pub(super) fn apply_grok_native_launch_env(env: &mut HashMap<String, String>) {
    if env
        .get("GROK_PERMISSION_MODE")
        .map(|value| value.trim())
        .is_some_and(|value| !value.is_empty())
    {
        return;
    }
    if let Some(mode) = read_grok_permission_mode(env) {
        env.insert("GROK_PERMISSION_MODE".to_string(), mode);
    }
}

pub(super) fn grok_config_dir(env: &HashMap<String, String>) -> PathBuf {
    if let Some(home) = env
        .get("GROK_HOME")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        return PathBuf::from(home);
    }
    if let Some(home) = std::env::var_os("GROK_HOME") {
        return PathBuf::from(home);
    }
    env.get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .map(|home| home.join(".grok"))
        .unwrap_or_else(|| PathBuf::from(".grok"))
}

pub(super) fn read_grok_permission_mode(env: &HashMap<String, String>) -> Option<String> {
    let path = grok_config_dir(env).join("config.toml");
    let text = std::fs::read_to_string(path).ok()?;
    let value: toml::Value = toml::from_str(&text).ok()?;
    let mode = value
        .get("ui")
        .and_then(|ui| ui.get("permission_mode"))
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    Some(match mode {
        "bypassPermissions" => "always-approve".to_string(),
        "default" => "ask".to_string(),
        other => other.to_string(),
    })
}

pub(super) const CODEX_APPROVAL_POLICIES: &[&str] = &["untrusted", "on-request", "never"];
pub(super) const CODEX_SANDBOX_MODES: &[&str] =
    &["read-only", "workspace-write", "danger-full-access"];

/// Seed `INITIAL_AGENT_MODE` from `~/.codex/config.toml` before launch.
/// codex-acp re-sends its own approval/sandbox preset every turn; without this
/// the adapter default `agent` silently overrides the user's config (#442).
/// An explicit non-empty env value wins.
pub(super) fn apply_codex_initial_agent_mode(env: &mut HashMap<String, String>) {
    if env
        .get("INITIAL_AGENT_MODE")
        .map(|value| value.trim())
        .is_some_and(|value| !value.is_empty())
    {
        return;
    }
    if let Some(mode) = read_codex_initial_agent_mode(env) {
        env.insert("INITIAL_AGENT_MODE".to_string(), mode);
    }
}

pub(super) fn codex_config_dir(env: &HashMap<String, String>) -> PathBuf {
    if let Some(home) = env
        .get("CODEX_HOME")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        return PathBuf::from(home);
    }
    if let Some(home) = std::env::var_os("CODEX_HOME") {
        return PathBuf::from(home);
    }
    env.get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .map(|home| home.join(".codex"))
        .unwrap_or_else(|| PathBuf::from(".codex"))
}

pub fn codex_uses_chatgpt_subscription(env: &HashMap<String, String>) -> bool {
    let Some(auth) = read_json_object(&codex_config_dir(env).join("auth.json")) else {
        return false;
    };
    auth.get("auth_mode").and_then(Value::as_str) == Some("chatgpt")
}

pub(super) fn read_codex_initial_agent_mode(env: &HashMap<String, String>) -> Option<String> {
    let text = std::fs::read_to_string(codex_config_dir(env).join("config.toml")).ok()?;
    codex_initial_agent_mode_from_toml(&text)
}

/// Map a `~/.codex/config.toml` sandbox/approval pair onto the preset id
/// codex-acp accepts. `None` leaves the adapter default in place.
pub(crate) fn codex_initial_agent_mode_from_toml(raw_toml: &str) -> Option<String> {
    let table = raw_toml.parse::<toml::Table>().ok()?;
    if table.contains_key("default_permissions") {
        return None;
    }
    let approval = table
        .get("approval_policy")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .map(|value| match value {
            "on-failure" => "on-request",
            other => other,
        })
        .filter(|value| CODEX_APPROVAL_POLICIES.contains(value));
    let never = approval == Some("never");
    let sandbox = table
        .get("sandbox_mode")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|value| CODEX_SANDBOX_MODES.contains(value))?;
    Some(
        match sandbox {
            "read-only" => "read-only",
            "workspace-write" if never => "agent",
            "workspace-write" => "workspace-write",
            "danger-full-access" if never => "agent-full-access",
            "danger-full-access" => "workspace-write",
            _ => return None,
        }
        .to_string(),
    )
}

/// Point `pi` at the same native files Dimo projected, and export the active
/// provider's API key as `PI_API_KEY` for legacy `$PI_API_KEY` configs and ACP
/// launch compatibility without mutating `~/.pi/agent/auth.json`.
pub fn apply_pi_native_launch_env(home: &Path, env: &mut HashMap<String, String>) {
    let agent_dir = pi_agent_dir(home, env);
    if env
        .get("PI_CODING_AGENT_DIR")
        .map(|value| value.trim())
        .is_none_or(|value| value.is_empty())
    {
        env.insert(
            "PI_CODING_AGENT_DIR".to_string(),
            agent_dir.to_string_lossy().into_owned(),
        );
    }
    if env
        .get("PI_API_KEY")
        .map(|value| value.trim())
        .is_some_and(|value| !value.is_empty())
    {
        return;
    }
    if let Some(key) = read_pi_default_provider_key(&agent_dir) {
        env.insert("PI_API_KEY".to_string(), key);
    }
}

/// Point `pi-acp` at a spawnable `pi` command.
///
/// pi-acp defaults to `pi.cmd` + `shell: true` on Windows. Prefer a same-stem
/// `.exe` when one exists so Node can spawn without a shell. If only a batch
/// shim is present, keep that absolute path so pi-acp can still start the
/// session. `requested` is the user-configured command, not a previously
/// resolved path.
pub fn bind_pi_acp_pi_command(env: &mut HashMap<String, String>, requested: Option<&str>) {
    let requested = requested.map(str::trim).filter(|value| !value.is_empty());
    if let Some(path) = resolve_pi_acp_command(requested, env.get("PATH").map(String::as_str)) {
        env.insert(
            PI_COMMAND_ENV.to_string(),
            path.as_os_str().to_string_lossy().into_owned(),
        );
        return;
    }
    match requested {
        Some(requested) => {
            env.insert(PI_COMMAND_ENV.to_string(), requested.to_string());
        }
        None => {
            env.remove(PI_COMMAND_ENV);
        }
    }
}

pub fn resolve_pi_acp_command(
    requested: Option<&str>,
    search_path: Option<&str>,
) -> Option<PathBuf> {
    let search_path = search_path
        .map(OsStr::new)
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"));
    let search_path = search_path.as_deref();
    if let Some(requested) = requested {
        if let Some(path) = resolve_explicit_pi_path(requested) {
            return Some(path);
        }
        if let Some(path) = lookup_pi_on_path(&pi_lookup_names(requested), search_path) {
            return Some(path);
        }
    }
    lookup_pi_on_path(&pi_lookup_names("pi"), search_path)
}

pub(super) fn resolve_explicit_pi_path(command: &str) -> Option<PathBuf> {
    let path = Path::new(command);
    if !(path.is_absolute() || command.contains(['/', '\\'])) {
        return None;
    }
    if !path.is_file() {
        return None;
    }
    Some(prefer_pi_spawn_path(path.to_path_buf()))
}

pub(super) fn pi_lookup_names(requested: &str) -> Vec<String> {
    let requested = requested.trim();
    if requested.is_empty() {
        return Vec::new();
    }
    if Path::new(requested).extension().is_some() {
        return vec![requested.to_string()];
    }
    #[cfg(windows)]
    {
        vec![
            format!("{requested}.exe"),
            format!("{requested}.com"),
            format!("{requested}.cmd"),
            format!("{requested}.bat"),
            requested.to_string(),
        ]
    }
    #[cfg(not(windows))]
    {
        vec![requested.to_string()]
    }
}

pub(super) fn lookup_pi_on_path(names: &[String], search_path: Option<&OsStr>) -> Option<PathBuf> {
    let search_path = search_path?;
    let mut shim_fallback = None;
    for dir in split_paths(search_path) {
        for name in names {
            let candidate = dir.join(name);
            if !candidate.is_file() {
                continue;
            }
            if published_cli_shim_agent(&candidate).is_some() {
                if shim_fallback.is_none() {
                    shim_fallback = published_cli_shim_target(&candidate)
                        .map(prefer_pi_spawn_path)
                        .or_else(|| Some(prefer_pi_spawn_path(candidate)));
                }
                continue;
            }
            return Some(prefer_pi_spawn_path(candidate));
        }
    }
    shim_fallback
}

pub(super) fn prefer_pi_spawn_path(path: PathBuf) -> PathBuf {
    let preferred = workspace_utils::process::prefer_direct_spawn_executable(&path);
    if published_cli_shim_agent(&preferred).is_some()
        && let Some(target) = published_cli_shim_target(&preferred)
    {
        return workspace_utils::process::prefer_direct_spawn_executable(target);
    }
    if published_cli_shim_agent(&path).is_some()
        && let Some(target) = published_cli_shim_target(&path)
    {
        return workspace_utils::process::prefer_direct_spawn_executable(target);
    }
    preferred
}

pub(super) fn pi_agent_dir(home: &Path, env: &HashMap<String, String>) -> PathBuf {
    env.get("PI_CODING_AGENT_DIR")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| expand_pi_home(value, home))
        .unwrap_or_else(|| home.join(".pi/agent"))
}

pub(super) fn expand_pi_home(path: &str, home: &Path) -> PathBuf {
    if path == "~" {
        home.to_path_buf()
    } else if let Some(relative) = path.strip_prefix("~/") {
        home.join(relative)
    } else {
        PathBuf::from(path)
    }
}

pub(super) fn read_pi_default_provider_key(agent_dir: &Path) -> Option<String> {
    let settings = read_json_object(&agent_dir.join("settings.json")).unwrap_or(Value::Null);
    let auth = read_json_object(&agent_dir.join("auth.json")).unwrap_or(Value::Null);
    let models = read_json_object(&agent_dir.join("models.json")).unwrap_or(Value::Null);
    let default_provider = settings
        .get("defaultProvider")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(provider) = default_provider {
        let key = pi_stored_api_key(&auth, provider);
        if !key.is_empty() {
            return Some(key);
        }
        let inline = pi_inline_literal_api_key(&models, provider);
        if !inline.is_empty() {
            return Some(inline);
        }
    }
    auth.as_object()
        .and_then(|entries| {
            entries.iter().find_map(|(id, entry)| {
                let key = pi_auth_entry_key(entry);
                (!key.is_empty()).then_some(key).or_else(|| {
                    let inline = pi_inline_literal_api_key(&models, id);
                    (!inline.is_empty()).then_some(inline)
                })
            })
        })
        .or_else(|| {
            models
                .get("providers")
                .and_then(Value::as_object)
                .and_then(|providers| {
                    providers.keys().find_map(|id| {
                        let inline = pi_inline_literal_api_key(&models, id);
                        (!inline.is_empty()).then_some(inline)
                    })
                })
        })
}

pub(super) fn pi_stored_api_key(auth: &Value, provider: &str) -> String {
    auth.get(provider)
        .map(pi_auth_entry_key)
        .unwrap_or_default()
}

pub(super) fn pi_auth_entry_key(entry: &Value) -> String {
    ["key", "apiKey", "api_key"]
        .iter()
        .find_map(|name| {
            entry
                .get(*name)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

pub(super) fn pi_inline_literal_api_key(models: &Value, provider: &str) -> String {
    let Some(value) = models
        .get("providers")
        .and_then(|providers| providers.get(provider))
        .and_then(|node| node.get("apiKey").or_else(|| node.get("api_key")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with('$') || value.starts_with('!') {
        return String::new();
    }
    value.to_string()
}

pub(super) fn read_json_object(path: &Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    let value = serde_json::from_slice::<Value>(&bytes).ok()?;
    value.is_object().then_some(value)
}

pub fn auto_approve_mode_for_launch(
    agent_id: &AgentId,
    env: &HashMap<String, String>,
) -> AgentAutoApproveMode {
    match agent_id.as_str() {
        "claude_code" => {
            if crate::end_turn_usage::read_claude_default_permission_mode(env).as_deref()
                == Some("bypassPermissions")
            {
                AgentAutoApproveMode::Yolo
            } else {
                AgentAutoApproveMode::Off
            }
        }
        "codex" => {
            let mode = env
                .get("INITIAL_AGENT_MODE")
                .map(String::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .or_else(|| read_codex_initial_agent_mode(env));
            if matches!(
                mode.as_deref(),
                Some("agent-full-access" | "full-access" | "danger-full-access")
            ) {
                AgentAutoApproveMode::Yolo
            } else {
                AgentAutoApproveMode::Off
            }
        }
        "grok" => {
            let mode = env.get("GROK_PERMISSION_MODE").map(String::as_str);
            if grok_mode_skips_permission_prompts(mode.map(str::trim)) {
                AgentAutoApproveMode::Yolo
            } else {
                AgentAutoApproveMode::Off
            }
        }
        "omp" => {
            if read_omp_approval_mode(env).as_deref() == Some("yolo") {
                AgentAutoApproveMode::Yolo
            } else {
                AgentAutoApproveMode::Off
            }
        }
        _ => AgentAutoApproveMode::Off,
    }
}

pub(super) fn read_omp_approval_mode(env: &HashMap<String, String>) -> Option<String> {
    let home = env
        .get("HOME")
        .or_else(|| env.get("USERPROFILE"))
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let btree_env: std::collections::BTreeMap<String, String> =
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let config_path = crate::omp_auth::agent_dir(&home, &btree_env).join("config.yml");
    let text = std::fs::read_to_string(config_path).ok()?;
    let value: serde_yaml::Value = serde_yaml::from_str(&text).ok()?;
    value
        .get("tools")
        .and_then(|tools| tools.get("approvalMode"))
        .and_then(serde_yaml::Value::as_str)
        .map(str::trim)
        .filter(|mode| !mode.is_empty())
        .map(str::to_string)
}

pub(super) fn grok_mode_skips_permission_prompts(mode: Option<&str>) -> bool {
    matches!(mode, Some("always-approve" | "bypassPermissions"))
}

pub(super) fn grok_cli_permission_mode(mode: Option<&str>) -> Option<&'static str> {
    match mode {
        Some("auto") => Some("auto"),
        Some("acceptEdits") => Some("acceptEdits"),
        Some("dontAsk") => Some("dontAsk"),
        Some("plan") => Some("plan"),
        _ => None,
    }
}
