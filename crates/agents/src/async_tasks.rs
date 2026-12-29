//! Background async task (such as Grok `workflow_updated`) state projection
//! and `_session/async_task/stop` helpers.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

pub const ASYNC_TASK_STOP_METHOD: &str = "_session/async_task/stop";
pub const ANTIGRAVITY_CHILD_UPDATE_METHOD: &str = "antigravity/session/child_update";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AsyncTaskUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_uses: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

/// Live or settled background task projected onto session state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AsyncTaskRecord {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `"running"` | `"paused"` | `"completed"` | `"failed"` | `"stopped"`
    pub state: String,
    #[serde(default)]
    pub can_stop: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AsyncTaskUsage>,
}

/// Incremental update for an async task (`spawned = true` only on
/// `async_task_spawned` or Grok `workflow_updated`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AsyncTaskDelta {
    pub id: String,
    #[serde(default)]
    pub spawned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_stop: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AsyncTaskUsage>,
}

pub fn async_task_state_is_terminal(state: &str) -> bool {
    matches!(state, "completed" | "failed" | "stopped")
}

/// Apply an `AsyncTaskDelta` to the session's task table.
///
/// Rules (Codeg baseline):
/// - Only `spawned: true` creates a new entry. Non-spawn updates for an unknown
///   `id` are dropped (`false`).
/// - Omitted fields (`None`) in progress/state deltas leave the existing field
///   unchanged.
/// - Terminal states (`completed`/`failed`/`stopped`) remain in `tasks` so late
///   `output_file_path` or `stopped` -> `completed` corrections still land; the
///   UI filters `liveAsyncTasks` to non-terminal records.
pub fn apply_async_task_delta(tasks: &mut Vec<AsyncTaskRecord>, delta: &AsyncTaskDelta) -> bool {
    if delta.id.trim().is_empty() {
        return false;
    }
    if let Some(existing) = tasks.iter_mut().find(|task| task.id == delta.id) {
        let before = existing.clone();
        if let Some(task_type) = &delta.task_type {
            existing.task_type = Some(task_type.clone());
        }
        if let Some(name) = &delta.name {
            existing.name = Some(name.clone());
        }
        if let Some(state) = &delta.state {
            existing.state = state.clone();
        }
        if let Some(can_stop) = delta.can_stop {
            existing.can_stop = can_stop;
        }
        if let Some(phase) = &delta.phase {
            existing.phase = Some(phase.clone());
        }
        if let Some(current_agent) = &delta.current_agent {
            existing.current_agent = Some(current_agent.clone());
        }
        if let Some(last_tool_name) = &delta.last_tool_name {
            existing.last_tool_name = Some(last_tool_name.clone());
        }
        if let Some(output_file_path) = &delta.output_file_path {
            existing.output_file_path = Some(output_file_path.clone());
        }
        if let Some(tool_call_id) = &delta.tool_call_id {
            existing.tool_call_id = Some(tool_call_id.clone());
        }
        if let Some(incoming_usage) = &delta.usage {
            let mut merged = existing.usage.clone().unwrap_or_default();
            if incoming_usage.total_tokens.is_some() {
                merged.total_tokens = incoming_usage.total_tokens;
            }
            if incoming_usage.tool_uses.is_some() {
                merged.tool_uses = incoming_usage.tool_uses;
            }
            if incoming_usage.duration_ms.is_some() {
                merged.duration_ms = incoming_usage.duration_ms;
            }
            existing.usage = Some(merged);
        }
        return *existing != before;
    }

    if !delta.spawned {
        return false;
    }

    tasks.push(AsyncTaskRecord {
        id: delta.id.clone(),
        task_type: delta.task_type.clone(),
        name: delta.name.clone(),
        state: delta.state.clone().unwrap_or_else(|| "running".to_string()),
        can_stop: delta.can_stop.unwrap_or(false),
        phase: delta.phase.clone(),
        current_agent: delta.current_agent.clone(),
        last_tool_name: delta.last_tool_name.clone(),
        output_file_path: delta.output_file_path.clone(),
        tool_call_id: delta.tool_call_id.clone(),
        usage: delta.usage.clone(),
    });
    true
}

fn non_empty_str(obj: &Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn parse_usage(obj: &Map<String, Value>) -> Option<AsyncTaskUsage> {
    let usage = obj.get("usage")?.as_object()?;
    let parsed = AsyncTaskUsage {
        total_tokens: usage
            .get("totalTokens")
            .or_else(|| usage.get("total_tokens"))
            .and_then(Value::as_u64),
        tool_uses: usage
            .get("toolUses")
            .or_else(|| usage.get("tool_uses"))
            .and_then(Value::as_u64),
        duration_ms: usage
            .get("durationMs")
            .or_else(|| usage.get("duration_ms"))
            .and_then(Value::as_u64),
    };
    if parsed.total_tokens.is_none() && parsed.tool_uses.is_none() && parsed.duration_ms.is_none() {
        None
    } else {
        Some(parsed)
    }
}

/// Parse Grok's `workflow_updated` extension notification into an `AsyncTaskDelta`.
/// Grok does not expose `_session/async_task/stop`, so `can_stop` is `Some(false)`.
pub fn parse_grok_workflow_updated(params: &Value) -> Option<(Option<String>, AsyncTaskDelta)> {
    let obj = params.as_object()?;
    let session_id = non_empty_str(obj, "sessionId").or_else(|| non_empty_str(obj, "session_id"));
    let workflow = obj
        .get("workflow")
        .and_then(Value::as_object)
        .unwrap_or(obj);
    let id = non_empty_str(workflow, "workflowId")
        .or_else(|| non_empty_str(workflow, "id"))
        .or_else(|| non_empty_str(obj, "workflowId"))?;
    let name = non_empty_str(workflow, "name")
        .or_else(|| non_empty_str(workflow, "title"))
        .or_else(|| non_empty_str(workflow, "description"));
    let raw_state = non_empty_str(workflow, "state")
        .or_else(|| non_empty_str(workflow, "status"))
        .unwrap_or_else(|| "running".to_string());
    let state = match raw_state.as_str() {
        "in_progress" | "active" | "running" => "running",
        "paused" | "waiting" => "paused",
        "completed" | "done" | "succeeded" => "completed",
        "failed" | "error" => "failed",
        "stopped" | "cancelled" | "canceled" => "stopped",
        other => other,
    }
    .to_string();
    let phase = non_empty_str(workflow, "phase").or_else(|| non_empty_str(workflow, "step"));
    let current_agent =
        non_empty_str(workflow, "currentAgent").or_else(|| non_empty_str(workflow, "agent"));
    let last_tool_name = non_empty_str(workflow, "lastToolName");

    Some((
        session_id,
        AsyncTaskDelta {
            id,
            spawned: true,
            task_type: Some("workflow".to_string()),
            name,
            state: Some(state),
            can_stop: Some(false),
            phase,
            current_agent,
            last_tool_name,
            output_file_path: None,
            tool_call_id: None,
            usage: parse_usage(workflow),
        },
    ))
}

/// Parse Antigravity's `antigravity/session/child_update` extension notification
/// into an `AsyncTaskDelta` keyed by `childSessionId`, returning the parent
/// `rootSessionId` alongside the delta so subagent lifecycles protect the parent
/// connection from idle timeouts and surface in the async-task dock.
pub fn parse_antigravity_child_update(params: &Value) -> Option<(Option<String>, AsyncTaskDelta)> {
    let obj = params.as_object()?;
    let root_session_id = non_empty_str(obj, "rootSessionId")
        .or_else(|| non_empty_str(obj, "root_session_id"))
        .or_else(|| non_empty_str(obj, "sessionId"))
        .or_else(|| non_empty_str(obj, "session_id"));
    let child_id =
        non_empty_str(obj, "childSessionId").or_else(|| non_empty_str(obj, "child_session_id"))?;
    let label = non_empty_str(obj, "label");
    let kind = non_empty_str(obj, "type")?;
    match kind.as_str() {
        "status" => {
            let raw_state = non_empty_str(obj, "state")?;
            let state = match raw_state.as_str() {
                "working" | "running" | "in_progress" => "running",
                "idle" | "waiting" => "paused",
                "completed" | "done" => "completed",
                "failed" | "error" => "failed",
                "stopped" | "cancelled" | "canceled" => "stopped",
                other => other,
            }
            .to_string();
            let usage = obj
                .get("tokens")
                .and_then(Value::as_u64)
                .and_then(|tokens| {
                    (tokens > 0).then_some(AsyncTaskUsage {
                        total_tokens: Some(tokens),
                        tool_uses: None,
                        duration_ms: None,
                    })
                });
            Some((
                root_session_id,
                AsyncTaskDelta {
                    id: child_id,
                    spawned: true,
                    task_type: Some("subagent".to_string()),
                    name: label,
                    state: Some(state),
                    can_stop: Some(false),
                    phase: None,
                    current_agent: None,
                    last_tool_name: None,
                    output_file_path: None,
                    tool_call_id: None,
                    usage,
                },
            ))
        }
        "update" => {
            let update_obj = obj.get("update").and_then(Value::as_object);
            let last_tool_name = update_obj.and_then(|u| {
                non_empty_str(u, "title")
                    .or_else(|| non_empty_str(u, "toolName"))
                    .or_else(|| non_empty_str(u, "kind"))
            });
            Some((
                root_session_id,
                AsyncTaskDelta {
                    id: child_id,
                    spawned: false,
                    task_type: Some("subagent".to_string()),
                    name: label,
                    state: None,
                    can_stop: None,
                    phase: None,
                    current_agent: None,
                    last_tool_name,
                    output_file_path: None,
                    tool_call_id: None,
                    usage: None,
                },
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn delta(id: &str, spawned: bool) -> AsyncTaskDelta {
        AsyncTaskDelta {
            id: id.to_string(),
            spawned,
            task_type: None,
            name: None,
            state: None,
            can_stop: None,
            phase: None,
            current_agent: None,
            last_tool_name: None,
            output_file_path: None,
            tool_call_id: None,
            usage: None,
        }
    }

    #[test]
    fn non_spawn_delta_for_unknown_task_is_dropped() {
        let mut tasks = Vec::new();
        let mut progress = delta("task-1", false);
        progress.name = Some("Halfway done".to_string());
        assert!(!apply_async_task_delta(&mut tasks, &progress));
        assert!(tasks.is_empty());
    }

    #[test]
    fn spawned_task_merges_partial_progress_and_retains_terminal_entry_for_late_updates() {
        let mut tasks = Vec::new();
        let mut spawned = delta("bg-1", true);
        spawned.task_type = Some("shell".to_string());
        spawned.name = Some("npm run watch".to_string());
        spawned.state = Some("running".to_string());
        spawned.can_stop = Some(true);
        spawned.tool_call_id = Some("toolu_bash_1".to_string());
        spawned.output_file_path = Some("/tmp/bg-1.log".to_string());
        assert!(apply_async_task_delta(&mut tasks, &spawned));
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].state, "running");
        assert!(tasks[0].can_stop);
        assert_eq!(tasks[0].name.as_deref(), Some("npm run watch"));

        let mut progress = delta("bg-1", false);
        progress.phase = Some("building".to_string());
        progress.usage = Some(AsyncTaskUsage {
            total_tokens: Some(1200),
            tool_uses: Some(3),
            duration_ms: None,
        });
        assert!(apply_async_task_delta(&mut tasks, &progress));
        assert_eq!(tasks[0].name.as_deref(), Some("npm run watch"));
        assert_eq!(tasks[0].output_file_path.as_deref(), Some("/tmp/bg-1.log"));
        assert_eq!(tasks[0].phase.as_deref(), Some("building"));
        assert_eq!(
            tasks[0].usage.as_ref().and_then(|u| u.total_tokens),
            Some(1200)
        );

        let mut stopped = delta("bg-1", false);
        stopped.state = Some("stopped".to_string());
        assert!(apply_async_task_delta(&mut tasks, &stopped));
        assert!(async_task_state_is_terminal(&tasks[0].state));

        let mut completed = delta("bg-1", false);
        completed.state = Some("completed".to_string());
        completed.output_file_path = Some("/tmp/bg-1-final.log".to_string());
        assert!(apply_async_task_delta(&mut tasks, &completed));
        assert_eq!(tasks[0].state, "completed");
        assert_eq!(
            tasks[0].output_file_path.as_deref(),
            Some("/tmp/bg-1-final.log")
        );
    }

    #[test]
    fn grok_workflow_updated_creates_non_stoppable_workflow_row() {
        let (session_id, delta) = parse_grok_workflow_updated(&json!({
            "sessionId": "sess-grok",
            "workflow": {
                "id": "wf-1",
                "name": "Deep Research",
                "state": "in_progress",
                "phase": "synthesizing",
                "currentAgent": "researcher"
            }
        }))
        .expect("grok workflow");
        assert_eq!(session_id.as_deref(), Some("sess-grok"));
        assert!(delta.spawned);
        assert_eq!(delta.can_stop, Some(false));
        assert_eq!(delta.task_type.as_deref(), Some("workflow"));
        assert_eq!(delta.state.as_deref(), Some("running"));
    }

    #[test]
    fn antigravity_child_update_maps_working_idle_and_completed_states() {
        let (root_sid, working) = parse_antigravity_child_update(&json!({
            "type": "status",
            "rootSessionId": "root-agy-1",
            "childSessionId": "child-agy-1",
            "label": "Codebase Researcher",
            "state": "working",
            "tokens": 4200
        }))
        .expect("working status");
        assert_eq!(root_sid.as_deref(), Some("root-agy-1"));
        assert!(working.spawned);
        assert_eq!(working.id, "child-agy-1");
        assert_eq!(working.task_type.as_deref(), Some("subagent"));
        assert_eq!(working.name.as_deref(), Some("Codebase Researcher"));
        assert_eq!(working.state.as_deref(), Some("running"));
        assert_eq!(
            working.usage.as_ref().and_then(|u| u.total_tokens),
            Some(4200)
        );

        let (_, idle) = parse_antigravity_child_update(&json!({
            "type": "status",
            "rootSessionId": "root-agy-1",
            "childSessionId": "child-agy-1",
            "state": "idle"
        }))
        .expect("idle status");
        assert_eq!(idle.state.as_deref(), Some("paused"));
        assert!(!async_task_state_is_terminal(
            idle.state.as_deref().unwrap()
        ));

        let (_, completed) = parse_antigravity_child_update(&json!({
            "type": "status",
            "rootSessionId": "root-agy-1",
            "childSessionId": "child-agy-1",
            "state": "completed"
        }))
        .expect("completed status");
        assert_eq!(completed.state.as_deref(), Some("completed"));
        assert!(async_task_state_is_terminal(
            completed.state.as_deref().unwrap()
        ));
    }
}
