use super::*;

fn prompt(t: u64, text: &str) -> TranscriptEntry {
    TranscriptEntry {
        t,
        k: EntryKind::Prompt,
        steer: false,
        p: serde_json::json!([{ "type": "text", "text": text }]),
    }
}

fn chunk(t: u64, text: &str) -> TranscriptEntry {
    TranscriptEntry {
        t,
        k: EntryKind::Update,
        steer: false,
        p: serde_json::json!({
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": text }
        }),
    }
}

#[test]
fn projects_a_prompt_and_merged_assistant_text() {
    let entries = vec![
        prompt(1_000, "hi"),
        chunk(1_100, "Hello "),
        chunk(1_200, "there"),
    ];
    let turns = project_turns(&entries);
    assert_eq!(turns.len(), 2);
    assert!(matches!(turns[0].role, TurnRole::User));
    match &turns[1].blocks[0] {
        ContentBlock::Text { text } => assert_eq!(text, "Hello there"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn preserves_agent_message_id_from_agent_message_chunk() {
    let entries = vec![
        prompt(1_000, "hi"),
        TranscriptEntry {
            t: 1_100,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "agent_message_chunk",
                "messageId": "msg_claude_01",
                "content": { "type": "text", "text": "Hello" }
            }),
        },
        chunk(1_200, " world"),
    ];
    let turns = project_turns(&entries);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1].agent_message_id.as_deref(), Some("msg_claude_01"));
}

#[test]
fn an_open_transcript_leaves_the_assistant_unfinished() {
    let open = project_turns(&[prompt(1_000, "hi"), chunk(1_100, "Hello")]);
    assert!(open[1].completed_at.is_none());

    let continued = project_turns(&[
        prompt(1_000, "one"),
        chunk(1_100, "A"),
        prompt(1_200, "two"),
        chunk(1_300, "B"),
    ]);
    assert!(continued[1].completed_at.is_some());
    assert!(continued[3].completed_at.is_none());

    let closed = project_turns(&[
        prompt(1_000, "hi"),
        chunk(1_100, "Hello"),
        TranscriptEntry {
            t: 1_300,
            k: EntryKind::TurnEnd,
            steer: false,
            p: serde_json::json!({ "stopReason": "end_turn" }),
        },
    ]);
    assert!(closed[1].completed_at.is_some());
}

#[test]
fn stamps_usage_update_occupancy_on_the_last_assistant_turn() {
    let turns = project_turns(&[
        prompt(1_000, "hi"),
        chunk(1_100, "Hello"),
        TranscriptEntry {
            t: 1_150,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "usage_update",
                "used": 18658,
                "size": 200000
            }),
        },
        TranscriptEntry {
            t: 1_300,
            k: EntryKind::TurnEnd,
            steer: false,
            p: serde_json::json!({ "stopReason": "end_turn", "durationMs": 4000 }),
        },
    ]);
    let usage = turns[1].usage.as_ref().expect("occupancy on assistant");
    assert_eq!(usage.context_used, Some(18658));
    assert_eq!(usage.context_window_max, Some(200000));
    assert_eq!(usage.input_tokens, 0);
    assert_eq!(turns[1].duration_ms, Some(4000));
}

fn tool_entry(t: u64, id: &str, status: &str, update: bool) -> TranscriptEntry {
    TranscriptEntry {
        t,
        k: EntryKind::Update,
        steer: false,
        p: serde_json::json!({
            "sessionUpdate": if update { "tool_call_update" } else { "tool_call" },
            "toolCallId": id,
            "title": "Bash",
            "kind": "execute",
            "status": status
        }),
    }
}

#[test]
fn stamps_tool_call_wall_clock_and_leaves_an_open_call_open() {
    let start = 1_760_000_000_000;
    let turns = project_turns(&[
        prompt(start, "hi"),
        tool_entry(start + 1_000, "open", "pending", false),
        tool_entry(start + 2_000, "done", "pending", false),
        tool_entry(start + 5_400_000, "done", "completed", true),
    ]);
    let assistant = turns
        .iter()
        .find(|turn| matches!(turn.role, TurnRole::Assistant))
        .expect("assistant");
    match &assistant.blocks[0] {
        ContentBlock::ToolUse {
            started_at,
            ended_at,
            ..
        } => {
            assert_eq!(*started_at, Some(epoch_ms_to_utc(start + 1_000)));
            assert!(ended_at.is_none());
        }
        other => panic!("{other:?}"),
    }
    match &assistant.blocks[1] {
        ContentBlock::ToolUse {
            started_at,
            ended_at,
            ..
        } => {
            assert_eq!(*started_at, Some(epoch_ms_to_utc(start + 2_000)));
            assert_eq!(*ended_at, Some(epoch_ms_to_utc(start + 5_400_000)));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn coalesces_retried_prompt_when_first_attempt_produced_no_assistant_output() {
    let turns = project_turns(&[
        prompt(1_000, "hi"),
        TranscriptEntry {
            t: 1_050,
            k: EntryKind::TurnEnd,
            steer: false,
            p: serde_json::json!({ "stopReason": "error", "durationMs": 50 }),
        },
        prompt(1_100, "hi"),
        chunk(1_200, "Recovered reply"),
        TranscriptEntry {
            t: 1_300,
            k: EntryKind::TurnEnd,
            steer: false,
            p: serde_json::json!({ "stopReason": "end_turn", "durationMs": 200 }),
        },
    ]);
    assert_eq!(turns.len(), 2);
    assert!(matches!(turns[0].role, TurnRole::User));
    assert!(matches!(turns[1].role, TurnRole::Assistant));
    assert_eq!(turns[0].timestamp, epoch_ms_to_utc(1_100));
}

#[test]
fn steer_prompt_preserves_steer_marker_in_turn_id() {
    let turns = project_turns(&[
        prompt(1_000, "initial task"),
        chunk(1_100, "Working on step 1"),
        TranscriptEntry {
            t: 1_200,
            k: EntryKind::Prompt,
            steer: true,
            p: serde_json::json!([{ "type": "text", "text": "actually focus on step 2" }]),
        },
        chunk(1_300, "Switching to step 2"),
        TranscriptEntry {
            t: 1_400,
            k: EntryKind::TurnEnd,
            steer: false,
            p: serde_json::json!({ "stopReason": "end_turn", "durationMs": 400 }),
        },
    ]);
    assert_eq!(turns.len(), 4);
    assert_eq!(turns[0].id, "acp-0");
    assert_eq!(turns[1].id, "acp-1");
    assert_eq!(turns[2].id, "acp-2:steer:2");
    assert!(matches!(turns[2].role, TurnRole::User));
    assert_eq!(turns[3].id, "acp-3");
}

#[test]
fn turn_end_usage_preserves_tokens_and_context_window_occupancy() {
    let entries = vec![
        prompt(1_000, "hi"),
        chunk(1_100, "Hello"),
        TranscriptEntry {
            t: 1_300,
            k: EntryKind::TurnEnd,
            steer: false,
            p: serde_json::json!({
                "stopReason": "end_turn",
                "durationMs": 300,
                "usage": {
                    "inputTokens": 1200,
                    "outputTokens": 350,
                    "contextUsed": 1550,
                    "contextWindowMax": 200000
                }
            }),
        },
    ];
    let turns = project_turns(&entries);
    let usage = turns[1].usage.as_ref().expect("usage on assistant");
    assert_eq!(usage.input_tokens, 1200);
    assert_eq!(usage.output_tokens, 350);
    assert_eq!(usage.context_used, Some(1550));
    assert_eq!(usage.context_window_max, Some(200000));
    assert_eq!(latest_context_window(&entries), (Some(1550), Some(200000)));
}

#[test]
fn tool_call_and_update_preserve_kind_status_and_output() {
    let entries = vec![
        prompt(1_000, "run ls"),
        TranscriptEntry {
            t: 1_100,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "tc-1",
                "title": "Bash",
                "kind": "execute",
                "status": "in_progress",
                "rawInput": { "command": "ls -la" }
            }),
        },
        TranscriptEntry {
            t: 1_200,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tc-1",
                "status": "completed",
                "content": [{
                    "type": "content",
                    "content": { "type": "text", "text": "total 0" }
                }]
            }),
        },
    ];
    let turns = project_turns(&entries);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1].blocks.len(), 2);
    match &turns[1].blocks[0] {
        ContentBlock::ToolUse {
            tool_use_id,
            tool_name,
            status,
            kind,
            input_preview,
            ..
        } => {
            assert_eq!(tool_use_id.as_deref(), Some("tc-1"));
            assert_eq!(tool_name, "Bash");
            assert_eq!(status.as_deref(), Some("completed"));
            assert_eq!(kind.as_deref(), Some("execute"));
            assert!(
                input_preview
                    .as_deref()
                    .unwrap_or_default()
                    .contains("ls -la")
            );
        }
        other => panic!("expected ToolUse, got {other:?}"),
    }
    match &turns[1].blocks[1] {
        ContentBlock::ToolResult {
            tool_use_id,
            output_preview,
            is_error,
            ..
        } => {
            assert_eq!(tool_use_id.as_deref(), Some("tc-1"));
            assert_eq!(output_preview.as_deref(), Some("total 0"));
            assert!(!is_error);
        }
        other => panic!("expected ToolResult, got {other:?}"),
    }
}

#[test]
fn claude_air_updates_merge_claude_code_keys() {
    let entries = vec![
        prompt(1_000, "hi"),
        TranscriptEntry {
            t: 1_100,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "toolu_1",
                "title": "Bash",
                "kind": "execute",
                "status": "in_progress",
                "_meta": {"claudeCode": {"toolName": "Bash", "parentToolUseId": "toolu_task"}}
            }),
        },
        TranscriptEntry {
            t: 1_200,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "toolu_1",
                "_meta": {"jetbrains": {"air": {"commandTitle": "Build"}}}
            }),
        },
    ];
    let turns = project_turns_for(&entries, Some(AgentKind::ClaudeCode));
    match &turns[1].blocks[0] {
        ContentBlock::ToolUse { meta, .. } => {
            let meta = meta.as_ref().expect("merged meta");
            assert_eq!(meta["claudeCode"]["toolName"], "Bash");
            assert_eq!(meta["claudeCode"]["parentToolUseId"], "toolu_task");
            assert_eq!(meta["claudeCode"]["title"], "Build");
        }
        other => panic!("expected ToolUse, got {other:?}"),
    }
}

#[test]
fn codex_terminal_output_delta_appends_across_frames() {
    let entries = vec![
        prompt(1_000, "run"),
        TranscriptEntry {
            t: 1_100,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "exec_1",
                "title": "Bash",
                "kind": "execute",
                "status": "in_progress",
                "content": [{"type": "terminal", "terminalId": "exec_1"}],
                "_meta": {"terminal_info": {"terminal_id": "exec_1", "cwd": "/w"}}
            }),
        },
        TranscriptEntry {
            t: 1_200,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "exec_1",
                "_meta": {"terminal_output_delta": {"data": "hello ", "terminal_id": "exec_1"}}
            }),
        },
        TranscriptEntry {
            t: 1_300,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "exec_1",
                "status": "completed",
                "_meta": {
                    "terminal_output_delta": {"data": "world\n", "terminal_id": "exec_1"},
                    "terminal_exit": {"exit_code": 0, "signal": null, "terminal_id": "exec_1"}
                }
            }),
        },
    ];
    let turns = project_turns_for(&entries, Some(AgentKind::Codex));
    match &turns[1].blocks[1] {
        ContentBlock::ToolResult { output_preview, .. } => {
            assert_eq!(
                output_preview.as_deref(),
                Some("hello world\n[terminal exited: exit code: 0]")
            );
        }
        other => panic!("expected ToolResult, got {other:?}"),
    }
}

#[test]
fn claude_subagent_chunks_fold_into_parent_tool_use_without_leaking_to_main_turn() {
    let entries = vec![
        prompt(1_000, "delegate audit"),
        TranscriptEntry {
            t: 1_100,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "toolu_task",
                "title": "Audit codebase",
                "kind": "other",
                "status": "in_progress",
                "_meta": {
                    "jetbrains": {"air": {"subagent": true}}
                }
            }),
        },
        TranscriptEntry {
            t: 1_150,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "agent_thought_chunk",
                "content": {"type": "text", "text": "Subagent thinking..."},
                "_meta": {"claudeCode": {"parentToolUseId": "toolu_task"}}
            }),
        },
        TranscriptEntry {
            t: 1_200,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "agent_message_chunk",
                "messageId": "msg_subagent_internal",
                "content": {"type": "text", "text": "Subagent summary"},
                "_meta": {"claudeCode": {"parentToolUseId": "toolu_task"}}
            }),
        },
        TranscriptEntry {
            t: 1_300,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "agent_message_chunk",
                "messageId": "msg_parent_turn",
                "content": {"type": "text", "text": "Parent reply"}
            }),
        },
    ];
    let turns = project_turns_for(&entries, Some(AgentKind::ClaudeCode));
    assert_eq!(turns.len(), 2);
    assert_eq!(
        turns[1].agent_message_id.as_deref(),
        Some("msg_parent_turn")
    );
    assert_eq!(turns[1].blocks.len(), 2);
    match &turns[1].blocks[0] {
        ContentBlock::ToolUse { meta, .. } => {
            let meta = meta.as_ref().expect("meta on parent subagent card");
            assert_eq!(meta["claudeCode"]["subagent"], true);
            assert_eq!(meta["subagent"]["thinking"], "Subagent thinking...");
            assert_eq!(meta["subagent"]["text"], "Subagent summary");
        }
        other => panic!("expected parent ToolUse, got {other:?}"),
    }
    match &turns[1].blocks[1] {
        ContentBlock::Text { text } => assert_eq!(text, "Parent reply"),
        other => panic!("expected parent Text block, got {other:?}"),
    }
}

#[test]
fn acp_native_projects_denied_and_timed_out_statuses_as_terminal_errors() {
    let entries = vec![
        prompt(1_000, "run commands"),
        TranscriptEntry {
            t: 1_100,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-denied",
                "title": "Bash",
                "kind": "execute",
                "status": "in_progress"
            }),
        },
        TranscriptEntry {
            t: 1_150,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-denied",
                "status": "failed",
                "rawOutput": { "status": "declined", "reason": "User rejected" }
            }),
        },
        TranscriptEntry {
            t: 1_200,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "call-timed-out",
                "title": "Bash",
                "kind": "execute",
                "status": "in_progress"
            }),
        },
        TranscriptEntry {
            t: 1_250,
            k: EntryKind::Update,
            steer: false,
            p: serde_json::json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-timed-out",
                "status": "failed",
                "rawOutput": { "timedOut": true, "exitCode": 124 }
            }),
        },
    ];
    let turns = project_turns_for(&entries, None);
    assert_eq!(turns.len(), 2);
    let mut statuses = Vec::new();
    let mut errors = Vec::new();
    for block in &turns[1].blocks {
        match block {
            ContentBlock::ToolUse {
                tool_use_id: Some(id),
                status,
                ended_at,
                ..
            } => {
                assert!(ended_at.is_some(), "{id} should have ended_at");
                statuses.push((id.as_str(), status.as_deref()));
            }
            ContentBlock::ToolResult {
                tool_use_id: Some(id),
                is_error,
                ..
            } => errors.push((id.as_str(), *is_error)),
            _ => {}
        }
    }
    assert_eq!(
        statuses,
        vec![
            ("call-denied", Some("denied")),
            ("call-timed-out", Some("timed_out")),
        ]
    );
    assert_eq!(
        errors,
        vec![("call-denied", true), ("call-timed-out", true)]
    );
}
