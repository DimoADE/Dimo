use super::*;

pub(super) async fn install_plan<F>(
    plan: &ResolvedInstallPlan,
    user_env: &mut UserEnvironmentLayout,
    node: Option<&NodeRuntime>,
    managed_node_bin_dir: Option<&Path>,
    uv: Option<&Path>,
    on_progress: &mut F,
) -> anyhow::Result<InstalledPlan>
where
    F: FnMut(u8, &str),
{
    let mut components = Vec::new();
    for component in &plan.components {
        let version_args =
            component_version_args(&plan.agent_id, &component.component_id, &component.command);
        if let Some(existing) = existing_component(
            &plan.agent_id,
            component,
            version_args,
            managed_node_bin_dir,
        )
        .await
        {
            tracing::info!(
                "Reusing {} {} at {}",
                component.component_id,
                existing.1,
                existing.0.display()
            );
            on_progress(
                58,
                &format!(
                    "[reuse] {} {} ({})",
                    component.component_id,
                    existing.1,
                    existing.0.display()
                ),
            );
            components.push(InstalledComponent {
                kind: component.component_id.clone(),
                absolute_path: existing.0,
                version: existing.1,
                sha256: None,
            });
            continue;
        }
        let path = match component.distribution_kind {
            PlannedDistributionKind::Npx => {
                install_npm(component, user_env, node, on_progress).await?
            }
            PlannedDistributionKind::Uvx => {
                install_uv(component, user_env, uv, on_progress).await?
            }
            PlannedDistributionKind::Binary => {
                install_binary(&plan.agent_id, component, user_env, on_progress).await?
            }
        };
        let version = probe_version_with_path(&path, version_args, managed_node_bin_dir)
            .await
            .unwrap_or_else(|| component.version.clone());
        on_progress(
            75,
            &format!(
                "[installed] {} {} -> {}",
                component.component_id,
                version,
                path.display()
            ),
        );
        components.push(InstalledComponent {
            kind: component.component_id.clone(),
            absolute_path: path,
            version,
            sha256: None,
        });
    }
    for component in &mut components {
        component.sha256 = Some(file_sha256(&component.absolute_path).await?);
    }
    build_installed_plan(
        &plan.agent_id,
        plan,
        user_env,
        components,
        managed_node_bin_dir,
    )
}

pub(super) fn ensure_installation_matches_plan(
    plan: &ResolvedInstallPlan,
    installation: &InstalledPlan,
) -> anyhow::Result<()> {
    let observed = installation
        .components
        .iter()
        .map(|component| ObservedUserComponent {
            component_id: component.kind.clone(),
            version: Some(component.version.clone()),
        })
        .collect::<Vec<_>>();
    match decide_user_environment_adopt(&plan_required_components(plan), &observed) {
        UserEnvironmentAdoptDecision::Adopt => Ok(()),
        UserEnvironmentAdoptDecision::Install { missing, outdated } => anyhow::bail!(
            "installed runtime does not match the update plan (missing {missing:?}, outdated {outdated:?})"
        ),
    }
}

pub(super) fn build_installed_plan(
    agent_id: &AgentId,
    plan: &ResolvedInstallPlan,
    user_env: &UserEnvironmentLayout,
    components: Vec<InstalledComponent>,
    managed_node_bin_dir: Option<&Path>,
) -> anyhow::Result<InstalledPlan> {
    let runtime = components.iter().find(|component| {
        matches!(
            component.kind.as_str(),
            "agent_runtime" | "combined_runtime"
        )
    });
    let acp = components
        .iter()
        .find(|component| matches!(component.kind.as_str(), "acp_adapter" | "combined_runtime"))
        .ok_or_else(|| anyhow::anyhow!("installation is missing the primary executable"))?;
    let mut args = plan
        .components
        .iter()
        .find(|component| component.component_id == acp.kind)
        .map(|component| component.args.clone())
        .unwrap_or_default();
    if let Some(profile) = BuiltInProfileCatalog::bundled().profile(agent_id)
        && let Some(component_kind) = match acp.kind.as_str() {
            "agent_runtime" => Some(ProfileComponent::AgentRuntime),
            "acp_adapter" => Some(ProfileComponent::AcpAdapter),
            "combined_runtime" => Some(ProfileComponent::CombinedRuntime),
            _ => None,
        }
    {
        agents::normalize_acp_launch_args_for_program(
            profile,
            component_kind,
            Some(&acp.absolute_path),
            &mut args,
        );
    }
    let mut env = BTreeMap::new();
    let mut path_entries = Vec::new();
    if let Some(node_bin) = managed_node_bin_dir {
        path_entries.push(node_bin.to_path_buf());
    }
    path_entries.extend(user_env.path_entries());
    path_entries.extend(
        components
            .iter()
            .filter_map(|component| component.absolute_path.parent().map(Path::to_path_buf)),
    );
    path_entries.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut seen_paths = std::collections::HashSet::new();
    path_entries.retain(|entry| !entry.as_os_str().is_empty() && seen_paths.insert(entry.clone()));
    env.insert(
        "PATH".to_string(),
        std::env::join_paths(path_entries)?
            .to_string_lossy()
            .into_owned(),
    );
    if let Some(runtime) = runtime {
        agents::bind_runtime_executable_env(agent_id, &runtime.absolute_path, &mut env);
    }
    Ok(InstalledPlan {
        launch_lock: SessionLaunchLock {
            agent_id: agent_id.clone(),
            absolute_acp_program: acp.absolute_path.clone(),
            args,
            env,
            runtime_version: runtime
                .map(|component| component.version.clone())
                .unwrap_or_default(),
            acp_version: acp.version.clone(),
        },
        components,
    })
}

pub(super) fn component_version_args(
    agent_id: &AgentId,
    component_id: &str,
    command: &str,
) -> &'static [&'static str] {
    let catalog = BuiltInProfileCatalog::bundled();
    let Some(profile) = catalog.profile(agent_id) else {
        return &["--version"];
    };
    let expected = match component_id {
        "agent_runtime" => ProfileComponent::AgentRuntime,
        "acp_adapter" => ProfileComponent::AcpAdapter,
        "combined_runtime" => ProfileComponent::CombinedRuntime,
        _ => return &["--version"],
    };
    let command = command.trim();
    if !command.is_empty()
        && let Some(candidate) = profile.external_candidates.iter().find(|candidate| {
            candidate.component == expected && candidate.executable.eq_ignore_ascii_case(command)
        })
    {
        return candidate.version_args;
    }
    profile
        .external_candidates
        .iter()
        .find(|candidate| candidate.component == expected)
        .map(|candidate| candidate.version_args)
        .unwrap_or(&["--version"])
}

pub(super) async fn existing_component(
    agent_id: &AgentId,
    component: &PlannedInstallComponent,
    version_args: &[&str],
    extra_node_bin_dir: Option<&Path>,
) -> Option<(PathBuf, String)> {
    if version_args.is_empty() {
        return None;
    }
    let command = component.command.trim();
    if command.is_empty() || command == "npm" || command == "uv" {
        return None;
    }
    let path = resolve_local_candidate_executable(agent_id, command, None).await?;
    let path =
        utils::process::prefer_direct_spawn_executable(tokio::fs::canonicalize(path).await.ok()?);
    if agents::launch_program_is_legacy_acp_shim(agent_id, &path) {
        return None;
    }
    let version = probe_version_with_path(&path, version_args, extra_node_bin_dir).await?;
    existing_path_satisfies_component(&component.component_id, &version, &component.version)
        .then_some((path, version))
}

#[derive(Debug, Clone)]
pub(super) struct NodeRuntime {
    pub(super) node: PathBuf,
    pub(super) npm: PathBuf,
    pub(super) bin_dir: PathBuf,
}

pub(super) fn prepend_command_path(command: &mut tokio::process::Command, directory: &Path) {
    let existing = std::env::var_os("PATH").unwrap_or_default();
    let mut entries = vec![directory.to_path_buf()];
    entries.extend(std::env::split_paths(&existing));
    if let Ok(joined) = std::env::join_paths(entries) {
        command.env("PATH", joined);
    }
}

pub(super) const MAX_MANAGED_TOOL_BYTES: usize = 128 * 1024 * 1024;

pub(super) fn managed_node_runtime(managed_artifacts_dir: &Path) -> Option<NodeRuntime> {
    let platform = current_platform();
    let artifact = managed_node_artifact(&platform)?;
    let archive_root = managed_artifacts_dir
        .join("agent-tools")
        .join("node")
        .join(MANAGED_NODE_VERSION)
        .join(&platform)
        .join(format!("node-v{MANAGED_NODE_VERSION}-{}", artifact.target));
    let bin_dir = if cfg!(windows) {
        archive_root
    } else {
        archive_root.join("bin")
    };
    Some(NodeRuntime {
        node: bin_dir.join(if cfg!(windows) { "node.exe" } else { "node" }),
        npm: bin_dir.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
        bin_dir,
    })
}

pub(super) fn profile_requires_bun(agent_id: &AgentId) -> bool {
    BuiltInProfileCatalog::bundled()
        .profile(agent_id)
        .is_some_and(|profile| {
            profile
                .dependencies
                .iter()
                .any(|dep| dep.executable == "bun" && dep.required)
        })
}

pub(super) fn managed_uv_executable(managed_artifacts_dir: &Path) -> Option<PathBuf> {
    let artifact = managed_uv_artifact(&current_platform())?;
    let executable = if cfg!(windows) { "uv.exe" } else { "uv" };
    Some(
        managed_artifacts_dir
            .join("agent-tools")
            .join("uv")
            .join(MANAGED_UV_VERSION)
            .join(current_platform())
            .join(format!("uv-{}", artifact.target))
            .join(executable),
    )
}

pub(super) fn managed_bun_executable(managed_artifacts_dir: &Path) -> Option<PathBuf> {
    let artifact = managed_bun_artifact(&current_platform())?;
    let executable = if cfg!(windows) { "bun.exe" } else { "bun" };
    Some(
        managed_artifacts_dir
            .join("agent-tools")
            .join("bun")
            .join(MANAGED_BUN_VERSION)
            .join(current_platform())
            .join(format!("bun-{}", artifact.target))
            .join(executable),
    )
}

pub(super) async fn discover_system_node_runtime() -> Option<NodeRuntime> {
    let node = utils::shell::resolve_executable_path("node").await?;
    let npm = utils::shell::resolve_executable_path(if cfg!(windows) { "npm.cmd" } else { "npm" })
        .await?;
    let bin_dir = node.parent()?.to_path_buf();
    Some(NodeRuntime { node, npm, bin_dir })
}

#[derive(Debug, Clone)]
pub(super) struct ResolvedNodeRuntime {
    pub(super) runtime: NodeRuntime,
    pub(super) is_managed: bool,
    pub(super) exported_to_user_path: bool,
}

pub(super) fn live_prefix_has_bundled_node(prefix: &Path) -> bool {
    if cfg!(windows) {
        prefix.join("node.exe").is_file() || prefix.join("node.cmd").is_file()
    } else {
        prefix.join("bin").join("node").is_file()
    }
}

pub(super) fn profile_node_requirements(plan: &ResolvedInstallPlan) -> Vec<String> {
    let mut requirements = Vec::new();
    let catalog = BuiltInProfileCatalog::bundled();
    let Some(profile) = catalog.profile(&plan.agent_id) else {
        return requirements;
    };
    for source in &profile.install_sources {
        if let ProfileInstallSource::Npx {
            node_requirement, ..
        } = source
        {
            let req = node_requirement.trim();
            if !req.is_empty() && !requirements.iter().any(|existing| existing == req) {
                requirements.push(req.to_string());
            }
        }
    }
    for dep in profile.dependencies {
        if dep.required && dep.executable.eq_ignore_ascii_case("node") {
            let req = dep.requirement.trim();
            if !req.is_empty() && !requirements.iter().any(|existing| existing == req) {
                requirements.push(req.to_string());
            }
        }
    }
    requirements
}

pub(super) async fn plan_node_requirements(plan: &ResolvedInstallPlan) -> Vec<String> {
    let mut requirements = profile_node_requirements(plan);
    let fetcher = NpmRegistryHttpFetcher::new();
    for component in &plan.components {
        if component.distribution_kind != PlannedDistributionKind::Npx {
            continue;
        }
        let package = npm_spec_name(&component.resolved_source);
        let version = component.version.trim();
        if package.is_empty() || version.is_empty() {
            continue;
        }
        if let Ok(Some(engine)) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            fetch_npm_node_engine(&fetcher, &package, version),
        )
        .await
        {
            let req = engine.trim();
            if !req.is_empty() && !requirements.iter().any(|existing| existing == req) {
                requirements.push(req.to_string());
            }
        }
    }
    requirements
}

pub(super) fn node_runtime_satisfies_requirements(
    detected_version: Option<&str>,
    requirements: &[String],
) -> bool {
    let Some(version) = detected_version
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return false;
    };
    if requirements.is_empty() {
        return true;
    }
    requirements
        .iter()
        .all(|requirement| npm_range_allows(requirement, version))
}

pub(super) async fn resolve_node_runtime<F>(
    managed_artifacts_dir: &Path,
    node_requirements: &[String],
    on_progress: &mut F,
) -> anyhow::Result<ResolvedNodeRuntime>
where
    F: FnMut(u8, &str),
{
    let system = discover_system_node_runtime().await;
    let system_is_dimo_shim = system
        .as_ref()
        .is_some_and(|runtime| path_is_dimo_toolchain_shim(&runtime.node));
    if let Some(runtime) = system.as_ref() {
        let detected_version = probe_version(&runtime.node, &["--version"]).await;
        if node_runtime_satisfies_requirements(detected_version.as_deref(), node_requirements) {
            tracing::info!("Using system Node.js at {}", runtime.node.display());
            return Ok(ResolvedNodeRuntime {
                runtime: runtime.clone(),
                is_managed: false,
                exported_to_user_path: false,
            });
        }
        let version_label = detected_version.as_deref().unwrap_or("unknown");
        let req_label = if node_requirements.is_empty() {
            "a working Node.js runtime".to_string()
        } else {
            node_requirements.join(", ")
        };
        let message = format!(
            "System Node.js ({version_label}) at {} does not satisfy `{req_label}`; falling back to Dimo-managed Node.js {MANAGED_NODE_VERSION}",
            runtime.node.display()
        );
        tracing::info!("{message}");
        on_progress(14, &format!("[env] {message}"));
    } else {
        tracing::info!(
            "System Node.js is unavailable; falling back to Dimo-managed Node.js {MANAGED_NODE_VERSION}"
        );
        on_progress(
            14,
            &format!(
                "[env] System Node.js is unavailable; downloading Dimo-managed Node.js {MANAGED_NODE_VERSION}"
            ),
        );
    }
    let runtime = ensure_managed_node(managed_artifacts_dir).await?;
    let should_export = system.is_none() || system_is_dimo_shim;
    if should_export {
        export_bootstrapped_node(&runtime)?;
    }
    Ok(ResolvedNodeRuntime {
        runtime,
        is_managed: true,
        exported_to_user_path: should_export,
    })
}

pub(super) fn export_bootstrapped_node(runtime: &NodeRuntime) -> anyhow::Result<()> {
    let home =
        dirs::home_dir().ok_or_else(|| anyhow::anyhow!("could not resolve the home directory"))?;
    let published =
        export_managed_node_to_user_environment(&home, &runtime.bin_dir, host_shell_family())
            .map_err(|error| {
                anyhow::anyhow!("failed to export Node.js and npm to the user environment: {error}")
            })?;
    if published.is_empty() {
        anyhow::bail!("managed Node.js did not contain node or npm executables to export");
    }
    for command in published {
        tracing::info!(
            "Exported {} to {}",
            command.command_name,
            command.shim_path.display()
        );
    }
    Ok(())
}

pub(super) fn export_bootstrapped_bun(bin_dir: &Path) -> anyhow::Result<()> {
    let home =
        dirs::home_dir().ok_or_else(|| anyhow::anyhow!("could not resolve the home directory"))?;
    let published = export_managed_bun_to_user_environment(&home, bin_dir, host_shell_family())
        .map_err(|error| {
            anyhow::anyhow!("failed to export Bun to the user environment: {error}")
        })?;
    if published.is_empty() {
        anyhow::bail!("managed Bun did not contain a bun executable to export");
    }
    for command in published {
        tracing::info!(
            "Exported {} to {}",
            command.command_name,
            command.shim_path.display()
        );
    }
    Ok(())
}

pub(super) fn host_shell_family() -> ShellFamily {
    #[cfg(windows)]
    {
        ShellFamily::Windows
    }
    #[cfg(not(windows))]
    {
        ShellFamily::from_shell_path(std::env::var_os("SHELL").as_deref().map(Path::new))
    }
}

pub(super) async fn resolve_uv_runtime(managed_artifacts_dir: &Path) -> anyhow::Result<PathBuf> {
    if let Some(uv) = utils::shell::resolve_executable_path("uv").await {
        tracing::info!("Using system uv at {}", uv.display());
        return Ok(uv);
    }
    tracing::info!(
        "System uv is unavailable; falling back to Dimo-managed uv {MANAGED_UV_VERSION}"
    );
    ensure_managed_uv(managed_artifacts_dir).await
}

pub(super) async fn resolve_bun_runtime(
    managed_artifacts_dir: &Path,
    node: Option<&NodeRuntime>,
    user_env: &UserEnvironmentLayout,
) -> anyhow::Result<PathBuf> {
    if let Some(bun) = utils::shell::resolve_executable_path("bun").await
        && let Some(version) = probe_version(&bun, &["--version"]).await
        && version_at_least(&version, ">=1.3.14")
    {
        tracing::info!("Using system Bun {version} at {}", bun.display());
        #[cfg(windows)]
        sync_windows_npm_bun_binary(&bun, user_env).await;
        return Ok(bun);
    }
    tracing::info!(
        "System Bun (>=1.3.14) is unavailable; falling back to Dimo-managed Bun {MANAGED_BUN_VERSION}"
    );
    let bun = match ensure_managed_bun(managed_artifacts_dir).await {
        Ok(path) => path,
        Err(download_error) => {
            tracing::warn!(
                "Managed Bun archive download failed ({download_error}); trying npm fallback..."
            );
            install_bun_via_npm_fallback(node, user_env)
                .await
                .map_err(|npm_error| {
                    anyhow::anyhow!(
                        "failed to bootstrap Bun {MANAGED_BUN_VERSION} via GitHub release ({download_error}) or npm fallback ({npm_error})"
                    )
                })?
        }
    };
    if let Some(bin_dir) = bun.parent() {
        export_bootstrapped_bun(bin_dir)?;
    }
    #[cfg(windows)]
    sync_windows_npm_bun_binary(&bun, user_env).await;
    Ok(bun)
}

#[cfg(windows)]
pub(super) async fn sync_windows_npm_bun_binary(bun: &Path, user_env: &UserEnvironmentLayout) {
    let is_exe = bun
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if is_exe && bun.is_file() && user_env.npm_bin.is_dir() {
        let npm_bun = user_env.npm_bin.join("bun.exe");
        if !npm_bun.is_file() {
            let _ = tokio::fs::copy(bun, &npm_bun).await;
        }
    }
}

pub(super) async fn install_bun_via_npm_fallback(
    node: Option<&NodeRuntime>,
    user_env: &UserEnvironmentLayout,
) -> anyhow::Result<PathBuf> {
    let npm = node
        .map(|runtime| runtime.npm.clone())
        .or(
            utils::shell::resolve_executable_path(if cfg!(windows) { "npm.cmd" } else { "npm" })
                .await,
        )
        .ok_or_else(|| anyhow::anyhow!("npm is unavailable for Bun fallback install"))?;
    let spec = format!("bun@{MANAGED_BUN_VERSION}");
    let mut noop_progress = |_: u8, _: &str| {};
    let mut errors = Vec::new();
    let mut installed = false;
    for registry in utils::mirror::npm_registry_candidates() {
        let mut command =
            utils::process::new_hidden_tokio_command(&npm, std::iter::empty::<&str>());
        if std::env::var_os("NODE_USE_ENV_PROXY").is_none() {
            command.env("NODE_USE_ENV_PROXY", "1");
        }
        if let Some(runtime) = node {
            prepend_command_path(&mut command, &runtime.bin_dir);
            command.env("npm_config_prefix", &user_env.npm_prefix);
        }
        command.args(npm_global_install_args_with_registry(
            &user_env.npm_prefix,
            &spec,
            registry,
        ));
        match run_command_with_progress("npm install -g bun", command, 36, &mut noop_progress).await
        {
            Ok(()) => {
                installed = true;
                break;
            }
            Err(error) => {
                errors.push(format!("{registry}: {error}"));
            }
        }
    }
    if !installed {
        anyhow::bail!("{}", errors.join("; "));
    }
    #[cfg(windows)]
    {
        for candidate in [
            user_env
                .npm_prefix
                .join("node_modules")
                .join("bun")
                .join("bin")
                .join("bun.exe"),
            user_env.npm_bin.join("bun.exe"),
        ] {
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    let shim = resolve_npm_shim(&user_env.npm_bin, "bun").ok_or_else(|| {
        anyhow::anyhow!(
            "npm install of {spec} did not produce `bun` under {}",
            user_env.npm_bin.display()
        )
    })?;
    Ok(utils::process::prefer_direct_spawn_executable(
        tokio::fs::canonicalize(shim).await?,
    ))
}

pub(super) fn html_response_content_type(response: &reqwest::Response) -> Option<String> {
    let raw = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)?
        .to_str()
        .ok()?;
    let media_type = raw.split(';').next()?.trim().to_ascii_lowercase();
    matches!(media_type.as_str(), "text/html" | "application/xhtml+xml")
        .then(|| raw.trim().to_string())
}

pub(super) async fn download_archive(url: &str, limit: usize) -> anyhow::Result<Vec<u8>> {
    let response = crate::http_client::shared_http_client()
        .get(url)
        .timeout(std::time::Duration::from_secs(120))
        .send()
        .await?
        .error_for_status()?;
    if let Some(content_type) = html_response_content_type(&response) {
        crate::http_client::drain_response_body(response).await;
        anyhow::bail!("unexpected HTML response (Content-Type: {content_type})");
    }
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        crate::http_client::drain_response_body(response).await;
        anyhow::bail!("download exceeds the {limit} byte size limit");
    }
    let bytes = response.bytes().await?;
    if bytes.len() > limit {
        anyhow::bail!("download exceeds the {limit} byte size limit");
    }
    Ok(bytes.to_vec())
}

pub(super) async fn download_archive_from_verified<F>(
    urls: &[String],
    limit: usize,
    mut validate: F,
) -> anyhow::Result<(String, Vec<u8>)>
where
    F: FnMut(&str, &[u8]) -> anyhow::Result<()>,
{
    let mut errors = Vec::new();
    for url in urls {
        tracing::info!("GET {url}");
        match download_archive(url, limit).await {
            Ok(bytes) => match validate(url, &bytes) {
                Ok(()) => return Ok((url.clone(), bytes)),
                Err(error) => {
                    tracing::warn!("download verification failed: {url}: {error}");
                    errors.push(format!("{url}: {error}"));
                }
            },
            Err(error) => {
                tracing::warn!("download failed: {url}: {error}");
                errors.push(format!("{url}: {error}"));
            }
        }
    }
    anyhow::bail!("{}", errors.join("; "))
}

pub(super) async fn download_archive_from(urls: &[String], limit: usize) -> anyhow::Result<(String, Vec<u8>)> {
    download_archive_from_verified(urls, limit, |_, _| Ok(())).await
}

pub(super) async fn ensure_managed_node(managed_artifacts_dir: &Path) -> anyhow::Result<NodeRuntime> {
    let platform = current_platform();
    let artifact = managed_node_artifact(&platform)
        .ok_or_else(|| anyhow::anyhow!("Node.js is not supported on {platform}"))?;
    let runtime = managed_node_runtime(managed_artifacts_dir)
        .ok_or_else(|| anyhow::anyhow!("could not resolve managed Node.js paths"))?;
    if tokio::fs::metadata(&runtime.node).await.is_ok()
        && tokio::fs::metadata(&runtime.npm).await.is_ok()
    {
        tracing::info!(
            "Using managed Node.js {MANAGED_NODE_VERSION}: {}",
            runtime.node.display()
        );
        return Ok(runtime);
    }

    let base = managed_artifacts_dir
        .join("agent-tools")
        .join("node")
        .join(MANAGED_NODE_VERSION);
    tokio::fs::create_dir_all(&base).await?;
    let staging = base.join(format!(".staging-{}", Uuid::new_v4()));
    tokio::fs::create_dir_all(&staging).await?;
    let urls = managed_node_download_urls(&artifact);
    tracing::info!("Downloading managed Node.js {MANAGED_NODE_VERSION} ({platform})");
    let result = async {
        let (url, bytes) =
            download_archive_from_verified(&urls, MAX_MANAGED_TOOL_BYTES, |_, bytes| {
                let actual = format!("{:x}", Sha256::digest(bytes));
                if !actual.eq_ignore_ascii_case(artifact.sha256) {
                    anyhow::bail!(
                        "Node.js archive SHA-256 mismatch: expected {}, found {actual}",
                        artifact.sha256
                    );
                }
                Ok(())
            })
            .await?;
        extract_archive(&bytes, &url, &staging)?;
        let staged_root = staging.join(format!("node-v{MANAGED_NODE_VERSION}-{}", artifact.target));
        let staged_bin = if cfg!(windows) {
            staged_root.clone()
        } else {
            staged_root.join("bin")
        };
        for expected in [
            staged_bin.join(if cfg!(windows) { "node.exe" } else { "node" }),
            staged_bin.join(if cfg!(windows) { "npm.cmd" } else { "npm" }),
        ] {
            if !expected.is_file() {
                anyhow::bail!(
                    "Node.js archive did not contain expected executable {}",
                    expected.display()
                );
            }
        }
        let final_root = base.join(&platform);
        if tokio::fs::metadata(&final_root).await.is_ok() {
            let aside = base.join(format!(".invalid-{}", Uuid::new_v4()));
            tokio::fs::rename(&final_root, &aside).await?;
            if let Err(error) = tokio::fs::rename(&staging, &final_root).await {
                let _ = tokio::fs::rename(&aside, &final_root).await;
                return Err(error.into());
            }
            let _ = tokio::fs::remove_dir_all(aside).await;
        } else {
            tokio::fs::rename(&staging, &final_root).await?;
        }
        let runtime = managed_node_runtime(managed_artifacts_dir)
            .ok_or_else(|| anyhow::anyhow!("could not resolve managed Node.js after install"))?;
        if tokio::fs::metadata(&runtime.node).await.is_err()
            || tokio::fs::metadata(&runtime.npm).await.is_err()
        {
            anyhow::bail!("installed managed Node.js is missing node or npm");
        }
        tracing::info!("Managed Node.js {MANAGED_NODE_VERSION} installed");
        Ok(runtime)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging).await;
    }
    result
}

