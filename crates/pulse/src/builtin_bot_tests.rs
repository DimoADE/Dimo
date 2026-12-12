use chrono::TimeZone;

use super::*;
use crate::validation::validate_rule_spec;

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&path).expect("create scratch dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn memory_tidy_up_template_defaults_and_rule_spec_validate_cleanly() {
    let cfg = MemoryTidyUpAutomationConfig::default_for_bot("bot-alpha");
    assert!(cfg.enabled);
    assert_eq!(cfg.schedule, "0 3 * * *");
    assert!(cfg.catch_up_once);
    assert_eq!(cfg.rule_id(), "builtin:memory-tidy-up:bot-alpha");

    let descriptor = MemoryTidyUpAutomationConfig::file_descriptor();
    assert_eq!(descriptor.automation_id, BUILTIN_MEMORY_TIDY_UP_ID);
    assert_eq!(descriptor.relative_path, "automations/memory-tidy-up.json");
    assert!(descriptor.default_enabled);
    assert!(!descriptor.read_only);
    assert_eq!(
        descriptor.resolve_path(Path::new("/bots/alpha")),
        PathBuf::from("/bots/alpha/automations/memory-tidy-up.json")
    );

    let spec = cfg.to_pulse_rule_spec();
    assert!(
        validate_rule_spec(&spec).is_empty(),
        "memory tidy-up PulseRuleSpec must pass validation"
    );
    let binding = classify_builtin_bot_rule(&cfg.rule_id(), Some(&spec))
        .expect("rule classifies as MemoryTidyUp");
    assert_eq!(
        binding,
        BuiltinBotRuleBinding::MemoryTidyUp {
            bot_id: "bot-alpha".to_string(),
            model_override: None,
            dry_run: false,
        }
    );

    let mut record = cfg.to_automation_record();
    record.schedule = Some("30 4 * * *".to_string());
    record.model_id = Some("claude-sonnet-4-5".to_string());
    record.enabled = false;
    let roundtrip = MemoryTidyUpAutomationConfig::from_automation_record(&record);
    assert!(!roundtrip.enabled);
    assert_eq!(roundtrip.schedule, "30 4 * * *");
    assert_eq!(roundtrip.model_id.as_deref(), Some("claude-sonnet-4-5"));
}

#[test]
fn look_around_template_defaults_disabled_and_enforces_read_only() {
    let cfg = LookAroundAutomationConfig::default_for_bot("bot-beta");
    assert!(!cfg.enabled);
    assert!(cfg.read_only);
    assert_eq!(cfg.max_consecutive_failures, 3);
    assert_eq!(cfg.rule_id(), "builtin:look-around:bot-beta");

    let descriptor = LookAroundAutomationConfig::file_descriptor();
    assert_eq!(descriptor.relative_path, "automations/look-around.json");
    assert!(!descriptor.default_enabled);
    assert!(descriptor.read_only);

    let spec = cfg
        .to_pulse_rule_spec()
        .expect("read-only look-around builds valid spec");
    assert_eq!(spec.eval_mode, PulseEvalMode::Off);
    assert!(validate_rule_spec(&spec).is_empty());

    let mut mutating = cfg.clone();
    mutating.read_only = false;
    let err = mutating
        .execution_context()
        .expect_err("non-read-only look-around must be rejected");
    assert!(matches!(err, BuiltinBotError::ReadOnlyViolation { .. }));
    assert!(mutating.to_pulse_rule_spec().is_err());
}

#[test]
fn suggestion_fingerprint_normalizes_and_dedup_window_expires() {
    let now = Utc.with_ymd_and_hms(2026, 11, 30, 10, 0, 0).unwrap();
    let a = SuggestionCandidate {
        title: "  Update stale PR #42! ".to_string(),
        summary: "CI has been red for 2 days.".to_string(),
        source_ref: Some("github:org/repo#42".to_string()),
        category: Some("PR".to_string()),
    };
    let b = SuggestionCandidate {
        title: "update stale pr 42".to_string(),
        summary: "Different summary text still matches same source_ref".to_string(),
        source_ref: Some("GITHUB:org/repo#42".to_string()),
        category: Some("pr".to_string()),
    };
    let c = SuggestionCandidate {
        title: "Update stale PR #43".to_string(),
        summary: "Different PR".to_string(),
        source_ref: Some("github:org/repo#43".to_string()),
        category: Some("pr".to_string()),
    };

    let fp_a = SuggestionFingerprint::compute("bot-1", &a);
    let fp_b = SuggestionFingerprint::compute("bot-1", &b);
    let fp_c = SuggestionFingerprint::compute("bot-1", &c);
    assert_eq!(fp_a, fp_b);
    assert_ne!(fp_a, fp_c);

    let mut state = LookAroundRuntimeState::new("bot-1");
    let accepted = state.filter_and_record_suggestions(vec![a.clone(), b.clone(), c], 3600, now);
    assert_eq!(accepted.len(), 2);
    assert!(state.is_duplicate_suggestion(&fp_a, now + Duration::seconds(1800)));

    // Still deduplicated within 1h window
    let second =
        state.filter_and_record_suggestions(vec![a.clone()], 3600, now + Duration::seconds(1800));
    assert!(second.is_empty());

    // Allowed again once dedup window expires
    let after_expiry =
        state.filter_and_record_suggestions(vec![a], 3600, now + Duration::seconds(3601));
    assert_eq!(after_expiry.len(), 1);
}

#[test]
fn look_around_failure_tracker_auto_pauses_at_three_consecutive_failures_and_persists() {
    let tmp = ScratchDir::new("dimo-look-around-state");
    let now = Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap();
    let mut state = LookAroundRuntimeState::new("bot-gamma");

    let f1 = state.record_failure("timeout 1", LOOK_AROUND_AUTO_PAUSE_THRESHOLD, now);
    assert_eq!(
        f1,
        LookAroundFailureOutcome::Recorded {
            consecutive_failures: 1,
            remaining_before_pause: 2,
        }
    );
    assert!(!state.auto_paused);

    let f2 = state.record_failure(
        "timeout 2",
        LOOK_AROUND_AUTO_PAUSE_THRESHOLD,
        now + Duration::minutes(1),
    );
    assert_eq!(
        f2,
        LookAroundFailureOutcome::Recorded {
            consecutive_failures: 2,
            remaining_before_pause: 1,
        }
    );
    assert!(!state.auto_paused);

    let f3 = state.record_failure(
        "upstream 503",
        LOOK_AROUND_AUTO_PAUSE_THRESHOLD,
        now + Duration::minutes(2),
    );
    match f3 {
        LookAroundFailureOutcome::AutoPausedNeedsYou {
            consecutive_failures,
            threshold,
            reason,
            alert_payload,
        } => {
            assert_eq!(consecutive_failures, 3);
            assert_eq!(threshold, 3);
            assert!(reason.contains("auto-paused after 3 consecutive failures"));
            assert_eq!(alert_payload["kind"], "look_around_auto_paused");
            assert_eq!(alert_payload["botId"], "bot-gamma");
        }
        other => panic!("expected AutoPausedNeedsYou, got {other:?}"),
    }
    assert!(state.auto_paused);

    state.save_to_bot_home(tmp.path()).unwrap();
    let reloaded = LookAroundRuntimeState::load_from_bot_home(tmp.path(), "bot-gamma").unwrap();
    assert_eq!(reloaded.consecutive_failures, 3);
    assert!(reloaded.auto_paused);

    let mut recovered = reloaded;
    recovered.record_success(now + Duration::minutes(10));
    assert_eq!(recovered.consecutive_failures, 0);
    assert!(!recovered.auto_paused);
    assert!(recovered.last_error.is_none());
}

#[test]
fn usage_limit_resume_plan_builds_valid_once_rule_and_classifies() {
    let reset_at = Utc.with_ymd_and_hms(2026, 11, 30, 15, 30, 0).unwrap();
    let plan = UsageLimitResumePlan::new(
        "bot-ops",
        "item-100",
        "wrk-42",
        Some("conv-99".to_string()),
        reset_at,
        Some("429 quota reset".to_string()),
    );
    assert_eq!(plan.rule_id, "builtin:usage-limit-resume:wrk-42");
    assert!(!plan.is_due(reset_at - Duration::seconds(1)));
    assert!(plan.is_due(reset_at));

    let spec = plan.to_pulse_rule_spec();
    assert!(validate_rule_spec(&spec).is_empty());
    assert!(matches!(
        spec.temporal,
        Some(PulseTemporalSpec::Once { .. })
    ));

    let binding = classify_builtin_bot_rule(&plan.rule_id, Some(&spec))
        .expect("classifies as UsageLimitResume");
    assert_eq!(
        binding,
        BuiltinBotRuleBinding::UsageLimitResume {
            bot_id: "bot-ops".to_string(),
            worker_run_id: "wrk-42".to_string(),
        }
    );
}

#[test]
fn coalesced_catchup_planner_merges_missed_triggers_and_enforces_grace_windows() {
    let now = Utc.with_ymd_and_hms(2026, 11, 30, 9, 0, 0).unwrap();
    let planner = CoalescedCatchupPlanner::default();

    let candidates = vec![
        // Rule A: 3 missed slots within 15m grace window -> coalesced to 1 execution
        CatchupCandidate {
            rule_id: "interval-fast".to_string(),
            automation_kind: None,
            scheduled_fire_at: now - Duration::minutes(12),
            catch_up_once: true,
            always_catch_up: false,
            grace_window_secs: None,
            is_busy: false,
        },
        CatchupCandidate {
            rule_id: "interval-fast".to_string(),
            automation_kind: None,
            scheduled_fire_at: now - Duration::minutes(8),
            catch_up_once: true,
            always_catch_up: false,
            grace_window_secs: None,
            is_busy: false,
        },
        CatchupCandidate {
            rule_id: "interval-fast".to_string(),
            automation_kind: None,
            scheduled_fire_at: now - Duration::minutes(4),
            catch_up_once: true,
            always_catch_up: false,
            grace_window_secs: None,
            is_busy: false,
        },
        // Rule B: memory tidy-up missed 6 hours ago -> within 24h daily grace window -> executes once
        CatchupCandidate {
            rule_id: "builtin:memory-tidy-up:bot-1".to_string(),
            automation_kind: Some(BuiltinBotAutomationKind::MemoryTidyUp),
            scheduled_fire_at: now - Duration::hours(6),
            catch_up_once: true,
            always_catch_up: false,
            grace_window_secs: None,
            is_busy: false,
        },
        // Rule C: fast rule missed 40 minutes ago -> outside 15m grace window -> skipped too old
        CatchupCandidate {
            rule_id: "stale-fast".to_string(),
            automation_kind: None,
            scheduled_fire_at: now - Duration::minutes(40),
            catch_up_once: true,
            always_catch_up: false,
            grace_window_secs: None,
            is_busy: false,
        },
        // Rule D: catch_up_once disabled -> skipped
        CatchupCandidate {
            rule_id: "no-catchup".to_string(),
            automation_kind: None,
            scheduled_fire_at: now - Duration::minutes(2),
            catch_up_once: false,
            always_catch_up: false,
            grace_window_secs: None,
            is_busy: false,
        },
        // Rule E: usage limit resume expired 5 hours ago -> always_catch_up bypasses 15m window
        CatchupCandidate {
            rule_id: "builtin:usage-limit-resume:wrk-1".to_string(),
            automation_kind: Some(BuiltinBotAutomationKind::UsageLimitResume),
            scheduled_fire_at: now - Duration::hours(5),
            catch_up_once: true,
            always_catch_up: true,
            grace_window_secs: None,
            is_busy: false,
        },
        // Rule F: busy rule -> skipped busy
        CatchupCandidate {
            rule_id: "busy-rule".to_string(),
            automation_kind: None,
            scheduled_fire_at: now - Duration::minutes(1),
            catch_up_once: true,
            always_catch_up: false,
            grace_window_secs: None,
            is_busy: true,
        },
    ];

    let plan = planner.plan(&candidates, Some(3600), now);
    assert_eq!(plan.sleep_duration_secs, Some(3600));
    assert_eq!(plan.coalesced_missed_slots, 2);
    assert_eq!(plan.to_execute.len(), 3);

    let fast_exec = plan
        .to_execute
        .iter()
        .find(|e| e.rule_id == "interval-fast")
        .expect("interval-fast executes once");
    assert_eq!(fast_exec.coalesced_count, 3);
    assert_eq!(fast_exec.missed_by_secs, 4 * 60);

    assert!(
        plan.to_execute
            .iter()
            .any(|e| e.rule_id == "builtin:memory-tidy-up:bot-1")
    );
    assert!(
        plan.to_execute
            .iter()
            .any(|e| e.rule_id == "builtin:usage-limit-resume:wrk-1")
    );

    assert!(plan.skipped.iter().any(|d| matches!(
        d,
        CatchupDisposition::SkippedTooOld { rule_id, .. } if rule_id == "stale-fast"
    )));
    assert!(plan.skipped.iter().any(|d| matches!(
        d,
        CatchupDisposition::SkippedCatchUpDisabled { rule_id, .. } if rule_id == "no-catchup"
    )));
    assert!(plan.skipped.iter().any(|d| matches!(
        d,
        CatchupDisposition::SkippedBusy { rule_id } if rule_id == "busy-rule"
    )));
}
