//! Stable terminal command exposure for Dimo-managed Agent runtimes.

use std::{
    borrow::Cow,
    ffi::OsStr,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use api_types::AgentId;
use uuid::Uuid;

const PROFILE_BLOCK_START: &str = "# >>> Dimo managed Agent CLI >>>";
const PROFILE_BLOCK_END: &str = "# <<< Dimo managed Agent CLI <<<";
const SHIM_MARKER_PREFIX: &str = "# Dimo Agent CLI: ";
const WINDOWS_SHIM_MARKER_PREFIX: &str = "rem Dimo Agent CLI: ";
const TOOLCHAIN_SHIM_MARKER_PREFIX: &str = "# Dimo toolchain: ";
const WINDOWS_TOOLCHAIN_SHIM_MARKER_PREFIX: &str = "rem Dimo toolchain: ";

/// A published shim is a handful of lines. Anything larger is a real executable
/// and is never scanned for the ownership marker.
const MAX_SHIM_BYTES: u64 = 8 * 1024;

/// Prefix of the throwaway directory a managed install is prepared in before it
/// is promoted to the Agent's install root.
const STAGING_DIRECTORY_PREFIX: &str = ".staging-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellFamily {
    Windows,
    Zsh,
    Bash,
    Fish,
    Posix,
}

impl ShellFamily {
    pub fn from_shell_path(shell: Option<&Path>) -> Self {
        match shell
            .and_then(Path::file_name)
            .and_then(|value| value.to_str())
            .unwrap_or_default()
        {
            "zsh" => Self::Zsh,
            "bash" => Self::Bash,
            "fish" => Self::Fish,
            _ => Self::Posix,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedCliCommand {
    pub command_name: String,
    pub shim_path: PathBuf,
}

struct CliPublication<'a> {
    home_dir: &'a Path,
    agent_id: &'a AgentId,
    managed_install_root: &'a Path,
    runtime_executable: &'a Path,
    runtime_path_entries: &'a [PathBuf],
    shell: ShellFamily,
    effective_path: Option<&'a OsStr>,
}

#[derive(Debug, thiserror::Error)]
pub enum CliExposureError {
    #[error("managed Runtime executable does not exist: {0}")]
    RuntimeMissing(PathBuf),
    #[error("managed Runtime executable is outside its Agent installation: {0}")]
    RuntimeOutsideInstallation(PathBuf),
    #[error(
        "managed Runtime `{path}` is still inside a staging directory and has not been promoted into {install_root}"
    )]
    UnpromotedRuntime {
        path: PathBuf,
        install_root: PathBuf,
    },
    #[error("locked base Runtime PATH entry is not an absolute directory: {0}")]
    InvalidRuntimePath(PathBuf),
    #[error("managed Runtime executable has no safe terminal command name: {0}")]
    UnsafeCommandName(String),
    #[error(
        "terminal command `{command}` already resolves to `{existing_path}` and is not managed by Agent `{agent_id}`"
    )]
    CommandConflict {
        command: String,
        agent_id: AgentId,
        existing_path: PathBuf,
    },
    #[error(
        "terminal command `{command}` already exists at `{existing_path}` and is not a Dimo toolchain shim"
    )]
    ToolchainCommandConflict {
        command: String,
        existing_path: PathBuf,
    },
    #[error("failed to manage terminal command: {0}")]
    Io(#[from] std::io::Error),
}

/// Publish a shared toolchain (Node, npm, npx) into the user environment.
///
/// Writes shims under `~/.local/bin` and puts that directory on the user PATH.
/// This is not an Agent installation artifact: uninstalling an Agent must not
/// remove these commands.
pub fn publish_user_toolchain_commands(
    home_dir: &Path,
    toolchain_bin_dir: &Path,
    commands: &[&str],
    shell: ShellFamily,
) -> Result<Vec<PublishedCliCommand>, CliExposureError> {
    if !toolchain_bin_dir.is_absolute() || !toolchain_bin_dir.is_dir() {
        return Err(CliExposureError::InvalidRuntimePath(
            toolchain_bin_dir.to_path_buf(),
        ));
    }
    let user_bin = home_dir.join(".local").join("bin");
    fs::create_dir_all(&user_bin)?;
    ensure_shell_path(home_dir, shell)?;
    #[cfg(windows)]
    {
        ensure_shell_path(home_dir, ShellFamily::Windows)?;
    }
    let mut published = Vec::new();
    for command in commands {
        let source = toolchain_command_path(toolchain_bin_dir, command);
        if !source.is_file() {
            continue;
        }
        let shim_path = terminal_shim_path(&user_bin, command);
        ensure_replaceable_toolchain_shim(&shim_path, command)?;
        write_toolchain_shim_atomically(&shim_path, command, &source, toolchain_bin_dir)?;
        published.push(PublishedCliCommand {
            command_name: (*command).to_string(),
            shim_path,
        });
    }
    Ok(published)
}

/// Install Node.js and npm into the user environment after a managed bootstrap.
///
/// Puts `node`, `npm`, and `npx` on the user PATH (`~/.local/bin` plus the
/// current process) so ACP packages with `#!/usr/bin/env node` can run.
pub fn export_managed_node_to_user_environment(
    home_dir: &Path,
    node_bin_dir: &Path,
    shell: ShellFamily,
) -> Result<Vec<PublishedCliCommand>, CliExposureError> {
    let published =
        publish_user_toolchain_commands(home_dir, node_bin_dir, &["node", "npm", "npx"], shell)?;
    let user_bin = home_dir.join(".local").join("bin");
    workspace_utils::shell::expose_user_bin_to_process_path(&user_bin);
    workspace_utils::shell::expose_user_bin_to_process_path(node_bin_dir);
    Ok(published)
}

/// Install Bun into the user environment after a managed bootstrap.
///
/// Puts `bun` on the user PATH (`~/.local/bin` plus the current process) so
/// ACP packages such as `@oh-my-pi/pi-coding-agent` (`#!/usr/bin/env bun` /
/// `omp.cmd` invoking `bun`) can run.
pub fn export_managed_bun_to_user_environment(
    home_dir: &Path,
    bun_bin_dir: &Path,
    shell: ShellFamily,
) -> Result<Vec<PublishedCliCommand>, CliExposureError> {
    let published = publish_user_toolchain_commands(home_dir, bun_bin_dir, &["bun"], shell)?;
    let user_bin = home_dir.join(".local").join("bin");
    #[cfg(windows)]
    {
        let source_exe = bun_bin_dir.join("bun.exe");
        let dest_exe = user_bin.join("bun.exe");
        if source_exe.is_file() && !paths_refer_to_same_file(&source_exe, &dest_exe) {
            let temporary =
                dest_exe.with_file_name(format!(".bun.exe.dimo-toolchain-{}.tmp", Uuid::new_v4()));
            if fs::copy(&source_exe, &temporary).is_ok()
                && replace_file_atomically(&temporary, &dest_exe).is_err()
            {
                let _ = fs::remove_file(&temporary);
            }
        }
    }
    workspace_utils::shell::expose_user_bin_to_process_path(&user_bin);
    workspace_utils::shell::expose_user_bin_to_process_path(bun_bin_dir);
    Ok(published)
}

pub fn publish_managed_runtime_cli(
    home_dir: &Path,
    agent_id: &AgentId,
    managed_install_root: &Path,
    runtime_executable: &Path,
    runtime_path_entries: &[PathBuf],
    shell: ShellFamily,
) -> Result<PublishedCliCommand, CliExposureError> {
    let effective_path = std::env::var_os("PATH");
    publish_managed_runtime_cli_with_path(CliPublication {
        home_dir,
        agent_id,
        managed_install_root,
        runtime_executable,
        runtime_path_entries,
        shell,
        effective_path: effective_path.as_deref(),
    })
}

fn publish_managed_runtime_cli_with_path(
    publication: CliPublication<'_>,
) -> Result<PublishedCliCommand, CliExposureError> {
    let CliPublication {
        home_dir,
        agent_id,
        managed_install_root,
        runtime_executable,
        runtime_path_entries,
        shell,
        effective_path,
    } = publication;
    if !runtime_executable.starts_with(managed_install_root) {
        return Err(CliExposureError::RuntimeOutsideInstallation(
            runtime_executable.to_path_buf(),
        ));
    }
    let runtime_executable = published_runtime_target(runtime_executable, managed_install_root)?;
    let runtime_executable = runtime_executable.as_ref();
    if !runtime_executable.is_file() {
        return Err(CliExposureError::RuntimeMissing(
            runtime_executable.to_path_buf(),
        ));
    }
    validate_runtime_path_entries(runtime_path_entries)?;
    let command_name = runtime_command_name(runtime_executable)?;
    let bin_dir = home_dir.join(".local").join("bin");
    fs::create_dir_all(&bin_dir)?;
    let shim_path = terminal_shim_path(&bin_dir, &command_name);
    ensure_replaceable_shim(&shim_path, agent_id, &command_name)?;
    ensure_no_effective_path_conflict(
        &command_name,
        effective_path,
        home_dir,
        &shim_path,
        runtime_executable,
        agent_id,
    )?;
    ensure_shell_path(home_dir, shell)?;
    write_shim_atomically(
        &shim_path,
        agent_id,
        runtime_executable,
        runtime_path_entries,
    )?;
    Ok(PublishedCliCommand {
        command_name,
        shim_path,
    })
}

pub fn remove_managed_runtime_cli(
    home_dir: &Path,
    agent_id: &AgentId,
    runtime_executable: &Path,
) -> Result<(), CliExposureError> {
    let command_name = runtime_command_name(runtime_executable)?;
    let shim_path = terminal_shim_path(&home_dir.join(".local").join("bin"), &command_name);
    match fs::read(&shim_path) {
        Ok(existing) if shim_is_owned_by(&existing, agent_id) => {
            fs::remove_file(shim_path)?;
            Ok(())
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn runtime_command_name(runtime_executable: &Path) -> Result<String, CliExposureError> {
    let file_name = runtime_executable
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let lower_file_name = file_name.to_ascii_lowercase();
    let command = [".exe", ".cmd", ".bat"]
        .into_iter()
        .find(|suffix| lower_file_name.ends_with(suffix))
        .map(|suffix| &file_name[..file_name.len() - suffix.len()])
        .unwrap_or(file_name);
    if command.is_empty()
        || command.starts_with('.')
        || !command
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(CliExposureError::UnsafeCommandName(file_name.to_string()));
    }
    Ok(command.to_string())
}

/// The path a published shim must name for `runtime_executable`.
///
/// A managed install is prepared under a `.staging-<id>` directory and promoted
/// — renamed — into the Agent's install root; the staging directory does not
/// outlive the install. A lock that still names a staging path therefore
/// describes a location that is about to disappear, and a shim published from it
/// would shadow the user's own command of the same name on PATH only to break.
/// The promoted location is the one worth publishing, so a staging path is
/// rewritten onto the install root and refused when nothing has been promoted
/// there yet.
fn published_runtime_target<'a>(
    runtime_executable: &'a Path,
    managed_install_root: &Path,
) -> Result<Cow<'a, Path>, CliExposureError> {
    let Ok(relative) = runtime_executable.strip_prefix(managed_install_root) else {
        return Ok(Cow::Borrowed(runtime_executable));
    };
    let mut components = relative.components();
    let is_staging = components
        .next()
        .and_then(|component| component.as_os_str().to_str())
        .is_some_and(|name| name.starts_with(STAGING_DIRECTORY_PREFIX));
    if !is_staging {
        return Ok(Cow::Borrowed(runtime_executable));
    }
    let promoted = managed_install_root.join(components.as_path());
    if promoted.is_file() {
        return Ok(Cow::Owned(promoted));
    }
    Err(CliExposureError::UnpromotedRuntime {
        path: runtime_executable.to_path_buf(),
        install_root: managed_install_root.to_path_buf(),
    })
}

fn terminal_shim_path(bin_dir: &Path, command_name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        bin_dir.join(format!("{command_name}.cmd"))
    }
    #[cfg(not(windows))]
    {
        bin_dir.join(command_name)
    }
}

fn ensure_replaceable_shim(
    shim_path: &Path,
    agent_id: &AgentId,
    command_name: &str,
) -> Result<(), CliExposureError> {
    match fs::read(shim_path) {
        Ok(existing) if shim_is_owned_by(&existing, agent_id) => Ok(()),
        Ok(_) => Err(CliExposureError::CommandConflict {
            command: command_name.to_string(),
            agent_id: agent_id.clone(),
            existing_path: shim_path.to_path_buf(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn ensure_no_effective_path_conflict(
    command_name: &str,
    effective_path: Option<&OsStr>,
    home_dir: &Path,
    shim_path: &Path,
    runtime_executable: &Path,
    agent_id: &AgentId,
) -> Result<(), CliExposureError> {
    let Some(effective_path) = effective_path else {
        return Ok(());
    };
    let existing = match which::which_in(command_name, Some(effective_path), home_dir) {
        Ok(existing) => existing,
        Err(which::Error::CannotFindBinaryPath) => return Ok(()),
        Err(error) => return Err(std::io::Error::other(error).into()),
    };
    let existing_is_ours = paths_refer_to_same_file(&existing, shim_path)
        && fs::read(shim_path).is_ok_and(|contents| shim_is_owned_by(&contents, agent_id));
    if existing_is_ours || paths_refer_to_same_file(&existing, runtime_executable) {
        return Ok(());
    }
    Err(CliExposureError::CommandConflict {
        command: command_name.to_string(),
        agent_id: agent_id.clone(),
        existing_path: existing,
    })
}

fn paths_refer_to_same_file(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn shim_is_owned_by(contents: &[u8], agent_id: &AgentId) -> bool {
    shim_marker_owner(contents).is_some_and(|owner| owner.eq_ignore_ascii_case(agent_id.as_str()))
}

/// The value on one of Dimo's ownership marker lines, in a file it published.
///
/// Every marker is read the same way: the first line carrying either the POSIX
/// or the Windows prefix yields the name that follows it. Both prefixes are
/// matched as a full prefix, and a marker with nothing after it names nothing.
fn marker_value<'a>(contents: &'a [u8], prefixes: (&[u8], &[u8])) -> Option<&'a str> {
    let (posix_prefix, windows_prefix) = prefixes;
    contents.split(|byte| *byte == b'\n').find_map(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let value = line.strip_prefix(posix_prefix).or_else(|| {
            let (prefix, rest) = line.split_at_checked(windows_prefix.len())?;
            prefix.eq_ignore_ascii_case(windows_prefix).then_some(rest)
        })?;
        let value = std::str::from_utf8(value).ok()?.trim();
        (!value.is_empty()).then_some(value)
    })
}

/// The Agent named on a published shim's ownership marker line.
fn shim_marker_owner(contents: &[u8]) -> Option<&str> {
    marker_value(
        contents,
        (
            SHIM_MARKER_PREFIX.as_bytes(),
            WINDOWS_SHIM_MARKER_PREFIX.as_bytes(),
        ),
    )
}

/// The command named on a published toolchain shim's ownership marker line.
fn toolchain_shim_marker_owner(contents: &[u8]) -> Option<&str> {
    marker_value(
        contents,
        (
            TOOLCHAIN_SHIM_MARKER_PREFIX.as_bytes(),
            WINDOWS_TOOLCHAIN_SHIM_MARKER_PREFIX.as_bytes(),
        ),
    )
}

/// The Agent that owns the published CLI shim at `path`, if `path` is one.
///
/// Dimo writes shims for its managed Runtimes into the user's `~/.local/bin`,
/// where they are indistinguishable from a user-installed command by name alone.
/// Callers asking "does this machine already have this Runtime?" must be able to
/// tell Dimo's own artifact from the user's, and the marker line is the only
/// durable evidence of that.
pub fn published_cli_shim_agent(path: &Path) -> Option<AgentId> {
    read_published_shim(path).map(|(agent_id, _)| agent_id)
}

/// The Runtime a published shim executes, if that target still exists.
pub fn published_cli_shim_target(path: &Path) -> Option<PathBuf> {
    let (_, contents) = read_published_shim(path)?;
    let target = shim_runtime_target(&contents)?;
    target.is_file().then_some(target)
}

/// Read a published shim: the Agent that owns it, plus its contents.
///
/// The size guard keeps this from slurping a real executable that merely shares
/// the command's name.
fn read_published_shim(path: &Path) -> Option<(AgentId, Vec<u8>)> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_SHIM_BYTES {
        return None;
    }
    let contents = fs::read(path).ok()?;
    let agent_id = AgentId::parse(shim_marker_owner(&contents)?).ok()?;
    Some((agent_id, contents))
}

/// Every user-owned Runtime on PATH, skipping Dimo shims and WindowsApps aliases.
pub async fn resolve_user_runtime_commands(command: &str) -> Vec<PathBuf> {
    let command = command.trim();
    if command.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut push = |path: PathBuf| {
        if !found.iter().any(|existing| existing == &path) {
            found.push(path);
        }
    };
    // The standard resolver also searches the well-known user bin directories
    // and can repair a desktop-launched PATH from the login shell, which widens
    // what the PATH scan below can see.
    for resolved in workspace_utils::shell::resolve_executable_paths(command).await {
        if published_cli_shim_agent(&resolved).is_none() {
            push(resolved);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let search_path = std::env::var_os("PATH");
        for candidate in user_runtimes_in(command, search_path.as_deref(), &cwd) {
            push(candidate);
        }
    }
    found
}

/// The first `command` on `search_path` that is not a shim Dimo published.
#[cfg(test)]
fn first_user_runtime_in(
    command: &str,
    search_path: Option<&OsStr>,
    cwd: &Path,
) -> Option<PathBuf> {
    user_runtimes_in(command, search_path, cwd)
        .into_iter()
        .next()
}

fn user_runtimes_in(command: &str, search_path: Option<&OsStr>, cwd: &Path) -> Vec<PathBuf> {
    let Ok(iter) = which::which_in_all(command, search_path, cwd) else {
        return Vec::new();
    };
    workspace_utils::process::spawnable_commands(
        iter.filter(|candidate| {
            candidate.is_file() && published_cli_shim_agent(candidate).is_none()
        }),
    )
}

/// The Runtime a published shim runs, read back from the shim itself.
///
/// The target cannot be re-derived from settings: a shim outlives the install
/// that wrote it, which is precisely when the question matters. The shim is the
/// only durable record of what it points at.
fn shim_runtime_target(contents: &[u8]) -> Option<PathBuf> {
    let text = std::str::from_utf8(contents).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("exec ") {
            let quoted = rest.strip_suffix(" \"$@\"")?;
            return unquote_posix_shim_value(quoted).map(PathBuf::from);
        }
        if let Some(rest) = line.strip_suffix(" %*") {
            let quoted = rest.strip_prefix('"')?.strip_suffix('"')?;
            return Some(PathBuf::from(quoted.replace("%%", "%")));
        }
    }
    None
}

fn unquote_posix_shim_value(value: &str) -> Option<String> {
    let inner = value.strip_prefix('\'')?.strip_suffix('\'')?;
    Some(inner.replace("'\"'\"'", "'"))
}

/// Whether Dimo published the file at hand.
///
/// The marker line is the only evidence of that, and it is what keeps a user's
/// own command of the same name from being mistaken for one of ours.
fn is_dimo_published_shim(contents: &[u8]) -> bool {
    shim_marker_owner(contents).is_some() || toolchain_shim_marker_owner(contents).is_some()
}

/// Whether `path` is a Dimo-published toolchain shim (`node`, `npm`, `npx`, `bun`, ...).
pub fn path_is_dimo_toolchain_shim(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() || metadata.len() > MAX_SHIM_BYTES {
        return false;
    }
    fs::read(path)
        .ok()
        .is_some_and(|contents| toolchain_shim_marker_owner(&contents).is_some())
}

/// Remove shims Dimo published whose target no longer exists.
///
/// A shim outlives the installation it points at: the managed tree is deleted,
/// or an install is abandoned before it is promoted, and the command stays on
/// the user's `PATH` pointing at nothing. It carries the vendor command name, so
/// a dead shim shadows whatever the user installed under that name — their own
/// Runtime, or their own Node — and the failure names neither Dimo nor the
/// shim. Nothing else removes it, because nothing else knows it is there.
///
/// Only a file carrying one of Dimo's own ownership markers is ever considered,
/// and the sweep is deliberately literal about liveness: a shim is orphaned only
/// when the program it names is not an existing file. A shim whose command is
/// merely *unexpected* — one Dimo would no longer publish — still runs, and
/// removing it would take a working command away from the user.
pub fn remove_orphaned_cli_shims(
    home_dir: &Path,
) -> Result<Vec<PublishedCliCommand>, CliExposureError> {
    let bin_dir = home_dir.join(".local").join("bin");
    let entries = match fs::read_dir(&bin_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut removed = Vec::new();
    for entry in entries {
        let shim_path = entry?.path();
        let Ok(metadata) = fs::metadata(&shim_path) else {
            continue;
        };
        // Same guard as reading a shim: a handful of lines, never a real
        // executable that merely shares the command's name.
        if !metadata.is_file() || metadata.len() > MAX_SHIM_BYTES {
            continue;
        }
        let Ok(contents) = fs::read(&shim_path) else {
            continue;
        };
        if !is_dimo_published_shim(&contents) {
            continue;
        }
        let Some(target) = shim_runtime_target(&contents) else {
            // Not readable as a shim Dimo wrote: it cannot be proven that the
            // target is gone, so the file is left alone rather than guessed at.
            continue;
        };
        if target.is_file() {
            continue;
        }
        let Some(command_name) = shim_path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if let Err(error) = fs::remove_file(&shim_path) {
            tracing::warn!(
                path = %shim_path.display(),
                %error,
                "failed to remove an orphaned CLI shim"
            );
            continue;
        }
        removed.push(PublishedCliCommand {
            command_name: command_name.to_string(),
            shim_path,
        });
    }
    Ok(removed)
}

fn write_shim_atomically(
    shim_path: &Path,
    agent_id: &AgentId,
    runtime_executable: &Path,
    runtime_path_entries: &[PathBuf],
) -> Result<(), CliExposureError> {
    let temporary = shim_path.with_file_name(format!(
        ".{}.dimo-{}.tmp",
        shim_path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("agent"),
        Uuid::new_v4()
    ));
    let contents = render_shim(
        native_shim_format(),
        agent_id,
        runtime_executable,
        runtime_path_entries,
    );
    fs::write(&temporary, contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755))?;
    }
    if let Err(error) = replace_file_atomically(&temporary, shim_path) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn native_shim_format() -> ShellFamily {
    ShellFamily::Posix
}

#[cfg(windows)]
fn native_shim_format() -> ShellFamily {
    ShellFamily::Windows
}

fn validate_runtime_path_entries(entries: &[PathBuf]) -> Result<(), CliExposureError> {
    for entry in entries {
        if !entry.is_absolute() || !entry.is_dir() {
            return Err(CliExposureError::InvalidRuntimePath(entry.clone()));
        }
        let contains_path_separator = if cfg!(windows) {
            entry.to_string_lossy().contains(';')
        } else {
            entry.to_string_lossy().contains(':')
        };
        if contains_path_separator {
            return Err(CliExposureError::InvalidRuntimePath(entry.clone()));
        }
    }
    Ok(())
}

fn render_shim(
    format: ShellFamily,
    agent_id: &AgentId,
    runtime_executable: &Path,
    runtime_path_entries: &[PathBuf],
) -> String {
    match format {
        ShellFamily::Windows => {
            let normalized_exe =
                workspace_utils::path::normalize_windows_extended_path_prefix(runtime_executable);
            let escaped_exe = escape_windows_batch_value(&normalized_exe.to_string_lossy());
            let mut needs_utf8_cp = !escaped_exe.is_ascii();
            let path_binding = if runtime_path_entries.is_empty() {
                String::new()
            } else {
                let prefix = runtime_path_entries
                    .iter()
                    .map(|entry| {
                        let normalized =
                            workspace_utils::path::normalize_windows_extended_path_prefix(entry);
                        escape_windows_batch_value(&normalized.to_string_lossy())
                    })
                    .collect::<Vec<_>>()
                    .join(";");
                if !prefix.is_ascii() {
                    needs_utf8_cp = true;
                }
                format!("set \"PATH={prefix};%PATH%\"\r\n")
            };
            let codepage_line = if needs_utf8_cp {
                "chcp 65001 >nul\r\n"
            } else {
                ""
            };
            format!(
                "@echo off\r\nsetlocal DisableDelayedExpansion\r\n{WINDOWS_SHIM_MARKER_PREFIX}{}\r\n{codepage_line}{path_binding}\"{escaped_exe}\" %*\r\nexit /b %ERRORLEVEL%\r\n",
                agent_id.as_str(),
            )
        }
        ShellFamily::Zsh | ShellFamily::Bash | ShellFamily::Fish | ShellFamily::Posix => {
            let path_binding = if runtime_path_entries.is_empty() {
                String::new()
            } else {
                let prefix = runtime_path_entries
                    .iter()
                    .map(|entry| shell_quote(entry))
                    .collect::<Vec<_>>()
                    .join(":");
                format!("PATH={prefix}:\"$PATH\"\nexport PATH\n")
            };
            format!(
                "#!/bin/sh\n{SHIM_MARKER_PREFIX}{}\n{path_binding}exec {} \"$@\"\n",
                agent_id.as_str(),
                shell_quote(runtime_executable)
            )
        }
    }
}

fn escape_windows_batch_value(value: &str) -> String {
    value.replace('%', "%%")
}

fn toolchain_command_path(bin_dir: &Path, command: &str) -> PathBuf {
    if cfg!(windows) {
        match command {
            "node" => bin_dir.join("node.exe"),
            "bun" => bin_dir.join("bun.exe"),
            "uv" => bin_dir.join("uv.exe"),
            "npm" => bin_dir.join("npm.cmd"),
            "npx" => bin_dir.join("npx.cmd"),
            other => bin_dir.join(format!("{other}.cmd")),
        }
    } else {
        bin_dir.join(command)
    }
}

fn ensure_replaceable_toolchain_shim(
    shim_path: &Path,
    command_name: &str,
) -> Result<(), CliExposureError> {
    match fs::read(shim_path) {
        Ok(existing) if toolchain_shim_is_owned(&existing, command_name) => Ok(()),
        Ok(_) => Err(CliExposureError::ToolchainCommandConflict {
            command: command_name.to_string(),
            existing_path: shim_path.to_path_buf(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn toolchain_shim_is_owned(contents: &[u8], command_name: &str) -> bool {
    toolchain_shim_marker_owner(contents).is_some_and(|owner| owner == command_name)
}

fn write_toolchain_shim_atomically(
    shim_path: &Path,
    command_name: &str,
    runtime_executable: &Path,
    toolchain_bin_dir: &Path,
) -> Result<(), CliExposureError> {
    let temporary = shim_path.with_file_name(format!(
        ".{}.dimo-toolchain-{}.tmp",
        shim_path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("toolchain"),
        Uuid::new_v4()
    ));
    let contents = render_toolchain_shim(
        native_shim_format(),
        command_name,
        runtime_executable,
        toolchain_bin_dir,
    );
    fs::write(&temporary, contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o755))?;
    }
    if let Err(error) = replace_file_atomically(&temporary, shim_path) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

fn render_toolchain_shim(
    format: ShellFamily,
    command_name: &str,
    runtime_executable: &Path,
    toolchain_bin_dir: &Path,
) -> String {
    match format {
        ShellFamily::Windows => {
            let normalized_dir =
                workspace_utils::path::normalize_windows_extended_path_prefix(toolchain_bin_dir);
            let normalized_exe =
                workspace_utils::path::normalize_windows_extended_path_prefix(runtime_executable);
            let escaped_dir = escape_windows_batch_value(&normalized_dir.to_string_lossy());
            let escaped_exe = escape_windows_batch_value(&normalized_exe.to_string_lossy());
            let codepage_line = if !escaped_dir.is_ascii() || !escaped_exe.is_ascii() {
                "chcp 65001 >nul\r\n"
            } else {
                ""
            };
            format!(
                "@echo off\r\nsetlocal DisableDelayedExpansion\r\n{WINDOWS_TOOLCHAIN_SHIM_MARKER_PREFIX}{command_name}\r\n{codepage_line}set \"PATH={escaped_dir};%PATH%\"\r\n\"{escaped_exe}\" %*\r\nexit /b %ERRORLEVEL%\r\n",
            )
        }
        ShellFamily::Zsh | ShellFamily::Bash | ShellFamily::Fish | ShellFamily::Posix => {
            format!(
                "#!/bin/sh\n{TOOLCHAIN_SHIM_MARKER_PREFIX}{command_name}\nPATH={}:\"$PATH\"\nexport PATH\nexec {} \"$@\"\n",
                shell_quote(toolchain_bin_dir),
                shell_quote(runtime_executable)
            )
        }
    }
}

#[cfg(not(windows))]
fn replace_file_atomically(temporary: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(temporary, destination)
}

#[cfg(windows)]
fn replace_file_atomically(temporary: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let temporary: Vec<u16> = temporary.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    if unsafe {
        MoveFileExW(
            temporary.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\"'\"'"))
}

fn ensure_shell_path(home_dir: &Path, shell: ShellFamily) -> Result<(), CliExposureError> {
    if shell == ShellFamily::Windows {
        return ensure_windows_user_path(&home_dir.join(".local").join("bin"));
    }
    let profile_block = format!(
        "{PROFILE_BLOCK_START}\ncase \":$PATH:\" in\n  *\":$HOME/.local/bin:\"*) ;;\n  *) export PATH=\"$HOME/.local/bin:$PATH\" ;;\nesac\n{PROFILE_BLOCK_END}\n"
    );
    let fish_block = format!(
        "{PROFILE_BLOCK_START}\nif not contains -- \"$HOME/.local/bin\" $PATH\n    set -gx PATH \"$HOME/.local/bin\" $PATH\nend\n{PROFILE_BLOCK_END}\n"
    );
    let profiles: Vec<(PathBuf, &str)> = match shell {
        ShellFamily::Windows => unreachable!("Windows PATH handled above"),
        ShellFamily::Zsh => vec![
            (home_dir.join(".zprofile"), &profile_block),
            (home_dir.join(".zshrc"), &profile_block),
        ],
        ShellFamily::Bash => vec![
            (home_dir.join(".bash_profile"), &profile_block),
            (home_dir.join(".bashrc"), &profile_block),
        ],
        ShellFamily::Fish => vec![(
            home_dir.join(".config").join("fish").join("config.fish"),
            &fish_block,
        )],
        ShellFamily::Posix => vec![(home_dir.join(".profile"), &profile_block)],
    };
    for (profile, block) in profiles {
        append_managed_profile_block(&profile, block)?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn ensure_windows_user_path(_bin_dir: &Path) -> Result<(), CliExposureError> {
    Ok(())
}

#[cfg(windows)]
fn ensure_windows_user_path(bin_dir: &Path) -> Result<(), CliExposureError> {
    use std::ffi::OsString;

    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, REG_EXPAND_SZ},
        types::{FromRegValue, ToRegValue},
    };

    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    let (environment, _) = current_user.create_subkey("Environment")?;
    let existing_raw = environment.get_raw_value("Path").ok();
    let existing = existing_raw
        .as_ref()
        .and_then(|value| OsString::from_reg_value(value).ok())
        .unwrap_or_default();
    if std::env::split_paths(&existing).any(|entry| entry == bin_dir) {
        return Ok(());
    }
    let mut entries = vec![bin_dir.to_path_buf()];
    entries.extend(std::env::split_paths(&existing));
    let joined = std::env::join_paths(entries).map_err(|error| {
        CliExposureError::UnsafeCommandName(format!("invalid Windows user PATH: {error}"))
    })?;
    let mut joined_raw = joined.to_reg_value();
    if existing_raw.is_some_and(|value| value.vtype == REG_EXPAND_SZ) {
        joined_raw.vtype = REG_EXPAND_SZ;
    }
    environment.set_raw_value("Path", &joined_raw)?;
    broadcast_windows_environment_change();
    Ok(())
}

#[cfg(windows)]
fn broadcast_windows_environment_change() {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };

    let environment: Vec<u16> = OsStr::new("Environment")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut result = 0;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            environment.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5_000,
            &mut result,
        );
    }
}

fn append_managed_profile_block(path: &Path, block: &str) -> Result<(), CliExposureError> {
    // The profile is user-owned free-form text: it may contain bytes that are
    // not valid UTF-8 (legacy encodings, binary artifacts). Work on raw bytes
    // so a non-UTF-8 profile can never block the install; we only ever append
    // the ASCII block and never rewrite the existing content.
    let marker = PROFILE_BLOCK_START.as_bytes();
    let existing = match fs::read(path) {
        Ok(existing) => existing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    if existing
        .split(|byte| *byte == b'\n')
        .any(|line| line.trim_ascii() == marker)
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    if !existing.is_empty() && !existing.ends_with(b"\n") {
        file.write_all(b"\n")?;
    }
    file.write_all(block.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
#[path = "cli_exposure_tests.rs"]
mod tests;
