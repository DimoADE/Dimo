use std::{net::IpAddr, path::PathBuf, time::Duration};

use regex::Regex;
use tokio_util::sync::CancellationToken;
use url::Url;
use uuid::Uuid;

use super::{
    download::{
        GITHUB_REPO, download_first_ok, download_first_ok_urls, glibc_too_old, node_archive_name,
        node_artifact, node_download_urls, node_version, platform_from_probe, resolve_latest_tag,
        verify_file_sha256, verify_sidecar,
    },
    transport::{DEFAULT_REMOTE_PORT, SshSession},
};

pub const LOG_CAP: usize = 300;
pub const LINE_CAP: usize = 400;
pub const STEP_IDS: &[&str] = &[
    "probe", "install", "start", "tunnel", "pair", "save", "connect",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProbeResult {
    pub os: String,
    pub arch: String,
    pub glibc: String,
    pub exe: String,
    pub exec_start: String,
    pub node: String,
    pub npm: String,
    pub has_node: bool,
    pub running: bool,
    pub installed: bool,
    pub reuse_existing: bool,
}

pub fn sanitize_remote_output(text: &str) -> Vec<String> {
    let csi = Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").expect("csi regex");
    let osc = Regex::new(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)").expect("osc regex");
    let csi_stripped = csi.replace_all(text, "");
    let stripped = osc.replace_all(&csi_stripped, "");
    stripped
        .split(['\n', '\r'])
        .map(|line| {
            line.chars()
                .filter(|&ch| {
                    let code = ch as u32;
                    !(code <= 0x08 || code == 0x0b || code == 0x0c || (0x0e..=0x1f).contains(&code))
                })
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("#=#=#")
                && !line
                    .chars()
                    .all(|ch| ch.is_whitespace() || ch == '#' || ch == '=' || ch == '*')
        })
        .collect()
}

pub fn is_loopback_origin(origin: &str) -> bool {
    let lower = origin.to_ascii_lowercase();
    lower.contains("127.0.0.1") || lower.contains("localhost") || lower.contains("[::1]")
}

fn host_from_origin(origin: &str) -> String {
    let raw = if origin.contains("://") {
        origin.to_string()
    } else {
        format!("http://{origin}")
    };
    Url::parse(&raw)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .map(|host| {
            host.trim_start_matches('[')
                .trim_end_matches(']')
                .to_string()
        })
        .unwrap_or_default()
}

pub fn origin_allows_plaintext_http(origin: &str) -> bool {
    let value = origin.trim();
    if !value.to_ascii_lowercase().starts_with("http://") {
        return false;
    }
    if is_loopback_origin(value) {
        return true;
    }
    let host = host_from_origin(value).to_ascii_lowercase();
    if host.is_empty() {
        return false;
    }
    if host.ends_with(".local") {
        return true;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                let [a, b, _, _] = v4.octets();
                a == 10
                    || a == 127
                    || (a == 192 && b == 168)
                    || (a == 172 && (16..=31).contains(&b))
                    || (a == 169 && b == 254)
                    || (a == 100 && (64..=127).contains(&b))
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        };
    }
    false
}

pub fn connectable_origin(origin: &str) -> String {
    let value = origin.trim().trim_end_matches('/');
    if value.is_empty() {
        return String::new();
    }
    if value.to_ascii_lowercase().starts_with("https://") || origin_allows_plaintext_http(value) {
        return value.to_string();
    }
    String::new()
}

pub fn pick_durable_origin(addresses: &[String], ssh_host: &str, service_port: u16) -> String {
    for address in addresses {
        let value = address.trim().trim_end_matches('/');
        if !value.is_empty() && !is_loopback_origin(value) {
            return value.to_string();
        }
    }
    let host = ssh_host.trim();
    if !host.is_empty() && !is_loopback_origin(host) {
        return format!("http://{host}:{service_port}");
    }
    addresses
        .iter()
        .map(|item| item.trim().trim_end_matches('/'))
        .find(|item| !item.is_empty())
        .unwrap_or("")
        .to_string()
}

pub fn is_managed_install_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    if normalized.is_empty() {
        return false;
    }
    if normalized.contains("/.dimo/host-family/") {
        return true;
    }
    let lower = normalized.to_ascii_lowercase();
    lower.ends_with("/.local/bin/dimo")
        || lower.ends_with("/.local/bin/dimo.cmd")
        || lower.ends_with("/.local/bin/dimo.exe")
}

pub fn exec_start_path(raw: &str) -> String {
    let Ok(re) = Regex::new(r"(?:^|[;{\s])path=([^\s;]+)") else {
        return String::new();
    };
    re.captures(raw)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

pub fn should_reuse_remote_server(seen: &ProbeResult) -> bool {
    if seen.running {
        return true;
    }
    let exe = seen.exe.trim();
    let unit_parsed = exec_start_path(&seen.exec_start);
    let unit = if !unit_parsed.is_empty() {
        unit_parsed.as_str()
    } else {
        seen.exec_start.trim()
    };
    (!exe.is_empty() && !is_managed_install_path(exe))
        || (!unit.is_empty() && !is_managed_install_path(unit))
}

pub fn remote_probe_script() -> String {
    [
        "export PATH=\"$HOME/.local/bin:$PATH\"",
        "printf 'os=%s\\narch=%s\\n' \"$(uname -s | tr A-Z a-z)\" \"$(uname -m)\"",
        "printf 'glibc=%s\\n' \"$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $NF}')\"",
        "command -v dimo || true",
        "command -v dimo-server || true",
        "printf 'node=%s\\n' \"$(command -v node 2>/dev/null || true)\"",
        "printf 'npm=%s\\n' \"$(command -v npm 2>/dev/null || true)\"",
        "printf 'home=%s\\n' \"$HOME\"",
        "printf 'health=%s\\n' \"$(curl -fsS --max-time 2 http://127.0.0.1:17891/health 2>/dev/null || true)\"",
        "exe=\"\"",
        "if command -v pgrep >/dev/null 2>&1; then",
        "  pid=$(pgrep -n -x dimo-server 2>/dev/null || true)",
        "  if [ -n \"$pid\" ] && [ -r \"/proc/$pid/exe\" ]; then exe=$(readlink -f \"/proc/$pid/exe\" 2>/dev/null || true)",
        "  elif [ -n \"$pid\" ]; then exe=$(ps -ww -o args= -p \"$pid\" 2>/dev/null | awk '{print $1}')",
        "  fi",
        "fi",
        "printf 'exe=%s\\n' \"$exe\"",
        "execstart=\"\"",
        "if command -v systemctl >/dev/null 2>&1; then",
        "  execstart=$(systemctl show -p ExecStart --value dimo-server.service 2>/dev/null || true)",
        "  if [ -z \"$execstart\" ]; then execstart=$(systemctl --user show -p ExecStart --value dimo-server.service 2>/dev/null || true); fi",
        "fi",
        "printf 'execstart=%s\\n' \"$execstart\"",
    ]
    .join("\n")
}

pub fn parse_probe_output(output: &str) -> Result<ProbeResult, String> {
    let os = extract_token(output, r"os=(\S+)");
    let arch = extract_token(output, r"arch=(\S+)");
    let glibc = extract_token(output, r"glibc=(\S+)");
    if !glibc.is_empty() && glibc_too_old(&glibc) {
        return Err(format!(
            "GLIBC_{glibc} is too old; Linux Host needs glibc 2.34+ (Ubuntu 22.04 or RHEL 9)"
        ));
    }
    let health = extract_line_value(output, "health=");
    let exe = extract_line_value(output, "exe=");
    let exec_start = extract_line_value(output, "execstart=");
    let node = extract_line_value(output, "node=");
    let npm = extract_line_value(output, "npm=");
    let running = Regex::new(r#""status"\s*:\s*"ok""#).is_ok_and(|re| re.is_match(&health));
    let has_launcher = Regex::new(r"(?m)^/.+\bdimo\b").is_ok_and(|re| re.is_match(output))
        || output.contains("/dimo\n");
    let has_server = output.contains("dimo-server");
    let has_node = !node.is_empty() && !npm.is_empty();
    Ok(ProbeResult {
        os,
        arch,
        glibc,
        exe,
        exec_start,
        node,
        npm,
        has_node,
        running,
        installed: has_launcher || has_server || running,
        reuse_existing: false,
    })
}

fn extract_token(text: &str, pattern: &str) -> String {
    Regex::new(pattern)
        .ok()
        .and_then(|re| re.captures(text))
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

fn extract_line_value(text: &str, prefix: &str) -> String {
    text.lines()
        .find_map(|line| line.strip_prefix(prefix))
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

pub fn remote_unpack_script(archive_path: &str, tag: &str, platform: &str) -> String {
    let archive = archive_path.replace('\'', "'\\''");
    let safe_tag: String = tag
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .collect();
    let safe_platform: String = platform
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .collect();
    [
        "set -eu".to_string(),
        "export PATH=\"$HOME/.local/bin:$PATH\"".to_string(),
        format!("archive='{archive}'"),
        format!("tag='{safe_tag}'"),
        format!("platform='{safe_platform}'"),
        "family_root=\"$HOME/.dimo/host-family/$tag/$platform/family\"".to_string(),
        "TEMP=$(mktemp -d)".to_string(),
        "tar -xzf \"$archive\" -C \"$TEMP\"".to_string(),
        "unpacked=\"$TEMP/$platform\"".to_string(),
        "[ -f \"$unpacked/SHA256SUMS\" ] || unpacked=\"$TEMP\"".to_string(),
        "[ -f \"$unpacked/SHA256SUMS\" ] || { printf 'archive missing SHA256SUMS\\n' >&2; exit 1; }".to_string(),
        "rm -rf \"$family_root\"".to_string(),
        "mkdir -p \"$(dirname \"$family_root\")\"".to_string(),
        "mv \"$unpacked\" \"$family_root\"".to_string(),
        "chmod +x \"$family_root/dimo-server\" \"$family_root/dimo\" 2>/dev/null || true".to_string(),
        "mkdir -p \"$HOME/.local/bin\"".to_string(),
        "printf '#!/bin/sh\\nif [ $# -eq 0 ]; then exec \"%s/dimo-server\" serve; fi\\nexec \"%s/dimo-server\" \"$@\"\\n' \"$family_root\" \"$family_root\" > \"$HOME/.local/bin/dimo\"".to_string(),
        "chmod +x \"$HOME/.local/bin/dimo\"".to_string(),
        "rm -f \"$archive\"".to_string(),
        "printf 'installed\\n'".to_string(),
    ]
    .join("\n")
}

pub fn remote_unpack_node_script(archive_path: &str, platform: &str) -> Result<String, String> {
    let artifact = node_artifact(platform).ok_or_else(|| {
        format!(
            "cannot unpack Node.js for {}",
            if platform.is_empty() {
                "(empty)"
            } else {
                platform
            }
        )
    })?;
    if artifact.extension != "tar.gz" {
        return Err(format!("cannot unpack Node.js for {platform}"));
    }
    let archive = archive_path.replace('\'', "'\\''");
    let safe_platform: String = platform
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .collect();
    let version: String = node_version()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .collect();
    let target: String = artifact
        .target
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .collect();
    let prefix = format!("$HOME/.local/share/dimo/agent-tools/node/{version}/{safe_platform}");
    let bin = format!("{prefix}/node-v{version}-{target}/bin");
    Ok([
        "set -eu".to_string(),
        "export PATH=\"$HOME/.local/bin:$PATH\"".to_string(),
        format!("archive='{archive}'"),
        "TEMP=$(mktemp -d)".to_string(),
        "tar -xzf \"$archive\" -C \"$TEMP\"".to_string(),
        format!("root=\"{prefix}\""),
        "rm -rf \"$root\"".to_string(),
        "mkdir -p \"$(dirname \"$root\")\"".to_string(),
        "mv \"$TEMP\" \"$root\"".to_string(),
        format!("bin=\"{bin}\""),
        "[ -x \"$bin/node\" ] && [ -e \"$bin/npm\" ] || { printf 'Node.js archive missing node or npm\\n' >&2; exit 1; }".to_string(),
        "mkdir -p \"$HOME/.local/bin\"".to_string(),
        "write_shim() {".to_string(),
        "  name=$1".to_string(),
        "  printf '#!/bin/sh\\n# Dimo toolchain: %s\\nPATH=\"%s\":\"$PATH\"\\nexport PATH\\nexec \"%s/%s\" \"$@\"\\n' \"$name\" \"$bin\" \"$bin\" \"$name\" > \"$HOME/.local/bin/$name\"".to_string(),
        "  chmod +x \"$HOME/.local/bin/$name\"".to_string(),
        "}".to_string(),
        "write_shim node".to_string(),
        "write_shim npm".to_string(),
        "[ -e \"$bin/npx\" ] && write_shim npx || true".to_string(),
        "rm -f \"$archive\"".to_string(),
        "printf 'node-installed\\n'".to_string(),
    ]
    .join("\n"))
}

fn remote_print_addrs_lines() -> Vec<String> {
    vec![
        "print_addrs() {".to_string(),
        "  printf 'http://127.0.0.1:17891\\n'".to_string(),
        "  if command -v hostname >/dev/null 2>&1; then".to_string(),
        "    for ip in $(hostname -I 2>/dev/null); do".to_string(),
        "      printf 'http://%s:17891\\n' \"$ip\"".to_string(),
        "    done".to_string(),
        "  fi".to_string(),
        "  pub=$(curl -4 -fsS --max-time 3 https://api.ipify.org 2>/dev/null || true)".to_string(),
        "  if [ -n \"$pub\" ]; then printf 'http://%s:17891\\n' \"$pub\"; fi".to_string(),
        "}".to_string(),
    ]
}

fn remote_find_bin_lines() -> Vec<String> {
    vec![
        "bin=\"\"".to_string(),
        "if [ -x \"$HOME/.local/bin/dimo\" ]; then bin=\"$HOME/.local/bin/dimo\"".to_string(),
        "elif command -v dimo >/dev/null 2>&1; then bin=$(command -v dimo)".to_string(),
        "elif command -v dimo-server >/dev/null 2>&1; then bin=$(command -v dimo-server)"
            .to_string(),
        "else".to_string(),
        "  for candidate in \"$HOME/.dimo/host-family/\"*/*/family/dimo-server; do".to_string(),
        "    if [ -x \"$candidate\" ]; then bin=$candidate; break; fi".to_string(),
        "  done".to_string(),
        "fi".to_string(),
    ]
}

pub fn reuse_existing_start_script(data_dir: &str) -> String {
    let dir = data_dir.trim();
    let mut lines = vec![
        "set -eu".to_string(),
        "export PATH=\"$HOME/.local/bin:$PATH\"".to_string(),
    ];
    if !dir.is_empty() {
        lines.push(format!(
            "export DIMO_DATA_DIR='{}'",
            dir.replace('\'', "'\\''")
        ));
    }
    lines.extend(remote_print_addrs_lines());
    lines.extend([
        "if curl -fsS --max-time 2 http://127.0.0.1:17891/health >/dev/null 2>&1; then".to_string(),
        "  printf 'already-running\\n'".to_string(),
        "  print_addrs".to_string(),
        "  exit 0".to_string(),
        "fi".to_string(),
        "started_with=nohup".to_string(),
        "if command -v systemctl >/dev/null 2>&1; then".to_string(),
        "  if [ \"$(id -u)\" -eq 0 ] && [ -f /etc/systemd/system/dimo-server.service ]; then"
            .to_string(),
        "    if systemctl start dimo-server.service; then started_with=systemd; fi".to_string(),
        "  elif [ -f \"$HOME/.config/systemd/user/dimo-server.service\" ]; then".to_string(),
        "    if systemctl --user start dimo-server.service; then started_with=systemd-user; fi"
            .to_string(),
        "  fi".to_string(),
        "fi".to_string(),
    ]);
    lines.extend(remote_find_bin_lines());
    lines.extend([
        "if [ \"$started_with\" = nohup ]; then".to_string(),
        "  if [ -z \"$bin\" ]; then".to_string(),
        "    printf 'dimo-server is not installed\\n' >&2".to_string(),
        "    exit 1".to_string(),
        "  fi".to_string(),
        "  nohup \"$bin\" serve --port 17891 >/tmp/dimo-server.log 2>&1 &".to_string(),
        "fi".to_string(),
        "for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do".to_string(),
        "  if curl -fsS --max-time 2 http://127.0.0.1:17891/health >/dev/null 2>&1; then"
            .to_string(),
        "    printf 'started\\n'".to_string(),
        "    print_addrs".to_string(),
        "    exit 0".to_string(),
        "  fi".to_string(),
        "  sleep 1".to_string(),
        "done".to_string(),
        "printf 'dimo-server did not become healthy\\n' >&2".to_string(),
        "tail -n 40 /tmp/dimo-server.log >&2 || true".to_string(),
        "exit 1".to_string(),
    ]);
    lines.join("\n")
}

pub fn start_script(data_dir: &str) -> String {
    let dir = data_dir.trim();
    let mut lines = vec![
        "set -eu".to_string(),
        "export PATH=\"$HOME/.local/bin:$PATH\"".to_string(),
    ];
    if !dir.is_empty() {
        lines.push(format!(
            "export DIMO_DATA_DIR='{}'",
            dir.replace('\'', "'\\''")
        ));
    }
    lines.extend(remote_print_addrs_lines());
    lines.extend(remote_find_bin_lines());
    lines.extend([
        "if [ -z \"$bin\" ]; then".to_string(),
        "  printf 'dimo-server is not installed\\n' >&2".to_string(),
        "  exit 1".to_string(),
        "fi".to_string(),
        "write_unit() {".to_string(),
        "  unit_path=$1".to_string(),
        "  wanted=$2".to_string(),
        "  mkdir -p \"$(dirname -- \"$unit_path\")\"".to_string(),
        "  cat > \"$unit_path\" <<UNIT".to_string(),
        "[Unit]".to_string(),
        "Description=Dimo Host".to_string(),
        "After=network.target".to_string(),
        String::new(),
        "[Service]".to_string(),
        "Type=simple".to_string(),
        "ExecStart=$bin serve --port 17891".to_string(),
        "Restart=always".to_string(),
        "RestartSec=2".to_string(),
        "Environment=PATH=$HOME/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/bin"
            .to_string(),
    ]);
    if !dir.is_empty() {
        lines.push(format!(
            "Environment=DIMO_DATA_DIR={}",
            dir.replace('\'', "")
        ));
    }
    lines.extend([
        "StandardOutput=append:/tmp/dimo-server.log".to_string(),
        "StandardError=append:/tmp/dimo-server.log".to_string(),
        String::new(),
        "[Install]".to_string(),
        "WantedBy=$wanted".to_string(),
        "UNIT".to_string(),
        "}".to_string(),
        "if curl -fsS --max-time 2 http://127.0.0.1:17891/health >/dev/null 2>&1; then".to_string(),
        "  if [ \"$(id -u)\" -eq 0 ] && [ -f /etc/systemd/system/dimo-server.service ] && grep -q RUST_LOG= /etc/systemd/system/dimo-server.service; then".to_string(),
        "    write_unit /etc/systemd/system/dimo-server.service multi-user.target".to_string(),
        "    systemctl daemon-reload".to_string(),
        "    systemctl restart dimo-server.service".to_string(),
        "    for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do".to_string(),
        "      if curl -fsS --max-time 2 http://127.0.0.1:17891/health >/dev/null 2>&1; then break; fi".to_string(),
        "      sleep 1".to_string(),
        "    done".to_string(),
        "  elif [ -f \"$HOME/.config/systemd/user/dimo-server.service\" ] && grep -q RUST_LOG= \"$HOME/.config/systemd/user/dimo-server.service\"; then".to_string(),
        "    write_unit \"$HOME/.config/systemd/user/dimo-server.service\" default.target".to_string(),
        "    systemctl --user daemon-reload".to_string(),
        "    systemctl --user restart dimo-server.service".to_string(),
        "    for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do".to_string(),
        "      if curl -fsS --max-time 2 http://127.0.0.1:17891/health >/dev/null 2>&1; then break; fi".to_string(),
        "      sleep 1".to_string(),
        "    done".to_string(),
        "  fi".to_string(),
        "  printf 'already-running\\n'".to_string(),
        "  print_addrs".to_string(),
        "  exit 0".to_string(),
        "fi".to_string(),
        "started_with=nohup".to_string(),
        "if command -v systemctl >/dev/null 2>&1; then".to_string(),
        "  if [ \"$(id -u)\" -eq 0 ] && [ -d /etc/systemd/system ]; then".to_string(),
        "    write_unit /etc/systemd/system/dimo-server.service multi-user.target".to_string(),
        "    systemctl daemon-reload".to_string(),
        "    if systemctl is-active --quiet dimo-server.service; then systemctl restart dimo-server.service; else systemctl enable --now dimo-server.service; fi".to_string(),
        "    started_with=systemd".to_string(),
        "  elif systemctl --user list-unit-files >/dev/null 2>&1; then".to_string(),
        "    write_unit \"$HOME/.config/systemd/user/dimo-server.service\" default.target".to_string(),
        "    systemctl --user daemon-reload".to_string(),
        "    if systemctl --user is-active --quiet dimo-server.service; then systemctl --user restart dimo-server.service; else systemctl --user enable --now dimo-server.service; fi".to_string(),
        "    started_with=systemd-user".to_string(),
        "  fi".to_string(),
        "fi".to_string(),
        "if [ \"$started_with\" = nohup ]; then".to_string(),
        "  nohup \"$bin\" serve --port 17891 >/tmp/dimo-server.log 2>&1 &".to_string(),
        "fi".to_string(),
        "for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do".to_string(),
        "  if curl -fsS --max-time 2 http://127.0.0.1:17891/health >/dev/null 2>&1; then".to_string(),
        "    printf 'started\\n'".to_string(),
        "    print_addrs".to_string(),
        "    exit 0".to_string(),
        "  fi".to_string(),
        "  sleep 1".to_string(),
        "done".to_string(),
        "printf 'dimo-server did not become healthy\\n' >&2".to_string(),
        "tail -n 40 /tmp/dimo-server.log >&2 || true".to_string(),
        "exit 1".to_string(),
    ]);
    lines.join("\n")
}

pub fn read_host_token_script() -> String {
    [
        "set -eu",
        "for candidate in \\",
        "  \"${DIMO_DATA_DIR:-}/host.token\" \\",
        "  \"$HOME/.local/share/dimo/host.token\" \\",
        "  \"$HOME/.local/share/dimo/Dimo/host.token\" \\",
        "  \"$HOME/Library/Application Support/app.dimo.dimo/host.token\"; do",
        "  if [ -n \"$candidate\" ] && [ -f \"$candidate\" ]; then cat \"$candidate\"; exit 0; fi",
        "done",
        "printf 'host token not found\\n' >&2",
        "exit 1",
    ]
    .join("\n")
}

pub async fn probe_remote<F>(
    session: &SshSession,
    cancel: &CancellationToken,
    on_chunk: &mut F,
) -> Result<ProbeResult, String>
where
    F: FnMut(&str, &str),
{
    let output = session
        .exec(
            &remote_probe_script(),
            Duration::from_secs(30),
            cancel,
            on_chunk,
        )
        .await?;
    parse_probe_output(&output)
}

pub async fn install_remote<F>(
    client: &reqwest::Client,
    session: &SshSession,
    seen: &mut ProbeResult,
    cancel: &CancellationToken,
    on_chunk: &mut F,
) -> Result<String, String>
where
    F: FnMut(&str, &str),
{
    let mut result = "already-installed".to_string();
    if should_reuse_remote_server(seen) {
        seen.reuse_existing = true;
        on_chunk("stdout", "Keeping the existing remote Host\n");
    } else if !seen.installed {
        let platform = platform_from_probe(&seen.os, &seen.arch)?;
        let tag = resolve_latest_tag(client, GITHUB_REPO, cancel).await?;
        let archive = format!(
            "Dimo-{}-{platform}-server.tar.gz",
            tag.trim_start_matches('v')
        );
        let tmp_dir =
            std::env::temp_dir().join(format!("dimo-host-family-{}", Uuid::new_v4().simple()));
        tokio::fs::create_dir_all(&tmp_dir)
            .await
            .map_err(|error| error.to_string())?;
        let local_archive = tmp_dir.join(&archive);
        let local_sidecar = tmp_dir.join(format!("{archive}.sha256"));
        let remote_archive = format!("/tmp/{archive}");

        let install_res = async {
            on_chunk(
                "stdout",
                &format!("Downloading {archive} on this machine\n"),
            );
            let canonical =
                format!("https://github.com/{GITHUB_REPO}/releases/download/{tag}/{archive}");
            download_first_ok(
                client,
                &canonical,
                &local_archive,
                Duration::from_secs(300),
                cancel,
                on_chunk,
            )
            .await?;
            download_first_ok(
                client,
                &format!("{canonical}.sha256"),
                &local_sidecar,
                Duration::from_secs(60),
                cancel,
                on_chunk,
            )
            .await?;
            verify_sidecar(&local_archive, &local_sidecar).await?;
            on_chunk("stdout", "Uploading Host family over SSH\n");
            session
                .push(&local_archive, &remote_archive, cancel, on_chunk)
                .await?;
            session
                .exec(
                    &remote_unpack_script(&remote_archive, &tag, &platform),
                    Duration::from_secs(120),
                    cancel,
                    on_chunk,
                )
                .await
        }
        .await;

        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        result = install_res?;
    }

    if !seen.has_node {
        install_remote_node(client, session, seen, cancel, on_chunk).await?;
    }

    Ok(result)
}

async fn install_remote_node<F>(
    client: &reqwest::Client,
    session: &SshSession,
    seen: &mut ProbeResult,
    cancel: &CancellationToken,
    on_chunk: &mut F,
) -> Result<(), String>
where
    F: FnMut(&str, &str),
{
    let platform = platform_from_probe(&seen.os, &seen.arch)?;
    let Some(artifact) = node_artifact(&platform) else {
        on_chunk(
            "stdout",
            &format!("Skipping Node.js bootstrap on {platform}\n"),
        );
        return Ok(());
    };
    if artifact.extension != "tar.gz" {
        on_chunk(
            "stdout",
            &format!("Skipping Node.js bootstrap on {platform}\n"),
        );
        return Ok(());
    }
    let archive = node_archive_name(&platform)?;
    let urls = node_download_urls(&platform)?;
    let tmp_dir = std::env::temp_dir().join(format!("dimo-node-{}", Uuid::new_v4().simple()));
    tokio::fs::create_dir_all(&tmp_dir)
        .await
        .map_err(|error| error.to_string())?;
    let local_archive = tmp_dir.join(&archive);
    let remote_archive = format!("/tmp/{archive}");

    let node_res = async {
        on_chunk(
            "stdout",
            &format!("Downloading Node.js {} on this machine\n", node_version()),
        );
        download_first_ok_urls(
            client,
            &urls,
            &local_archive,
            Duration::from_secs(300),
            cancel,
            on_chunk,
        )
        .await?;
        verify_file_sha256(&local_archive, artifact.sha256).await?;
        on_chunk("stdout", "Uploading Node.js over SSH\n");
        session
            .push(&local_archive, &remote_archive, cancel, on_chunk)
            .await?;
        let unpack = remote_unpack_node_script(&remote_archive, &platform)?;
        session
            .exec(&unpack, Duration::from_secs(120), cancel, on_chunk)
            .await?;
        seen.has_node = true;
        Ok::<(), String>(())
    }
    .await;

    let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
    node_res
}

pub async fn start_remote<F>(
    session: &SshSession,
    data_dir: &str,
    reuse_existing: bool,
    cancel: &CancellationToken,
    on_chunk: &mut F,
) -> Result<String, String>
where
    F: FnMut(&str, &str),
{
    let script = if reuse_existing {
        reuse_existing_start_script(data_dir)
    } else {
        start_script(data_dir)
    };
    session
        .exec(&script, Duration::from_secs(60), cancel, on_chunk)
        .await
}

pub async fn read_host_token<F>(
    session: &SshSession,
    cancel: &CancellationToken,
    on_chunk: &mut F,
) -> Result<String, String>
where
    F: FnMut(&str, &str),
{
    let output = session
        .exec(
            &read_host_token_script(),
            Duration::from_secs(15),
            cancel,
            on_chunk,
        )
        .await?;
    let token = output.trim().to_string();
    if token.is_empty() {
        return Err("host token was empty".to_string());
    }
    Ok(token)
}

pub async fn issue_pairing(
    client: &reqwest::Client,
    origin: &str,
    host_token: &str,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let url = format!("{}/api/v1/auth/pairings", origin.trim_end_matches('/'));
    let response = tokio::select! {
        _ = cancel.cancelled() => return Err("cancelled".to_string()),
        res = client
            .post(&url)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {host_token}"))
            .header("x-dimo-protocol-version", "1.0")
            .json(&serde_json::json!({ "preset": "workstation" }))
            .timeout(Duration::from_secs(15))
            .send() => res.map_err(|error| error.to_string())?,
    };
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        let preview: String = body.chars().take(240).collect();
        return Err(format!("pairing failed ({status}): {preview}"));
    }
    let payload: serde_json::Value = response.json().await.map_err(|error| error.to_string())?;
    let token = payload
        .get("pairing_token")
        .or_else(|| payload.get("connection_code"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "pairing response had no connection code".to_string())?;
    Ok(token)
}

pub async fn health_check(client: &reqwest::Client, origin: &str) -> bool {
    let url = format!("{}/health", origin.trim_end_matches('/'));
    client
        .get(&url)
        .timeout(Duration::from_secs(2))
        .send()
        .await
        .is_ok_and(|res| res.status().is_success())
}

pub fn parse_advertised_addresses(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("http://") || line.starts_with("https://"))
        .map(str::to_string)
        .collect()
}

pub fn persist_user_ssh_host_file(
    profile_id: &str,
    name: &str,
    host: &str,
    user: &str,
    port: u16,
    jump: &str,
) {
    let id = profile_id.trim();
    if id.is_empty() || host.trim().is_empty() || user.trim().is_empty() {
        return;
    }
    let dir = std::env::var("DIMO_SSH_HOST_FILES_DIR")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".dimo").join("ssh-hosts")));
    let Some(dir) = dir else {
        return;
    };
    let alias = super::ssh_host_alias(name);
    let content = super::format_ssh_host_config(
        name,
        &alias,
        host.trim(),
        user.trim(),
        u64::from(if port == 0 { 22 } else { port }),
        (!jump.trim().is_empty()).then_some(jump.trim()),
    );
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join(format!("{id}.sshconfig"));
    if std::fs::write(&path, content).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
    }
}

pub fn default_remote_port() -> u16 {
    DEFAULT_REMOTE_PORT
}
