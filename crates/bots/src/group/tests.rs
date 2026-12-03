use std::{path::Path, str::FromStr};

use api_types::bot_v2::{
    BotHostEvent, BotItemPriority, BotItemSourceKind, BotItemStatus, BotStatus,
    GroupGovernanceMode, GroupMemberRole,
};
use db::models::bot_v2::{BotDb, BotItemDb, NewBotItemRow, NewBotRow, ensure_bot_v2_schema};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use tempfile::TempDir;
use tokio::sync::broadcast;

use super::{
    CreateGroupSpaceV2Input, DefaultGroupSpaceV2Service, GROUP_ARTIFACTS_DIR, GROUP_CHARTER_FILE,
    GROUP_COLLECTION_DIR, GROUP_CONNECTORS_FILE, GROUP_MANIFEST_FILE,
    GROUP_MANIFEST_SCHEMA_VERSION, GROUP_MEMORY_ARCHIVE_FILE, GROUP_MEMORY_FILE,
    GROUP_MEMORY_TOPICS_DIR, GroupManifest, GroupMemberAssignment, GroupRoundPolicy,
    GroupRoundScheduler, GroupSeatMember, GroupSpaceV2Service, MentionCandidate, RemoteBotSeat,
    RoundAdvance, RoundState, TurnSlotStatus, UpdateGroupSpaceV2Input, fs::atomic_write_file,
    is_skip_turn_declaration, parse_markdown_mentions, resolve_mentioned_bot_ids,
};
use crate::error::BotError;

async fn setup_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .expect("sqlite memory options")
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("connect sqlite memory pool");
    ensure_bot_v2_schema(&pool)
        .await
        .expect("apply bot_v2 schema");
    pool
}

async fn insert_test_bot(pool: &SqlitePool, id: &str, slug: &str, name: &str, status: BotStatus) {
    BotDb::insert(
        pool,
        NewBotRow {
            id: id.to_string(),
            slug: slug.to_string(),
            name: name.to_string(),
            home_path: format!("/tmp/dimo/bots/{slug}"),
            default_agent_id: Some("claude_code".to_string()),
            default_model: None,
            avatar_json: None,
            is_supervisor: false,
            status,
        },
    )
    .await
    .expect("insert test bot");
}

#[tokio::test]
async fn global_group_scaffold_crud_manifest_sync_and_events() {
    let pool = setup_pool().await;
    insert_test_bot(&pool, "bot-lead", "lead-bot", "Lead Bot", BotStatus::Active).await;
    insert_test_bot(&pool, "bot-dev", "dev-bot", "Dev Bot", BotStatus::Active).await;
    insert_test_bot(
        &pool,
        "bot-sup",
        "sup-bot",
        "Supervisor Bot",
        BotStatus::Active,
    )
    .await;

    let tmp = TempDir::new().expect("temp groups root");
    let (tx, mut rx) = broadcast::channel::<BotHostEvent>(16);
    let service =
        DefaultGroupSpaceV2Service::with_groups_root(pool.clone(), tmp.path().to_path_buf())
            .with_event_broadcaster(tx);

    // 1. Create global GroupSpace (workspace-independent) & verify canonical scaffold.
    let created = service
        .create_group(CreateGroupSpaceV2Input {
            name: "Release Squad".to_string(),
            slug: Some("release-squad".to_string()),
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: Some("teal".to_string()),
            charter_markdown: Some("# Release Squad Charter\nShip safely.".to_string()),
            members: vec![
                GroupMemberAssignment {
                    bot_id: "bot-lead".to_string(),
                    role: GroupMemberRole::Lead,
                },
                GroupMemberAssignment {
                    bot_id: "bot-dev".to_string(),
                    role: GroupMemberRole::Member,
                },
            ],
        })
        .await
        .expect("create group");

    assert_eq!(created.group.slug, "release-squad");
    assert_eq!(created.group.name, "Release Squad");
    assert_eq!(
        created.group.governance_mode,
        GroupGovernanceMode::LeadCoordinated
    );
    assert_eq!(created.group.tag_hue.as_deref(), Some("teal"));
    assert_eq!(created.group.status, BotStatus::Active);
    assert_eq!(created.memberships.len(), 2);

    let home = Path::new(&created.group.home_path);
    assert!(home.join(GROUP_MANIFEST_FILE).is_file());
    assert!(home.join(GROUP_CHARTER_FILE).is_file());
    assert!(home.join(GROUP_MEMORY_FILE).is_file());
    assert!(home.join(GROUP_CONNECTORS_FILE).is_file());
    assert!(home.join(GROUP_MEMORY_TOPICS_DIR).is_dir());
    assert!(home.join(GROUP_MEMORY_ARCHIVE_FILE).is_file());
    assert!(home.join(GROUP_ARTIFACTS_DIR).is_dir());
    assert!(home.join(GROUP_COLLECTION_DIR).is_dir());

    let charter = std::fs::read_to_string(home.join(GROUP_CHARTER_FILE)).expect("read GROUP.md");
    assert!(charter.contains("Release Squad Charter"));

    let manifest: GroupManifest = serde_json::from_str(
        &std::fs::read_to_string(home.join(GROUP_MANIFEST_FILE)).expect("read group.json"),
    )
    .expect("parse group.json");
    assert_eq!(manifest.id, created.group.id);
    assert_eq!(manifest.schema_version, GROUP_MANIFEST_SCHEMA_VERSION);
    assert_eq!(manifest.members.len(), 2);

    let evt = rx.try_recv().expect("create event");
    assert_eq!(
        evt,
        BotHostEvent::GroupSpaceChanged {
            group_id: created.group.id.clone(),
        }
    );

    // 2. list_groups & get_group
    let active_groups = service
        .list_groups(Some(BotStatus::Active))
        .await
        .expect("list active groups");
    assert_eq!(active_groups.len(), 1);
    assert_eq!(active_groups[0].id, created.group.id);

    let fetched = service
        .get_group(&created.group.id)
        .await
        .expect("get group");
    assert_eq!(fetched.group.slug, "release-squad");
    assert_eq!(fetched.memberships.len(), 2);

    // 3. upsert_membership & remove_membership sync `group.json`
    let sup_membership = service
        .upsert_membership(&created.group.id, "bot-sup", GroupMemberRole::Supervisor)
        .await
        .expect("add supervisor");
    assert_eq!(sup_membership.role, GroupMemberRole::Supervisor);
    assert!(rx.try_recv().is_ok());

    let promoted = service
        .upsert_membership(&created.group.id, "bot-dev", GroupMemberRole::Lead)
        .await
        .expect("promote dev to lead");
    assert_eq!(promoted.role, GroupMemberRole::Lead);
    assert!(rx.try_recv().is_ok());

    let manifest_after_upsert: GroupManifest = serde_json::from_str(
        &std::fs::read_to_string(home.join(GROUP_MANIFEST_FILE)).expect("read group.json"),
    )
    .expect("parse manifest");
    assert_eq!(manifest_after_upsert.members.len(), 3);
    assert!(
        manifest_after_upsert
            .members
            .iter()
            .any(|m| m.bot_id == "bot-dev" && m.role == GroupMemberRole::Lead)
    );

    assert!(
        service
            .remove_membership(&created.group.id, "bot-dev")
            .await
            .expect("remove membership")
    );
    assert!(rx.try_recv().is_ok());

    // 4. update_group syncs name, governance_mode, status, and full membership replacement
    let updated = service
        .update_group(
            &created.group.id,
            UpdateGroupSpaceV2Input {
                name: Some("Release Guild".to_string()),
                governance_mode: Some(GroupGovernanceMode::SupervisorLed),
                tag_hue: Some(Some("rose".to_string())),
                status: Some(BotStatus::Paused),
                members: Some(vec![
                    GroupMemberAssignment {
                        bot_id: "bot-sup".to_string(),
                        role: GroupMemberRole::Supervisor,
                    },
                    GroupMemberAssignment {
                        bot_id: "bot-dev".to_string(),
                        role: GroupMemberRole::Member,
                    },
                ]),
            },
        )
        .await
        .expect("update group");

    assert_eq!(updated.group.name, "Release Guild");
    assert_eq!(
        updated.group.governance_mode,
        GroupGovernanceMode::SupervisorLed
    );
    assert_eq!(updated.group.tag_hue.as_deref(), Some("rose"));
    assert_eq!(updated.group.status, BotStatus::Paused);
    assert_eq!(updated.memberships.len(), 2);
    assert!(updated.memberships.iter().all(|m| m.bot_id != "bot-lead"));
    assert!(rx.try_recv().is_ok());

    let synced_manifest: GroupManifest = serde_json::from_str(
        &std::fs::read_to_string(home.join(GROUP_MANIFEST_FILE)).expect("read group.json"),
    )
    .expect("parse synced group.json");
    assert_eq!(synced_manifest.name, "Release Guild");
    assert_eq!(
        synced_manifest.governance_mode,
        GroupGovernanceMode::SupervisorLed
    );
    assert_eq!(synced_manifest.status, BotStatus::Paused);
    assert_eq!(synced_manifest.members.len(), 2);

    assert!(
        service
            .list_groups(Some(BotStatus::Active))
            .await
            .expect("list active")
            .is_empty()
    );
    assert_eq!(
        service
            .list_groups(Some(BotStatus::Paused))
            .await
            .expect("list paused")
            .len(),
        1
    );

    // 5. Path traversal protection on slugs & atomic writes
    let bad_slug = service
        .create_group(CreateGroupSpaceV2Input {
            name: "Escape".to_string(),
            slug: Some("../escape".to_string()),
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: None,
            charter_markdown: None,
            members: Vec::new(),
        })
        .await
        .expect_err("path traversal slug must fail");
    assert!(matches!(bad_slug, BotError::PathTraversal(_)));

    let traversal_write = atomic_write_file(home, "../outside.txt", b"nope")
        .expect_err("relative traversal write must fail");
    assert!(matches!(traversal_write, BotError::PathTraversal(_)));

    // 6. Delete group with `delete_home_dir = true` cleans up disk safely
    assert!(
        service
            .delete_group(&created.group.id, true)
            .await
            .expect("delete group")
    );
    assert!(!home.exists());
    assert!(rx.try_recv().is_ok());
    assert!(
        !service
            .delete_group(&created.group.id, true)
            .await
            .expect("delete missing group returns false")
    );
}

#[tokio::test]
async fn cross_bot_shared_list_group_items_projects_all_member_items() {
    let pool = setup_pool().await;
    insert_test_bot(&pool, "bot-a", "alpha", "Alpha", BotStatus::Active).await;
    insert_test_bot(&pool, "bot-b", "beta", "Beta", BotStatus::Active).await;
    insert_test_bot(&pool, "bot-c", "gamma", "Gamma", BotStatus::Paused).await;

    let tmp = TempDir::new().expect("temp groups root");
    let service =
        DefaultGroupSpaceV2Service::with_groups_root(pool.clone(), tmp.path().to_path_buf());

    let group = service
        .create_group(CreateGroupSpaceV2Input {
            name: "Core Platform".to_string(),
            slug: None,
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: None,
            charter_markdown: None,
            members: vec![
                GroupMemberAssignment {
                    bot_id: "bot-a".to_string(),
                    role: GroupMemberRole::Lead,
                },
                GroupMemberAssignment {
                    bot_id: "bot-b".to_string(),
                    role: GroupMemberRole::Member,
                },
                GroupMemberAssignment {
                    bot_id: "bot-c".to_string(),
                    role: GroupMemberRole::Member,
                },
            ],
        })
        .await
        .expect("create group");

    let other_group = service
        .create_group(CreateGroupSpaceV2Input {
            name: "Other Group".to_string(),
            slug: Some("other-group".to_string()),
            governance_mode: GroupGovernanceMode::PeerRoundRobin,
            tag_hue: None,
            charter_markdown: None,
            members: vec![GroupMemberAssignment {
                bot_id: "bot-a".to_string(),
                role: GroupMemberRole::Member,
            }],
        })
        .await
        .expect("create other group");

    // Items across bot-a and bot-b carrying `group.id`
    BotItemDb::insert(
        &pool,
        NewBotItemRow {
            id: "item-a-open".to_string(),
            bot_id: "bot-a".to_string(),
            group_id: Some(group.group.id.clone()),
            parent_item_id: None,
            title: "Audit API contract".to_string(),
            summary: String::new(),
            status: BotItemStatus::Open,
            priority: BotItemPriority::High,
            source_kind: BotItemSourceKind::Group,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        },
    )
    .await
    .expect("insert item-a-open");

    BotItemDb::insert(
        &pool,
        NewBotItemRow {
            id: "item-b-working".to_string(),
            bot_id: "bot-b".to_string(),
            group_id: Some(group.group.id.clone()),
            parent_item_id: None,
            title: "Patch worker retry".to_string(),
            summary: String::new(),
            status: BotItemStatus::Working,
            priority: BotItemPriority::Urgent,
            source_kind: BotItemSourceKind::Group,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        },
    )
    .await
    .expect("insert item-b-working");

    // Personal item (no group_id) and other-group item must NOT appear
    BotItemDb::insert(
        &pool,
        NewBotItemRow {
            id: "item-a-personal".to_string(),
            bot_id: "bot-a".to_string(),
            group_id: None,
            parent_item_id: None,
            title: "Personal note".to_string(),
            summary: String::new(),
            status: BotItemStatus::Open,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::User,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        },
    )
    .await
    .expect("insert personal item");

    BotItemDb::insert(
        &pool,
        NewBotItemRow {
            id: "item-other-group".to_string(),
            bot_id: "bot-a".to_string(),
            group_id: Some(other_group.group.id.clone()),
            parent_item_id: None,
            title: "Other group task".to_string(),
            summary: String::new(),
            status: BotItemStatus::Working,
            priority: BotItemPriority::Normal,
            source_kind: BotItemSourceKind::Group,
            source_ref: None,
            needs_you_reason: None,
            needs_you_payload: None,
            waiting_until: None,
            waiting_event_topic: None,
        },
    )
    .await
    .expect("insert other group item");

    let all_group_items = service
        .list_group_items(&group.group.id, None)
        .await
        .expect("list all group items");
    assert_eq!(all_group_items.len(), 2);
    let ids: Vec<&str> = all_group_items
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    assert!(ids.contains(&"item-a-open"));
    assert!(ids.contains(&"item-b-working"));

    let working_only = service
        .list_group_items(&group.group.id, Some(BotItemStatus::Working))
        .await
        .expect("list working group items");
    assert_eq!(working_only.len(), 1);
    assert_eq!(working_only[0].id, "item-b-working");
    assert_eq!(working_only[0].bot_id, "bot-b");

    // Verify load_group_roster hydrates active status properly (bot-c is paused -> inactive)
    let roster = service
        .load_group_roster(&group.group.id)
        .await
        .expect("load group roster");
    assert_eq!(roster.len(), 3);
    assert!(
        roster
            .iter()
            .find(|m| m.seat.bot_id() == "bot-c")
            .is_some_and(|m| !m.active)
    );

    let missing = service
        .list_group_items("non-existent-group", None)
        .await
        .expect_err("unknown group should return NotFound");
    assert!(matches!(missing, BotError::NotFound(_)));
}

#[test]
fn markdown_mentions_skip_fenced_code_inline_code_and_blockquotes() {
    let candidates = vec![
        MentionCandidate::new("bot-ops", "ops", "Ops"),
        MentionCandidate::new("bot-ops-lead", "ops-lead", "Ops Lead"),
        MentionCandidate::new("bot-sec", "sec-bot", "Security Reviewer"),
        MentionCandidate::new("bot-arch", "arch", "架构师"),
    ];

    let markdown = r#"
Here is the triage plan:

```rust
// Mentioning @ops and @sec-bot inside a fenced code block must be ignored!
// Even @all here must not trigger broadcast.
let target = "@Ops Lead";
```

~~~text
Tilde fence also skips @ops-lead and @架构师.
~~~

Inline code `@sec-bot` and double-backtick ``code with `tick` and @ops`` must be skipped.
Multi-line inline code span `line one
@sec-bot line two` must also be skipped.

> Quoted message from earlier:
> @ops please check this and @all review
>> Nested quote mentioning @sec-bot

Real mentions start here:
Contact alice@ops-lead.example.com (email must be ignored).
Please sync @Ops Lead first, then @ops-lead again (duplicate by slug),
followed by @架构师，请看架构方案, and finally @ops!
"#;

    let parsed = parse_markdown_mentions(markdown, &candidates);
    assert!(
        !parsed.is_broadcast,
        "broadcast inside code/quote must not trigger"
    );
    assert_eq!(
        parsed.bot_ids,
        vec![
            "bot-ops-lead".to_string(),
            "bot-arch".to_string(),
            "bot-ops".to_string(),
        ]
    );
    assert_eq!(parsed.matches.len(), 3);
    assert_eq!(parsed.matches[0].matched_alias, "Ops Lead");
    assert_eq!(parsed.matches[1].matched_alias, "架构师");
    assert_eq!(parsed.matches[2].matched_alias, "ops");

    // Excluding sender strips speaker without disturbing remaining order.
    let without_lead = resolve_mentioned_bot_ids(markdown, &candidates, Some("bot-ops-lead"));
    assert_eq!(
        without_lead,
        vec!["bot-arch".to_string(), "bot-ops".to_string()]
    );

    // Unclosed literal backtick per CommonMark must not swallow subsequent mentions.
    let unclosed = parse_markdown_mentions(" stray ` backtick then @sec-bot check", &candidates);
    assert_eq!(unclosed.bot_ids, vec!["bot-sec".to_string()]);

    // Real broadcast outside ignored regions is detected.
    let broadcast = parse_markdown_mentions("Hey @everyone, standup now!", &candidates);
    assert!(broadcast.is_broadcast);
}

#[test]
fn governance_lead_first_vs_direct_mention_and_supervisor_priority() {
    let roster = vec![
        GroupSeatMember::local(
            "bot-member-a",
            "worker-a",
            "Worker A",
            GroupMemberRole::Member,
        ),
        GroupSeatMember::local("bot-lead", "lead-bot", "Lead Bot", GroupMemberRole::Lead),
        GroupSeatMember::local(
            "bot-member-b",
            "worker-b",
            "Worker B",
            GroupMemberRole::Member,
        ),
        GroupSeatMember::local(
            "bot-sup",
            "sup-bot",
            "Supervisor",
            GroupMemberRole::Supervisor,
        ),
    ];

    // 1. LeadCoordinated: explicit `@worker-a @lead-bot` orders Lead FIRST, then Member.
    let mut lead_sched = GroupRoundScheduler::new(
        "grp-lead",
        GroupRoundPolicy::new(GroupGovernanceMode::LeadCoordinated),
        roster.clone(),
    );
    let plan = lead_sched.on_user_message("Please check @worker-a and @lead-bot");
    assert_eq!(plan.round_number, 1);
    assert_eq!(plan.state, RoundState::Active);
    let ordered_ids: Vec<&str> = plan.queue.iter().map(|t| t.seat.bot_id()).collect();
    assert_eq!(ordered_ids, vec!["bot-lead", "bot-member-a"]);
    assert_eq!(plan.queue[0].status, TurnSlotStatus::Running);
    assert_eq!(plan.queue[1].status, TurnSlotStatus::Queued);

    // LeadCoordinated without mentions defaults to Lead.
    let default_lead_plan = lead_sched.on_user_message("Summarize current release blockers.");
    assert_eq!(
        default_lead_plan
            .active_turn
            .as_ref()
            .unwrap()
            .seat
            .bot_id(),
        "bot-lead"
    );

    // 2. PeerRoundRobin (DirectMention): explicit `@worker-a @lead-bot` preserves exact
    //    mention order (worker-a first, lead-bot second) without Lead-first reordering.
    let mut direct_sched = GroupRoundScheduler::new(
        "grp-direct",
        GroupRoundPolicy::new(GroupGovernanceMode::PeerRoundRobin),
        roster.clone(),
    );
    let direct_plan = direct_sched.on_user_message("Please check @worker-a and @lead-bot");
    let direct_ids: Vec<&str> = direct_plan.queue.iter().map(|t| t.seat.bot_id()).collect();
    assert_eq!(direct_ids, vec!["bot-member-a", "bot-lead"]);

    // DirectMention single target routes ONLY to that target.
    let single_direct = direct_sched.on_user_message("@worker-b inspect build logs");
    assert_eq!(single_direct.queue.len(), 1);
    assert_eq!(single_direct.queue[0].seat.bot_id(), "bot-member-b");

    // PeerRoundRobin unmentioned messages rotate across roster seats.
    let rr1 = direct_sched.on_user_message("Who wants to pick up triage?");
    let rr2 = direct_sched.on_user_message("Next item?");
    assert_eq!(rr1.active_turn.unwrap().seat.bot_id(), "bot-member-a");
    assert_eq!(rr2.active_turn.unwrap().seat.bot_id(), "bot-lead");

    // 3. SupervisorLed: unmentioned defaults to Supervisor, broadcast orders Sup -> Lead -> Members.
    let mut sup_sched = GroupRoundScheduler::new(
        "grp-sup",
        GroupRoundPolicy::new(GroupGovernanceMode::SupervisorLed),
        roster,
    );
    let sup_default = sup_sched.on_user_message("Approve production rollout.");
    assert_eq!(
        sup_default.active_turn.as_ref().unwrap().seat.bot_id(),
        "bot-sup"
    );
    let sup_broadcast = sup_sched.on_user_message("@all report status");
    let broadcast_ids: Vec<&str> = sup_broadcast
        .queue
        .iter()
        .map(|t| t.seat.bot_id())
        .collect();
    assert_eq!(
        broadcast_ids,
        vec!["bot-sup", "bot-lead", "bot-member-a", "bot-member-b"]
    );
}

#[test]
fn sequential_round_cap_and_ping_pong_chain_limit_with_supervisor_escalation() {
    let seat_a = RemoteBotSeat::local("bot-a");
    let seat_b = RemoteBotSeat::local("bot-b");
    let seat_sup = RemoteBotSeat::local("bot-sup");

    // Part A: Strict `max_rounds = 2` caps sequential rounds cleanly.
    let mut capped = GroupRoundScheduler::new(
        "grp-cap",
        GroupRoundPolicy::new(GroupGovernanceMode::PeerRoundRobin)
            .with_max_rounds(2)
            .with_chain_limit(10)
            .with_supervisor_escalation(false),
        vec![
            GroupSeatMember::local("bot-a", "alice", "Alice", GroupMemberRole::Member),
            GroupSeatMember::local("bot-b", "bob", "Bob", GroupMemberRole::Member),
        ],
    );
    let r1 = capped.on_user_message("@alice start review");
    assert_eq!(r1.round_number, 1);

    let adv1 = capped
        .complete_turn(&seat_a, "@bob please double check this diff")
        .expect("round 1 -> round 2");
    assert!(matches!(
        adv1,
        RoundAdvance::NextRoundStarted {
            round_number: 2,
            ..
        }
    ));

    let adv2 = capped
        .complete_turn(&seat_b, "@alice one more ping")
        .expect("round 2 hits max_rounds");
    assert!(matches!(
        adv2,
        RoundAdvance::Halted {
            round_number: 2,
            state: RoundState::StoppedMaxRounds,
            ..
        }
    ));
    assert_eq!(capped.state(), RoundState::StoppedMaxRounds);

    // Part B: `chain_limit = 2` halts ping-pong and escalates once to Supervisor when present.
    let mut escalating = GroupRoundScheduler::new(
        "grp-pingpong",
        GroupRoundPolicy::new(GroupGovernanceMode::LeadCoordinated)
            .with_max_rounds(10)
            .with_chain_limit(2)
            .with_supervisor_escalation(true),
        vec![
            GroupSeatMember::local("bot-a", "alice", "Alice", GroupMemberRole::Lead),
            GroupSeatMember::local("bot-b", "bob", "Bob", GroupMemberRole::Member),
            GroupSeatMember::local("bot-sup", "sup", "Supervisor", GroupMemberRole::Supervisor),
        ],
    );

    escalating.on_user_message("@alice investigate flaky test");
    // Handoff #1: alice -> bob (chain_depth = 1)
    let h1 = escalating
        .complete_turn(&seat_a, "@bob can you reproduce?")
        .expect("handoff 1");
    assert!(matches!(
        h1,
        RoundAdvance::NextRoundStarted {
            round_number: 2,
            ..
        }
    ));
    assert_eq!(escalating.chain_depth(), 1);

    // Handoff #2: bob -> alice (chain_depth = 2 == chain_limit)
    let h2 = escalating
        .complete_turn(&seat_b, "@alice still flaky, back to you")
        .expect("handoff 2");
    assert!(matches!(
        h2,
        RoundAdvance::NextRoundStarted {
            round_number: 3,
            ..
        }
    ));
    assert_eq!(escalating.chain_depth(), 2);

    // Handoff #3 attempt: alice -> bob hits chain_limit -> escalates to Supervisor!
    let h3 = escalating
        .complete_turn(&seat_a, "@bob ping again")
        .expect("chain limit triggers supervisor escalation");
    match h3 {
        RoundAdvance::EscalatedToSupervisor {
            round_number, turn, ..
        } => {
            assert_eq!(round_number, 4);
            assert_eq!(turn.seat, seat_sup);
            assert!(turn.escalated);
        }
        other => panic!("expected EscalatedToSupervisor, got {other:?}"),
    }

    // If supervisor also mentions another bot after escalation, chain limit halts loop.
    let h4 = escalating
        .complete_turn(&seat_sup, "@bob follow up later")
        .expect("post-escalation halts cleanly");
    assert!(matches!(
        h4,
        RoundAdvance::Halted {
            state: RoundState::StoppedChainLimit,
            ..
        }
    ));
}

#[test]
fn early_grace_detach_skip_turn_and_remote_bot_seat_support() {
    assert!(is_skip_turn_declaration(""));
    assert!(is_skip_turn_declaration("   "));
    assert!(is_skip_turn_declaration("[PASS]"));
    assert!(is_skip_turn_declaration("`[PASS]`"));
    assert!(is_skip_turn_declaration("[SKIP_TURN]"));
    assert!(is_skip_turn_declaration("skip_turn"));
    assert!(!is_skip_turn_declaration(
        "I found a regression in parser.rs"
    ));

    let local_lead = RemoteBotSeat::local("bot-lead");
    let remote_worker = RemoteBotSeat::remote("env-mac-studio", "remote-bot-7");
    let local_member = RemoteBotSeat::local("bot-member");

    assert!(local_lead.is_local());
    assert!(remote_worker.is_remote());
    assert_eq!(remote_worker.environment_id(), Some("env-mac-studio"));
    assert_eq!(remote_worker.bot_id(), "remote-bot-7");

    let mut scheduler = GroupRoundScheduler::new(
        "grp-hybrid",
        GroupRoundPolicy::new(GroupGovernanceMode::LeadCoordinated),
        vec![
            GroupSeatMember::local("bot-lead", "lead", "Lead", GroupMemberRole::Lead),
            GroupSeatMember::remote(
                "env-mac-studio",
                "remote-bot-7",
                "mac-builder",
                "Mac Builder",
                GroupMemberRole::Member,
            ),
            GroupSeatMember::local("bot-member", "qa", "QA", GroupMemberRole::Member),
        ],
    );

    let plan = scheduler.on_user_message("@all verify macOS release build");
    assert_eq!(plan.queue.len(), 3);
    assert_eq!(plan.queue[0].seat, local_lead);
    assert_eq!(plan.queue[1].seat, remote_worker);
    assert_eq!(plan.queue[2].seat, local_member);

    // Wrong seat attempting skip_turn is rejected.
    assert!(scheduler.skip_turn(&local_member, None).is_err());

    // Lead replies with a real contribution (and mentions @mac-builder who is ALREADY queued
    // in this round, so no duplicate Round 2 is spawned).
    let step1 = scheduler
        .complete_turn(&local_lead, "@mac-builder please confirm archive checksum.")
        .expect("lead completes");
    match step1 {
        RoundAdvance::NextTurn { turn } => {
            assert_eq!(turn.seat, remote_worker);
            assert_eq!(turn.status, TurnSlotStatus::Running);
        }
        other => panic!("expected NextTurn for remote_worker, got {other:?}"),
    }

    // Remote seat declares Early Grace Detach via explicit `skip_turn`.
    let step2 = scheduler
        .skip_turn(
            &remote_worker,
            Some("checksum already verified in CI".to_string()),
        )
        .expect("remote seat skip_turn");
    match step2 {
        RoundAdvance::NextTurn { turn } => {
            assert_eq!(turn.seat, local_member);
            assert_eq!(turn.status, TurnSlotStatus::Running);
        }
        other => panic!("expected NextTurn for local_member, got {other:?}"),
    }
    assert_eq!(scheduler.chain_depth(), 0);
    assert_eq!(
        scheduler.active_round().unwrap().turns[1].status,
        TurnSlotStatus::Skipped
    );
    assert_eq!(
        scheduler.active_round().unwrap().turns[1]
            .skip_reason
            .as_deref(),
        Some("checksum already verified in CI")
    );

    // Final seat declares `[PASS]` -> automatically triggers Early Grace Detach and closes round!
    let step3 = scheduler
        .complete_turn(&local_member, "`[PASS]`")
        .expect("qa passes via [PASS]");
    assert!(matches!(
        step3,
        RoundAdvance::RoundCompleted {
            round_number: 1,
            state: RoundState::Completed,
        }
    ));
    assert_eq!(
        scheduler.active_round().unwrap().turns[2].status,
        TurnSlotStatus::Skipped
    );
    assert_eq!(scheduler.chain_depth(), 0);
    assert!(scheduler.current_turn().is_none());

    // Verify serde JSON round-trip on RemoteBotSeat.
    let json = serde_json::to_string(&remote_worker).expect("serialize RemoteBotSeat");
    let decoded: RemoteBotSeat = serde_json::from_str(&json).expect("deserialize RemoteBotSeat");
    assert_eq!(decoded, remote_worker);
}

#[test]
fn round_robin_scheduler_persists_cursor_across_instances() {
    let seats = vec![
        GroupSeatMember::local("bot-a", "a", "Bot A", GroupMemberRole::Member),
        GroupSeatMember::local("bot-b", "b", "Bot B", GroupMemberRole::Member),
        GroupSeatMember::local("bot-c", "c", "Bot C", GroupMemberRole::Member),
    ];

    let mut sched1 = GroupRoundScheduler::new(
        "grp-rr",
        GroupRoundPolicy::new(GroupGovernanceMode::PeerRoundRobin),
        seats.clone(),
    )
    .with_round_robin_cursor(0);
    let round1 = sched1.on_user_message("hello");
    assert_eq!(round1.queue[0].seat, RemoteBotSeat::local("bot-a"));
    let next_cursor = sched1.round_robin_cursor();
    assert_eq!(next_cursor, 1);

    let mut sched2 = GroupRoundScheduler::new(
        "grp-rr",
        GroupRoundPolicy::new(GroupGovernanceMode::PeerRoundRobin),
        seats,
    )
    .with_round_robin_cursor(next_cursor);
    let round2 = sched2.on_user_message("next");
    assert_eq!(round2.queue[0].seat, RemoteBotSeat::local("bot-b"));
    assert_eq!(sched2.round_robin_cursor(), 2);
}

#[tokio::test]
async fn deleted_and_archived_bots_rejected_and_removing_lead_promotes_next_member() {
    let pool = setup_pool().await;
    insert_test_bot(&pool, "bot-lead", "lead-bot", "Lead Bot", BotStatus::Active).await;
    insert_test_bot(&pool, "bot-dev", "dev-bot", "Dev Bot", BotStatus::Active).await;
    insert_test_bot(
        &pool,
        "bot-archived",
        "archived-bot",
        "Archived Bot",
        BotStatus::Archived,
    )
    .await;

    let tmp = TempDir::new().expect("temp groups root");
    let service =
        DefaultGroupSpaceV2Service::with_groups_root(pool.clone(), tmp.path().to_path_buf());

    // 1. Creating a group with an archived or non-existent bot must fail.
    let err_archived = service
        .create_group(CreateGroupSpaceV2Input {
            name: "Bad Archived Group".to_string(),
            slug: Some("bad-archived-group".to_string()),
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: None,
            charter_markdown: None,
            members: vec![GroupMemberAssignment {
                bot_id: "bot-archived".to_string(),
                role: GroupMemberRole::Member,
            }],
        })
        .await
        .expect_err("archived bot cannot be added when creating a group");
    assert!(matches!(err_archived, BotError::InvalidInput(_)));

    let err_missing = service
        .create_group(CreateGroupSpaceV2Input {
            name: "Bad Missing Group".to_string(),
            slug: Some("bad-missing-group".to_string()),
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: None,
            charter_markdown: None,
            members: vec![GroupMemberAssignment {
                bot_id: "bot-deleted-id".to_string(),
                role: GroupMemberRole::Member,
            }],
        })
        .await
        .expect_err("non-existent bot cannot be added when creating a group");
    assert!(matches!(err_missing, BotError::NotFound(_)));

    // 2. Create a valid LeadCoordinated group with bot-lead (Lead) and bot-dev (Member).
    let created = service
        .create_group(CreateGroupSpaceV2Input {
            name: "Core Squad".to_string(),
            slug: Some("core-squad".to_string()),
            governance_mode: GroupGovernanceMode::LeadCoordinated,
            tag_hue: None,
            charter_markdown: None,
            members: vec![
                GroupMemberAssignment {
                    bot_id: "bot-lead".to_string(),
                    role: GroupMemberRole::Lead,
                },
                GroupMemberAssignment {
                    bot_id: "bot-dev".to_string(),
                    role: GroupMemberRole::Member,
                },
            ],
        })
        .await
        .expect("create valid group");

    // 3. Adding an archived bot via upsert_membership or update_group must fail.
    let upsert_err = service
        .upsert_membership(&created.group.id, "bot-archived", GroupMemberRole::Member)
        .await
        .expect_err("upsert_membership must reject archived bot");
    assert!(matches!(upsert_err, BotError::InvalidInput(_)));

    let update_err = service
        .update_group(
            &created.group.id,
            UpdateGroupSpaceV2Input {
                name: None,
                governance_mode: None,
                tag_hue: None,
                status: None,
                members: Some(vec![
                    GroupMemberAssignment {
                        bot_id: "bot-lead".to_string(),
                        role: GroupMemberRole::Lead,
                    },
                    GroupMemberAssignment {
                        bot_id: "bot-archived".to_string(),
                        role: GroupMemberRole::Member,
                    },
                ]),
            },
        )
        .await
        .expect_err("update_group must reject adding archived bot");
    assert!(matches!(update_err, BotError::InvalidInput(_)));

    // 4. Removing bot-lead must promote bot-dev to Lead and sync group.json.
    assert!(
        service
            .remove_membership(&created.group.id, "bot-lead")
            .await
            .expect("remove lead membership")
    );
    let after_removal = service
        .get_group(&created.group.id)
        .await
        .expect("get group after lead removal");
    assert_eq!(after_removal.memberships.len(), 1);
    assert_eq!(after_removal.memberships[0].bot_id, "bot-dev");
    assert_eq!(after_removal.memberships[0].role, GroupMemberRole::Lead);

    let manifest_raw = std::fs::read_to_string(
        Path::new(&created.group.home_path).join(GROUP_MANIFEST_FILE),
    )
    .expect("read group.json");
    let manifest: GroupManifest =
        serde_json::from_str(&manifest_raw).expect("parse synced group.json");
    assert_eq!(manifest.members.len(), 1);
    assert_eq!(manifest.members[0].bot_id, "bot-dev");
    assert_eq!(manifest.members[0].role, GroupMemberRole::Lead);

    // 5. Even with foreign_keys = OFF, orphaned membership rows referencing deleted bots
    // must be excluded by GroupMembershipV2Db::list_by_group.
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .expect("disable foreign keys");
    sqlx::query(
        "INSERT INTO group_memberships_v2 (id, group_id, bot_id, role, created_at, updated_at)
         VALUES ('orphan-row', ?, 'ghost-bot', 'member', '2026-10-01T00:00:00Z', '2026-10-01T00:00:00Z')",
    )
    .bind(&created.group.id)
    .execute(&pool)
    .await
    .expect("insert orphan membership row");

    let listed = db::models::bot_v2::GroupMembershipV2Db::list_by_group(&pool, &created.group.id)
        .await
        .expect("list_by_group filters orphan");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].bot_id, "bot-dev");
}



