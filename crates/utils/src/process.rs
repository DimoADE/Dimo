#[cfg(windows)]
use std::os::windows::process::CommandExt as _;
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use command_group::{AsyncCommandGroup, AsyncGroupChild};
#[cfg(unix)]
use nix::{
    sys::signal::{Signal, killpg},
    unistd::{Pid, getpgid},
};
#[cfg(unix)]
use tokio::time::Duration;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;
#[cfg(windows)]
pub const CREATE_SUSPENDED: u32 = 0x0000_0004;
#[cfg(windows)]
pub const DETACHED_PROCESS: u32 = 0x0000_0008;
#[cfg(windows)]
pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
#[cfg(windows)]
pub const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Configure a `std::process::Command` for a user-launched external application
/// (editor, browser, file manager) so it starts explicitly detached and outside
/// any Dimo Job Object. Exiting Dimo will never terminate processes launched
/// with this helper.
#[cfg(windows)]
pub fn configure_std_command_detached_external(
    command: &mut std::process::Command,
) -> &mut std::process::Command {
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
}

#[cfg(not(windows))]
pub fn configure_std_command_detached_external(
    command: &mut std::process::Command,
) -> &mut std::process::Command {
    command
}

/// Configure a `tokio::process::Command` for a user-launched external application
/// so it starts explicitly detached and outside any Dimo Job Object.
#[cfg(windows)]
pub fn configure_tokio_command_detached_external(
    command: &mut tokio::process::Command,
) -> &mut tokio::process::Command {
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
}

#[cfg(not(windows))]
pub fn configure_tokio_command_detached_external(
    command: &mut tokio::process::Command,
) -> &mut tokio::process::Command {
    command
}

/// Spawn a detached external user process (editor/browser) explicitly OUTSIDE
/// Dimo's guardian and per-tree Job Objects.
///
/// On Windows, uses `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`.
/// If Dimo itself runs inside an external non-breakaway Job (e.g. a CI harness) and
/// `CreateProcess` returns `ERROR_ACCESS_DENIED`, retries with
/// `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` while still never assigning the
/// child to any Dimo Job Object.
pub fn spawn_detached_external_std(
    command: &mut std::process::Command,
) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        configure_std_command_detached_external(command);
        match command.spawn() {
            Ok(child) => Ok(child),
            Err(err) if err.raw_os_error() == Some(5) => {
                command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
                command.spawn()
            }
            Err(err) => Err(err),
        }
    }
    #[cfg(not(windows))]
    {
        command.spawn()
    }
}

/// Async equivalent of [`spawn_detached_external_std`].
pub fn spawn_detached_external_tokio(
    command: &mut tokio::process::Command,
) -> std::io::Result<tokio::process::Child> {
    #[cfg(windows)]
    {
        configure_tokio_command_detached_external(command);
        match command.spawn() {
            Ok(child) => Ok(child),
            Err(err) if err.raw_os_error() == Some(5) => {
                command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
                command.spawn()
            }
            Err(err) => Err(err),
        }
    }
    #[cfg(not(windows))]
    {
        command.spawn()
    }
}

#[cfg(windows)]
pub fn configure_std_command_no_window(
    command: &mut std::process::Command,
) -> &mut std::process::Command {
    command.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(not(windows))]
pub fn configure_std_command_no_window(
    command: &mut std::process::Command,
) -> &mut std::process::Command {
    command
}

#[cfg(windows)]
pub fn configure_tokio_command_no_window(
    command: &mut tokio::process::Command,
) -> &mut tokio::process::Command {
    command.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(not(windows))]
pub fn configure_tokio_command_no_window(
    command: &mut tokio::process::Command,
) -> &mut tokio::process::Command {
    command
}

/// Host authentication secrets that must never leak to spawned agents,
/// terminals, plugins, or preview child processes.
pub const HOST_SECRET_ENV_KEYS: [&str; 2] = ["DIMO_DESKTOP_TOKEN", "DIMO_SERVER_TOKEN"];

pub fn scrub_host_secret_env_tokio(
    command: &mut tokio::process::Command,
) -> &mut tokio::process::Command {
    for key in HOST_SECRET_ENV_KEYS {
        command.env_remove(key);
    }
    command
}

/// npm global shims on Windows are `.cmd` / `.bat`. Node's `spawn` without
/// `shell: true` rejects those extensions (EINVAL after CVE-2024-27980).
pub fn is_windows_batch_script(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "cmd" | "bat"))
}

/// Prefer a same-stem `.exe` next to a Windows batch shim. Dimo can still
/// launch `.cmd` via `cmd.exe`; ACP adapters spawned by Node cannot.
pub fn prefer_direct_spawn_executable(path: impl AsRef<Path>) -> PathBuf {
    let path = crate::path::normalize_windows_extended_path_prefix(path);
    if !is_windows_batch_script(&path) {
        return path;
    }
    let exe = path.with_extension("exe");
    if exe.is_file() && !is_windows_app_execution_alias(&exe) {
        exe
    } else {
        path
    }
}

/// Windows App Execution Aliases live under `Microsoft\WindowsApps` as 0-byte
/// stubs. `which` treats any file with an extension as executable, so these
/// win PATH lookup and then `--version` fails.
pub fn is_windows_app_execution_alias(path: &Path) -> bool {
    let mut saw_microsoft = false;
    for component in path.components() {
        let name = component.as_os_str();
        if saw_microsoft && name.eq_ignore_ascii_case("WindowsApps") {
            return true;
        }
        saw_microsoft = name.eq_ignore_ascii_case("Microsoft");
    }
    false
}

fn windows_extension_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

/// `CreateProcess` can run PE binaries; Dimo wraps `.cmd` / `.bat` with
/// `cmd.exe`. PowerShell scripts, extensionless npm shims, and WindowsApps
/// aliases are not launchable this way.
pub fn is_windows_spawnable_command(path: &Path) -> bool {
    if is_windows_app_execution_alias(path) {
        return false;
    }
    match windows_extension_lower(path).as_deref() {
        Some("exe" | "com") => path
            .metadata()
            .map(|meta| meta.is_file() && meta.len() > 0)
            .unwrap_or(false),
        Some("cmd" | "bat") => path.is_file(),
        None if !cfg!(windows) => path.is_file(),
        _ => false,
    }
}

fn sibling_windows_spawnable_command(path: &Path) -> Option<PathBuf> {
    let dir = path.parent()?;
    let stem = path.file_stem()?.to_str()?;
    for ext in ["exe", "cmd", "bat"] {
        let candidate = dir.join(format!("{stem}.{ext}"));
        if is_windows_spawnable_command(&candidate) {
            return Some(prefer_direct_spawn_executable(candidate));
        }
    }
    None
}

/// Skip WindowsApps aliases and PowerShell shims; prefer a sibling `.exe` /
/// `.cmd` / `.bat` that `CreateProcess` or `cmd.exe` can actually run.
pub fn prefer_windows_spawnable_executable(path: impl AsRef<Path>) -> Option<PathBuf> {
    let path = crate::path::normalize_windows_extended_path_prefix(path);
    if is_windows_app_execution_alias(&path) {
        return None;
    }
    let preferred = prefer_direct_spawn_executable(&path);
    if is_windows_spawnable_command(&preferred) {
        return Some(preferred);
    }
    sibling_windows_spawnable_command(&path)
}

/// First PATH hit that is actually spawnable. Walks every `which` candidate so
/// a WindowsApps stub or `.ps1` shim cannot hide a later `.cmd` / `.exe`.
pub fn first_spawnable_command(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    let mut seen = Vec::<PathBuf>::new();
    for candidate in candidates {
        let Some(spawnable) = prefer_windows_spawnable_executable(&candidate) else {
            continue;
        };
        if !seen.iter().any(|existing| existing == &spawnable) {
            seen.push(spawnable);
        }
    }
    seen.into_iter().next()
}

pub fn spawnable_commands(candidates: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for candidate in candidates {
        let Some(spawnable) = prefer_windows_spawnable_executable(&candidate) else {
            continue;
        };
        if !found.iter().any(|existing| existing == &spawnable) {
            found.push(spawnable);
        }
    }
    found
}

/// Path an ACP adapter can pass to Node `child_process.spawn` without shell.
/// Batch shims are omitted so the adapter can fall back to its bundled native
/// binary instead of crashing with EINVAL / EPIPE.
pub fn node_spawnable_runtime_path(path: impl AsRef<Path>) -> Option<PathBuf> {
    let preferred = prefer_direct_spawn_executable(path);
    (!is_windows_batch_script(&preferred)).then_some(preferred)
}

/// Resolve a bare program name (e.g. `npx`, `codex-acp`) to a concrete file on
/// Windows using PATH + PATHEXT, the way a shell would. Rust's `Command` calls
/// `CreateProcess`, which does NOT apply PATHEXT — so a bare `npx` (whose real
/// file is `npx.cmd`) fails to spawn. npm-installed CLIs ship as `.cmd` shims,
/// so without this every npx/binary agent silently fails to launch on Windows.
///
/// Returns `None` for names that already carry a path separator or an extension
/// (let `CreateProcess` handle those), or when nothing matches on PATH.
#[cfg(windows)]
fn resolve_windows_program(program: &Path) -> Option<PathBuf> {
    if program.components().count() != 1 {
        return None;
    }
    if let Some(spawnable) = prefer_windows_spawnable_executable(program)
        && spawnable != program
    {
        return Some(spawnable);
    }
    if program.extension().is_some() {
        return prefer_windows_spawnable_executable(program);
    }
    let name = program.as_os_str().to_string_lossy().to_string();
    let paths = std::env::var_os("PATH")?;
    // PATHEXT often lists `.PS1` before or after `.CMD`. Prefer forms
    // CreateProcess / cmd.exe can actually run.
    const PREFERRED_EXTS: &[&str] = &[".EXE", ".CMD", ".BAT", ".COM"];
    for dir in std::env::split_paths(&paths) {
        if is_windows_app_execution_alias(&dir) {
            continue;
        }
        for ext in PREFERRED_EXTS {
            let candidate = dir.join(format!("{name}{ext}"));
            if let Some(spawnable) = prefer_windows_spawnable_executable(&candidate) {
                return Some(spawnable);
            }
        }
    }
    None
}

/// Build a tokio command that stays hidden on Windows, including `.cmd`/`.bat`
/// wrappers such as npm-installed CLIs.
///
/// Defaults `stdin` to `Stdio::null()` so background subprocesses never inherit
/// the daemon's stdin handle (which can deadlock on Windows when stdin is a
/// synchronous pipe). Callers that need piped stdin can override `.stdin(...)`.
pub fn new_hidden_tokio_command(
    program: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> tokio::process::Command {
    let program = program.as_ref();

    let mut command = {
        #[cfg(windows)]
        {
            // `std::fs::canonicalize` returns verbatim (`\\?\`) paths on Windows.
            // `CreateProcess` accepts those paths, but cmd.exe does not reliably
            // resolve them when invoking npm's .cmd/.bat shims.
            let simplified = prefer_direct_spawn_executable(dunce::simplified(program));
            let program = prefer_windows_spawnable_executable(&simplified).unwrap_or(simplified);
            if is_windows_batch_script(&program) {
                let mut command = tokio::process::Command::new("cmd.exe");
                configure_tokio_command_no_window(&mut command);
                command
                    .arg("/d")
                    .arg("/c")
                    .arg("call")
                    .arg(&program)
                    .args(args);
                command
            } else if let Some(resolved) = resolve_windows_program(&program) {
                let resolved = prefer_direct_spawn_executable(resolved);
                if is_windows_batch_script(&resolved) {
                    let mut command = tokio::process::Command::new("cmd.exe");
                    configure_tokio_command_no_window(&mut command);
                    command
                        .arg("/d")
                        .arg("/c")
                        .arg("call")
                        .arg(&resolved)
                        .args(args);
                    command
                } else {
                    let mut command = tokio::process::Command::new(&resolved);
                    configure_tokio_command_no_window(&mut command);
                    command.args(args);
                    command
                }
            } else {
                let mut command = tokio::process::Command::new(&program);
                configure_tokio_command_no_window(&mut command);
                command.args(args);
                command
            }
        }

        #[cfg(not(windows))]
        {
            let mut command = tokio::process::Command::new(program);
            configure_tokio_command_no_window(&mut command);
            command.args(args);
            command
        }
    };

    command.stdin(std::process::Stdio::null());
    command
}

/// Build a std command that stays hidden on Windows, including `.cmd`/`.bat`
/// wrappers such as npm-installed CLIs.
///
/// Defaults `stdin` to `Stdio::null()` so background subprocesses never inherit
/// the daemon's stdin handle. Callers that need piped stdin can override `.stdin(...)`.
pub fn new_hidden_std_command(
    program: impl AsRef<Path>,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> std::process::Command {
    let program = program.as_ref();

    let mut command = {
        #[cfg(windows)]
        {
            let simplified = prefer_direct_spawn_executable(dunce::simplified(program));
            let program = prefer_windows_spawnable_executable(&simplified).unwrap_or(simplified);
            if is_windows_batch_script(&program) {
                let mut command = std::process::Command::new("cmd.exe");
                configure_std_command_no_window(&mut command);
                command
                    .arg("/d")
                    .arg("/c")
                    .arg("call")
                    .arg(&program)
                    .args(args);
                command
            } else if let Some(resolved) = resolve_windows_program(&program) {
                let resolved = prefer_direct_spawn_executable(resolved);
                if is_windows_batch_script(&resolved) {
                    let mut command = std::process::Command::new("cmd.exe");
                    configure_std_command_no_window(&mut command);
                    command
                        .arg("/d")
                        .arg("/c")
                        .arg("call")
                        .arg(&resolved)
                        .args(args);
                    command
                } else {
                    let mut command = std::process::Command::new(&resolved);
                    configure_std_command_no_window(&mut command);
                    command.args(args);
                    command
                }
            } else {
                let mut command = std::process::Command::new(&program);
                configure_std_command_no_window(&mut command);
                command.args(args);
                command
            }
        }

        #[cfg(not(windows))]
        {
            let mut command = std::process::Command::new(program);
            configure_std_command_no_window(&mut command);
            command.args(args);
            command
        }
    };

    command.stdin(std::process::Stdio::null());
    command
}

#[cfg(windows)]
struct GuardianJobHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
// SAFETY: A Win32 Job Object HANDLE is a process-wide kernel handle that can be shared across threads.
unsafe impl Send for GuardianJobHandle {}
#[cfg(windows)]
// SAFETY: AssignProcessToJobObject is thread-safe on a shared Job Object HANDLE.
unsafe impl Sync for GuardianJobHandle {}

#[cfg(windows)]
fn create_breakaway_free_win32_job() -> std::io::Result<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::JobObjects::{
            CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
    };

    // SAFETY: Creating an unnamed Win32 Job Object configured strictly with
    // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE (explicitly omitting JOB_OBJECT_LIMIT_BREAKAWAY_OK
    // so managed children and grandchildren cannot escape via CREATE_BREAKAWAY_FROM_JOB).
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            let _ = CloseHandle(job);
            return Err(err);
        }
        Ok(job)
    }
}

#[cfg(windows)]
fn guardian_job_object() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use std::sync::OnceLock;

    static GUARDIAN_JOB: OnceLock<Option<GuardianJobHandle>> = OnceLock::new();
    GUARDIAN_JOB
        .get_or_init(|| match create_breakaway_free_win32_job() {
            Ok(job) => Some(GuardianJobHandle(job)),
            Err(err) => {
                tracing::warn!(%err, "Failed to create breakaway-free Windows guardian Job Object");
                None
            }
        })
        .as_ref()
        .map(|h| h.0)
}

#[cfg(windows)]
const WIN32_ERROR_BAD_LENGTH: i32 = 24;

#[cfg(windows)]
fn retry_on_bad_length<T, F>(max_attempts: usize, mut op: F) -> std::io::Result<T>
where
    F: FnMut() -> std::io::Result<T>,
{
    let attempts = max_attempts.max(1);
    let mut last_err = None;
    for attempt in 0..attempts {
        match op() {
            Ok(value) => return Ok(value),
            Err(err) if err.raw_os_error() == Some(WIN32_ERROR_BAD_LENGTH) => {
                last_err = Some(err);
                if attempt + 1 < attempts {
                    std::thread::yield_now();
                }
            }
            Err(err) => return Err(err),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        std::io::Error::from_raw_os_error(WIN32_ERROR_BAD_LENGTH)
    }))
}

#[cfg(windows)]
fn take_thread_snapshot_with_retry() -> std::io::Result<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD},
    };

    const TOOLHELP_SNAPSHOT_MAX_ATTEMPTS: usize = 16;
    retry_on_bad_length(TOOLHELP_SNAPSHOT_MAX_ATTEMPTS, || {
        // SAFETY: Read-only Win32 ToolHelp thread snapshot; retries on ERROR_BAD_LENGTH (24)
        // per MSDN when OS thread count changes concurrently during capture.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(snapshot)
        }
    })
}

#[cfg(windows)]
fn resume_suspended_process_threads(pid: u32) -> std::io::Result<()> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            Diagnostics::ToolHelp::{THREADENTRY32, Thread32First, Thread32Next},
            Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
        },
    };

    let snapshot = take_thread_snapshot_with_retry()?;

    // SAFETY: Enumerating threads of a freshly spawned CREATE_SUSPENDED child process
    // owned by us, opening its suspended primary thread with THREAD_SUSPEND_RESUME,
    // and calling ResumeThread.
    unsafe {
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
        let mut resumed = 0usize;
        let mut last_err = None;
        if Thread32First(snapshot, &mut entry) != 0 {
            loop {
                if entry.th32OwnerProcessID == pid {
                    let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                    if !thread.is_null() {
                        let prev = ResumeThread(thread);
                        let _ = CloseHandle(thread);
                        if prev != u32::MAX {
                            resumed += 1;
                        } else {
                            last_err = Some(std::io::Error::last_os_error());
                        }
                    } else {
                        last_err = Some(std::io::Error::last_os_error());
                    }
                }
                if Thread32Next(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
        if resumed == 0 {
            return Err(last_err.unwrap_or_else(|| {
                std::io::Error::other(format!(
                    "failed to resume suspended primary thread for pid {pid}"
                ))
            }));
        }
        Ok(())
    }
}

#[cfg(windows)]
fn assign_suspended_handle_and_resume(
    proc_handle: windows_sys::Win32::Foundation::HANDLE,
    pid: u32,
) -> std::io::Result<ProcessTreeJob> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            JobObjects::{AssignProcessToJobObject, TerminateJobObject},
            Threading::TerminateProcess,
        },
    };

    let tree_job = create_breakaway_free_win32_job()?;

    // SAFETY: `proc_handle` is the valid kernel handle of our newly spawned
    // CREATE_SUSPENDED child. We assign it to both the host-wide guardian Job
    // Object and its per-tree Job Object BEFORE resuming a single instruction.
    // On any failure, the suspended process is immediately terminated before
    // returning an error so no orphan or un-jobbed process can ever run.
    unsafe {
        if let Some(guardian) = guardian_job_object()
            && AssignProcessToJobObject(guardian, proc_handle) == 0
        {
            let err = std::io::Error::last_os_error();
            let _ = TerminateProcess(proc_handle, 1);
            let _ = CloseHandle(tree_job);
            return Err(err);
        }
        if AssignProcessToJobObject(tree_job, proc_handle) == 0 {
            let err = std::io::Error::last_os_error();
            let _ = TerminateProcess(proc_handle, 1);
            let _ = CloseHandle(tree_job);
            return Err(err);
        }
        if let Err(err) = resume_suspended_process_threads(pid) {
            let _ = TerminateJobObject(tree_job, 1);
            let _ = TerminateProcess(proc_handle, 1);
            let _ = CloseHandle(tree_job);
            return Err(err);
        }
    }

    Ok(ProcessTreeJob {
        inner: std::sync::Arc::new(ProcessTreeJobInner {
            handle: std::sync::Mutex::new(Some(SendableJobHandle(tree_job))),
        }),
    })
}

/// Atomically spawn a managed `tokio::process::Command` inside a breakaway-free
/// Win32 Job Object (`CREATE_SUSPENDED` -> `AssignProcessToJobObject` -> `ResumeThread`),
/// eliminating the spawn-to-assign race window on Windows.
///
/// Apply ONLY to managed subprocesses (Agent engines, MCP servers, Plugin workers,
/// PTY shells). Never use for user-launched external editors/browsers — use
/// [`spawn_detached_external_tokio`] instead.
pub fn spawn_tokio_in_managed_job(
    command: &mut tokio::process::Command,
) -> std::io::Result<(tokio::process::Child, ProcessTreeJob)> {
    #[cfg(windows)]
    {
        command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        let mut child = command.spawn()?;
        let pid = child.id().ok_or_else(|| {
            let _ = child.start_kill();
            std::io::Error::other("spawned suspended child missing PID")
        })?;
        let proc_handle = child
            .raw_handle()
            .ok_or_else(|| {
                let _ = child.start_kill();
                std::io::Error::other("spawned suspended child missing raw handle")
            })?
            as windows_sys::Win32::Foundation::HANDLE;
        match assign_suspended_handle_and_resume(proc_handle, pid) {
            Ok(job) => Ok((child, job)),
            Err(err) => {
                let _ = child.start_kill();
                Err(err)
            }
        }
    }
    #[cfg(not(windows))]
    {
        #[cfg(unix)]
        command.process_group(0);
        let child = command.spawn()?;
        let job = match child.id() {
            Some(pid) => ProcessTreeJob::create_and_assign(pid),
            None => ProcessTreeJob::noop(),
        };
        Ok((child, job))
    }
}

/// Returns `true` if `pid` refers to a currently running OS process.
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, STILL_ACTIVE},
            System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };
        // SAFETY: Querying process exit code with limited read-only permission.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code);
            let _ = CloseHandle(handle);
            ok != 0 && code == STILL_ACTIVE as u32
        }
    }
    #[cfg(unix)]
    {
        let Ok(raw) = i32::try_from(pid) else {
            return false;
        };
        nix::sys::signal::kill(Pid::from_raw(raw), None).is_ok()
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = pid;
        false
    }
}

#[cfg(windows)]
pub fn assign_pid_to_guardian_job(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            JobObjects::AssignProcessToJobObject,
            Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
        },
    };

    let Some(job) = guardian_job_object() else {
        return false;
    };
    // SAFETY: Opening process handle for pid and assigning it to the guardian Job Object.
    unsafe {
        let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
        if process.is_null() {
            return false;
        }
        let assigned = AssignProcessToJobObject(job, process) != 0;
        let _ = CloseHandle(process);
        assigned
    }
}

/// Per-connection / per-terminal OS process-tree handle.
///
/// On Windows, wraps a dedicated breakaway-free Win32 Job Object configured strictly
/// with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (no `JOB_OBJECT_LIMIT_BREAKAWAY_OK`)
/// nested underneath the host-wide [`GUARDIAN_JOB`]. Calling [`Self::terminate`] (or
/// dropping the final clone) invokes `TerminateJobObject` + `CloseHandle` so the
/// kernel reaps the entire descendant tree atomically — even if an intermediate
/// shell (`cmd.exe`, `powershell.exe`, `bash.exe`) has already exited or attempted
/// `CREATE_BREAKAWAY_FROM_JOB`.
///
/// On Unix, tracks the isolated process group ID (`pgid`) created by
/// `command_group` and signals the entire process group via `killpg`.
#[derive(Clone, Debug)]
pub struct ProcessTreeJob {
    inner: std::sync::Arc<ProcessTreeJobInner>,
}

#[cfg(windows)]
struct SendableJobHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl std::fmt::Debug for SendableJobHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SendableJobHandle")
            .field(&(self.0 as usize))
            .finish()
    }
}

#[cfg(windows)]
// SAFETY: Win32 Job Object HANDLEs are kernel handles safe to transfer across threads.
unsafe impl Send for SendableJobHandle {}
#[cfg(windows)]
// SAFETY: Synchronized via Mutex in ProcessTreeJobInner; kernel operations are thread-safe.
unsafe impl Sync for SendableJobHandle {}

#[cfg(windows)]
#[derive(Debug)]
struct ProcessTreeJobInner {
    handle: std::sync::Mutex<Option<SendableJobHandle>>,
}

#[cfg(not(windows))]
#[derive(Debug)]
struct ProcessTreeJobInner {
    pgid: std::sync::Mutex<Option<i32>>,
}

impl ProcessTreeJob {
    /// Create an empty/detached no-op handle (used for tests or fallback).
    pub fn noop() -> Self {
        Self {
            inner: std::sync::Arc::new(ProcessTreeJobInner {
                #[cfg(windows)]
                handle: std::sync::Mutex::new(None),
                #[cfg(not(windows))]
                pgid: std::sync::Mutex::new(None),
            }),
        }
    }

    #[cfg(windows)]
    pub fn create_and_assign(pid: u32) -> Self {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::{
                JobObjects::AssignProcessToJobObject,
                Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
            },
        };

        let Ok(job) = create_breakaway_free_win32_job() else {
            tracing::warn!(
                pid,
                "Failed to create breakaway-free per-tree Win32 Job Object"
            );
            return Self::noop();
        };

        // SAFETY: Assigning `pid` into the newly created breakaway-free nested job.
        unsafe {
            let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                // Process may have exited immediately after spawn.
                let _ = CloseHandle(job);
                return Self::noop();
            }
            let assigned = AssignProcessToJobObject(job, process) != 0;
            let _ = CloseHandle(process);
            if !assigned {
                tracing::warn!(pid, "Failed to assign process to per-tree Win32 Job Object");
                let _ = CloseHandle(job);
                return Self::noop();
            }
            Self {
                inner: std::sync::Arc::new(ProcessTreeJobInner {
                    handle: std::sync::Mutex::new(Some(SendableJobHandle(job))),
                }),
            }
        }
    }

    #[cfg(not(windows))]
    pub fn create_and_assign(pid: u32) -> Self {
        #[cfg(unix)]
        {
            let self_pgid = nix::unistd::getpgrp();
            let resolved_pgid = getpgid(Some(Pid::from_raw(pid as i32)))
                .ok()
                .filter(|pgid| pgid.as_raw() > 1 && *pgid != self_pgid)
                .map(|pgid| pgid.as_raw());
            Self {
                inner: std::sync::Arc::new(ProcessTreeJobInner {
                    pgid: std::sync::Mutex::new(resolved_pgid),
                }),
            }
        }
        #[cfg(not(unix))]
        {
            let _ = pid;
            Self::noop()
        }
    }

    /// Whether this handle has already been closed/terminated or is a no-op.
    pub fn is_closed(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner
                .handle
                .lock()
                .map(|guard| guard.is_none())
                .unwrap_or(true)
        }
        #[cfg(not(windows))]
        {
            self.inner
                .pgid
                .lock()
                .map(|guard| guard.is_none())
                .unwrap_or(true)
        }
    }

    /// Send a graceful termination signal to the process group on Unix (`SIGTERM`),
    /// or atomically terminate the Job Object on Windows.
    pub fn signal_graceful(&self) {
        #[cfg(windows)]
        {
            let _ = self.terminate();
        }
        #[cfg(unix)]
        {
            if let Ok(guard) = self.inner.pgid.lock()
                && let Some(pgid) = *guard
            {
                let _ = killpg(Pid::from_raw(pgid), Signal::SIGTERM);
            }
        }
    }

    /// Atomically terminate the entire OS process tree (`TerminateJobObject` +
    /// `CloseHandle` on Windows; `SIGKILL` to the process group on Unix).
    /// Idempotent across multiple calls and clones.
    pub fn terminate(&self) -> bool {
        #[cfg(windows)]
        {
            use windows_sys::Win32::{
                Foundation::CloseHandle, System::JobObjects::TerminateJobObject,
            };
            let handle = self
                .inner
                .handle
                .lock()
                .ok()
                .and_then(|mut guard| guard.take());
            if let Some(SendableJobHandle(job)) = handle {
                // SAFETY: `job` was uniquely taken from the mutex; TerminateJobObject + CloseHandle
                // atomically kills all processes in the job and releases the kernel handle.
                unsafe {
                    let _ = TerminateJobObject(job, 1);
                    let _ = CloseHandle(job);
                }
                return true;
            }
            false
        }
        #[cfg(not(windows))]
        {
            let pgid = self
                .inner
                .pgid
                .lock()
                .ok()
                .and_then(|mut guard| guard.take());
            if let Some(pgid) = pgid {
                #[cfg(unix)]
                {
                    let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
                }
                #[cfg(not(unix))]
                {
                    let _ = pgid;
                }
                return true;
            }
            false
        }
    }

    /// Detach the handle after a confirmed clean exit without sending `SIGKILL`
    /// on Unix, while still closing the Windows Job Object handle (note: on
    /// Windows, closing a `KILL_ON_JOB_CLOSE` handle also reaps any leaked
    /// background grandchildren, which is desired for managed sessions/terminals).
    pub fn close(&self) {
        #[cfg(windows)]
        {
            let _ = self.terminate();
        }
        #[cfg(not(windows))]
        {
            if let Ok(mut guard) = self.inner.pgid.lock() {
                let _ = guard.take();
            }
        }
    }

    /// Detach the handle if no live processes remain in the tracked OS group.
    ///
    /// On Unix, probes the process group with signal `0` (`killpg(pgid, None)`)
    /// and clears the stored `pgid` when `ESRCH` confirms the group is empty,
    /// preventing future signals against a recycled PGID while keeping the
    /// handle armed when detached background grandchildren remain alive.
    ///
    /// On Windows, Win32 Job Object handles are kernel-owned and never suffer
    /// PID/PGID reuse, so this is a no-op; the handle stays open until explicit
    /// [`Self::terminate`] / [`Self::close`] / `Drop` so detached grandchildren
    /// are not killed prematurely before terminal release.
    pub fn close_if_empty(&self) {
        #[cfg(unix)]
        {
            if let Ok(mut guard) = self.inner.pgid.lock()
                && let Some(pgid) = *guard
                && matches!(
                    killpg(Pid::from_raw(pgid), None),
                    Err(nix::errno::Errno::ESRCH)
                )
            {
                let _ = guard.take();
            }
        }
    }
}

impl Drop for ProcessTreeJobInner {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::{
                Foundation::CloseHandle, System::JobObjects::TerminateJobObject,
            };
            if let Ok(mut guard) = self.handle.lock()
                && let Some(SendableJobHandle(job)) = guard.take()
            {
                // SAFETY: Final owner dropping an unclosed job handle; terminate and close.
                unsafe {
                    let _ = TerminateJobObject(job, 1);
                    let _ = CloseHandle(job);
                }
            }
        }
        #[cfg(unix)]
        {
            if let Ok(mut guard) = self.pgid.lock()
                && let Some(pgid) = guard.take()
            {
                let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
            }
        }
    }
}

/// Spawn a tokio Command as a process group with CREATE_NO_WINDOW on Windows.
///
/// `command_group`'s `group_spawn()` overwrites any `creation_flags` previously
/// set on the Command (it calls `command.creation_flags(builder_flags | CREATE_SUSPENDED)`).
/// This helper uses the `CommandGroupBuilder` API to pass CREATE_NO_WINDOW correctly,
/// and on Windows binds the child to a host-wide `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
/// Job Object so the OS kernel terminates the entire child process tree when the host exits.
pub fn group_spawn_no_window(
    command: &mut tokio::process::Command,
) -> std::io::Result<AsyncGroupChild> {
    let mut builder = command.group();
    #[cfg(windows)]
    builder.creation_flags(CREATE_NO_WINDOW);
    let child = builder.spawn()?;
    #[cfg(windows)]
    if let Some(pid) = child.id() {
        let _ = assign_pid_to_guardian_job(pid);
    }
    Ok(child)
}

/// Spawn a tokio Command with [`group_spawn_no_window`] AND attach a dedicated
/// [`ProcessTreeJob`] so callers can atomically terminate the entire process tree
/// on turn cancellation, disconnect, or terminal release without relying on
/// user-mode PID tree walks (`kill_tree` / `taskkill /T`).
pub fn group_spawn_no_window_with_job(
    command: &mut tokio::process::Command,
) -> std::io::Result<(AsyncGroupChild, ProcessTreeJob)> {
    let child = group_spawn_no_window(command)?;
    let job = match child.id() {
        Some(pid) => ProcessTreeJob::create_and_assign(pid),
        None => ProcessTreeJob::noop(),
    };
    Ok((child, job))
}

struct TerminateJobOnDrop(Option<ProcessTreeJob>);

impl Drop for TerminateJobOnDrop {
    fn drop(&mut self) {
        if let Some(job) = self.0.take() {
            let _ = job.terminate();
        }
    }
}

/// Spawn a command in a hidden process group / Win32 Job Object and wait up to
/// `timeout` for its exit status and piped stdout/stderr.
///
/// On timeout or cancellation, the entire OS process tree (including any
/// detached grandchildren spawned via `.cmd` wrappers) is atomically
/// terminated before returning.
pub async fn run_command_output_with_timeout(
    command: &mut tokio::process::Command,
    timeout: std::time::Duration,
) -> std::io::Result<std::process::Output> {
    use tokio::io::AsyncReadExt as _;

    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let (mut child, job) = group_spawn_no_window_with_job(command)?;
    let mut stdout_pipe = child
        .inner()
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("child stdout pipe unavailable"))?;
    let mut stderr_pipe = child
        .inner()
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("child stderr pipe unavailable"))?;
    let mut job_guard = TerminateJobOnDrop(Some(job));

    let outcome = tokio::time::timeout(timeout, async {
        let read_out = async {
            let mut buf = Vec::new();
            stdout_pipe.read_to_end(&mut buf).await?;
            Ok::<Vec<u8>, std::io::Error>(buf)
        };
        let read_err = async {
            let mut buf = Vec::new();
            stderr_pipe.read_to_end(&mut buf).await?;
            Ok::<Vec<u8>, std::io::Error>(buf)
        };
        tokio::try_join!(child.wait(), read_out, read_err)
    })
    .await;

    match outcome {
        Ok(Ok((status, stdout, stderr))) => {
            if let Some(job) = job_guard.0.take() {
                job.close();
            }
            Ok(std::process::Output {
                status,
                stdout,
                stderr,
            })
        }
        Ok(Err(err)) => {
            let _ = child.start_kill();
            drop(job_guard);
            Err(err)
        }
        Err(_) => {
            let _ = child.start_kill();
            drop(job_guard);
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "command timed out",
            ))
        }
    }
}

/// Put a `std::process::Command` in its own process group so a later
/// [`terminate_std_child_group`] cannot signal the Dimo process group.
pub fn isolate_std_process_group(command: &mut std::process::Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    #[cfg(not(unix))]
    {
        let _ = command;
    }
}

/// SIGTERM the child's process group, then SIGKILL if it is still alive.
///
/// Git helpers (pager, fsmonitor, credential helper) share the group. Killing
/// only the leader with SIGKILL leaves those helpers holding `index.lock` /
/// `config.lock`, and every later git command waits until Dimo's timeout.
pub fn terminate_std_child_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let pid = Pid::from_raw(child.id() as i32);
        let self_pgid = nix::unistd::getpgrp();
        if let Ok(pgid) = getpgid(Some(pid))
            && pgid.as_raw() > 1
            && pgid != self_pgid
        {
            let _ = killpg(pgid, Signal::SIGTERM);
            std::thread::sleep(std::time::Duration::from_millis(200));
            if child.try_wait().ok().flatten().is_some() {
                return;
            }
            let _ = killpg(pgid, Signal::SIGKILL);
        }
    }
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("taskkill");
        cmd.args(["/F", "/T", "/PID", &child.id().to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        configure_std_command_no_window(&mut cmd);
        let _ = cmd.status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub async fn kill_process_group(child: &mut AsyncGroupChild) -> std::io::Result<()> {
    // hit the whole process group, not just the leader
    #[cfg(unix)]
    {
        if let Some(pid) = child.inner().id() {
            let pgid = getpgid(Some(Pid::from_raw(pid as i32)))
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            let self_pgid = nix::unistd::getpgrp();

            if pgid.as_raw() > 1 && pgid != self_pgid {
                for sig in [Signal::SIGINT, Signal::SIGTERM, Signal::SIGKILL] {
                    tracing::info!("Sending {:?} to process group {}", sig, pgid);
                    if let Err(e) = killpg(pgid, sig) {
                        tracing::warn!(
                            "Failed to send signal {:?} to process group {}: {}",
                            sig,
                            pgid,
                            e
                        );
                    }
                    tracing::info!("Waiting 2s for process group {} to exit", pgid);
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    if child.inner().try_wait()?.is_some() {
                        tracing::info!("Process group {} exited after {:?}", pgid, sig);
                        break;
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    if let Some(pid) = child.id() {
        let mut cmd = tokio::process::Command::new("taskkill");
        cmd.args(["/F", "/T", "/PID", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        configure_tokio_command_no_window(&mut cmd);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), cmd.status()).await;
    }

    let _ = child.kill().await;
    let _ = child.wait().await;
    Ok(())
}

#[cfg(windows)]
fn windows_multibyte_to_utf8(code_page: u32, flags: u32, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            CodePage: u32,
            dwFlags: u32,
            lpMultiByteStr: *const u8,
            cbMultiByte: i32,
            lpWideCharStr: *mut u16,
            cchWideChar: i32,
        ) -> i32;
    }
    let Ok(input_len) = i32::try_from(bytes.len()) else {
        return None;
    };
    // SAFETY: Calling Win32 MultiByteToWideChar with valid slice pointer and length to query buffer size.
    let wide_len = unsafe {
        MultiByteToWideChar(
            code_page,
            flags,
            bytes.as_ptr(),
            input_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if wide_len <= 0 {
        return None;
    }
    let mut wide = vec![0u16; wide_len as usize];
    // SAFETY: `wide` is allocated with `wide_len` u16 elements as returned by MultiByteToWideChar.
    let written = unsafe {
        MultiByteToWideChar(
            code_page,
            flags,
            bytes.as_ptr(),
            input_len,
            wide.as_mut_ptr(),
            wide_len,
        )
    };
    if written <= 0 {
        return None;
    }
    wide.truncate(written as usize);
    String::from_utf16(&wide).ok()
}

/// Decode subprocess stdout/stderr bytes, preferring valid UTF-8 and falling
/// back on Windows to the active ANSI/OEM code page or CP936 (GBK) so localized
/// `cmd.exe` diagnostics do not turn into replacement characters (`\u{FFFD}`).
pub fn decode_process_output(bytes: &[u8]) -> String {
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }

    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetACP() -> u32;
            fn GetOEMCP() -> u32;
        }
        const MB_ERR_INVALID_CHARS: u32 = 0x0000_0008;
        const CP_UTF8: u32 = 65001;
        const CP_LATIN1: u32 = 1252;
        const CP_GBK: u32 = 936;

        // SAFETY: GetACP and GetOEMCP take no arguments and are thread-safe Win32 queries.
        let acp = unsafe { GetACP() };
        let oemcp = unsafe { GetOEMCP() };

        let mut candidates = Vec::with_capacity(5);
        for cp in [acp, oemcp] {
            if cp != 0
                && cp != CP_UTF8
                && cp != CP_LATIN1
                && !candidates.contains(&(cp, MB_ERR_INVALID_CHARS))
            {
                candidates.push((cp, MB_ERR_INVALID_CHARS));
            }
        }
        if !candidates.contains(&(CP_GBK, MB_ERR_INVALID_CHARS)) {
            candidates.push((CP_GBK, MB_ERR_INVALID_CHARS));
        }
        candidates.push((0, MB_ERR_INVALID_CHARS));
        candidates.push((0, 0));

        for (code_page, flags) in candidates {
            if let Some(decoded) = windows_multibyte_to_utf8(code_page, flags, bytes)
                && !decoded.contains('\u{FFFD}')
            {
                return decoded;
            }
        }
    }

    String::from_utf8_lossy(bytes).into_owned()
}

pub fn command_output_detail(output: &std::process::Output) -> Option<String> {
    let stderr = decode_process_output(&output.stderr).trim().to_string();
    if !stderr.is_empty() {
        return Some(stderr);
    }

    let stdout = decode_process_output(&output.stdout).trim().to_string();
    (!stdout.is_empty()).then_some(stdout)
}

#[cfg(test)]
mod command_output_detail_tests {
    use std::process::{ExitStatus, Output};

    use super::command_output_detail;
    #[cfg(windows)]
    use super::decode_process_output;

    #[cfg(unix)]
    fn failure_status() -> ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        ExitStatus::from_raw(1)
    }

    #[cfg(windows)]
    fn failure_status() -> ExitStatus {
        use std::os::windows::process::ExitStatusExt;
        ExitStatus::from_raw(1)
    }

    fn output(stdout: &[u8], stderr: &[u8]) -> Output {
        Output {
            status: failure_status(),
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
        }
    }

    #[test]
    fn command_output_detail_prefers_stderr() {
        let output = output(b"stdout detail\n", b" stderr detail \n");

        assert_eq!(command_output_detail(&output), Some("stderr detail".into()));
    }

    #[test]
    fn command_output_detail_uses_stdout_when_stderr_is_empty() {
        let output = output(b" stdout detail \n", b"  \n");

        assert_eq!(command_output_detail(&output), Some("stdout detail".into()));
    }

    #[test]
    fn command_output_detail_returns_none_when_output_is_empty() {
        let output = output(b"  \n", b"\t\n");

        assert_eq!(command_output_detail(&output), None);
    }

    #[cfg(windows)]
    #[test]
    fn decode_process_output_decodes_gbk_cmd_error_on_windows() {
        // "'D:\Program' 不是内部或外部命令，也不是可运行的程序\r\n" encoded in CP936 (GBK)
        let gbk_bytes = b"'D:\\Program' \xb2\xbb\xca\xc7\xc4\xda\xb2\xbf\xbb\xf2\xcd\xe2\xb2\xbf\xc3\xfc\xc1\xee\xa3\xac\xd2\xb2\xb2\xbb\xca\xc7\xbf\xc9\xd4\xcb\xd0\xd0\xb5\xc4\xb3\xcc\xd0\xf2\r\n";
        let decoded = decode_process_output(gbk_bytes);
        assert_eq!(
            decoded.trim(),
            "'D:\\Program' 不是内部或外部命令，也不是可运行的程序"
        );

        let out = output(b"", gbk_bytes);
        assert_eq!(
            command_output_detail(&out).as_deref(),
            Some("'D:\\Program' 不是内部或外部命令，也不是可运行的程序")
        );
    }
}

#[cfg(test)]
mod spawnable_runtime_path_tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use super::{
        first_spawnable_command, is_windows_app_execution_alias, is_windows_batch_script,
        is_windows_spawnable_command, node_spawnable_runtime_path, prefer_direct_spawn_executable,
        prefer_windows_spawnable_executable, spawnable_commands,
    };

    fn write_empty(path: &Path) {
        fs::write(path, b"").expect("write test file");
    }

    #[test]
    fn batch_extensions_are_detected_on_every_host() {
        assert!(is_windows_batch_script(Path::new("codex.cmd")));
        assert!(is_windows_batch_script(Path::new("claude.CMD")));
        assert!(is_windows_batch_script(Path::new("tool.bat")));
        assert!(!is_windows_batch_script(Path::new("codex.exe")));
        assert!(!is_windows_batch_script(Path::new("codex")));
    }

    #[test]
    fn prefers_a_sibling_exe_over_a_cmd_shim() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = dir.path().join("claude.cmd");
        let exe = dir.path().join("claude.exe");
        write_empty(&cmd);
        write_empty(&exe);

        assert_eq!(prefer_direct_spawn_executable(&cmd), exe);
        assert_eq!(
            node_spawnable_runtime_path(&cmd).as_deref(),
            Some(exe.as_path())
        );
    }

    #[test]
    fn keeps_cmd_when_no_sibling_exe_exists() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = dir.path().join("codex.cmd");
        write_empty(&cmd);

        assert_eq!(prefer_direct_spawn_executable(&cmd), cmd);
        assert_eq!(node_spawnable_runtime_path(&cmd), None);
    }

    #[test]
    fn native_executables_stay_spawnable() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("codex.exe");
        write_empty(&exe);

        assert_eq!(prefer_direct_spawn_executable(&exe), exe);
        assert_eq!(
            node_spawnable_runtime_path(&exe).as_deref(),
            Some(exe.as_path())
        );
    }

    #[test]
    fn skips_windowsapps_aliases_and_prefers_a_later_cmd() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("Microsoft").join("WindowsApps");
        let npm = dir.path().join("npm");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(&npm).unwrap();
        let alias = apps.join("claude.exe");
        let cmd = npm.join("claude.cmd");
        write_empty(&alias);
        fs::write(&cmd, b"@echo off\r\n").unwrap();

        assert!(is_windows_app_execution_alias(&alias));
        assert!(!is_windows_spawnable_command(&alias));
        assert_eq!(prefer_windows_spawnable_executable(&alias), None);
        assert_eq!(
            prefer_windows_spawnable_executable(&cmd).as_deref(),
            Some(cmd.as_path())
        );
        assert_eq!(
            first_spawnable_command([alias, cmd.clone()]).as_deref(),
            Some(cmd.as_path())
        );
    }

    #[test]
    fn prefers_a_sibling_cmd_over_a_powershell_shim() {
        let dir = tempfile::tempdir().unwrap();
        let ps1 = dir.path().join("codex.ps1");
        let cmd = dir.path().join("codex.cmd");
        fs::write(&ps1, b"").unwrap();
        fs::write(&cmd, b"@echo off\r\n").unwrap();

        assert!(!is_windows_spawnable_command(&ps1));
        assert_eq!(
            prefer_windows_spawnable_executable(&ps1).as_deref(),
            Some(cmd.as_path())
        );
        assert_eq!(spawnable_commands([ps1]).as_slice(), [cmd]);
    }

    #[test]
    fn strips_verbatim_prefixes_before_returning_a_path() {
        let normalized = prefer_direct_spawn_executable(PathBuf::from(
            r"\\?\C:\Users\developer\AppData\Roaming\npm\codex.exe",
        ));
        assert_eq!(
            normalized,
            PathBuf::from(r"C:\Users\developer\AppData\Roaming\npm\codex.exe")
        );
        assert_eq!(
            node_spawnable_runtime_path(PathBuf::from(
                r"\\?\C:\Users\developer\AppData\Roaming\npm\codex.exe"
            )),
            Some(PathBuf::from(
                r"C:\Users\developer\AppData\Roaming\npm\codex.exe"
            ))
        );
    }
}

#[cfg(test)]
mod command_construction_tests {
    use std::ffi::OsString;

    use super::{new_hidden_std_command, new_hidden_tokio_command};

    fn os_args(args: impl Iterator<Item = OsString>) -> Vec<OsString> {
        args.collect()
    }

    #[test]
    fn std_hidden_command_preserves_program_and_args() {
        let command = new_hidden_std_command("tool", ["--flag", "value with spaces"]);

        assert_eq!(command.get_program(), "tool");
        assert_eq!(
            os_args(command.get_args().map(OsString::from)),
            vec![
                OsString::from("--flag"),
                OsString::from("value with spaces")
            ]
        );
    }

    #[test]
    fn tokio_hidden_command_preserves_program_and_args() {
        let command = new_hidden_tokio_command("tool", ["--flag", "value with spaces"]);
        let std_command = command.as_std();

        assert_eq!(std_command.get_program(), "tool");
        assert_eq!(
            os_args(std_command.get_args().map(OsString::from)),
            vec![
                OsString::from("--flag"),
                OsString::from("value with spaces")
            ]
        );
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::{
        fs,
        process::Stdio,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{new_hidden_std_command, new_hidden_tokio_command};

    #[tokio::test]
    async fn tokio_regular_executable_runs_with_args() {
        let mut command = new_hidden_tokio_command("cmd.exe", ["/d", "/c", "echo ok"]);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());

        let output = command.output().await.expect("run regular executable");

        assert!(
            output.status.success(),
            "expected success, got status {:?}, stderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
    }

    #[test]
    fn std_regular_executable_runs_with_args() {
        let output = new_hidden_std_command("cmd.exe", ["/d", "/c", "echo ok"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("run regular executable");

        assert!(
            output.status.success(),
            "expected success, got status {:?}, stderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
    }

    #[tokio::test]
    async fn batch_script_with_spaces_runs_successfully() {
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before unix epoch")
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!(
            "dimo-process-{unique_suffix}-{}",
            std::process::id()
        ));
        fs::create_dir_all(&temp_dir).expect("create temp test dir");

        let script_path = temp_dir.join("hello world.cmd");
        fs::write(&script_path, "@echo off\r\necho ok %1\r\n").expect("write batch script");

        let mut command = new_hidden_tokio_command(&script_path, ["arg"]);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());

        let output = command.output().await.expect("run batch script");

        let _ = fs::remove_file(&script_path);
        let _ = fs::remove_dir(&temp_dir);

        assert!(
            output.status.success(),
            "expected success, got status {:?}, stderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok arg");
    }

    #[test]
    fn std_batch_script_with_spaces_runs_successfully() {
        let unique_suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before unix epoch")
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!(
            "dimo-process-std-{unique_suffix}-{}",
            std::process::id()
        ));
        fs::create_dir_all(&temp_dir).expect("create temp test dir");

        let script_path = temp_dir.join("hello world.cmd");
        fs::write(&script_path, "@echo off\r\necho ok %1\r\n").expect("write batch script");

        let output = new_hidden_std_command(&script_path, ["arg"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("run batch script");

        let _ = fs::remove_file(&script_path);
        let _ = fs::remove_dir(&temp_dir);

        assert!(
            output.status.success(),
            "expected success, got status {:?}, stderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok arg");
    }

    #[tokio::test]
    async fn batch_script_with_spaces_and_spaced_args_runs_successfully() {
        let dir = tempfile::tempdir().expect("create temp test dir");
        let spaced_dir = dir.path().join("Program Files").join("nodejs");
        fs::create_dir_all(&spaced_dir).expect("create spaced dir");

        let script_path = spaced_dir.join("npm.cmd");
        fs::write(&script_path, "@echo off\r\necho prefix=%~4 pkg=%~5\r\n")
            .expect("write batch script");

        let mut command = new_hidden_tokio_command(&script_path, std::iter::empty::<&str>());
        command.args([
            "install",
            "-g",
            "--prefix",
            r"D:\Program Files\nodejs\node_global",
            "@anthropic-ai/claude-code@2.1.325",
        ]);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());

        let output = command.output().await.expect("run batch script");

        assert!(
            output.status.success(),
            "expected success, got status {:?}, stderr: {}",
            output.status.code(),
            super::decode_process_output(&output.stderr)
        );
        assert_eq!(
            super::decode_process_output(&output.stdout).trim(),
            r"prefix=D:\Program Files\nodejs\node_global pkg=@anthropic-ai/claude-code@2.1.325"
        );
    }

    #[test]
    fn std_batch_script_with_spaces_and_spaced_args_runs_successfully() {
        let dir = tempfile::tempdir().expect("create temp test dir");
        let spaced_dir = dir.path().join("Program Files").join("nodejs");
        fs::create_dir_all(&spaced_dir).expect("create spaced dir");

        let script_path = spaced_dir.join("npm.cmd");
        fs::write(&script_path, "@echo off\r\necho prefix=%~4 pkg=%~5\r\n")
            .expect("write batch script");

        let mut command = new_hidden_std_command(&script_path, std::iter::empty::<&str>());
        command.args([
            "install",
            "-g",
            "--prefix",
            r"D:\Program Files\nodejs\node_global",
            "@anthropic-ai/claude-code@2.1.325",
        ]);
        let output = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .expect("run batch script");

        assert!(
            output.status.success(),
            "expected success, got status {:?}, stderr: {}",
            output.status.code(),
            super::decode_process_output(&output.stderr)
        );
        assert_eq!(
            super::decode_process_output(&output.stdout).trim(),
            r"prefix=D:\Program Files\nodejs\node_global pkg=@anthropic-ai/claude-code@2.1.325"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn group_spawn_no_window_assigns_guardian_job_and_kills_process_tree() {
        let mut command = new_hidden_tokio_command("cmd.exe", ["/C", "ping -n 30 127.0.0.1 >NUL"]);
        let mut child = super::group_spawn_no_window(&mut command).expect("spawn group child");
        assert!(child.id().is_some());
        super::kill_process_group(&mut child)
            .await
            .expect("kill process group");
        let status = child.wait().await.expect("wait after kill");
        assert!(!status.success());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn group_spawn_no_window_with_job_reaps_detached_grandchild_after_shell_exits() {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, STILL_ACTIVE},
            System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("grandchild.pid");
        let ps_cmd = format!(
            "$p = Start-Process -FilePath 'ping.exe' -ArgumentList '-n','60','127.0.0.1' -WindowStyle Hidden -PassThru; Set-Content -Path '{}' -Value $p.Id -NoNewline",
            pid_file.display()
        );
        let mut command = new_hidden_tokio_command(
            "powershell.exe",
            ["-NoProfile", "-NonInteractive", "-Command", &ps_cmd],
        );
        let (mut child, job) =
            super::group_spawn_no_window_with_job(&mut command).expect("spawn with job");
        assert!(
            !job.is_closed(),
            "nested Win32 Job Object must be created and open"
        );
        let shell_status = child.wait().await.expect("intermediate shell exits");
        assert!(shell_status.success());

        let grandchild_pid: u32 = fs::read_to_string(&pid_file)
            .expect("read grandchild pid")
            .trim()
            .parse()
            .expect("parse grandchild pid");

        let is_alive = |pid: u32| unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code);
            let _ = CloseHandle(handle);
            ok != 0 && code == STILL_ACTIVE as u32
        };

        assert!(
            is_alive(grandchild_pid),
            "grandchild should still be alive while job is open"
        );
        assert!(
            job.terminate(),
            "first terminate() should close and kill job"
        );
        assert!(!job.terminate(), "second terminate() must be idempotent");
        assert!(job.is_closed());

        for _ in 0..40 {
            if !is_alive(grandchild_pid) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(
            !is_alive(grandchild_pid),
            "TerminateJobObject + CloseHandle must reap orphaned grandchild even after parent shell exited"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn run_command_output_with_timeout_terminates_grandchild_tree_on_timeout() {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, STILL_ACTIVE},
            System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("child.pid");
        let ps_cmd = format!(
            "$p = Start-Process -FilePath 'ping.exe' -ArgumentList '-n','60','127.0.0.1' -WindowStyle Hidden -PassThru; Set-Content -Path '{}' -Value $p.Id -NoNewline; Wait-Process -Id $p.Id",
            pid_file.display()
        );
        let mut command = new_hidden_tokio_command(
            "powershell.exe",
            ["-NoProfile", "-NonInteractive", "-Command", &ps_cmd],
        );
        let err = super::run_command_output_with_timeout(
            &mut command,
            std::time::Duration::from_millis(900),
        )
        .await
        .expect_err("command waiting on ping should time out");
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);

        let child_pid: u32 = fs::read_to_string(&pid_file)
            .expect("read grandchild pid")
            .trim()
            .parse()
            .expect("parse grandchild pid");

        let is_alive = |pid: u32| unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code);
            let _ = CloseHandle(handle);
            ok != 0 && code == STILL_ACTIVE as u32
        };

        for _ in 0..40 {
            if !is_alive(child_pid) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(
            !is_alive(child_pid),
            "run_command_output_with_timeout must kill grandchild process on timeout"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn managed_job_blocks_breakaway_and_reaps_child_and_grandchild_within_2s() {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, STILL_ACTIVE},
            System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };

        let is_alive = |pid: u32| unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code);
            let _ = CloseHandle(handle);
            ok != 0 && code == STILL_ACTIVE as u32
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let report_file = dir.path().join("breakaway_report.txt");
        // Child attempts Win32 CreateProcessW with CREATE_BREAKAWAY_FROM_JOB (0x01000000).
        // Because our managed Job Object omits JOB_OBJECT_LIMIT_BREAKAWAY_OK, Windows MUST
        // reject the breakaway attempt (ERROR_ACCESS_DENIED = 5). The child then spawns a
        // grandchild normally (DETACHED_PROCESS) and waits; killing the Job Object must reap
        // BOTH child and grandchild within 2 seconds.
        let ps_script = format!(
            r#"
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class Win32Spawn {{
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct STARTUPINFO {{
        public int cb; public string lpReserved; public string lpDesktop; public string lpTitle;
        public int dwX; public int dwY; public int dwXSize; public int dwYSize;
        public int dwXCountChars; public int dwYCountChars; public int dwFillAttribute;
        public int dwFlags; public short wShowWindow; public short cbReserved2;
        public IntPtr lpReserved2; public IntPtr hStdInput; public IntPtr hStdOutput; public IntPtr hStdError;
    }}
    [StructLayout(LayoutKind.Sequential)]
    public struct PROCESS_INFORMATION {{
        public IntPtr hProcess; public IntPtr hThread; public int dwProcessId; public int dwThreadId;
    }}
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool CreateProcessW(
        string lpApplicationName, string lpCommandLine, IntPtr lpProcessAttributes,
        IntPtr lpThreadAttributes, bool bInheritHandles, uint dwCreationFlags,
        IntPtr lpEnvironment, string lpCurrentDirectory, ref STARTUPINFO lpStartupInfo,
        out PROCESS_INFORMATION lpProcessInformation);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
    public static int TryBreakaway() {{
        var si = new STARTUPINFO(); si.cb = Marshal.SizeOf(typeof(STARTUPINFO));
        PROCESS_INFORMATION pi;
        uint flags = 0x08000000u | 0x01000000u; // CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB
        bool ok = CreateProcessW(null, "ping.exe -n 60 127.0.0.1", IntPtr.Zero, IntPtr.Zero, false, flags, IntPtr.Zero, null, ref si, out pi);
        if (ok) {{ CloseHandle(pi.hProcess); CloseHandle(pi.hThread); return 0; }}
        return Marshal.GetLastWin32Error();
    }}
}}
"@
$breakawayErr = [Win32Spawn]::TryBreakaway()
$gc = Start-Process -FilePath 'ping.exe' -ArgumentList '-n','60','127.0.0.1' -WindowStyle Hidden -PassThru
Set-Content -Path '{}' -Value "$breakawayErr,$($gc.Id)" -NoNewline
Start-Sleep -Seconds 60
"#,
            report_file.display()
        );

        let mut command = new_hidden_tokio_command(
            "powershell.exe",
            ["-NoProfile", "-NonInteractive", "-Command", &ps_script],
        );
        let (mut child, job) =
            super::spawn_tokio_in_managed_job(&mut command).expect("atomic managed job spawn");
        let child_pid = child.id().expect("child pid");
        assert!(!job.is_closed(), "managed job handle must be open");

        let mut report = String::new();
        for _ in 0..200 {
            if let Ok(content) = fs::read_to_string(&report_file)
                && !content.is_empty()
            {
                report = content;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            !report.is_empty(),
            "child should have written breakaway report and grandchild pid"
        );
        let parts: Vec<&str> = report.trim().split(',').collect();
        assert_eq!(parts.len(), 2, "unexpected report: {report}");
        let breakaway_err: i32 = parts[0].parse().expect("parse win32 error");
        let grandchild_pid: u32 = parts[1].parse().expect("parse grandchild pid");

        assert_eq!(
            breakaway_err, 5,
            "CREATE_BREAKAWAY_FROM_JOB must fail with ERROR_ACCESS_DENIED (5) inside breakaway-free Job Object"
        );
        assert!(is_alive(child_pid), "child must be alive before terminate");
        assert!(
            is_alive(grandchild_pid),
            "grandchild must be alive before terminate"
        );

        let started = std::time::Instant::now();
        assert!(job.terminate(), "job.terminate() must succeed");

        while started.elapsed() < std::time::Duration::from_secs(2) {
            if !is_alive(child_pid) && !is_alive(grandchild_pid) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(
            !is_alive(child_pid),
            "managed child must be terminated within 2s"
        );
        assert!(
            !is_alive(grandchild_pid),
            "grandchild must be terminated within 2s"
        );
        let _ = child.wait().await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn detached_external_launcher_stays_alive_independently_of_managed_jobs() {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, STILL_ACTIVE},
            System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };

        let is_alive = |pid: u32| unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut code);
            let _ = CloseHandle(handle);
            ok != 0 && code == STILL_ACTIVE as u32
        };

        // 1. Spawn a detached external process (simulating user editor/browser).
        let mut external_cmd = std::process::Command::new("ping.exe");
        external_cmd
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut external_child =
            super::spawn_detached_external_std(&mut external_cmd).expect("spawn detached external");
        let external_pid = external_child.id();

        // 2. Spawn and terminate a managed job child.
        let mut managed_cmd = new_hidden_tokio_command("ping.exe", ["-n", "30", "127.0.0.1"]);
        let (mut managed_child, managed_job) =
            super::spawn_tokio_in_managed_job(&mut managed_cmd).expect("spawn managed child");
        let managed_pid = managed_child.id().expect("managed pid");

        assert!(managed_job.terminate());
        let _ = managed_child.wait().await;
        for _ in 0..40 {
            if !is_alive(managed_pid) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(!is_alive(managed_pid), "managed child must be dead");
        assert!(
            is_alive(external_pid),
            "detached external launcher process must stay alive independently of managed jobs"
        );

        // Clean up external test process explicitly.
        let _ = external_child.kill();
        let _ = external_child.wait();
    }

    #[cfg(windows)]
    #[test]
    fn toolhelp_snapshot_retries_on_error_bad_length_and_stops_on_other_errors() {
        let mut calls = 0usize;
        let ok = super::retry_on_bad_length(8, || {
            calls += 1;
            if calls < 4 {
                Err(std::io::Error::from_raw_os_error(
                    super::WIN32_ERROR_BAD_LENGTH,
                ))
            } else {
                Ok(42usize)
            }
        })
        .expect("transient ERROR_BAD_LENGTH must retry and succeed");
        assert_eq!(ok, 42);
        assert_eq!(calls, 4);

        let mut fatal_calls = 0usize;
        let err = super::retry_on_bad_length::<(), _>(8, || {
            fatal_calls += 1;
            Err(std::io::Error::from_raw_os_error(5)) // ERROR_ACCESS_DENIED
        })
        .expect_err("non-ERROR_BAD_LENGTH must fail immediately");
        assert_eq!(err.raw_os_error(), Some(5));
        assert_eq!(fatal_calls, 1);

        let mut exhausted_calls = 0usize;
        let exhausted = super::retry_on_bad_length::<(), _>(3, || {
            exhausted_calls += 1;
            Err(std::io::Error::from_raw_os_error(
                super::WIN32_ERROR_BAD_LENGTH,
            ))
        })
        .expect_err("exhausted ERROR_BAD_LENGTH must terminate with error");
        assert_eq!(exhausted.raw_os_error(), Some(super::WIN32_ERROR_BAD_LENGTH));
        assert_eq!(exhausted_calls, 3);
    }
}
