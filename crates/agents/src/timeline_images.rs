//! Content-addressed spill for timeline image bytes.
//!
//! The folded transcript keeps the original payload. The outbound timeline row
//! replaces those bytes with `dimo-image:{sha256}` so the renderer never holds
//! the bitmap until a visible, expanded image asks for that one hash.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::conversation::{ContentBlock, ImageData};

pub const TIMELINE_IMAGE_URI_PREFIX: &str = "dimo-image:";
pub const DEFAULT_TIMELINE_IMAGE_MAX_BYTES: u64 = 200 * 1024 * 1024; // 200 MiB
pub const DEFAULT_TIMELINE_IMAGE_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60); // 30 days
const AUTO_GC_MIN_INTERVAL_SECS: u64 = 10 * 60; // 10 minutes
static LAST_AUTO_GC_EPOCH_SECS: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineImageGcPolicy {
    pub max_bytes: u64,
    pub max_age: Duration,
}

impl Default for TimelineImageGcPolicy {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_TIMELINE_IMAGE_MAX_BYTES,
            max_age: DEFAULT_TIMELINE_IMAGE_MAX_AGE,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TimelineImageGcReport {
    pub scanned_entries: usize,
    pub removed_expired: usize,
    pub removed_for_budget: usize,
    pub removed_orphan_sidecars: usize,
    pub reclaimed_bytes: u64,
    pub remaining_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineImageBytes {
    pub mime_type: String,
    pub data_base64: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug)]
pub enum TimelineImageError {
    InvalidHash,
    NotFound,
    Io(io::Error),
}

impl std::fmt::Display for TimelineImageError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidHash => write!(formatter, "invalid timeline image hash"),
            Self::NotFound => write!(formatter, "timeline image not found"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for TimelineImageError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ImageSidecar {
    mime_type: String,
    width: Option<u32>,
    height: Option<u32>,
}

pub fn externalize_image_data_in(image: &mut ImageData, dir: &Path) {
    if image.data.is_empty() {
        return;
    }
    let bytes = decode_payload(&image.data);
    if (image.width.is_none() || image.height.is_none())
        && let Some((width, height)) = image_dimensions(&bytes)
    {
        if image.width.is_none() {
            image.width = Some(width);
        }
        if image.height.is_none() {
            image.height = Some(height);
        }
    }
    let hash = hex_encode(&Sha256::digest(&bytes));
    let _ = write_once(
        dir,
        &hash,
        &bytes,
        &image.mime_type,
        image.width,
        image.height,
    );
    maybe_gc_timeline_images_in(dir);
    image.data.clear();
    image.uri = Some(format!("{TIMELINE_IMAGE_URI_PREFIX}{hash}"));
}

pub fn spill_content_block(block: &mut ContentBlock) {
    spill_content_block_in(block, &default_timeline_image_dir());
}

pub fn spill_content_block_in(block: &mut ContentBlock, dir: &Path) {
    match block {
        ContentBlock::Image {
            data,
            mime_type,
            uri,
            width,
            height,
        } => {
            let mut image = ImageData {
                data: std::mem::take(data),
                mime_type: mime_type.clone(),
                uri: uri.clone(),
                width: *width,
                height: *height,
            };
            externalize_image_data_in(&mut image, dir);
            *data = image.data;
            *uri = image.uri;
            *width = image.width;
            *height = image.height;
        }
        ContentBlock::ImageGeneration {
            image: Some(image), ..
        } => {
            externalize_image_data_in(image, dir);
        }
        ContentBlock::ToolUse { images, .. } => {
            for image in images {
                externalize_image_data_in(image, dir);
            }
        }
        _ => {}
    }
}

pub fn read_timeline_image(hash: &str) -> Result<TimelineImageBytes, TimelineImageError> {
    let primary = default_timeline_image_dir();
    let legacy = legacy_timeline_image_dirs(&primary);
    let fallback_refs: Vec<&Path> = legacy.iter().map(PathBuf::as_path).collect();
    read_timeline_image_with_fallbacks(&primary, &fallback_refs, hash)
}

/// Dual-read lookup: check `primary` first, then fall back to legacy directories
/// so persisted messages referencing images written before relocation remain readable.
pub fn read_timeline_image_with_fallbacks(
    primary: &Path,
    fallbacks: &[&Path],
    hash: &str,
) -> Result<TimelineImageBytes, TimelineImageError> {
    match read_timeline_image_in(primary, hash) {
        Ok(bytes) => return Ok(bytes),
        Err(TimelineImageError::InvalidHash) => return Err(TimelineImageError::InvalidHash),
        Err(TimelineImageError::NotFound | TimelineImageError::Io(_)) => {}
    }
    for dir in fallbacks {
        if *dir == primary {
            continue;
        }
        match read_timeline_image_in(dir, hash) {
            Ok(bytes) => return Ok(bytes),
            Err(TimelineImageError::InvalidHash) => return Err(TimelineImageError::InvalidHash),
            Err(TimelineImageError::NotFound | TimelineImageError::Io(_)) => {}
        }
    }
    Err(TimelineImageError::NotFound)
}

pub fn read_timeline_image_in(
    dir: &Path,
    hash: &str,
) -> Result<TimelineImageBytes, TimelineImageError> {
    let hash = hash.trim().to_ascii_lowercase();
    if !is_sha256_hex(&hash) {
        return Err(TimelineImageError::InvalidHash);
    }
    let dir = dir
        .canonicalize()
        .map_err(|_| TimelineImageError::NotFound)?;
    let path = dir.join(format!("{hash}.bin"));
    let file = path
        .canonicalize()
        .map_err(|_| TimelineImageError::NotFound)?;
    if !file.starts_with(&dir) {
        return Err(TimelineImageError::InvalidHash);
    }
    let bytes = fs::read(&file).map_err(TimelineImageError::Io)?;
    touch_mtime_best_effort(&file);
    let sidecar = fs::read(dir.join(format!("{hash}.json")))
        .ok()
        .and_then(|raw| serde_json::from_slice::<ImageSidecar>(&raw).ok())
        .unwrap_or(ImageSidecar {
            mime_type: "application/octet-stream".to_string(),
            width: None,
            height: None,
        });
    Ok(TimelineImageBytes {
        mime_type: sidecar.mime_type,
        data_base64: STANDARD.encode(bytes),
        width: sidecar.width,
        height: sidecar.height,
    })
}

pub fn default_timeline_image_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DIMO_TIMELINE_IMAGE_DIR") {
        return PathBuf::from(dir);
    }
    #[cfg(test)]
    {
        std::env::temp_dir().join("dimo-timeline-images-test")
    }
    #[cfg(not(test))]
    {
        workspace_utils::assets::asset_dir().join("timeline-images")
    }
}

fn legacy_timeline_image_dirs(primary: &Path) -> Vec<PathBuf> {
    let mut dirs_out = Vec::new();
    let mut push_unique = |candidate: PathBuf| {
        if candidate != primary && !dirs_out.contains(&candidate) {
            dirs_out.push(candidate);
        }
    };
    if let Some(local) = dirs::data_local_dir() {
        push_unique(local.join("dimo").join("timeline-images"));
    }
    let temp = workspace_utils::path::get_dimo_temp_dir();
    push_unique(temp.join("dimo").join("timeline-images"));
    push_unique(temp.join("timeline-images"));
    dirs_out
}

fn touch_mtime_best_effort(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Evict expired and over-budget timeline images (LRU by modification time)
/// in the canonical timeline-images directory.
pub fn gc_default_timeline_images(
    policy: TimelineImageGcPolicy,
) -> io::Result<TimelineImageGcReport> {
    gc_timeline_images_in(&default_timeline_image_dir(), policy, SystemTime::now())
}

/// Bounded age + LRU size garbage collection for spilled timeline images in `dir`.
pub fn gc_timeline_images_in(
    dir: &Path,
    policy: TimelineImageGcPolicy,
    now: SystemTime,
) -> io::Result<TimelineImageGcReport> {
    let mut report = TimelineImageGcReport::default();
    if !dir.exists() {
        return Ok(report);
    }

    struct Entry {
        hash: String,
        bin_path: PathBuf,
        json_path: PathBuf,
        bytes: u64,
        mtime: SystemTime,
    }

    let mut bin_entries = Vec::new();
    let mut bin_hashes = HashSet::new();
    let mut json_candidates = Vec::new();

    for dir_entry in fs::read_dir(dir)? {
        let Ok(dir_entry) = dir_entry else {
            continue;
        };
        let path = dir_entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(hash) = name.strip_suffix(".bin")
            && is_sha256_hex(hash)
        {
            let Ok(meta) = dir_entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let json_path = dir.join(format!("{hash}.json"));
            let json_bytes = fs::metadata(&json_path).map(|m| m.len()).unwrap_or(0);
            let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
            bin_hashes.insert(hash.to_string());
            bin_entries.push(Entry {
                hash: hash.to_string(),
                bin_path: path,
                json_path,
                bytes: meta.len().saturating_add(json_bytes),
                mtime,
            });
        } else if let Some(hash) = name.strip_suffix(".json")
            && is_sha256_hex(hash)
        {
            json_candidates.push((hash.to_string(), path));
        }
    }

    // Remove orphaned `.json` sidecars whose `.bin` payload is gone.
    for (hash, json_path) in json_candidates {
        if !bin_hashes.contains(&hash) {
            let bytes = fs::metadata(&json_path).map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(&json_path).is_ok() {
                report.removed_orphan_sidecars += 1;
                report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(bytes);
            }
        }
    }

    report.scanned_entries = bin_entries.len();

    // Phase 1: Age-based TTL expiration.
    let cutoff = now.checked_sub(policy.max_age).unwrap_or(UNIX_EPOCH);
    let mut survivors = Vec::with_capacity(bin_entries.len());
    let mut total_bytes = 0_u64;

    for entry in bin_entries {
        if entry.mtime < cutoff {
            let _ = fs::remove_file(&entry.bin_path);
            let _ = fs::remove_file(&entry.json_path);
            report.removed_expired += 1;
            report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(entry.bytes);
        } else {
            total_bytes = total_bytes.saturating_add(entry.bytes);
            survivors.push(entry);
        }
    }

    // Phase 2: LRU size-budget eviction (oldest mtime first).
    if total_bytes > policy.max_bytes {
        survivors.sort_by(|a, b| a.mtime.cmp(&b.mtime).then_with(|| a.hash.cmp(&b.hash)));
        for entry in survivors {
            if total_bytes <= policy.max_bytes {
                break;
            }
            let _ = fs::remove_file(&entry.bin_path);
            let _ = fs::remove_file(&entry.json_path);
            total_bytes = total_bytes.saturating_sub(entry.bytes);
            report.removed_for_budget += 1;
            report.reclaimed_bytes = report.reclaimed_bytes.saturating_add(entry.bytes);
        }
    }

    report.remaining_bytes = total_bytes;
    Ok(report)
}

fn maybe_gc_timeline_images_in(dir: &Path) {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let prev = LAST_AUTO_GC_EPOCH_SECS.load(Ordering::Relaxed);
    if now_secs.saturating_sub(prev) < AUTO_GC_MIN_INTERVAL_SECS {
        return;
    }
    if LAST_AUTO_GC_EPOCH_SECS
        .compare_exchange(prev, now_secs, Ordering::AcqRel, Ordering::Relaxed)
        .is_ok()
    {
        let _ = gc_timeline_images_in(dir, TimelineImageGcPolicy::default(), SystemTime::now());
    }
}

fn decode_payload(data: &str) -> Vec<u8> {
    let trimmed = data.trim();
    if let Ok(bytes) = STANDARD.decode(trimmed) {
        return bytes;
    }
    if let Ok(bytes) = STANDARD_NO_PAD.decode(trimmed) {
        return bytes;
    }
    trimmed.as_bytes().to_vec()
}

fn write_once(
    dir: &Path,
    hash: &str,
    bytes: &[u8],
    mime_type: &str,
    width: Option<u32>,
    height: Option<u32>,
) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let bin = dir.join(format!("{hash}.bin"));
    if bin.exists() {
        return Ok(());
    }
    fs::write(&bin, bytes)?;
    let sidecar = ImageSidecar {
        mime_type: mime_type.to_string(),
        width,
        height,
    };
    if let Ok(raw) = serde_json::to_vec(&sidecar) {
        fs::write(dir.join(format!("{hash}.json")), raw)?;
    }
    Ok(())
}

fn is_sha256_hex(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return Some((width, height));
    }
    jpeg_dimensions(bytes)
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut index = 2;
    while index + 1 < bytes.len() {
        if bytes[index] != 0xFF {
            index += 1;
            continue;
        }
        while index < bytes.len() && bytes[index] == 0xFF {
            index += 1;
        }
        if index >= bytes.len() {
            return None;
        }
        let marker = bytes[index];
        index += 1;
        if marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if index + 1 >= bytes.len() {
            return None;
        }
        let len = u16::from_be_bytes([bytes[index], bytes[index + 1]]) as usize;
        if len < 2 || index + len > bytes.len() {
            return None;
        }
        let sof = matches!(
            marker,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        );
        if sof && len >= 7 {
            let height = u16::from_be_bytes([bytes[index + 3], bytes[index + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]) as u32;
            return Some((width, height));
        }
        index += len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spilled_image_roundtrips_by_hash_and_rejects_escapes() {
        let dir =
            std::env::temp_dir().join(format!("dimo-timeline-image-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut image = ImageData {
            data: "AAAA".to_string(),
            mime_type: "image/png".to_string(),
            uri: Some("assets/logo.png".to_string()),
            width: None,
            height: None,
        };
        externalize_image_data_in(&mut image, &dir);
        assert!(image.data.is_empty());
        let hash = image
            .uri
            .as_deref()
            .and_then(|uri| uri.strip_prefix(TIMELINE_IMAGE_URI_PREFIX))
            .expect("content address");
        assert_eq!(hash.len(), 64);
        let loaded = read_timeline_image_in(&dir, hash).expect("read");
        assert_eq!(loaded.data_base64, "AAAA");
        assert_eq!(loaded.mime_type, "image/png");
        assert!(read_timeline_image_in(&dir, "../secret").is_err());
        assert!(read_timeline_image_in(&dir, &format!("..\\{hash}")).is_err());
        assert!(read_timeline_image_in(&dir, "not-a-hash").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn png_dimensions_are_recorded_without_keeping_bytes() {
        let dir =
            std::env::temp_dir().join(format!("dimo-timeline-image-png-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut bytes = vec![0u8; 24];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes[12..16].copy_from_slice(b"IHDR");
        bytes[16..20].copy_from_slice(&32u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&16u32.to_be_bytes());
        let mut image = ImageData {
            data: STANDARD.encode(&bytes),
            mime_type: "image/png".to_string(),
            uri: None,
            width: None,
            height: None,
        };
        externalize_image_data_in(&mut image, &dir);
        assert_eq!(image.width, Some(32));
        assert_eq!(image.height, Some(16));
        assert!(image.data.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_data_keeps_an_existing_uri() {
        let dir =
            std::env::temp_dir().join(format!("dimo-timeline-image-empty-{}", std::process::id()));
        let mut image = ImageData {
            data: String::new(),
            mime_type: "image/png".to_string(),
            uri: Some(".vibe-images/shot.png".to_string()),
            width: None,
            height: None,
        };
        externalize_image_data_in(&mut image, &dir);
        assert_eq!(image.uri.as_deref(), Some(".vibe-images/shot.png"));
    }

    #[test]
    fn dual_read_falls_back_to_legacy_directory() {
        let primary = tempfile::tempdir().expect("primary dir");
        let legacy = tempfile::tempdir().expect("legacy dir");

        let mut image = ImageData {
            data: STANDARD.encode(b"legacy-image-bytes"),
            mime_type: "image/png".to_string(),
            uri: None,
            width: None,
            height: None,
        };
        externalize_image_data_in(&mut image, legacy.path());
        let hash = image
            .uri
            .as_deref()
            .and_then(|uri| uri.strip_prefix(TIMELINE_IMAGE_URI_PREFIX))
            .expect("hash");

        // Primary dir does not have the file; dual-read must resolve it from legacy dir.
        assert!(read_timeline_image_in(primary.path(), hash).is_err());
        let loaded = read_timeline_image_with_fallbacks(primary.path(), &[legacy.path()], hash)
            .expect("dual-read fallback");
        assert_eq!(loaded.data_base64, STANDARD.encode(b"legacy-image-bytes"));
        assert_eq!(loaded.mime_type, "image/png");
    }

    #[test]
    fn gc_evicts_expired_over_budget_lru_and_orphan_sidecars() {
        let dir = tempfile::tempdir().expect("gc dir");
        let now = SystemTime::now();

        let spill = |payload: &[u8]| -> String {
            let mut img = ImageData {
                data: STANDARD.encode(payload),
                mime_type: "image/png".to_string(),
                uri: None,
                width: None,
                height: None,
            };
            externalize_image_data_in(&mut img, dir.path());
            img.uri
                .as_deref()
                .and_then(|u| u.strip_prefix(TIMELINE_IMAGE_URI_PREFIX))
                .expect("hash")
                .to_string()
        };

        let expired_hash = spill(&vec![1u8; 512]);
        let older_hash = spill(&vec![2u8; 512]);
        let newest_hash = spill(&vec![3u8; 512]);

        // Set explicit mtimes: expired (40 days ago), older (2 days ago), newest (now).
        let set_age = |hash: &str, secs_ago: u64| {
            let bin = dir.path().join(format!("{hash}.bin"));
            let ts = now - Duration::from_secs(secs_ago);
            fs::OpenOptions::new()
                .write(true)
                .open(&bin)
                .expect("open bin")
                .set_modified(ts)
                .expect("set mtime");
        };
        set_age(&expired_hash, 40 * 24 * 3600);
        set_age(&older_hash, 2 * 24 * 3600);
        set_age(&newest_hash, 10);

        // Add an orphaned .json sidecar with a valid sha256 hex filename.
        let orphan_hash = "0".repeat(64);
        fs::write(
            dir.path().join(format!("{orphan_hash}.json")),
            br#"{"mime_type":"image/png","width":null,"height":null}"#,
        )
        .expect("write orphan sidecar");

        // Budget allows only 1 remaining entry (~560 bytes), max_age = 30 days.
        let policy = TimelineImageGcPolicy {
            max_bytes: 700,
            max_age: Duration::from_secs(30 * 24 * 3600),
        };
        let report = gc_timeline_images_in(dir.path(), policy, now).expect("gc");
        assert_eq!(report.scanned_entries, 3);
        assert_eq!(report.removed_expired, 1);
        assert_eq!(report.removed_for_budget, 1);
        assert_eq!(report.removed_orphan_sidecars, 1);
        assert!(report.remaining_bytes <= policy.max_bytes);

        assert!(read_timeline_image_in(dir.path(), &expired_hash).is_err());
        assert!(read_timeline_image_in(dir.path(), &older_hash).is_err());
        assert!(read_timeline_image_in(dir.path(), &newest_hash).is_ok());
        assert!(!dir.path().join(format!("{orphan_hash}.json")).exists());
    }
}
