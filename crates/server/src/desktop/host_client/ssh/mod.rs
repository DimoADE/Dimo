use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    ConnectHostRequest, HOST_CLIENT_CHANGED, HostClientRuntime, format_ssh_host_config,
    ssh_host_alias,
};
use crate::desktop::{error::DesktopError, remote_desktop::RemoteDesktopRegistry};

pub mod download;
pub mod pipeline;
mod store;
pub mod transport;

#[cfg(test)]
mod tests;

pub const HOST_CLIENT_SSH_JOB_EVENT: &str = "host-client-ssh-job";
const CACHE_FILE_NAME: &str = "ssh-host-cache.json";
const HISTORY_KEY: &str = "config:history";
const HISTORY_LIMIT: usize = 12;

static SSH_RUNTIME: LazyLock<SshHostRuntime> = LazyLock::new(SshHostRuntime::new);

pub fn runtime() -> &'static SshHostRuntime {
    &SSH_RUNTIME
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn default_port() -> u16 {
    22
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshTargetInput {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub jump: String,
    #[serde(default)]
    pub data_dir: String,
    #[serde(default)]
    pub remember_password: bool,
}

impl SshTargetInput {
    pub fn normalized(&self) -> Self {
        Self {
            name: self.name.trim().to_string(),
            host: self.host.trim().to_string(),
            port: if self.port == 0 { 22 } else { self.port },
            user: self.user.trim().to_string(),
            password: self.password.clone(),
            jump: self.jump.trim().to_string(),
            data_dir: self.data_dir.trim().to_string(),
            remember_password: self.remember_password,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshSavedSettings {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub jump: String,
    #[serde(default)]
    pub data_dir: String,
    #[serde(default)]
    pub remember_password: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshHistoryRecord {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub jump: String,
    #[serde(default)]
    pub profile_id: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub at: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHistorySaveRequest {
    pub index: usize,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub jump: String,
    #[serde(default)]
    pub data_dir: String,
    #[serde(default)]
    pub profile_id: String,
    #[serde(default)]
    pub origin: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshEnsureRequest {
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshEnsureResult {
    pub origin: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshLoadResult {
    pub settings: SshSavedSettings,
    pub history: Vec<SshHistoryRecord>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTestResult {
    pub ok: bool,
    pub os: String,
    pub arch: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshJobStep {
    pub id: String,
    pub state: String,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshJobLogEntry {
    pub t: i64,
    pub step: Option<String>,
    pub stream: String,
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshProvisionJob {
    pub id: String,
    pub status: String,
    pub step: String,
    pub steps: Vec<SshJobStep>,
    pub log: Vec<SshJobLogEntry>,
    pub error: Option<String>,
    pub origin: Option<String>,
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addresses: Vec<String>,
    pub started_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SshProvisionStartResult {
    pub job_id: String,
    pub job: SshProvisionJob,
}

pub fn profile_name(name: &str, user: &str, host: &str) -> String {
    let named = name.trim();
    if !named.is_empty() {
        return named.to_string();
    }
    let user = user.trim();
    let host = host.trim();
    if !user.is_empty() && !host.is_empty() {
        format!("{user}@{host}")
    } else if !host.is_empty() {
        host.to_string()
    } else {
        user.to_string()
    }
}

pub fn same_history_target(left: &SshHistoryRecord, right: &SshHistoryRecord) -> bool {
    left.host == right.host
        && (if left.port == 0 { 22 } else { left.port })
            == (if right.port == 0 { 22 } else { right.port })
        && left.user == right.user
        && left.jump == right.jump
}

pub fn upsert_history(
    list: &[SshHistoryRecord],
    record: SshHistoryRecord,
    limit: usize,
) -> Vec<SshHistoryRecord> {
    if record.host.is_empty() || record.user.is_empty() {
        return list.to_vec();
    }
    let previous = list.iter().find(|entry| same_history_target(entry, &record));
    let merged = SshHistoryRecord {
        password: if !record.password.is_empty() {
            record.password
        } else {
            previous.map(|p| p.password.clone()).unwrap_or_default()
        },
        profile_id: if !record.profile_id.is_empty() {
            record.profile_id
        } else {
            previous.map(|p| p.profile_id.clone()).unwrap_or_default()
        },
        origin: if !record.origin.is_empty() {
            record.origin
        } else {
            previous.map(|p| p.origin.clone()).unwrap_or_default()
        },
        ..record
    };
    let mut next = Vec::with_capacity(limit.min(list.len() + 1));
    next.push(merged.clone());
    for entry in list {
        if !same_history_target(entry, &merged) && next.len() < limit {
            next.push(entry.clone());
        }
    }
    next
}

pub fn replace_history(
    list: &[SshHistoryRecord],
    index: usize,
    record: SshHistoryRecord,
    limit: usize,
) -> Vec<SshHistoryRecord> {
    if record.host.is_empty() || record.user.is_empty() {
        return list.to_vec();
    }
    let previous = list.get(index);
    let merged = SshHistoryRecord {
        password: if !record.password.is_empty() {
            record.password
        } else {
            previous.map(|p| p.password.clone()).unwrap_or_default()
        },
        profile_id: if !record.profile_id.is_empty() {
            record.profile_id
        } else {
            previous.map(|p| p.profile_id.clone()).unwrap_or_default()
        },
        origin: if !record.origin.is_empty() {
            record.origin
        } else {
            previous.map(|p| p.origin.clone()).unwrap_or_default()
        },
        ..record
    };
    let mut next = Vec::with_capacity(limit.min(list.len() + 1));
    next.push(merged.clone());
    for (entry_index, entry) in list.iter().enumerate() {
        if entry_index != index && !same_history_target(entry, &merged) && next.len() < limit {
            next.push(entry.clone());
        }
    }
    next
}

pub fn empty_job(id: String) -> SshProvisionJob {
    let now = now_millis();
    SshProvisionJob {
        id,
        status: "running".to_string(),
        step: pipeline::STEP_IDS[0].to_string(),
        steps: pipeline::STEP_IDS
            .iter()
            .map(|step_id| SshJobStep {
                id: (*step_id).to_string(),
                state: "pending".to_string(),
                detail: String::new(),
            })
            .collect(),
        log: Vec::new(),
        error: None,
        origin: None,
        profile_id: None,
        addresses: Vec::new(),
        started_at: now,
        updated_at: now,
    }
}

pub fn append_job_log(job: &mut SshProvisionJob, text: &str, step: Option<&str>, stream: &str) {
    let lines = pipeline::sanitize_remote_output(text);
    if lines.is_empty() {
        return;
    }
    let now = now_millis();
    let step_label = step.map(str::to_string).or_else(|| Some(job.step.clone()));
    for line in lines {
        let clipped: String = line.chars().take(pipeline::LINE_CAP).collect();
        job.log.push(SshJobLogEntry {
            t: now,
            step: step_label.clone(),
            stream: stream.to_string(),
            text: clipped,
        });
    }
    if job.log.len() > pipeline::LOG_CAP {
        let excess = job.log.len() - pipeline::LOG_CAP;
        job.log.drain(0..excess);
    }
    job.updated_at = now;
    if let Some(last_text) = job.log.last().map(|entry| entry.text.clone())
        && let Some(item) = job.steps.iter_mut().find(|entry| entry.id == job.step)
        && item.state == "running"
    {
        item.detail = last_text;
    }
}

pub fn mark_job_step(job: &mut SshProvisionJob, step: &str, state: &str, detail: &str) {
    job.step = step.to_string();
    job.updated_at = now_millis();
    if let Some(item) = job.steps.iter_mut().find(|entry| entry.id == step) {
        item.state = state.to_string();
        item.detail = detail.to_string();
    }
}

pub struct SshHostRuntime {
    store_path: PathBuf,
    store_lock: Mutex<()>,
    client: reqwest::Client,
    sessions: Mutex<HashMap<String, Arc<transport::SshSession>>>,
    jobs: Mutex<HashMap<String, SshProvisionJob>>,
    job_cancels: Mutex<HashMap<String, CancellationToken>>,
    job_sessions: Mutex<HashMap<String, String>>,
}

impl Default for SshHostRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl SshHostRuntime {
    pub fn new() -> Self {
        Self::with_path(utils::assets::asset_dir().join(CACHE_FILE_NAME))
    }

    pub fn with_path(store_path: PathBuf) -> Self {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        Self {
            store_path,
            store_lock: Mutex::new(()),
            client: crate::http_client::configured_streaming_client_builder()
                .connect_timeout(Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| crate::http_client::shared_http_client().clone()),
            sessions: Mutex::new(HashMap::new()),
            jobs: Mutex::new(HashMap::new()),
            job_cancels: Mutex::new(HashMap::new()),
            job_sessions: Mutex::new(HashMap::new()),
        }
    }

    async fn load_store(
        &self,
        pool: Option<&SqlitePool>,
    ) -> Result<store::SshCacheStore, DesktopError> {
        let _guard = self.store_lock.lock().await;
        store::load_store_unlocked(&self.store_path, pool).await
    }

    async fn load_store_unlocked(
        &self,
        pool: Option<&SqlitePool>,
    ) -> Result<store::SshCacheStore, DesktopError> {
        store::load_store_unlocked(&self.store_path, pool).await
    }

    async fn save_store_unlocked(&self, cache: &store::SshCacheStore) -> Result<(), DesktopError> {
        store::save_store_unlocked(&self.store_path, cache).await
    }

    fn hydrate_history(cache: &store::SshCacheStore) -> Vec<SshHistoryRecord> {
        store::hydrate_history(cache)
    }

    async fn resolve_password(
        &self,
        pool: Option<&SqlitePool>,
        user: &str,
        host: &str,
        port: u16,
        jump: &str,
        supplied: &str,
    ) -> String {
        if !supplied.is_empty() {
            return supplied.to_string();
        }
        let Ok(store) = self.load_store(pool).await else {
            return String::new();
        };
        let key = transport::secret_key(user, host, port);
        if let Some(secret) = store.secrets.get(&key)
            && !secret.is_empty()
        {
            return secret.clone();
        }
        let needle = SshHistoryRecord {
            host: host.trim().to_string(),
            port: if port == 0 { 22 } else { port },
            user: user.trim().to_string(),
            jump: jump.trim().to_string(),
            ..SshHistoryRecord::default()
        };
        store
            .history
            .iter()
            .find(|entry| same_history_target(entry, &needle) && !entry.password.is_empty())
            .map(|entry| entry.password.clone())
            .unwrap_or_default()
    }

    async fn open_session(
        &self,
        pool: Option<&SqlitePool>,
        user: &str,
        host: &str,
        port: u16,
        jump: &str,
        supplied_password: &str,
    ) -> Result<(Arc<transport::SshSession>, String), String> {
        let password = self
            .resolve_password(pool, user, host, port, jump, supplied_password)
            .await;
        let dest = transport::SshDestination {
            host: host.trim().to_string(),
            user: user.trim().to_string(),
            port: if port == 0 { 22 } else { port },
            jump: jump.trim().to_string(),
            password,
        };
        let key = dest.cache_key();
        let mut sessions = self.sessions.lock().await;
        if let Some(existing) = sessions.get(&key) {
            return Ok((existing.clone(), key));
        }
        let session = Arc::new(transport::SshSession::new(dest)?);
        sessions.insert(key.clone(), session.clone());
        Ok((session, key))
    }

    async fn forget_target(&self, user: &str, host: &str, port: u16) {
        let prefix = transport::session_prefix(user, host, port);
        let removed: Vec<Arc<transport::SshSession>> = {
            let mut sessions = self.sessions.lock().await;
            let keys: Vec<String> = sessions
                .keys()
                .filter(|key| key.starts_with(&prefix))
                .cloned()
                .collect();
            keys.into_iter()
                .filter_map(|key| sessions.remove(&key))
                .collect()
        };
        for session in removed {
            session.close().await;
        }
    }

    async fn live_origin_from_sessions(&self, user: &str, host: &str, port: u16) -> Option<String> {
        let prefix = transport::session_prefix(user, host, port);
        let matching: Vec<Arc<transport::SshSession>> = {
            let sessions = self.sessions.lock().await;
            sessions
                .iter()
                .filter(|(key, _)| key.starts_with(&prefix))
                .map(|(_, session)| session.clone())
                .collect()
        };
        for session in matching {
            for origin in session.live_origins().await {
                if pipeline::health_check(&self.client, &origin).await {
                    return Some(origin);
                }
            }
        }
        None
    }

    pub async fn load(&self, pool: Option<&SqlitePool>) -> Result<SshLoadResult, DesktopError> {
        let store = self.load_store(pool).await?;
        let history = Self::hydrate_history(&store);
        Ok(SshLoadResult {
            settings: store.settings,
            history,
        })
    }

    pub async fn test_login(
        &self,
        pool: Option<&SqlitePool>,
        input: SshTargetInput,
    ) -> Result<SshTestResult, DesktopError> {
        let target = input.normalized();
        if target.host.is_empty() || target.user.is_empty() {
            return Err(DesktopError::BadRequest(
                "host and user are required".to_string(),
            ));
        }
        self.forget_target(&target.user, &target.host, target.port)
            .await;
        let (session, key) = self
            .open_session(
                pool,
                &target.user,
                &target.host,
                target.port,
                &target.jump,
                &target.password,
            )
            .await
            .map_err(DesktopError::BadRequest)?;
        let cancel = CancellationToken::new();
        let mut sink = |_stream: &str, _chunk: &str| {};
        let result = pipeline::probe_remote(&session, &cancel, &mut sink).await;
        {
            let mut sessions = self.sessions.lock().await;
            sessions.remove(&key);
        }
        session.close().await;
        let seen = result.map_err(DesktopError::BadRequest)?;
        Ok(SshTestResult {
            ok: true,
            os: seen.os,
            arch: seen.arch,
        })
    }

    pub async fn start_provision(
        &'static self,
        pool: SqlitePool,
        host_client: &'static HostClientRuntime,
        registry: Arc<RemoteDesktopRegistry>,
        events: Arc<crate::HostEventBus>,
        caller_window: String,
        input: SshTargetInput,
    ) -> Result<SshProvisionStartResult, DesktopError> {
        let target = input.normalized();
        if target.host.is_empty() || target.user.is_empty() {
            return Err(DesktopError::BadRequest(
                "host and user are required".to_string(),
            ));
        }
        let job_id = Uuid::new_v4().simple().to_string()[..12].to_string();
        let job = empty_job(job_id.clone());
        let cancel = CancellationToken::new();
        {
            self.jobs.lock().await.insert(job_id.clone(), job.clone());
            self.job_cancels
                .lock()
                .await
                .insert(job_id.clone(), cancel.clone());
        }
        events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);

        let spawned_job_id = job_id.clone();
        tokio::spawn(async move {
            let outcome = self
                .run_provision_job(
                    &spawned_job_id,
                    &pool,
                    host_client,
                    &registry,
                    &events,
                    &caller_window,
                    &target,
                    &cancel,
                )
                .await;

            self.job_cancels.lock().await.remove(&spawned_job_id);
            self.job_sessions.lock().await.remove(&spawned_job_id);

            match outcome {
                Ok((profile_id, origin)) => {
                    let _ = self
                        .record_completion(&pool, &target, &profile_id, &origin)
                        .await;
                    let snapshot = {
                        let mut jobs = self.jobs.lock().await;
                        if let Some(job) = jobs.get_mut(&spawned_job_id) {
                            job.status = "completed".to_string();
                            job.profile_id = Some(profile_id);
                            job.origin = Some(origin);
                            job.updated_at = now_millis();
                            Some(job.clone())
                        } else {
                            None
                        }
                    };
                    if let Some(job) = snapshot {
                        events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
                    }
                    events.emit(HOST_CLIENT_CHANGED, ());
                }
                Err(error) => {
                    let is_cancelled = cancel.is_cancelled() || error == "cancelled";
                    let status = if is_cancelled { "cancelled" } else { "failed" };
                    let _ = self.record_history(&pool, &target, "", "", status).await;
                    let snapshot = {
                        let mut jobs = self.jobs.lock().await;
                        if let Some(job) = jobs.get_mut(&spawned_job_id) {
                            job.status = status.to_string();
                            job.error = Some(error);
                            job.updated_at = now_millis();
                            Some(job.clone())
                        } else {
                            None
                        }
                    };
                    if let Some(job) = snapshot {
                        events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
                    }
                }
            }
        });

        Ok(SshProvisionStartResult { job_id, job })
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_provision_job(
        &self,
        job_id: &str,
        pool: &SqlitePool,
        host_client: &HostClientRuntime,
        registry: &RemoteDesktopRegistry,
        events: &crate::HostEventBus,
        caller_window: &str,
        target: &SshTargetInput,
        cancel: &CancellationToken,
    ) -> Result<(String, String), String> {
        let (session, session_key) = self
            .open_session(
                Some(pool),
                &target.user,
                &target.host,
                target.port,
                &target.jump,
                &target.password,
            )
            .await?;
        self.job_sessions
            .lock()
            .await
            .insert(job_id.to_string(), session_key);

        if !target.password.is_empty() {
            let _ = self
                .store_secret(Some(pool), &target.user, &target.host, target.port, &target.password)
                .await;
        }

        // Step 1: probe
        self.emit_step_start(job_id, "probe", "Checking remote login and architecture", events)
            .await;
        let mut seen = {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
            let log_task = self.spawn_log_forwarder(job_id, "probe", events, &mut rx);
            let mut sink = |stream: &str, text: &str| {
                let _ = tx.send((stream.to_string(), text.to_string()));
            };
            let res = pipeline::probe_remote(&session, cancel, &mut sink).await;
            drop(tx);
            let _ = log_task.await;
            match res {
                Ok(val) => val,
                Err(error) => {
                    self.emit_step_failed(job_id, "probe", &error, events).await;
                    return Err(error);
                }
            }
        };
        let probe_detail = format!("{}/{}", seen.os, seen.arch);
        self.emit_step_done(job_id, "probe", &probe_detail, events)
            .await;

        // Step 2: install
        self.emit_step_start(
            job_id,
            "install",
            "Installing Host family on the remote machine",
            events,
        )
        .await;
        let install_output = {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
            let log_task = self.spawn_log_forwarder(job_id, "install", events, &mut rx);
            let mut sink = |stream: &str, text: &str| {
                let _ = tx.send((stream.to_string(), text.to_string()));
            };
            let res = pipeline::install_remote(&self.client, &session, &mut seen, cancel, &mut sink)
                .await;
            drop(tx);
            let _ = log_task.await;
            match res {
                Ok(val) => val,
                Err(error) => {
                    self.emit_step_failed(job_id, "install", &error, events)
                        .await;
                    return Err(error);
                }
            }
        };
        let install_detail = if install_output.contains("already-installed") {
            if seen.reuse_existing {
                "kept existing Host"
            } else {
                "already installed"
            }
        } else {
            "installed"
        };
        self.emit_step_done(job_id, "install", install_detail, events)
            .await;

        // Step 3: start
        self.emit_step_start(job_id, "start", "Starting the remote Host", events)
            .await;
        let start_output = {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
            let log_task = self.spawn_log_forwarder(job_id, "start", events, &mut rx);
            let mut sink = |stream: &str, text: &str| {
                let _ = tx.send((stream.to_string(), text.to_string()));
            };
            let res = pipeline::start_remote(
                &session,
                &target.data_dir,
                seen.reuse_existing,
                cancel,
                &mut sink,
            )
            .await;
            drop(tx);
            let _ = log_task.await;
            match res {
                Ok(val) => val,
                Err(error) => {
                    self.emit_step_failed(job_id, "start", &error, events).await;
                    return Err(error);
                }
            }
        };
        let advertised = pipeline::parse_advertised_addresses(&start_output);
        {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                job.addresses = advertised.clone();
            }
        }
        let start_label = if start_output.contains("already-running") {
            "already running"
        } else {
            "started"
        };
        let start_detail = advertised
            .first()
            .map(|first| format!("{start_label} {first}"))
            .unwrap_or_else(|| start_label.to_string());
        self.emit_step_done(job_id, "start", &start_detail, events)
            .await;

        // Step 4: tunnel
        self.emit_step_start(job_id, "tunnel", "Opening a local SSH tunnel", events)
            .await;
        let origin = match session
            .forward(pipeline::default_remote_port(), cancel)
            .await
        {
            Ok(origin) => origin,
            Err(error) => {
                self.emit_step_failed(job_id, "tunnel", &error, events)
                    .await;
                return Err(error);
            }
        };
        {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                job.origin = Some(origin.clone());
            }
        }
        self.emit_step_done(job_id, "tunnel", &origin, events).await;

        // Step 5: pair
        self.emit_step_start(job_id, "pair", "Requesting a workstation pairing token", events)
            .await;
        let pairing_token = {
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();
            let log_task = self.spawn_log_forwarder(job_id, "pair", events, &mut rx);
            let mut sink = |stream: &str, text: &str| {
                let _ = tx.send((stream.to_string(), text.to_string()));
            };
            let token_res = pipeline::read_host_token(&session, cancel, &mut sink).await;
            drop(tx);
            let _ = log_task.await;
            let host_token = match token_res {
                Ok(t) => t,
                Err(error) => {
                    self.emit_step_failed(job_id, "pair", &error, events).await;
                    return Err(error);
                }
            };
            match pipeline::issue_pairing(&self.client, &origin, &host_token, cancel).await {
                Ok(code) => code,
                Err(error) => {
                    self.emit_step_failed(job_id, "pair", &error, events).await;
                    return Err(error);
                }
            }
        };
        self.emit_step_done(job_id, "pair", "workstation", events)
            .await;

        // Step 6: save
        self.emit_step_start(job_id, "save", "Saving the SSH Host", events)
            .await;
        let advertised_origin =
            pipeline::pick_durable_origin(&advertised, &target.host, pipeline::default_remote_port());
        let name = profile_name(&target.name, &target.user, &target.host);
        let mut provision = serde_json::Map::new();
        provision.insert("host".to_string(), json!(target.host));
        provision.insert("port".to_string(), json!(target.port));
        provision.insert("user".to_string(), json!(target.user));
        if !target.jump.is_empty() {
            provision.insert("jump".to_string(), json!(target.jump));
        }
        if !target.data_dir.is_empty() {
            provision.insert("dataDir".to_string(), json!(target.data_dir));
        }
        provision.insert("servicePort".to_string(), json!(pipeline::default_remote_port()));
        if !advertised.is_empty() {
            provision.insert("addresses".to_string(), json!(advertised));
        }
        let saved_profile = match host_client
            .upsert_provisioned(
                None,
                if !advertised_origin.is_empty() {
                    advertised_origin
                } else {
                    origin.clone()
                },
                Some(name.clone()),
                "ssh".to_string(),
                Some(serde_json::Value::Object(provision)),
            )
            .await
        {
            Ok(profile) => profile,
            Err(error) => {
                let message = error.to_string();
                self.emit_step_failed(job_id, "save", &message, events)
                    .await;
                return Err(message);
            }
        };
        pipeline::persist_user_ssh_host_file(
            &saved_profile.id,
            &name,
            &target.host,
            &target.user,
            target.port,
            &target.jump,
        );
        {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                job.profile_id = Some(saved_profile.id.clone());
            }
        }
        self.emit_step_done(job_id, "save", &name, events).await;

        // Step 7: connect (redeems one-time pairing token and persists device credential on Host)
        self.emit_step_start(
            job_id,
            "connect",
            "Opening a window for the remote Host",
            events,
        )
        .await;
        let connect_result = host_client
            .connect(
                caller_window,
                registry,
                ConnectHostRequest {
                    origin: Some(origin.clone()),
                    token: Some(pairing_token),
                    profile_id: Some(saved_profile.id.clone()),
                    endpoints: Vec::new(),
                },
            )
            .await;
        let connected = match connect_result {
            Ok(res) => res,
            Err(error) => {
                let message = error.to_string();
                self.emit_step_failed(job_id, "connect", &message, events)
                    .await;
                return Err(message);
            }
        };
        let _ = host_client
            .bind_saved_profile_window(registry, &connected.profile.id)
            .await;
        self.emit_step_done(job_id, "connect", &origin, events)
            .await;

        Ok((connected.profile.id, origin))
    }

    fn spawn_log_forwarder(
        &self,
        job_id: &str,
        step: &str,
        events: &crate::HostEventBus,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<(String, String)>,
    ) -> tokio::task::JoinHandle<()> {
        // Swap out receiver so the spawned task owns it while the caller holds tx.
        let (_dummy_tx, dummy_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut owned_rx = std::mem::replace(rx, dummy_rx);
        let job_id = job_id.to_string();
        let step = step.to_string();
        let events_ref = events.clone();
        // Safe because SshHostRuntime is only used for `'static` jobs when spawning.
        // We push log lines back via the global runtime or directly into self.jobs via pointer-free design:
        // Actually, let's collect into `runtime()` — note `run_provision_job` is only called on `runtime()`.
        tokio::spawn(async move {
            while let Some((stream, text)) = owned_rx.recv().await {
                let snapshot = {
                    let mut jobs = runtime().jobs.lock().await;
                    if let Some(job) = jobs.get_mut(&job_id) {
                        append_job_log(job, &text, Some(&step), &stream);
                        Some(job.clone())
                    } else {
                        None
                    }
                };
                if let Some(job) = snapshot {
                    events_ref.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
                }
            }
        })
    }

    async fn emit_step_start(
        &self,
        job_id: &str,
        step: &str,
        message: &str,
        events: &crate::HostEventBus,
    ) {
        let snapshot = {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                mark_job_step(job, step, "running", "");
                append_job_log(job, message, Some(step), "stdout");
                Some(job.clone())
            } else {
                None
            }
        };
        if let Some(job) = snapshot {
            events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
        }
    }

    async fn emit_step_done(
        &self,
        job_id: &str,
        step: &str,
        detail: &str,
        events: &crate::HostEventBus,
    ) {
        let snapshot = {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                mark_job_step(job, step, "done", detail);
                Some(job.clone())
            } else {
                None
            }
        };
        if let Some(job) = snapshot {
            events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
        }
    }

    async fn emit_step_failed(
        &self,
        job_id: &str,
        step: &str,
        error: &str,
        events: &crate::HostEventBus,
    ) {
        let snapshot = {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                append_job_log(job, error, Some(step), "stderr");
                mark_job_step(job, step, "failed", error);
                Some(job.clone())
            } else {
                None
            }
        };
        if let Some(job) = snapshot {
            events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
        }
    }

    pub async fn job_status(&self, job_id: &str) -> Option<SshProvisionJob> {
        self.jobs.lock().await.get(job_id).cloned()
    }

    pub async fn cancel_job(
        &self,
        job_id: &str,
        events: &crate::HostEventBus,
    ) -> Result<bool, DesktopError> {
        if let Some(token) = self.job_cancels.lock().await.remove(job_id) {
            token.cancel();
        }
        let session_key = self.job_sessions.lock().await.remove(job_id);
        if let Some(key) = session_key {
            let still_used = self
                .job_sessions
                .lock()
                .await
                .values()
                .any(|value| value == &key);
            if !still_used {
                let removed = self.sessions.lock().await.remove(&key);
                if let Some(session) = removed {
                    session.close().await;
                }
            }
        }
        let snapshot = {
            let mut jobs = self.jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id)
                && job.status == "running"
            {
                job.status = "cancelled".to_string();
                job.error = Some("cancelled".to_string());
                job.updated_at = now_millis();
                Some(job.clone())
            } else {
                None
            }
        };
        if let Some(job) = snapshot {
            events.emit(HOST_CLIENT_SSH_JOB_EVENT, &job);
        }
        Ok(true)
    }

    async fn store_secret(
        &self,
        pool: Option<&SqlitePool>,
        user: &str,
        host: &str,
        port: u16,
        password: &str,
    ) -> Result<(), DesktopError> {
        let _guard = self.store_lock.lock().await;
        let mut store = self.load_store_unlocked(pool).await?;
        let key = transport::secret_key(user, host, port);
        if password.is_empty() {
            store.secrets.remove(&key);
        } else {
            store.secrets.insert(key, password.to_string());
        }
        self.save_store_unlocked(&store).await
    }

    async fn record_completion(
        &self,
        pool: &SqlitePool,
        target: &SshTargetInput,
        profile_id: &str,
        origin: &str,
    ) -> Result<(), DesktopError> {
        let _guard = self.store_lock.lock().await;
        let mut store = self.load_store_unlocked(Some(pool)).await?;
        store.settings = SshSavedSettings {
            name: target.name.clone(),
            host: target.host.clone(),
            port: target.port,
            user: target.user.clone(),
            jump: target.jump.clone(),
            data_dir: target.data_dir.clone(),
            remember_password: target.remember_password,
        };
        if !target.password.is_empty() {
            store.secrets.insert(
                transport::secret_key(&target.user, &target.host, target.port),
                target.password.clone(),
            );
        }
        let record = SshHistoryRecord {
            name: profile_name(&target.name, &target.user, &target.host),
            host: target.host.clone(),
            port: target.port,
            user: target.user.clone(),
            password: target.password.clone(),
            jump: target.jump.clone(),
            profile_id: profile_id.to_string(),
            origin: origin.to_string(),
            status: "completed".to_string(),
            at: now_millis(),
        };
        store.history = upsert_history(&store.history, record, HISTORY_LIMIT);
        self.save_store_unlocked(&store).await
    }

    async fn record_history(
        &self,
        pool: &SqlitePool,
        target: &SshTargetInput,
        profile_id: &str,
        origin: &str,
        status: &str,
    ) -> Result<(), DesktopError> {
        let _guard = self.store_lock.lock().await;
        let mut store = self.load_store_unlocked(Some(pool)).await?;
        let record = SshHistoryRecord {
            name: profile_name(&target.name, &target.user, &target.host),
            host: target.host.clone(),
            port: target.port,
            user: target.user.clone(),
            password: target.password.clone(),
            jump: target.jump.clone(),
            profile_id: profile_id.to_string(),
            origin: origin.to_string(),
            status: status.to_string(),
            at: now_millis(),
        };
        store.history = upsert_history(&store.history, record, HISTORY_LIMIT);
        self.save_store_unlocked(&store).await
    }

    pub async fn save_history(
        &self,
        pool: Option<&SqlitePool>,
        host_client: &HostClientRuntime,
        req: SshHistorySaveRequest,
    ) -> Result<Vec<SshHistoryRecord>, DesktopError> {
        let host = req.host.trim().to_string();
        let user = req.user.trim().to_string();
        if host.is_empty() || user.is_empty() {
            return Err(DesktopError::BadRequest(
                "host and user are required".to_string(),
            ));
        }
        let port = if req.port == 0 { 22 } else { req.port };
        let jump = req.jump.trim().to_string();
        let name = profile_name(&req.name, &user, &host);

        let previous = {
            let store = self.load_store(pool).await?;
            store
                .history
                .get(req.index)
                .cloned()
                .ok_or_else(|| DesktopError::NotFound("history entry is missing".to_string()))?
        };

        self.forget_target(&previous.user, &previous.host, previous.port)
            .await;
        self.forget_target(&user, &host, port).await;

        // Update matching saved Host profile if one exists.
        let mut updated_profile_id = if !req.profile_id.trim().is_empty() {
            req.profile_id.trim().to_string()
        } else {
            previous.profile_id.clone()
        };
        let mut updated_origin = if !req.origin.trim().is_empty() {
            req.origin.trim().to_string()
        } else {
            previous.origin.clone()
        };

        if let Ok(profiles) = host_client.list_profiles().await
            && let Some(matched) = find_matching_profile(&profiles, &previous)
        {
            let mut provision = matched
                .provision
                .as_ref()
                .and_then(serde_json::Value::as_object)
                .cloned()
                .unwrap_or_default();
            provision.insert("host".to_string(), json!(host));
            provision.insert("port".to_string(), json!(port));
            provision.insert("user".to_string(), json!(user));
            if jump.is_empty() {
                provision.remove("jump");
            } else {
                provision.insert("jump".to_string(), json!(jump));
            }
            if let Ok(saved) = host_client
                .upsert_provisioned(
                    Some(&matched.id),
                    matched.origin.clone(),
                    Some(name.clone()),
                    "ssh".to_string(),
                    Some(serde_json::Value::Object(provision)),
                )
                .await
            {
                updated_profile_id = saved.id.clone();
                updated_origin = saved.origin.clone();
                pipeline::persist_user_ssh_host_file(&saved.id, &name, &host, &user, port, &jump);
            }
        }

        let _guard = self.store_lock.lock().await;
        let mut store = self.load_store_unlocked(pool).await?;
        let next_key = transport::secret_key(&user, &host, port);
        if req.password.is_empty() {
            store.secrets.remove(&next_key);
        } else {
            store.secrets.insert(next_key.clone(), req.password.clone());
        }
        let prev_key = transport::secret_key(&previous.user, &previous.host, previous.port);
        if prev_key != next_key {
            store.secrets.remove(&prev_key);
        }

        let record = SshHistoryRecord {
            name,
            host,
            port,
            user,
            password: req.password,
            jump,
            profile_id: updated_profile_id,
            origin: updated_origin,
            status: if previous.status.is_empty() {
                "completed".to_string()
            } else {
                previous.status
            },
            at: now_millis(),
        };
        store.history = replace_history(&store.history, req.index, record, HISTORY_LIMIT);
        self.save_store_unlocked(&store).await?;
        Ok(Self::hydrate_history(&store))
    }

    pub async fn ensure(
        &self,
        pool: Option<&SqlitePool>,
        host_client: &HostClientRuntime,
        req: SshEnsureRequest,
    ) -> Result<SshEnsureResult, DesktopError> {
        let profile_id = req
            .profile_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| DesktopError::BadRequest("profileId is required".to_string()))?;
        let profile = host_client
            .profile(profile_id)
            .await?
            .ok_or_else(|| DesktopError::NotFound("saved Host was not found".to_string()))?;
        let provision = profile
            .provision
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        let host = provision
            .get("host")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let user = provision
            .get("user")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        if host.is_empty() || user.is_empty() {
            return Err(DesktopError::BadRequest(
                "host and user are required".to_string(),
            ));
        }
        let port = provision
            .get("port")
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .filter(|v| *v > 0)
            .unwrap_or(22);
        let jump = provision
            .get("jump")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let data_dir = provision
            .get("dataDir")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        let existing_addresses: Vec<String> = provision
            .get("addresses")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let stored = profile.origin.trim().trim_end_matches('/');
        if pipeline::is_loopback_origin(stored) {
            let candidate = pipeline::connectable_origin(stored);
            if !candidate.is_empty() && pipeline::health_check(&self.client, &candidate).await {
                return Ok(SshEnsureResult { origin: candidate });
            }
        }
        if let Some(live) = self.live_origin_from_sessions(&user, &host, port).await {
            return Ok(SshEnsureResult { origin: live });
        }

        self.forget_target(&user, &host, port).await;
        let supplied_password = req.password.as_deref().unwrap_or("");
        let (session, _) = self
            .open_session(pool, &user, &host, port, &jump, supplied_password)
            .await
            .map_err(DesktopError::BadRequest)?;
        let cancel = CancellationToken::new();
        let mut sink = |_stream: &str, _chunk: &str| {};
        let start_output = pipeline::start_remote(&session, &data_dir, false, &cancel, &mut sink)
            .await
            .map_err(DesktopError::BadRequest)?;
        let advertised = pipeline::parse_advertised_addresses(&start_output);
        let tunnel_origin = session
            .forward(pipeline::default_remote_port(), &cancel)
            .await
            .map_err(DesktopError::BadRequest)?;
        if !pipeline::health_check(&self.client, &tunnel_origin).await {
            return Err(DesktopError::BadRequest(
                "remote Host did not become healthy".to_string(),
            ));
        }

        let addresses = if !advertised.is_empty() {
            advertised
        } else {
            existing_addresses
        };
        let advertised_origin =
            pipeline::pick_durable_origin(&addresses, &host, pipeline::default_remote_port());
        let name = profile_name(&profile.name, &user, &host);
        let mut next_provision = serde_json::Map::new();
        next_provision.insert("host".to_string(), json!(host));
        next_provision.insert("port".to_string(), json!(port));
        next_provision.insert("user".to_string(), json!(user));
        if !jump.is_empty() {
            next_provision.insert("jump".to_string(), json!(jump));
        }
        if !data_dir.is_empty() {
            next_provision.insert("dataDir".to_string(), json!(data_dir));
        }
        next_provision.insert(
            "servicePort".to_string(),
            json!(pipeline::default_remote_port()),
        );
        if !addresses.is_empty() {
            next_provision.insert("addresses".to_string(), json!(addresses));
        }
        if let Ok(saved) = host_client
            .upsert_provisioned(
                Some(&profile.id),
                if !advertised_origin.is_empty() {
                    advertised_origin
                } else {
                    tunnel_origin.clone()
                },
                Some(name.clone()),
                "ssh".to_string(),
                Some(serde_json::Value::Object(next_provision)),
            )
            .await
        {
            pipeline::persist_user_ssh_host_file(&saved.id, &name, &host, &user, port, &jump);
        }

        Ok(SshEnsureResult {
            origin: tunnel_origin,
        })
    }

    pub async fn shutdown(&self) {
        let cancels: Vec<CancellationToken> = self
            .job_cancels
            .lock()
            .await
            .drain()
            .map(|(_, token)| token)
            .collect();
        for token in cancels {
            token.cancel();
        }
        let sessions: Vec<Arc<transport::SshSession>> = self
            .sessions
            .lock()
            .await
            .drain()
            .map(|(_, session)| session)
            .collect();
        for session in sessions {
            session.close().await;
        }
        self.job_sessions.lock().await.clear();
    }
}

fn find_matching_profile<'a>(
    profiles: &'a [super::HostClientProfileView],
    entry: &SshHistoryRecord,
) -> Option<&'a super::HostClientProfileView> {
    if !entry.profile_id.is_empty()
        && let Some(by_id) = profiles.iter().find(|p| p.id == entry.profile_id)
    {
        return Some(by_id);
    }
    profiles.iter().find(|profile| {
        if profile.provision_kind.as_deref() != Some("ssh") {
            return false;
        }
        let Some(prov) = profile.provision.as_ref().and_then(serde_json::Value::as_object) else {
            return false;
        };
        let host = prov
            .get("host")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let user = prov
            .get("user")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let port = prov
            .get("port")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(22) as u16;
        let jump = prov
            .get("jump")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        host == entry.host
            && user == entry.user
            && port == (if entry.port == 0 { 22 } else { entry.port })
            && jump == entry.jump
    })
}
