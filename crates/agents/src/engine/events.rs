use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptMode {
    #[default]
    Normal,
    Steer,
    Compact,
}

#[derive(Debug, Clone, Default)]
pub struct EnginePromptRequest {
    pub prompt_id: Uuid,
    pub blocks: Vec<ContentBlock>,
    pub session_id: Option<String>,
    pub mode: PromptMode,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub service_tier: Option<String>,
    pub permission_mode: Option<String>,
    pub mcp_servers: Option<serde_json::Value>,
    pub additional_directories: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct EngineSteerRequest {
    pub steering_id: Uuid,
    pub expected_prompt_id: Option<Uuid>,
    pub session_id: Option<String>,
    pub blocks: Vec<ContentBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum EngineSteerReceipt {
    Accepted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        delivery_mode: String,
    },
    Rejected {
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct EngineForkRequest {
    pub source_session_id: Option<String>,
    pub new_session_id: Option<String>,
    pub checkpoint_point: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineForkReceipt {
    pub source_session_id: String,
    pub forked_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint_point: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EnginePermissionDecision {
    pub permission_id: String,
    pub approved: bool,
    pub option_id: Option<String>,
    pub updated_input: Option<serde_json::Value>,
    pub message: Option<String>,
    pub interrupt: bool,
}

/// Target point for atomic engine + Git rewind (Phase 1.4).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineCheckpoint {
    pub turn_ordinal: i32,
    pub git_ref: Option<String>,
    pub commit_oid: Option<String>,
    /// Engine-native rollback cursor (`beforeTurnId` on Codex, `resumeSessionAt` UUID on Claude).
    pub external_session_point: Option<String>,
    pub session_id: Option<String>,
}

/// Live rate-limit telemetry normalized from `account/rateLimits/updated` (Codex)
/// or `SDKRateLimitInfo` (Claude).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineRateLimits {
    pub requests_remaining: Option<i64>,
    pub tokens_remaining: Option<i64>,
    pub reset_at: Option<DateTime<Utc>>,
    pub credits_remaining: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utilization: Option<f64>,
}

/// Prompt cache telemetry synthesized strictly for official Anthropic sessions.
/// Raw token counts stay `None` when omitted by commercial SDK policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineCacheStatus {
    pub prompt_cache_ttl_remaining: Option<Duration>,
    pub prompt_cache_expires_at: Option<DateTime<Utc>>,
    pub cache_creation_input_tokens: Option<i64>,
    pub cache_read_input_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_ttl_tier: Option<String>,
}

/// Normalized event stream emitted by both `CodexNativeDriver` and `ClaudeNativeDriver`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EngineEvent {
    SessionInitialized {
        session_id: Option<String>,
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        slash_commands: Vec<String>,
    },
    TurnStarted {
        prompt_id: Option<String>,
        turn_id: Option<String>,
        session_id: Option<String>,
    },
    AssistantTextDelta {
        prompt_id: Option<String>,
        session_id: Option<String>,
        message_id: Option<String>,
        text: String,
    },
    ThinkingDelta {
        prompt_id: Option<String>,
        session_id: Option<String>,
        message_id: Option<String>,
        thinking: String,
    },
    AssistantMessage {
        prompt_id: Option<String>,
        session_id: Option<String>,
        message_id: Option<String>,
        text: String,
    },
    ToolCall {
        prompt_id: Option<String>,
        session_id: Option<String>,
        parent_tool_use_id: Option<String>,
        tool_use_id: Option<String>,
        tool_name: String,
        input: serde_json::Value,
    },
    ToolResult {
        prompt_id: Option<String>,
        session_id: Option<String>,
        parent_tool_use_id: Option<String>,
        tool_use_id: Option<String>,
        is_error: bool,
        content: serde_json::Value,
    },
    TerminalOutputDelta {
        prompt_id: Option<String>,
        session_id: Option<String>,
        call_id: Option<String>,
        delta: String,
    },
    PermissionRequested {
        permission_id: String,
        prompt_id: Option<String>,
        session_id: Option<String>,
        tool_name: String,
        input: serde_json::Value,
        decision_reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocked_path: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<crate::permissions::AgentPermissionOption>,
    },
    PermissionResolved {
        permission_id: String,
        prompt_id: Option<String>,
        session_id: Option<String>,
        behavior: String,
    },
    QuestionRequested {
        request_id: String,
        prompt_id: Option<String>,
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_call_id: Option<String>,
        questions: serde_json::Value,
    },
    PlanUpdated {
        prompt_id: Option<String>,
        session_id: Option<String>,
        entries: Vec<EnginePlanEntry>,
    },
    UsageUpdated {
        prompt_id: Option<String>,
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_read_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_write_tokens: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_used: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_window: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_estimated: Option<bool>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        context_categories: Vec<crate::conversation::ContextUsageCategory>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        is_turn_summary: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    SubagentSpawned {
        prompt_id: Option<String>,
        session_id: Option<String>,
        subagent_id: String,
        parent_tool_use_id: Option<String>,
        subagent_type: Option<String>,
        description: Option<String>,
    },
    SubagentUpdated {
        prompt_id: Option<String>,
        session_id: Option<String>,
        subagent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_use_id: Option<String>,
        text_delta: String,
    },
    SubagentCompleted {
        prompt_id: Option<String>,
        session_id: Option<String>,
        subagent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_use_id: Option<String>,
        status: String,
        summary: Option<String>,
    },
    HookEvent {
        prompt_id: Option<String>,
        session_id: Option<String>,
        hook_name: String,
        payload: serde_json::Value,
    },
    PromptSteered {
        prompt_id: Option<String>,
        session_id: Option<String>,
    },
    RequestRetrying {
        prompt_id: Option<String>,
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_attempts: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delay_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
    RateLimitsUpdated {
        session_id: Option<String>,
        rate_limits: EngineRateLimits,
    },
    CacheStatusUpdated {
        session_id: Option<String>,
        cache_status: EngineCacheStatus,
    },
    AutoCompactionChanged {
        session_id: Option<String>,
        in_progress: bool,
    },
    SessionForked {
        source_session_id: String,
        session_id: String,
        checkpoint_point: Option<String>,
    },
    SessionReverted {
        session_id: String,
        checkpoint_point: Option<String>,
    },
    TurnCompleted {
        prompt_id: Option<String>,
        turn_id: Option<String>,
        session_id: Option<String>,
        stop_reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        served_model: Option<String>,
    },
    TurnInterrupted {
        prompt_id: Option<String>,
        session_id: Option<String>,
        reason: String,
    },
    TurnError {
        prompt_id: Option<String>,
        session_id: Option<String>,
        message: String,
    },
}

/// Protocol-neutral selectable choice for session control dropdowns (mode / effort).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSelectChoice {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Engine-declared session mode options and canonical default / YOLO mode identifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineModeSpec {
    pub modes: Vec<EngineSelectChoice>,
    pub default_mode_id: String,
    pub yolo_mode_id: String,
}

/// Engine-declared reasoning effort selector specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineEffortSpec {
    pub choices: Vec<EngineSelectChoice>,
    pub default_value: String,
}

/// Engine-declared slash command advertised before session initialization pushes runtime commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineCommandSpec {
    pub name: String,
    pub description: String,
}

/// Full capability & control-plane specification advertised by a [`NativeEngineDriver`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineCapabilities {
    pub engine_id: String,
    pub supports_native_steer: bool,
    pub supports_native_revert: bool,
    pub supports_native_fork: bool,
    pub supports_rate_limit_push: bool,
    pub supports_prompt_cache_ttl: bool,
    pub records_idle_compaction_activity: bool,
    pub modes: EngineModeSpec,
    pub effort: Option<EngineEffortSpec>,
    pub default_commands: Vec<EngineCommandSpec>,
}

/// Normalized UI classification & optional vendor metadata for a native tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineToolClassification {
    pub semantic_kind: String,
    pub title: String,
    pub meta: Option<Value>,
}

/// Normalize a tool or action name into a lowercase alphanumeric key matching
/// the frontend's `canonicalToolName`.
pub(crate) fn canonical_tool_key(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

/// Returns `true` when `canonical_action` names a subagent lifecycle wait/close
/// operation rather than a subagent launch.
pub(crate) fn is_subagent_lifecycle_action(canonical_action: &str) -> bool {
    matches!(
        canonical_action,
        "wait"
            | "waitagent"
            | "close"
            | "closeagent"
            | "getdelegationstatus"
            | "getcommandorsubagentoutput"
            | "getsubagentoutput"
            | "canceldelegation"
    )
}

pub(super) fn bare_mcp_tool_name(raw_name: &str) -> &str {
    if let Some(rest) = raw_name.strip_prefix("mcp__")
        && let Some((_, tool)) = rest.split_once("__")
    {
        return tool;
    }
    if let Some((_, tool)) = raw_name.rsplit_once(" / ") {
        return tool;
    }
    raw_name
}

/// Returns `true` when `raw_name` is a Host-mediated delegation or delegation
/// lifecycle tool (which renders via `DelegationCard`, not `SubagentCard`).
pub(crate) fn is_host_delegation_tool_name(raw_name: &str) -> bool {
    let bare = canonical_tool_key(bare_mcp_tool_name(raw_name));
    matches!(
        bare.as_str(),
        "delegatetask"
            | "delegatetoagent"
            | "workerdispatch"
            | "workerbatchdispatch"
            | "threadlaunch"
            | "createthreads"
            | "taskstatus"
            | "taskcancel"
            | "getdelegationstatus"
            | "canceldelegation"
    )
}

pub(super) fn non_empty_str<'a>(obj: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| obj.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) fn clamp_subagent_title(text: &str) -> String {
    text.trim().chars().take(80).collect()
}

pub(super) fn meta_has_parent_tool_use_id(meta: Option<&Map<String, Value>>) -> bool {
    let Some(meta) = meta else {
        return false;
    };
    if non_empty_str(
        meta,
        &[
            "parentToolUseId",
            "parentToolCallId",
            "codebuddy.ai/parentToolCallId",
        ],
    )
    .is_some()
    {
        return true;
    }
    meta.get("claudeCode")
        .and_then(Value::as_object)
        .and_then(|cc| non_empty_str(cc, &["parentToolUseId"]))
        .is_some()
}

pub(super) fn read_subagent_type_from_input(input_obj: &Map<String, Value>) -> Option<String> {
    if let Some(direct) = non_empty_str(
        input_obj,
        &["subagent_type", "agent_type", "subagentType", "agentRole"],
    ) {
        return Some(direct.to_string());
    }
    if let Some(cursor_case) = input_obj
        .get("subagentType")
        .and_then(Value::as_object)
        .and_then(|obj| non_empty_str(obj, &["case"]))
    {
        return Some(cursor_case.to_string());
    }
    if let Some(antigravity_type) = non_empty_str(input_obj, &["TypeName"])
        && non_empty_str(input_obj, &["Role", "Prompt", "prompt", "description"]).is_some()
    {
        return Some(antigravity_type.to_string());
    }
    None
}

/// Classify a native or ACP tool call as a vendor subagent launch when its tool
/// name, structured input schema, or vendor `_meta` identifies a subagent.
///
/// Returns `None` for Host delegation tools, subagent wait/close lifecycle
/// calls, Codex non-started activity heartbeats, nested child tool calls, and
/// ordinary non-subagent tools.
pub(crate) fn classify_subagent_tool_call(
    raw_name: &str,
    input: &Value,
    existing_meta: Option<&Map<String, Value>>,
) -> Option<EngineToolClassification> {
    if is_host_delegation_tool_name(raw_name) {
        return None;
    }

    let input_obj = input.as_object();
    if let Some(obj) = input_obj
        && let Some(wrapped) = non_empty_str(obj, &["tool_name", "toolName", "name"])
        && is_host_delegation_tool_name(wrapped)
    {
        return None;
    }

    let canonical = canonical_tool_key(raw_name);
    if is_subagent_lifecycle_action(&canonical) {
        return None;
    }

    if let Some(codex_sub) = existing_meta
        .and_then(|m| m.get("codex"))
        .and_then(Value::as_object)
        .and_then(|c| c.get("subagent"))
        .and_then(Value::as_object)
    {
        let act =
            non_empty_str(codex_sub, &["activity", "activityKind"]).map(str::to_ascii_lowercase);
        let is_started = matches!(act.as_deref(), Some("started"))
            || (act.is_none()
                && non_empty_str(
                    codex_sub,
                    &["threadId", "agentThreadId", "path", "agentPath"],
                )
                .is_some());
        if !is_started {
            return None;
        }
    }

    if canonical == "collabagenttoolcall"
        || canonical == "collabtoolcall"
        || input_obj
            .and_then(|obj| non_empty_str(obj, &["type"]))
            .is_some_and(|t| {
                let ct = canonical_tool_key(t);
                ct == "collabagenttoolcall" || ct == "collabtoolcall"
            })
    {
        let action = input_obj
            .and_then(|obj| non_empty_str(obj, &["tool", "action"]))
            .map(canonical_tool_key)
            .unwrap_or_default();
        if is_subagent_lifecycle_action(&action) {
            return None;
        }
    }

    if meta_has_parent_tool_use_id(existing_meta) {
        return None;
    }

    let vendor_grok_spawn = existing_meta
        .and_then(|m| m.get("x.ai/tool"))
        .and_then(Value::as_object)
        .and_then(|t| non_empty_str(t, &["name"]))
        == Some("spawn_subagent");
    let vendor_codex_started = existing_meta
        .and_then(|m| m.get("codex"))
        .and_then(Value::as_object)
        .and_then(|c| c.get("subagent"))
        .and_then(Value::as_object)
        .is_some();
    let vendor_claude_flag = existing_meta
        .and_then(|m| m.get("claudeCode"))
        .and_then(Value::as_object)
        .is_some_and(|cc| {
            cc.get("subagent").and_then(Value::as_bool) == Some(true)
                || non_empty_str(cc, &["toolName"])
                    .is_some_and(|n| matches!(canonical_tool_key(n).as_str(), "agent" | "task"))
        });
    let vendor_air_flag = existing_meta
        .and_then(|m| m.get("jetbrains"))
        .and_then(Value::as_object)
        .and_then(|jb| jb.get("air"))
        .and_then(Value::as_object)
        .and_then(|air| air.get("subagent"))
        .and_then(Value::as_bool)
        == Some(true);
    let vendor_codebuddy_flag = existing_meta.is_some_and(|m| {
        non_empty_str(m, &["codebuddy.ai/toolName"]) == Some("Agent")
            || non_empty_str(m, &["codebuddy.ai/subagentType"]).is_some()
            || m.get("codebuddy.ai/isSubagent").and_then(Value::as_bool) == Some(true)
    });
    let already_has_subagent_meta = existing_meta
        .and_then(|m| m.get("subagent"))
        .is_some_and(Value::is_object);

    let subagent_type_from_input = input_obj.and_then(read_subagent_type_from_input);
    let has_prompt_or_desc = input_obj.is_some_and(|obj| {
        non_empty_str(
            obj,
            &["description", "prompt", "Prompt", "Role", "objective"],
        )
        .is_some()
    });
    let has_explicit_task_tool_name = input_obj
        .and_then(|obj| non_empty_str(obj, &["_toolName"]))
        .is_some_and(|n| n.eq_ignore_ascii_case("task"))
        && has_prompt_or_desc;

    let name_is_explicit_subagent = matches!(
        canonical.as_str(),
        "spawnsubagent"
            | "spawnagent"
            | "subagentlaunch"
            | "invokesubagent"
            | "usesubagent"
            | "runsubagent"
            | "callsubagent"
            | "dispatchsubagent"
            | "dispatchagent"
            | "subagent"
            | "collabagenttoolcall"
            | "collabtoolcall"
    );
    let name_is_agent_or_task = matches!(canonical.as_str(), "agent" | "task")
        && (subagent_type_from_input.is_some() || has_prompt_or_desc);
    let input_is_collab = input_obj
        .and_then(|obj| non_empty_str(obj, &["type"]))
        .is_some_and(|t| {
            let ct = canonical_tool_key(t);
            ct == "collabagenttoolcall" || ct == "collabtoolcall"
        });

    let matched = name_is_explicit_subagent
        || name_is_agent_or_task
        || input_is_collab
        || subagent_type_from_input.is_some()
        || has_explicit_task_tool_name
        || vendor_grok_spawn
        || vendor_codex_started
        || vendor_claude_flag
        || vendor_air_flag
        || vendor_codebuddy_flag
        || already_has_subagent_meta;

    if !matched {
        return None;
    }

    let role = input_obj
        .and_then(|obj| non_empty_str(obj, &["Role", "role", "agentRole"]))
        .map(str::to_string);
    let description = input_obj
        .and_then(|obj| {
            non_empty_str(
                obj,
                &[
                    "description",
                    "Role",
                    "objective",
                    "title",
                    "prompt",
                    "Prompt",
                ],
            )
        })
        .map(clamp_subagent_title)
        .filter(|s| !s.is_empty());

    let title = description
        .clone()
        .or_else(|| role.as_deref().map(clamp_subagent_title))
        .or_else(|| {
            subagent_type_from_input
                .as_deref()
                .map(clamp_subagent_title)
        })
        .or_else(|| {
            let trimmed = raw_name.trim();
            (!trimmed.is_empty()).then(|| clamp_subagent_title(trimmed))
        })
        .unwrap_or_else(|| "Subagent".to_string());

    let mut subagent_obj = existing_meta
        .and_then(|m| m.get("subagent"))
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if !raw_name.trim().is_empty() {
        subagent_obj
            .entry("rawToolName".to_string())
            .or_insert_with(|| Value::String(raw_name.trim().to_string()));
    }
    if let Some(ref st) = subagent_type_from_input {
        subagent_obj
            .entry("subagentType".to_string())
            .or_insert_with(|| Value::String(st.clone()));
    }
    if let Some(ref r) = role {
        subagent_obj
            .entry("role".to_string())
            .or_insert_with(|| Value::String(r.clone()));
    }
    if let Some(ref desc) = description {
        subagent_obj
            .entry("description".to_string())
            .or_insert_with(|| Value::String(desc.clone()));
    }

    let mut meta = Map::new();
    meta.insert("subagent".to_string(), Value::Object(subagent_obj));

    Some(EngineToolClassification {
        semantic_kind: "subagent".to_string(),
        title,
        meta: Some(Value::Object(meta)),
    })
}

/// Shared baseline tool classification for native engines (`mcp__<server>__<tool>`,
/// shell, edit, read, search, fetch, plan, subagent).
pub fn classify_standard_tool_call(raw_name: &str, input: &Value) -> EngineToolClassification {
    if let Some(mcp_rest) = raw_name.strip_prefix("mcp__") {
        let mut parts = mcp_rest.splitn(2, "__");
        let server = parts.next().unwrap_or("");
        let tool = parts.next().unwrap_or(mcp_rest);
        let mut meta = Map::new();
        meta.insert(
            "mcp".to_string(),
            json!({
                "server": server,
                "tool": tool,
            }),
        );
        let title = if server.is_empty() {
            tool.to_string()
        } else {
            format!("{server} / {tool}")
        };
        return EngineToolClassification {
            semantic_kind: "other".to_string(),
            title,
            meta: Some(Value::Object(meta)),
        };
    }

    let (semantic_kind, title) = match raw_name {
        "Bash" | "commandExecution" | "shell" | "exec_command" => {
            let cmd = input
                .get("command")
                .and_then(|v| {
                    v.as_str().map(str::to_string).or_else(|| {
                        v.as_array().map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                    })
                })
                .or_else(|| {
                    input
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| raw_name.to_string());
            ("execute".to_string(), cmd)
        }
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "fileChange" | "apply_patch" => {
            let path = input
                .get("file_path")
                .or_else(|| input.get("notebook_path"))
                .or_else(|| input.get("path"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    input
                        .get("changes")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(|c| c.get("path").or_else(|| c.get("filePath")))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
            let title = match path {
                Some(p) if !p.is_empty() => format!("{raw_name} {p}"),
                _ => raw_name.to_string(),
            };
            ("edit".to_string(), title)
        }
        "Read" | "imageView" => {
            let path = input
                .get("file_path")
                .or_else(|| input.get("path"))
                .and_then(Value::as_str);
            let title = match path {
                Some(p) if !p.is_empty() => format!("Read {p}"),
                _ => raw_name.to_string(),
            };
            ("read".to_string(), title)
        }
        "Grep" | "Glob" | "ToolSearch" => {
            let pattern = input
                .get("pattern")
                .or_else(|| input.get("query"))
                .and_then(Value::as_str);
            let title = match pattern {
                Some(p) if !p.is_empty() => format!("{raw_name} {p}"),
                _ => raw_name.to_string(),
            };
            ("search".to_string(), title)
        }
        "WebFetch" | "WebSearch" | "webSearch" => {
            let target = input
                .get("url")
                .or_else(|| input.get("query"))
                .and_then(Value::as_str);
            let title = match target {
                Some(t) if !t.is_empty() => format!("{raw_name} {t}"),
                _ => raw_name.to_string(),
            };
            ("fetch".to_string(), title)
        }
        "TodoWrite" => ("think".to_string(), "Update Plan".to_string()),
        _ => {
            if let Some(subagent) = classify_subagent_tool_call(raw_name, input, None) {
                return subagent;
            }
            ("other".to_string(), raw_name.to_string())
        }
    };

    EngineToolClassification {
        semantic_kind,
        title,
        meta: None,
    }
}
