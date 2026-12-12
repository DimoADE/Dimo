#[cfg(unix)]
use std::{ffi::OsStr, fs, process::Command};

use super::*;

#[cfg(unix)]
fn publish_for_test(
    home_dir: &Path,
    agent_id: &AgentId,
    managed_install_root: &Path,
    runtime_executable: &Path,
    shell: ShellFamily,
) -> Result<PublishedCliCommand, CliExposureError> {
    publish_managed_runtime_cli_with_path(CliPublication {
        home_dir,
        agent_id,
        managed_install_root,
        runtime_executable,
        runtime_path_entries: &[],
        shell,
        effective_path: Some(OsStr::new("")),
    })
}

#[cfg(unix)]
#[test]
fn managed_runtime_cli_is_resolvable_and_runnable_from_a_new_terminal() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/grok");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\nprintf 'grok 0.2.115\\n'\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();

    let published = publish_for_test(
        &home,
        &AgentId::parse("grok-build").unwrap(),
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap();

    let output = Command::new("/bin/sh")
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .arg("-c")
        .arg(". \"$HOME/.profile\"; command -v grok; grok --version")
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{}\ngrok 0.2.115\n", published.shim_path.display())
    );
}

#[cfg(unix)]
#[test]
fn managed_runtime_cli_binds_its_locked_base_runtime_path() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/claude-code");
    let runtime = install_root.join("release/bin/claude");
    let node_bin = temp.path().join("managed node/bin");
    let node = node_bin.join("node");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&node_bin).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/usr/bin/env node\n").unwrap();
    fs::write(&node, "#!/bin/sh\nprintf 'managed-node:%s\\n' \"$2\"\n").unwrap();
    for executable in [&runtime, &node] {
        fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
    }

    // Pin the effective PATH: the real one would resolve `claude` to whatever the
    // developer has installed and report it as a command conflict.
    let published = publish_managed_runtime_cli_with_path(CliPublication {
        home_dir: &home,
        agent_id: &AgentId::parse("claude-code").unwrap(),
        managed_install_root: &install_root,
        runtime_executable: &runtime,
        runtime_path_entries: std::slice::from_ref(&node_bin),
        shell: ShellFamily::Posix,
        effective_path: Some(OsStr::new("")),
    })
    .unwrap();

    let output = Command::new(&published.shim_path)
        .env("PATH", published.shim_path.parent().unwrap())
        .arg("--version")
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"managed-node:--version\n");
}

#[cfg(unix)]
#[test]
fn uninstall_removes_only_the_owning_agents_terminal_command() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/grok");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    let agent_id = AgentId::parse("grok-build").unwrap();
    let published = publish_for_test(
        &home,
        &agent_id,
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap();

    remove_managed_runtime_cli(&home, &agent_id, &runtime).unwrap();

    assert!(!published.shim_path.exists());

    fs::write(&published.shim_path, "#!/bin/sh\n# installed by user\n").unwrap();
    remove_managed_runtime_cli(&home, &agent_id, &runtime).unwrap();
    assert_eq!(
        fs::read_to_string(&published.shim_path).unwrap(),
        "#!/bin/sh\n# installed by user\n"
    );
}

#[test]
fn configured_shell_selects_the_matching_startup_files() {
    assert_eq!(
        ShellFamily::from_shell_path(Some(Path::new("/bin/zsh"))),
        ShellFamily::Zsh
    );
    assert_eq!(
        ShellFamily::from_shell_path(Some(Path::new("/usr/local/bin/fish"))),
        ShellFamily::Fish
    );
    assert_eq!(ShellFamily::from_shell_path(None), ShellFamily::Posix);
}

#[test]
fn windows_shim_binds_locked_runtime_without_changing_the_user_path() {
    let agent_id = AgentId::parse("claude-code").unwrap();
    let contents = render_shim(
        ShellFamily::Windows,
        &agent_id,
        Path::new(r"C:\Users\Dev%20\Dimo\agents\claude.cmd"),
        &[PathBuf::from(r"C:\Users\Dev%20\Dimo\node")],
    );

    assert!(contents.contains("set \"PATH=C:\\Users\\Dev%%20\\Dimo\\node;%PATH%\"\r\n"));
    assert!(contents.contains("\"C:\\Users\\Dev%%20\\Dimo\\agents\\claude.cmd\" %*\r\n"));
    assert!(contents.ends_with("exit /b %ERRORLEVEL%\r\n"));
}

#[cfg(unix)]
#[test]
fn publish_refuses_to_overwrite_a_foreign_terminal_command() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/grok");
    let shim = home.join(".local/bin/grok");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&shim, "#!/bin/sh\n# user-owned command\n").unwrap();

    let error = publish_for_test(
        &home,
        &AgentId::parse("grok-build").unwrap(),
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap_err();

    assert!(matches!(error, CliExposureError::CommandConflict { .. }));
    assert_eq!(
        fs::read_to_string(shim).unwrap(),
        "#!/bin/sh\n# user-owned command\n"
    );
}

#[cfg(unix)]
#[test]
fn non_utf8_profile_is_preserved_and_still_receives_the_managed_block() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/grok");
    let profile = home.join(".profile");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    // A legacy-encoded / byte-dirty profile must never block the install.
    let legacy_bytes = b"# shell rc in a legacy encoding\n\xff\xfe\x00\n";
    fs::write(&profile, legacy_bytes).unwrap();

    publish_for_test(
        &home,
        &AgentId::parse("grok-build").unwrap(),
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap();

    let written = fs::read(&profile).unwrap();
    assert!(
        written.starts_with(legacy_bytes),
        "original bytes were rewritten"
    );
    assert!(
        String::from_utf8_lossy(&written).contains(PROFILE_BLOCK_START),
        "managed block was not appended"
    );
}

#[cfg(unix)]
#[test]
fn binary_shim_reports_a_conflict_instead_of_a_utf8_io_error() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/grok");
    let shim = home.join(".local/bin/grok");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&shim, [0x7f, 0x45, 0x4c, 0x46, 0x00, 0x01, 0xff]).unwrap();

    let error = publish_for_test(
        &home,
        &AgentId::parse("grok-build").unwrap(),
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap_err();

    assert!(
        matches!(error, CliExposureError::CommandConflict { .. }),
        "expected CommandConflict, got {error}"
    );
}

#[cfg(unix)]
#[test]
fn repeated_publication_keeps_shell_startup_configuration_idempotent() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/grok");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    let agent_id = AgentId::parse("grok-build").unwrap();

    for _ in 0..2 {
        publish_for_test(&home, &agent_id, &install_root, &runtime, ShellFamily::Zsh).unwrap();
    }

    for profile in [home.join(".zprofile"), home.join(".zshrc")] {
        assert_eq!(
            fs::read_to_string(profile)
                .unwrap()
                .matches(PROFILE_BLOCK_START)
                .count(),
            1
        );
    }
}

#[cfg(unix)]
#[test]
fn existing_local_bin_path_configuration_is_preserved_and_reinforced() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/grok");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    let existing = "export PATH=\"$HOME/.local/bin:$PATH\"\n";
    fs::write(home.join(".profile"), existing).unwrap();

    publish_for_test(
        &home,
        &AgentId::parse("grok-build").unwrap(),
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap();

    let profile = fs::read_to_string(home.join(".profile")).unwrap();
    assert!(profile.starts_with(existing));
    assert_eq!(profile.matches(PROFILE_BLOCK_START).count(), 1);
}

#[cfg(unix)]
#[test]
fn publish_refuses_to_shadow_a_foreign_command_elsewhere_on_path() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let foreign_bin = temp.path().join("foreign-bin");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/grok");
    let foreign_command = foreign_bin.join("grok");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&foreign_bin).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    fs::write(&foreign_command, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&foreign_command, fs::Permissions::from_mode(0o755)).unwrap();

    let agent_id = AgentId::parse("grok-build").unwrap();
    let error = publish_managed_runtime_cli_with_path(CliPublication {
        home_dir: &home,
        agent_id: &agent_id,
        managed_install_root: &install_root,
        runtime_executable: &runtime,
        runtime_path_entries: &[],
        shell: ShellFamily::Posix,
        effective_path: Some(foreign_bin.as_os_str()),
    })
    .unwrap_err();

    assert!(matches!(
        error,
        CliExposureError::CommandConflict {
            existing_path,
            ..
        } if existing_path == foreign_command
    ));
    assert!(!home.join(".local/bin/grok").exists());
}

#[cfg(unix)]
#[test]
fn commented_out_path_configuration_does_not_suppress_managed_path_block() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/grok");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        home.join(".profile"),
        "# export PATH=\"$HOME/.local/bin:$PATH\"\n",
    )
    .unwrap();

    publish_for_test(
        &home,
        &AgentId::parse("grok-build").unwrap(),
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap();

    assert!(
        fs::read_to_string(home.join(".profile"))
            .unwrap()
            .contains(PROFILE_BLOCK_START)
    );
}

#[cfg(unix)]
#[test]
fn windows_executable_suffix_is_removed_case_insensitively() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/grok-build");
    let runtime = install_root.join("release/bin/GROK.EXE");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o755)).unwrap();

    let published = publish_for_test(
        &home,
        &AgentId::parse("grok-build").unwrap(),
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap();

    assert_eq!(published.command_name, "GROK");
    assert_eq!(published.shim_path, home.join(".local/bin/GROK"));
}

#[cfg(unix)]
#[test]
fn managed_node_is_exported_to_the_user_bin_and_login_path() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let node_bin = temp.path().join("managed-node/bin");
    fs::create_dir_all(&node_bin).unwrap();
    fs::create_dir_all(&home).unwrap();
    for (name, script) in [
        ("node", "#!/bin/sh\nprintf 'v22.22.3\\n'\n"),
        ("npm", "#!/bin/sh\nprintf '10.9.2\\n'\n"),
        ("npx", "#!/bin/sh\nprintf '10.9.2\\n'\n"),
    ] {
        let executable = node_bin.join(name);
        fs::write(&executable, script).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let published = publish_user_toolchain_commands(
        &home,
        &node_bin,
        &["node", "npm", "npx"],
        ShellFamily::Posix,
    )
    .unwrap();

    assert_eq!(published.len(), 3);
    let node_shim = home.join(".local/bin/node");
    let npm_shim = home.join(".local/bin/npm");
    assert!(node_shim.is_file());
    assert!(npm_shim.is_file());
    assert!(
        fs::read_to_string(&node_shim)
            .unwrap()
            .contains("# Dimo toolchain: node")
    );

    let output = Command::new("/bin/sh")
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .arg("-c")
        .arg(". \"$HOME/.profile\"; command -v node; node --version; command -v npm; npm --version")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("{}\n", node_shim.display())),
        "{stdout}"
    );
    assert!(stdout.contains("v22.22.3"), "{stdout}");
    assert!(stdout.contains("10.9.2"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn managed_node_export_does_not_overwrite_a_user_node() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let node_bin = temp.path().join("managed-node/bin");
    let shim = home.join(".local/bin/node");
    fs::create_dir_all(&node_bin).unwrap();
    fs::create_dir_all(shim.parent().unwrap()).unwrap();
    fs::write(node_bin.join("node"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(node_bin.join("node"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&shim, "#!/bin/sh\n# user node\n").unwrap();

    let error = publish_user_toolchain_commands(&home, &node_bin, &["node"], ShellFamily::Posix)
        .unwrap_err();

    assert!(matches!(
        error,
        CliExposureError::ToolchainCommandConflict { .. }
    ));
    assert_eq!(
        fs::read_to_string(shim).unwrap(),
        "#!/bin/sh\n# user node\n"
    );
}

#[test]
fn shim_ownership_is_read_from_the_marker_line_alone() {
    assert_eq!(
        shim_marker_owner(b"#!/bin/sh\n# Dimo Agent CLI: pi\nexec /x \"$@\"\n"),
        Some("pi")
    );
    assert_eq!(
        shim_marker_owner(b"@echo off\r\nrem Dimo Agent CLI: codex\r\n\"x\" %*\r\n"),
        Some("codex")
    );
    assert_eq!(shim_marker_owner(b"rem Dimo toolchain: node\n"), None);
    // A command that merely mentions Dimo is not one Dimo published, and
    // neither is a user's own script next to a published shim.
    assert_eq!(
        shim_marker_owner(b"# see Dimo Agent CLI: pi\nexec /x\n"),
        None
    );
    assert_eq!(
        shim_marker_owner(b"#!/bin/sh\nexec /usr/local/bin/pi \"$@\"\n"),
        None
    );
}

#[cfg(unix)]
#[test]
fn a_published_shim_names_the_agent_that_owns_it() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/pi");
    let runtime = install_root.join("release/pi");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();

    let published = publish_for_test(
        &home,
        &AgentId::parse("pi").unwrap(),
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap();

    assert_eq!(
        published_cli_shim_agent(&published.shim_path),
        Some(AgentId::parse("pi").unwrap())
    );

    let user_owned = home.join("user-bin/pi");
    fs::create_dir_all(user_owned.parent().unwrap()).unwrap();
    fs::write(&user_owned, "#!/bin/sh\nexec /usr/local/bin/pi \"$@\"\n").unwrap();
    assert_eq!(published_cli_shim_agent(&user_owned), None);
}

#[cfg(unix)]
#[test]
fn a_staging_runtime_is_published_from_the_promoted_install_root() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/pi");
    let relative = Path::new("0-agent_runtime/node_modules/.bin/pi");
    let staged = install_root.join(".staging-ed0e2b16").join(relative);
    let promoted = install_root.join(relative);
    for path in [&staged, &promoted] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\n").unwrap();
    }
    fs::create_dir_all(&home).unwrap();

    let published = publish_for_test(
        &home,
        &AgentId::parse("pi").unwrap(),
        &install_root,
        &staged,
        ShellFamily::Posix,
    )
    .unwrap();

    let shim = fs::read_to_string(&published.shim_path).unwrap();
    assert!(shim.contains(&promoted.display().to_string()), "{shim}");
    assert!(!shim.contains(STAGING_DIRECTORY_PREFIX), "{shim}");
}

#[cfg(unix)]
#[test]
fn a_runtime_left_in_staging_is_never_published() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let install_root = temp.path().join("app-data/agents/pi");
    let staged = install_root.join(".staging-ed0e2b16/0-agent_runtime/node_modules/.bin/pi");
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    fs::write(&staged, "#!/bin/sh\n").unwrap();
    fs::create_dir_all(&home).unwrap();

    let error = publish_for_test(
        &home,
        &AgentId::parse("pi").unwrap(),
        &install_root,
        &staged,
        ShellFamily::Posix,
    )
    .unwrap_err();

    assert!(
        matches!(error, CliExposureError::UnpromotedRuntime { .. }),
        "{error}"
    );
    assert!(!home.join(".local/bin/pi").exists());
}

#[cfg(unix)]
#[test]
fn user_runtime_resolution_steps_over_a_published_shim() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let real_bin = temp.path().join("real-bin");
    let install_root = temp.path().join("app-data/agents/pi");
    let runtime = install_root.join("release/pi");
    fs::create_dir_all(runtime.parent().unwrap()).unwrap();
    fs::create_dir_all(&real_bin).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(&runtime, "#!/bin/sh\n").unwrap();
    let real = real_bin.join("pi");
    fs::write(&real, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();

    let published = publish_for_test(
        &home,
        &AgentId::parse("pi").unwrap(),
        &install_root,
        &runtime,
        ShellFamily::Posix,
    )
    .unwrap();
    assert_eq!(published.command_name, "pi");

    // Dimo's shim comes first on PATH and would otherwise be reported as the
    // Runtime the user already had.
    let search_path =
        std::env::join_paths([published.shim_path.parent().unwrap(), &real_bin]).unwrap();
    let resolved = first_user_runtime_in("pi", Some(&search_path), temp.path()).unwrap();

    assert_eq!(
        fs::canonicalize(resolved).unwrap(),
        fs::canonicalize(&real).unwrap()
    );
}

#[test]
fn a_shim_reports_the_target_it_runs() {
    assert_eq!(
        shim_runtime_target(b"#!/bin/sh\n# Dimo Agent CLI: pi\nexec '/opt/pi' \"$@\"\n"),
        Some(PathBuf::from("/opt/pi"))
    );
    assert_eq!(
        shim_runtime_target(b"@echo off\r\nrem Dimo Agent CLI: pi\r\n\"C:/Pi/pi.cmd\" %*\r\n"),
        Some(PathBuf::from("C:/Pi/pi.cmd"))
    );
    // The batch form doubles `%`; the shim's own escaping is undone.
    assert_eq!(
        shim_runtime_target(b"\"C:/n%%ode/node.cmd\" %*\r\n"),
        Some(PathBuf::from("C:/n%ode/node.cmd"))
    );
    // A quote inside the path survives the shim's own escaping.
    assert_eq!(
        shim_runtime_target(b"#!/bin/sh\nexec '/opt/it'\"'\"'s/pi' \"$@\"\n"),
        Some(PathBuf::from("/opt/it's/pi"))
    );
    assert_eq!(shim_runtime_target(b"#!/bin/sh\necho hello\n"), None);
}

#[test]
fn user_runtime_resolution_skips_windowsapps_aliases() {
    let temp = tempfile::tempdir().unwrap();
    let apps = temp.path().join("Microsoft").join("WindowsApps");
    let real = temp.path().join("npm");
    fs::create_dir_all(&apps).unwrap();
    fs::create_dir_all(&real).unwrap();
    fs::write(apps.join("claude.exe"), b"").unwrap();
    fs::write(apps.join("claude"), b"").unwrap();
    let cmd = real.join("claude.cmd");
    let unix = real.join("claude");
    fs::write(&cmd, b"@echo off\r\n").unwrap();
    fs::write(&unix, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = fs::metadata(&unix).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&unix, permissions).unwrap();
    }

    let search_path = std::env::join_paths([&apps, &real]).unwrap();
    let resolved = first_user_runtime_in("claude", Some(&search_path), temp.path())
        .expect("real CLI behind a WindowsApps stub");
    assert!(
        resolved.starts_with(&real),
        "resolved {} should live under {}",
        resolved.display(),
        real.display()
    );
}

#[cfg(unix)]
#[test]
fn the_sweep_removes_a_shim_only_once_its_target_is_gone() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let mut published = Vec::new();
    for command in ["pi", "codex"] {
        let install_root = temp.path().join("app-data/agents").join(command);
        let runtime = install_root.join("release").join(command);
        fs::create_dir_all(runtime.parent().unwrap()).unwrap();
        fs::write(&runtime, "#!/bin/sh\n").unwrap();
        let shim = publish_for_test(
            &home,
            &AgentId::parse(command).unwrap(),
            &install_root,
            &runtime,
            ShellFamily::Posix,
        )
        .unwrap();
        published.push((runtime, shim));
    }
    let (live_runtime, live_shim) = published.pop().unwrap();
    let (dead_runtime, dead_shim) = published.pop().unwrap();

    // Both shims are publishable and both point at a real Runtime.
    assert!(remove_orphaned_cli_shims(&home).unwrap().is_empty());

    fs::remove_file(&dead_runtime).unwrap();
    let removed = remove_orphaned_cli_shims(&home).unwrap();

    assert_eq!(
        removed
            .iter()
            .map(|shim| shim.command_name.as_str())
            .collect::<Vec<_>>(),
        vec!["pi"]
    );
    assert!(!dead_shim.shim_path.exists());
    assert!(live_runtime.is_file());
    assert!(live_shim.shim_path.exists());
}

#[cfg(unix)]
#[test]
fn the_sweep_removes_a_toolchain_shim_whose_target_is_gone() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let bin = home.join(".local").join("bin");
    let toolchain = temp.path().join("toolchain/bin");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&toolchain).unwrap();
    fs::write(toolchain.join("node"), "#!/bin/sh\n").unwrap();
    publish_user_toolchain_commands(&home, &toolchain, &["node"], ShellFamily::Posix).unwrap();
    assert!(bin.join("node").exists());

    assert!(remove_orphaned_cli_shims(&home).unwrap().is_empty());
    fs::remove_file(toolchain.join("node")).unwrap();

    let removed = remove_orphaned_cli_shims(&home).unwrap();
    assert_eq!(removed.len(), 1, "{removed:?}");
    assert_eq!(removed[0].command_name, "node");
    assert!(!bin.join("node").exists());
}

#[cfg(unix)]
#[test]
fn the_sweep_never_removes_a_command_dimo_did_not_publish() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let bin = home.join(".local").join("bin");
    fs::create_dir_all(&bin).unwrap();
    // The user's own command under the vendor name, pointed at a Runtime that
    // does not exist. Dimo did not write it, so it is not Dimo's to delete.
    fs::write(bin.join("pi"), "#!/bin/sh\nexec /opt/gone/pi \"$@\"\n").unwrap();
    // Dimo's marker with nothing after it names no command to check.
    fs::write(bin.join("mystery"), "# Dimo Agent CLI:\n").unwrap();

    assert!(remove_orphaned_cli_shims(&home).unwrap().is_empty());
    assert!(bin.join("pi").exists());
    assert!(bin.join("mystery").exists());
}

#[test]
fn a_home_without_a_user_bin_directory_sweeps_nothing() {
    let temp = tempfile::tempdir().unwrap();
    assert!(remove_orphaned_cli_shims(temp.path()).unwrap().is_empty());
}

#[test]
fn toolchain_command_path_resolves_bun_and_uv_executables() {
    let bin = Path::new("/opt/toolchain/bin");
    if cfg!(windows) {
        assert_eq!(toolchain_command_path(bin, "bun"), bin.join("bun.exe"));
        assert_eq!(toolchain_command_path(bin, "uv"), bin.join("uv.exe"));
    } else {
        assert_eq!(toolchain_command_path(bin, "bun"), bin.join("bun"));
        assert_eq!(toolchain_command_path(bin, "uv"), bin.join("uv"));
    }
}

#[test]
fn path_is_dimo_toolchain_shim_distinguishes_dimo_shims_from_user_node() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let toolchain = temp.path().join("node-24");
    fs::create_dir_all(&toolchain).unwrap();
    let node_bin = toolchain_command_path(&toolchain, "node");
    fs::write(&node_bin, "fake-node").unwrap();

    let published =
        publish_user_toolchain_commands(&home, &toolchain, &["node"], host_shell_for_test())
            .unwrap();
    assert_eq!(published.len(), 1);
    assert!(path_is_dimo_toolchain_shim(&published[0].shim_path));

    let user_node = temp.path().join("user-node.cmd");
    fs::write(&user_node, "@echo off\r\necho v22.22.3\r\n").unwrap();
    assert!(!path_is_dimo_toolchain_shim(&user_node));
    assert!(!path_is_dimo_toolchain_shim(&temp.path().join("missing")));
}

#[test]
fn windows_shim_emits_utf8_codepage_only_for_non_ascii_paths() {
    let agent_id = AgentId::parse("claude-code").unwrap();
    let ascii_exe = Path::new(r"C:\Users\alice\.dimo\bin\claude.exe");
    let ascii_dir = PathBuf::from(r"C:\Users\alice\.dimo\bin");
    let ascii_shim = render_shim(
        ShellFamily::Windows,
        &agent_id,
        ascii_exe,
        std::slice::from_ref(&ascii_dir),
    );
    assert!(!ascii_shim.contains("chcp 65001"));

    let cjk_exe = Path::new(r"C:\Users\测试用户\.dimo\bin\claude.exe");
    let cjk_dir = PathBuf::from(r"C:\Users\测试用户\.dimo\bin");
    let cjk_shim = render_shim(
        ShellFamily::Windows,
        &agent_id,
        cjk_exe,
        std::slice::from_ref(&cjk_dir),
    );
    assert!(cjk_shim.contains("chcp 65001 >nul\r\n"));

    let ascii_tc = render_toolchain_shim(ShellFamily::Windows, "node", ascii_exe, &ascii_dir);
    assert!(!ascii_tc.contains("chcp 65001"));

    let cjk_tc = render_toolchain_shim(ShellFamily::Windows, "node", cjk_exe, &cjk_dir);
    assert!(cjk_tc.contains("chcp 65001 >nul\r\n"));
}

fn host_shell_for_test() -> ShellFamily {
    if cfg!(windows) {
        ShellFamily::Windows
    } else {
        ShellFamily::Posix
    }
}
