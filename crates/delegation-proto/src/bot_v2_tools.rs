//! Canonical Bot v2 MCP tool names and JSON schemas shared between the Host
//! (`server`) and the `dimo-mcp` companion (ADR-0094, ADR-0095, ADR-0096).

use serde_json::{Value, json};

/// Complete list of the 14 Bot v2 MCP tool names.
pub const BOT_V2_TOOL_NAMES: &[&str] = &[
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
];

/// Read-only Bot v2 MCP tools eligible for `readOnlyHint: true`.
pub const BOT_V2_READ_ONLY_TOOLS: &[&str] = &[
    "bot_item_list",
    "worker_inspect",
    "workspace_topology",
    "memory_read",
    "memory_search",
];

/// Minimal Bot v2 MCP tool subset exposed to Bot Worker sessions by default.
pub const BOT_V2_WORKER_TOOL_NAMES: &[&str] = &[
    "worker_inspect",
    "workspace_topology",
    "memory_read",
    "memory_search",
];

/// Returns `true` when `name` is one of the 14 Bot v2 MCP tools.
pub fn is_bot_v2_tool(name: &str) -> bool {
    BOT_V2_TOOL_NAMES.contains(&name)
}

/// Returns `true` when `name` is in the default Bot Worker MCP tool subset.
pub fn is_bot_v2_worker_tool(name: &str) -> bool {
    BOT_V2_WORKER_TOOL_NAMES.contains(&name)
}

/// Returns strict JSON schemas for all 14 Bot v2 MCP tools.
pub fn bot_v2_tool_schemas() -> Vec<Value> {
    vec![
        json!({
            "name": "bot_item_create",
            "description": "Create a persistent BotItem to track non-trivial work for this Bot.",
            "inputSchema": {
                "type": "object",
                "required": ["title"],
                "additionalProperties": false,
                "properties": {
                    "bot_id": { "type": "string", "description": "Optional bot_id (must match authenticated session bot_id)." },
                    "title": { "type": "string", "minLength": 1, "description": "Short action-oriented title for the work item." },
                    "summary": { "type": "string", "description": "Detailed brief or acceptance criteria." },
                    "priority": { "type": "string", "enum": ["low", "normal", "high", "urgent"] },
                    "status": { "type": "string", "enum": ["open", "working", "needs_you", "waiting"] },
                    "group_id": { "type": "string", "description": "Optional GroupSpace ID when projecting into a multi-Bot group." },
                    "parent_item_id": { "type": "string", "description": "Optional parent BotItem ID for decomposition." },
                    "source_kind": { "type": "string", "enum": ["user", "im", "pulse", "look_around", "group", "system"] },
                    "source_ref": { "type": "string", "description": "Optional source message/event reference." },
                    "needs_you_reason": { "type": "string" },
                    "needs_you_payload": { "type": "object" },
                    "waiting_until": { "type": "string", "description": "Optional RFC3339 UTC wake timestamp." },
                    "waiting_event_topic": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "bot_item_update",
            "description": "Update an existing BotItem using optimistic locking (`expected_version`).",
            "inputSchema": {
                "type": "object",
                "required": ["item_id", "expected_version"],
                "additionalProperties": false,
                "properties": {
                    "bot_id": { "type": "string" },
                    "item_id": { "type": "string", "minLength": 1 },
                    "expected_version": { "type": "integer", "minimum": 1 },
                    "title": { "type": "string", "minLength": 1 },
                    "summary": { "type": "string" },
                    "status": { "type": "string", "enum": ["open", "working", "needs_you", "waiting", "done", "dismissed"] },
                    "priority": { "type": "string", "enum": ["low", "normal", "high", "urgent"] },
                    "needs_you_reason": { "type": ["string", "null"] },
                    "needs_you_payload": { "type": ["object", "null"] },
                    "waiting_until": { "type": ["string", "null"] },
                    "waiting_event_topic": { "type": ["string", "null"] }
                }
            }
        }),
        read_only_tool(json!({
            "name": "bot_item_list",
            "description": "List persistent BotItems owned by this Bot, optionally filtered by status.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "bot_id": { "type": "string" },
                    "status": { "type": "string", "enum": ["open", "working", "needs_you", "waiting", "done", "dismissed"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                }
            }
        })),
        json!({
            "name": "worker_dispatch",
            "description": "Dispatch an observable Bot Worker in an isolated Git worktree or paired remote host for a BotItem.",
            "inputSchema": {
                "type": "object",
                "required": ["item_id", "prompt"],
                "additionalProperties": false,
                "properties": {
                    "bot_id": { "type": "string" },
                    "item_id": { "type": "string", "minLength": 1 },
                    "prompt": { "type": "string", "minLength": 1, "description": "Self-contained brief for the Worker." },
                    "role_label": { "type": "string", "description": "Short role label shown in the Worker card (e.g. 'Backend Fix', 'Test Audit')." },
                    "host": { "type": "string", "description": "Target host ('local' or paired environment_id)." },
                    "target_environment_id": { "type": "string", "description": "Alias for `host`." },
                    "project": { "type": "string", "description": "Target project_id from `workspace_topology`." },
                    "target_project_id": { "type": "string", "description": "Alias for `project`." },
                    "worktree": { "type": "string", "enum": ["new_worktree", "existing_worktree", "root", "scratch"] },
                    "worktree_strategy": { "type": "string", "enum": ["new_worktree", "existing_worktree", "root", "scratch"] },
                    "worktree_path": { "type": "string" },
                    "git_branch": { "type": "string" },
                    "agent_id": { "type": "string", "description": "Agent ID from `workspace_topology`." },
                    "model": { "type": "string", "description": "Optional model override." },
                    "model_id": { "type": "string", "description": "Alias for `model`." },
                    "completion_wake": { "type": "string", "enum": ["always", "settled_only", "silent"] },
                    "connector_grants": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Binding IDs marked `inheritable_by_workers = true` to expose to this Worker."
                    }
                }
            }
        }),
        json!({
            "name": "worker_batch_dispatch",
            "description": "Dispatch 1..N observable Bot Workers in parallel across projects, worktrees, or paired hosts.",
            "inputSchema": {
                "type": "object",
                "required": ["workers"],
                "additionalProperties": false,
                "properties": {
                    "bot_id": { "type": "string" },
                    "workers": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 16,
                        "items": {
                            "type": "object",
                            "required": ["item_id", "prompt"],
                            "additionalProperties": false,
                            "properties": {
                                "bot_id": { "type": "string" },
                                "item_id": { "type": "string", "minLength": 1 },
                                "prompt": { "type": "string", "minLength": 1 },
                                "role_label": { "type": "string" },
                                "host": { "type": "string" },
                                "target_environment_id": { "type": "string" },
                                "project": { "type": "string" },
                                "target_project_id": { "type": "string" },
                                "worktree": { "type": "string", "enum": ["new_worktree", "existing_worktree", "root", "scratch"] },
                                "worktree_strategy": { "type": "string", "enum": ["new_worktree", "existing_worktree", "root", "scratch"] },
                                "worktree_path": { "type": "string" },
                                "git_branch": { "type": "string" },
                                "agent_id": { "type": "string" },
                                "model": { "type": "string" },
                                "model_id": { "type": "string" },
                                "completion_wake": { "type": "string", "enum": ["always", "settled_only", "silent"] },
                                "connector_grants": {
                                    "type": "array",
                                    "items": { "type": "string" }
                                }
                            }
                        }
                    }
                }
            }
        }),
        read_only_tool(json!({
            "name": "worker_inspect",
            "description": "Inspect a Bot Worker's live status, progress phase, recent turn summaries, and pending questions.",
            "inputSchema": {
                "type": "object",
                "required": ["worker_run_id"],
                "additionalProperties": false,
                "properties": {
                    "worker_run_id": { "type": "string", "minLength": 1 }
                }
            }
        })),
        json!({
            "name": "worker_steer",
            "description": "Send a follow-up steering instruction to a running or paused Bot Worker.",
            "inputSchema": {
                "type": "object",
                "required": ["worker_run_id", "instruction"],
                "additionalProperties": false,
                "properties": {
                    "worker_run_id": { "type": "string", "minLength": 1 },
                    "instruction": { "type": "string", "minLength": 1 }
                }
            }
        }),
        json!({
            "name": "worker_cancel",
            "description": "Cancel an active Bot Worker and roll back its temporary worktree if safe.",
            "inputSchema": {
                "type": "object",
                "required": ["worker_run_id"],
                "additionalProperties": false,
                "properties": {
                    "worker_run_id": { "type": "string", "minLength": 1 },
                    "reason": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "worker_respond",
            "description": "Respond to a blocked Bot Worker's pending question or permission request within OrchestrationModeLimit (escalating above ceiling to BotItem(needs_you)).",
            "inputSchema": {
                "type": "object",
                "required": ["worker_run_id", "response"],
                "additionalProperties": false,
                "properties": {
                    "worker_run_id": { "type": "string", "minLength": 1 },
                    "response": { "description": "Structured JSON object or plain string answer for the Worker's pending request." }
                }
            }
        }),
        read_only_tool(json!({
            "name": "workspace_topology",
            "description": "Return a single-call aggregate snapshot of paired hosts, local/remote projects, and ready agents.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "include_offline_hosts": { "type": "boolean" },
                    "include_unavailable_agents": { "type": "boolean" }
                }
            }
        })),
        json!({
            "name": "connector_offer",
            "description": "Emit an inline UI offer card proposing to bind an unassigned MCP server, IM channel, or Pulse source to this Bot.",
            "inputSchema": {
                "type": "object",
                "required": ["provider", "reason"],
                "additionalProperties": false,
                "properties": {
                    "bot_id": { "type": "string" },
                    "provider": { "type": "string", "minLength": 1, "description": "Provider identifier (e.g. 'github', 'linear', 'feishu', 'slack')." },
                    "connector_kind": { "type": "string", "enum": ["mcp_server", "im_channel", "pulse_source"] },
                    "suggested_binding_id": { "type": "string", "description": "Suggested binding_id slug (defaults to normalized provider)." },
                    "name": { "type": "string", "description": "Optional human-friendly display name for the connector offer." },
                    "endpoint_url": { "type": "string", "description": "Optional HTTP/SSE MCP server endpoint URL." },
                    "suggested_config": { "type": "object", "description": "Optional suggested connector configuration object (e.g. endpoint, transport, command, args)." },
                    "reason": { "type": "string", "minLength": 1, "description": "Why this Bot needs the connector." },
                    "suggested_account_id": { "type": "string" },
                    "suggested_allowed_tools": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "inheritable_by_workers": { "type": "boolean" }
                }
            }
        }),
        read_only_tool(json!({
            "name": "memory_read",
            "description": "Read scoped Bot Home memory (`MEMORY.md`, `SOUL.md`, `memory/topics/<slug>.md`, `memory/archive.md`, `memory/journal`, or full snapshot) wrapped in prompt-injection data fences.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "bot_id": { "type": "string" },
                    "target": { "type": "string", "enum": ["memory", "soul", "topic", "archive", "journal", "snapshot"] },
                    "topic": { "type": "string", "description": "Single-segment safe topic slug when target='topic'." },
                    "max_journal_lines": { "type": "integer", "minimum": 1, "maximum": 200 },
                    "fenced": { "type": "boolean", "description": "Wrap content in <untrusted_memory_data> fence (default: true)." }
                }
            }
        })),
        json!({
            "name": "memory_write",
            "description": "Write, update, or remove scoped Bot Home memory (`MEMORY.md`, `memory/topics/<slug>.md`, or `memory/journal/YYYY-MM.md`) enforcing SecretScanner, 14-day Re-add Guard, and line caps.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "bot_id": { "type": "string" },
                    "target": { "type": "string", "enum": ["memory", "topic", "journal"] },
                    "op": { "type": "string", "enum": ["add", "replace", "remove", "append"] },
                    "content": { "type": "string", "description": "Memory text to write (required for add/replace/append)." },
                    "section": { "type": "string", "description": "Optional Markdown heading in MEMORY.md." },
                    "dated": { "type": "boolean", "description": "Prefix new MEMORY.md entry with [YYYY-MM-DD] (default: true; false for pinned rules)." },
                    "match_text": { "type": "string", "description": "Line substring to match when op='replace' or op='remove' in MEMORY.md." },
                    "topic": { "type": "string", "description": "Single-segment safe topic slug when target='topic'." },
                    "reason": { "type": "string", "description": "Archival reason when op='remove'." }
                }
            }
        }),
        read_only_tool(json!({
            "name": "memory_search",
            "description": "Search scoped Bot Home memory (`MEMORY.md` and `memory/topics/*.md`) with prompt-injection data fencing.",
            "inputSchema": {
                "type": "object",
                "required": ["query"],
                "additionalProperties": false,
                "properties": {
                    "bot_id": { "type": "string" },
                    "query": { "type": "string", "minLength": 1 },
                    "topic": { "type": "string", "description": "Optional single-segment topic slug filter." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 },
                    "fenced": { "type": "boolean", "description": "Wrap matched excerpts in <untrusted_memory_data> fence (default: true)." }
                }
            }
        })),
    ]
}

fn read_only_tool(mut tool: Value) -> Value {
    if let Some(obj) = tool.as_object_mut() {
        obj.insert(
            "annotations".to_string(),
            json!({
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }),
        );
    }
    tool
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_schemas_define_all_14_tools_with_strict_object_inputs() {
        let schemas = bot_v2_tool_schemas();
        assert_eq!(schemas.len(), 14);

        let names: Vec<&str> = schemas
            .iter()
            .map(|schema| schema["name"].as_str().expect("tool name"))
            .collect();
        assert_eq!(names, BOT_V2_TOOL_NAMES);

        for schema in &schemas {
            let name = schema["name"].as_str().unwrap();
            assert!(is_bot_v2_tool(name));
            assert_eq!(schema["inputSchema"]["type"], "object", "{name}");
            assert_eq!(
                schema["inputSchema"]["additionalProperties"], false,
                "{name} must disallow additionalProperties"
            );
            let is_ro = BOT_V2_READ_ONLY_TOOLS.contains(&name);
            assert_eq!(
                schema["annotations"]["readOnlyHint"] == true,
                is_ro,
                "readOnlyHint mismatch for {name}"
            );
        }

        let connector_offer = schemas
            .iter()
            .find(|s| s["name"] == "connector_offer")
            .expect("connector_offer schema");
        assert_eq!(
            connector_offer["inputSchema"]["properties"]["connector_kind"]["enum"],
            json!(["mcp_server", "im_channel", "pulse_source"])
        );
        assert_eq!(
            connector_offer["inputSchema"]["properties"]["name"]["type"],
            json!("string")
        );
        assert_eq!(
            connector_offer["inputSchema"]["properties"]["endpoint_url"]["type"],
            json!("string")
        );
        assert_eq!(
            connector_offer["inputSchema"]["properties"]["suggested_config"]["type"],
            json!("object")
        );

        let worker_dispatch = schemas
            .iter()
            .find(|s| s["name"] == "worker_dispatch")
            .expect("worker_dispatch schema");
        assert_eq!(
            worker_dispatch["inputSchema"]["properties"]["completion_wake"]["enum"],
            json!(["always", "settled_only", "silent"])
        );

        let worker_batch_dispatch = schemas
            .iter()
            .find(|s| s["name"] == "worker_batch_dispatch")
            .expect("worker_batch_dispatch schema");
        assert_eq!(
            worker_batch_dispatch["inputSchema"]["properties"]["workers"]["items"]["properties"]
                ["completion_wake"]["enum"],
            json!(["always", "settled_only", "silent"])
        );

        for worker_tool in BOT_V2_WORKER_TOOL_NAMES {
            assert!(is_bot_v2_tool(worker_tool));
            assert!(is_bot_v2_worker_tool(worker_tool));
        }
        assert!(!is_bot_v2_worker_tool("memory_write"));
        assert!(!is_bot_v2_tool("unknown_tool"));
    }
}
