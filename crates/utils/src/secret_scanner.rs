//! Static secret detection and runtime response redaction for Bot Home files
//! and outbound/inbound MCP relay payloads.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use regex::Regex;
use serde::{Deserialize, Serialize};

/// Replacement marker inserted by [`SecretScanner::redact_text`].
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

/// Minimum length for `known_secrets` entries to be redacted by exact match.
const MIN_KNOWN_SECRET_LEN: usize = 6;

/// Maximum file size scanned by [`SecretScanner::scan_directory`] (4 MiB).
const MAX_SCAN_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// A single secret pattern match discovered in text or on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretFinding {
    pub file_path: Option<PathBuf>,
    pub line: usize,
    pub rule_id: String,
    pub preview: String,
}

/// Stateless secret scanner and redactor covering major provider tokens,
/// cryptographic keys, JWTs, and generic high-entropy secret assignments.
#[derive(Debug, Default, Clone, Copy)]
pub struct SecretScanner;

struct DirectRule {
    id: &'static str,
    regex: Regex,
    is_pem_header: bool,
}

struct CompiledRules {
    /// Ordered from most-specific to most-general so overlapping patterns
    /// (e.g. `sk-ant-...` vs `sk-...`) classify deterministically without duplicates.
    direct: Vec<DirectRule>,
    pem_block: Regex,
    generic_assignment: Regex,
}

fn rules() -> &'static CompiledRules {
    static RULES: OnceLock<CompiledRules> = OnceLock::new();
    RULES.get_or_init(|| CompiledRules {
        direct: vec![
            DirectRule {
                id: "pem_private_key",
                regex: Regex::new(
                    r"-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY(?: BLOCK)?-----",
                )
                .expect("valid PEM private key regex"),
                is_pem_header: true,
            },
            DirectRule {
                id: "anthropic_api_key",
                regex: Regex::new(r"\bsk-ant-[A-Za-z0-9_-]{20,}\b")
                    .expect("valid Anthropic key regex"),
                is_pem_header: false,
            },
            DirectRule {
                id: "openai_api_key",
                regex: Regex::new(
                    r"\bsk-(?:(?:proj|svcacct|admin|none)-[A-Za-z0-9_-]{20,}|[A-Za-z0-9]{20,})\b",
                )
                .expect("valid OpenAI key regex"),
                is_pem_header: false,
            },
            DirectRule {
                id: "github_token",
                regex: Regex::new(
                    r"\b(?:(?:ghp|gho|ghu|ghs)_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b",
                )
                .expect("valid GitHub token regex"),
                is_pem_header: false,
            },
            DirectRule {
                id: "slack_token",
                regex: Regex::new(r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b")
                    .expect("valid Slack token regex"),
                is_pem_header: false,
            },
            DirectRule {
                id: "aws_access_key_id",
                regex: Regex::new(r"\bAKIA[0-9A-Z]{16}\b")
                    .expect("valid AWS access key regex"),
                is_pem_header: false,
            },
            DirectRule {
                id: "jwt_token",
                regex: Regex::new(
                    r"\beyJ[A-Za-z0-9_-]{6,}\.eyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\b",
                )
                .expect("valid JWT regex"),
                is_pem_header: false,
            },
        ],
        pem_block: Regex::new(
            r"(?s)-----BEGIN (?:[A-Z0-9 ]+ )?PRIVATE KEY(?: BLOCK)?-----.*?-----END (?:[A-Z0-9 ]+ )?PRIVATE KEY(?: BLOCK)?-----",
        )
        .expect("valid PEM block regex"),
        generic_assignment: Regex::new(
            r#"(?i)(?:["']?[a-z0-9_.-]*(?:api[_-]?key|token|secret|password|passwd)[a-z0-9_.-]*["']?)\s*[:=]\s*["']?([^\s"',;}{)(`\[\]]{12,})["']?"#,
        )
        .expect("valid generic assignment regex"),
    })
}

impl SecretScanner {
    /// Scans `content` line by line and returns all detected [`SecretFinding`] entries.
    ///
    /// Line numbers are 1-indexed and [`SecretFinding::preview`] is always masked so raw
    /// secret material is never surfaced in findings or logs.
    pub fn scan_text(content: &str) -> Vec<SecretFinding> {
        scan_text_with_path(content, None)
    }

    /// Recursively scans text files under `root`, skipping `.git/` and `.dimo/` directories
    /// as well as symlinks, binary files, and files larger than 4 MiB.
    pub fn scan_directory(root: &Path) -> io::Result<Vec<SecretFinding>> {
        if !root.exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("scan directory does not exist: {}", root.display()),
            ));
        }

        let mut findings = Vec::new();
        scan_dir_recursive(root, &mut findings)?;
        findings.sort_by(|a, b| {
            a.file_path
                .cmp(&b.file_path)
                .then_with(|| a.line.cmp(&b.line))
                .then_with(|| a.rule_id.cmp(&b.rule_id))
        });
        Ok(findings)
    }

    /// Redacts both exact matches of `known_secrets` (with byte length `>= 6`) and any
    /// regex-detected secret patterns in `input`, replacing each secret value with `[REDACTED]`.
    pub fn redact_text(input: &str, known_secrets: &[&str]) -> String {
        if input.is_empty() {
            return String::new();
        }

        let mut output = input.to_string();

        // 1. Exact matches of known secrets (longest first to prevent partial-substring leaks).
        let mut secrets: Vec<&str> = known_secrets
            .iter()
            .copied()
            .filter(|secret| secret.len() >= MIN_KNOWN_SECRET_LEN)
            .collect();
        secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        secrets.dedup();
        for secret in secrets {
            if output.contains(secret) {
                output = output.replace(secret, REDACTED_PLACEHOLDER);
            }
        }

        let compiled = rules();

        // 2. Multi-line PEM private key blocks (redact entire block including key body).
        output = compiled
            .pem_block
            .replace_all(&output, REDACTED_PLACEHOLDER)
            .into_owned();

        // 3. Direct token/key patterns (including truncated PEM headers).
        for rule in &compiled.direct {
            output = rule
                .regex
                .replace_all(&output, REDACTED_PLACEHOLDER)
                .into_owned();
        }

        // 4. Generic high-entropy secret assignments: replace only the captured value span so
        // surrounding syntax (e.g. JSON `"api_key": "[REDACTED]"`) remains intact.
        redact_generic_assignments(&output, &compiled.generic_assignment)
    }
}

fn scan_dir_recursive(dir: &Path, findings: &mut Vec<SecretFinding>) -> io::Result<()> {
    let mut entries: Vec<fs::DirEntry> = Vec::new();
    for entry in fs::read_dir(dir)? {
        entries.push(entry?);
    }
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type()?;

        // Never follow symlinks during directory scanning.
        if file_type.is_symlink() {
            continue;
        }

        if file_type.is_dir() {
            let name = entry.file_name();
            if name == ".git" || name == ".dimo" {
                continue;
            }
            scan_dir_recursive(&path, findings)?;
        } else if file_type.is_file() {
            let metadata = entry.metadata()?;
            if metadata.len() > MAX_SCAN_FILE_BYTES {
                continue;
            }
            let bytes = fs::read(&path)?;
            if is_likely_binary(&bytes) {
                continue;
            }
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            findings.extend(scan_text_with_path(&text, Some(&path)));
        }
    }

    Ok(())
}

fn is_likely_binary(bytes: &[u8]) -> bool {
    let sample_len = bytes.len().min(8192);
    bytes[..sample_len].contains(&0)
}

fn scan_text_with_path(content: &str, file_path: Option<&Path>) -> Vec<SecretFinding> {
    let compiled = rules();
    let mut findings = Vec::new();

    for (line_idx, line) in content.lines().enumerate() {
        let line_number = line_idx + 1;
        let mut matched_spans: Vec<(usize, usize)> = Vec::new();

        for rule in &compiled.direct {
            for m in rule.regex.find_iter(line) {
                let span = (m.start(), m.end());
                if spans_overlap(&matched_spans, span) {
                    continue;
                }
                matched_spans.push(span);
                let preview = if rule.is_pem_header {
                    m.as_str().to_string()
                } else {
                    mask_preview(m.as_str())
                };
                findings.push(SecretFinding {
                    file_path: file_path.map(Path::to_path_buf),
                    line: line_number,
                    rule_id: rule.id.to_string(),
                    preview,
                });
            }
        }

        for caps in compiled.generic_assignment.captures_iter(line) {
            let Some(val_match) = caps.get(1) else {
                continue;
            };
            let span = (val_match.start(), val_match.end());
            if spans_overlap(&matched_spans, span) {
                continue;
            }
            let value = val_match.as_str();
            if is_high_entropy_secret(value) {
                matched_spans.push(span);
                findings.push(SecretFinding {
                    file_path: file_path.map(Path::to_path_buf),
                    line: line_number,
                    rule_id: "generic_secret_assignment".to_string(),
                    preview: mask_preview(value),
                });
            }
        }
    }

    findings
}

fn redact_generic_assignments(input: &str, regex: &Regex) -> String {
    let mut value_spans: Vec<(usize, usize)> = Vec::new();
    for caps in regex.captures_iter(input) {
        if let Some(val_match) = caps.get(1)
            && is_high_entropy_secret(val_match.as_str())
        {
            value_spans.push((val_match.start(), val_match.end()));
        }
    }

    if value_spans.is_empty() {
        return input.to_string();
    }

    let mut result = String::with_capacity(input.len());
    let mut cursor = 0;
    for (start, end) in value_spans {
        if start < cursor {
            continue;
        }
        result.push_str(&input[cursor..start]);
        result.push_str(REDACTED_PLACEHOLDER);
        cursor = end;
    }
    result.push_str(&input[cursor..]);
    result
}

fn spans_overlap(existing: &[(usize, usize)], candidate: (usize, usize)) -> bool {
    existing
        .iter()
        .any(|&(start, end)| candidate.0 < end && start < candidate.1)
}

fn mask_preview(raw: &str) -> String {
    let char_count = raw.chars().count();
    if char_count <= 8 {
        return "****".to_string();
    }
    let prefix: String = raw.chars().take(4).collect();
    format!("{prefix}...****")
}

fn is_high_entropy_secret(value: &str) -> bool {
    if value.len() < 12 {
        return false;
    }

    // Skip template variables, env references, URLs, paths, and already-redacted markers.
    if value.starts_with('$')
        || value.starts_with('<')
        || value.starts_with('{')
        || value.starts_with('%')
        || value.starts_with('[')
        || value.contains("://")
        || value.contains('/')
        || value.contains('\\')
    {
        return false;
    }

    let upper = value.to_ascii_uppercase();
    for benign_marker in [
        "REDACTED",
        "PLACEHOLDER",
        "EXAMPLE",
        "YOUR_",
        "CHANGEME",
        "DUMMY",
        "SAMPLE_",
    ] {
        if upper.contains(benign_marker) {
            return false;
        }
    }

    let entropy = shannon_entropy(value);
    let classes = char_class_count(value);

    (classes >= 2 && entropy >= 3.3) || (value.len() >= 20 && entropy >= 3.5)
}

fn char_class_count(value: &str) -> u8 {
    let mut has_lower = false;
    let mut has_upper = false;
    let mut has_digit = false;
    let mut has_symbol = false;

    for ch in value.chars() {
        if ch.is_ascii_lowercase() {
            has_lower = true;
        } else if ch.is_ascii_uppercase() {
            has_upper = true;
        } else if ch.is_ascii_digit() {
            has_digit = true;
        } else if !ch.is_ascii_whitespace() {
            has_symbol = true;
        }
    }

    u8::from(has_lower) + u8::from(has_upper) + u8::from(has_digit) + u8::from(has_symbol)
}

fn shannon_entropy(value: &str) -> f64 {
    let total = value.chars().count();
    if total == 0 {
        return 0.0;
    }
    let mut counts: HashMap<char, usize> = HashMap::new();
    for ch in value.chars() {
        *counts.entry(ch).or_insert(0) += 1;
    }
    let total_f = total as f64;
    counts.values().fold(0.0, |acc, &count| {
        let p = count as f64 / total_f;
        acc - p * p.log2()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_all_major_secret_patterns() {
        let openai_classic = "sk-1234567890abcdef1234567890abcdef";
        let openai_proj = "sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz012345";
        let anthropic = "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz";
        let gh_pat = "ghp_1234567890abcdefghijklmnopQRSTUV";
        let gh_oauth = "gho_1234567890abcdefghijklmnopQRSTUV";
        let gh_user = "ghu_1234567890abcdefghijklmnopQRSTUV";
        let gh_server = "ghs_1234567890abcdefghijklmnopQRSTUV";
        let gh_fine = "github_pat_11ABCDEFG0123456789_abcdef0123456789";
        let slack_bot = "xoxb-123456789012-123456789012-AbCdEfGhIjKlMnOp";
        let slack_app = "xoxa-2-123456789012-abcdef123456";
        let slack_user = "xoxp-123456789012-abcdef123456";
        let slack_refresh = "xoxr-123456789012-abcdef123456";
        let slack_session = "xoxs-123456789012-abcdef123456";
        let aws = "AKIAIOSFODNN7EXAMPLE";
        let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        let pem = "-----BEGIN RSA PRIVATE KEY-----";
        let generic_api = r#"api_key = "9f86d081884c7d659a2feaa0c55ad015""#;
        let generic_secret = r#"client_secret: "mK9pL2vQ8xR4nT7w""#;
        let generic_password = r#"db_password="Tr0ub4dor&3!xK9m""#;
        let generic_token = r#"auth_token=Zx9Cv8Bn7Mm6Kk5Jj4""#;

        let doc = [
            openai_classic,
            openai_proj,
            anthropic,
            gh_pat,
            gh_oauth,
            gh_user,
            gh_server,
            gh_fine,
            slack_bot,
            slack_app,
            slack_user,
            slack_refresh,
            slack_session,
            aws,
            jwt,
            pem,
            generic_api,
            generic_secret,
            generic_password,
            generic_token,
        ]
        .join("\n");

        let findings = SecretScanner::scan_text(&doc);
        let rules_by_line: Vec<(usize, &str)> = findings
            .iter()
            .map(|f| (f.line, f.rule_id.as_str()))
            .collect();

        assert_eq!(
            rules_by_line,
            vec![
                (1, "openai_api_key"),
                (2, "openai_api_key"),
                (3, "anthropic_api_key"),
                (4, "github_token"),
                (5, "github_token"),
                (6, "github_token"),
                (7, "github_token"),
                (8, "github_token"),
                (9, "slack_token"),
                (10, "slack_token"),
                (11, "slack_token"),
                (12, "slack_token"),
                (13, "slack_token"),
                (14, "aws_access_key_id"),
                (15, "jwt_token"),
                (16, "pem_private_key"),
                (17, "generic_secret_assignment"),
                (18, "generic_secret_assignment"),
                (19, "generic_secret_assignment"),
                (20, "generic_secret_assignment"),
            ]
        );

        // Previews must never expose raw secret values.
        for finding in &findings {
            assert!(!finding.preview.contains(openai_classic));
            assert!(!finding.preview.contains(anthropic));
            assert!(!finding.preview.contains(gh_pat));
            assert!(!finding.preview.contains(aws));
            assert!(!finding.preview.contains("9f86d081884c7d659a2feaa0c55ad015"));
            assert!(finding.file_path.is_none());
        }
    }

    #[test]
    fn ignores_benign_placeholders_and_env_references() {
        let benign = r#"
            api_key = "${OPENAI_API_KEY}"
            token = "<your-token-here>"
            password = "placeholder_value_123"
            secret = "YOUR_SECRET_VALUE_999"
            api_key = "aaaaaaaaaaaaaaaaaaaa"
            token = "[REDACTED]"
            api_key = "https://example.com/v1/tokens/1234567890"
            normal_text = "just a regular sentence in markdown"
        "#;

        let findings = SecretScanner::scan_text(benign);
        assert!(
            findings.is_empty(),
            "expected no findings, got {findings:?}"
        );
    }

    #[test]
    fn scans_directory_recursively_and_skips_git_and_dimo_dirs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join(".dimo")).unwrap();
        fs::create_dir_all(root.join("memory/topics")).unwrap();

        // Secrets inside skipped directories must be ignored.
        fs::write(
            root.join(".git/config"),
            "token = ghp_1234567890abcdefghijklmnopQRSTUV\n",
        )
        .unwrap();
        fs::write(
            root.join(".dimo/context-state.json"),
            "{\"key\": \"AKIAIOSFODNN7EXAMPLE\"}\n",
        )
        .unwrap();

        // Binary files must be skipped cleanly.
        fs::write(
            root.join("blob.bin"),
            b"\x00\x01\x02AKIAIOSFODNN7EXAMPLE\x00",
        )
        .unwrap();

        // Real Bot Home files with secrets must be detected.
        let memory_file = root.join("MEMORY.md");
        fs::write(
            &memory_file,
            "line 1 ok\nuse key sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz\n",
        )
        .unwrap();

        let topic_file = root.join("memory/topics/deploy.md");
        fs::write(&topic_file, "aws = AKIAIOSFODNN7EXAMPLE\n").unwrap();

        let findings = SecretScanner::scan_directory(root).expect("scan_directory");
        assert_eq!(findings.len(), 2);

        assert_eq!(
            findings[0].file_path.as_deref(),
            Some(memory_file.as_path())
        );
        assert_eq!(findings[0].line, 2);
        assert_eq!(findings[0].rule_id, "anthropic_api_key");

        assert_eq!(findings[1].file_path.as_deref(), Some(topic_file.as_path()));
        assert_eq!(findings[1].line, 1);
        assert_eq!(findings[1].rule_id, "aws_access_key_id");
    }

    #[test]
    fn scan_directory_errors_on_missing_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("does-not-exist");
        let err = SecretScanner::scan_directory(&missing).expect_err("expected NotFound");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn redacts_known_secrets_and_regex_patterns() {
        let known_long = "custom-super-secret-value";
        let known_sub = "super-secret";
        let known_too_short = "abc12";

        let input = concat!(
            "known=",
            "custom-super-secret-value",
            " short=",
            "abc12",
            " openai=",
            "sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz012345",
            " anthropic=",
            "sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWxYz",
            " gh=",
            "ghp_1234567890abcdefghijklmnopQRSTUV",
            " slack=",
            "xoxb-123456789012-123456789012-AbCdEfGhIjKlMnOp",
            " aws=",
            "AKIAIOSFODNN7EXAMPLE",
            " jwt=",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTYifQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c",
            "\n-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC\n-----END PRIVATE KEY-----\n",
            r#"{"api_key": "9f86d081884c7d659a2feaa0c55ad015", "label": "prod"}"#,
        );

        let redacted = SecretScanner::redact_text(input, &[known_sub, known_long, known_too_short]);

        assert!(redacted.contains("known=[REDACTED]"));
        assert!(
            redacted.contains("short=abc12"),
            "secrets < 6 chars must not be redacted"
        );
        assert!(redacted.contains("openai=[REDACTED]"));
        assert!(redacted.contains("anthropic=[REDACTED]"));
        assert!(redacted.contains("gh=[REDACTED]"));
        assert!(redacted.contains("slack=[REDACTED]"));
        assert!(redacted.contains("aws=[REDACTED]"));
        assert!(redacted.contains("jwt=[REDACTED]"));
        assert!(!redacted.contains("MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC"));
        assert!(!redacted.contains("BEGIN PRIVATE KEY"));
        assert!(redacted.contains(r#"{"api_key": "[REDACTED]", "label": "prod"}"#));
        assert!(!redacted.contains(known_long));
        assert!(!redacted.contains("9f86d081884c7d659a2feaa0c55ad015"));
    }
}
