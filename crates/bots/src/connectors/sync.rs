//! Secret-free declarative `connectors.json` schema, validation, and atomic I/O (ADR-0095).

use std::{
    collections::HashSet,
    fs::{self, File},
    io::Write,
    path::Path,
};

use api_types::bot_v2::{BotConnectorBindingRecord, ConnectorBindingKind, WhoCanAskConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utils::secret_scanner::SecretScanner;
use uuid::Uuid;

use crate::error::{BotError, BotResult};

/// Current schema version for `connectors.json` inside `Bot Home` / `Group Home`.
pub const CONNECTORS_FILE_SCHEMA_VERSION: u32 = 1;

/// Declarative, secret-free `connectors.json` document synced with SQLite `bot_connector_bindings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorsFileDocument {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub bindings: Vec<ConnectorsFileBinding>,
}

impl Default for ConnectorsFileDocument {
    fn default() -> Self {
        Self {
            schema_version: CONNECTORS_FILE_SCHEMA_VERSION,
            bindings: Vec::new(),
        }
    }
}

/// Single declarative connector binding entry inside `connectors.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorsFileBinding {
    pub binding_id: String,
    pub connector_kind: ConnectorBindingKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default = "default_empty_object", alias = "configJson")]
    pub config: Value,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub inheritable_by_workers: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who_can_ask: Option<WhoCanAskConfig>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl From<&BotConnectorBindingRecord> for ConnectorsFileBinding {
    fn from(record: &BotConnectorBindingRecord) -> Self {
        Self {
            binding_id: record.binding_id.clone(),
            connector_kind: record.connector_kind,
            account_id: record.account_id.clone(),
            config: record.config_json.clone(),
            allowed_tools: record.allowed_tools.clone(),
            inheritable_by_workers: record.inheritable_by_workers,
            who_can_ask: record.who_can_ask.clone(),
            enabled: record.enabled,
        }
    }
}

const fn default_schema_version() -> u32 {
    CONNECTORS_FILE_SCHEMA_VERSION
}

fn default_empty_object() -> Value {
    Value::Object(serde_json::Map::new())
}

const fn default_enabled() -> bool {
    true
}

/// Exact normalized key names that must never appear with plaintext values in `connectors.json`
/// or connector binding configuration.
const FORBIDDEN_SECRET_KEYS: &[&str] = &[
    "secret",
    "secret_payload",
    "secret_value",
    "secret_key",
    "client_secret",
    "app_secret",
    "signing_secret",
    "webhook_secret",
    "bot_secret",
    "api_key",
    "apikey",
    "x_api_key",
    "access_key",
    "access_key_id",
    "private_key",
    "token",
    "api_token",
    "access_token",
    "refresh_token",
    "bot_token",
    "auth_token",
    "bearer_token",
    "oauth_token",
    "personal_access_token",
    "password",
    "passwd",
    "passphrase",
    "authorization",
    "proxy_authorization",
    "cookie",
    "set_cookie",
    "credential",
    "credentials",
];

/// Suffixes that indicate an inline plaintext secret field.
const FORBIDDEN_SECRET_KEY_SUFFIXES: &[&str] = &[
    "_secret",
    "_password",
    "_passwd",
    "_passphrase",
    "_api_key",
    "_apikey",
    "_access_key",
    "_private_key",
    "_token",
];

/// Validates that a raw JSON text payload (such as `connectors.json`) contains neither
/// scanner-detected secret tokens nor forbidden inline secret fields.
pub fn validate_connectors_raw_secret_free(path_label: &str, raw: &str) -> BotResult<Value> {
    let findings = SecretScanner::scan_text(raw);
    if let Some(first) = findings.first() {
        return Err(BotError::SecretDetected {
            path: path_label.to_string(),
            finding: format!(
                "{} detected at line {} ({})",
                first.rule_id, first.line, first.preview
            ),
        });
    }

    let parsed: Value = serde_json::from_str(raw)?;
    check_value_for_forbidden_secret_fields(path_label, &parsed, "$")?;
    Ok(parsed)
}

/// Validates an in-memory JSON value (such as `config_json`) is free of plaintext secrets.
pub fn validate_json_value_secret_free(path_label: &str, value: &Value) -> BotResult<()> {
    check_value_for_forbidden_secret_fields(path_label, value, "$")?;
    let serialized = serde_json::to_string(value)?;
    let findings = SecretScanner::scan_text(&serialized);
    if let Some(first) = findings.first() {
        return Err(BotError::SecretDetected {
            path: path_label.to_string(),
            finding: format!("{} detected ({})", first.rule_id, first.preview),
        });
    }
    Ok(())
}

/// Reads and validates a `connectors.json` file from disk.
///
/// Returns `Ok(None)` when the file does not exist yet. Rejects any file containing
/// plaintext secret fields or patterns detected by [`SecretScanner::scan_text`].
pub fn read_connectors_file(path: &Path) -> BotResult<Option<ConnectorsFileDocument>> {
    if !path.exists() {
        return Ok(None);
    }
    let path_label = path.display().to_string();
    let raw = fs::read_to_string(path)?;
    let parsed = validate_connectors_raw_secret_free(&path_label, &raw)?;
    let doc: ConnectorsFileDocument = serde_json::from_value(parsed)?;
    validate_document_structure(&doc)?;
    Ok(Some(doc))
}

/// Atomically writes `bindings` as a secret-free `connectors.json` document.
pub fn write_connectors_file_atomic(
    path: &Path,
    bindings: &[BotConnectorBindingRecord],
) -> BotResult<()> {
    let mut file_bindings: Vec<ConnectorsFileBinding> =
        bindings.iter().map(ConnectorsFileBinding::from).collect();
    file_bindings.sort_by(|a, b| a.binding_id.cmp(&b.binding_id));

    let doc = ConnectorsFileDocument {
        schema_version: CONNECTORS_FILE_SCHEMA_VERSION,
        bindings: file_bindings,
    };
    validate_document_structure(&doc)?;

    let mut serialized = serde_json::to_string_pretty(&doc)?;
    serialized.push('\n');

    let path_label = path.display().to_string();
    validate_connectors_raw_secret_free(&path_label, &serialized)?;

    let parent = path.parent().ok_or_else(|| {
        BotError::InvalidInput(format!(
            "connectors.json path `{}` has no parent directory",
            path.display()
        ))
    })?;
    fs::create_dir_all(parent)?;

    let tmp_path = parent.join(format!(".connectors.{}.tmp", Uuid::new_v4()));
    let write_result = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(serialized.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(BotError::Io(err));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(BotError::Io(err));
    }

    Ok(())
}

fn validate_document_structure(doc: &ConnectorsFileDocument) -> BotResult<()> {
    let mut seen = HashSet::with_capacity(doc.bindings.len());
    for binding in &doc.bindings {
        let trimmed = binding.binding_id.trim();
        if trimmed.is_empty() {
            return Err(BotError::InvalidInput(
                "connector binding_id must not be empty".to_string(),
            ));
        }
        if !seen.insert(trimmed.to_string()) {
            return Err(BotError::InvalidInput(format!(
                "duplicate connector binding_id `{trimmed}` in connectors.json"
            )));
        }
    }
    Ok(())
}

fn check_value_for_forbidden_secret_fields(
    path_label: &str,
    value: &Value,
    json_path: &str,
) -> BotResult<()> {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let child_path = format!("{json_path}.{key}");
                if is_forbidden_secret_key(key) && is_non_empty_value(child) {
                    return Err(BotError::SecretDetected {
                        path: path_label.to_string(),
                        finding: format!(
                            "forbidden plaintext secret field `{child_path}` is not allowed in connectors.json; store credentials in Host Vault via connector_accounts"
                        ),
                    });
                }
                check_value_for_forbidden_secret_fields(path_label, child, &child_path)?;
            }
        }
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                let item_path = format!("{json_path}[{idx}]");
                check_value_for_forbidden_secret_fields(path_label, item, &item_path)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn is_forbidden_secret_key(raw_key: &str) -> bool {
    let normalized = normalize_key_to_snake_case(raw_key);
    if FORBIDDEN_SECRET_KEYS.contains(&normalized.as_str()) {
        return true;
    }
    FORBIDDEN_SECRET_KEY_SUFFIXES
        .iter()
        .any(|suffix| normalized.ends_with(suffix))
}

fn normalize_key_to_snake_case(raw_key: &str) -> String {
    let mut out = String::with_capacity(raw_key.len() + 4);
    let mut prev_was_lower_or_digit = false;
    for ch in raw_key.trim().chars() {
        if ch == '-' || ch == ' ' || ch == '.' {
            if !out.ends_with('_') {
                out.push('_');
            }
            prev_was_lower_or_digit = false;
        } else if ch.is_ascii_uppercase() {
            if prev_was_lower_or_digit && !out.ends_with('_') {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
            prev_was_lower_or_digit = false;
        } else {
            out.push(ch.to_ascii_lowercase());
            prev_was_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        }
    }
    out
}

fn is_non_empty_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}
