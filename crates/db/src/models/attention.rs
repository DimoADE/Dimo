//! Cross-project queries backing the attention inbox: sessions whose latest
//! turn ended badly and sessions parked in review. Pending permission /
//! question items come from the shell's in-memory runtime state, not from
//! here — the inbox command merges both sources.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};
use ts_rs::TS;
use uuid::Uuid;

/// One session enriched with its workspace/project context. `detail` carries a
/// short human-readable hint (turn error preview) when available.
#[derive(Debug, Clone, FromRow, Serialize, Deserialize, TS)]
pub struct AttentionSessionRow {
    pub session_id: Uuid,
    pub session_name: Option<String>,
    pub agent_type: Option<String>,
    pub workspace_id: Uuid,
    pub task_id: Uuid,
    pub project_id: Uuid,
    pub project_name: String,
    pub turn_status: Option<String>,
    pub detail: Option<String>,
    pub happened_at: Option<DateTime<Utc>>,
}

const ROW_LIMIT: i64 = 50;

/// Project summaries count actual session states, even after an inbox dismissal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttentionScope {
    Inbox,
    ProjectSummary,
}

/// Blocking prompts and client-only notices are never valid dismissal targets.
#[derive(Debug, Clone, Copy, Deserialize, TS, sqlx::Type)]
#[sqlx(type_name = "TEXT", rename_all = "SCREAMING_SNAKE_CASE")]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AttentionDismissalKind {
    TurnFailed,
    TurnInterrupted,
    InReview,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AttentionDismissal {
    #[ts(inline)]
    pub kind: AttentionDismissalKind,
    pub session_id: Uuid,
    #[ts(type = "number | null")]
    pub happened_at_ms: Option<i64>,
}

/// Sessions whose most recent turn ended `failed` or `interrupted` and that
/// have not moved on (still todo/inprogress/inreview, workspace not archived).
/// Self-clearing: a retry or follow-up appends a newer turn and the session
/// drops out of this list.
pub async fn failed_last_turns(
    pool: &SqlitePool,
    scope: AttentionScope,
) -> Result<Vec<AttentionSessionRow>, sqlx::Error> {
    sqlx::query_as::<_, AttentionSessionRow>(
        r#"SELECT s.id            AS session_id,
                  s.name          AS session_name,
                  s.agent_type    AS agent_type,
                  s.workspace_id  AS workspace_id,
                  w.task_id       AS task_id,
                  w.project_id    AS project_id,
                  p.name          AS project_name,
                  t.status        AS turn_status,
                  t.text_preview  AS detail,
                  COALESCE(t.completed_at, t.started_at) AS happened_at
           FROM conversation_turns t
           JOIN sessions s   ON s.id = t.conversation_id
           JOIN workspaces w ON w.id = s.workspace_id
           JOIN projects p   ON p.id = w.project_id
           LEFT JOIN attention_dismissals d ON ? AND d.session_id = s.id
               AND d.kind = CASE t.status WHEN 'failed' THEN 'TURN_FAILED' ELSE 'TURN_INTERRUPTED' END
           WHERE t.status IN ('failed', 'interrupted')
             AND t.ordinal = (
                 SELECT MAX(t2.ordinal)
                 FROM conversation_turns t2
                 WHERE t2.conversation_id = t.conversation_id
             )
             AND s.status IN ('todo', 'inprogress', 'inreview')
             AND s.deleted_at IS NULL
             AND w.archived = FALSE
             AND (d.session_id IS NULL OR (happened_at IS NOT NULL AND
                  (d.happened_at_ms IS NULL OR round(unixepoch(happened_at, 'subsec') * 1000) > d.happened_at_ms)))
           ORDER BY happened_at DESC
           LIMIT ?"#,
    )
    .bind(scope == AttentionScope::Inbox)
    .bind(ROW_LIMIT)
    .fetch_all(pool)
    .await
}

/// Sessions sitting in `inreview` (agent finished, waiting on a human
/// verdict), newest first. Self-clearing when the user moves them on.
pub async fn sessions_in_review(
    pool: &SqlitePool,
    scope: AttentionScope,
) -> Result<Vec<AttentionSessionRow>, sqlx::Error> {
    sqlx::query_as::<_, AttentionSessionRow>(
        r#"SELECT s.id           AS session_id,
                  s.name         AS session_name,
                  s.agent_type   AS agent_type,
                  s.workspace_id AS workspace_id,
                  w.task_id      AS task_id,
                  w.project_id   AS project_id,
                  p.name         AS project_name,
                  NULL           AS turn_status,
                  NULL           AS detail,
                  s.updated_at   AS happened_at
           FROM sessions s
           JOIN workspaces w ON w.id = s.workspace_id
           JOIN projects p   ON p.id = w.project_id
           LEFT JOIN attention_dismissals d ON ? AND d.session_id = s.id AND d.kind = 'IN_REVIEW'
           WHERE s.status = 'inreview'
             AND s.deleted_at IS NULL
             AND w.archived = FALSE
             AND (d.session_id IS NULL OR d.happened_at_ms IS NULL
                  OR round(unixepoch(s.updated_at, 'subsec') * 1000) > d.happened_at_ms)
           ORDER BY s.updated_at DESC
           LIMIT ?"#,
    )
    .bind(scope == AttentionScope::Inbox)
    .bind(ROW_LIMIT)
    .fetch_all(pool)
    .await
}

/// Workspace/project context for an ad-hoc set of sessions (the in-memory
/// pending permission/question ids), same row shape as the list queries.
pub async fn session_contexts(
    pool: &SqlitePool,
    session_ids: &[Uuid],
) -> Result<Vec<AttentionSessionRow>, sqlx::Error> {
    if session_ids.is_empty() {
        return Ok(Vec::new());
    }
    // SQLite has no array binds; the id count is tiny (pending permissions),
    // so an inline placeholder list is fine.
    let placeholders = vec!["?"; session_ids.len()].join(", ");
    let sql = format!(
        r#"SELECT s.id           AS session_id,
                  s.name         AS session_name,
                  s.agent_type   AS agent_type,
                  s.workspace_id AS workspace_id,
                  w.task_id      AS task_id,
                  w.project_id   AS project_id,
                  p.name         AS project_name,
                  NULL           AS turn_status,
                  NULL           AS detail,
                  s.updated_at   AS happened_at
           FROM sessions s
           JOIN workspaces w ON w.id = s.workspace_id
           JOIN projects p   ON p.id = w.project_id
           WHERE s.id IN ({placeholders})"#
    );
    let mut query = sqlx::query_as::<_, AttentionSessionRow>(&sql);
    for id in session_ids {
        query = query.bind(id);
    }
    query.fetch_all(pool).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DBService, models::workspace_host_store::WorkspaceHostStore};

    async fn fixture() -> (WorkspaceHostStore, Uuid) {
        let db = DBService::new_in_memory_for_tests().await.unwrap();
        let pool = db.writer().as_pool();
        let project = Uuid::new_v4();
        let task = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let session = Uuid::new_v4();
        sqlx::query("INSERT INTO projects (id, name, root_path) VALUES (?, 'Inbox', 'inbox')")
            .bind(project)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO tasks (id, project_id, title) VALUES (?, ?, 'Review')")
            .bind(task)
            .bind(project)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO workspaces (id, project_id, task_id) VALUES (?, ?, ?)")
            .bind(workspace)
            .bind(project)
            .bind(task)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO sessions (id, workspace_id, status) VALUES (?, ?, 'inreview')")
            .bind(session)
            .bind(workspace)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO conversation_turns (id, conversation_id, ordinal, status) VALUES (?, ?, 1, 'failed')")
            .bind(Uuid::new_v4())
            .bind(session)
            .execute(pool)
            .await
            .unwrap();
        (WorkspaceHostStore::new(&db), session)
    }

    #[tokio::test]
    async fn dismissing_a_failure_reveals_review_and_new_occurrences_revive() {
        let (store, session_id) = fixture().await;
        let inbox = || store.load_attention_inbox_sources(&[], AttentionScope::Inbox);
        let failed = |happened_at_ms| AttentionDismissal {
            kind: AttentionDismissalKind::TurnFailed,
            session_id,
            happened_at_ms,
        };
        let initial = inbox().await.unwrap();
        assert_eq!(initial.failed_last_turns[0].happened_at, None);
        assert!(
            store
                .dismiss_attention_items(&[failed(None)])
                .await
                .unwrap()
        );
        let visible = inbox().await.unwrap();
        assert!(visible.failed_last_turns.is_empty());
        assert_eq!(visible.sessions_in_review[0].session_id, session_id);
        let review = AttentionDismissal {
            kind: AttentionDismissalKind::InReview,
            session_id,
            happened_at_ms: visible.sessions_in_review[0]
                .happened_at
                .map(|at| at.timestamp_millis()),
        };

        sqlx::query("UPDATE conversation_turns SET completed_at = '2026-12-26 11:12:13.456' WHERE conversation_id = ?")
            .bind(session_id)
            .execute(store.pool())
            .await
            .unwrap();
        let revived = inbox().await.unwrap();
        let ms = revived.failed_last_turns[0]
            .happened_at
            .unwrap()
            .timestamp_millis();
        assert!(
            store
                .dismiss_attention_items(&[failed(Some(ms)), review])
                .await
                .unwrap()
        );
        assert!(
            !store
                .dismiss_attention_items(&[failed(Some(ms - 1)), failed(None)])
                .await
                .unwrap()
        );
        let hidden = store
            .load_attention_inbox_sources(&[session_id], AttentionScope::Inbox)
            .await
            .unwrap();
        assert!(hidden.failed_last_turns.is_empty());
        assert!(hidden.sessions_in_review.is_empty());
        assert_eq!(hidden.pending_contexts[0].session_id, session_id);
        let summary = store
            .load_attention_inbox_sources(&[], AttentionScope::ProjectSummary)
            .await
            .unwrap();
        assert_eq!(summary.failed_last_turns[0].session_id, session_id);
        assert_eq!(summary.sessions_in_review[0].session_id, session_id);

        sqlx::query("UPDATE conversation_turns SET completed_at = '2026-12-26 11:12:13.457' WHERE conversation_id = ?")
            .bind(session_id)
            .execute(store.pool())
            .await
            .unwrap();
        assert_eq!(
            inbox().await.unwrap().failed_last_turns[0].session_id,
            session_id
        );
    }

    #[tokio::test]
    async fn batch_rolls_back_on_failure_and_session_deletion_is_idempotent() {
        let (store, session_id) = fixture().await;
        let batch = [
            AttentionDismissalKind::TurnFailed,
            AttentionDismissalKind::InReview,
        ]
        .map(|kind| AttentionDismissal {
            kind,
            session_id,
            happened_at_ms: None,
        });
        let count = || {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM attention_dismissals")
                .fetch_one(store.pool())
        };
        sqlx::query("CREATE TRIGGER fail_review BEFORE INSERT ON attention_dismissals WHEN NEW.kind = 'IN_REVIEW' BEGIN SELECT RAISE(ABORT, 'write failed'); END")
            .execute(store.pool())
            .await
            .unwrap();
        assert!(store.dismiss_attention_items(&batch).await.is_err());
        assert_eq!(count().await.unwrap(), 0);
        sqlx::query("DROP TRIGGER fail_review")
            .execute(store.pool())
            .await
            .unwrap();
        assert!(store.dismiss_attention_items(&batch).await.unwrap());
        assert_eq!(count().await.unwrap(), 2);
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(session_id)
            .execute(store.pool())
            .await
            .unwrap();
        assert_eq!(count().await.unwrap(), 0);
        assert!(!store.dismiss_attention_items(&batch).await.unwrap());
        assert_eq!(count().await.unwrap(), 0);
    }
}
