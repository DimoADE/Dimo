use std::{path::Path, time::Duration};

use agents::managed_toolchain::{
    MANAGED_NODE_VERSION, ManagedNodeArtifact, managed_node_artifact,
};
use futures::StreamExt;
use regex::Regex;
use sha2::{Digest, Sha256};
use tokio::{fs::File, io::AsyncWriteExt};
use tokio_util::sync::CancellationToken;

pub const GITHUB_REPO: &str = "DimoADE/Dimo";
pub const MIN_GLIBC_MAJOR: u32 = 2;
pub const MIN_GLIBC_MINOR: u32 = 34;

pub const DEFAULT_MIRRORS: &[&str] = &[
    "https://ghfast.top/",
    "https://ghproxy.net/",
    "https://mirror.ghproxy.com/",
];

pub fn glibc_too_old(version: &str) -> bool {
    let Ok(re) = Regex::new(r"(\d+)\.(\d+)") else {
        return false;
    };
    let Some(caps) = re.captures(version) else {
        return false;
    };
    let major = caps
        .get(1)
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .unwrap_or(0);
    let minor = caps
        .get(2)
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .unwrap_or(0);
    major < MIN_GLIBC_MAJOR || (major == MIN_GLIBC_MAJOR && minor < MIN_GLIBC_MINOR)
}

pub fn release_urls(canonical: &str) -> Vec<String> {
    let source = canonical.trim();
    if source.is_empty() {
        return Vec::new();
    }
    let extra: Vec<String> = std::env::var("DIMO_DOWNLOAD_MIRRORS")
        .unwrap_or_default()
        .split_whitespace()
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect();
    let prefixes: Vec<String> = if extra.is_empty() {
        DEFAULT_MIRRORS.iter().map(|s| (*s).to_string()).collect()
    } else {
        extra
    };
    let mut urls = Vec::with_capacity(1 + prefixes.len());
    urls.push(source.to_string());
    for prefix in prefixes {
        let base = if prefix.ends_with('/') {
            prefix
        } else {
            format!("{prefix}/")
        };
        urls.push(format!("{base}{source}"));
    }
    urls
}

pub fn platform_from_probe(os: &str, arch: &str) -> Result<String, String> {
    let os = os.trim().to_ascii_lowercase();
    let arch_raw = arch.trim().to_ascii_lowercase();
    let arch = match arch_raw.as_str() {
        "amd64" => "x86_64",
        "arm64" => "aarch64",
        other => other,
    };
    let platform = format!("{os}-{arch}");
    match platform.as_str() {
        "linux-x86_64" | "linux-aarch64" | "darwin-aarch64" | "windows-x86_64"
        | "windows-aarch64" => Ok(platform),
        _ => Err(format!(
            "unsupported remote platform: {}",
            if platform == "-" {
                "(empty)"
            } else {
                &platform
            }
        )),
    }
}

pub fn normalize_tag(tag: &str) -> String {
    let value = tag.trim();
    if value.is_empty() {
        return String::new();
    }
    if value.starts_with('v') {
        value.to_string()
    } else {
        format!("v{value}")
    }
}

pub fn tag_from_release_url(value: &str) -> Option<String> {
    let re = Regex::new(r"/releases/tag/(v?[A-Za-z0-9._-]+)").ok()?;
    let matched = re.captures(value)?.get(1)?.as_str();
    let tag = normalize_tag(matched);
    (!tag.is_empty()).then_some(tag)
}

pub fn node_artifact(platform: &str) -> Option<ManagedNodeArtifact> {
    managed_node_artifact(platform)
}

pub fn node_version() -> &'static str {
    MANAGED_NODE_VERSION
}

pub fn node_archive_name(platform: &str) -> Result<String, String> {
    let artifact = node_artifact(platform).ok_or_else(|| {
        format!(
            "unsupported Node.js platform: {}",
            if platform.is_empty() {
                "(empty)"
            } else {
                platform
            }
        )
    })?;
    Ok(format!(
        "node-v{}-{}.{}",
        MANAGED_NODE_VERSION, artifact.target, artifact.extension
    ))
}

pub fn node_download_urls(platform: &str) -> Result<Vec<String>, String> {
    let name = node_archive_name(platform)?;
    let version = MANAGED_NODE_VERSION;
    Ok(vec![
        format!("https://nodejs.org/dist/v{version}/{name}"),
        format!("https://npmmirror.com/mirrors/node/v{version}/{name}"),
        format!("https://cdn.npmmirror.com/binaries/node/v{version}/{name}"),
    ])
}

pub async fn resolve_latest_tag(
    client: &reqwest::Client,
    repo: &str,
    cancel: &CancellationToken,
) -> Result<String, String> {
    if let Ok(pinned) = std::env::var("DIMO_VERSION") {
        let normalized = normalize_tag(&pinned);
        if !normalized.is_empty() {
            return Ok(normalized);
        }
    }
    let pages = [
        format!("https://github.com/{repo}/releases/latest"),
        format!("https://api.github.com/repos/{repo}/releases/latest"),
    ];
    let mut errors = Vec::new();
    for canonical in pages {
        for url in release_urls(&canonical) {
            if cancel.is_cancelled() {
                return Err("cancelled".to_string());
            }
            match fetch_tag(client, &url, cancel).await {
                Ok(tag) => return Ok(tag),
                Err(error) => errors.push(format!("{url}: {error}")),
            }
        }
    }
    Err(format!(
        "could not resolve the latest release\n{}",
        errors.join("\n")
    ))
}

async fn fetch_tag(
    client: &reqwest::Client,
    url: &str,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let response = tokio::select! {
        _ = cancel.cancelled() => return Err("cancelled".to_string()),
        res = client
            .get(url)
            .header(reqwest::header::USER_AGENT, "Mozilla/5.0 (compatible; dimo-remote-ssh)")
            .header(reqwest::header::ACCEPT, "text/html,application/json;q=0.9,*/*;q=0.8")
            .timeout(Duration::from_secs(20))
            .send() => res.map_err(|error| error.to_string())?,
    };
    if let Some(location) = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        && let Some(tag) = tag_from_release_url(location)
    {
        return Ok(tag);
    }
    if let Some(tag) = tag_from_release_url(response.url().as_str()) {
        return Ok(tag);
    }
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    let body = tokio::select! {
        _ = cancel.cancelled() => return Err("cancelled".to_string()),
        text = response.text() => text.map_err(|error| error.to_string())?,
    };
    if let Some(tag) = tag_from_release_url(&body) {
        return Ok(tag);
    }
    if let Ok(payload) = serde_json::from_str::<serde_json::Value>(&body)
        && let Some(raw) = payload
            .get("tag_name")
            .or_else(|| payload.get("tag"))
            .and_then(serde_json::Value::as_str)
    {
        let tag = normalize_tag(raw);
        if !tag.is_empty() {
            return Ok(tag);
        }
    }
    Err("latest release had no tag".to_string())
}

pub async fn download_first_ok<F>(
    client: &reqwest::Client,
    canonical: &str,
    dest: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
    on_chunk: &mut F,
) -> Result<String, String>
where
    F: FnMut(&str, &str),
{
    let urls = release_urls(canonical);
    download_first_ok_urls(client, &urls, dest, timeout, cancel, on_chunk).await
}

pub async fn download_first_ok_urls<F>(
    client: &reqwest::Client,
    urls: &[String],
    dest: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
    on_chunk: &mut F,
) -> Result<String, String>
where
    F: FnMut(&str, &str),
{
    let mut errors = Vec::new();
    for url in urls {
        if cancel.is_cancelled() {
            return Err("cancelled".to_string());
        }
        match download_to_file(client, url, dest, timeout, cancel, on_chunk).await {
            Ok(_) => return Ok(url.clone()),
            Err(error) => {
                if error == "cancelled" {
                    return Err(error);
                }
                on_chunk("stderr", &format!("download failed: {error}\n"));
                errors.push(format!("{url}: {error}"));
            }
        }
    }
    Err(format!(
        "could not download {}\n{}",
        urls.first().map(String::as_str).unwrap_or("(empty)"),
        errors.join("\n")
    ))
}

async fn download_to_file<F>(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    timeout: Duration,
    cancel: &CancellationToken,
    on_chunk: &mut F,
) -> Result<u64, String>
where
    F: FnMut(&str, &str),
{
    let stall_timeout = Duration::from_secs(15);
    on_chunk("stdout", &format!("GET {url}\n"));
    let deadline = tokio::time::Instant::now() + timeout;
    let response = tokio::select! {
        _ = cancel.cancelled() => return Err("cancelled".to_string()),
        res = tokio::time::timeout_at(
            deadline,
            client
                .get(url)
                .header(reqwest::header::USER_AGENT, "dimo-remote-ssh")
                .send()
        ) => {
            res.map_err(|_| format!("download timed out from {url}"))?
                .map_err(|error| error.to_string())?
        }
    };
    if !response.status().is_success() {
        return Err(format!("HTTP {} from {url}", response.status().as_u16()));
    }
    let mut file = File::create(dest)
        .await
        .map_err(|error| error.to_string())?;
    let mut stream = response.bytes_stream();
    let mut written: u64 = 0;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(format!("download timed out from {url}"));
        }
        let step_wait = remaining.min(stall_timeout);
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err("cancelled".to_string()),
            item = tokio::time::timeout(step_wait, stream.next()) => {
                item.map_err(|_| format!("download stalled from {url}"))?
            }
        };
        let Some(chunk_res) = next else {
            break;
        };
        let chunk = chunk_res.map_err(|error| error.to_string())?;
        file.write_all(&chunk)
            .await
            .map_err(|error| error.to_string())?;
        written += chunk.len() as u64;
    }
    file.flush().await.map_err(|error| error.to_string())?;
    if written == 0 {
        return Err(format!("empty download from {url}"));
    }
    on_chunk("stdout", &format!("downloaded {written} bytes\n"));
    Ok(written)
}

pub async fn verify_file_sha256(file_path: &Path, expected: &str) -> Result<(), String> {
    let bytes = tokio::fs::read(file_path)
        .await
        .map_err(|error| error.to_string())?;
    let actual = hex_sha256(&bytes);
    let expected_lower = expected.trim().to_ascii_lowercase();
    if actual != expected_lower {
        return Err(format!(
            "checksum mismatch for {}: expected {expected_lower}, got {actual}",
            file_path.display()
        ));
    }
    Ok(())
}

pub async fn verify_sidecar(archive_path: &Path, sidecar_path: &Path) -> Result<(), String> {
    let sidecar = tokio::fs::read_to_string(sidecar_path)
        .await
        .map_err(|error| error.to_string())?;
    let expected = sidecar
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if expected.is_empty() {
        return Err("published checksum file was empty".to_string());
    }
    verify_file_sha256(archive_path, &expected).await
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}
