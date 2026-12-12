use std::path::PathBuf;

use agents::{AgentTerminalId, terminal::agent_terminal_registry};
use application::ApplicationError;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use db::models::workspace_repo::WorkspaceRepo;
use deployment::Deployment;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::domains::{ServerApplicationDomains, internal_error, parse, serialize};

impl ServerApplicationDomains {
    pub(super) async fn create_terminal(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: CreateTerminalArgs = parse(args)?;
        if args.shell.as_deref() == Some("warp") {
            return Err(ApplicationError::bad_request(
                "Warp is an external terminal; use open_external_terminal".to_string(),
            ));
        }
        let working_dir = match args.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(custom_cwd) => {
                let candidate = std::path::PathBuf::from(custom_cwd);
                if candidate.is_dir() {
                    candidate
                } else {
                    self.resolve_terminal_working_dir(args.workspace_id).await?
                }
            }
            None => self.resolve_terminal_working_dir(args.workspace_id).await?,
        };
        let operation =
            services::services::workspace_lifecycle::workspace_operation(args.workspace_id);
        let _permit = operation.read().await;
        self.require_workspace(args.workspace_id).await?;
        let (session_id, output_rx) = self
            .deployment
            .pty()
            .create_session(
                working_dir,
                args.cols.unwrap_or(80),
                args.rows.unwrap_or(24),
                args.shell,
                args.session_id,
                args.initial_command,
            )
            .await
            .map_err(internal_error)?;
        crate::host::events::spawn_terminal_output_bridge(
            self.events.clone(),
            &self.terminal_bridges,
            session_id,
            output_rx,
        );
        serialize(session_id)
    }

    pub(super) async fn attach_terminal(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: TerminalSessionArgs = parse(args)?;
        if self.deployment.pty().session_exists(&args.session_id) {
            let output_rx = self
                .deployment
                .pty()
                .subscribe_output(args.session_id)
                .await
                .map_err(internal_error)?;
            crate::host::events::spawn_terminal_output_bridge(
                self.events.clone(),
                &self.terminal_bridges,
                args.session_id,
                output_rx,
            );
            return serialize(args.session_id);
        }

        let terminal_id = AgentTerminalId(args.session_id);
        let output_rx = agent_terminal_registry()
            .subscribe_output(terminal_id)
            .await
            .ok_or_else(|| ApplicationError::not_found(format!("terminal {}", args.session_id)))?;
        crate::host::events::spawn_terminal_output_bridge(
            self.events.clone(),
            &self.terminal_bridges,
            args.session_id,
            output_rx,
        );
        serialize(args.session_id)
    }

    pub(super) async fn snapshot_terminal(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: SnapshotTerminalArgs = parse(args)?;
        let snapshot = if self.deployment.pty().session_exists(&args.session_id) {
            self.deployment.pty().snapshot(args.session_id)
        } else if let Some(snapshot) = agent_terminal_registry()
            .host_snapshot(AgentTerminalId(args.session_id))
            .await
        {
            snapshot
        } else {
            agents::HostTerminalSnapshot::missing()
        };
        if args.lines.is_none() && args.decode != Some(true) {
            return serialize(snapshot);
        }
        Ok(decode_terminal_snapshot(
            args.session_id,
            &snapshot,
            args.lines.unwrap_or(200),
        ))
    }

    pub(super) async fn write_terminal(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: WriteTerminalArgs = parse(args)?;
        if agent_terminal_registry()
            .exists(AgentTerminalId(args.session_id))
            .await
        {
            return Err(ApplicationError::bad_request(
                "Agent terminal is read-only in the embedded terminal panel".to_string(),
            ));
        }
        let bytes = BASE64
            .decode(args.data.as_bytes())
            .map_err(|error| ApplicationError::bad_request(error.to_string()))?;
        self.deployment
            .pty()
            .write(args.session_id, &bytes)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn resize_terminal(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: ResizeTerminalArgs = parse(args)?;
        if agent_terminal_registry()
            .exists(AgentTerminalId(args.session_id))
            .await
        {
            return Ok(Value::Null);
        }
        self.deployment
            .pty()
            .resize(args.session_id, args.cols, args.rows)
            .await
            .map_err(internal_error)?;
        Ok(Value::Null)
    }

    pub(super) async fn close_terminal(&self, args: Value) -> Result<Value, ApplicationError> {
        let args: TerminalSessionArgs = parse(args)?;
        if agent_terminal_registry()
            .exists(AgentTerminalId(args.session_id))
            .await
        {
            return Ok(Value::Null);
        }
        self.deployment
            .pty()
            .close_session(args.session_id)
            .await
            .map_err(internal_error)?;
        self.terminal_bridges.release(args.session_id);
        Ok(Value::Null)
    }

    async fn resolve_terminal_working_dir(
        &self,
        workspace_id: Uuid,
    ) -> Result<PathBuf, ApplicationError> {
        let workspace = self.require_workspace(workspace_id).await?;
        let container = self
            .deployment
            .container()
            .ensure_container_exists(&workspace)
            .await
            .map_err(internal_error)?;
        let base_dir = PathBuf::from(&container);
        if !base_dir.exists() {
            return Err(ApplicationError::bad_request(
                "Workspace directory does not exist".to_string(),
            ));
        }
        match WorkspaceRepo::find_repos_for_workspace(&self.pool, workspace_id).await {
            Ok(_) => {
                if let Some(working_dir) = workspace
                    .agent_working_dir
                    .as_deref()
                    .map(str::trim)
                    .filter(|dir| !dir.is_empty())
                {
                    let candidate = base_dir.join(working_dir);
                    if candidate.exists() {
                        return Ok(candidate);
                    }
                }
                Ok(base_dir)
            }
            Err(error) => {
                tracing::warn!(
                    "Failed to resolve repos for workspace {}: {}",
                    workspace_id,
                    error
                );
                Ok(base_dir)
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateTerminalArgs {
    pub(super) workspace_id: Uuid,
    pub(super) cols: Option<u16>,
    pub(super) rows: Option<u16>,
    pub(super) shell: Option<String>,
    pub(super) session_id: Option<Uuid>,
    pub(super) initial_command: Option<String>,
    pub(super) cwd: Option<String>,
}

pub(super) fn decode_terminal_snapshot(
    session_id: Uuid,
    snapshot: &agents::HostTerminalSnapshot,
    max_lines: usize,
) -> Value {
    let decoded_text = if snapshot.data.is_empty() {
        String::new()
    } else {
        match BASE64.decode(snapshot.data.as_bytes()) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(_) => snapshot.data.clone(),
        }
    };
    let clean = agents::stderr_tail::strip_ansi(&decoded_text).replace("\r\n", "\n");
    let all_lines: Vec<&str> = clean
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let total_lines = all_lines.len();
    let keep = max_lines.min(total_lines);
    let start = total_lines.saturating_sub(keep);
    let joined = all_lines[start..].join("\n");
    let excerpt = utils::secret_scanner::SecretScanner::redact_text(&joined, &[]);
    serde_json::json!({
        "terminalId": session_id.to_string(),
        "alive": snapshot.alive,
        "seq": snapshot.seq,
        "truncated": total_lines > keep,
        "linesReturned": keep,
        "totalLines": total_lines,
        "excerpt": excerpt,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SnapshotTerminalArgs {
    #[serde(alias = "session_id", alias = "terminalId", alias = "terminal_id")]
    pub(super) session_id: Uuid,
    #[serde(default)]
    pub(super) lines: Option<usize>,
    #[serde(default)]
    pub(super) decode: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TerminalSessionArgs {
    pub(super) session_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteTerminalArgs {
    session_id: Uuid,
    data: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResizeTerminalArgs {
    session_id: Uuid,
    cols: u16,
    rows: u16,
}
