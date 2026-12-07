//! Zero-context secret vault for interactive `request_secret` flows.
//!
//! Secrets collected from the user never enter model conversation context:
//! - [`SecretDeliveryMode::SecretRef`] stores plaintext in Host memory behind
//!   an opaque `sec_<uuid>` handle scoped to a conversation with a bounded TTL.
//! - [`SecretDeliveryMode::File`] writes exact bytes (no trailing newline) to
//!   an owner-only temp file and returns only path + metadata.
//!
//! Pending requests persist until explicitly submitted, declined, revoked, or
//! TTL-expired — dropping the waiting receiver on turn end never auto-cancels
//! an in-flight user prompt.

use std::{
    collections::HashMap,
    fmt,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::{Ordering, compiler_fence}},
};

use chrono::{DateTime, Duration, Utc};
use delegation_proto::{SecretDeliveryMode, SecretRequestSpec};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::oneshot;
use uuid::Uuid;

pub const DEFAULT_SECRET_REF_TTL_SECS: i64 = 15 * 60;
pub const DEFAULT_SECRET_FILE_TTL_SECS: i64 = 24 * 60 * 60;
pub const DEFAULT_PENDING_REQUEST_TTL_SECS: i64 = 30 * 60;

/// Configuration for [`SecretVault`] TTLs and private temp-file directory.
#[derive(Debug, Clone)]
pub struct SecretVaultConfig {
    pub secret_ref_ttl: Duration,
    pub file_ttl: Duration,
    pub pending_request_ttl: Duration,
    /// Optional parent directory for vault temp files. When `None`, a unique
    /// private directory under `std::env::temp_dir()` is created lazily.
    pub temp_root: Option<PathBuf>,
}

impl Default for SecretVaultConfig {
    fn default() -> Self {
        Self {
            secret_ref_ttl: Duration::seconds(DEFAULT_SECRET_REF_TTL_SECS),
            file_ttl: Duration::seconds(DEFAULT_SECRET_FILE_TTL_SECS),
            pending_request_ttl: Duration::seconds(DEFAULT_PENDING_REQUEST_TTL_SECS),
            temp_root: None,
        }
    }
}

/// Errors returned by [`SecretVault`] operations.
#[derive(Debug, Error)]
pub enum SecretVaultError {
    #[error("secret request `{0}` not found")]
    NotFound(String),
    #[error("secret request `{0}` has expired")]
    Expired(String),
    #[error("missing required secret field(s): {}", .0.join(", "))]
    MissingRequiredFields(Vec<String>),
    #[error("failed to persist secret file: {0}")]
    Io(#[from] std::io::Error),
}

/// Public metadata for a pending interactive secret request (contains zero
/// secret values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSecretRequest {
    pub request_id: String,
    pub conversation_id: Uuid,
    pub spec: SecretRequestSpec,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Zero-context delivery descriptor returned to the model for one field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "delivery", rename_all = "snake_case")]
pub enum DeliveredSecretField {
    SecretRef {
        field_id: String,
        secret_ref: String,
        expires_at: DateTime<Utc>,
    },
    File {
        field_id: String,
        file_path: String,
        trailing_newline: bool,
        expires_at: DateTime<Utc>,
    },
    Omitted {
        field_id: String,
    },
}

/// Summary returned after a user submits a pending secret request. Contains
/// only opaque handles / file paths — never plaintext values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretResolutionSummary {
    pub request_id: String,
    pub conversation_id: Uuid,
    pub fields: Vec<DeliveredSecretField>,
}

/// Terminal outcome sent to any waiter listening on `create_request`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SecretSubmissionOutcome {
    Submitted(SecretResolutionSummary),
    Declined { request_id: String },
    Expired { request_id: String },
}

/// Counts of expired items removed by [`SecretVault::purge_expired`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PurgeSummary {
    pub expired_secret_refs: usize,
    pub expired_files: usize,
    pub expired_pending_requests: usize,
}

/// Counts of items removed by [`SecretVault::revoke_conversation`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RevokeSummary {
    pub revoked_secret_refs: usize,
    pub revoked_files: usize,
    pub declined_pending_requests: usize,
}

/// Wrapper for in-memory secret bytes that never prints plaintext in `Debug`
/// and scrubs its backing buffer on `Drop`.
struct RedactedSecret {
    bytes: Vec<u8>,
}

impl RedactedSecret {
    fn new(value: String) -> Self {
        Self {
            bytes: value.into_bytes(),
        }
    }

    fn expose(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
}

impl fmt::Debug for RedactedSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl Drop for RedactedSecret {
    fn drop(&mut self) {
        self.bytes.fill(0);
        compiler_fence(Ordering::SeqCst);
    }
}

struct PendingEntry {
    meta: PendingSecretRequest,
    outcome_tx: Option<oneshot::Sender<SecretSubmissionOutcome>>,
}

impl fmt::Debug for PendingEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingEntry")
            .field("meta", &self.meta)
            .field("has_waiter", &self.outcome_tx.is_some())
            .finish()
    }
}

struct SecretRefEntry {
    conversation_id: Uuid,
    secret: RedactedSecret,
    expires_at: DateTime<Utc>,
}

impl fmt::Debug for SecretRefEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretRefEntry")
            .field("conversation_id", &self.conversation_id)
            .field("secret", &self.secret)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Debug)]
struct SecretFileEntry {
    conversation_id: Uuid,
    path: PathBuf,
    expires_at: DateTime<Utc>,
}

#[derive(Default)]
struct VaultState {
    pending: HashMap<String, PendingEntry>,
    refs: HashMap<String, SecretRefEntry>,
    files: Vec<SecretFileEntry>,
    vault_dir_created: bool,
}

impl fmt::Debug for VaultState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultState")
            .field("pending_count", &self.pending.len())
            .field("secret_ref_count", &self.refs.len())
            .field("file_count", &self.files.len())
            .finish()
    }
}

struct SecretVaultInner {
    config: SecretVaultConfig,
    vault_dir: PathBuf,
    state: Mutex<VaultState>,
}

impl fmt::Debug for SecretVaultInner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state_debug = self
            .state
            .lock()
            .map(|guard| format!("{guard:?}"))
            .unwrap_or_else(|_| "<poisoned>".to_string());
        f.debug_struct("SecretVault")
            .field("vault_dir", &self.vault_dir)
            .field("state", &state_debug)
            .finish()
    }
}

impl Drop for SecretVaultInner {
    fn drop(&mut self) {
        let state = match self.state.get_mut() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        for file in state.files.drain(..) {
            remove_secret_file(&file.path);
        }
        state.refs.clear();
        state.pending.clear();
        if state.vault_dir_created {
            let _ = fs::remove_dir(&self.vault_dir);
        }
    }
}

/// Thread-safe, zero-context secret vault shared by the Host and companion
/// request pipeline.
#[derive(Clone)]
pub struct SecretVault {
    inner: Arc<SecretVaultInner>,
}

impl fmt::Debug for SecretVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl Default for SecretVault {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretVault {
    pub fn new() -> Self {
        Self::with_config(SecretVaultConfig::default())
    }

    pub fn with_config(config: SecretVaultConfig) -> Self {
        let parent = config
            .temp_root
            .clone()
            .unwrap_or_else(std::env::temp_dir);
        let vault_dir = parent.join(format!("dimo-secret-vault-{}", Uuid::new_v4()));
        Self {
            inner: Arc::new(SecretVaultInner {
                config,
                vault_dir,
                state: Mutex::new(VaultState::default()),
            }),
        }
    }

    /// Register a pending interactive secret request for `conversation_id`.
    ///
    /// Dropping the returned [`oneshot::Receiver`] does NOT cancel or remove
    /// the pending request; it remains open until submitted, declined, revoked,
    /// or TTL-expired.
    pub fn create_request(
        &self,
        conversation_id: Uuid,
        spec: SecretRequestSpec,
    ) -> (String, oneshot::Receiver<SecretSubmissionOutcome>) {
        let now = Utc::now();
        let request_id = Uuid::new_v4().to_string();
        let meta = PendingSecretRequest {
            request_id: request_id.clone(),
            conversation_id,
            spec,
            created_at: now,
            expires_at: now + self.inner.config.pending_request_ttl,
        };
        let (tx, rx) = oneshot::channel();
        let mut state = self.lock_state();
        state.pending.insert(
            request_id.clone(),
            PendingEntry {
                meta,
                outcome_tx: Some(tx),
            },
        );
        (request_id, rx)
    }

    /// List all non-expired pending secret requests for `conversation_id`.
    pub fn list_pending(&self, conversation_id: Uuid) -> Vec<PendingSecretRequest> {
        let now = Utc::now();
        let mut state = self.lock_state();
        expire_pending_locked(&mut state, now);
        let mut pending: Vec<PendingSecretRequest> = state
            .pending
            .values()
            .filter(|entry| entry.meta.conversation_id == conversation_id)
            .map(|entry| entry.meta.clone())
            .collect();
        pending.sort_by_key(|item| item.created_at);
        pending
    }

    /// Fetch metadata for a single non-expired pending request.
    pub fn get_pending(&self, request_id: &str) -> Option<PendingSecretRequest> {
        let now = Utc::now();
        let mut state = self.lock_state();
        expire_pending_locked(&mut state, now);
        state
            .pending
            .get(request_id)
            .map(|entry| entry.meta.clone())
    }

    /// Submit user-supplied values for a pending secret request.
    ///
    /// - Validates all fields in a single pass (no fail-fast).
    /// - Empty or omitted values are accepted for fields where `required == false`.
    /// - Missing or empty values are rejected ONLY for fields where `required == true`.
    /// - On validation or I/O failure, the pending request stays open for retry.
    pub fn submit_request(
        &self,
        request_id: &str,
        values: HashMap<String, String>,
    ) -> Result<SecretResolutionSummary, SecretVaultError> {
        let now = Utc::now();

        let (conversation_id, spec) = {
            let mut state = self.lock_state();
            let Some(entry) = state.pending.get(request_id) else {
                return Err(SecretVaultError::NotFound(request_id.to_string()));
            };
            if now >= entry.meta.expires_at {
                let expired = state.pending.remove(request_id);
                if let Some(mut expired) = expired
                    && let Some(tx) = expired.outcome_tx.take()
                {
                    let _ = tx.send(SecretSubmissionOutcome::Expired {
                        request_id: request_id.to_string(),
                    });
                }
                return Err(SecretVaultError::Expired(request_id.to_string()));
            }
            (entry.meta.conversation_id, entry.meta.spec.clone())
        };

        // Exhaustive check across all required fields before mutating state.
        let missing_required: Vec<String> = spec
            .fields
            .iter()
            .filter(|field| field.required)
            .filter(|field| values.get(&field.id).is_none_or(String::is_empty))
            .map(|field| field.id.clone())
            .collect();
        if !missing_required.is_empty() {
            return Err(SecretVaultError::MissingRequiredFields(missing_required));
        }

        let mut delivered_fields = Vec::with_capacity(spec.fields.len());
        let mut new_refs: Vec<(String, SecretRefEntry)> = Vec::new();
        let mut new_files: Vec<SecretFileEntry> = Vec::new();
        let mut dir_created_now = false;

        let needs_file_dir = spec.fields.iter().any(|field| {
            field.delivery == SecretDeliveryMode::File
                && values.get(&field.id).is_some_and(|v| !v.is_empty())
        });
        if needs_file_dir {
            ensure_private_dir(&self.inner.vault_dir)?;
            dir_created_now = true;
        }

        let build_result: Result<(), std::io::Error> = (|| {
            for field in &spec.fields {
                let Some(raw_value) = values.get(&field.id).filter(|v| !v.is_empty()) else {
                    delivered_fields.push(DeliveredSecretField::Omitted {
                        field_id: field.id.clone(),
                    });
                    continue;
                };

                match field.delivery {
                    SecretDeliveryMode::SecretRef => {
                        let secret_ref = format!("sec_{}", Uuid::new_v4());
                        let expires_at = now + self.inner.config.secret_ref_ttl;
                        new_refs.push((
                            secret_ref.clone(),
                            SecretRefEntry {
                                conversation_id,
                                secret: RedactedSecret::new(raw_value.clone()),
                                expires_at,
                            },
                        ));
                        delivered_fields.push(DeliveredSecretField::SecretRef {
                            field_id: field.id.clone(),
                            secret_ref,
                            expires_at,
                        });
                    }
                    SecretDeliveryMode::File => {
                        let expires_at = now + self.inner.config.file_ttl;
                        let path = write_private_secret_file(
                            &self.inner.vault_dir,
                            raw_value.as_bytes(),
                        )?;
                        delivered_fields.push(DeliveredSecretField::File {
                            field_id: field.id.clone(),
                            file_path: path.to_string_lossy().into_owned(),
                            trailing_newline: false,
                            expires_at,
                        });
                        new_files.push(SecretFileEntry {
                            conversation_id,
                            path,
                            expires_at,
                        });
                    }
                }
            }
            Ok(())
        })();

        if let Err(err) = build_result {
            for file in new_files {
                remove_secret_file(&file.path);
            }
            return Err(SecretVaultError::Io(err));
        }

        let summary = SecretResolutionSummary {
            request_id: request_id.to_string(),
            conversation_id,
            fields: delivered_fields,
        };

        let outcome_tx = {
            let mut state = self.lock_state();
            if dir_created_now {
                state.vault_dir_created = true;
            }
            let Some(mut pending) = state.pending.remove(request_id) else {
                for file in new_files {
                    remove_secret_file(&file.path);
                }
                return Err(SecretVaultError::NotFound(request_id.to_string()));
            };
            for (handle, entry) in new_refs {
                state.refs.insert(handle, entry);
            }
            state.files.extend(new_files);
            pending.outcome_tx.take()
        };

        if let Some(tx) = outcome_tx {
            let _ = tx.send(SecretSubmissionOutcome::Submitted(summary.clone()));
        }

        Ok(summary)
    }

    /// Decline a pending secret request and notify any active waiter.
    pub fn decline_request(&self, request_id: &str) -> Result<(), SecretVaultError> {
        let outcome_tx = {
            let mut state = self.lock_state();
            let Some(mut pending) = state.pending.remove(request_id) else {
                return Err(SecretVaultError::NotFound(request_id.to_string()));
            };
            pending.outcome_tx.take()
        };
        if let Some(tx) = outcome_tx {
            let _ = tx.send(SecretSubmissionOutcome::Declined {
                request_id: request_id.to_string(),
            });
        }
        Ok(())
    }

    /// Resolve an opaque `sec_<uuid>` handle for trusted Host-internal tool
    /// execution (e.g. `/internal/secrets/{secret_ref}`).
    ///
    /// Enforces TTL expiry and optional conversation scoping.
    pub fn resolve_secret_ref(
        &self,
        secret_ref: &str,
        expected_conversation_id: Option<Uuid>,
    ) -> Option<String> {
        let now = Utc::now();
        let mut state = self.lock_state();
        let expired = state
            .refs
            .get(secret_ref)
            .is_some_and(|entry| now >= entry.expires_at);
        if expired {
            state.refs.remove(secret_ref);
            return None;
        }
        let entry = state.refs.get(secret_ref)?;
        if let Some(expected) = expected_conversation_id
            && entry.conversation_id != expected
        {
            return None;
        }
        Some(entry.secret.expose())
    }

    /// Remove all expired memory refs, delete expired temp files, and expire
    /// stale pending requests.
    pub fn purge_expired(&self) -> PurgeSummary {
        let now = Utc::now();
        let (summary, expired_files) = {
            let mut state = self.lock_state();
            let before_refs = state.refs.len();
            state.refs.retain(|_, entry| now < entry.expires_at);
            let expired_secret_refs = before_refs - state.refs.len();

            let mut expired_files = Vec::new();
            let mut active_files = Vec::with_capacity(state.files.len());
            for file in state.files.drain(..) {
                if now >= file.expires_at {
                    expired_files.push(file.path);
                } else {
                    active_files.push(file);
                }
            }
            state.files = active_files;

            let expired_pending_requests = expire_pending_locked(&mut state, now);

            (
                PurgeSummary {
                    expired_secret_refs,
                    expired_files: expired_files.len(),
                    expired_pending_requests,
                },
                expired_files,
            )
        };

        for path in expired_files {
            remove_secret_file(&path);
        }

        summary
    }

    /// Revoke all secrets, delete all tracked temp files, and decline any open
    /// pending requests belonging to `conversation_id`.
    pub fn revoke_conversation(&self, conversation_id: Uuid) -> RevokeSummary {
        let (summary, files_to_delete, pending_waiters) = {
            let mut state = self.lock_state();

            let before_refs = state.refs.len();
            state
                .refs
                .retain(|_, entry| entry.conversation_id != conversation_id);
            let revoked_secret_refs = before_refs - state.refs.len();

            let mut files_to_delete = Vec::new();
            let mut remaining_files = Vec::with_capacity(state.files.len());
            for file in state.files.drain(..) {
                if file.conversation_id == conversation_id {
                    files_to_delete.push(file.path);
                } else {
                    remaining_files.push(file);
                }
            }
            state.files = remaining_files;

            let pending_ids: Vec<String> = state
                .pending
                .iter()
                .filter(|(_, entry)| entry.meta.conversation_id == conversation_id)
                .map(|(id, _)| id.clone())
                .collect();
            let mut pending_waiters = Vec::with_capacity(pending_ids.len());
            for id in pending_ids {
                if let Some(mut entry) = state.pending.remove(&id)
                    && let Some(tx) = entry.outcome_tx.take()
                {
                    pending_waiters.push((id, tx));
                }
            }

            (
                RevokeSummary {
                    revoked_secret_refs,
                    revoked_files: files_to_delete.len(),
                    declined_pending_requests: pending_waiters.len(),
                },
                files_to_delete,
                pending_waiters,
            )
        };

        for path in files_to_delete {
            remove_secret_file(&path);
        }
        for (request_id, tx) in pending_waiters {
            let _ = tx.send(SecretSubmissionOutcome::Declined { request_id });
        }

        summary
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, VaultState> {
        match self.inner.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

fn expire_pending_locked(state: &mut VaultState, now: DateTime<Utc>) -> usize {
    let expired_ids: Vec<String> = state
        .pending
        .iter()
        .filter(|(_, entry)| now >= entry.meta.expires_at)
        .map(|(id, _)| id.clone())
        .collect();
    let count = expired_ids.len();
    for id in expired_ids {
        if let Some(mut entry) = state.pending.remove(&id)
            && let Some(tx) = entry.outcome_tx.take()
        {
            let _ = tx.send(SecretSubmissionOutcome::Expired { request_id: id });
        }
    }
    count
}

fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn write_private_secret_file(dir: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let path = dir.join(format!("sec_{}.secret", Uuid::new_v4()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&path)?;
    // Write exact bytes with NO trailing newline (avoid corrupting keys/tokens).
    file.write_all(bytes)?;
    file.flush()?;
    Ok(path)
}

fn remove_secret_file(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        let len = meta.len() as usize;
        if len > 0
            && let Ok(mut file) = OpenOptions::new().write(true).open(path)
        {
            let _ = file.write_all(&vec![0u8; len]);
            let _ = file.flush();
        }
    }
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, fs, path::PathBuf};

    use chrono::Duration;
    use delegation_proto::{SecretDeliveryMode, SecretFieldSpec, SecretRequestSpec};
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{
        DeliveredSecretField, SecretSubmissionOutcome, SecretVault, SecretVaultConfig,
        SecretVaultError,
    };

    fn sample_spec() -> SecretRequestSpec {
        SecretRequestSpec {
            title: "Login & Deploy Secrets".to_string(),
            reason: Some("Authenticate browser session and CLI tool".to_string()),
            fields: vec![
                SecretFieldSpec {
                    id: "password".to_string(),
                    label: "Password".to_string(),
                    description: None,
                    required: true,
                    placeholder: None,
                    delivery: SecretDeliveryMode::SecretRef,
                },
                SecretFieldSpec {
                    id: "deploy_key".to_string(),
                    label: "Deploy Key".to_string(),
                    description: Some("Exact PEM bytes".to_string()),
                    required: true,
                    placeholder: None,
                    delivery: SecretDeliveryMode::File,
                },
                SecretFieldSpec {
                    id: "otp_note".to_string(),
                    label: "Optional Backup Code".to_string(),
                    description: None,
                    required: false,
                    placeholder: None,
                    delivery: SecretDeliveryMode::SecretRef,
                },
            ],
        }
    }

    #[tokio::test]
    async fn secret_ref_and_file_delivery_never_expose_plaintext_in_outputs_or_debug() {
        let temp = TempDir::new().expect("temp dir");
        let vault = SecretVault::with_config(SecretVaultConfig {
            temp_root: Some(temp.path().to_path_buf()),
            ..Default::default()
        });
        let conv_a = Uuid::new_v4();
        let conv_b = Uuid::new_v4();

        let (request_id, rx) = vault.create_request(conv_a, sample_spec());
        assert_eq!(vault.list_pending(conv_a).len(), 1);
        assert!(vault.list_pending(conv_b).is_empty());

        let pwd = "s3cr3t-p@ssw0rd-value";
        let key = "-----BEGIN KEY-----\nexact-no-newline";
        let mut values = HashMap::new();
        values.insert("password".to_string(), pwd.to_string());
        values.insert("deploy_key".to_string(), key.to_string());
        // Optional field left empty string — must be allowed.
        values.insert("otp_note".to_string(), String::new());

        let summary = vault
            .submit_request(&request_id, values)
            .expect("submit succeeds");
        assert!(vault.list_pending(conv_a).is_empty());

        let outcome = rx.await.expect("receiver receives outcome");
        assert_eq!(outcome, SecretSubmissionOutcome::Submitted(summary.clone()));

        let summary_json = serde_json::to_string(&summary).expect("serialize summary");
        let debug_vault = format!("{vault:?}");
        let debug_summary = format!("{summary:?}");
        for text in [&summary_json, &debug_vault, &debug_summary] {
            assert!(!text.contains(pwd), "password leaked into: {text}");
            assert!(!text.contains(key), "key leaked into: {text}");
        }

        assert_eq!(summary.fields.len(), 3);

        // 1. SecretRef field
        let secret_ref = match &summary.fields[0] {
            DeliveredSecretField::SecretRef {
                field_id,
                secret_ref,
                ..
            } => {
                assert_eq!(field_id, "password");
                assert!(secret_ref.starts_with("sec_"));
                secret_ref.clone()
            }
            other => panic!("expected SecretRef delivery, got {other:?}"),
        };
        assert_eq!(
            vault.resolve_secret_ref(&secret_ref, Some(conv_a)).as_deref(),
            Some(pwd)
        );
        assert_eq!(
            vault.resolve_secret_ref(&secret_ref, None).as_deref(),
            Some(pwd)
        );
        assert_eq!(vault.resolve_secret_ref(&secret_ref, Some(conv_b)), None);

        // 2. File field: exact bytes, no trailing newline, trailing_newline == false
        let file_path = match &summary.fields[1] {
            DeliveredSecretField::File {
                field_id,
                file_path,
                trailing_newline,
                ..
            } => {
                assert_eq!(field_id, "deploy_key");
                assert!(!*trailing_newline);
                PathBuf::from(file_path)
            }
            other => panic!("expected File delivery, got {other:?}"),
        };
        let disk_bytes = fs::read(&file_path).expect("read secret file");
        assert_eq!(disk_bytes, key.as_bytes());
        assert!(!disk_bytes.ends_with(b"\n"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // 3. Optional empty field
        assert_eq!(
            summary.fields[2],
            DeliveredSecretField::Omitted {
                field_id: "otp_note".to_string()
            }
        );

        // JSON contract shape check
        let fields_val = serde_json::to_value(&summary.fields).expect("fields json");
        assert_eq!(fields_val[0]["delivery"], "secret_ref");
        assert_eq!(fields_val[0]["field_id"], "password");
        assert_eq!(fields_val[1]["delivery"], "file");
        assert_eq!(fields_val[1]["trailing_newline"], false);
        assert_eq!(fields_val[2]["delivery"], "omitted");

        // Revoking conversation removes ref & deletes temp file
        let revoked = vault.revoke_conversation(conv_a);
        assert_eq!(revoked.revoked_secret_refs, 1);
        assert_eq!(revoked.revoked_files, 1);
        assert_eq!(vault.resolve_secret_ref(&secret_ref, None), None);
        assert!(!file_path.exists());
    }

    #[test]
    fn missing_required_fields_are_all_reported_and_request_stays_open() {
        let vault = SecretVault::new();
        let conv = Uuid::new_v4();
        let (request_id, _rx) = vault.create_request(conv, sample_spec());

        let mut incomplete = HashMap::new();
        incomplete.insert("password".to_string(), String::new());
        // deploy_key omitted as well; otp_note is optional

        let err = vault
            .submit_request(&request_id, incomplete)
            .expect_err("must reject missing required fields");
        match err {
            SecretVaultError::MissingRequiredFields(missing) => {
                assert_eq!(
                    missing,
                    vec!["password".to_string(), "deploy_key".to_string()]
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }

        // Request remains pending so user can resubmit
        assert_eq!(vault.list_pending(conv).len(), 1);
    }

    #[test]
    fn pending_request_persists_even_if_waiter_receiver_is_dropped() {
        let vault = SecretVault::new();
        let conv = Uuid::new_v4();
        let (request_id, rx) = vault.create_request(
            conv,
            SecretRequestSpec {
                title: "API Key".to_string(),
                reason: None,
                fields: vec![SecretFieldSpec {
                    id: "token".to_string(),
                    label: "Token".to_string(),
                    description: None,
                    required: true,
                    placeholder: None,
                    delivery: SecretDeliveryMode::SecretRef,
                }],
            },
        );

        // Simulate turn ending / caller dropping waiter without cancelling prompt
        drop(rx);

        assert_eq!(vault.list_pending(conv).len(), 1);
        let mut values = HashMap::new();
        values.insert("token".to_string(), "tok_live_999".to_string());
        let summary = vault
            .submit_request(&request_id, values)
            .expect("submit succeeds even after receiver drop");
        let secret_ref = match &summary.fields[0] {
            DeliveredSecretField::SecretRef { secret_ref, .. } => secret_ref.clone(),
            other => panic!("unexpected field: {other:?}"),
        };
        assert_eq!(
            vault.resolve_secret_ref(&secret_ref, Some(conv)).as_deref(),
            Some("tok_live_999")
        );
    }

    #[tokio::test]
    async fn decline_notifies_waiter_and_clears_pending() {
        let vault = SecretVault::new();
        let conv = Uuid::new_v4();
        let (request_id, rx) = vault.create_request(conv, sample_spec());

        vault.decline_request(&request_id).expect("decline");
        assert!(vault.list_pending(conv).is_empty());
        assert_eq!(
            rx.await.expect("outcome"),
            SecretSubmissionOutcome::Declined {
                request_id: request_id.clone()
            }
        );
        assert!(matches!(
            vault.decline_request(&request_id),
            Err(SecretVaultError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn purge_expired_cleans_refs_files_and_pending_requests() {
        let temp = TempDir::new().expect("temp dir");
        let vault = SecretVault::with_config(SecretVaultConfig {
            secret_ref_ttl: Duration::seconds(-1),
            file_ttl: Duration::seconds(-1),
            pending_request_ttl: Duration::seconds(60),
            temp_root: Some(temp.path().to_path_buf()),
        });
        let conv = Uuid::new_v4();
        let (req_id, _rx) = vault.create_request(conv, sample_spec());

        let mut values = HashMap::new();
        values.insert("password".to_string(), "expired-pwd".to_string());
        values.insert("deploy_key".to_string(), "expired-key".to_string());
        let summary = vault.submit_request(&req_id, values).expect("submit");

        let secret_ref = match &summary.fields[0] {
            DeliveredSecretField::SecretRef { secret_ref, .. } => secret_ref.clone(),
            other => panic!("unexpected {other:?}"),
        };
        let file_path = match &summary.fields[1] {
            DeliveredSecretField::File { file_path, .. } => PathBuf::from(file_path),
            other => panic!("unexpected {other:?}"),
        };
        assert!(file_path.exists());

        // Expired secret_ref cannot be resolved
        assert_eq!(vault.resolve_secret_ref(&secret_ref, Some(conv)), None);

        let purged = vault.purge_expired();
        assert_eq!(purged.expired_files, 1);
        assert!(!file_path.exists());

        // Now test expired pending request
        let expired_vault = SecretVault::with_config(SecretVaultConfig {
            pending_request_ttl: Duration::seconds(-1),
            temp_root: Some(temp.path().to_path_buf()),
            ..Default::default()
        });
        let (stale_id, stale_rx) = expired_vault.create_request(conv, sample_spec());
        let purged_pending = expired_vault.purge_expired();
        assert_eq!(purged_pending.expired_pending_requests, 1);
        assert_eq!(
            stale_rx.await.expect("expired outcome"),
            SecretSubmissionOutcome::Expired {
                request_id: stale_id
            }
        );
    }

    #[test]
    fn drop_cleans_up_temp_files_and_revoke_is_conversation_isolated() {
        let temp = TempDir::new().expect("temp dir");
        let conv_a = Uuid::new_v4();
        let conv_b = Uuid::new_v4();

        let file_b: PathBuf;
        {
            let vault = SecretVault::with_config(SecretVaultConfig {
                temp_root: Some(temp.path().to_path_buf()),
                ..Default::default()
            });

            let file_spec = SecretRequestSpec {
                title: "Cert".to_string(),
                reason: None,
                fields: vec![SecretFieldSpec {
                    id: "cert".to_string(),
                    label: "Cert".to_string(),
                    description: None,
                    required: true,
                    placeholder: None,
                    delivery: SecretDeliveryMode::File,
                }],
            };

            let (req_a, _rx_a) = vault.create_request(conv_a, file_spec.clone());
            let (req_b, _rx_b) = vault.create_request(conv_b, file_spec);

            let mut vals_a = HashMap::new();
            vals_a.insert("cert".to_string(), "cert-a".to_string());
            let sum_a = vault.submit_request(&req_a, vals_a).expect("submit a");

            let mut vals_b = HashMap::new();
            vals_b.insert("cert".to_string(), "cert-b".to_string());
            let sum_b = vault.submit_request(&req_b, vals_b).expect("submit b");

            let file_a = match &sum_a.fields[0] {
                DeliveredSecretField::File { file_path, .. } => PathBuf::from(file_path),
                other => panic!("unexpected {other:?}"),
            };
            file_b = match &sum_b.fields[0] {
                DeliveredSecretField::File { file_path, .. } => PathBuf::from(file_path),
                other => panic!("unexpected {other:?}"),
            };

            vault.revoke_conversation(conv_a);
            assert!(!file_a.exists());
            assert!(file_b.exists());
        }

        // Dropping vault deletes remaining temp files
        assert!(!file_b.exists());
    }
}
