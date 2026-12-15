//! Locate Host-family sidecar binaries (`dimo`, `dimo-mcp`, `dimo-computer-helper`).
//!
//! Binaries resolved out of a Cargo or desktop build tree (`target/debug`,
//! `target/release`, `CARGO_TARGET_DIR`, `electron/resources/bin`, or legacy
//! `src-tauri/binaries`) are staged into a stable user-owned runtime directory
//! (`~/.local/share/dimo/host-bin`) before being handed to ACP session
//! injection or native CLI projections. This keeps running CLI/MCP child
//! processes from locking Cargo's `target/` outputs on Windows and keeps
//! projected CLI configs valid across `cargo clean` and worktree removal.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

static NEXT_STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

const KNOWN_TARGET_ARCH_PREFIXES: &[&str] =
    &["x86_64", "aarch64", "arm64", "i686", "universal", "armv7"];

/// Resolve a Host-family sidecar, skipping empty stubs and non-executable build artifacts.
///
/// Order: `DIMO_CLI_BIN` / `DIMO_MCP_BIN` / `DIMO_COMPUTER_HELPER_BIN` → current-exe
/// directory and ancestors (including `debug`/`release`/`binaries`) → `CARGO_TARGET_DIR`
/// → `PATH` → previously staged `~/.local/share/dimo/host-bin` copy (for known
/// Host-family sidecars when the build tree was cleaned). Non-runnable files are
/// never returned.
///
/// When nothing runnable exists this still returns the basename so log lines
/// have a name. Injection and native projection must use
/// [`locate_runnable_host_family_binary`] instead — a basename is not a command.
pub fn locate_host_family_binary(base: &str) -> PathBuf {
    locate_runnable_host_family_binary(base)
        .unwrap_or_else(|| PathBuf::from(binary_file_name(base)))
}

/// Like [`locate_host_family_binary`], but `None` when no runnable executable exists.
pub fn locate_runnable_host_family_binary(base: &str) -> Option<PathBuf> {
    let explicit_override = env_override(base);
    let current_exe = std::env::current_exe().ok();
    let cargo_target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let stage_dir = runtime_host_bin_dir();

    locate_runnable_host_family_binary_with(
        base,
        explicit_override.as_deref(),
        current_exe.as_deref(),
        cargo_target_dir.as_deref(),
        stage_dir.as_deref(),
        true,
    )
}

fn locate_runnable_host_family_binary_with(
    base: &str,
    explicit_override: Option<&Path>,
    current_exe: Option<&Path>,
    cargo_target_dir: Option<&Path>,
    stage_dir: Option<&Path>,
    search_path: bool,
) -> Option<PathBuf> {
    let file_name = binary_file_name(base);

    if let Some(source) = locate_raw_host_family_binary_with(
        base,
        &file_name,
        explicit_override,
        current_exe,
        cargo_target_dir,
        search_path,
    ) {
        if let Some(stage_dir) = stage_dir
            && should_stage_host_family_binary(base, &source, explicit_override, stage_dir)
        {
            match stage_binary_into_dir(&source, stage_dir, &file_name) {
                Ok(staged) => return Some(staged),
                Err(error) => {
                    tracing::warn!(
                        %error,
                        source = %source.display(),
                        stage_dir = %stage_dir.display(),
                        "failed to stage host-family binary; falling back to source path"
                    );
                }
            }
        }
        return Some(crate::path::normalize_windows_extended_path_prefix(source));
    }

    // If Cargo's `target/` tree was cleaned before rebuilding sidecars, reuse
    // the last staged copy unless the caller explicitly pinned a custom
    // non-build-tree path via `DIMO_*_BIN` or the staged copy is corrupt.
    if is_known_host_family_binary(base)
        && explicit_override.is_none_or(is_build_tree_binary)
        && let Some(staged) = stage_dir.map(|dir| dir.join(&file_name))
        && is_runnable(&staged)
    {
        return Some(crate::path::normalize_windows_extended_path_prefix(staged));
    }

    None
}

fn is_known_host_family_binary(base: &str) -> bool {
    matches!(base, "dimo" | "dimo-mcp" | "dimo-computer-helper")
}

fn should_stage_host_family_binary(
    base: &str,
    source: &Path,
    explicit_override: Option<&Path>,
    stage_dir: &Path,
) -> bool {
    if source.parent().is_some_and(|parent| parent == stage_dir) {
        return false;
    }
    if is_build_tree_binary(source) {
        return true;
    }
    // On Windows, external MCP hosts (codex, grokbuild, agy, etc.) keep
    // `dimo-mcp.exe` running continuously. Running directly from `$INSTDIR`
    // locks the install directory and breaks NSIS updates and uninstalls.
    // Stage packaged host-family binaries into the user-owned runtime dir
    // unless the caller explicitly pinned a custom non-build-tree override.
    cfg!(windows) && explicit_override.is_none() && is_known_host_family_binary(base)
}

fn locate_raw_host_family_binary_with(
    base: &str,
    file_name: &str,
    explicit_override: Option<&Path>,
    current_exe: Option<&Path>,
    cargo_target_dir: Option<&Path>,
    search_path: bool,
) -> Option<PathBuf> {
    if let Some(path) = explicit_override.filter(|path| is_runnable(path)) {
        return Some(path.to_path_buf());
    }
    let exe_profile = current_exe.and_then(detect_exe_profile);
    if let Some(exe) = current_exe
        && let Some(found) = search_from(exe, base, file_name)
    {
        return Some(found);
    }
    if let Some(dir) = cargo_target_dir {
        let profiles: &[&str] = match exe_profile {
            Some(p) => &[p],
            None => &["debug", "release"],
        };
        for profile in profiles {
            let candidate = dir.join(profile).join(file_name);
            if is_runnable(&candidate) {
                return Some(candidate);
            }
        }
    }
    if search_path {
        which::which(file_name)
            .ok()
            .filter(|path| is_runnable(path))
    } else {
        None
    }
}

fn runtime_host_bin_dir() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let dir = crate::path::managed_artifacts_directory(&home, &home).join("host-bin");
    Some(crate::path::normalize_windows_extended_path_prefix(dir))
}

fn is_build_tree_binary(path: &Path) -> bool {
    if let Some(cargo_target) = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        && path.starts_with(&cargo_target)
    {
        return true;
    }

    let raw = path.to_string_lossy();
    let mut components: Vec<String> = raw
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    components.pop();

    if matches!(
        components.last().map(String::as_str),
        Some("debug" | "release" | "deps")
    ) {
        return true;
    }

    for window in components.windows(2) {
        if (window[0] == "target" && matches!(window[1].as_str(), "debug" | "release"))
            || (window[0] == "src-tauri" && window[1] == "binaries")
        {
            return true;
        }
    }

    for window in components.windows(3) {
        if (window[0] == "target" && matches!(window[2].as_str(), "debug" | "release"))
            || (window[0] == "electron" && window[1] == "resources" && window[2] == "bin")
        {
            return true;
        }
    }

    false
}

fn stage_binary_into_dir(source: &Path, stage_dir: &Path, file_name: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(stage_dir)?;
    sweep_retired_binaries(stage_dir, file_name);

    let destination =
        crate::path::normalize_windows_extended_path_prefix(stage_dir.join(file_name));
    if staged_matches_source(&destination, source) {
        return Ok(destination);
    }

    let source_meta = fs::metadata(source)?;
    let seq = NEXT_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = stage_dir.join(format!(
        "{file_name}.tmp-{}-{stamp}-{seq}",
        std::process::id()
    ));

    fs::copy(source, &tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&tmp) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = fs::set_permissions(&tmp, perms);
        }
    }
    if let Ok(source_mtime) = source_meta.modified()
        && let Ok(file) = fs::OpenOptions::new().write(true).open(&tmp)
    {
        let _ = file.set_modified(source_mtime);
    }

    if let Err(first_error) = fs::rename(&tmp, &destination) {
        if destination.exists() {
            let retired = stage_dir.join(format!(
                "{file_name}.old-{}-{stamp}-{seq}",
                std::process::id()
            ));
            let _ = fs::rename(&destination, &retired);
            if let Err(retry_error) = fs::rename(&tmp, &destination) {
                let _ = fs::remove_file(&tmp);
                if is_runnable(&destination) {
                    return Ok(destination);
                }
                return Err(retry_error);
            }
            let _ = fs::remove_file(&retired);
        } else {
            let _ = fs::remove_file(&tmp);
            return Err(first_error);
        }
    }

    Ok(destination)
}

fn staged_matches_source(staged: &Path, source: &Path) -> bool {
    if !is_runnable(staged) {
        return false;
    }
    let (Ok(staged_meta), Ok(source_meta)) = (fs::metadata(staged), fs::metadata(source)) else {
        return false;
    };
    if !staged_meta.is_file() || staged_meta.len() == 0 || staged_meta.len() != source_meta.len() {
        return false;
    }
    let (Ok(staged_mtime), Ok(source_mtime)) = (staged_meta.modified(), source_meta.modified())
    else {
        return false;
    };
    let delta = match staged_mtime.duration_since(source_mtime) {
        Ok(diff) => diff,
        Err(err) => err.duration(),
    };
    delta <= Duration::from_millis(10)
}

fn sweep_retired_binaries(stage_dir: &Path, file_name: &str) {
    let old_prefix = format!("{file_name}.old-");
    let Ok(entries) = fs::read_dir(stage_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(&old_prefix) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn env_override(base: &str) -> Option<PathBuf> {
    let key = match base {
        "dimo" => "DIMO_CLI_BIN",
        "dimo-mcp" => "DIMO_MCP_BIN",
        "dimo-computer-helper" => "DIMO_COMPUTER_HELPER_BIN",
        _ => return None,
    };
    std::env::var_os(key)
        .map(|raw| raw.to_string_lossy().trim().to_string())
        .filter(|trimmed| !trimmed.is_empty())
        .map(PathBuf::from)
}

fn binary_file_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

/// Return whether `path` is a real runnable executable for the current OS.
///
/// Rejects empty placeholders, Cargo dependency/debug metadata (`.d`, `.pdb`,
/// `.old-*`, `.tmp-*`), and corrupt text files masquerading as executables.
#[cfg(windows)]
pub fn is_runnable(path: &Path) -> bool {
    let has_exe_ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
    if !has_exe_ext {
        return false;
    }
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() < 2 {
        return false;
    }
    has_pe_magic(path)
}

#[cfg(windows)]
fn has_pe_magic(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic).is_ok() && magic == *b"MZ"
}

/// Return whether `path` is a real runnable executable for the current OS.
///
/// Rejects empty placeholders, Cargo dependency/debug metadata (`.d`, `.pdb`,
/// `.old-*`, `.tmp-*`), and non-executable files.
#[cfg(not(windows))]
pub fn is_runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    if has_disallowed_artifact_name(path) {
        return false;
    }
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 {
        return false;
    }
    let executable_bit = meta.permissions().mode() & 0o111 != 0;
    executable_bit && has_unix_executable_magic(path)
}

#[cfg(not(windows))]
fn has_disallowed_artifact_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    if name.contains(".old-") || name.contains(".tmp-") {
        return true;
    }
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("d" | "pdb" | "rlib" | "rmeta" | "o" | "a" | "txt" | "json" | "toml" | "md")
    )
}

#[cfg(not(windows))]
fn has_unix_executable_magic(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 4];
    let Ok(read) = file.read(&mut header) else {
        return false;
    };
    if read >= 2 && &header[..2] == b"#!" {
        return true;
    }
    if read < 4 {
        return false;
    }
    matches!(
        header,
        [0x7f, b'E', b'L', b'F']
            | [0xfe, 0xed, 0xfa, 0xce]
            | [0xce, 0xfa, 0xed, 0xfe]
            | [0xfe, 0xed, 0xfa, 0xcf]
            | [0xcf, 0xfa, 0xed, 0xfe]
            | [0xca, 0xfe, 0xba, 0xbe]
            | [0xbe, 0xba, 0xfe, 0xca]
    )
}

fn is_target_triple_sidecar_name(name: &str, base: &str, require_exe: bool) -> bool {
    let Some(after_base) = name.strip_prefix(base).and_then(|s| s.strip_prefix('-')) else {
        return false;
    };
    let triple = if require_exe {
        if after_base.len() <= 4
            || !after_base
                .get(after_base.len() - 4..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".exe"))
        {
            return false;
        }
        &after_base[..after_base.len() - 4]
    } else {
        after_base
    };

    let mut segments = triple.split('-');
    let Some(arch) = segments.next() else {
        return false;
    };
    if !KNOWN_TARGET_ARCH_PREFIXES.contains(&arch) {
        return false;
    }

    let mut segment_count = 1usize;
    for segment in segments {
        if segment.is_empty()
            || !segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        {
            return false;
        }
        segment_count += 1;
    }

    matches!(segment_count, 3 | 4)
}

fn detect_exe_profile(exe: &Path) -> Option<&'static str> {
    let parent = exe.parent()?;
    let parent_name = parent.file_name()?.to_str()?;
    match parent_name {
        "debug" => Some("debug"),
        "release" => Some("release"),
        "deps" => match parent.parent()?.file_name()?.to_str()? {
            "debug" => Some("debug"),
            "release" => Some("release"),
            _ => None,
        },
        _ => None,
    }
}

fn search_from(exe: &Path, base: &str, file_name: &str) -> Option<PathBuf> {
    let exe_profile = detect_exe_profile(exe);
    let profiles: &[&str] = match exe_profile {
        Some(p) => &[p],
        None => &["debug", "release"],
    };
    let mut dir = exe.parent()?;
    for _ in 0..16 {
        if let Some(found) = first_runnable_in(dir, base, file_name) {
            return Some(found);
        }
        for profile in profiles {
            if let Some(found) = first_runnable_in(&dir.join(profile), base, file_name) {
                return Some(found);
            }
        }
        for relative in ["binaries", "resources/bin", "electron/resources/bin"] {
            if let Some(found) = first_runnable_in(&dir.join(relative), base, file_name) {
                return Some(found);
            }
        }
        dir = dir.parent()?;
    }
    None
}

fn first_runnable_in(dir: &Path, base: &str, file_name: &str) -> Option<PathBuf> {
    let exact = dir.join(file_name);
    if is_runnable(&exact) {
        return Some(exact);
    }
    let mut matches = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return None;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let matches_name =
            name == file_name || is_target_triple_sidecar_name(&name, base, cfg!(windows));
        if matches_name && is_runnable(&entry.path()) {
            matches.push(entry.path());
        }
    }
    matches.sort();
    matches.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_executable_bytes(tag: &[u8]) -> Vec<u8> {
        let mut bytes = if cfg!(windows) {
            b"MZ\x90\x00".to_vec()
        } else {
            b"\x7fELF".to_vec()
        };
        bytes.extend_from_slice(tag);
        bytes
    }

    fn write_fake_executable(path: &Path, tag: &[u8]) {
        fs::write(path, fake_executable_bytes(tag)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).unwrap();
        }
    }

    #[test]
    fn empty_stub_and_non_executable_text_are_not_runnable() {
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join(binary_file_name("dimo-mcp"));
        fs::write(&stub, []).unwrap();
        assert!(!is_runnable(&stub));

        fs::write(
            &stub,
            b"target/debug/dimo-mcp.exe: crates/dimo-mcp/src/main.rs",
        )
        .unwrap();
        assert!(
            !is_runnable(&stub),
            "Cargo .d text masquerading as executable must not be runnable"
        );

        let dep_file = dir.path().join("dimo-mcp.d");
        write_fake_executable(&dep_file, b"even-with-magic");
        assert!(
            !is_runnable(&dep_file),
            ".d metadata file must never be runnable"
        );

        write_fake_executable(&stub, b"mcp");
        assert!(is_runnable(&stub));
    }

    #[test]
    fn search_skips_empty_sidecar_and_finds_profile_binary() {
        let root = tempfile::tempdir().unwrap();
        let macos = root.path().join("bundle/macos/app/dimo.app/Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        let app_name = binary_file_name("dimo");
        let mcp_name = binary_file_name("dimo-mcp");
        write_fake_executable(&macos.join(&app_name), b"app");
        fs::write(macos.join(&mcp_name), []).unwrap();
        let debug = root.path().join("debug");
        fs::create_dir_all(&debug).unwrap();
        let real = debug.join(&mcp_name);
        write_fake_executable(&real, b"real-mcp");

        let found = search_from(&macos.join(&app_name), "dimo-mcp", &mcp_name).unwrap();
        assert_eq!(found, real);
    }

    #[test]
    fn debug_server_does_not_fall_back_to_stale_release_sidecar() {
        let root = tempfile::tempdir().unwrap();
        let debug_dir = root.path().join("target/debug");
        let release_dir = root.path().join("target/release");
        fs::create_dir_all(&debug_dir).unwrap();
        fs::create_dir_all(&release_dir).unwrap();
        let server_name = binary_file_name("dimo-server");
        let mcp_name = binary_file_name("dimo-mcp");
        let debug_server = debug_dir.join(&server_name);
        write_fake_executable(&debug_server, b"debug-server");
        write_fake_executable(&release_dir.join(&mcp_name), b"stale-release-mcp");

        assert!(
            search_from(&debug_server, "dimo-mcp", &mcp_name).is_none(),
            "debug dimo-server must never silently fall back to target/release/dimo-mcp"
        );

        let debug_mcp = debug_dir.join(&mcp_name);
        write_fake_executable(&debug_mcp, b"fresh-debug-mcp");
        assert_eq!(
            search_from(&debug_server, "dimo-mcp", &mcp_name),
            Some(debug_mcp)
        );
    }

    #[test]
    fn runnable_locator_does_not_return_a_path_basename() {
        assert!(locate_runnable_host_family_binary("dimo-mcp-missing-binary").is_none());
        let fallback = locate_host_family_binary("dimo-mcp-missing-binary");
        assert_eq!(
            fallback.file_name().and_then(|name| name.to_str()),
            Some(binary_file_name("dimo-mcp-missing-binary").as_str())
        );
        assert!(!fallback.is_absolute() || !is_runnable(&fallback));
    }

    #[test]
    fn search_for_dimo_does_not_match_sibling_binaries_or_cargo_metadata() {
        let root = tempfile::tempdir().unwrap();
        let debug_dir = root.path().join("target/debug");
        fs::create_dir_all(&debug_dir).unwrap();

        let debug_server = debug_dir.join(binary_file_name("dimo-server"));
        write_fake_executable(&debug_server, b"server");
        write_fake_executable(&debug_dir.join(binary_file_name("dimo-mcp")), b"mcp");
        fs::write(
            debug_dir.join("dimo-mcp.d"),
            b"target/debug/dimo-mcp.exe: crates/dimo-mcp/src/main.rs\n",
        )
        .unwrap();
        fs::write(debug_dir.join("dimo.pdb"), b"Microsoft C/C++ MSF 7.00").unwrap();
        fs::write(
            debug_dir.join("dimo.exe.old-123-1"),
            fake_executable_bytes(b"old"),
        )
        .unwrap();
        fs::write(
            debug_dir.join("dimo.exe.tmp-123-1"),
            fake_executable_bytes(b"tmp"),
        )
        .unwrap();

        let dimo_name = binary_file_name("dimo");
        assert_eq!(
            search_from(&debug_server, "dimo", &dimo_name),
            None,
            "missing dimo binary must never match dimo-mcp.d, dimo-mcp.exe, dimo-server.exe, or dimo.pdb"
        );
    }

    #[test]
    fn target_triple_sidecar_name_matching_accepts_triples_and_rejects_siblings_and_metadata() {
        // Windows sidecar names
        assert!(is_target_triple_sidecar_name(
            "dimo-x86_64-pc-windows-msvc.exe",
            "dimo",
            true
        ));
        assert!(is_target_triple_sidecar_name(
            "dimo-aarch64-pc-windows-msvc.EXE",
            "dimo",
            true
        ));
        assert!(is_target_triple_sidecar_name(
            "dimo-mcp-x86_64-pc-windows-msvc.exe",
            "dimo-mcp",
            true
        ));
        assert!(!is_target_triple_sidecar_name("dimo-mcp.exe", "dimo", true));
        assert!(!is_target_triple_sidecar_name("dimo-mcp.d", "dimo", true));
        assert!(!is_target_triple_sidecar_name(
            "dimo-server.exe",
            "dimo",
            true
        ));
        assert!(!is_target_triple_sidecar_name(
            "dimo-server.pdb",
            "dimo",
            true
        ));
        assert!(!is_target_triple_sidecar_name("dimo.pdb", "dimo", true));
        assert!(!is_target_triple_sidecar_name(
            "dimo-mcp-x86_64-pc-windows-msvc.exe",
            "dimo",
            true
        ));
        assert!(!is_target_triple_sidecar_name(
            "dimo-x86_64-pc-windows-msvc",
            "dimo",
            true
        ));
        assert!(!is_target_triple_sidecar_name(
            "dimo-x86_64-pc-windows-msvc.exe.old-1-2",
            "dimo",
            true
        ));
        assert!(!is_target_triple_sidecar_name(
            "dimo-x86_64-pc-windows-msvc.exe.tmp-1-2",
            "dimo",
            true
        ));
        assert!(!is_target_triple_sidecar_name(
            "dimo-aarch64-apple-darwin",
            "dimo",
            true
        ));

        // Unix sidecar names
        assert!(is_target_triple_sidecar_name(
            "dimo-aarch64-apple-darwin",
            "dimo",
            false
        ));
        assert!(is_target_triple_sidecar_name(
            "dimo-universal-apple-darwin",
            "dimo",
            false
        ));
        assert!(is_target_triple_sidecar_name(
            "dimo-mcp-x86_64-unknown-linux-gnu",
            "dimo-mcp",
            false
        ));
        assert!(!is_target_triple_sidecar_name("dimo-mcp", "dimo", false));
        assert!(!is_target_triple_sidecar_name("dimo-mcp.d", "dimo", false));
        assert!(!is_target_triple_sidecar_name("dimo-server", "dimo", false));
        assert!(!is_target_triple_sidecar_name(
            "dimo-aarch64-apple-darwin.old-1",
            "dimo",
            false
        ));
        assert!(!is_target_triple_sidecar_name(
            "dimo-x86_64-pc-windows-msvc.exe",
            "dimo",
            false
        ));
    }

    #[test]
    fn search_accepts_target_triple_sidecar_name() {
        let dir = tempfile::tempdir().unwrap();
        let sidecar_name = if cfg!(windows) {
            "dimo-x86_64-pc-windows-msvc.exe"
        } else {
            "dimo-aarch64-apple-darwin"
        };
        let sidecar = dir.path().join(sidecar_name);
        write_fake_executable(&sidecar, b"sidecar");
        let found = first_runnable_in(dir.path(), "dimo", &binary_file_name("dimo")).unwrap();
        assert_eq!(found, sidecar);
    }

    #[test]
    fn corrupt_staged_dimo_binary_is_rejected_and_overwritten_when_valid_source_exists() {
        let root = tempfile::tempdir().unwrap();
        let debug_dir = root.path().join("target/debug");
        let stage_dir = root.path().join("host-bin");
        fs::create_dir_all(&debug_dir).unwrap();
        fs::create_dir_all(&stage_dir).unwrap();

        let debug_server = debug_dir.join(binary_file_name("dimo-server"));
        write_fake_executable(&debug_server, b"server");
        write_fake_executable(&debug_dir.join(binary_file_name("dimo-mcp")), b"mcp");
        fs::write(
            debug_dir.join("dimo-mcp.d"),
            b"target/debug/dimo-mcp.exe: crates/dimo-mcp/src/main.rs\n",
        )
        .unwrap();

        // Plant a corrupt `.d` text file at `host-bin/dimo(.exe)`.
        let dimo_name = binary_file_name("dimo");
        let corrupt_staged = stage_dir.join(&dimo_name);
        fs::write(
            &corrupt_staged,
            b"C:\\repo\\target\\debug\\dimo-mcp.exe: C:\\repo\\crates\\dimo-mcp\\src\\main.rs\n",
        )
        .unwrap();

        // Without a real `dimo` binary, locator must NOT reuse the corrupt staged file.
        assert!(is_known_host_family_binary("dimo"));
        assert_eq!(
            locate_runnable_host_family_binary_with(
                "dimo",
                Some(&debug_dir.join(&dimo_name)),
                Some(&debug_server),
                Some(&root.path().join("target")),
                Some(&stage_dir),
                false,
            ),
            None,
            "corrupt host-bin/dimo(.exe) must not be recognized as runnable"
        );

        // Once a real build-tree `dimo` exists (even via explicit DIMO_CLI_BIN override),
        // staging must overwrite the corrupt host-bin copy and return the repaired staged path.
        let built_dimo = debug_dir.join(&dimo_name);
        write_fake_executable(&built_dimo, b"real-dimo-cli");
        let resolved = locate_runnable_host_family_binary_with(
            "dimo",
            Some(&built_dimo),
            Some(&debug_server),
            Some(&root.path().join("target")),
            Some(&stage_dir),
            false,
        )
        .expect("valid build-tree dimo should stage into host-bin");
        assert_eq!(resolved, corrupt_staged);
        assert!(is_runnable(&resolved));
        assert_eq!(
            fs::read(&resolved).unwrap(),
            fake_executable_bytes(b"real-dimo-cli")
        );
    }

    #[test]
    fn build_tree_detection_distinguishes_cargo_outputs_from_installs() {
        assert!(is_build_tree_binary(Path::new(
            "/repo/target/debug/dimo-mcp"
        )));
        assert!(is_build_tree_binary(Path::new(
            "/repo/target/release/dimo-mcp.exe"
        )));
        assert!(is_build_tree_binary(Path::new(
            "/repo/target/x86_64-pc-windows-msvc/debug/dimo-mcp.exe"
        )));
        assert!(is_build_tree_binary(Path::new(
            "/repo/src-tauri/binaries/dimo-mcp-x86_64-pc-windows-msvc.exe"
        )));
        assert!(is_build_tree_binary(Path::new(
            "/repo/electron/resources/bin/dimo-mcp"
        )));
        assert!(is_build_tree_binary(Path::new(
            r"C:\repo\electron\resources\bin\dimo-mcp.exe"
        )));
        assert!(is_build_tree_binary(Path::new(
            "/custom-cargo-target/debug/dimo-mcp.exe"
        )));

        assert!(!is_build_tree_binary(Path::new(
            "/Applications/Dimo.app/Contents/MacOS/dimo-mcp"
        )));
        assert!(!is_build_tree_binary(Path::new(
            "/Applications/Dimo.app/Contents/Resources/bin/dimo-mcp"
        )));
        assert!(!is_build_tree_binary(Path::new(
            r"C:\Users\alice\AppData\Local\Dimo\dimo-mcp.exe"
        )));
        assert!(!is_build_tree_binary(Path::new(
            r"C:\Program Files\Dimo\resources\bin\dimo-mcp.exe"
        )));
        assert!(!is_build_tree_binary(Path::new("/usr/local/bin/dimo-mcp")));
    }

    #[test]
    fn staging_copies_updates_and_sweeps_retired_binaries() {
        let root = tempfile::tempdir().unwrap();
        let build_dir = root.path().join("target/debug");
        let stage_dir = root.path().join("host-bin");
        fs::create_dir_all(&build_dir).unwrap();
        fs::create_dir_all(&stage_dir).unwrap();

        let file_name = binary_file_name("dimo-mcp");
        let source = build_dir.join(&file_name);
        let stale_old = stage_dir.join(format!("{file_name}.old-123-1"));
        fs::write(&stale_old, b"retired").unwrap();
        write_fake_executable(&source, b"v1-binary");

        let staged = stage_binary_into_dir(&source, &stage_dir, &file_name).unwrap();
        assert_eq!(
            fs::read(&staged).unwrap(),
            fake_executable_bytes(b"v1-binary")
        );
        assert!(!stale_old.exists(), "unlocked retired copy should be swept");
        assert!(staged_matches_source(&staged, &source));

        write_fake_executable(&source, b"v2-updated-binary");
        let restaged = stage_binary_into_dir(&source, &stage_dir, &file_name).unwrap();
        assert_eq!(restaged, staged);
        assert_eq!(
            fs::read(&restaged).unwrap(),
            fake_executable_bytes(b"v2-updated-binary")
        );
    }

    #[test]
    fn windows_packaged_host_family_binary_stages_outside_install_dir() {
        let root = tempfile::tempdir().unwrap();
        let install_bin = root.path().join("Programs/Dimo/resources/bin");
        let stage_dir = root.path().join("host-bin");
        fs::create_dir_all(&install_bin).unwrap();
        fs::create_dir_all(&stage_dir).unwrap();

        let server_exe = install_bin.join(binary_file_name("dimo-server"));
        let mcp_exe = install_bin.join(binary_file_name("dimo-mcp"));
        write_fake_executable(&server_exe, b"server");
        write_fake_executable(&mcp_exe, b"packaged-mcp");

        let resolved = locate_runnable_host_family_binary_with(
            "dimo-mcp",
            None,
            Some(&server_exe),
            None,
            Some(&stage_dir),
            false,
        )
        .expect("packaged dimo-mcp should resolve");

        if cfg!(windows) {
            assert_eq!(resolved, stage_dir.join(binary_file_name("dimo-mcp")));
            assert_eq!(
                fs::read(&resolved).unwrap(),
                fake_executable_bytes(b"packaged-mcp")
            );
        } else {
            assert_eq!(resolved, mcp_exe);
        }

        // Explicit non-build-tree override is respected as-is.
        let explicit = locate_runnable_host_family_binary_with(
            "dimo-mcp",
            Some(&mcp_exe),
            Some(&server_exe),
            None,
            Some(&stage_dir),
            false,
        )
        .expect("explicit override should resolve");
        assert_eq!(explicit, mcp_exe);
    }
}
