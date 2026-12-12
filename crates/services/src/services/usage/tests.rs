use super::*;

fn protocol_tokens(total: i64) -> ProjectUsageSourcedTokens {
    ProjectUsageSourcedTokens {
        protocol: Some(ProjectUsageTokenCounts {
            input_tokens: Some(total / 2),
            output_tokens: Some(total / 2),
            cache_write_tokens: Some(0),
            cache_read_tokens: Some(0),
            total_tokens: Some(total),
        }),
        vendor_log: None,
        sources_disagree: false,
    }
}

#[allow(clippy::too_many_arguments)]
fn attributed_session(
    session_id: &str,
    workspace_id: &str,
    folder: &str,
    agent_id: &str,
    model: Option<&str>,
    tokens: ProjectUsageSourcedTokens,
    cost: Option<f64>,
    timestamp: i64,
) -> ProjectUsageSessionSummary {
    ProjectUsageSessionSummary {
        session_id: session_id.to_string(),
        workspace_id: workspace_id.to_string(),
        folder: Some(folder.to_string()),
        agent_id: Some(agent_id.to_string()),
        timestamp,
        model: model.map(str::to_string),
        tokens,
        context_used: None,
        context_window_max: None,
        cost,
        summary: None,
        external_session_id: Some(session_id.to_string()),
        turns: None,
    }
}

fn provider_ok(provider: &str) -> ProjectUsageProviderStatus {
    ProjectUsageProviderStatus {
        provider: provider.to_string(),
        success: true,
        error: None,
        sessions_scanned: 10,
    }
}

#[test]
fn build_empty_project_usage_statistics_keeps_tokens_missing() {
    let result = build_project_usage_statistics(
        "project".to_string(),
        "project-1".to_string(),
        "Demo".to_string(),
        Vec::new(),
        Vec::new(),
        0,
        0,
    );

    assert_eq!(result.project_id, "project-1");
    assert_eq!(result.total_sessions, 0);
    assert_eq!(result.estimated_cost, None);
    assert_eq!(result.total_tokens.protocol, None);
    assert!(result.sessions.is_empty());
}

#[test]
fn attribution_uses_workspace_id_not_folder_path() {
    let now = 1_725_000_000_000;
    let same_repo = "/repo";
    let sessions = vec![
        attributed_session(
            "root",
            "workspace-root",
            same_repo,
            "kimi",
            None,
            ProjectUsageSourcedTokens::default(),
            None,
            now,
        ),
        attributed_session(
            "worktree",
            "workspace-wt",
            same_repo,
            "claude_code",
            Some("claude-sonnet-4"),
            protocol_tokens(200),
            Some(0.2),
            now,
        ),
    ];

    let result = build_project_usage_statistics(
        "project".to_string(),
        "project-1".to_string(),
        "Demo".to_string(),
        sessions,
        vec![provider_ok("claude")],
        0,
        now,
    );

    assert_eq!(result.total_sessions, 2);
    assert_eq!(result.by_folder.len(), 2);
    assert!(
        result
            .by_folder
            .iter()
            .any(|folder| folder.workspace_id == "workspace-root" && folder.session_count == 1)
    );
    assert!(
        result
            .by_folder
            .iter()
            .any(|folder| folder.workspace_id == "workspace-wt" && folder.session_count == 1)
    );
    assert_eq!(result.by_agent.len(), 2);
}

#[test]
fn missing_protocol_tokens_stay_missing_and_are_not_zero() {
    let now = 1_725_000_000_000;
    let sessions = vec![attributed_session(
        "kimi-1",
        "ws-1",
        "/repo/.worktrees/a",
        "kimi",
        None,
        ProjectUsageSourcedTokens::default(),
        None,
        now,
    )];

    let result = build_project_usage_statistics(
        "project".to_string(),
        "project-1".to_string(),
        "Demo".to_string(),
        sessions,
        Vec::new(),
        0,
        now,
    );

    assert_eq!(result.total_tokens.protocol, None);
    assert_eq!(result.estimated_cost, None);
    assert_eq!(result.by_agent[0].tokens.protocol, None);
    assert!(!result.total_tokens.sources_disagree);
}

#[test]
fn context_used_is_not_summed_into_token_totals() {
    let now = 1_725_000_000_000;
    let mut tokens = protocol_tokens(40);
    let sessions = vec![ProjectUsageSessionSummary {
        context_used: Some(90_000),
        context_window_max: Some(200_000),
        ..attributed_session(
            "occ",
            "ws-1",
            "/repo",
            "grok",
            None,
            tokens.clone(),
            None,
            now,
        )
    }];
    tokens.protocol.as_mut().unwrap().total_tokens = Some(40);

    let result = build_project_usage_statistics(
        "project".to_string(),
        "project-1".to_string(),
        "Demo".to_string(),
        sessions,
        Vec::new(),
        0,
        now,
    );

    assert_eq!(
        result
            .total_tokens
            .protocol
            .as_ref()
            .and_then(|t| t.total_tokens),
        Some(40)
    );
    assert_ne!(
        result.sessions[0].context_used,
        result
            .total_tokens
            .protocol
            .as_ref()
            .and_then(|t| t.total_tokens)
    );
}

#[test]
fn vendor_alignment_is_by_external_session_id_and_never_sums() {
    let now = 1_725_000_000_000;
    let mut sessions = vec![attributed_session(
        "live-1",
        "ws-1",
        "/repo",
        "claude_code",
        Some("claude-sonnet-4"),
        protocol_tokens(100),
        Some(0.1),
        now,
    )];
    let vendor = vec![
        VendorLogUsage {
            external_session_id: "live-1".to_string(),
            timestamp: now,
            model: "claude-sonnet-4".to_string(),
            tokens: ProjectUsageTokenCounts {
                input_tokens: Some(80),
                output_tokens: Some(40),
                cache_write_tokens: Some(0),
                cache_read_tokens: Some(0),
                total_tokens: Some(120),
            },
            cost: Some(0.2),
            summary: None,
            provider: "claude".to_string(),
            turns: Some(1),
        },
        VendorLogUsage {
            external_session_id: "orphan".to_string(),
            timestamp: now,
            model: "claude-sonnet-4".to_string(),
            tokens: ProjectUsageTokenCounts {
                input_tokens: Some(10),
                output_tokens: Some(10),
                cache_write_tokens: Some(0),
                cache_read_tokens: Some(0),
                total_tokens: Some(20),
            },
            cost: Some(0.01),
            summary: None,
            provider: "claude".to_string(),
            turns: None,
        },
    ];

    let unattributed = align_vendor_usage(&mut sessions, &vendor);
    assert_eq!(unattributed, 1);
    assert_eq!(
        sessions[0]
            .tokens
            .vendor_log
            .as_ref()
            .and_then(|t| t.total_tokens),
        Some(120)
    );
    assert!(sessions[0].tokens.sources_disagree);
    assert_eq!(
        sessions[0]
            .tokens
            .protocol
            .as_ref()
            .and_then(|t| t.total_tokens),
        Some(100)
    );
}

#[test]
fn vendor_alignment_fills_missing_model_from_vendor_log() {
    let now = 1_725_000_000_000;
    let mut sessions = vec![attributed_session(
        "grok-1",
        "ws-1",
        "/repo",
        "grok",
        None,
        ProjectUsageSourcedTokens::default(),
        None,
        now,
    )];
    let vendor = vec![VendorLogUsage {
        external_session_id: "grok-1".to_string(),
        timestamp: now,
        model: "grok-4.6".to_string(),
        tokens: ProjectUsageTokenCounts {
            input_tokens: Some(29_214),
            output_tokens: Some(1_652),
            cache_write_tokens: Some(0),
            cache_read_tokens: Some(56_960),
            total_tokens: Some(87_826),
        },
        cost: None,
        summary: None,
        provider: "grok".to_string(),
        turns: Some(1),
    }];

    align_vendor_usage(&mut sessions, &vendor);
    assert_eq!(sessions[0].model.as_deref(), Some("grok-4.6"));
    assert_eq!(
        sessions[0]
            .tokens
            .vendor_log
            .as_ref()
            .and_then(|tokens| tokens.total_tokens),
        Some(87_826)
    );
}

#[test]
fn named_model_is_not_grouped_as_unprovided() {
    let now = 1_725_000_000_000;
    let grok_tokens = ProjectUsageSourcedTokens {
        protocol: Some(ProjectUsageTokenCounts {
            input_tokens: Some(29_214),
            output_tokens: Some(1_652),
            cache_write_tokens: Some(0),
            cache_read_tokens: Some(56_960),
            total_tokens: Some(87_826),
        }),
        vendor_log: None,
        sources_disagree: false,
    };
    let sessions = vec![
        attributed_session(
            "grok-1",
            "ws-1",
            "/repo",
            "grok",
            Some("grok-4.6"),
            grok_tokens,
            None,
            now,
        ),
        attributed_session(
            "unknown-1",
            "ws-1",
            "/repo",
            "cursor",
            None,
            ProjectUsageSourcedTokens::default(),
            None,
            now,
        ),
    ];

    let result = build_project_usage_statistics(
        "project".to_string(),
        "project-1".to_string(),
        "Demo".to_string(),
        sessions,
        Vec::new(),
        0,
        now,
    );

    let models: Vec<&str> = result
        .by_model
        .iter()
        .map(|row| row.model.as_str())
        .collect();
    assert!(models.contains(&"grok-4.6"));
    assert!(models.contains(&"unprovided"));
    let grok = result
        .by_model
        .iter()
        .find(|row| row.model == "grok-4.6")
        .expect("grok bucket");
    assert_eq!(
        grok.tokens
            .protocol
            .as_ref()
            .and_then(|tokens| tokens.total_tokens),
        Some(87_826)
    );
}

#[test]
fn short_model_aliases_are_replaced_or_left_unprovided() {
    let now = 1_725_000_000_000;
    let mut sessions = vec![
        attributed_session(
            "alias-1",
            "ws-1",
            "/repo",
            "claude_code",
            Some("opus"),
            protocol_tokens(100),
            None,
            now,
        ),
        attributed_session(
            "alias-2",
            "ws-1",
            "/repo",
            "claude_code",
            Some("fable"),
            protocol_tokens(40),
            None,
            now,
        ),
    ];
    let vendor = vec![VendorLogUsage {
        external_session_id: "alias-1".to_string(),
        timestamp: now,
        model: "claude-opus-4-6".to_string(),
        tokens: ProjectUsageTokenCounts {
            input_tokens: Some(80),
            output_tokens: Some(20),
            cache_write_tokens: Some(0),
            cache_read_tokens: Some(0),
            total_tokens: Some(100),
        },
        cost: None,
        summary: None,
        provider: "acp".to_string(),
        turns: Some(2),
    }];
    align_vendor_usage(&mut sessions, &vendor);
    assert_eq!(sessions[0].model.as_deref(), Some("claude-opus-4-6"));
    assert_eq!(sessions[0].turns, Some(2));

    let result = build_project_usage_statistics(
        "project".to_string(),
        "project-1".to_string(),
        "Demo".to_string(),
        sessions,
        Vec::new(),
        0,
        now,
    );
    let models: Vec<&str> = result
        .by_model
        .iter()
        .map(|row| row.model.as_str())
        .collect();
    assert!(models.contains(&"claude-opus-4-6"));
    assert!(models.contains(&"unprovided"));
    assert!(!models.contains(&"opus"));
    assert!(!models.contains(&"fable"));
}

#[test]
fn preferred_total_falls_back_to_vendor_log_when_protocol_is_missing() {
    let tokens = ProjectUsageSourcedTokens {
        protocol: None,
        vendor_log: Some(ProjectUsageTokenCounts {
            input_tokens: Some(80),
            output_tokens: Some(40),
            cache_write_tokens: Some(0),
            cache_read_tokens: Some(20),
            total_tokens: Some(140),
        }),
        sources_disagree: false,
    };

    assert_eq!(preferred_total(&tokens), Some(140));
}

#[test]
fn build_statistics_surfaces_vendor_tokens_when_protocol_is_missing() {
    let now = 1_725_000_000_000;
    let tokens = ProjectUsageSourcedTokens {
        protocol: None,
        vendor_log: Some(ProjectUsageTokenCounts {
            input_tokens: Some(80),
            output_tokens: Some(40),
            cache_write_tokens: Some(0),
            cache_read_tokens: Some(20),
            total_tokens: Some(140),
        }),
        sources_disagree: false,
    };
    let sessions = vec![attributed_session(
        "codex-1",
        "ws-1",
        "/repo",
        "codex",
        Some("gpt-5.1"),
        tokens,
        Some(0.2),
        now,
    )];

    let result = build_project_usage_statistics(
        "project".to_string(),
        "project-1".to_string(),
        "Demo".to_string(),
        sessions,
        Vec::new(),
        0,
        now,
    );

    assert_eq!(preferred_total(&result.total_tokens), Some(140));
    assert_eq!(result.total_tokens.protocol, None);
    assert_eq!(
        result
            .total_tokens
            .vendor_log
            .as_ref()
            .and_then(|tokens| tokens.total_tokens),
        Some(140)
    );
    assert_eq!(result.weekly_comparison.current_week.tokens, Some(140));
}

#[test]
fn codex_vendor_session_id_stays_session_meta_not_message_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let session_id = "01a0567c-b1b8-7e62-a50c-590751c6f760";
    let path = dir
        .path()
        .join(format!("rollout-2026-08-31T14-23-27-{session_id}.jsonl"));
    std::fs::write(
        &path,
        format!(
            "{}\n{}\n{}\n",
            serde_json::json!({
                "timestamp": "2026-08-31T14:23:27Z",
                "type": "session_meta",
                "payload": {
                    "session_id": session_id,
                    "id": session_id,
                }
            }),
            serde_json::json!({
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "id": "msg_01a0567d-423f-7ed2-ac30-73f7702b9ef3"
                }
            }),
            serde_json::json!({
                "type": "event_msg",
                "payload": {
                    "type": "token_count",
                    "info": {
                        "total_token_usage": {
                            "input_tokens": 80,
                            "cached_input_tokens": 20,
                            "output_tokens": 40
                        }
                    }
                }
            })
        ),
    )
    .expect("write fixture");

    let parsed = parse_codex_session(&path).expect("parse").expect("session");
    assert_eq!(parsed.external_session_id, session_id);
    // Codex `input_tokens` includes the cached prefix, so 80 splits into 60 + 20.
    assert_eq!(parsed.tokens.input_tokens, Some(60));
    assert_eq!(parsed.tokens.cache_read_tokens, Some(20));
    assert_eq!(parsed.tokens.output_tokens, Some(40));
    assert_eq!(parsed.tokens.total_tokens, Some(120));
}

#[test]
fn incremental_vendor_scan_skips_unchanged_files_and_reparses_on_size_change() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sessions_dir = dir.path().join("sessions");
    std::fs::create_dir_all(&sessions_dir).expect("sessions dir");
    let path = sessions_dir.join("rollout-session.jsonl");
    std::fs::write(
        &path,
        r#"{"timestamp":"2026-08-31T14:23:27Z","type":"session_meta","payload":{"session_id":"s-1"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":10,"cached_input_tokens":0,"output_tokens":5}}}}
"#,
    )
    .expect("write");

    let roots = VendorLogRoots {
        codex_sessions: Some(sessions_dir.clone()),
        ..VendorLogRoots::default()
    };
    let first = scan_changed_vendor_logs(&roots, &HashMap::new());
    assert_eq!(first.updates.len(), 1);
    assert_eq!(first.live_paths.len(), 1);
    assert_eq!(
        first.updates[0]
            .session
            .as_ref()
            .and_then(|session| session.tokens.total_tokens),
        Some(15)
    );

    let known = HashMap::from([(
        first.updates[0].path.clone(),
        (first.updates[0].mtime_ms, first.updates[0].size),
    )]);
    let skipped = scan_changed_vendor_logs(&roots, &known);
    assert!(skipped.updates.is_empty());
    assert_eq!(skipped.live_paths.len(), 1);

    std::fs::write(
        &path,
        r#"{"timestamp":"2026-08-31T14:23:27Z","type":"session_meta","payload":{"session_id":"s-1"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":80,"cached_input_tokens":0,"output_tokens":40}}}}
"#,
    )
    .expect("rewrite");
    let changed = scan_changed_vendor_logs(&roots, &known);
    assert_eq!(changed.updates.len(), 1);
    assert_eq!(
        changed.updates[0]
            .session
            .as_ref()
            .and_then(|session| session.tokens.total_tokens),
        Some(120)
    );
}

#[test]
fn gpt_5_4_uses_official_input_cached_output_rates() {
    let usage = ProjectUsageTokenCounts {
        input_tokens: Some(400_000),
        output_tokens: Some(300_000),
        cache_write_tokens: Some(100_000),
        cache_read_tokens: Some(200_000),
        total_tokens: Some(1_000_000),
    };

    let cost = calculate_usage_cost(&usage, openai_cost_rates("gpt-5.4")).expect("cost");

    assert!((cost - 5.55).abs() < 0.000_001);
}

#[test]
fn grok_vendor_session_sums_turn_completed_usage_and_reads_model() {
    let dir = tempfile::tempdir().expect("tempdir");
    let session_dir = dir
        .path()
        .join("sessions")
        .join("%2Fproj")
        .join("019f96d5-aaaa-bbbb-cccc-ddddeeee0001");
    std::fs::create_dir_all(&session_dir).expect("session dir");
    std::fs::write(
        session_dir.join("summary.json"),
        r#"{"current_model_id":"grok-4.6","generated_title":"Fix usage"}"#,
    )
    .expect("summary");
    std::fs::write(
        session_dir.join("updates.jsonl"),
        concat!(
            r#"{"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"hi"},"_meta":{"modelId":"grok-4.6"}}},"timestamp":1783584019}"#,
            "\n",
            r#"{"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"turn_completed","prompt_id":"e526ba42","stop_reason":"rate_limit","usage":{"inputTokens":86174,"outputTokens":1652,"totalTokens":87826,"cachedReadTokens":56960}}},"timestamp":1783584025}"#,
            "\n",
            r#"{"method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"turn_completed","prompt_id":"56468252","stop_reason":"end_turn","usage":{"inputTokens":198457,"outputTokens":6224,"totalTokens":204681,"cachedReadTokens":167680}}},"timestamp":1783584036}"#,
            "\n"
        ),
    )
    .expect("updates");

    let parsed = parse_grok_session(&session_dir.join("updates.jsonl"))
        .expect("parse")
        .expect("session");
    assert_eq!(
        parsed.external_session_id,
        "019f96d5-aaaa-bbbb-cccc-ddddeeee0001"
    );
    assert_eq!(parsed.model, "grok-4.6");
    assert_eq!(parsed.tokens.input_tokens, Some(59_991));
    assert_eq!(parsed.tokens.output_tokens, Some(7_876));
    assert_eq!(parsed.tokens.cache_read_tokens, Some(224_640));
    assert_eq!(parsed.tokens.total_tokens, Some(292_507));
    assert_eq!(parsed.provider, "grok");
}

#[test]
fn grok_subagent_transcripts_are_not_vendor_sessions() {
    let dir = tempfile::tempdir().expect("tempdir");
    let session_dir = dir.path().join("child");
    std::fs::create_dir_all(&session_dir).expect("dir");
    std::fs::write(
        session_dir.join("summary.json"),
        r#"{"session_kind":"subagent","current_model_id":"grok-4.6"}"#,
    )
    .expect("summary");
    std::fs::write(
        session_dir.join("updates.jsonl"),
        r#"{"method":"session/update","params":{"update":{"sessionUpdate":"turn_completed","usage":{"inputTokens":10,"outputTokens":1}}},"timestamp":1783584019}"#,
    )
    .expect("updates");

    let parsed = parse_grok_session(&session_dir.join("updates.jsonl")).expect("parse");
    assert!(parsed.is_none());
}
