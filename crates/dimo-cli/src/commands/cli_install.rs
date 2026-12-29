//! Global terminal PATH registration (`dimo cli status | install | uninstall`).
//!
//! - **Windows**: installs native `dimo.exe` (copy/hardlink, never `.cmd`/`.bat`) into
//!   `%LOCALAPPDATA%\Dimo\bin\dimo.exe` with conflict & stale-version detection.
//! - **macOS / Linux**: atomic symlink at `/usr/local/bin/dimo` (fallback `~/.local/bin/dimo`)
//!   with conflict detection refusing to overwrite non-Dimo binaries unless `--force` is passed.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{args::ParsedArgs, commands::CommandOutput, output::CliError};

const MANIFEST_FILENAME: &str = ".dimo-cli-install.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstallManifest {
    managed_by: String,
    version: String,
    source_exe: String,
}

pub fn dispatch_cli(args: &ParsedArgs) -> Result<CommandOutput, CliError> {
    let sub = args.pos(1).unwrap_or("status");
    let custom_dir = args.flag("dir").map(PathBuf::from);
    let current_exe = std::env::current_exe().map_err(|err| {
        CliError::runtime(
            "exe_path_error",
            format!("Unable to determine current `dimo` executable path: {err}"),
        )
    })?;

    match sub {
        "status" => {
            let dir = resolve_target_dir(custom_dir.as_deref());
            Ok(CommandOutput::Structured(inspect_status(
                &current_exe,
                &dir,
            )))
        }
        "install" => {
            let dir = resolve_target_dir(custom_dir.as_deref());
            let force = args.has_bool("force");
            let update_user_path = custom_dir.is_none() && !args.has_bool("no-path");
            let result = install_into(&current_exe, &dir, force, update_user_path)?;
            Ok(CommandOutput::Structured(result))
        }
        "uninstall" => {
            let dir = resolve_target_dir(custom_dir.as_deref());
            let result = uninstall_from(&dir)?;
            Ok(CommandOutput::Structured(result))
        }
        other => Err(CliError::invalid_args_with_hint(
            format!("Unknown `cli` subcommand `{other}`."),
            "Valid subcommands: status, install, uninstall.",
        )),
    }
}

pub fn binary_filename() -> &'static str {
    if cfg!(windows) { "dimo.exe" } else { "dimo" }
}

pub fn default_install_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = dirs::data_local_dir() {
            return local.join("Dimo").join("bin");
        }
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".dimo")
            .join("bin")
    }
    #[cfg(not(windows))]
    {
        let usr_local = PathBuf::from("/usr/local/bin");
        if is_dir_writable(&usr_local) {
            return usr_local;
        }
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".local")
            .join("bin")
    }
}

fn resolve_target_dir(override_dir: Option<&Path>) -> PathBuf {
    override_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(default_install_dir)
}

#[cfg(not(windows))]
fn is_dir_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".dimo-cli-probe-{}", std::process::id()));
    match fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn read_manifest(dir: &Path) -> Option<InstallManifest> {
    let text = fs::read_to_string(dir.join(MANIFEST_FILENAME)).ok()?;
    serde_json::from_str(&text).ok()
}

fn is_dimo_managed_target(dir: &Path, target_bin: &Path) -> bool {
    if let Some(manifest) = read_manifest(dir)
        && manifest.managed_by == "dimo-cli"
    {
        return true;
    }
    if let Ok(link_target) = fs::read_link(target_bin) {
        let lower = link_target.to_string_lossy().to_ascii_lowercase();
        if lower.contains("dimo") {
            return true;
        }
    }
    false
}

fn is_dir_in_path(dir: &Path) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    let needle = normalize_path_cmp(dir);
    std::env::split_paths(&path_var).any(|entry| normalize_path_cmp(&entry) == needle)
}

fn normalize_path_cmp(path: &Path) -> String {
    let s = path
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_string();
    if cfg!(windows) {
        s.to_ascii_lowercase()
    } else {
        s
    }
}

/// Inspect installation status, PATH membership, conflict state, and staleness.
pub fn inspect_status(current_exe: &Path, install_dir: &Path) -> Value {
    let target_bin = install_dir.join(binary_filename());
    let exists = target_bin.exists() || target_bin.symlink_metadata().is_ok();
    let manifest = read_manifest(install_dir);
    let managed_by_dimo = exists && is_dimo_managed_target(install_dir, &target_bin);
    let conflict = exists && !managed_by_dimo;
    let current_version = env!("CARGO_PKG_VERSION");
    let installed_version = manifest.as_ref().map(|m| m.version.clone());
    let stale = managed_by_dimo
        && installed_version
            .as_deref()
            .is_some_and(|ver| ver != current_version);

    json!({
        "currentExe": current_exe.display().to_string(),
        "currentVersion": current_version,
        "installDir": install_dir.display().to_string(),
        "targetBin": target_bin.display().to_string(),
        "installed": managed_by_dimo,
        "installedVersion": installed_version,
        "stale": stale,
        "conflict": conflict,
        "inPath": is_dir_in_path(install_dir),
    })
}

/// Install `current_exe` into `install_dir` with conflict detection and manifest tracking.
pub fn install_into(
    current_exe: &Path,
    install_dir: &Path,
    force: bool,
    update_user_path: bool,
) -> Result<Value, CliError> {
    fs::create_dir_all(install_dir).map_err(|err| {
        CliError::runtime(
            "install_dir_error",
            format!(
                "Failed to create CLI install directory `{}`: {err}",
                install_dir.display()
            ),
        )
    })?;

    let target_bin = install_dir.join(binary_filename());
    let exists = target_bin.exists() || target_bin.symlink_metadata().is_ok();
    if exists && !is_dimo_managed_target(install_dir, &target_bin) && !force {
        return Err(CliError::conflict(
            "cli_binary_conflict",
            format!(
                "Refusing to overwrite non-Dimo binary at `{}`.",
                target_bin.display()
            ),
        )
        .with_hint("Pass `--force` to replace it or `--dir <custom-dir>` to install elsewhere."));
    }

    let strategy = install_binary_link_or_copy(current_exe, &target_bin)?;

    let manifest = InstallManifest {
        managed_by: "dimo-cli".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        source_exe: current_exe.display().to_string(),
    };
    let manifest_json = serde_json::to_string_pretty(&manifest).map_err(|err| {
        CliError::runtime(
            "manifest_serialize_error",
            format!("Failed to serialize manifest: {err}"),
        )
    })?;
    fs::write(install_dir.join(MANIFEST_FILENAME), manifest_json).map_err(|err| {
        CliError::runtime(
            "manifest_write_error",
            format!("Failed to write install manifest: {err}"),
        )
    })?;

    let path_updated = if update_user_path && !is_dir_in_path(install_dir) {
        ensure_user_path_contains(install_dir)
    } else {
        false
    };

    Ok(json!({
        "installed": true,
        "strategy": strategy,
        "version": env!("CARGO_PKG_VERSION"),
        "sourceExe": current_exe.display().to_string(),
        "targetBin": target_bin.display().to_string(),
        "inPath": is_dir_in_path(install_dir) || path_updated,
        "pathUpdated": path_updated,
    }))
}

fn install_binary_link_or_copy(source: &Path, target: &Path) -> Result<&'static str, CliError> {
    if normalize_path_cmp(source) == normalize_path_cmp(target) {
        return Ok("already_in_place");
    }

    #[cfg(unix)]
    {
        let tmp = target.with_extension("dimo-tmp");
        let _ = fs::remove_file(&tmp);
        std::os::unix::fs::symlink(source, &tmp).map_err(|err| {
            CliError::runtime(
                "symlink_error",
                format!(
                    "Failed to create symlink `{}` -> `{}`: {err}",
                    tmp.display(),
                    source.display()
                ),
            )
        })?;
        fs::rename(&tmp, target).map_err(|err| {
            let _ = fs::remove_file(&tmp);
            CliError::runtime(
                "install_rename_error",
                format!(
                    "Failed to atomically place symlink `{}`: {err}",
                    target.display()
                ),
            )
        })?;
        Ok("symlink")
    }

    #[cfg(windows)]
    {
        // Always copy rather than hard-linking so running `%LOCALAPPDATA%\Dimo\bin\dimo.exe`
        // never holds a file lock on `$INSTDIR\resources\bin\dimo.exe` during updates/uninstalls.
        let tmp = target.with_extension("exe.tmp");
        let _ = fs::remove_file(&tmp);
        fs::copy(source, &tmp).map_err(|err| {
            CliError::runtime(
                "copy_error",
                format!(
                    "Failed to copy `{}` to `{}`: {err}",
                    source.display(),
                    tmp.display()
                ),
            )
        })?;
        if let Err(first_err) = fs::rename(&tmp, target) {
            if target.exists() {
                let retired = target.with_extension(format!("exe.old-{}", std::process::id()));
                let _ = fs::remove_file(&retired);
                let _ = fs::rename(target, &retired);
                fs::rename(&tmp, target).map_err(|err| {
                    let _ = fs::remove_file(&tmp);
                    CliError::runtime(
                        "install_rename_error",
                        format!("Failed to replace `{}`: {err}", target.display()),
                    )
                })?;
                let _ = fs::remove_file(&retired);
            } else {
                let _ = fs::remove_file(&tmp);
                return Err(CliError::runtime(
                    "install_rename_error",
                    format!("Failed to replace `{}`: {first_err}", target.display()),
                ));
            }
        }
        Ok("copy")
    }
}

/// Remove a Dimo-managed binary/symlink from `install_dir`.
pub fn uninstall_from(install_dir: &Path) -> Result<Value, CliError> {
    let target_bin = install_dir.join(binary_filename());
    let exists = target_bin.exists() || target_bin.symlink_metadata().is_ok();
    if !exists {
        let _ = fs::remove_file(install_dir.join(MANIFEST_FILENAME));
        return Ok(json!({
            "uninstalled": false,
            "reason": "not_installed",
            "targetBin": target_bin.display().to_string(),
        }));
    }
    if !is_dimo_managed_target(install_dir, &target_bin) {
        return Err(CliError::conflict(
            "cli_binary_conflict",
            format!(
                "Refusing to remove non-Dimo binary at `{}`.",
                target_bin.display()
            ),
        ));
    }

    fs::remove_file(&target_bin).map_err(|err| {
        CliError::runtime(
            "uninstall_error",
            format!("Failed to remove `{}`: {err}", target_bin.display()),
        )
    })?;
    let _ = fs::remove_file(install_dir.join(MANIFEST_FILENAME));

    Ok(json!({
        "uninstalled": true,
        "targetBin": target_bin.display().to_string(),
    }))
}

#[cfg(windows)]
fn ensure_user_path_contains(dir: &Path) -> bool {
    let dir_str = dir.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$target = '{dir_str}'; \
         $cur = [Environment]::GetEnvironmentVariable('Path', 'User'); \
         $parts = @(); if ($cur) {{ $parts = $cur.Split(';') | Where-Object {{ $_ -ne '' }} }}; \
         if (-not ($parts | Where-Object {{ $_.TrimEnd('\\') -ieq $target.TrimEnd('\\') }})) {{ \
           $next = (@($target) + $parts) -join ';'; \
           [Environment]::SetEnvironmentVariable('Path', $next, 'User'); \
         }}"
    );
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(windows))]
fn ensure_user_path_contains(_dir: &Path) -> bool {
    false
}
