//! Multi-instance git host configuration and host-mapping registry.
//!
//! Enables local/self-hosted Gitea instances to operate in parallel with GitHub
//! and Azure DevOps by resolving remote and PR URLs against:
//! 1. Per-repository git config (`dimo.giteaUrl`, `dimo.giteaToken`, `dimo.gitHostProvider`, ...)
//! 2. Environment variables (`DIMO_GITEA_INSTANCES`, `GITEA_URL`, `GITEA_TOKEN`, ...)
//! 3. Dedicated config file (`<dimo_data_dir>/git_hosts.json` or `~/.dimo/git_hosts.json`)
//! 4. Hostname heuristic (`gitea.*` / `*.gitea.*` / `gitea`)

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;
use url::Url;

use super::types::ProviderKind;

const GIT_HOSTS_FILENAME: &str = "git_hosts.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedGitUrl {
    pub scheme: Option<String>,
    pub host: String,
    pub port: Option<u16>,
    /// Path component without leading slash, e.g. `"owner/repo.git"` or `"subpath/owner/repo/pulls/1"`.
    pub path: String,
    pub is_ssh: bool,
}

impl ParsedGitUrl {
    /// Parse an HTTP(S) URL, `ssh://` URL, or SCP-style SSH remote (`git@host:owner/repo.git`).
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }

        if trimmed.contains("://") {
            let parsed = Url::parse(trimmed).ok()?;
            let host = parsed.host_str()?.to_ascii_lowercase();
            let scheme = parsed.scheme().to_ascii_lowercase();
            let is_ssh = scheme == "ssh" || scheme == "git+ssh";
            let path = parsed.path().trim_start_matches('/').to_string();
            return Some(Self {
                scheme: Some(scheme),
                host,
                port: parsed.port(),
                path,
                is_ssh,
            });
        }

        // SCP-style SSH: `[user@]host:path`
        let colon_idx = trimmed.find(':')?;
        let host_part = &trimmed[..colon_idx];
        let path_part = &trimmed[colon_idx + 1..];

        // Reject Windows drive paths like `C:\...` or local file paths containing separators before ':'
        if host_part.contains('/') || host_part.contains('\\') || host_part.len() <= 1 {
            return None;
        }

        let host = host_part
            .rsplit_once('@')
            .map(|(_, h)| h)
            .unwrap_or(host_part)
            .trim()
            .to_ascii_lowercase();
        if host.is_empty() {
            return None;
        }

        Some(Self {
            scheme: None,
            host,
            port: None,
            path: path_part.trim_start_matches('/').to_string(),
            is_ssh: true,
        })
    }

    pub fn effective_http_port(&self) -> Option<u16> {
        if let Some(port) = self.port {
            return Some(port);
        }
        match self.scheme.as_deref() {
            Some("http") => Some(80),
            Some("https") => Some(443),
            _ => None,
        }
    }

    /// Derive an HTTP(S) base URL from this parsed remote/PR URL.
    pub fn inferred_base_url(&self) -> String {
        let scheme = match self.scheme.as_deref() {
            Some("http") => "http",
            Some("https") => "https",
            _ => "https",
        };
        match self.port {
            Some(port)
                if !(self.is_ssh
                    || (scheme == "http" && port == 80)
                    || (scheme == "https" && port == 443)) =>
            {
                format!("{scheme}://{}:{port}", self.host)
            }
            _ => format!("{scheme}://{}", self.host),
        }
    }
}

/// Configuration for a single self-hosted or local Gitea instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiteaInstanceConfig {
    /// Base web URL of the Gitea instance (e.g. `"http://localhost:3000"` or `"https://git.local/gitea"`).
    #[serde(alias = "baseUrl", alias = "url")]
    pub base_url: String,
    /// Personal Access Token used as `Authorization: token <token>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Optional SSH host (with optional `:port`, e.g. `"localhost:2222"` or `"git.local"`).
    #[serde(default, alias = "sshHost", skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    /// Additional host or `host:port` aliases that resolve to this instance.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Skip TLS certificate verification for self-signed local instances.
    #[serde(default, alias = "insecureSkipVerify", alias = "insecure")]
    pub insecure_skip_verify: bool,
}

impl GiteaInstanceConfig {
    pub fn normalized_base_url(&self) -> String {
        self.base_url.trim().trim_end_matches('/').to_string()
    }

    pub fn base_path_prefix(&self) -> Option<String> {
        let parsed = Url::parse(self.base_url.trim()).ok()?;
        let path = parsed.path().trim_matches('/');
        if path.is_empty() {
            None
        } else {
            Some(path.to_string())
        }
    }

    fn parsed_base(&self) -> Option<ParsedGitUrl> {
        let raw = self.base_url.trim();
        if raw.contains("://") {
            ParsedGitUrl::parse(raw)
        } else {
            ParsedGitUrl::parse(&format!("https://{raw}"))
        }
    }

    fn matches_http(&self, parsed: &ParsedGitUrl) -> bool {
        if let Some(base) = self.parsed_base()
            && base.host == parsed.host
            && base.effective_http_port() == parsed.effective_http_port()
            && path_matches_prefix(&parsed.path, &base.path)
        {
            return true;
        }
        self.aliases
            .iter()
            .any(|alias| alias_matches_http(alias, parsed))
    }

    fn matches_ssh_explicit(&self, parsed: &ParsedGitUrl) -> bool {
        if let Some(ssh_host) = self.ssh_host.as_deref()
            && host_spec_matches_ssh(ssh_host, parsed)
        {
            return true;
        }
        self.aliases
            .iter()
            .any(|alias| host_spec_matches_ssh(alias, parsed))
    }

    fn matches_base_host(&self, host: &str) -> bool {
        self.parsed_base()
            .is_some_and(|base| base.host.eq_ignore_ascii_case(host))
    }
}

/// Top-level schema for `<dimo_data_dir>/git_hosts.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitHostsFileConfig {
    #[serde(default, alias = "giteaInstances", alias = "gitea_instances")]
    pub gitea: Vec<GiteaInstanceConfig>,
}

/// Per-repository git config override read from `dimo.*` keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoGitHostOverride {
    pub provider: Option<ProviderKind>,
    pub base_url: Option<String>,
    pub token: Option<String>,
    pub ssh_host: Option<String>,
    pub insecure_skip_verify: bool,
}

/// Registry that resolves repository and PR URLs to configured git hosts.
#[derive(Debug, Clone, Default)]
pub struct GitHostRegistry {
    gitea_instances: Vec<GiteaInstanceConfig>,
    repo_override: Option<RepoGitHostOverride>,
    default_gitea_token: Option<String>,
}

impl GitHostRegistry {
    pub fn new(gitea_instances: Vec<GiteaInstanceConfig>) -> Self {
        Self {
            gitea_instances,
            repo_override: None,
            default_gitea_token: None,
        }
    }

    pub fn from_sources(
        repo_override: Option<RepoGitHostOverride>,
        env_instances: Vec<GiteaInstanceConfig>,
        file_instances: Vec<GiteaInstanceConfig>,
        default_gitea_token: Option<String>,
    ) -> Self {
        let mut instances = Vec::new();

        if let Some(ref ov) = repo_override
            && let Some(ref base_url) = ov.base_url
            && !base_url.trim().is_empty()
        {
            instances.push(GiteaInstanceConfig {
                base_url: base_url.trim().to_string(),
                token: ov.token.clone(),
                ssh_host: ov.ssh_host.clone(),
                aliases: Vec::new(),
                insecure_skip_verify: ov.insecure_skip_verify,
            });
        }

        instances.extend(env_instances);
        instances.extend(file_instances);

        Self {
            gitea_instances: instances,
            repo_override,
            default_gitea_token: default_gitea_token.filter(|t| !t.trim().is_empty()),
        }
    }

    /// Load registry from per-repo git config, environment variables, and `git_hosts.json`.
    pub fn load(repo_path: Option<&Path>) -> Self {
        let repo_override = repo_path.and_then(load_repo_git_host_override);

        let instances_env = std::env::var("DIMO_GITEA_INSTANCES").ok();
        let gitea_url_env = std::env::var("GITEA_URL").ok();
        let gitea_token_env = std::env::var("GITEA_TOKEN").ok();
        let gitea_ssh_host_env = std::env::var("GITEA_SSH_HOST").ok();
        let gitea_insecure_env = std::env::var("GITEA_INSECURE_SKIP_VERIFY").ok();

        let (env_instances, default_token) = parse_env_gitea_instances(
            instances_env.as_deref(),
            gitea_url_env.as_deref(),
            gitea_token_env.as_deref(),
            gitea_ssh_host_env.as_deref(),
            gitea_insecure_env.as_deref(),
        );

        let file_instances = load_file_gitea_instances();

        Self::from_sources(repo_override, env_instances, file_instances, default_token)
    }

    /// Resolve a remote or PR URL to a configured or repo-overridden Gitea instance.
    ///
    /// Returns `None` for standard GitHub/Azure URLs unless explicitly mapped.
    pub fn resolve_gitea(&self, url: &str) -> Option<GiteaInstanceConfig> {
        let parsed = ParsedGitUrl::parse(url)?;

        // 1. Check explicitly configured Gitea instances (repo config -> env -> git_hosts.json).
        if let Some(matched) = self.match_configured_instance(&parsed) {
            return Some(self.apply_token_fallbacks(matched));
        }

        // 2. If repo git config explicitly declares `dimo.gitHostProvider = gitea`,
        //    derive the Gitea instance directly from this URL.
        if let Some(ref ov) = self.repo_override
            && ov.provider == Some(ProviderKind::Gitea)
            && !is_known_non_gitea_host(&parsed)
        {
            let base_url = ov
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| parsed.inferred_base_url());
            return Some(self.apply_token_fallbacks(GiteaInstanceConfig {
                base_url,
                token: ov.token.clone(),
                ssh_host: ov.ssh_host.clone(),
                aliases: Vec::new(),
                insecure_skip_verify: ov.insecure_skip_verify,
            }));
        }

        None
    }

    /// Build a Gitea config for an auto-detected `gitea.*` hostname not explicitly listed in config.
    pub fn fallback_gitea_for_url(&self, url: &str) -> Option<GiteaInstanceConfig> {
        let parsed = ParsedGitUrl::parse(url)?;
        let config = GiteaInstanceConfig {
            base_url: parsed.inferred_base_url(),
            token: None,
            ssh_host: None,
            aliases: Vec::new(),
            insecure_skip_verify: self
                .repo_override
                .as_ref()
                .is_some_and(|ov| ov.insecure_skip_verify),
        };
        Some(self.apply_token_fallbacks(config))
    }

    fn match_configured_instance(&self, parsed: &ParsedGitUrl) -> Option<GiteaInstanceConfig> {
        if !parsed.is_ssh {
            return self
                .gitea_instances
                .iter()
                .find(|inst| inst.matches_http(parsed))
                .cloned();
        }

        // For SSH remotes, prefer explicit `ssh_host` or `aliases` matches first.
        if let Some(inst) = self
            .gitea_instances
            .iter()
            .find(|inst| inst.matches_ssh_explicit(parsed))
        {
            return Some(inst.clone());
        }

        // Fall back to matching `base_url` hostname when unambiguous.
        let matching_by_host: Vec<&GiteaInstanceConfig> = self
            .gitea_instances
            .iter()
            .filter(|inst| inst.matches_base_host(&parsed.host))
            .collect();
        if matching_by_host.len() == 1 {
            return Some(matching_by_host[0].clone());
        }

        None
    }

    fn apply_token_fallbacks(&self, mut config: GiteaInstanceConfig) -> GiteaInstanceConfig {
        let has_token = config
            .token
            .as_deref()
            .is_some_and(|t| !t.trim().is_empty());
        if !has_token {
            if let Some(ref ov) = self.repo_override
                && let Some(ref repo_token) = ov.token
                && !repo_token.trim().is_empty()
            {
                config.token = Some(repo_token.trim().to_string());
            } else if let Some(ref default_token) = self.default_gitea_token {
                config.token = Some(default_token.clone());
            }
        }
        config
    }
}

pub fn is_gitea_hostname(host: &str) -> bool {
    let host_lower = host.trim().to_ascii_lowercase();
    host_lower == "gitea"
        || host_lower.starts_with("gitea.")
        || host_lower.contains(".gitea.")
}

fn is_known_non_gitea_host(parsed: &ParsedGitUrl) -> bool {
    let host = parsed.host.as_str();
    host == "github.com"
        || host.ends_with(".github.com")
        || host == "dev.azure.com"
        || host == "ssh.dev.azure.com"
        || host.ends_with(".visualstudio.com")
}

fn path_matches_prefix(url_path: &str, base_path: &str) -> bool {
    let prefix = base_path.trim_matches('/');
    if prefix.is_empty() {
        return true;
    }
    let normalized_url_path = url_path.trim_start_matches('/');
    normalized_url_path == prefix
        || normalized_url_path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn parse_host_spec(spec: &str) -> Option<(String, Option<u16>, Option<String>)> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("://") {
        let parsed = ParsedGitUrl::parse(trimmed)?;
        let port = if parsed.is_ssh {
            parsed.port
        } else {
            parsed.effective_http_port()
        };
        return Some((parsed.host, port, parsed.scheme));
    }

    let without_user = trimmed
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(trimmed);

    // Handle bracketed IPv6 `[::1]:3000` or `[::1]`
    if without_user.starts_with('[') {
        if let Some(end_bracket) = without_user.find(']') {
            let host = without_user[..=end_bracket].to_ascii_lowercase();
            let rest = &without_user[end_bracket + 1..];
            let port = rest.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
            return Some((host, port, None));
        }
        return None;
    }

    if let Some((host, port_str)) = without_user.rsplit_once(':')
        && let Ok(port) = port_str.parse::<u16>()
    {
        return Some((host.to_ascii_lowercase(), Some(port), None));
    }

    Some((without_user.to_ascii_lowercase(), None, None))
}

fn alias_matches_http(alias: &str, parsed: &ParsedGitUrl) -> bool {
    let Some((host, port, _)) = parse_host_spec(alias) else {
        return false;
    };
    if host != parsed.host {
        return false;
    }
    match port {
        Some(expected_port) => parsed.effective_http_port() == Some(expected_port),
        None => true,
    }
}

fn host_spec_matches_ssh(spec: &str, parsed: &ParsedGitUrl) -> bool {
    let Some((host, port, _)) = parse_host_spec(spec) else {
        return false;
    };
    if host != parsed.host {
        return false;
    }
    match port {
        Some(expected_port) => parsed.port.unwrap_or(22) == expected_port,
        None => true,
    }
}

pub fn parse_git_hosts_json(raw: &str) -> Result<GitHostsFileConfig, serde_json::Error> {
    serde_json::from_str(raw)
}

/// Parse Gitea instance definitions from environment variables.
///
/// Supported formats:
/// - `DIMO_GITEA_INSTANCES`: JSON array of `GiteaInstanceConfig`, OR semicolon-separated
///   entries of `url` / `url|token` (e.g. `http://localhost:3000|tok1;https://git.local|tok2`).
/// - `GITEA_URL` + optional `GITEA_TOKEN` + optional `GITEA_SSH_HOST` + optional `GITEA_INSECURE_SKIP_VERIFY`.
pub fn parse_env_gitea_instances(
    instances_var: Option<&str>,
    gitea_url: Option<&str>,
    gitea_token: Option<&str>,
    gitea_ssh_host: Option<&str>,
    gitea_insecure: Option<&str>,
) -> (Vec<GiteaInstanceConfig>, Option<String>) {
    let mut instances = Vec::new();
    let trimmed_token = gitea_token
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let insecure_flag = gitea_insecure.is_some_and(parse_bool_flag);

    if let Some(raw) = instances_var.map(str::trim).filter(|s| !s.is_empty()) {
        if raw.starts_with('[') {
            match serde_json::from_str::<Vec<GiteaInstanceConfig>>(raw) {
                Ok(parsed) => instances.extend(parsed),
                Err(err) => warn!("Failed to parse DIMO_GITEA_INSTANCES JSON: {err}"),
            }
        } else if raw.starts_with('{') {
            match serde_json::from_str::<GitHostsFileConfig>(raw) {
                Ok(parsed) => instances.extend(parsed.gitea),
                Err(err) => warn!("Failed to parse DIMO_GITEA_INSTANCES object JSON: {err}"),
            }
        } else {
            for entry in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let (url_part, token_part) = match entry.split_once('|') {
                    Some((u, t)) => (u.trim(), Some(t.trim()).filter(|s| !s.is_empty())),
                    None => (entry, None),
                };
                if !url_part.is_empty() {
                    instances.push(GiteaInstanceConfig {
                        base_url: url_part.to_string(),
                        token: token_part.map(ToOwned::to_owned),
                        ssh_host: None,
                        aliases: Vec::new(),
                        insecure_skip_verify: insecure_flag,
                    });
                }
            }
        }
    }

    if let Some(url) = gitea_url.map(str::trim).filter(|s| !s.is_empty()) {
        instances.push(GiteaInstanceConfig {
            base_url: url.to_string(),
            token: trimmed_token.clone(),
            ssh_host: gitea_ssh_host
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            aliases: Vec::new(),
            insecure_skip_verify: insecure_flag,
        });
    }

    (instances, trimmed_token)
}

fn parse_bool_flag(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn git_hosts_config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(explicit) = std::env::var("DIMO_GIT_HOSTS_CONFIG")
        && !explicit.trim().is_empty()
    {
        paths.push(PathBuf::from(explicit.trim()));
        return paths;
    }

    let primary = utils::assets::host_data_dir().join(GIT_HOSTS_FILENAME);
    paths.push(primary.clone());

    if let Some(home) = dirs::home_dir() {
        let fallback = home.join(".dimo").join(GIT_HOSTS_FILENAME);
        if fallback != primary {
            paths.push(fallback);
        }
    }

    paths
}

fn load_file_gitea_instances() -> Vec<GiteaInstanceConfig> {
    let mut instances = Vec::new();
    for path in git_hosts_config_paths() {
        if !path.is_file() {
            continue;
        }
        match std::fs::read_to_string(&path) {
            Ok(raw) => match parse_git_hosts_json(&raw) {
                Ok(parsed) => instances.extend(parsed.gitea),
                Err(err) => warn!(
                    "Failed to parse git hosts config at {}: {err}",
                    path.display()
                ),
            },
            Err(err) => warn!(
                "Failed to read git hosts config at {}: {err}",
                path.display()
            ),
        }
    }
    instances
}

/// Read per-repository git host configuration from `git config`.
///
/// Supported keys:
/// - `dimo.gitHostProvider` (`gitea` | `github` | `azure_devops`)
/// - `dimo.giteaUrl` (or `dimo.gitHostUrl`)
/// - `dimo.giteaToken` (or `dimo.gitHostToken`)
/// - `dimo.giteaSshHost`
/// - `dimo.giteaInsecure` (`true` / `false`)
pub fn load_repo_git_host_override(repo_path: &Path) -> Option<RepoGitHostOverride> {
    let repo = git2::Repository::discover(repo_path).ok()?;
    let config = repo.config().ok()?.snapshot().ok()?;

    let get_str = |key: &str| -> Option<String> {
        config
            .get_string(key)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };

    let provider = get_str("dimo.gitHostProvider").and_then(|val| {
        match val.to_ascii_lowercase().as_str() {
            "gitea" | "forgejo" => Some(ProviderKind::Gitea),
            "github" | "git_hub" => Some(ProviderKind::GitHub),
            "azure" | "azure_devops" | "azuredevops" => Some(ProviderKind::AzureDevOps),
            _ => None,
        }
    });

    let base_url = get_str("dimo.giteaUrl").or_else(|| {
        if provider == Some(ProviderKind::Gitea) {
            get_str("dimo.gitHostUrl")
        } else {
            None
        }
    });
    let token = get_str("dimo.giteaToken").or_else(|| get_str("dimo.gitHostToken"));
    let ssh_host = get_str("dimo.giteaSshHost");
    let insecure_skip_verify = config.get_bool("dimo.giteaInsecure").unwrap_or(false);

    let effective_provider = provider.or_else(|| base_url.as_ref().map(|_| ProviderKind::Gitea));

    if effective_provider.is_none()
        && base_url.is_none()
        && token.is_none()
        && ssh_host.is_none()
        && !insecure_skip_verify
    {
        return None;
    }

    Some(RepoGitHostOverride {
        provider: effective_provider,
        base_url,
        token,
        ssh_host,
        insecure_skip_verify,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_https_custom_port_and_ssh_urls() {
        let http = ParsedGitUrl::parse("http://localhost:3000/alice/demo.git").unwrap();
        assert_eq!(http.scheme.as_deref(), Some("http"));
        assert_eq!(http.host, "localhost");
        assert_eq!(http.port, Some(3000));
        assert_eq!(http.path, "alice/demo.git");
        assert!(!http.is_ssh);

        let https = ParsedGitUrl::parse("https://gitea.local/org/repo").unwrap();
        assert_eq!(https.scheme.as_deref(), Some("https"));
        assert_eq!(https.host, "gitea.local");
        assert_eq!(https.effective_http_port(), Some(443));
        assert!(!https.is_ssh);

        let scp = ParsedGitUrl::parse("git@git.local:team/service.git").unwrap();
        assert_eq!(scp.scheme, None);
        assert_eq!(scp.host, "git.local");
        assert_eq!(scp.port, None);
        assert_eq!(scp.path, "team/service.git");
        assert!(scp.is_ssh);

        let ssh_port = ParsedGitUrl::parse("ssh://git@localhost:2222/team/service.git").unwrap();
        assert_eq!(ssh_port.scheme.as_deref(), Some("ssh"));
        assert_eq!(ssh_port.host, "localhost");
        assert_eq!(ssh_port.port, Some(2222));
        assert_eq!(ssh_port.path, "team/service.git");
        assert!(ssh_port.is_ssh);
    }

    #[test]
    fn resolves_local_gitea_in_parallel_with_github() {
        let registry = GitHostRegistry::new(vec![
            GiteaInstanceConfig {
                base_url: "http://localhost:3000".to_string(),
                token: Some("local-pat".to_string()),
                ssh_host: Some("localhost:2222".to_string()),
                aliases: vec!["127.0.0.1:3000".to_string()],
                insecure_skip_verify: false,
            },
            GiteaInstanceConfig {
                base_url: "https://git.corp.lan/gitea".to_string(),
                token: Some("corp-pat".to_string()),
                ssh_host: Some("git.corp.lan".to_string()),
                aliases: vec![],
                insecure_skip_verify: true,
            },
        ]);

        // GitHub stays unmapped by Gitea registry so GitHubProvider handles it in parallel
        assert!(
            registry
                .resolve_gitea("https://github.com/octocat/hello-world.git")
                .is_none()
        );
        assert!(
            registry
                .resolve_gitea("git@github.com:octocat/hello-world.git")
                .is_none()
        );

        // Local Gitea HTTP + custom port
        let local_http = registry
            .resolve_gitea("http://localhost:3000/alice/app.git")
            .expect("should resolve localhost:3000");
        assert_eq!(local_http.base_url, "http://localhost:3000");
        assert_eq!(local_http.token.as_deref(), Some("local-pat"));

        // Local Gitea alias
        let local_alias = registry
            .resolve_gitea("http://127.0.0.1:3000/alice/app/pulls/5")
            .expect("should resolve alias");
        assert_eq!(local_alias.base_url, "http://localhost:3000");

        // Local Gitea SSH custom port
        let local_ssh = registry
            .resolve_gitea("ssh://git@localhost:2222/alice/app.git")
            .expect("should resolve ssh_host");
        assert_eq!(local_ssh.base_url, "http://localhost:3000");
        assert_eq!(local_ssh.token.as_deref(), Some("local-pat"));

        // Different port on localhost does NOT false-match
        assert!(
            registry
                .resolve_gitea("http://localhost:4000/alice/app.git")
                .is_none()
        );

        // Second Gitea instance with subpath & SCP SSH
        let corp_http = registry
            .resolve_gitea("https://git.corp.lan/gitea/team/core.git")
            .expect("should resolve subpath instance");
        assert_eq!(corp_http.token.as_deref(), Some("corp-pat"));
        assert!(corp_http.insecure_skip_verify);

        let corp_ssh = registry
            .resolve_gitea("git@git.corp.lan:team/core.git")
            .expect("should resolve corp ssh");
        assert_eq!(corp_ssh.base_url, "https://git.corp.lan/gitea");
    }

    #[test]
    fn parses_json_and_env_instance_configs() {
        let json = r#"{
            "gitea": [
                {
                    "baseUrl": "http://localhost:3000",
                    "token": "tok-1",
                    "sshHost": "localhost:2222",
                    "aliases": ["192.168.1.10:3000"]
                }
            ]
        }"#;
        let parsed = parse_git_hosts_json(json).expect("valid git_hosts.json");
        assert_eq!(parsed.gitea.len(), 1);
        assert_eq!(parsed.gitea[0].base_url, "http://localhost:3000");
        assert_eq!(parsed.gitea[0].ssh_host.as_deref(), Some("localhost:2222"));

        let (env_list, default_tok) = parse_env_gitea_instances(
            Some("http://localhost:3000|tokA;https://git.local|tokB"),
            Some("http://192.168.1.50:3000"),
            Some("tokC"),
            Some("192.168.1.50:2222"),
            Some("true"),
        );
        assert_eq!(env_list.len(), 3);
        assert_eq!(env_list[0].token.as_deref(), Some("tokA"));
        assert_eq!(env_list[1].base_url, "https://git.local");
        assert_eq!(env_list[2].base_url, "http://192.168.1.50:3000");
        assert_eq!(env_list[2].token.as_deref(), Some("tokC"));
        assert_eq!(env_list[2].ssh_host.as_deref(), Some("192.168.1.50:2222"));
        assert!(env_list[2].insecure_skip_verify);
        assert_eq!(default_tok.as_deref(), Some("tokC"));
    }

    #[test]
    fn reads_repo_git_config_override() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = git2::Repository::init(dir.path()).expect("init repo");
        let mut cfg = repo.config().expect("repo config");
        cfg.set_str("dimo.gitHostProvider", "gitea").unwrap();
        cfg.set_str("dimo.giteaUrl", "http://192.168.1.88:3000")
            .unwrap();
        cfg.set_str("dimo.giteaToken", "repo-secret").unwrap();
        cfg.set_str("dimo.giteaSshHost", "192.168.1.88:2222")
            .unwrap();

        let ov = load_repo_git_host_override(dir.path()).expect("override present");
        assert_eq!(ov.provider, Some(ProviderKind::Gitea));
        assert_eq!(ov.base_url.as_deref(), Some("http://192.168.1.88:3000"));
        assert_eq!(ov.token.as_deref(), Some("repo-secret"));
        assert_eq!(ov.ssh_host.as_deref(), Some("192.168.1.88:2222"));

        let registry = GitHostRegistry::from_sources(Some(ov), vec![], vec![], None);
        let resolved = registry
            .resolve_gitea("ssh://git@192.168.1.88:2222/dev/project.git")
            .expect("should resolve via repo override");
        assert_eq!(resolved.base_url, "http://192.168.1.88:3000");
        assert_eq!(resolved.token.as_deref(), Some("repo-secret"));
    }
}
