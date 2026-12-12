use std::str::FromStr;

use api_types::bot_v2::BotStatus;
use chrono::TimeZone;
use db::models::bot_v2::{BotDb, NewBotRow, ensure_bot_v2_schema};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tempfile::TempDir;

use super::*;
use crate::memory::salvage::TurnRole;

struct StaticProposalModel {
    proposal: TidyProposal,
}

#[async_trait]
impl ToolFreeMemoryTidyModel for StaticProposalModel {
    async fn propose_tidy(&self, _input: TidyPromptInput) -> BotResult<TidyProposal> {
        Ok(self.proposal.clone())
    }
}

struct MutatingDiskModel {
    memory_path: PathBuf,
    proposal: TidyProposal,
}

#[async_trait]
impl ToolFreeMemoryTidyModel for MutatingDiskModel {
    async fn propose_tidy(&self, _input: TidyPromptInput) -> BotResult<TidyProposal> {
        // Simulate concurrent external edit to MEMORY.md while model is running.
        fs::write(
            &self.memory_path,
            "# Memory\n- Always verify PRs\n- [2026-11-30] External concurrent edit\n",
        )?;
        Ok(self.proposal.clone())
    }
}

async fn setup_test_bot() -> (SqlitePool, TempDir, String) {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .unwrap()
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    ensure_bot_v2_schema(&pool).await.unwrap();

    let tmp = TempDir::new().unwrap();
    let bot_id = "bot-tidy-1".to_string();
    BotDb::insert(
        &pool,
        NewBotRow {
            id: bot_id.clone(),
            slug: "tidy-bot".into(),
            name: "Tidy Bot".into(),
            home_path: tmp.path().to_string_lossy().into_owned(),
            default_agent_id: None,
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status: BotStatus::Active,
        },
    )
    .await
    .unwrap();
    (pool, tmp, bot_id)
}

#[test]
fn guard_rejects_missing_undated_pinned_rule() {
    let pre = "# Memory\n- Always run tests\n- [2026-11-01] Fact A\n- [2026-11-02] Fact B\n- [2026-11-03] Fact C\n";
    let proposed =
        "# Memory\n- [2026-11-01] Fact A\n- [2026-11-02] Fact B\n- [2026-11-03] Fact C\n";
    let pre_hash = sha256_hex(pre.as_bytes());
    let now = Utc::now();
    let guard = ReaddGuard::default();
    let proposal = TidyProposal {
        proposed_memory_markdown: proposed.into(),
        ..Default::default()
    };

    let err = validate_tidy_proposal(&TidyGuardInput {
        pre_hash: &pre_hash,
        current_disk_memory: pre,
        pre_memory_markdown: pre,
        proposal: &proposal,
        readd_guard: &guard,
        salvaged_decisions_count: 0,
        now,
    })
    .expect_err("must reject deleted undated pinned rule");

    assert!(matches!(
        err,
        BotError::GuardRejected { ref guard, .. } if guard == "undated_rule_protection"
    ));
}

#[test]
fn guard_rejects_loss_ratio_over_25_percent() {
    let pre = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-03] Fact 3
";
    // Removing 2 of 4 entries = 50% > 25%.
    let proposed = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
";
    let pre_hash = sha256_hex(pre.as_bytes());
    let now = Utc::now();
    let guard = ReaddGuard::default();
    let proposal = TidyProposal {
        proposed_memory_markdown: proposed.into(),
        ..Default::default()
    };

    let err = validate_tidy_proposal(&TidyGuardInput {
        pre_hash: &pre_hash,
        current_disk_memory: pre,
        pre_memory_markdown: pre,
        proposal: &proposal,
        readd_guard: &guard,
        salvaged_decisions_count: 0,
        now,
    })
    .expect_err("must reject loss_ratio > 0.25");

    assert!(matches!(
        err,
        BotError::GuardRejected { ref guard, .. } if guard == "loss_cap"
    ));
}

#[test]
fn guard_filters_readd_blocked_additions_while_accepting_valid_changes() {
    let now = Utc.with_ymd_and_hms(2026, 11, 30, 3, 0, 0).unwrap();
    let pre = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-03] Fact 3
";
    let mut readd_guard = ReaddGuard::default();
    readd_guard.record_removed("Blocked old fact", "removed by owner", now);

    // Removes 1 of 4 entries (loss_ratio = 0.25 <= 0.25), tries to re-add blocked fact, adds fresh fact.
    let proposed = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-30] Blocked old fact
- [2026-11-30] Brand new fact
";
    let pre_hash = sha256_hex(pre.as_bytes());
    let proposal = TidyProposal {
        proposed_memory_markdown: proposed.into(),
        ..Default::default()
    };

    let commit = validate_tidy_proposal(&TidyGuardInput {
        pre_hash: &pre_hash,
        current_disk_memory: pre,
        pre_memory_markdown: pre,
        proposal: &proposal,
        readd_guard: &readd_guard,
        salvaged_decisions_count: 1,
        now,
    })
    .expect("guard should pass with blocked addition filtered");

    assert!((commit.loss_ratio - 0.25).abs() < f64::EPSILON);
    assert_eq!(commit.diff_summary.blocked_by_readd_guard_count, 1);
    assert_eq!(commit.diff_summary.added_count, 1);
    assert_eq!(commit.diff_summary.archived_count, 1);
    assert!(!commit.final_memory_markdown.contains("Blocked old fact"));
    assert!(commit.final_memory_markdown.contains("Brand new fact"));
}

#[tokio::test]
async fn runner_rejects_stale_hash_drift_and_records_rejected_run() {
    let (pool, tmp, bot_id) = setup_test_bot().await;
    let store = BotMemoryStore::new(tmp.path());
    store
        .write_memory("# Memory\n- Always verify PRs\n- [2026-11-01] Fact 1\n")
        .unwrap();

    let model = Arc::new(MutatingDiskModel {
        memory_path: store.memory_path(),
        proposal: TidyProposal {
            proposed_memory_markdown: "# Memory\n- Always verify PRs\n- [2026-11-01] Fact 1\n"
                .into(),
            ..Default::default()
        },
    });
    let runner = MemoryTidyUpRunner::new(pool.clone(), model);
    let req = MemoryTidyTriggerRequest {
        bot_id: bot_id.clone(),
        dry_run: false,
        model_override: None,
    };

    let err = runner
        .run(&bot_id, tmp.path(), &req, &[], Utc::now())
        .await
        .expect_err("stale hash drift must be rejected");
    assert!(matches!(
        err,
        BotError::GuardRejected { ref guard, .. } if guard == "stale_hash"
    ));

    let history = MemoryTidyRunDb::list_by_bot(&pool, &bot_id, 10)
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, MemoryTidyRunStatus::Rejected);
}

#[tokio::test]
async fn runner_commits_writes_undo_snapshot_and_undoes_cleanly() {
    let (pool, tmp, bot_id) = setup_test_bot().await;
    let store = BotMemoryStore::new(tmp.path());
    let initial_memory = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-03] Stale fact to archive
";
    store.write_memory(initial_memory).unwrap();

    let updated_memory = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-30] Always use cargo clippy
";
    let model = Arc::new(StaticProposalModel {
        proposal: TidyProposal {
            proposed_memory_markdown: updated_memory.into(),
            topic_updates: vec![TopicWriteProposal {
                slug: "ci".into(),
                content: "# CI\n- Run clippy with -D warnings\n".into(),
            }],
            archived_entries: vec![ArchivedMemoryProposal {
                text: "Stale fact to archive".into(),
                reason: "superseded".into(),
            }],
            notes: vec!["archived 1 stale fact".into()],
        },
    });

    let runner = MemoryTidyUpRunner::new(pool.clone(), model);
    let now = Utc.with_ymd_and_hms(2026, 11, 30, 3, 0, 0).unwrap();
    let turns = vec![ConversationTurnSnippet {
        role: TurnRole::User,
        content: "Always use cargo clippy before committing.".into(),
        timestamp: Some("2026-11-29T20:00:00Z".into()),
    }];
    let req = MemoryTidyTriggerRequest {
        bot_id: bot_id.clone(),
        dry_run: false,
        model_override: None,
    };

    let run = runner
        .run(&bot_id, tmp.path(), &req, &turns, now)
        .await
        .expect("commit tidy run");
    assert_eq!(run.status, MemoryTidyRunStatus::Committed);
    assert_eq!(store.read_memory().unwrap(), updated_memory);
    assert!(store.read_topic("ci").unwrap().is_some());
    assert!(
        store
            .read_archive()
            .unwrap()
            .contains("Stale fact to archive")
    );
    assert!(
        ReaddGuard::load_from_home(tmp.path(), now)
            .unwrap()
            .is_blocked("Stale fact to archive", now)
    );

    // Undo round-trip must restore exact MEMORY.md, archive, topics, and readd-guard.
    let undone = runner
        .undo_run(&bot_id, tmp.path(), &run.id)
        .await
        .expect("undo tidy run");
    assert_eq!(undone.status, MemoryTidyRunStatus::Undone);
    assert_eq!(store.read_memory().unwrap(), initial_memory);
    assert!(store.read_topic("ci").unwrap().is_none());
    assert!(!store.archive_path().exists());
    assert!(
        !ReaddGuard::load_from_home(tmp.path(), now)
            .unwrap()
            .is_blocked("Stale fact to archive", now)
    );
}

#[test]
fn prunes_undo_snapshots_to_retention_cap() {
    let tmp = TempDir::new().unwrap();
    let base = Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap();
    for i in 0..35usize {
        let ts = base + chrono::Duration::minutes(i as i64);
        let snap = MemoryTidyUndoSnapshot {
            run_id: format!("tidy-{i:03}"),
            bot_id: "bot-1".into(),
            created_at: ts.to_rfc3339_opts(SecondsFormat::Millis, true),
            pre_hash: "abc".into(),
            memory_markdown: String::new(),
            archive_markdown: None,
            topic_snapshots: Vec::new(),
            readd_guard_entries: Vec::new(),
        };
        persist_undo_snapshot(tmp.path(), &snap).unwrap();
    }
    let pruned = prune_undo_snapshots(tmp.path(), UNDO_SNAPSHOT_RETENTION).unwrap();
    assert_eq!(pruned, 5);
    let remaining: Vec<_> = fs::read_dir(tmp.path().join(MEMORY_UNDO_DIR))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert_eq!(remaining.len(), UNDO_SNAPSHOT_RETENTION);
}

#[test]
fn tool_free_tidy_model_trait_is_object_safe() {
    fn assert_send_sync<T: ?Sized + Send + Sync>() {}
    assert_send_sync::<dyn ToolFreeMemoryTidyModel>();
}

#[test]
fn guard_rejects_downgrading_undated_rule_to_dated_fact() {
    let pre = "# Memory\n- Always run tests\n- [2026-11-01] Fact 1\n- [2026-11-02] Fact 2\n- [2026-11-03] Fact 3\n";
    let proposed = "# Memory\n- [2026-11-30] Always run tests\n- [2026-11-01] Fact 1\n- [2026-11-02] Fact 2\n- [2026-11-03] Fact 3\n";
    let pre_hash = sha256_hex(pre.as_bytes());
    let proposal = TidyProposal {
        proposed_memory_markdown: proposed.into(),
        ..Default::default()
    };

    let err = validate_tidy_proposal(&TidyGuardInput {
        pre_hash: &pre_hash,
        current_disk_memory: pre,
        pre_memory_markdown: pre,
        proposal: &proposal,
        readd_guard: &ReaddGuard::default(),
        salvaged_decisions_count: 0,
        now: Utc::now(),
    })
    .expect_err("downgrading undated rule into dated fact must be rejected");

    assert!(matches!(
        err,
        BotError::GuardRejected { ref guard, .. } if guard == "undated_rule_protection"
    ));
}

#[tokio::test]
async fn dry_run_leaves_disk_and_sqlite_untouched_and_double_undo_is_rejected() {
    let (pool, tmp, bot_id) = setup_test_bot().await;
    let store = BotMemoryStore::new(tmp.path());
    let initial = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-03] Old fact
";
    store.write_memory(initial).unwrap();

    let proposed = "\
# Memory
- Always keep pinned rule
- [2026-11-01] Fact 1
- [2026-11-02] Fact 2
- [2026-11-30] New fact
";
    let model = Arc::new(StaticProposalModel {
        proposal: TidyProposal {
            proposed_memory_markdown: proposed.into(),
            ..Default::default()
        },
    });
    let runner = MemoryTidyUpRunner::new(pool.clone(), model);
    let now = Utc.with_ymd_and_hms(2026, 11, 30, 3, 0, 0).unwrap();

    let dry = runner
        .run(
            &bot_id,
            tmp.path(),
            &MemoryTidyTriggerRequest {
                bot_id: bot_id.clone(),
                dry_run: true,
                model_override: None,
            },
            &[],
            now,
        )
        .await
        .expect("dry run");
    assert!(dry.undo_snapshot_path.is_none());
    assert_eq!(store.read_memory().unwrap(), initial);
    assert!(
        MemoryTidyRunDb::list_by_bot(&pool, &bot_id, 10)
            .await
            .unwrap()
            .is_empty()
    );

    // Real commit, then undo, then second undo must fail cleanly.
    let committed = runner
        .run(
            &bot_id,
            tmp.path(),
            &MemoryTidyTriggerRequest {
                bot_id: bot_id.clone(),
                dry_run: false,
                model_override: None,
            },
            &[],
            now,
        )
        .await
        .expect("commit");
    let _ = runner
        .undo_run(&bot_id, tmp.path(), &committed.id)
        .await
        .expect("first undo");
    let second_undo = runner
        .undo_run(&bot_id, tmp.path(), &committed.id)
        .await
        .expect_err("second undo must fail");
    assert!(matches!(second_undo, BotError::InvalidInput(_)));
}

#[tokio::test]
async fn rule_based_tidy_model_dedups_archives_stale_facts_and_preserves_undated_rules() {
    let now = Utc.with_ymd_and_hms(2026, 11, 30, 3, 0, 0).unwrap();
    let pre_memory = "\
# Memory
## Pinned Rules
- Always run tests before merging
- Never leak secrets

## Dated Facts
- [2026-09-01] Stale deployment note one
- [2026-09-05] Stale deployment note two
- [2026-09-10] Stale deployment note three
- [2026-11-20] Active feature flag alpha
- [2026-11-25] active feature flag alpha
- [2026-11-26] Active feature flag beta
- [2026-11-27] Active feature flag gamma
- [2026-11-28] Active feature flag delta
- [2026-11-29] Active feature flag epsilon
";
    let model = RuleBasedMemoryTidyModel::default().with_clock(now);
    let proposal = model
        .propose_tidy(TidyPromptInput {
            bot_id: "bot-1".into(),
            fenced_memory_markdown: fence_memory_for_prompt(pre_memory),
            raw_memory_markdown: pre_memory.into(),
            fenced_soul_markdown: String::new(),
            recent_journal_entries: Vec::new(),
            salvaged_decisions: vec![crate::memory::salvage::SalvagedDecision {
                text: "Prefer deterministic tidy consolidation".into(),
                priority: crate::memory::salvage::SalvagePriority::PinnedRule,
                matched_trigger: "prefer".into(),
                suggested_pinned: true,
                source_timestamp: Some("2026-11-29T18:00:00Z".into()),
            }],
            soft_line_cap: MEMORY_SOFT_LINE_CAP,
            hard_line_cap: MEMORY_HARD_LINE_CAP,
            model_override: None,
        })
        .await
        .expect("rule-based proposal");

    // All undated rules preserved verbatim.
    assert!(
        proposal
            .proposed_memory_markdown
            .contains("- Always run tests before merging")
    );
    assert!(
        proposal
            .proposed_memory_markdown
            .contains("- Never leak secrets")
    );
    // Duplicate dated fact collapsed to the newer timestamp (0 fingerprint loss).
    assert!(
        !proposal
            .proposed_memory_markdown
            .contains("- [2026-11-20] Active feature flag alpha")
    );
    assert!(
        proposal
            .proposed_memory_markdown
            .contains("- [2026-11-25] active feature flag alpha")
    );
    // Salvaged decision appended as a dated entry.
    assert!(
        proposal
            .proposed_memory_markdown
            .contains("Prefer deterministic tidy consolidation")
    );
    // 3 stale entries exist out of 11 entries total; obeying loss cap (<= 25% of 11 => at most 2)
    // archives the 2 oldest stale entries and keeps the 3rd.
    assert_eq!(proposal.archived_entries.len(), 2);
    assert!(
        proposal.archived_entries[0]
            .text
            .contains("Stale deployment note one")
    );
    assert!(
        proposal.archived_entries[1]
            .text
            .contains("Stale deployment note two")
    );
    assert!(
        proposal
            .proposed_memory_markdown
            .contains("Stale deployment note three")
    );

    // Must pass validate_tidy_proposal cleanly (including 14-day ReaddGuard).
    let mut readd_guard = ReaddGuard::default();
    readd_guard.record_removed("Prefer deterministic tidy consolidation", "removed", now);
    let pre_hash = sha256_hex(pre_memory.as_bytes());
    let validated = validate_tidy_proposal(&TidyGuardInput {
        pre_hash: &pre_hash,
        current_disk_memory: pre_memory,
        pre_memory_markdown: pre_memory,
        proposal: &proposal,
        readd_guard: &readd_guard,
        salvaged_decisions_count: 1,
        now,
    })
    .expect("rule-based proposal must satisfy all tidy guards");
    assert!(validated.loss_ratio <= MEMORY_TIDY_MAX_LOSS_RATIO + f64::EPSILON);
    assert_eq!(validated.diff_summary.blocked_by_readd_guard_count, 1);
    assert!(
        !validated
            .final_memory_markdown
            .contains("Prefer deterministic tidy consolidation")
    );
}

#[tokio::test]
async fn runner_marks_run_failed_when_undo_snapshot_write_fails() {
    let (pool, tmp, bot_id) = setup_test_bot().await;
    let store = BotMemoryStore::new(tmp.path());
    let initial = "# Memory\n- Keep rule\n- [2026-11-29] Fresh fact\n";
    store.write_memory(initial).unwrap();

    // Block creation of `memory/undo/` by placing a regular file at `memory/undo`.
    fs::create_dir_all(tmp.path().join("memory")).unwrap();
    fs::write(tmp.path().join(MEMORY_UNDO_DIR), "not-a-directory").unwrap();

    let runner =
        MemoryTidyUpRunner::new(pool.clone(), Arc::new(RuleBasedMemoryTidyModel::default()));
    let err = runner
        .run(
            &bot_id,
            tmp.path(),
            &MemoryTidyTriggerRequest {
                bot_id: bot_id.clone(),
                dry_run: false,
                model_override: None,
            },
            &[],
            Utc::now(),
        )
        .await
        .expect_err("persist_undo_snapshot failure must return error");
    assert!(matches!(err, BotError::Io(_)));

    let history = MemoryTidyRunDb::list_by_bot(&pool, &bot_id, 10)
        .await
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, MemoryTidyRunStatus::Failed);
    assert!(history[0].error_message.is_some());
}

#[test]
fn resolve_undo_snapshot_path_rejects_backslashes_and_traversal() {
    let tmp = TempDir::new().unwrap();
    fs::create_dir_all(tmp.path().join(MEMORY_UNDO_DIR)).unwrap();

    for bad in [
        r"memory\undo\tidy-1.json",
        "memory/undo/../MEMORY.md",
        "memory/undo/nested/tidy-1.json",
        "MEMORY.md",
        "memory/undo/tidy-1.txt",
    ] {
        let err = resolve_undo_snapshot_path(tmp.path(), Some(bad), "tidy-1")
            .expect_err(&format!("must reject unsafe path `{bad}`"));
        assert!(
            matches!(err, BotError::PathTraversal(_)),
            "expected PathTraversal for `{bad}`, got {err:?}"
        );
    }

    let ok = resolve_undo_snapshot_path(tmp.path(), Some("memory/undo/tidy-1.json"), "tidy-1")
        .expect("valid undo snapshot path");
    assert!(ok.ends_with("tidy-1.json"));
}
