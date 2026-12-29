use super::*;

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
        assert_eq!(
            exhausted.raw_os_error(),
            Some(super::WIN32_ERROR_BAD_LENGTH)
        );
        assert_eq!(exhausted_calls, 3);
    }
}
