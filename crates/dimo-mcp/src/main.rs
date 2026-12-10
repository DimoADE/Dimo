//! `dimo-mcp` — the per-launch companion MCP server.
//!
//! A capable parent ACP agent launches this as a stdio MCP server,
//! injected via the ACP `session/new` `mcp_servers` parameter with
//! `--parent-connection-id`, `--socket-path`, `--token`, and `--features`. It
//! exposes the delegation + steering tools and bridges each `tools/call` to the
//! in-app `delegation` broker over the socket.
//!
//! `tools/call` requests run concurrently so a blocking `get_delegation_status`
//! wait can't stall cancellation. An MCP `notifications/cancelled` aborts the
//! in-flight call (suppressing its response, per spec) and best-effort tells the
//! broker to cancel the delegation. Parent death is detected by stdin EOF, which
//! drains every in-flight call before exit.

mod client;
mod exposure;
mod pulse;
mod pulse_bridge;
mod pulse_eval;
mod render;
mod workflow;
mod workflow_patch;
mod workflow_presets;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use delegation_proto::{
    BrokerAskRequest, BrokerCancelRequest, BrokerCancelTaskRequest, BrokerCollaborateRequest,
    BrokerCommitFeedbackRequest, BrokerFeedbackRequest, BrokerMessage, BrokerRequest,
    BrokerSecretRequest, BrokerSessionCancelRequest, BrokerSessionRequest,
    BrokerSessionSendRequest, BrokerSessionWaitRequest, BrokerStatusRequest, bot_v2_tool_schemas,
    browser_tool_schemas, is_bot_v2_tool, is_bot_v2_worker_tool, is_browser_tool,
};
use exposure::ExposureMode;
pub(crate) use render::render_result;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{Mutex, oneshot},
};
use uuid::Uuid;

const TOOL_SCHEMA: &str = include_str!("../tool_schema.json");
const CALL_ROUNDTRIP_TIMEOUT: Duration = Duration::from_secs(8);
static HANDLE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Parsed launch arguments.
struct Args {
    parent_connection_id: String,
    socket_path: String,
    token: String,
    features: CompanionFeatures,
    server_url: Option<String>,
    server_token: Option<String>,
    conversation_id: Option<String>,
    workspace_root: Option<PathBuf>,
    product: String,
    exposure_mode: ExposureMode,
}

struct LaunchConfig {
    args: Args,
    parent_pid: Option<u32>,
}

/// Which tool groups this companion exposes (from `--features`).
struct CompanionFeatures {
    delegation: bool,
    feedback: bool,
    ask: bool,
    session_info: bool,
    session_control: bool,
    collaboration: bool,
    space: bool,
    pulse: bool,
    workflow: bool,
    browser: bool,
    bot_coordinator: bool,
    bot_worker: bool,
}

fn is_orchestration_tool(name: &str) -> bool {
    matches!(
        name,
        "orchestrator_capabilities"
            | "environment_links"
            | "delegate_task"
            | "task_status"
            | "task_cancel"
            | "thread_launch"
            | "create_threads"
            | "thread_list"
            | "thread_read"
            | "thread_send"
            | "thread_wait"
            | "thread_interrupt"
            | "thread_transfer"
            | "project_list"
            | "project_read"
            | "project_create"
            | "project_clone"
            | "pending_request"
            | "worktree_status"
            | "worktree_switch"
    )
}

impl CompanionFeatures {
    /// Parse a comma-joined feature list. Absent → delegation only (backward
    /// compatible with parents that don't pass `--features`).
    fn parse(raw: Option<&str>) -> Self {
        match raw {
            None => Self {
                delegation: true,
                feedback: false,
                ask: false,
                session_info: false,
                session_control: false,
                collaboration: false,
                space: false,
                pulse: false,
                workflow: false,
                browser: false,
                bot_coordinator: false,
                bot_worker: false,
            },
            Some(value) => {
                let has = |name: &str| value.split(',').any(|f| f.trim() == name);
                Self {
                    delegation: has("delegation"),
                    feedback: has("feedback"),
                    ask: has("ask"),
                    session_info: has("sessions"),
                    session_control: has("session-control"),
                    collaboration: has("collaboration"),
                    space: has("space"),
                    pulse: has("pulse") || has("automation"),
                    workflow: has("workflow"),
                    browser: has("browser"),
                    bot_coordinator: has("bot-coordinator") || has("bot-v2"),
                    bot_worker: has("bot-worker"),
                }
            }
        }
    }

    fn is_bot_v2_mode(&self) -> bool {
        self.bot_coordinator || self.bot_worker
    }

    fn allows_tool(&self, name: &str) -> bool {
        match name {
            other if is_orchestration_tool(other) => self.delegation,
            "check_user_feedback" => self.feedback,
            "ask_user_question" | "request_secret" => self.ask || self.collaboration,
            "get_session_info" | "thread_read_history" => self.session_info || self.collaboration,
            "send_session_input" => self.session_control || self.collaboration,
            "cancel_session_turn" | "wait_for_session" => self.session_control,
            "list_conversations" | "create_conversation" | "list_spaces" | "manage_bot" => {
                self.collaboration
            }
            "read_space_messages" | "post_space_message" | "manage_group" | "request_approval" => {
                self.collaboration && self.space
            }
            "memory_search" => {
                (self.collaboration && self.space) || self.bot_coordinator || self.bot_worker
            }
            "memory_write" => (self.collaboration && self.space) || self.bot_coordinator,
            other if is_browser_tool(other) => self.browser,
            other if is_bot_v2_tool(other) => {
                self.bot_coordinator || (self.bot_worker && is_bot_v2_worker_tool(other))
            }
            other if pulse::is_pulse_tool(other) => self.pulse,
            other if workflow::is_workflow_tool(other) => self.workflow,
            _ => false,
        }
    }
}

fn parent_tool_use_id(meta: Option<&Value>) -> String {
    let Some(meta) = meta else {
        return String::new();
    };
    for key in [
        "tool_use_id",
        "toolCallId",
        "tool_call_id",
        "progressToken",
        "progress_token",
    ] {
        if let Some(value) = meta.get(key) {
            if let Some(text) = value
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                return text.to_string();
            }
            if let Some(number) = value.as_i64() {
                return number.to_string();
            }
            if let Some(number) = value.as_u64() {
                return number.to_string();
            }
        }
    }
    String::new()
}

fn request_id_seed(request_id: Option<&Value>) -> String {
    let Some(value) = request_id else {
        return String::new();
    };
    if let Some(text) = value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        return text.to_string();
    }
    if let Some(number) = value.as_i64() {
        return number.to_string();
    }
    if let Some(number) = value.as_u64() {
        return number.to_string();
    }
    String::new()
}

fn apply_product_feature_defaults(product: &str, features: &mut CompanionFeatures) {
    match product {
        "pulse" => features.pulse = true,
        "workflow" => features.workflow = true,
        "superagent" => {
            features.pulse = true;
            features.workflow = true;
            features.browser = true;
        }
        "bot-coordinator" => {
            features.bot_coordinator = true;
            features.browser = true;
        }
        "bot-worker" => {
            features.bot_worker = true;
        }
        _ => {}
    }
}

fn collaboration_needs_operation_id(name: &str, arguments: &Value) -> bool {
    let action = arguments
        .get("action")
        .and_then(Value::as_str)
        .map(str::trim);
    if name == "manage_bot"
        && matches!(
            action,
            Some("list" | "get" | "list_agents" | "list_options")
        )
    {
        return false;
    }
    if name == "manage_group" && matches!(action, Some("list" | "get")) {
        return false;
    }
    matches!(
        name,
        "create_conversation"
            | "post_space_message"
            | "manage_bot"
            | "manage_group"
            | "request_approval"
            | "memory_write"
    )
}

#[cfg(test)]
fn ensure_operation_id(arguments: &mut Value, meta: Option<&Value>, request_id: Option<&Value>) {
    if arguments
        .get("operation_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|value| !value.is_empty())
    {
        return;
    }
    let seed = parent_tool_use_id(meta);
    let derived = if !seed.is_empty() {
        Uuid::new_v5(&Uuid::NAMESPACE_URL, seed.as_bytes())
    } else {
        let request_seed = request_id_seed(request_id);
        if !request_seed.is_empty() {
            Uuid::new_v5(&Uuid::NAMESPACE_URL, request_seed.as_bytes())
        } else {
            Uuid::new_v4()
        }
    };
    if let Some(object) = arguments.as_object_mut() {
        object.insert("operation_id".into(), json!(derived.to_string()));
    }
}

fn parse_args() -> Result<LaunchConfig, String> {
    parse_args_from(std::env::args().skip(1))
}

fn parse_args_from(mut argv: impl Iterator<Item = String>) -> Result<LaunchConfig, String> {
    let mut parent_connection_id = None;
    let mut socket_path = None;
    let mut token = None;
    let mut features = None;
    let mut server_url = None;
    let mut server_token = None;
    let mut conversation_id = None;
    let mut workspace_root = None;
    let mut product = None;
    let mut exposure_mode = None;
    let mut parent_pid = None;

    while let Some(flag) = argv.next() {
        let mut take = || {
            argv.next()
                .ok_or_else(|| format!("missing value for {flag}"))
        };
        match flag.as_str() {
            "--parent-connection-id" => parent_connection_id = Some(take()?),
            "--socket-path" => socket_path = Some(take()?),
            "--token" => token = Some(take()?),
            "--features" => features = Some(take()?),
            "--server-url" => server_url = Some(take()?),
            "--server-token" => server_token = Some(take()?),
            "--conversation-id" => conversation_id = Some(take()?),
            "--workspace-root" => {
                let raw = take()?;
                if !raw.trim().is_empty() {
                    workspace_root = Some(PathBuf::from(raw));
                }
            }
            "--product" => product = Some(take()?),
            "--exposure-mode" => exposure_mode = Some(take()?),
            "--parent-pid" => {
                let raw = take()?;
                let parsed = raw
                    .trim()
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --parent-pid value: {raw}"))?;
                if parsed > 0 {
                    parent_pid = Some(parsed);
                }
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    let resolved_product = product.unwrap_or_else(|| "delegation".to_string());
    let mut parsed_features = CompanionFeatures::parse(features.as_deref());
    apply_product_feature_defaults(&resolved_product, &mut parsed_features);

    Ok(LaunchConfig {
        args: Args {
            parent_connection_id: parent_connection_id.unwrap_or_default(),
            socket_path: socket_path.unwrap_or_default(),
            token: token
                .or_else(|| server_token.clone())
                .ok_or("missing --token or --server-token")?,
            features: parsed_features,
            server_url,
            server_token,
            conversation_id: resolve_conversation_id(conversation_id),
            workspace_root,
            product: resolved_product,
            exposure_mode: ExposureMode::resolve(exposure_mode.as_deref())?,
        },
        parent_pid,
    })
}

/// All tool schemas enabled by the companion's feature flags, with complete
/// standard MCP `annotations`.
fn enabled_tools(features: &CompanionFeatures) -> Vec<Value> {
    let mut all: Vec<Value> = Vec::new();
    if features.is_bot_v2_mode() {
        all.extend(bot_v2_tool_schemas());
    }
    if features.browser {
        all.extend(browser_tool_schemas(true));
    }
    let embedded: Vec<Value> =
        serde_json::from_str(TOOL_SCHEMA).expect("embedded tool schema is valid");
    all.extend(embedded);
    all.extend(pulse::pulse_tool_schemas());
    all.extend(workflow::workflow_tool_schemas());

    let mut seen = std::collections::HashSet::new();
    all.into_iter()
        .filter(|tool| {
            let Some(name) = tool.get("name").and_then(Value::as_str) else {
                return false;
            };
            features.allows_tool(name) && seen.insert(name.to_string())
        })
        .map(exposure::ensure_tool_annotations)
        .collect()
}

/// What to do with one parsed input line.
enum LineAction {
    /// Write this serialized response and continue.
    Respond(String),
    /// Spawn a concurrent `tools/call`.
    Call {
        id: Option<Value>,
        name: String,
        arguments: Value,
        meta: Option<Value>,
    },
    /// MCP `notifications/cancelled` targeting an in-flight request.
    Cancel { request_id: Option<Value> },
    /// Notification / unparseable / nothing to do.
    Ignore,
}

/// A `tools/call` in flight: its broker cancel handle (for delegations) and a
/// signal to abort the in-flight broker round-trip.
struct InflightEntry {
    external_handle: Option<String>,
    cancel: oneshot::Sender<()>,
}

#[derive(Default)]
struct Inflight {
    entries: Mutex<HashMap<String, InflightEntry>>,
}

impl Inflight {
    async fn insert(&self, key: String, entry: InflightEntry) {
        self.entries.lock().await.insert(key, entry);
    }

    async fn take(&self, key: &str) -> Option<InflightEntry> {
        self.entries.lock().await.remove(key)
    }

    async fn drain(&self) -> Vec<InflightEntry> {
        self.entries.lock().await.drain().map(|(_, v)| v).collect()
    }
}

struct Companion {
    parent_connection_id: String,
    socket_path: String,
    token: String,
    features: CompanionFeatures,
    exposure_mode: ExposureMode,
    all_tools: Vec<Value>,
    tools: Vec<Value>,
    server_url: Option<String>,
    server_token: Option<String>,
    conversation_id: Option<String>,
    workspace_root: Option<PathBuf>,
    product: String,
    instance_id: Uuid,
    operation_seq: AtomicU64,
    pulse_state: pulse::PulseState,
}

impl Companion {
    fn new(mut args: Args) -> Self {
        apply_product_feature_defaults(&args.product, &mut args.features);
        let all_tools = enabled_tools(&args.features);
        let effective_exposure_mode = if args.features.is_bot_v2_mode() {
            ExposureMode::Full
        } else {
            args.exposure_mode
        };
        let tools = exposure::advertised_tools(&all_tools, effective_exposure_mode);
        Self {
            parent_connection_id: args.parent_connection_id,
            socket_path: args.socket_path,
            token: args.token,
            features: args.features,
            exposure_mode: effective_exposure_mode,
            all_tools,
            tools,
            server_url: args.server_url,
            server_token: args.server_token,
            conversation_id: args.conversation_id,
            workspace_root: args.workspace_root,
            product: args.product,
            instance_id: Uuid::new_v4(),
            operation_seq: AtomicU64::new(0),
            pulse_state: pulse::PulseState::new(),
        }
    }

    fn ensure_call_operation_id(
        &self,
        name: &str,
        arguments: &mut Value,
        meta: Option<&Value>,
        request_id: Option<&Value>,
    ) {
        if arguments
            .get("operation_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|value| !value.is_empty())
        {
            return;
        }
        let seq = self.operation_seq.fetch_add(1, Ordering::Relaxed);
        let tool_seed = parent_tool_use_id(meta);
        let request_seed = request_id_seed(request_id);
        let scope = if !self.token.trim().is_empty() {
            self.token.as_str()
        } else if !self.parent_connection_id.trim().is_empty() {
            self.parent_connection_id.as_str()
        } else {
            self.conversation_id.as_deref().unwrap_or("")
        };
        let composite = format!(
            "{}:{}:{}:{}:{}:{}",
            self.instance_id, scope, name, seq, tool_seed, request_seed
        );
        let derived = Uuid::new_v5(&Uuid::NAMESPACE_URL, composite.as_bytes());
        if let Some(object) = arguments.as_object_mut() {
            object.insert("operation_id".into(), json!(derived.to_string()));
        }
    }

    pub(crate) fn uses_http(&self) -> bool {
        self.server_url
            .as_ref()
            .is_some_and(|url| !url.trim().is_empty())
    }

    pub(crate) fn uses_socket(&self) -> bool {
        !self.uses_http() && !self.socket_path.trim().is_empty()
    }

    pub(crate) fn uses_host(&self) -> bool {
        self.uses_http() || self.uses_socket()
    }

    fn effective_bearer_token(&self) -> Option<&str> {
        if self.features.is_bot_v2_mode() {
            return (!self.token.trim().is_empty())
                .then_some(self.token.as_str())
                .or_else(|| {
                    self.server_token
                        .as_deref()
                        .filter(|t| !t.trim().is_empty())
                });
        }
        self.server_token
            .as_deref()
            .filter(|t| !t.trim().is_empty())
            .or_else(|| (!self.token.trim().is_empty()).then_some(self.token.as_str()))
    }

    async fn send(
        &self,
        message: &delegation_proto::BrokerMessage,
    ) -> std::io::Result<delegation_proto::BrokerResponse> {
        if self.uses_http() {
            client::call_http(
                self.server_url.as_deref().unwrap_or_default(),
                self.effective_bearer_token(),
                self.conversation_id.as_deref(),
                &self.product,
                message,
            )
            .await
        } else {
            client::call_broker(&self.socket_path, message).await
        }
    }

    /// Classify one JSON-RPC line into the action the main loop should take.
    fn classify(&self, value: &Value) -> LineAction {
        let id = value.get("id").cloned();
        let Some(method) = value.get("method").and_then(Value::as_str) else {
            return LineAction::Ignore;
        };
        let params = value.get("params");
        match method {
            "initialize" => respond(id, initialize_result(params, &self.product))
                .map(LineAction::Respond)
                .unwrap_or(LineAction::Ignore),
            "server/discover" => respond(id, discover_result(&self.product))
                .map(LineAction::Respond)
                .unwrap_or(LineAction::Ignore),
            "ping" => respond(id, modernize_result(params, json!({}), &self.product))
                .map(LineAction::Respond)
                .unwrap_or(LineAction::Ignore),
            "tools/list" => respond(
                id,
                modernize_result(params, json!({ "tools": self.tools }), &self.product),
            )
            .map(LineAction::Respond)
            .unwrap_or(LineAction::Ignore),
            "tools/call" => match (id, params) {
                (Some(id), Some(params)) => LineAction::Call {
                    id: Some(id),
                    name: params
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    arguments: params
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({})),
                    meta: params.get("_meta").cloned(),
                },
                _ => LineAction::Ignore,
            },
            "notifications/cancelled" => LineAction::Cancel {
                request_id: params.and_then(|p| p.get("requestId")).cloned(),
            },
            _ if method.starts_with("notifications/") => LineAction::Ignore,
            other => respond_error(id, -32601, &format!("method not found: {other}"))
                .map(LineAction::Respond)
                .unwrap_or(LineAction::Ignore),
        }
    }

    pub(crate) async fn execute_pulse_call(
        &self,
        name: &str,
        mut arguments: Value,
        meta: Option<&Value>,
        id: Option<&Value>,
        env_mandate_override: Option<&str>,
    ) -> Result<Value, String> {
        self.ensure_call_operation_id(name, &mut arguments, meta, id);
        let mut outcome = if self.uses_host() {
            pulse_bridge::execute_host_pulse_tool(
                self,
                name,
                &arguments,
                meta,
                env_mandate_override,
            )
            .await?
        } else {
            self.pulse_state
                .execute_tool(name, &arguments, meta, env_mandate_override)?
        };
        pulse::redact_secrets(&mut outcome);
        Ok(outcome)
    }

    async fn run_pulse_call<W: AsyncWrite + Unpin>(
        &self,
        id: Option<Value>,
        name: &str,
        arguments: Value,
        meta: Option<Value>,
        stdout: &Arc<Mutex<W>>,
    ) {
        let final_outcome = match self
            .execute_pulse_call(name, arguments, meta.as_ref(), id.as_ref(), None)
            .await
        {
            Ok(outcome) => outcome,
            Err(err) => {
                write_opt(stdout, respond_error(id, -32602, &err)).await;
                return;
            }
        };

        write_opt(
            stdout,
            respond(
                id,
                modernize_result(meta.as_ref(), render_result(&final_outcome), &self.product),
            ),
        )
        .await;
    }

    pub(crate) async fn execute_workflow_call(
        &self,
        name: &str,
        mut arguments: Value,
        meta: Option<&Value>,
        id: Option<&Value>,
    ) -> Result<Value, String> {
        self.ensure_call_operation_id(name, &mut arguments, meta, id);
        workflow::execute_workflow_tool(self, name, &arguments, self.workspace_root.as_deref())
            .await
    }

    async fn run_workflow_call<W: AsyncWrite + Unpin>(
        &self,
        id: Option<Value>,
        name: &str,
        arguments: Value,
        meta: Option<Value>,
        stdout: &Arc<Mutex<W>>,
    ) {
        let final_outcome = match self
            .execute_workflow_call(name, arguments, meta.as_ref(), id.as_ref())
            .await
        {
            Ok(outcome) => outcome,
            Err(err) => {
                write_opt(stdout, respond_error(id, -32602, &err)).await;
                return;
            }
        };

        write_opt(
            stdout,
            respond(
                id,
                modernize_result(meta.as_ref(), render_result(&final_outcome), &self.product),
            ),
        )
        .await;
    }

    /// Run a `tools/call`, racing the broker round-trip against cancellation.
    /// Writes its own response (or suppresses it on cancel).
    async fn run_call(
        self: &Arc<Self>,
        id: Option<Value>,
        name: String,
        arguments: Value,
        meta: Option<Value>,
        inflight: Arc<Inflight>,
        stdout: Arc<Mutex<tokio::io::Stdout>>,
    ) {
        self.run_call_into(id, name, arguments, meta, inflight, stdout)
            .await;
    }

    async fn run_call_into<W: AsyncWrite + Unpin>(
        self: &Arc<Self>,
        id: Option<Value>,
        mut name: String,
        mut arguments: Value,
        meta: Option<Value>,
        inflight: Arc<Inflight>,
        stdout: Arc<Mutex<W>>,
    ) {
        if self.exposure_mode == ExposureMode::DeferredProxy {
            if name == exposure::TOOL_SEARCH_NAME {
                let outcome = exposure::execute_tool_search(&self.all_tools, &arguments);
                write_opt(
                    &stdout,
                    respond(
                        id,
                        modernize_result(meta.as_ref(), render_result(&outcome), &self.product),
                    ),
                )
                .await;
                return;
            }
            if name == exposure::TOOL_CALL_NAME {
                match exposure::parse_tool_call_target(&arguments) {
                    Ok((target_name, target_args)) => {
                        name = target_name;
                        arguments = target_args;
                    }
                    Err(err) => {
                        write_opt(&stdout, respond_error(id, -32602, &err)).await;
                        return;
                    }
                }
            }
        }
        if !self.features.allows_tool(&name) {
            write_opt(
                &stdout,
                respond_error(id, -32601, &format!("tool not available: {name}")),
            )
            .await;
            return;
        }
        if pulse::is_pulse_tool(&name) {
            self.run_pulse_call(id, &name, arguments, meta, &stdout)
                .await;
            return;
        }
        if workflow::is_workflow_tool(&name) {
            self.run_workflow_call(id, &name, arguments, meta, &stdout)
                .await;
            return;
        }
        if is_orchestration_tool(&name) || self.should_proxy_to_mcp_http(&name) {
            self.run_orchestration_call(id, &name, arguments, meta, &stdout, &inflight)
                .await;
            return;
        }
        if collaboration_needs_operation_id(&name, &arguments) {
            self.ensure_call_operation_id(&name, &mut arguments, meta.as_ref(), id.as_ref());
        }
        if self
            .try_run_manage_v2_call(&id, &name, &arguments, meta.as_ref(), &stdout)
            .await
        {
            return;
        }
        let message = match self.build_message(&name, &arguments, meta.as_ref()) {
            Ok(message) => message,
            Err(err) => {
                write_opt(&stdout, respond_error(id, -32602, &err)).await;
                return;
            }
        };

        let external_handle = match &message {
            BrokerMessage::Call(req) => req.external_handle.clone(),
            _ => None,
        };
        let Some(key) = id_key(&id) else {
            // No request id → nothing to answer or track. classify() never emits a
            // Call without an id, so this is defensive: do NOT fire an untracked
            // broker call (which would spawn an unobservable, uncancelable child).
            return;
        };

        let (cancel_tx, cancel_rx) = oneshot::channel();
        inflight
            .insert(
                key.clone(),
                InflightEntry {
                    external_handle,
                    cancel: cancel_tx,
                },
            )
            .await;

        let outcome = tokio::select! {
            biased;
            _ = cancel_rx => None, // canceled: suppress response per MCP spec
            result = self.send(&message) => Some(result),
            _ = tokio::time::sleep(CALL_ROUNDTRIP_TIMEOUT), if name == "delegate_to_agent" => {
                Some(Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "delegate_to_agent timed out waiting for the host; the child may still start",
                )))
            }
        };
        inflight.take(&key).await;

        match outcome {
            None => {}
            Some(Ok(response)) => {
                let outcome = response.into_outcome();
                let feedback_ids = if name == "check_user_feedback" {
                    outcome["feedback"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|note| note["id"].as_str().map(str::to_string))
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                let relayed = write_opt(
                    &stdout,
                    respond(
                        id,
                        modernize_result(meta.as_ref(), render_result(&outcome), &self.product),
                    ),
                )
                .await;
                if relayed && !feedback_ids.is_empty() {
                    let _ = self
                        .send(&BrokerMessage::CommitFeedback(
                            BrokerCommitFeedbackRequest {
                                token: self.token.clone(),
                                ids: feedback_ids,
                            },
                        ))
                        .await;
                }
            }
            Some(Err(err)) => {
                write_opt(
                    &stdout,
                    respond_error(id, -32603, &format!("broker unavailable: {err}")),
                )
                .await;
            }
        }
    }

    fn build_message(
        &self,
        name: &str,
        arguments: &Value,
        meta: Option<&Value>,
    ) -> Result<BrokerMessage, String> {
        let token = self.token.clone();
        match name {
            "delegate_to_agent" => Ok(BrokerMessage::Call(BrokerRequest {
                token,
                parent_connection_id: self.parent_connection_id.clone(),
                parent_tool_use_id: parent_tool_use_id(meta),
                external_handle: Some(next_handle()),
                input: arguments.clone(),
            })),
            "get_delegation_status" => {
                let task_ids = arguments
                    .get("task_ids")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                if task_ids.is_empty() {
                    return Err("task_ids must be a non-empty array".to_string());
                }
                Ok(BrokerMessage::Status(BrokerStatusRequest {
                    token,
                    task_ids,
                    wait_ms: arguments.get("wait_ms").and_then(Value::as_u64),
                }))
            }
            "cancel_delegation" => {
                let task_id = arguments
                    .get("task_id")
                    .and_then(Value::as_str)
                    .ok_or("task_id is required")?
                    .to_string();
                Ok(BrokerMessage::CancelTask(BrokerCancelTaskRequest {
                    token,
                    task_id,
                }))
            }
            "check_user_feedback" => Ok(BrokerMessage::Feedback(BrokerFeedbackRequest { token })),
            "ask_user_question" => {
                let questions = delegation_proto::parse_questions(arguments)?;
                Ok(BrokerMessage::Ask(BrokerAskRequest { token, questions }))
            }
            "request_secret" => {
                let spec = delegation_proto::validate_secret_request(arguments)
                    .map_err(|errors| errors.join("; "))?;
                let request = serde_json::to_value(&spec)
                    .map_err(|err| format!("failed to encode request_secret spec: {err}"))?;
                Ok(BrokerMessage::RequestSecret(BrokerSecretRequest {
                    token,
                    request,
                }))
            }
            "get_session_info" => {
                let conversation_id = arguments
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let max_messages = arguments
                    .get("max_messages")
                    .and_then(Value::as_u64)
                    .unwrap_or(20)
                    .min(200) as u32;
                Ok(BrokerMessage::SessionInfo(BrokerSessionRequest {
                    token,
                    conversation_id,
                    max_messages,
                    history: serde_json::from_value(arguments.clone())
                        .map_err(|error| error.to_string())?,
                }))
            }
            "thread_read_history" => {
                let conversation_id = arguments
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let item_ids: Vec<String> = arguments
                    .get("item_ids")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if item_ids.is_empty() {
                    return Err("item_ids must contain at least one non-empty ID".to_string());
                }
                Ok(BrokerMessage::SessionInfo(BrokerSessionRequest {
                    token,
                    conversation_id,
                    max_messages: 0,
                    history: delegation_proto::SessionHistoryRequest {
                        item_ids,
                        ..Default::default()
                    },
                }))
            }
            "send_session_input" => {
                let optional = |key: &str| {
                    arguments
                        .get(key)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                };
                let member_id = optional("member_id");
                let thread_id = optional("thread_id");
                let conversation_id = match (&member_id, &thread_id) {
                    (Some(_), Some(_)) => optional("conversation_id").unwrap_or_default(),
                    (Some(_), None) | (None, Some(_)) => {
                        return Err("member_id and thread_id must be passed together".to_string());
                    }
                    (None, None) => required_string(arguments, "conversation_id")?,
                };
                let operation_id = required_string(arguments, "operation_id")?;
                let text = required_string(arguments, "text")?;
                if text.trim().is_empty() {
                    return Err("text must not be empty".to_string());
                }
                let steer = arguments
                    .get("steer")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let expected_turn_id = arguments
                    .get("expected_turn_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if steer && expected_turn_id.as_deref().unwrap_or("").trim().is_empty() {
                    return Err("expected_turn_id is required when steer is true".to_string());
                }
                let delay_seconds = arguments.get("delay_seconds").and_then(Value::as_i64);
                let deliver_at = arguments
                    .get("deliver_at")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if delay_seconds.is_some() && deliver_at.is_some() {
                    return Err("pass delay_seconds or deliver_at, not both".to_string());
                }
                Ok(BrokerMessage::SessionSend(BrokerSessionSendRequest {
                    token,
                    conversation_id,
                    member_id,
                    thread_id,
                    operation_id,
                    text,
                    steer,
                    expected_turn_id,
                    delay_seconds,
                    deliver_at,
                }))
            }
            "list_conversations"
            | "create_conversation"
            | "list_spaces"
            | "read_space_messages"
            | "post_space_message"
            | "manage_bot"
            | "manage_group"
            | "request_approval"
            | "memory_search"
            | "memory_write" => Ok(BrokerMessage::Collaborate(BrokerCollaborateRequest {
                token,
                name: name.to_string(),
                arguments: arguments.clone(),
            })),
            "cancel_session_turn" => {
                let conversation_id = required_string(arguments, "conversation_id")?;
                let reason = arguments
                    .get("reason")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Ok(BrokerMessage::SessionCancel(BrokerSessionCancelRequest {
                    token,
                    conversation_id,
                    reason,
                }))
            }
            "wait_for_session" => {
                let conversation_id = required_string(arguments, "conversation_id")?;
                let after_sequence = arguments.get("after_sequence").and_then(Value::as_i64);
                let wait_ms = arguments.get("wait_ms").and_then(Value::as_u64);
                Ok(BrokerMessage::SessionWait(BrokerSessionWaitRequest {
                    token,
                    conversation_id,
                    after_sequence,
                    wait_ms,
                }))
            }
            other => Err(format!("unknown tool: {other}")),
        }
    }

    fn should_proxy_to_mcp_http(&self, name: &str) -> bool {
        if is_browser_tool(name) {
            return true;
        }
        if !is_bot_v2_tool(name) {
            return false;
        }
        // In legacy collaboration+space mode (without bot-coordinator/bot-worker),
        // `memory_search` and `memory_write` continue using the legacy collaboration broker.
        if matches!(name, "memory_search" | "memory_write") && !self.features.is_bot_v2_mode() {
            return false;
        }
        true
    }

    /// Proxy orchestration and Bot v2 tools directly to `dimo-server`'s
    /// Streamable HTTP `/mcp` endpoint using the per-session Bearer token.
    async fn run_orchestration_call<W: AsyncWrite + Unpin>(
        &self,
        id: Option<Value>,
        name: &str,
        arguments: Value,
        meta: Option<Value>,
        stdout: &Arc<Mutex<W>>,
        inflight: &Arc<Inflight>,
    ) {
        let Some(server_url) = self.server_url.as_deref().filter(|u| !u.trim().is_empty()) else {
            write_opt(
                stdout,
                respond_error(
                    id,
                    -32603,
                    "orchestration MCP endpoint unavailable: --server-url is not configured",
                ),
            )
            .await;
            return;
        };
        let bearer = (!self.token.trim().is_empty())
            .then_some(self.token.as_str())
            .or(self.server_token.as_deref());
        let tool_use_id = parent_tool_use_id(meta.as_ref());

        let key = id_key(&id);
        let cancel_rx = if let Some(ref k) = key {
            let (tx, rx) = oneshot::channel();
            inflight
                .insert(
                    k.clone(),
                    InflightEntry {
                        external_handle: None,
                        cancel: tx,
                    },
                )
                .await;
            Some(rx)
        } else {
            None
        };

        let call_fut = client::call_mcp_http(
            server_url,
            bearer,
            self.conversation_id.as_deref(),
            &self.product,
            name,
            &arguments,
            &tool_use_id,
        );

        let call_outcome = match cancel_rx {
            Some(rx) => {
                tokio::select! {
                    res = call_fut => Some(res),
                    _ = rx => None,
                }
            }
            None => Some(call_fut.await),
        };

        if let Some(ref k) = key {
            let _ = inflight.take(k).await;
        }

        let Some(res) = call_outcome else {
            return;
        };

        match res {
            Ok(result) => {
                write_opt(
                    stdout,
                    respond(id, modernize_result(meta.as_ref(), result, &self.product)),
                )
                .await;
            }
            Err(err) => {
                let outcome = err.into_mcp_error_outcome();
                write_opt(
                    stdout,
                    respond(
                        id,
                        modernize_result(meta.as_ref(), render_result(&outcome), &self.product),
                    ),
                )
                .await;
            }
        }
    }

    /// Routes `manage_bot` and `manage_group` directly to `bot_v2.*` / `group_v2.*`
    /// Host commands when HTTP transport is configured, so objects created or
    /// updated via MCP are immediately persisted and broadcast in Bot V2 / Group V2.
    /// Returns `true` if handled (response written), `false` to fall through to
    /// the collaboration broker (socket-only mode, unmounted v1 route, or broker-only actions).
    async fn try_run_manage_v2_call<W: AsyncWrite + Unpin>(
        &self,
        id: &Option<Value>,
        name: &str,
        arguments: &Value,
        meta: Option<&Value>,
        stdout: &Arc<Mutex<W>>,
    ) -> bool {
        if !self.uses_http() {
            return false;
        }
        let Some(server_url) = self.server_url.as_deref().filter(|u| !u.trim().is_empty()) else {
            return false;
        };
        let bearer = self.effective_bearer_token();
        let operation_id = arguments
            .get("operation_id")
            .and_then(Value::as_str)
            .unwrap_or_default();

        match name {
            "manage_bot" => {
                let Some(mapped) = map_manage_bot_to_v2(arguments) else {
                    return false;
                };
                let plan = match mapped {
                    Ok(plan) => plan,
                    Err(err) => {
                        write_opt(stdout, respond_error(id.clone(), -32602, &err)).await;
                        return true;
                    }
                };
                let mut result = match client::call_host_v1_command(
                    server_url,
                    bearer,
                    self.conversation_id.as_deref(),
                    plan.command,
                    operation_id,
                    &plan.args,
                )
                .await
                {
                    Ok(data) => data,
                    Err(err) if err.unmounted_v1_route => return false,
                    Err(err) => {
                        let outcome = err.into_mcp_error_outcome();
                        write_opt(
                            stdout,
                            respond(
                                id.clone(),
                                modernize_result(meta, render_result(&outcome), &self.product),
                            ),
                        )
                        .await;
                        return true;
                    }
                };

                if let (Some(bot_id), Some(soul)) = (
                    plan.follow_up_soul_bot_id.as_deref(),
                    plan.follow_up_soul.as_deref(),
                ) {
                    let _ = client::call_host_v1_command(
                        server_url,
                        bearer,
                        self.conversation_id.as_deref(),
                        "bot_v2.home_write_file",
                        &format!("{operation_id}:soul"),
                        &json!({
                            "botId": bot_id,
                            "relativePath": "SOUL.md",
                            "content": soul,
                        }),
                    )
                    .await;
                }

                if let (Some(group_id), Some(created_bot_id)) = (
                    plan.attach_group_id.as_deref(),
                    result.get("id").and_then(Value::as_str),
                ) {
                    let _ = self
                        .mutate_group_v2_membership(
                            server_url,
                            bearer,
                            &format!("{operation_id}:attach"),
                            group_id,
                            &GroupV2MemberOp::Add {
                                bot_id: created_bot_id.to_string(),
                                role: plan.attach_role.clone(),
                            },
                        )
                        .await;
                }

                if plan.command == "bot_v2.list" && result.is_array() {
                    result = json!({ "version": "v2", "bots": result });
                } else if plan.command == "bot_v2.delete" && result.is_boolean() {
                    result = json!({
                        "version": "v2",
                        "deleted": result,
                        "bot_id": plan.args.get("botId").cloned().unwrap_or(Value::Null),
                    });
                }

                write_opt(
                    stdout,
                    respond(
                        id.clone(),
                        modernize_result(meta, render_result(&result), &self.product),
                    ),
                )
                .await;
                true
            }
            "manage_group" => {
                let Some(mapped) = map_manage_group_to_v2(arguments) else {
                    return false;
                };
                let plan = match mapped {
                    Ok(plan) => plan,
                    Err(err) => {
                        write_opt(stdout, respond_error(id.clone(), -32602, &err)).await;
                        return true;
                    }
                };
                let outcome = match plan {
                    GroupV2CommandPlan::Direct { command, args } => {
                        match client::call_host_v1_command(
                            server_url,
                            bearer,
                            self.conversation_id.as_deref(),
                            command,
                            operation_id,
                            &args,
                        )
                        .await
                        {
                            Ok(mut data) => {
                                if command == "group_v2.list" && data.is_array() {
                                    data = json!({ "version": "v2", "groups": data });
                                } else if command == "group_v2.delete" && data.is_boolean() {
                                    data = json!({
                                        "version": "v2",
                                        "deleted": data,
                                        "group_id": args.get("groupId").cloned().unwrap_or(Value::Null),
                                    });
                                }
                                Ok(data)
                            }
                            Err(err) if err.unmounted_v1_route => return false,
                            Err(err) => Err(err),
                        }
                    }
                    GroupV2CommandPlan::MutateMembership { group_id, op } => {
                        match self
                            .mutate_group_v2_membership(
                                server_url,
                                bearer,
                                operation_id,
                                &group_id,
                                &op,
                            )
                            .await
                        {
                            Ok(data) => Ok(data),
                            Err(err) if err.unmounted_v1_route => return false,
                            Err(err) => Err(err),
                        }
                    }
                };

                let rendered = match outcome {
                    Ok(data) => data,
                    Err(err) => err.into_mcp_error_outcome(),
                };
                write_opt(
                    stdout,
                    respond(
                        id.clone(),
                        modernize_result(meta, render_result(&rendered), &self.product),
                    ),
                )
                .await;
                true
            }
            _ => false,
        }
    }

    async fn mutate_group_v2_membership(
        &self,
        server_url: &str,
        bearer: Option<&str>,
        operation_id: &str,
        group_id: &str,
        op: &GroupV2MemberOp,
    ) -> Result<Value, client::HostCallError> {
        let detail = client::call_host_v1_command(
            server_url,
            bearer,
            self.conversation_id.as_deref(),
            "group_v2.get",
            &format!("{operation_id}:get"),
            &json!({ "groupId": group_id }),
        )
        .await?;
        let members = apply_group_v2_member_mutation(&detail, op);
        client::call_host_v1_command(
            server_url,
            bearer,
            self.conversation_id.as_deref(),
            "group_v2.update",
            operation_id,
            &json!({
                "groupId": group_id,
                "input": { "members": members },
            }),
        )
        .await
    }

    /// Best-effort: tell the broker to cancel the delegation behind `handle`.
    async fn send_broker_cancel(&self, handle: String) {
        let message = BrokerMessage::Cancel(BrokerCancelRequest {
            token: self.token.clone(),
            external_handle: handle,
            reason: Some("client cancelled".to_string()),
        });
        let _ =
            tokio::time::timeout(std::time::Duration::from_millis(500), self.send(&message)).await;
    }
}

#[derive(Debug, Clone, PartialEq)]
struct BotV2CommandPlan {
    command: &'static str,
    args: Value,
    follow_up_soul_bot_id: Option<String>,
    follow_up_soul: Option<String>,
    attach_group_id: Option<String>,
    attach_role: String,
}

#[derive(Debug, Clone, PartialEq)]
enum GroupV2MemberOp {
    Add { bot_id: String, role: String },
    Remove { bot_id: String },
    SetLead { bot_id: String },
}

#[derive(Debug, Clone, PartialEq)]
enum GroupV2CommandPlan {
    Direct { command: &'static str, args: Value },
    MutateMembership { group_id: String, op: GroupV2MemberOp },
}

fn first_non_empty_str<'a>(arguments: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(val) = arguments
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return Some(val);
        }
    }
    None
}

fn normalize_group_v2_governance_mode(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "supervisor_led" | "supervisorled" | "supervisor" => "supervisor_led",
        "peer_round_robin" | "peerroundrobin" | "round_robin" => "peer_round_robin",
        _ => "lead_coordinated",
    }
}

fn normalize_group_v2_member_role(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "supervisor" => "supervisor",
        "lead" => "lead",
        _ => "member",
    }
}

fn map_manage_bot_to_v2(arguments: &Value) -> Option<Result<BotV2CommandPlan, String>> {
    let action = first_non_empty_str(arguments, &["action"])?;
    match action {
        "list" => {
            let mut args = serde_json::Map::new();
            if let Some(status) = first_non_empty_str(arguments, &["status"]) {
                args.insert("status".into(), json!(status));
            }
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.list",
                args: Value::Object(args),
                follow_up_soul_bot_id: None,
                follow_up_soul: None,
                attach_group_id: None,
                attach_role: "member".to_string(),
            }))
        }
        "get" => {
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_bot(get) requires bot_id".to_string()));
            };
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.get",
                args: json!({ "botId": bot_id }),
                follow_up_soul_bot_id: None,
                follow_up_soul: None,
                attach_group_id: None,
                attach_role: "member".to_string(),
            }))
        }
        "create" => {
            let Some(name) = first_non_empty_str(arguments, &["name", "nickname"]) else {
                return Some(Err(
                    "manage_bot(create) requires name or nickname".to_string()
                ));
            };
            let mut req = serde_json::Map::new();
            req.insert("name".into(), json!(name));
            if let Some(slug) = first_non_empty_str(arguments, &["slug"]) {
                req.insert("slug".into(), json!(slug));
            }
            if let Some(agent_id) = first_non_empty_str(
                arguments,
                &["defaultAgentId", "default_agent_id", "agent_id", "agentId"],
            ) {
                req.insert("defaultAgentId".into(), json!(agent_id));
            }
            if let Some(model) = first_non_empty_str(
                arguments,
                &["defaultModel", "default_model", "model"],
            ) {
                req.insert("defaultModel".into(), json!(model));
            }
            if let Some(avatar) = first_non_empty_str(arguments, &["avatarJson", "avatar_json"]) {
                req.insert("avatarJson".into(), json!(avatar));
            }
            if let Some(is_sup) = arguments
                .get("isSupervisor")
                .or_else(|| arguments.get("is_supervisor"))
                .and_then(Value::as_bool)
            {
                req.insert("isSupervisor".into(), json!(is_sup));
            }
            if let Some(soul) = first_non_empty_str(
                arguments,
                &["soulMarkdown", "soul_markdown", "persona_prompt"],
            ) {
                req.insert("soulMarkdown".into(), json!(soul));
            }
            if let Some(memory) =
                first_non_empty_str(arguments, &["memoryMarkdown", "memory_markdown"])
            {
                req.insert("memoryMarkdown".into(), json!(memory));
            }
            if let Some(skip) = arguments
                .get("skipBootstrapGreeting")
                .or_else(|| arguments.get("skip_bootstrap_greeting"))
                .and_then(Value::as_bool)
            {
                req.insert("skipBootstrapGreeting".into(), json!(skip));
            }
            let attach_group_id =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id"])
                    .map(str::to_string);
            let attach_role = first_non_empty_str(arguments, &["role"])
                .map(normalize_group_v2_member_role)
                .unwrap_or("member")
                .to_string();
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.create",
                args: json!({ "request": Value::Object(req) }),
                follow_up_soul_bot_id: None,
                follow_up_soul: None,
                attach_group_id,
                attach_role,
            }))
        }
        "update" => {
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_bot(update) requires bot_id".to_string()));
            };
            let mut req = serde_json::Map::new();
            if let Some(name) = first_non_empty_str(arguments, &["name", "nickname"]) {
                req.insert("name".into(), json!(name));
            }
            if let Some(agent_id) = first_non_empty_str(
                arguments,
                &["defaultAgentId", "default_agent_id", "agent_id", "agentId"],
            ) {
                req.insert("defaultAgentId".into(), json!(agent_id));
            }
            if let Some(model) = first_non_empty_str(
                arguments,
                &["defaultModel", "default_model", "model"],
            ) {
                req.insert("defaultModel".into(), json!(model));
            }
            if let Some(avatar) = first_non_empty_str(arguments, &["avatarJson", "avatar_json"]) {
                req.insert("avatarJson".into(), json!(avatar));
            }
            if let Some(is_sup) = arguments
                .get("isSupervisor")
                .or_else(|| arguments.get("is_supervisor"))
                .and_then(Value::as_bool)
            {
                req.insert("isSupervisor".into(), json!(is_sup));
            }
            if let Some(status) = first_non_empty_str(arguments, &["status"]) {
                req.insert("status".into(), json!(status));
            }
            let follow_up_soul = first_non_empty_str(
                arguments,
                &["soulMarkdown", "soul_markdown", "persona_prompt"],
            )
            .map(str::to_string);
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.update",
                args: json!({
                    "botId": bot_id,
                    "request": Value::Object(req),
                }),
                follow_up_soul_bot_id: follow_up_soul.as_ref().map(|_| bot_id.to_string()),
                follow_up_soul,
                attach_group_id: None,
                attach_role: "member".to_string(),
            }))
        }
        "delete" => {
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_bot(delete) requires bot_id".to_string()));
            };
            let delete_home_dir = arguments
                .get("deleteHomeDir")
                .or_else(|| arguments.get("delete_home_dir"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Some(Ok(BotV2CommandPlan {
                command: "bot_v2.delete",
                args: json!({
                    "botId": bot_id,
                    "deleteHomeDir": delete_home_dir,
                }),
                follow_up_soul_bot_id: None,
                follow_up_soul: None,
                attach_group_id: None,
                attach_role: "member".to_string(),
            }))
        }
        _ => None,
    }
}

fn map_manage_group_to_v2(arguments: &Value) -> Option<Result<GroupV2CommandPlan, String>> {
    let action = first_non_empty_str(arguments, &["action"])?;
    match action {
        "list" => {
            let mut args = serde_json::Map::new();
            if let Some(status) = first_non_empty_str(arguments, &["status"]) {
                args.insert("status".into(), json!(status));
            }
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.list",
                args: Value::Object(args),
            }))
        }
        "get" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id", "id"])
            else {
                return Some(Err("manage_group(get) requires group_id".to_string()));
            };
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.get",
                args: json!({ "groupId": group_id }),
            }))
        }
        "create" => {
            let Some(name) = first_non_empty_str(arguments, &["name"]) else {
                return Some(Err("manage_group(create) requires name".to_string()));
            };
            let mut input = serde_json::Map::new();
            input.insert("name".into(), json!(name));
            if let Some(slug) = first_non_empty_str(arguments, &["slug"]) {
                input.insert("slug".into(), json!(slug));
            }
            if let Some(mode) = first_non_empty_str(
                arguments,
                &["governanceMode", "governance_mode"],
            ) {
                input.insert(
                    "governanceMode".into(),
                    json!(normalize_group_v2_governance_mode(mode)),
                );
            }
            if let Some(tag_hue) = first_non_empty_str(arguments, &["tagHue", "tag_hue"]) {
                input.insert("tagHue".into(), json!(tag_hue));
            }
            if let Some(charter) = first_non_empty_str(
                arguments,
                &["charterMarkdown", "charter_markdown"],
            ) {
                input.insert("charterMarkdown".into(), json!(charter));
            }
            if let Some(members) = arguments.get("members").and_then(Value::as_array) {
                let normalized: Vec<Value> = members
                    .iter()
                    .filter_map(|entry| {
                        let bot_id = first_non_empty_str(entry, &["botId", "bot_id", "id"])?;
                        let role = first_non_empty_str(entry, &["role"])
                            .map(normalize_group_v2_member_role)
                            .unwrap_or("member");
                        Some(json!({ "botId": bot_id, "role": role }))
                    })
                    .collect();
                if !normalized.is_empty() {
                    input.insert("members".into(), Value::Array(normalized));
                }
            }
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.create",
                args: json!({ "input": Value::Object(input) }),
            }))
        }
        "rename" | "update" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id", "id"])
            else {
                return Some(Err(format!(
                    "manage_group({action}) requires group_id or space_id"
                )));
            };
            let mut input = serde_json::Map::new();
            if let Some(name) = first_non_empty_str(arguments, &["name"]) {
                input.insert("name".into(), json!(name));
            } else if action == "rename" {
                return Some(Err("manage_group(rename) requires name".to_string()));
            }
            if let Some(mode) = first_non_empty_str(
                arguments,
                &["governanceMode", "governance_mode"],
            ) {
                input.insert(
                    "governanceMode".into(),
                    json!(normalize_group_v2_governance_mode(mode)),
                );
            }
            if let Some(tag_hue) = first_non_empty_str(arguments, &["tagHue", "tag_hue"]) {
                input.insert("tagHue".into(), json!(tag_hue));
            }
            if let Some(status) = first_non_empty_str(arguments, &["status"]) {
                input.insert("status".into(), json!(status));
            }
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.update",
                args: json!({
                    "groupId": group_id,
                    "input": Value::Object(input),
                }),
            }))
        }
        "delete" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id", "id"])
            else {
                return Some(Err(
                    "manage_group(delete) requires group_id or space_id".to_string()
                ));
            };
            let delete_home_dir = arguments
                .get("deleteHomeDir")
                .or_else(|| arguments.get("delete_home_dir"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Some(Ok(GroupV2CommandPlan::Direct {
                command: "group_v2.delete",
                args: json!({
                    "groupId": group_id,
                    "deleteHomeDir": delete_home_dir,
                }),
            }))
        }
        "add_bot" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id"])
            else {
                return Some(Err(
                    "manage_group(add_bot) requires group_id or space_id".to_string()
                ));
            };
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_group(add_bot) requires bot_id".to_string()));
            };
            let role = first_non_empty_str(arguments, &["role"])
                .map(normalize_group_v2_member_role)
                .unwrap_or("member")
                .to_string();
            Some(Ok(GroupV2CommandPlan::MutateMembership {
                group_id: group_id.to_string(),
                op: GroupV2MemberOp::Add {
                    bot_id: bot_id.to_string(),
                    role,
                },
            }))
        }
        "remove_bot" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id"])
            else {
                return Some(Err(
                    "manage_group(remove_bot) requires group_id or space_id".to_string()
                ));
            };
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_group(remove_bot) requires bot_id".to_string()));
            };
            Some(Ok(GroupV2CommandPlan::MutateMembership {
                group_id: group_id.to_string(),
                op: GroupV2MemberOp::Remove {
                    bot_id: bot_id.to_string(),
                },
            }))
        }
        "set_lead" => {
            let Some(group_id) =
                first_non_empty_str(arguments, &["groupId", "group_id", "spaceId", "space_id"])
            else {
                return Some(Err(
                    "manage_group(set_lead) requires group_id or space_id".to_string()
                ));
            };
            let Some(bot_id) = first_non_empty_str(
                arguments,
                &["botId", "bot_id", "identity_member_id", "member_id"],
            ) else {
                return Some(Err("manage_group(set_lead) requires bot_id".to_string()));
            };
            Some(Ok(GroupV2CommandPlan::MutateMembership {
                group_id: group_id.to_string(),
                op: GroupV2MemberOp::SetLead {
                    bot_id: bot_id.to_string(),
                },
            }))
        }
        _ => None,
    }
}

fn apply_group_v2_member_mutation(detail: &Value, op: &GroupV2MemberOp) -> Vec<Value> {
    let mut members: Vec<(String, String)> = detail
        .get("memberships")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let bot_id = first_non_empty_str(m, &["botId", "bot_id"])?.to_string();
                    let role = first_non_empty_str(m, &["role"])
                        .map(normalize_group_v2_member_role)
                        .unwrap_or("member")
                        .to_string();
                    Some((bot_id, role))
                })
                .collect()
        })
        .unwrap_or_default();

    match op {
        GroupV2MemberOp::Add { bot_id, role } => {
            if let Some((_, existing_role)) = members.iter_mut().find(|(id, _)| id == bot_id) {
                *existing_role = role.clone();
            } else {
                members.push((bot_id.clone(), role.clone()));
            }
        }
        GroupV2MemberOp::Remove { bot_id } => {
            members.retain(|(id, _)| id != bot_id);
        }
        GroupV2MemberOp::SetLead { bot_id } => {
            let mut found = false;
            for (id, role) in &mut members {
                if id == bot_id {
                    *role = "lead".to_string();
                    found = true;
                } else if role == "lead" {
                    *role = "member".to_string();
                }
            }
            if !found {
                members.push((bot_id.clone(), "lead".to_string()));
            }
        }
    }

    members
        .into_iter()
        .map(|(bot_id, role)| json!({ "botId": bot_id, "role": role }))
        .collect()
}

impl pulse_bridge::HostCommandCaller for Companion {
    fn call_host_command<'a>(
        &'a self,
        command: &'a str,
        operation_id: &'a str,
        args: &'a Value,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Value, client::HostCallError>> + Send + 'a>,
    > {
        Box::pin(async move {
            if self.uses_http() {
                let server_url = self.server_url.as_deref().unwrap_or_default();
                let bearer = self.effective_bearer_token();
                match client::call_host_v1_command(
                    server_url,
                    bearer,
                    self.conversation_id.as_deref(),
                    command,
                    operation_id,
                    args,
                )
                .await
                {
                    Ok(data) => Ok(data),
                    Err(v1_err) if v1_err.unmounted_v1_route => {
                        let message = BrokerMessage::Collaborate(BrokerCollaborateRequest {
                            token: self.token.clone(),
                            name: command.to_string(),
                            arguments: args.clone(),
                        });
                        let broker_resp = client::call_http(
                            server_url,
                            bearer,
                            self.conversation_id.as_deref(),
                            &self.product,
                            &message,
                        )
                        .await
                        .map_err(|io_err| client::HostCallError::transport(io_err.to_string()))?;
                        client::unwrap_broker_command_response(broker_resp)
                    }
                    Err(err) => Err(err),
                }
            } else if self.uses_socket() {
                let message = BrokerMessage::Collaborate(BrokerCollaborateRequest {
                    token: self.token.clone(),
                    name: command.to_string(),
                    arguments: args.clone(),
                });
                let broker_resp = client::call_broker(&self.socket_path, &message)
                    .await
                    .map_err(|io_err| client::HostCallError::transport(io_err.to_string()))?;
                client::unwrap_broker_command_response(broker_resp)
            } else {
                Err(client::HostCallError::transport(
                    "no Host HTTP or Socket IPC transport configured",
                ))
            }
        })
    }
}

fn required_string(arguments: &Value, name: &str) -> Result<String, String> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("{name} is required"))
}

fn resolve_conversation_id(flag: Option<String>) -> Option<String> {
    flag.or_else(|| std::env::var("DIMO_CONVERSATION_ID").ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Handshake-era MCP revisions this companion can speak. `2026-07-28` is
/// modern/stateless: Claude Code 2.1.292+ stdio probes it via `server/discover`
/// and stays on that revision when the probe returns `supportedVersions`.
/// An `initialize` request still selects handshake semantics; an omitted or
/// unknown handshake version must not be answered as modern.
const SUPPORTED_MCP_PROTOCOLS: &[&str] = &[
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    "2025-11-25",
    "2026-07-28",
];
const DEFAULT_MCP_PROTOCOL: &str = "2025-11-25";
const MODERN_MCP_PROTOCOL: &str = "2026-07-28";
const MCP_PROTOCOL_VERSION_META: &str = "io.modelcontextprotocol/protocolVersion";
const MCP_SERVER_INFO_META: &str = "io.modelcontextprotocol/serverInfo";

fn negotiate_protocol(params: Option<&Value>) -> &'static str {
    let requested = params
        .and_then(|value| value.get("protocolVersion"))
        .and_then(Value::as_str);
    SUPPORTED_MCP_PROTOCOLS
        .iter()
        .copied()
        .find(|version| Some(*version) == requested)
        .unwrap_or(DEFAULT_MCP_PROTOCOL)
}

fn server_info(product: &str) -> Value {
    let name = if product == "superagent" {
        "Dimo-superagent-mcp"
    } else {
        "dimo-mcp"
    };
    json!({
        "name": name,
        "version": env!("CARGO_PKG_VERSION")
    })
}

fn meta_protocol_version(params: Option<&Value>) -> Option<&str> {
    params.and_then(|value| {
        value
            .get(MCP_PROTOCOL_VERSION_META)
            .or_else(|| {
                value
                    .get("_meta")
                    .and_then(|meta| meta.get(MCP_PROTOCOL_VERSION_META))
            })
            .and_then(Value::as_str)
    })
}

fn discover_result(product: &str) -> Value {
    json!({
        "resultType": "complete",
        "supportedVersions": [MODERN_MCP_PROTOCOL],
        "capabilities": { "tools": {} },
        "_meta": { MCP_SERVER_INFO_META: server_info(product) }
    })
}

fn modernize_result(params: Option<&Value>, mut result: Value, product: &str) -> Value {
    if meta_protocol_version(params) != Some(MODERN_MCP_PROTOCOL) {
        return result;
    }
    if let Some(object) = result.as_object_mut() {
        object
            .entry("resultType")
            .or_insert_with(|| json!("complete"));
        object
            .entry("_meta")
            .or_insert_with(|| json!({ MCP_SERVER_INFO_META: server_info(product) }));
    }
    result
}

fn initialize_result(params: Option<&Value>, product: &str) -> Value {
    json!({
        "protocolVersion": negotiate_protocol(params),
        "capabilities": { "tools": {} },
        "serverInfo": server_info(product)
    })
}

fn next_handle() -> String {
    format!(
        "h-{}-{}",
        std::process::id(),
        HANDLE_COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// Stable string key for a JSON-RPC id (number or string).
fn id_key(id: &Option<Value>) -> Option<String> {
    id.as_ref().map(Value::to_string)
}

fn respond(id: Option<Value>, result: Value) -> Option<String> {
    let id = id?;
    serde_json::to_string(&json!({ "jsonrpc": "2.0", "id": id, "result": result })).ok()
}

fn respond_error(id: Option<Value>, code: i64, message: &str) -> Option<String> {
    let id = id?;
    serde_json::to_string(
        &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    )
    .ok()
}

async fn write_opt<W: AsyncWrite + Unpin>(
    stdout: &Arc<Mutex<W>>,
    response: Option<String>,
) -> bool {
    let Some(response) = response else {
        return false;
    };
    let mut out = stdout.lock().await;
    out.write_all(response.as_bytes()).await.is_ok()
        && out.write_all(b"\n").await.is_ok()
        && out.flush().await.is_ok()
}

/// Blocks on a background OS thread until `parent_pid` terminates.
/// Returns `true` when the parent process has exited, or `false` if monitoring
/// could not be established (e.g. `ERROR_ACCESS_DENIED`), in which case stdin
/// EOF remains the shutdown trigger.
fn wait_for_parent_exit(parent_pid: u32) -> bool {
    if parent_pid == 0 || parent_pid == std::process::id() {
        return false;
    }
    #[cfg(windows)]
    {
        wait_for_parent_exit_windows(parent_pid)
    }
    #[cfg(unix)]
    {
        wait_for_parent_exit_unix(parent_pid)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = parent_pid;
        false
    }
}

#[cfg(windows)]
fn wait_for_parent_exit_windows(parent_pid: u32) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const ERROR_ACCESS_DENIED: i32 = 5;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(
            desired_access: u32,
            inherit_handle: i32,
            process_id: u32,
        ) -> *mut std::ffi::c_void;
        fn WaitForSingleObject(handle: *mut std::ffi::c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }

    // SAFETY: Standard Win32 synchronization APIs on a PID owned by the host.
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, parent_pid);
        if handle.is_null() {
            return std::io::Error::last_os_error().raw_os_error() != Some(ERROR_ACCESS_DENIED);
        }
        let _ = WaitForSingleObject(handle, INFINITE);
        let _ = CloseHandle(handle);
        true
    }
}

#[cfg(unix)]
fn wait_for_parent_exit_unix(parent_pid: u32) -> bool {
    const EPERM: i32 = 1;
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
        fn getppid() -> i32;
    }
    let Ok(target_pid) = i32::try_from(parent_pid) else {
        return false;
    };
    if target_pid <= 0 {
        return false;
    }
    // SAFETY: `getppid()` and `kill(pid, 0)` are POSIX liveness checks for positive pids.
    let tracking_direct_parent = unsafe { getppid() } == target_pid;
    loop {
        if tracking_direct_parent && unsafe { getppid() } != target_pid {
            return true;
        }
        let rc = unsafe { kill(target_pid, 0) };
        if rc != 0 && std::io::Error::last_os_error().raw_os_error() != Some(EPERM) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn spawn_parent_watch(parent_pid: u32) -> Option<oneshot::Receiver<()>> {
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .name("dimo-mcp-parent-watch".to_string())
        .spawn(move || {
            if wait_for_parent_exit(parent_pid) {
                let _ = tx.send(());
            }
        })
        .ok()?;
    Some(rx)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    client::install_rustls_crypto_provider();
    let launch = match parse_args() {
        Ok(launch) => launch,
        Err(err) => {
            eprintln!("dimo-mcp: {err}");
            std::process::exit(2);
        }
    };
    let mut parent_exit_rx = launch.parent_pid.and_then(spawn_parent_watch);
    let companion = Arc::new(Companion::new(launch.args));
    let inflight: Arc<Inflight> = Arc::new(Inflight::default());
    let stdout = Arc::new(Mutex::new(tokio::io::stdout()));

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut exited_from_parent_watch = false;
    loop {
        let next_line = tokio::select! {
            biased;
            _ = async {
                if let Some(rx) = parent_exit_rx.as_mut() {
                    let _ = rx.await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                exited_from_parent_watch = true;
                break;
            }
            line = lines.next_line() => line,
        };
        let Ok(Some(line)) = next_line else {
            break;
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        match companion.classify(&value) {
            LineAction::Respond(response) => {
                write_opt(&stdout, Some(response)).await;
            }
            LineAction::Ignore => {}
            LineAction::Call {
                id,
                name,
                arguments,
                meta,
            } => {
                let companion = companion.clone();
                let inflight = inflight.clone();
                let stdout = stdout.clone();
                tokio::spawn(async move {
                    companion
                        .run_call(id, name, arguments, meta, inflight, stdout)
                        .await;
                });
            }
            LineAction::Cancel { request_id } => {
                if let Some(key) = id_key(&request_id)
                    && let Some(entry) = inflight.take(&key).await
                {
                    let _ = entry.cancel.send(());
                    if let Some(handle) = entry.external_handle {
                        let companion = companion.clone();
                        tokio::spawn(async move {
                            companion.send_broker_cancel(handle).await;
                        });
                    }
                }
            }
        }
    }

    // Parent gone (stdin EOF or parent PID exited): drain in-flight calls so no delegation is orphaned.
    for entry in inflight.drain().await {
        let _ = entry.cancel.send(());
        if let Some(handle) = entry.external_handle {
            companion.send_broker_cancel(handle).await;
        }
    }
    if exited_from_parent_watch {
        // Exit explicitly so a blocked `tokio::io::stdin()` reader thread on
        // Windows cannot hold the process alive after the parent has died.
        std::process::exit(0);
    }
}

#[cfg(test)]
mod parent_watch_tests {
    use super::*;

    #[test]
    fn parse_args_records_parent_pid_and_rejects_invalid_values() {
        let args = parse_args_from(
            [
                "--token",
                "tok-1",
                "--parent-pid",
                "4242",
            ]
            .into_iter()
            .map(String::from),
        )
        .expect("valid args");
        assert_eq!(args.parent_pid, Some(4242));

        let zero = parse_args_from(
            ["--token", "tok-1", "--parent-pid", "0"]
                .into_iter()
                .map(String::from),
        )
        .expect("zero parent-pid treated as disabled");
        assert_eq!(zero.parent_pid, None);

        let err = parse_args_from(
            ["--token", "tok-1", "--parent-pid", "not-a-pid"]
                .into_iter()
                .map(String::from),
        )
        .err()
        .expect("non-numeric parent-pid must fail");
        assert!(err.contains("--parent-pid"), "{err}");
    }

    #[test]
    fn wait_for_parent_exit_detects_terminated_child_process_and_missing_pid() {
        assert!(!wait_for_parent_exit(0));
        assert!(!wait_for_parent_exit(std::process::id()));
        assert!(wait_for_parent_exit(u32::MAX));

        #[cfg(windows)]
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .expect("spawn short-lived windows child");
        #[cfg(unix)]
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn short-lived unix child");

        let child_pid = child.id();
        let rx = spawn_parent_watch(child_pid).expect("spawn parent watch");
        let _ = child.wait();
        rx.blocking_recv()
            .expect("parent watch must signal once watched process exits");
    }
}

#[cfg(test)]
mod pulse_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

#[cfg(test)]
mod bot_v2_proxy_tests {
    use super::*;

    #[test]
    fn bot_coordinator_feature_exposes_all_18_bot_v2_tools_with_read_only_hints() {
        let features = CompanionFeatures::parse(Some("bot-coordinator"));
        let tools = enabled_tools(&features);
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().expect("tool name"))
            .collect();
        assert_eq!(
            names,
            vec![
                "bot_item_create",
                "bot_item_update",
                "bot_item_list",
                "worker_dispatch",
                "worker_batch_dispatch",
                "worker_inspect",
                "worker_steer",
                "worker_cancel",
                "worker_respond",
                "workspace_topology",
                "connector_offer",
                "google_setup_control",
                "memory_read",
                "memory_write",
                "memory_search",
                "bot_automation_list",
                "bot_automation_upsert",
                "bot_automation_delete",
            ]
        );
        for ro in [
            "bot_item_list",
            "worker_inspect",
            "workspace_topology",
            "memory_read",
            "memory_search",
            "bot_automation_list",
        ] {
            let tool = tools.iter().find(|t| t["name"] == ro).expect("ro tool");
            assert_eq!(tool["annotations"]["readOnlyHint"], true, "{ro}");
        }
        let expected: Vec<Value> = delegation_proto::bot_v2_tool_schemas()
            .into_iter()
            .map(exposure::ensure_tool_annotations)
            .collect();
        assert_eq!(tools, expected);
        let connector_offer = tools
            .iter()
            .find(|t| t["name"] == "connector_offer")
            .expect("connector_offer tool");
        assert_eq!(
            connector_offer["inputSchema"]["properties"]["connector_kind"]["enum"],
            json!(["mcp_server", "im_channel", "pulse_source"])
        );
        for tool in &tools {
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        }
    }

    #[test]
    fn bot_coordinator_always_advertises_tools_directly_even_with_deferred_proxy_flag() {
        let companion = Companion::new(Args {
            parent_connection_id: "conn-codex-bot".into(),
            socket_path: String::new(),
            token: "tok-bot".into(),
            features: CompanionFeatures::parse(Some("bot-coordinator,feedback,ask")),
            server_url: Some("http://127.0.0.1:41234".into()),
            server_token: None,
            conversation_id: None,
            workspace_root: None,
            product: "bot-coordinator".into(),
            exposure_mode: ExposureMode::DeferredProxy,
        });
        assert_eq!(companion.exposure_mode, ExposureMode::Full);
        let advertised: Vec<&str> = companion
            .tools
            .iter()
            .map(|t| t["name"].as_str().expect("tool name"))
            .collect();
        assert!(advertised.contains(&"connector_offer"));
        assert!(advertised.contains(&"bot_automation_list"));
        assert!(advertised.contains(&"bot_automation_upsert"));
        assert!(advertised.contains(&"bot_automation_delete"));
        assert!(!advertised.contains(&"tool_search"));
        assert!(!advertised.contains(&"tool_call"));
    }

    #[test]
    fn bot_worker_feature_exposes_only_minimal_read_only_tools() {
        let features = CompanionFeatures::parse(Some("bot-worker"));
        let tools = enabled_tools(&features);
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().expect("tool name"))
            .collect();
        assert_eq!(
            names,
            vec![
                "worker_inspect",
                "workspace_topology",
                "memory_read",
                "memory_search",
            ]
        );
    }

    #[test]
    fn bot_v2_tools_route_to_mcp_http_while_legacy_space_memory_stays_on_broker() {
        let bot_companion = Companion::new(Args {
            parent_connection_id: "conn-1".into(),
            socket_path: String::new(),
            token: "tok-bot".into(),
            features: CompanionFeatures::parse(Some("bot-coordinator")),
            server_url: Some("http://127.0.0.1:41234".into()),
            server_token: None,
            conversation_id: None,
            workspace_root: None,
            product: "bot-coordinator".into(),
            exposure_mode: ExposureMode::Full,
        });
        for name in [
            "bot_item_create",
            "bot_item_update",
            "bot_item_list",
            "worker_dispatch",
            "worker_batch_dispatch",
            "worker_inspect",
            "worker_steer",
            "worker_cancel",
            "worker_respond",
            "workspace_topology",
            "connector_offer",
            "memory_read",
            "memory_write",
            "memory_search",
            "bot_automation_list",
            "bot_automation_upsert",
            "bot_automation_delete",
        ] {
            assert!(
                bot_companion.should_proxy_to_mcp_http(name),
                "Bot v2 tool {name} must proxy to /mcp"
            );
        }

        let legacy_space_companion = Companion::new(Args {
            parent_connection_id: "conn-2".into(),
            socket_path: String::new(),
            token: "tok-space".into(),
            features: CompanionFeatures::parse(Some("collaboration,space")),
            server_url: Some("http://127.0.0.1:41234".into()),
            server_token: None,
            conversation_id: None,
            workspace_root: None,
            product: "delegation".into(),
            exposure_mode: ExposureMode::Full,
        });
        assert!(!legacy_space_companion.should_proxy_to_mcp_http("memory_search"));
        assert!(!legacy_space_companion.should_proxy_to_mcp_http("memory_write"));
    }

    #[test]
    fn manage_bot_maps_crud_actions_to_bot_v2_commands_with_compat_aliases() {
        let list_plan = map_manage_bot_to_v2(&json!({ "action": "list", "status": "active" }))
            .expect("list handled")
            .expect("valid list");
        assert_eq!(list_plan.command, "bot_v2.list");
        assert_eq!(list_plan.args, json!({ "status": "active" }));

        let get_plan = map_manage_bot_to_v2(&json!({ "action": "get", "bot_id": "bot-1" }))
            .expect("get handled")
            .expect("valid get");
        assert_eq!(get_plan.command, "bot_v2.get");
        assert_eq!(get_plan.args, json!({ "botId": "bot-1" }));

        let create_plan = map_manage_bot_to_v2(&json!({
            "action": "create",
            "nickname": "Atlas",
            "agent_id": "codex",
            "model": "gpt-5.4",
            "persona_prompt": "You are Atlas.",
            "space_id": "grp-ops"
        }))
        .expect("create handled")
        .expect("valid create");
        assert_eq!(create_plan.command, "bot_v2.create");
        assert_eq!(create_plan.args["request"]["name"], "Atlas");
        assert_eq!(create_plan.args["request"]["defaultAgentId"], "codex");
        assert_eq!(create_plan.args["request"]["defaultModel"], "gpt-5.4");
        assert_eq!(
            create_plan.args["request"]["soulMarkdown"],
            "You are Atlas."
        );
        assert_eq!(create_plan.attach_group_id.as_deref(), Some("grp-ops"));

        let update_plan = map_manage_bot_to_v2(&json!({
            "action": "update",
            "bot_id": "bot-1",
            "nickname": "Atlas V2",
            "model": "claude-opus-4-6",
            "persona_prompt": "Updated persona"
        }))
        .expect("update handled")
        .expect("valid update");
        assert_eq!(update_plan.command, "bot_v2.update");
        assert_eq!(update_plan.args["botId"], "bot-1");
        assert_eq!(update_plan.args["request"]["name"], "Atlas V2");
        assert_eq!(
            update_plan.args["request"]["defaultModel"],
            "claude-opus-4-6"
        );
        assert_eq!(
            update_plan.follow_up_soul.as_deref(),
            Some("Updated persona")
        );

        let delete_plan = map_manage_bot_to_v2(&json!({
            "action": "delete",
            "bot_id": "bot-1",
            "delete_home_dir": true
        }))
        .expect("delete handled")
        .expect("valid delete");
        assert_eq!(delete_plan.command, "bot_v2.delete");
        assert_eq!(
            delete_plan.args,
            json!({ "botId": "bot-1", "deleteHomeDir": true })
        );

        // Broker-only actions must fall through (None)
        assert!(map_manage_bot_to_v2(&json!({ "action": "list_agents" })).is_none());
        assert!(map_manage_bot_to_v2(&json!({ "action": "interrupt" })).is_none());
    }

    #[test]
    fn manage_group_maps_crud_and_membership_actions_to_group_v2_commands() {
        let create_plan = map_manage_group_to_v2(&json!({
            "action": "create",
            "name": "Ops Squad",
            "governance_mode": "lead_coordinated",
            "members": [{ "bot_id": "bot-a", "role": "lead" }]
        }))
        .expect("create handled")
        .expect("valid create");
        assert_eq!(
            create_plan,
            GroupV2CommandPlan::Direct {
                command: "group_v2.create",
                args: json!({
                    "input": {
                        "name": "Ops Squad",
                        "governanceMode": "lead_coordinated",
                        "members": [{ "botId": "bot-a", "role": "lead" }]
                    }
                }),
            }
        );

        let rename_plan = map_manage_group_to_v2(&json!({
            "action": "rename",
            "space_id": "grp-1",
            "name": "Core Ops"
        }))
        .expect("rename handled")
        .expect("valid rename");
        assert_eq!(
            rename_plan,
            GroupV2CommandPlan::Direct {
                command: "group_v2.update",
                args: json!({
                    "groupId": "grp-1",
                    "input": { "name": "Core Ops" }
                }),
            }
        );

        let detail = json!({
            "memberships": [
                { "botId": "bot-a", "role": "lead" },
                { "botId": "bot-b", "role": "member" }
            ]
        });
        let added = apply_group_v2_member_mutation(
            &detail,
            &GroupV2MemberOp::Add {
                bot_id: "bot-c".into(),
                role: "member".into(),
            },
        );
        assert_eq!(added.len(), 3);
        let promoted = apply_group_v2_member_mutation(
            &detail,
            &GroupV2MemberOp::SetLead {
                bot_id: "bot-b".into(),
            },
        );
        assert_eq!(
            promoted,
            vec![
                json!({ "botId": "bot-a", "role": "member" }),
                json!({ "botId": "bot-b", "role": "lead" }),
            ]
        );
        let removed = apply_group_v2_member_mutation(
            &detail,
            &GroupV2MemberOp::Remove {
                bot_id: "bot-a".into(),
            },
        );
        assert_eq!(removed, vec![json!({ "botId": "bot-b", "role": "member" })]);
    }

    #[test]
    fn removed_legacy_v1_collaboration_arms_are_rejected_as_unknown() {
        let companion = Companion::new(Args {
            parent_connection_id: "conn-1".into(),
            socket_path: String::new(),
            token: "tok".into(),
            features: CompanionFeatures::parse(Some("collaboration,space")),
            server_url: None,
            server_token: None,
            conversation_id: None,
            workspace_root: None,
            product: "delegation".into(),
            exposure_mode: ExposureMode::Full,
        });
        for dead_tool in [
            "list_roles",
            "create_role",
            "create_team",
            "create_collaboration_space",
            "post_to_space",
            "handoff",
            "ask_person",
            "resolve_card",
            "list_space_collection",
        ] {
            let err = companion
                .build_message(dead_tool, &json!({}), None)
                .expect_err("dead legacy V1 tool must not match");
            assert!(
                err.contains("unknown tool"),
                "expected unknown tool error for {dead_tool}, got: {err}"
            );
        }
        // Active manage_bot / manage_group remain valid on broker fallback
        assert!(
            companion
                .build_message("manage_bot", &json!({ "action": "list" }), None)
                .is_ok()
        );
        assert!(
            companion
                .build_message("manage_group", &json!({ "action": "list" }), None)
                .is_ok()
        );
    }
}
