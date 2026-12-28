//! Aggregated cross-project summary stream & snapshot host commands.
//!
//! Replaces N-project `subscribe_project_workspaces_stream` fanout in
//! `ProjectWindowManager` with ONE lightweight snapshot + coalesced delta
//! channel (`projects-stream:summaries`) backed strictly by read-only DB models
//! and in-memory conversation runtime states.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

use application::ApplicationError;
use db::models::{
    attention::{AttentionScope, AttentionSessionRow},
    execution_process::{ExecutionProcess, ExecutionProcessRunReason},
    project::Project,
    workspace::Workspace,
    workspace_host_store::AttentionInboxSources,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
use uuid::Uuid;

use crate::{
    domains::{ServerApplicationDomains, internal_error, serialize},
    host::events::{SharedHostEvent, TopicSubscription},
};

/// Host event bus channel for aggregated project summary snapshots and deltas.
/// Uses the registered `projects-stream` prefix with `:summaries` suffix so
/// `HostEventBus::channel_allowed` and `application.call` scope apply without
/// colliding with the exact `"projects-stream"` RFC 6902 patch stream.
pub const PROJECT_SUMMARIES_CHANNEL: &str = "projects-stream:summaries";

/// Single shared background task key on `HostEventBus`.
pub const PROJECT_SUMMARIES_TASK_KEY: &str = "project-summaries";

/// Coalesce window for rapid host activity events before recomputing summaries.
const SUMMARY_COALESCE_DELAY: Duration = Duration::from_millis(250);

/// Periodic fallback poll interval while subscribers are attached.
const SUMMARY_SAFETY_POLL_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummaryEntry {
    pub project_id: Uuid,
    pub running_count: usize,
    pub in_review_count: usize,
    pub unread_count: usize,
    pub error_count: usize,
    pub active_workspace_count: usize,
    pub has_sessions: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummariesSnapshot {
    pub summaries: Vec<ProjectSummaryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ProjectSummariesEvent {
    Snapshot {
        summaries: Vec<ProjectSummaryEntry>,
    },
    Delta {
        updated: Vec<ProjectSummaryEntry>,
        #[serde(rename = "removedProjectIds")]
        removed_project_ids: Vec<Uuid>,
    },
}

#[derive(Debug, Clone)]
pub struct ProjectSummaryInputs<'a> {
    pub project_ids: &'a [Uuid],
    pub workspaces: &'a [Workspace],
    pub running_session_ids: &'a HashSet<Uuid>,
    pub pending_attention_session_ids: &'a HashSet<Uuid>,
    pub session_contexts: &'a [AttentionSessionRow],
    pub failed_last_turns: &'a [AttentionSessionRow],
    pub sessions_in_review: &'a [AttentionSessionRow],
}

/// Pure deterministic aggregation across all projects.
pub fn aggregate_project_summaries(inputs: ProjectSummaryInputs<'_>) -> Vec<ProjectSummaryEntry> {
    let mut by_project: BTreeMap<Uuid, ProjectSummaryEntry> = inputs
        .project_ids
        .iter()
        .map(|&project_id| {
            (
                project_id,
                ProjectSummaryEntry {
                    project_id,
                    running_count: 0,
                    in_review_count: 0,
                    unread_count: 0,
                    error_count: 0,
                    active_workspace_count: 0,
                    has_sessions: false,
                },
            )
        })
        .collect();

    for workspace in inputs.workspaces {
        if workspace.archived {
            continue;
        }
        if let Some(entry) = by_project.get_mut(&workspace.project_id) {
            entry.active_workspace_count += 1;
            entry.has_sessions = true;
        }
    }

    let session_project_by_id: HashMap<Uuid, Uuid> = inputs
        .session_contexts
        .iter()
        .map(|row| (row.session_id, row.project_id))
        .collect();

    let mut running_sessions_by_project: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
    for session_id in inputs.running_session_ids {
        if let Some(&project_id) = session_project_by_id.get(session_id)
            && by_project.contains_key(&project_id)
        {
            running_sessions_by_project
                .entry(project_id)
                .or_default()
                .insert(*session_id);
        }
    }

    let mut in_review_by_project: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
    let mut error_by_project: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
    let mut unread_by_project: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();

    for session_id in inputs.pending_attention_session_ids {
        if let Some(&project_id) = session_project_by_id.get(session_id)
            && by_project.contains_key(&project_id)
        {
            unread_by_project
                .entry(project_id)
                .or_default()
                .insert(*session_id);
        }
    }

    for row in inputs.failed_last_turns {
        if by_project.contains_key(&row.project_id) {
            error_by_project
                .entry(row.project_id)
                .or_default()
                .insert(row.session_id);
            unread_by_project
                .entry(row.project_id)
                .or_default()
                .insert(row.session_id);
        }
    }

    for row in inputs.sessions_in_review {
        if by_project.contains_key(&row.project_id) {
            in_review_by_project
                .entry(row.project_id)
                .or_default()
                .insert(row.session_id);
            unread_by_project
                .entry(row.project_id)
                .or_default()
                .insert(row.session_id);
        }
    }

    for (project_id, entry) in &mut by_project {
        entry.running_count = running_sessions_by_project
            .get(project_id)
            .map_or(0, HashSet::len);
        entry.in_review_count = in_review_by_project.get(project_id).map_or(0, HashSet::len);
        entry.error_count = error_by_project.get(project_id).map_or(0, HashSet::len);
        entry.unread_count = unread_by_project.get(project_id).map_or(0, HashSet::len);
        if entry.running_count > 0
            || entry.in_review_count > 0
            || entry.error_count > 0
            || entry.unread_count > 0
        {
            entry.has_sessions = true;
        }
    }

    by_project.into_values().collect()
}

/// Computes a minimal delta between two summary snapshots, returning `None`
/// when nothing changed so subscribers receive zero redundant frames.
pub fn compute_summary_delta(
    previous: &[ProjectSummaryEntry],
    next: &[ProjectSummaryEntry],
) -> Option<ProjectSummariesEvent> {
    let prev_map: HashMap<Uuid, &ProjectSummaryEntry> = previous
        .iter()
        .map(|entry| (entry.project_id, entry))
        .collect();
    let next_ids: HashSet<Uuid> = next.iter().map(|entry| entry.project_id).collect();

    let updated: Vec<ProjectSummaryEntry> = next
        .iter()
        .filter(|entry| prev_map.get(&entry.project_id) != Some(entry))
        .cloned()
        .collect();

    let mut removed_project_ids: Vec<Uuid> = previous
        .iter()
        .filter(|entry| !next_ids.contains(&entry.project_id))
        .map(|entry| entry.project_id)
        .collect();
    removed_project_ids.sort();

    if updated.is_empty() && removed_project_ids.is_empty() {
        return None;
    }

    Some(ProjectSummariesEvent::Delta {
        updated,
        removed_project_ids,
    })
}

/// Returns `true` when a `HostEventBus` channel may affect per-project summary
/// counts. Explicitly ignores `PROJECT_SUMMARIES_CHANNEL` to prevent feedback loops.
pub fn is_summary_invalidation_channel(channel: &str) -> bool {
    if channel == PROJECT_SUMMARIES_CHANNEL {
        return false;
    }
    channel == "projects-stream"
        || channel == "desktop-session-attention"
        || channel.starts_with("conversation-events")
        || channel.starts_with("workspace-sessions-changed")
        || channel.starts_with("project-workspaces-stream")
        || channel.starts_with("session-workspace-switched")
        || channel.starts_with("execution-processes-stream")
}

pub(crate) async fn collect_project_summaries(
    domains: &ServerApplicationDomains,
) -> Result<Vec<ProjectSummaryEntry>, ApplicationError> {
    let (mut running_session_ids, pending_attention_session_ids): (HashSet<Uuid>, HashSet<Uuid>) = {
        let runtime_states = domains.conversations.runtime_states.lock().await;
        let mut running = HashSet::new();
        let mut pending = HashSet::new();
        for (session_id, runtime) in runtime_states.iter() {
            if runtime.turn_in_flight || runtime.active_turn_id.is_some() {
                running.insert(*session_id);
            }
            if runtime.pending_permission_id.is_some() || runtime.pending_question_id.is_some() {
                pending.insert(*session_id);
            }
        }
        (running, pending)
    };

    let reader = domains.reader_pool();
    let (projects, workspaces, running_processes) = tokio::try_join!(
        async { Project::find_all(reader).await.map_err(internal_error) },
        async {
            Workspace::fetch_all(reader, None)
                .await
                .map_err(internal_error)
        },
        async {
            ExecutionProcess::find_running(reader)
                .await
                .map_err(internal_error)
        },
    )?;

    for process in running_processes {
        if process.run_reason != ExecutionProcessRunReason::DevServer {
            running_session_ids.insert(process.session_id);
        }
    }

    let lookup_session_ids: Vec<Uuid> = running_session_ids
        .union(&pending_attention_session_ids)
        .copied()
        .collect();

    let AttentionInboxSources {
        pending_contexts,
        failed_last_turns,
        sessions_in_review,
    } = domains
        .workspace_host_store()
        .load_attention_inbox_sources(&lookup_session_ids, AttentionScope::ProjectSummary)
        .await
        .map_err(internal_error)?;

    let project_ids: Vec<Uuid> = projects.into_iter().map(|project| project.id).collect();
    Ok(aggregate_project_summaries(ProjectSummaryInputs {
        project_ids: &project_ids,
        workspaces: &workspaces,
        running_session_ids: &running_session_ids,
        pending_attention_session_ids: &pending_attention_session_ids,
        session_contexts: &pending_contexts,
        failed_last_turns: &failed_last_turns,
        sessions_in_review: &sessions_in_review,
    }))
}

pub(crate) async fn get_project_summaries(
    domains: &ServerApplicationDomains,
) -> Result<Value, ApplicationError> {
    let summaries = collect_project_summaries(domains).await?;
    serialize(ProjectSummariesSnapshot { summaries })
}

pub(crate) async fn subscribe_project_summaries(
    domains: &ServerApplicationDomains,
) -> Result<Value, ApplicationError> {
    let initial_summaries = collect_project_summaries(domains).await?;
    domains.events.emit(
        PROJECT_SUMMARIES_CHANNEL,
        &ProjectSummariesEvent::Snapshot {
            summaries: initial_summaries.clone(),
        },
    );

    let bg_domains = domains.clone();
    let seed_summaries = initial_summaries.clone();
    domains
        .events
        .ensure_stream_task(PROJECT_SUMMARIES_TASK_KEY, move || {
            tokio::spawn(async move {
                run_project_summary_publisher(bg_domains, seed_summaries).await;
            })
        });

    serialize(ProjectSummariesSnapshot {
        summaries: initial_summaries,
    })
}

/// Topic prefixes watched by the project summary aggregator so it stays on
/// `HostEventBus`'s zero-copy `Arc<str>` topic-partitioned fast path instead of
/// attaching a global `subscribe()` receiver.
const SUMMARY_INVALIDATION_TOPICS: [&str; 7] = [
    "projects-stream",
    "desktop-session-attention",
    "conversation-events",
    "workspace-sessions-changed",
    "project-workspaces-stream",
    "session-workspace-switched",
    "execution-processes-stream",
];

async fn recv_summary_topic(
    subs: &mut [TopicSubscription; 7],
) -> Result<SharedHostEvent, tokio::sync::broadcast::error::RecvError> {
    let [s0, s1, s2, s3, s4, s5, s6] = subs;
    tokio::select! {
        r = s0.recv() => r,
        r = s1.recv() => r,
        r = s2.recv() => r,
        r = s3.recv() => r,
        r = s4.recv() => r,
        r = s5.recv() => r,
        r = s6.recv() => r,
    }
}

async fn run_project_summary_publisher(
    domains: ServerApplicationDomains,
    mut last_summaries: Vec<ProjectSummaryEntry>,
) {
    let mut topic_subs =
        SUMMARY_INVALIDATION_TOPICS.map(|topic| domains.events.subscribe_topic(topic));
    let mut safety_ticker = tokio::time::interval(SUMMARY_SAFETY_POLL_INTERVAL);
    safety_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut dirty = false;

    loop {
        tokio::select! {
            recv = recv_summary_topic(&mut topic_subs) => {
                match recv {
                    Ok(event) => {
                        if is_summary_invalidation_channel(&event.channel) {
                            dirty = true;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        dirty = true;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        break;
                    }
                }
            }
            _ = safety_ticker.tick() => {
                if domains.events.has_subscribers() {
                    dirty = true;
                }
            }
        }

        if !dirty {
            continue;
        }

        // Coalesce bursts of rapid conversation / workspace events before querying.
        tokio::time::sleep(SUMMARY_COALESCE_DELAY).await;
        for sub in &mut topic_subs {
            while sub.try_recv().is_ok() {}
        }
        dirty = false;

        if !domains.events.has_subscribers() {
            continue;
        }

        match collect_project_summaries(&domains).await {
            Ok(next_summaries) => {
                if let Some(delta) = compute_summary_delta(&last_summaries, &next_summaries) {
                    domains.events.emit(PROJECT_SUMMARIES_CHANNEL, &delta);
                    last_summaries = next_summaries;
                }
            }
            Err(error) => {
                tracing::warn!("failed to refresh aggregated project summaries: {error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use db::models::{attention::AttentionSessionRow, workspace::Workspace};

    use super::*;
    use crate::host::events::HostEventBus;

    fn sample_workspace(project_id: Uuid, archived: bool) -> Workspace {
        let now = Utc::now();
        Workspace {
            id: Uuid::new_v4(),
            project_id,
            task_id: Uuid::new_v4(),
            parent_workspace_id: None,
            container_ref: None,
            branch: "main".to_string(),
            use_worktree: false,
            agent_working_dir: None,
            setup_completed_at: None,
            created_at: now,
            updated_at: now,
            archived,
            pinned: false,
            name: Some("ws".to_string()),
        }
    }

    fn sample_attention_row(
        project_id: Uuid,
        session_id: Uuid,
        turn_status: Option<&str>,
    ) -> AttentionSessionRow {
        AttentionSessionRow {
            session_id,
            session_name: Some("session".to_string()),
            agent_type: Some("codex".to_string()),
            workspace_id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            project_id,
            project_name: "project".to_string(),
            turn_status: turn_status.map(str::to_string),
            detail: None,
            happened_at: Some(Utc::now()),
        }
    }

    #[test]
    fn aggregate_project_summaries_counts_running_review_unread_error_and_active_workspaces() {
        let p1 = Uuid::new_v4();
        let p2 = Uuid::new_v4();
        let p3 = Uuid::new_v4();

        let s_run = Uuid::new_v4();
        let s_pending = Uuid::new_v4();
        let s_review = Uuid::new_v4();
        let s_failed = Uuid::new_v4();

        let workspaces = vec![
            sample_workspace(p1, false),
            sample_workspace(p1, false),
            sample_workspace(p1, true), // archived -> excluded from active count
            sample_workspace(p2, false),
        ];

        let running_session_ids = HashSet::from([s_run, s_pending]);
        let pending_attention_session_ids = HashSet::from([s_pending]);
        let session_contexts = vec![
            sample_attention_row(p1, s_run, None),
            sample_attention_row(p1, s_pending, None),
        ];
        let sessions_in_review = vec![sample_attention_row(p1, s_review, None)];
        let failed_last_turns = vec![sample_attention_row(p2, s_failed, Some("failed"))];

        let summaries = aggregate_project_summaries(ProjectSummaryInputs {
            project_ids: &[p1, p2, p3],
            workspaces: &workspaces,
            running_session_ids: &running_session_ids,
            pending_attention_session_ids: &pending_attention_session_ids,
            session_contexts: &session_contexts,
            failed_last_turns: &failed_last_turns,
            sessions_in_review: &sessions_in_review,
        });

        let by_id: HashMap<Uuid, ProjectSummaryEntry> = summaries
            .into_iter()
            .map(|entry| (entry.project_id, entry))
            .collect();

        assert_eq!(
            by_id[&p1],
            ProjectSummaryEntry {
                project_id: p1,
                running_count: 2,
                in_review_count: 1,
                unread_count: 2, // s_pending + s_review
                error_count: 0,
                active_workspace_count: 2,
                has_sessions: true,
            }
        );
        assert_eq!(
            by_id[&p2],
            ProjectSummaryEntry {
                project_id: p2,
                running_count: 0,
                in_review_count: 0,
                unread_count: 1,
                error_count: 1,
                active_workspace_count: 1,
                has_sessions: true,
            }
        );
        assert_eq!(
            by_id[&p3],
            ProjectSummaryEntry {
                project_id: p3,
                running_count: 0,
                in_review_count: 0,
                unread_count: 0,
                error_count: 0,
                active_workspace_count: 0,
                has_sessions: false,
            }
        );
    }

    #[test]
    fn compute_summary_delta_emits_only_changed_and_removed_projects() {
        let p1 = Uuid::new_v4();
        let p2 = Uuid::new_v4();
        let p3 = Uuid::new_v4();

        let prev = vec![
            ProjectSummaryEntry {
                project_id: p1,
                running_count: 1,
                in_review_count: 0,
                unread_count: 0,
                error_count: 0,
                active_workspace_count: 1,
                has_sessions: true,
            },
            ProjectSummaryEntry {
                project_id: p2,
                running_count: 0,
                in_review_count: 0,
                unread_count: 0,
                error_count: 0,
                active_workspace_count: 1,
                has_sessions: true,
            },
        ];

        assert!(compute_summary_delta(&prev, &prev).is_none());

        let next = vec![
            prev[0].clone(),
            ProjectSummaryEntry {
                project_id: p3,
                running_count: 2,
                in_review_count: 1,
                unread_count: 1,
                error_count: 0,
                active_workspace_count: 3,
                has_sessions: true,
            },
        ];

        let delta = compute_summary_delta(&prev, &next).expect("delta expected");
        assert_eq!(
            delta,
            ProjectSummariesEvent::Delta {
                updated: vec![next[1].clone()],
                removed_project_ids: vec![p2],
            }
        );
    }

    #[test]
    fn is_summary_invalidation_channel_ignores_self_channel_to_prevent_feedback_loop() {
        assert!(!is_summary_invalidation_channel(PROJECT_SUMMARIES_CHANNEL));
        assert!(is_summary_invalidation_channel("projects-stream"));
        assert!(is_summary_invalidation_channel("conversation-events:abc"));
        assert!(is_summary_invalidation_channel(
            "workspace-sessions-changed:123"
        ));
        assert!(is_summary_invalidation_channel("desktop-session-attention"));
        assert!(!is_summary_invalidation_channel("theme-changed"));
    }

    #[test]
    fn host_event_bus_allows_project_summaries_channel_and_delivers_over_single_subscription() {
        assert!(HostEventBus::channel_allowed(PROJECT_SUMMARIES_CHANNEL));
        assert_eq!(
            HostEventBus::required_scope(PROJECT_SUMMARIES_CHANNEL),
            Some("application.call")
        );

        let bus = HostEventBus::new();
        let mut rx = bus.subscribe();
        let p1 = Uuid::new_v4();
        let p2 = Uuid::new_v4();

        let snapshot = ProjectSummariesEvent::Snapshot {
            summaries: vec![
                ProjectSummaryEntry {
                    project_id: p1,
                    running_count: 1,
                    in_review_count: 0,
                    unread_count: 0,
                    error_count: 0,
                    active_workspace_count: 2,
                    has_sessions: true,
                },
                ProjectSummaryEntry {
                    project_id: p2,
                    running_count: 0,
                    in_review_count: 1,
                    unread_count: 1,
                    error_count: 0,
                    active_workspace_count: 1,
                    has_sessions: true,
                },
            ],
        };
        bus.emit(PROJECT_SUMMARIES_CHANNEL, &snapshot);

        let event = rx
            .try_recv()
            .expect("single bus subscription receives event");
        assert_eq!(event.channel, PROJECT_SUMMARIES_CHANNEL);
        let decoded: ProjectSummariesEvent =
            serde_json::from_value(event.payload).expect("valid summary event");
        assert_eq!(decoded, snapshot);
    }

    #[tokio::test]
    async fn summary_topic_subscriptions_stay_on_zero_copy_topic_path() {
        let bus = HostEventBus::new();
        let mut subs = SUMMARY_INVALIDATION_TOPICS.map(|topic| bus.subscribe_topic(topic));
        assert_eq!(bus.active_topic_count(), SUMMARY_INVALIDATION_TOPICS.len());

        let conv_id = Uuid::new_v4();
        bus.emit(
            format!("conversation-events:{conv_id}"),
            serde_json::json!({ "kind": "rowOps" }),
        );
        let received =
            tokio::time::timeout(Duration::from_millis(50), recv_summary_topic(&mut subs))
                .await
                .expect("topic delivery timeout")
                .expect("topic delivery ok");
        assert!(is_summary_invalidation_channel(&received.channel));

        // Unrelated channels (e.g. logs://appended) never wake summary topic subscriptions.
        bus.emit("logs://appended", serde_json::json!({ "line": "noisy" }));
        for sub in &mut subs {
            assert!(sub.try_recv().is_err());
        }

        // Self-channel projects-stream:summaries is filtered out to prevent feedback loops.
        bus.emit(
            PROJECT_SUMMARIES_CHANNEL,
            serde_json::json!({ "kind": "delta" }),
        );
        let self_event =
            tokio::time::timeout(Duration::from_millis(50), recv_summary_topic(&mut subs))
                .await
                .expect("self topic delivery timeout")
                .expect("self topic delivery ok");
        assert!(!is_summary_invalidation_channel(&self_event.channel));

        drop(subs);
        assert_eq!(bus.active_topic_count(), 0);
    }
}
