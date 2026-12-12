use super::*;

pub fn host_identity_path(data_root: &Path) -> PathBuf {
    data_root.join("host-identity.json")
}

/// Persistent Ed25519 keypair file for E2EE v2 handshakes (`host-e2ee-identity.json`).
///
/// Kept separate from `host-identity.json` (which stores `{"host_id": "..."}`) so
/// the two schemas can never overwrite each other.
pub fn host_e2ee_identity_path(data_root: &Path) -> PathBuf {
    data_root.join("host-e2ee-identity.json")
}

/// Machine-wide stable Host identity file (`host-identity.json`).
///
/// Stored in the OS application config directory alongside `bootstrap.json`
/// (`%APPDATA%\dimo\dimo\config\host-identity.json` on Windows) so switching
/// ports, dev/release builds, or custom data directories on the same machine
/// reuses a single persistent `host_id` instead of minting duplicate UUIDs.
pub fn stable_host_identity_path() -> PathBuf {
    if let Some(explicit) =
        std::env::var_os("DIMO_HOST_IDENTITY_PATH").filter(|value| !value.is_empty())
    {
        return PathBuf::from(explicit);
    }
    ProjectDirs::from("app", "dimo", "dimo")
        .map(|dirs| dirs.config_dir().join("host-identity.json"))
        .or_else(|| dirs::home_dir().map(|home| home.join(".dimo").join("host-identity.json")))
        .unwrap_or_else(|| PathBuf::from(".dimo-host-identity.json"))
}

pub(super) fn read_host_id_file(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    value
        .get("host_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(super) fn write_bytes_atomic_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staging = path.with_extension(format!(
        "json.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&staging)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }
    restrict_owner_read_write(&staging);
    if let Err(error) = std::fs::rename(&staging, path) {
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }
    restrict_owner_read_write(path);
    Ok(())
}

pub(super) fn is_valid_e2ee_identity_json(raw: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return false;
    };
    let has_pkcs8 = value
        .get("pkcs8B64")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|v| !v.trim().is_empty());
    let has_pub = value
        .get("publicKeyEd25519")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|v| !v.trim().is_empty());
    has_pkcs8 && has_pub
}

pub(super) fn has_valid_e2ee_identity_file(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .is_some_and(|raw| is_valid_e2ee_identity_json(&raw))
}

/// Atomically writes `bytes` to `path` without ever clobbering an existing file.
/// Returns `Ok(true)` if this call created `path`, `Ok(false)` if a regular file
/// already existed at `path`, or `Err` on write failure (including when `path` is
/// occupied by a directory).
pub(super) fn write_bytes_create_new_atomic_synced(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    use std::io::Write as _;

    if path.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "cannot create identity file because a directory exists at {}",
                path.display()
            ),
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staging = path.with_extension(format!(
        "json.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&staging)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = std::fs::remove_file(&staging);
        return Err(error);
    }
    restrict_owner_read_write(&staging);

    match std::fs::hard_link(&staging, path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&staging);
            restrict_owner_read_write(path);
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&staging);
            if path.is_dir() {
                return Err(error);
            }
            Ok(false)
        }
        Err(link_err) => {
            let _ = std::fs::remove_file(&staging);
            if path.is_dir() {
                return Err(link_err);
            }
            if path.exists() {
                return Ok(false);
            }
            // Fallback for filesystems that do not support hard links (e.g. FAT32/FUSE).
            let mut open_opts = std::fs::OpenOptions::new();
            open_opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                open_opts.mode(0o600);
            }
            match open_opts.open(path) {
                Ok(mut file) => {
                    if let Err(write_err) =
                        file.write_all(bytes).and_then(|()| file.sync_all())
                    {
                        let _ = std::fs::remove_file(path);
                        return Err(write_err);
                    }
                    restrict_owner_read_write(path);
                    Ok(true)
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if path.is_dir() {
                        Err(error)
                    } else {
                        Ok(false)
                    }
                }
                Err(_) => Err(link_err),
            }
        }
    }
}

/// Before older installs overwrite `<data_root>/host-identity.json` with
/// `{"host_id": "..."}`, preserve any legacy Ed25519 E2EE keypair stored there
/// into `<data_root>/host-e2ee-identity.json` so pinned client keys survive.
///
/// Propagates any non-`NotFound` read error or migration write failure so callers
/// never overwrite `host-identity.json` if the legacy keypair was not safely preserved.
pub(super) fn migrate_legacy_e2ee_keypair_if_present(host_identity_file: &Path) -> std::io::Result<()> {
    if host_identity_file.file_name().and_then(|n| n.to_str()) != Some("host-identity.json") {
        return Ok(());
    }
    let Some(parent) = host_identity_file.parent() else {
        return Ok(());
    };
    let raw = match std::fs::read_to_string(host_identity_file) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !is_valid_e2ee_identity_json(&raw) {
        return Ok(());
    }
    let e2ee_path = host_e2ee_identity_path(parent);
    if has_valid_e2ee_identity_file(&e2ee_path) {
        return Ok(());
    }
    let created = write_bytes_create_new_atomic_synced(&e2ee_path, raw.as_bytes())?;
    if !created && !has_valid_e2ee_identity_file(&e2ee_path) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!(
                "refusing to overwrite {} because {} already exists without a valid E2EE keypair",
                host_identity_file.display(),
                e2ee_path.display()
            ),
        ));
    }
    Ok(())
}

pub(super) fn write_host_id_file_atomic(path: &Path, host_id: &str) -> std::io::Result<String> {
    migrate_legacy_e2ee_keypair_if_present(path)?;
    let encoded = serde_json::to_vec_pretty(&serde_json::json!({ "host_id": host_id }))
        .map_err(std::io::Error::other)?;
    match write_bytes_atomic_synced(path, &encoded) {
        Ok(()) => Ok(host_id.to_string()),
        Err(_) if path.exists() => {
            if let Some(existing) = read_host_id_file(path) {
                return Ok(existing);
            }
            Err(std::io::Error::other(format!(
                "failed to replace host identity file {}",
                path.display()
            )))
        }
        Err(error) => Err(error),
    }
}

pub(super) fn mirror_host_id_to_data_root(data_root: &Path, host_id: &str) {
    let local_path = host_identity_path(data_root);
    if read_host_id_file(&local_path).as_deref() == Some(host_id) {
        return;
    }
    let _ = write_host_id_file_atomic(&local_path, host_id);
}

/// Stable Host identity for the given data directory.
///
/// Desktop and `dimo-server` must persist this next to the database so pairing
/// and capabilities keep the same identity across restarts and Host family
/// processes.
pub fn load_or_create_host_id(data_root: &Path) -> std::io::Result<String> {
    let path = host_identity_path(data_root);
    if let Some(existing) = read_host_id_file(&path) {
        return Ok(existing);
    }
    let host_id = uuid::Uuid::new_v4().to_string();
    write_host_id_file_atomic(&path, &host_id)
}

/// Load or create the single machine-stable `host_id`, adopting any historical
/// persisted ID from `data_root` or `legacy_dirs` before minting a new UUID.
pub fn load_or_create_host_id_with_stable_store(
    data_root: &Path,
    stable_path: &Path,
    legacy_dirs: &[PathBuf],
) -> std::io::Result<String> {
    if let Some(existing) = read_host_id_file(stable_path) {
        mirror_host_id_to_data_root(data_root, &existing);
        return Ok(existing);
    }

    let local_path = host_identity_path(data_root);
    if let Some(existing) = read_host_id_file(&local_path) {
        let persisted = write_host_id_file_atomic(stable_path, &existing)?;
        if persisted != existing {
            mirror_host_id_to_data_root(data_root, &persisted);
        }
        return Ok(persisted);
    }

    for legacy_dir in legacy_dirs {
        if legacy_dir == data_root {
            continue;
        }
        if let Some(existing) = read_host_id_file(&host_identity_path(legacy_dir)) {
            let persisted = write_host_id_file_atomic(stable_path, &existing)?;
            mirror_host_id_to_data_root(data_root, &persisted);
            return Ok(persisted);
        }
    }

    let minted = uuid::Uuid::new_v4().to_string();
    let persisted = write_host_id_file_atomic(stable_path, &minted)?;
    mirror_host_id_to_data_root(data_root, &persisted);
    Ok(persisted)
}

/// Machine-stable local Host identity used by `dimo-server` and desktop services.
///
/// Reuses the OS config directory store (`stable_host_identity_path`) and adopts
/// any pre-existing `host-identity.json` from `data_root` or standard install
/// directories so switching ports, dev/release modes, or re-logging in never
/// creates duplicate Local Hosts.
pub fn load_or_create_local_host_id(data_root: &Path) -> std::io::Result<String> {
    let stable_path = stable_host_identity_path();
    let legacy_dirs = [
        release_default_data_dir(),
        legacy_roaming_data_dir(),
        pre_rename_data_dir(),
    ];
    load_or_create_host_id_with_stable_store(data_root, &stable_path, &legacy_dirs)
}

/// Deterministic SHA-256 hex digest for machine-level fingerprint seeds.
pub fn hash_machine_fingerprint(seed: &str) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(b"dimo-machine-v1:");
    hasher.update(seed.trim().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

pub(super) fn read_os_machine_id() -> Option<String> {
    static CACHED: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    CACHED
        .get_or_init(|| {
            #[cfg(windows)]
            {
                use winreg::{
                    RegKey,
                    enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY},
                };

                let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
                let key = hklm
                    .open_subkey_with_flags(
                        "SOFTWARE\\Microsoft\\Cryptography",
                        KEY_READ | KEY_WOW64_64KEY,
                    )
                    .or_else(|_| hklm.open_subkey("SOFTWARE\\Microsoft\\Cryptography"))
                    .ok()?;
                let guid: String = key.get_value("MachineGuid").ok()?;
                let trimmed = guid.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_ascii_lowercase())
            }
            #[cfg(target_os = "linux")]
            {
                for candidate in [
                    "/etc/machine-id",
                    "/var/lib/dbus/machine-id",
                    "/sys/class/dmi/id/product_uuid",
                ] {
                    if let Ok(raw) = std::fs::read_to_string(candidate) {
                        let trimmed = raw.trim();
                        if !trimmed.is_empty() {
                            return Some(trimmed.to_ascii_lowercase());
                        }
                    }
                }
                None
            }
            #[cfg(target_os = "macos")]
            {
                let output = std::process::Command::new("ioreg")
                    .args(["-rd1", "-c", "IOPlatformExpertDevice"])
                    .output()
                    .ok()?;
                if !output.status.success() {
                    return None;
                }
                let stdout = String::from_utf8_lossy(&output.stdout);
                for line in stdout.lines() {
                    if let Some((_, rest)) = line.split_once("IOPlatformUUID") {
                        let uuid = rest
                            .trim()
                            .trim_start_matches('=')
                            .trim()
                            .trim_matches('"')
                            .trim();
                        if !uuid.is_empty() {
                            return Some(uuid.to_ascii_lowercase());
                        }
                    }
                }
                None
            }
            #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
            {
                None
            }
        })
        .clone()
}

/// Stable machine-level SHA-256 fingerprint (independent of listening port).
///
/// Prefers the OS machine/hardware UUID and falls back to the persistent
/// `host_id` when the OS identifier is unavailable.
pub fn machine_fingerprint(fallback_host_id: Option<&str>) -> String {
    if let Some(machine_id) = read_os_machine_id() {
        return hash_machine_fingerprint(&format!("os:{machine_id}"));
    }
    if let Some(host_id) = fallback_host_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return hash_machine_fingerprint(&format!("host:{host_id}"));
    }
    if let Ok(host_id) = load_or_create_local_host_id(&host_data_dir()) {
        return hash_machine_fingerprint(&format!("host:{host_id}"));
    }
    hash_machine_fingerprint("host:unknown")
}

pub(super) fn restrict_owner_read_write(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

