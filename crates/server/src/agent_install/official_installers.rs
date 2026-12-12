use super::*;

pub(in super::super) fn is_kiro_official_installer(agent_id: &AgentId, source: &str) -> bool {
    let lower = source_path(source).to_ascii_lowercase();
    agent_id.as_str() == "kiro"
        && (lower.ends_with(".ps1") || lower.ends_with(".msi") || lower.ends_with("/install"))
}

pub(in super::super) fn is_muse_official_installer(agent_id: &AgentId, source: &str) -> bool {
    let lower = source_path(source).to_ascii_lowercase();
    agent_id.as_str() == "muse_code"
        && (lower.ends_with("/install.sh") || lower.ends_with("/install.ps1"))
}

pub(in super::super) async fn install_muse_from_official_installer(
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
) -> anyhow::Result<PathBuf> {
    let staging = utils::path::unique_dimo_scratch_dir("muse")?;
    let result = install_muse_in_staging(component, user_env, &staging).await;
    let _ = tokio::fs::remove_dir_all(&staging).await;
    result
}

pub(super) async fn install_muse_in_staging(
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
    staging: &Path,
) -> anyhow::Result<PathBuf> {
    tracing::info!(
        "Running Muse Code official installer: {}",
        component.resolved_source
    );
    let urls = utils::mirror::download_url_candidates(&component.resolved_source);
    let (_, script_bytes) = download_archive_from(&urls, MAX_MANAGED_TOOL_BYTES).await?;
    tokio::fs::create_dir_all(&user_env.user_bin).await?;

    if cfg!(windows) {
        let script_path = staging.join("install.ps1");
        tokio::fs::write(&script_path, &script_bytes).await?;
        let mut cmd = utils::process::new_hidden_tokio_command(
            "powershell.exe",
            [
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ],
        );
        cmd.arg(&script_path)
            .env("MUSE_INSTALL_DIR", &user_env.user_bin)
            .env("MUSE_NO_MODIFY_PATH", "1")
            .env("MUSE_NO_AUTO_UPDATE", "1")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        tokio::time::timeout(
            std::time::Duration::from_secs(240),
            run_command("powershell muse install.ps1", cmd),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Muse Code official installer timed out"))??;
    } else {
        let script_path = staging.join("install.sh");
        tokio::fs::write(&script_path, &script_bytes).await?;
        let mut cmd = utils::process::new_hidden_tokio_command("sh", std::iter::empty::<&str>());
        cmd.arg(&script_path)
            .env("MUSE_INSTALL_DIR", &user_env.user_bin)
            .env("MUSE_NO_MODIFY_PATH", "1")
            .env("MUSE_NO_AUTO_UPDATE", "1")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        tokio::time::timeout(
            std::time::Duration::from_secs(240),
            run_command("sh muse install.sh", cmd),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Muse Code official installer timed out"))??;
    }

    resolve_installed_muse_binary(user_env)
        .await
        .ok_or_else(|| {
            anyhow::anyhow!(
                "Muse Code official installer completed, but `muse` was not found in {} or PATH",
                user_env.user_bin.display()
            )
        })
}

pub(super) async fn resolve_installed_muse_binary(user_env: &UserEnvironmentLayout) -> Option<PathBuf> {
    let _ = utils::shell::refresh_process_path_after_install().await;
    let mut candidates = Vec::new();
    if cfg!(windows) {
        candidates.push(user_env.user_bin.join("muse.exe"));
        candidates.push(user_env.user_bin.join("muse.cmd"));
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let dir = local_app_data.join("Programs").join("muse");
            candidates.push(dir.join("muse.exe"));
            candidates.push(dir.join("muse.cmd"));
        }
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local").join("bin").join("muse.exe"));
            candidates.push(home.join(".local").join("bin").join("muse.cmd"));
        }
    } else {
        candidates.push(user_env.user_bin.join("muse"));
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local").join("bin").join("muse"));
        }
    }
    for candidate in candidates {
        if candidate.is_file() {
            if let Some(parent) = candidate.parent() {
                utils::shell::expose_user_bin_to_process_path(parent);
            }
            if let Ok(canon) = tokio::fs::canonicalize(&candidate).await {
                return Some(utils::process::prefer_direct_spawn_executable(canon));
            }
            return Some(candidate);
        }
    }
    if let Some(found) = utils::shell::resolve_executable_path("muse").await {
        return Some(found);
    }
    None
}

pub(in super::super) fn sanitize_kiro_powershell_script(script: &str) -> String {
    script
        .lines()
        .map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with("Read-Host") {
                "# Read-Host disabled for unattended install"
            } else if trimmed.starts_with("Remove-Item") && trimmed.contains("$tempDir") {
                "# Preserve downloaded MSI in staging for fallback extraction"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

pub(in super::super) async fn install_kiro_from_official_installer(
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
) -> anyhow::Result<PathBuf> {
    let staging = utils::path::unique_dimo_scratch_dir("kiro")?;
    let result = if cfg!(windows) {
        install_kiro_windows_with_fallback(component, user_env, &staging).await
    } else {
        install_kiro_unix_installer(component, user_env, &staging).await
    };
    let _ = tokio::fs::remove_dir_all(&staging).await;
    result
}

pub(in super::super) async fn resolve_installed_kiro_binary(
    user_env: &UserEnvironmentLayout,
) -> Option<PathBuf> {
    let _ = utils::shell::refresh_process_path_after_install().await;
    if cfg!(windows) {
        let mut candidates = Vec::new();
        for env_key in ["ProgramFiles", "ProgramW6432"] {
            if let Some(root) = std::env::var_os(env_key).map(PathBuf::from) {
                candidates.push(root.join("Kiro-Cli").join("kiro-cli.exe"));
            }
        }
        candidates.push(PathBuf::from(r"C:\Program Files\Kiro-Cli\kiro-cli.exe"));
        candidates.push(user_env.user_bin.join("kiro-cli.exe"));
        for candidate in candidates {
            if candidate.is_file() {
                if let Some(parent) = candidate.parent() {
                    utils::shell::expose_user_bin_to_process_path(parent);
                }
                if let Ok(canon) = tokio::fs::canonicalize(&candidate).await {
                    return Some(utils::process::prefer_direct_spawn_executable(canon));
                }
                return Some(candidate);
            }
        }
    } else {
        let candidate = user_env.user_bin.join("kiro-cli");
        if candidate.is_file()
            && let Ok(canon) = tokio::fs::canonicalize(&candidate).await
        {
            return Some(utils::process::prefer_direct_spawn_executable(canon));
        }
    }
    if let Some(resolved) = utils::shell::resolve_executable_path("kiro-cli").await
        && let Ok(canon) = tokio::fs::canonicalize(&resolved).await
    {
        return Some(utils::process::prefer_direct_spawn_executable(canon));
    }
    None
}

pub(in super::super) async fn install_kiro_windows_with_fallback(
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
    staging: &Path,
) -> anyhow::Result<PathBuf> {
    // 1. Try the official https://cli.kiro.dev/install.ps1 script with PowerShell
    //    ExecutionPolicy Bypass and non-interactive sanitization.
    if source_path(&component.resolved_source)
        .to_ascii_lowercase()
        .ends_with(".ps1")
    {
        tracing::info!(
            "Running Kiro official PowerShell installer: {}",
            component.resolved_source
        );
        let ps1_urls = utils::mirror::download_url_candidates(&component.resolved_source);
        if let Ok((_, script_bytes)) =
            download_archive_from(&ps1_urls, MAX_MANAGED_TOOL_BYTES).await
            && let Ok(script_text) = String::from_utf8(script_bytes)
        {
            let sanitized = sanitize_kiro_powershell_script(&script_text);
            let script_path = staging.join("install.ps1");
            if tokio::fs::write(&script_path, sanitized).await.is_ok() {
                let mut cmd = utils::process::new_hidden_tokio_command(
                    "powershell.exe",
                    [
                        "-NoProfile",
                        "-NonInteractive",
                        "-ExecutionPolicy",
                        "Bypass",
                        "-File",
                    ],
                );
                cmd.arg(&script_path)
                    .env("TEMP", staging)
                    .env("TMP", staging)
                    .stdin(std::process::Stdio::null())
                    .kill_on_drop(true);
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(180),
                    run_command("powershell install.ps1", cmd),
                )
                .await;
                if let Some(installed) = resolve_installed_kiro_binary(user_env).await {
                    return Ok(installed);
                }
            }
        }
    }

    // 2. Fallback: Use MSI already downloaded by install.ps1 in staging, or download
    //    the official Windows MSI from Kiro's manifest.json and verify SHA-256.
    let msi_from_ps1 = staging.join("kiro-cli-installer").join("kiro-cli.msi");
    let msi_path = if msi_from_ps1.is_file() {
        msi_from_ps1
    } else {
        download_kiro_windows_msi(component, staging).await?
    };

    // 2a. Try standard silent MSI install (`msiexec /i <msi> /quiet /norestart`).
    let mut msi_install = utils::process::new_hidden_tokio_command("msiexec.exe", ["/i"]);
    msi_install
        .arg(&msi_path)
        .arg("/quiet")
        .arg("/norestart")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let _ = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        run_command("msiexec /i", msi_install),
    )
    .await;
    if let Some(installed) = resolve_installed_kiro_binary(user_env).await {
        return Ok(installed);
    }

    // 2b. Non-admin permission fallback: `msiexec /a <msi> /qn TARGETDIR=<extract_dir>`
    //     unpacks the MSI into user-writable storage without requiring Administrator privileges.
    let extract_dir = staging.join("extracted");
    tokio::fs::create_dir_all(&extract_dir).await?;
    let target_dir_arg = format!("TARGETDIR={}", extract_dir.display());
    let mut msi_extract = utils::process::new_hidden_tokio_command("msiexec.exe", ["/a"]);
    msi_extract
        .arg(&msi_path)
        .arg("/qn")
        .arg(&target_dir_arg)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    tokio::time::timeout(
        std::time::Duration::from_secs(120),
        run_command("msiexec /a", msi_extract),
    )
    .await
    .map_err(|_| anyhow::anyhow!("msiexec administrative extraction timed out"))??;

    let staged_exe = find_staged_executable(&extract_dir, "kiro-cli.exe")?;
    tokio::fs::create_dir_all(&user_env.user_bin).await?;
    if let Some(staged_dir) = staged_exe.parent() {
        for entry in std::fs::read_dir(staged_dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file()
                && let Some(name) = path.file_name()
            {
                replace_executable_file(&path, &user_env.user_bin.join(name)).await?;
            }
        }
    } else {
        replace_executable_file(&staged_exe, &user_env.user_bin.join("kiro-cli.exe")).await?;
    }
    utils::shell::expose_user_bin_to_process_path(&user_env.user_bin);
    let dest = user_env.user_bin.join("kiro-cli.exe");
    Ok(utils::process::prefer_direct_spawn_executable(
        tokio::fs::canonicalize(dest).await?,
    ))
}

pub(in super::super) async fn download_kiro_windows_msi(
    component: &PlannedInstallComponent,
    staging: &Path,
) -> anyhow::Result<PathBuf> {
    let (msi_url, expected_sha256) = if source_path(&component.resolved_source)
        .to_ascii_lowercase()
        .ends_with(".msi")
    {
        (component.resolved_source.clone(), None)
    } else {
        const KIRO_MANIFEST_URL: &str =
            "https://prod.download.cli.kiro.dev/stable/latest/manifest.json";
        let manifest_urls = utils::mirror::download_url_candidates(KIRO_MANIFEST_URL);
        let (_, manifest_bytes) =
            download_archive_from_verified(&manifest_urls, MAX_MANAGED_TOOL_BYTES, |_, bytes| {
                serde_json::from_slice::<serde_json::Value>(bytes)?;
                Ok(())
            })
            .await?;
        let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)?;
        let pkg = manifest
            .get("packages")
            .and_then(serde_json::Value::as_array)
            .and_then(|pkgs| {
                pkgs.iter().find(|p| {
                    p.get("os").and_then(serde_json::Value::as_str) == Some("windows")
                        && p.get("fileType").and_then(serde_json::Value::as_str) == Some("msi")
                        && p.get("architecture").and_then(serde_json::Value::as_str)
                            == Some("x86_64")
                })
            })
            .ok_or_else(|| {
                anyhow::anyhow!("Kiro manifest.json does not contain a Windows x86_64 MSI package")
            })?;
        let download = pkg
            .get("download")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("Kiro MSI package is missing download path"))?;
        let sha256 = pkg
            .get("sha256")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string);
        (
            format!("https://prod.download.cli.kiro.dev/stable/{download}"),
            sha256,
        )
    };
    tracing::info!("Downloading Kiro Windows MSI: {msi_url}");
    let msi_urls = utils::mirror::download_url_candidates(&msi_url);
    let (_, bytes) =
        download_archive_from_verified(&msi_urls, MAX_AGENT_BINARY_BYTES, |_, bytes| {
            if let agents::ArtifactTrust::ExpectedSha256 { .. } = &component.trust {
                verify_artifact_bytes(&component.trust, bytes, None)
                    .map_err(|error| anyhow::anyhow!("{error}"))?;
            }
            if let Some(expected) = expected_sha256.as_deref() {
                let actual = format!("{:x}", Sha256::digest(bytes));
                if !actual.eq_ignore_ascii_case(expected) {
                    anyhow::bail!("Kiro MSI SHA-256 mismatch: expected {expected}, found {actual}");
                }
            }
            Ok(())
        })
        .await?;
    let msi_path = staging.join("kiro-cli.msi");
    tokio::fs::write(&msi_path, &bytes).await?;
    Ok(msi_path)
}

pub(in super::super) async fn install_kiro_unix_installer(
    component: &PlannedInstallComponent,
    user_env: &UserEnvironmentLayout,
    staging: &Path,
) -> anyhow::Result<PathBuf> {
    tracing::info!(
        "Running Kiro official installer: {}",
        component.resolved_source
    );
    let script_urls = utils::mirror::download_url_candidates(&component.resolved_source);
    let (_, script_bytes) = download_archive_from(&script_urls, MAX_MANAGED_TOOL_BYTES).await?;
    let script_path = staging.join("install.sh");
    tokio::fs::write(&script_path, &script_bytes).await?;
    let mut cmd = utils::process::new_hidden_tokio_command("bash", [&script_path]);
    cmd.stdin(std::process::Stdio::null()).kill_on_drop(true);
    tokio::time::timeout(
        std::time::Duration::from_secs(180),
        run_command("bash install.sh", cmd),
    )
    .await
    .map_err(|_| anyhow::anyhow!("Kiro installer script timed out"))??;
    resolve_installed_kiro_binary(user_env)
        .await
        .ok_or_else(|| anyhow::anyhow!("Kiro installer finished but `kiro-cli` was not found"))
}

pub(in super::super) fn user_bin_destination(user_bin: &Path, command: &str, staged: &Path) -> PathBuf {
    let name = Path::new(command)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(command);
    if cfg!(windows) {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".exe") || lower.ends_with(".bat") {
            user_bin.join(name)
        } else if staged
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("cmd"))
        {
            user_bin.join(format!("{name}.cmd"))
        } else {
            user_bin.join(format!("{name}.exe"))
        }
    } else {
        user_bin.join(name)
    }
}

pub(in super::super) fn extract_archive(
    bytes: &[u8],
    source: &str,
    destination: &Path,
) -> anyhow::Result<()> {
    if source_path(source).to_ascii_lowercase().ends_with(".zip") {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
        archive.extract(destination)?;
        return Ok(());
    }
    if is_single_file_gzip(source, bytes) {
        let mut decoded = Vec::new();
        flate2::read::GzDecoder::new(bytes).read_to_end(&mut decoded)?;
        if looks_like_tar(&decoded) {
            return extract_tar(bytes, destination);
        }
        std::fs::create_dir_all(destination)?;
        std::fs::write(destination.join(gzip_member_name(source)), &decoded)?;
        return Ok(());
    }
    if !looks_like_tar(bytes) && is_standalone_executable(bytes) {
        std::fs::create_dir_all(destination)?;
        std::fs::write(destination.join(standalone_binary_name(source)), bytes)?;
        return Ok(());
    }
    extract_tar(bytes, destination)
}

pub(in super::super) fn source_path(source: &str) -> &str {
    source.split(['?', '#']).next().unwrap_or(source)
}

pub(in super::super) fn is_single_file_gzip(source: &str, bytes: &[u8]) -> bool {
    let path = source_path(source).to_ascii_lowercase();
    path.ends_with(".gz")
        && !path.ends_with(".tar.gz")
        && !path.ends_with(".tgz")
        && bytes.starts_with(&[0x1f, 0x8b])
}

pub(in super::super) fn looks_like_tar(bytes: &[u8]) -> bool {
    bytes.len() >= 262 && &bytes[257..262] == b"ustar"
}

pub(in super::super) fn is_standalone_executable(bytes: &[u8]) -> bool {
    bytes.starts_with(b"MZ")
        || bytes.starts_with(b"\x7fELF")
        || bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xce])
        || bytes.starts_with(&[0xce, 0xfa, 0xed, 0xfe])
        || bytes.starts_with(&[0xfe, 0xed, 0xfa, 0xcf])
        || bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe])
        || bytes.starts_with(&[0xca, 0xfe, 0xba, 0xbe])
        || bytes.starts_with(&[0xbe, 0xba, 0xfe, 0xca])
}

pub(in super::super) fn standalone_binary_name(source: &str) -> String {
    if let Ok(parsed) = reqwest::Url::parse(source)
        && let Some((_, file_param)) = parsed.query_pairs().find(|(key, _)| key == "file")
        && let Some(name) = Path::new(file_param.as_ref())
            .file_name()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty() && *value != "." && *value != "..")
    {
        return name.to_string();
    }
    let path = source_path(source);
    path.rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .unwrap_or("payload")
        .to_string()
}

pub(in super::super) fn gzip_member_name(source: &str) -> String {
    let path = source_path(source);
    let file = path.rsplit(['/', '\\']).next().unwrap_or("payload");
    let name = file
        .to_ascii_lowercase()
        .ends_with(".gz")
        .then(|| &file[..file.len() - 3])
        .filter(|name| !name.is_empty())
        .unwrap_or("payload");
    name.to_string()
}

pub(in super::super) fn extract_tar(bytes: &[u8], destination: &Path) -> anyhow::Result<()> {
    let archive = destination.join("download.archive");
    std::fs::write(&archive, bytes)?;
    let mut command = std::process::Command::new("tar");
    utils::process::configure_std_command_no_window(&mut command);
    let status = command
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(destination)
        .status()?;
    let _ = std::fs::remove_file(&archive);
    if !status.success() {
        anyhow::bail!("tar extract failed with {status}");
    }
    Ok(())
}

pub(in super::super) fn find_staged_executable(root: &Path, command: &str) -> anyhow::Result<PathBuf> {
    let relative = PathBuf::from(command);
    let direct = root.join(&relative);
    if direct.is_file() {
        return Ok(direct);
    }
    let file_name = relative
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("binary command `{command}` is not a file name"))?;
    let mut named = None;
    let mut only_file = None;
    let mut file_count = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.file_name().and_then(|name| name.to_str()) == Some("download.archive") {
                continue;
            }
            file_count += 1;
            if path.file_name() == Some(file_name) {
                named = Some(path.clone());
            }
            only_file = Some(path);
        }
    }
    if let Some(path) = named {
        return Ok(path);
    }
    if file_count == 1 {
        return only_file.ok_or_else(|| anyhow::anyhow!("extracted archive is empty"));
    }
    anyhow::bail!("extracted archive does not contain `{command}`")
}

pub(in super::super) async fn prepare_user_environment(
    user_env: &UserEnvironmentLayout,
) -> anyhow::Result<()> {
    tokio::fs::create_dir_all(&user_env.user_bin).await?;
    tokio::fs::create_dir_all(&user_env.npm_bin).await?;
    tokio::fs::create_dir_all(&user_env.uv_tool_dir).await?;
    for directory in user_env.path_entries() {
        utils::shell::expose_user_bin_to_process_path(&directory);
    }
    let _ = utils::shell::refresh_process_path_after_install().await;
    Ok(())
}

pub(in super::super) async fn verify_handshake(
    agent_id: &AgentId,
    lock: &SessionLaunchLock,
    working_dir: &Path,
) -> anyhow::Result<()> {
    if is_native_engine_profile(agent_id) {
        if agents::launch_program_is_legacy_acp_shim(agent_id, &lock.absolute_acp_program) {
            anyhow::bail!(
                "legacy ACP shim `{}` cannot be used for native engine `{agent_id}`",
                lock.absolute_acp_program.display()
            );
        }
        let version = probe_version(&lock.absolute_acp_program, &["--version"])
            .await
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "native engine `{}` failed `--version` health check",
                    lock.absolute_acp_program.display()
                )
            })?;
        if version.trim().is_empty() {
            anyhow::bail!(
                "native engine `{}` returned an empty version string",
                lock.absolute_acp_program.display()
            );
        }
        return Ok(());
    }
    let (event_tx, _event_rx) = agents::manager::manager_event_channel();
    let manager = AgentConnectionManager::new(event_tx);
    let connection_id = AgentConnectionId::new();
    let (_snapshot, ready) = manager
        .register_connection(AgentConnectionLaunch {
            connection_id,
            agent_id: agent_id.clone(),
            launch_lock: lock.clone(),
            workspace_id: Uuid::nil(),
            working_dir: working_dir.to_path_buf(),
            additional_directories: Vec::new(),
            auto_approve_mode: AgentAutoApproveMode::Off,
            env: HashMap::new(),
        })
        .await;
    let readiness = tokio::time::timeout(std::time::Duration::from_secs(30), ready).await;
    let _ = manager.disconnect(connection_id).await;
    readiness
        .map_err(|_| anyhow::anyhow!("ACP handshake timed out"))?
        .map_err(|_| anyhow::anyhow!("ACP process exited before initialize"))??;
    Ok(())
}

pub(in super::super) async fn persist_lock(
    pool: &SqlitePool,
    plan: &ResolvedInstallPlan,
    installation: &InstalledPlan,
) -> anyhow::Result<()> {
    let lock_id = Uuid::new_v4();
    let source = match &plan.source {
        LockedInstallSource::BuiltInProfile => serde_json::json!({ "kind": "built_in_profile" }),
        LockedInstallSource::BuiltInProfileWithRegistry {
            snapshot_id,
            registry_id,
        } => serde_json::json!({
            "kind": "built_in_profile_with_registry",
            "snapshot_id": snapshot_id,
            "registry_id": registry_id,
        }),
        LockedInstallSource::OfficialRegistry {
            snapshot_id,
            registry_id,
        } => serde_json::json!({
            "kind": "official_registry",
            "snapshot_id": snapshot_id,
            "registry_id": registry_id,
        }),
        LockedInstallSource::UserDefinition { definition_sha256 } => serde_json::json!({
            "kind": "user_definition",
            "definition_sha256": definition_sha256,
        }),
    };
    let resolved_json = serde_json::json!({
        "source": source,
        "frozen_plan": plan,
        "absolute_acp_program": installation.launch_lock.absolute_acp_program,
        "args": installation.launch_lock.args,
        "env": installation.launch_lock.env,
        "runtime_version": installation.launch_lock.runtime_version,
        "acp_version": installation.launch_lock.acp_version,
    })
    .to_string();
    let mut transaction = pool.begin().await?;
    sqlx::query(
        r#"INSERT INTO agent_install_lock
           (id, agent_id, registry_version, platform, distribution_kind, resolved_json, created_at)
           VALUES (?, ?, ?, ?, ?, ?, ?)"#,
    )
    .bind(lock_id.to_string())
    .bind(plan.agent_id.as_str())
    .bind(plan.registry_bound_version())
    .bind(&plan.platform)
    .bind(
        plan.components
            .first()
            .map(|component| format!("{:?}", component.distribution_kind).to_lowercase())
            .unwrap_or_else(|| "unknown".to_string()),
    )
    .bind(resolved_json)
    .bind(Utc::now().to_rfc3339())
    .execute(&mut *transaction)
    .await?;
    for component in &installation.components {
        sqlx::query(
            r#"INSERT INTO agent_install_component
               (id, lock_id, component_kind, absolute_path, version, sha256,
                trust_state, ownership, shared_resource_key)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(Uuid::new_v4().to_string())
        .bind(lock_id.to_string())
        .bind(&component.kind)
        .bind(component.absolute_path.display().to_string())
        .bind(&component.version)
        .bind(&component.sha256)
        .bind("user_environment")
        .bind("external")
        .bind(Option::<String>::None)
        .execute(&mut *transaction)
        .await?;
    }
    sqlx::query(
        r#"INSERT INTO agent_installation
           (agent_id, ownership, lifecycle, current_lock_id, rollback_lock_id,
            active_operation, active_operation_id, updated_at)
           VALUES (?, 'external', 'ready', ?, NULL, NULL, NULL, CURRENT_TIMESTAMP)
           ON CONFLICT(agent_id) DO UPDATE SET
             ownership = excluded.ownership,
             rollback_lock_id = agent_installation.current_lock_id,
             current_lock_id = excluded.current_lock_id,
             lifecycle = 'ready',
             active_operation = NULL,
             active_operation_id = NULL,
             updated_at = CURRENT_TIMESTAMP"#,
    )
    .bind(plan.agent_id.as_str())
    .bind(lock_id.to_string())
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        r#"UPDATE agent_diagnostic
           SET read_at = COALESCE(read_at, CURRENT_TIMESTAMP)
           WHERE agent_id = ?
             AND severity = 'error'
             AND read_at IS NULL"#,
    )
    .bind(plan.agent_id.as_str())
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

pub(in super::super) async fn probe_version(executable: &Path, version_args: &[&str]) -> Option<String> {
    probe_version_with_path(executable, version_args, None).await
}

pub(in super::super) async fn probe_version_with_path(
    executable: &Path,
    version_args: &[&str],
    extra_bin_dir: Option<&Path>,
) -> Option<String> {
    if version_args.is_empty() {
        return None;
    }
    let mut command =
        utils::process::new_hidden_tokio_command(executable, version_args.iter().copied());
    if std::env::var_os("HERMES_NPM_AUTO_SETUP").is_none() {
        command.env("HERMES_NPM_AUTO_SETUP", "0");
    }
    if let Some(dir) = extra_bin_dir {
        prepend_command_path(&mut command, dir);
    }
    let output = utils::process::run_command_output_with_timeout(
        &mut command,
        std::time::Duration::from_secs(5),
    )
    .await
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = utils::process::decode_process_output(&output.stdout);
    let stderr = utils::process::decode_process_output(&output.stderr);
    let text = if stdout.trim().is_empty() {
        stderr
    } else {
        stdout
    };
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

pub(in super::super) async fn file_sha256(path: &Path) -> anyhow::Result<String> {
    let bytes = tokio::fs::read(path).await?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub(super) const INSTALL_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

pub(in super::super) async fn run_command(
    label: &str,
    mut command: tokio::process::Command,
) -> anyhow::Result<()> {
    command.kill_on_drop(true);
    let output =
        utils::process::run_command_output_with_timeout(&mut command, INSTALL_COMMAND_TIMEOUT)
            .await
            .map_err(|error| anyhow::anyhow!("{label} failed: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = utils::process::command_output_detail(&output)
        .unwrap_or_else(|| format!("exit status {}", output.status));
    anyhow::bail!("{label} failed: {detail}")
}

pub(in super::super) async fn run_command_with_progress<F>(
    label: &str,
    mut command: tokio::process::Command,
    percent: u8,
    on_progress: &mut F,
) -> anyhow::Result<()>
where
    F: FnMut(u8, &str),
{
    command.kill_on_drop(true);
    let output =
        utils::process::run_command_output_with_timeout(&mut command, INSTALL_COMMAND_TIMEOUT)
            .await
            .map_err(|error| anyhow::anyhow!("{label} failed: {error}"))?;
    let stdout = utils::process::decode_process_output(&output.stdout);
    let stderr = utils::process::decode_process_output(&output.stderr);
    for line in stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(40)
    {
        on_progress(percent, line);
    }
    if output.status.success() {
        return Ok(());
    }
    let detail = utils::process::command_output_detail(&output)
        .unwrap_or_else(|| format!("exit status {}", output.status));
    anyhow::bail!("{label} failed: {detail}")
}

