use serde_json::json;

use super::{classify_standard_tool_call, classify_subagent_tool_call};

#[test]
fn classifies_claude_agent_codex_collab_antigravity_and_kiro_as_subagent() {
    let claude = classify_standard_tool_call(
        "Agent",
        &json!({
            "description": "Inspect auth flow",
            "prompt": "Read auth.rs and summarize"
        }),
    );
    assert_eq!(claude.semantic_kind, "subagent");
    assert_eq!(claude.title, "Inspect auth flow");
    assert_eq!(
        claude
            .meta
            .as_ref()
            .and_then(|m| m["subagent"]["rawToolName"].as_str()),
        Some("Agent")
    );

    let codex_spawn = classify_standard_tool_call(
        "spawnAgent",
        &json!({
            "type": "collabAgentToolCall",
            "tool": "spawnAgent",
            "agentRole": "reviewer",
            "prompt": "Audit SQLite lock ordering"
        }),
    );
    assert_eq!(codex_spawn.semantic_kind, "subagent");
    assert_eq!(
        codex_spawn
            .meta
            .as_ref()
            .and_then(|m| m["subagent"]["subagentType"].as_str()),
        Some("reviewer")
    );

    let antigravity = classify_standard_tool_call(
        "invoke_subagent",
        &json!({
            "TypeName": "research",
            "Role": "Codebase Researcher",
            "Prompt": "Find all subagent renderers"
        }),
    );
    assert_eq!(antigravity.semantic_kind, "subagent");
    assert_eq!(antigravity.title, "Codebase Researcher");
    assert_eq!(
        antigravity
            .meta
            .as_ref()
            .and_then(|m| m["subagent"]["subagentType"].as_str()),
        Some("research")
    );
    assert_eq!(
        antigravity
            .meta
            .as_ref()
            .and_then(|m| m["subagent"]["role"].as_str()),
        Some("Codebase Researcher")
    );

    let antigravity_rewritten_title = classify_subagent_tool_call(
        "Explore repository",
        &json!({
            "TypeName": "research",
            "Role": "Codebase Researcher",
            "Prompt": "Find all subagent renderers"
        }),
        None,
    )
    .expect("Antigravity payload should still classify when ACP rewrites title");
    assert_eq!(antigravity_rewritten_title.semantic_kind, "subagent");

    let kiro = classify_standard_tool_call(
        "use_subagent",
        &json!({ "description": "Inspect build config" }),
    );
    assert_eq!(kiro.semantic_kind, "subagent");
}

#[test]
fn excludes_lifecycle_host_delegation_plain_task_and_nested_child_tools() {
    let codex_wait = classify_standard_tool_call(
        "collabAgentToolCall",
        &json!({
            "type": "collabAgentToolCall",
            "tool": "wait",
            "receiverThreadIds": ["t1"]
        }),
    );
    assert_eq!(codex_wait.semantic_kind, "other");

    let plain_task =
        classify_standard_tool_call("Task", &json!({ "title": "Write the weekly report" }));
    assert_eq!(plain_task.semantic_kind, "other");

    let host_delegation = classify_standard_tool_call(
        "delegate_to_agent",
        &json!({ "agent_type": "codex", "task": "Run tests" }),
    );
    assert_eq!(host_delegation.semantic_kind, "other");

    let nested_meta = json!({
        "claudeCode": { "parentToolUseId": "parent-call-1" }
    })
    .as_object()
    .cloned()
    .unwrap();
    assert!(
        classify_subagent_tool_call(
            "Agent",
            &json!({ "description": "Nested", "prompt": "hi" }),
            Some(&nested_meta)
        )
        .is_none()
    );
}
