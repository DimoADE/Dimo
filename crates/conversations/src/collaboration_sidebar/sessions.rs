use super::*;
use crate::collaboration::{
    create_workspace_space, ensure_user_member, host_add_space_member_with_options, set_space_lead,
};
use db::models::collaboration_identity as identity;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedThreadSession {
    pub thread_id: String,
    pub space_id: String,
    pub conversation_id: String,
    pub name: String,
    pub kind: String,
}

type SessionJoinRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    String,
);

async fn family_root_thread_id(
    pool: &SqlitePool,
    thread_id: &str,
) -> Result<String, CollaborationError> {
    let parent: Option<Option<String>> =
        sqlx::query_scalar("SELECT parent_thread_id FROM collaboration_threads WHERE id = ?")
            .bind(thread_id)
            .fetch_optional(pool)
            .await
            .map_err(db_err)?;
    match parent {
        Some(Some(parent)) if !parent.trim().is_empty() => Ok(parent),
        Some(_) => Ok(thread_id.to_string()),
        None => {
            let space: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM collaboration_spaces WHERE id = ? LIMIT 1")
                    .bind(thread_id)
                    .fetch_optional(pool)
                    .await
                    .map_err(db_err)?;
            if space.is_some() {
                Ok(thread_id.to_string())
            } else {
                Err(CollaborationError::new("not_found", "thread was not found"))
            }
        }
    }
}

async fn load_thread_kind_title(
    pool: &SqlitePool,
    thread_id: &str,
) -> Result<(String, String, Option<String>), CollaborationError> {
    if let Some(row) = sqlx::query_as::<_, (String, String, Option<String>)>(
        "SELECT kind, title, workspace_id FROM collaboration_threads WHERE id = ?",
    )
    .bind(thread_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?
    {
        return Ok(row);
    }
    if let Some((name, workspace_id)) = sqlx::query_as::<_, (String, String)>(
        "SELECT name, workspace_id FROM collaboration_spaces WHERE id = ?",
    )
    .bind(thread_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?
    {
        return Ok(("group".into(), name, Some(workspace_id)));
    }
    Err(CollaborationError::new("not_found", "thread was not found"))
}

async fn representative_sessions(
    pool: &SqlitePool,
    thread_ids: &[String],
) -> Result<HashMap<String, SessionJoinRow>, CollaborationError> {
    if thread_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut by_thread: HashMap<String, SessionJoinRow> = HashMap::new();
    for thread_id in thread_ids {
        let row = sqlx::query_as::<_, SessionJoinRow>(
            r#"SELECT tm.thread_id,
                      tm.conversation_id,
                      s.name,
                      s.agent_id,
                      s.status,
                      CAST(s.updated_at AS TEXT),
                      CAST(s.created_at AS TEXT)
               FROM collaboration_thread_members tm
               JOIN sessions s
                 ON lower(hex(s.id)) = replace(tm.conversation_id, '-', '')
               WHERE tm.thread_id = ?
                 AND tm.status = 'active'
                 AND s.deleted_at IS NULL
                 AND s.status != 'archived'
               ORDER BY s.updated_at DESC, tm.joined_at
               LIMIT 1"#,
        )
        .bind(thread_id)
        .fetch_optional(pool)
        .await
        .map_err(db_err)?;
        if let Some(row) = row {
            by_thread.insert(thread_id.clone(), row);
        }
    }
    Ok(by_thread)
}

fn session_from_row(
    thread_id: &str,
    kind: &str,
    fallback_name: &str,
    row: Option<&SessionJoinRow>,
    created_at: &str,
    is_primary: bool,
) -> SidebarSession {
    let (conversation_id, name, agent_id, status, updated_at, created) = match row {
        Some((_, conversation_id, name, agent_id, status, updated_at, created_at)) => (
            conversation_id.clone(),
            name.as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or(fallback_name)
                .to_string(),
            agent_id.clone(),
            status.clone(),
            updated_at.clone(),
            created_at.clone(),
        ),
        None => (
            String::new(),
            fallback_name.to_string(),
            None,
            "todo".to_string(),
            created_at.to_string(),
            created_at.to_string(),
        ),
    };
    SidebarSession {
        thread_id: thread_id.to_string(),
        space_id: thread_id.to_string(),
        conversation_id,
        name,
        kind: if kind == "direct" {
            "dm".into()
        } else {
            "group".into()
        },
        agent_id,
        status,
        updated_at,
        created_at: created,
        is_primary,
    }
}

pub(super) async fn child_sessions_by_parent(
    pool: &SqlitePool,
    workspace_id: &str,
) -> Result<HashMap<String, Vec<SidebarSession>>, CollaborationError> {
    let children = sqlx::query_as::<_, (String, String, String, String, String)>(
        r#"SELECT id, kind, title, parent_thread_id, created_at
           FROM collaboration_threads
           WHERE workspace_id = ?
             AND parent_thread_id IS NOT NULL
             AND TRIM(parent_thread_id) != ''
             AND id NOT LIKE 'pulse:%'
           ORDER BY created_at, id"#,
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let thread_ids: Vec<String> = children.iter().map(|(id, ..)| id.clone()).collect();
    let reps = representative_sessions(pool, &thread_ids).await?;
    let mut by_parent: HashMap<String, Vec<SidebarSession>> = HashMap::new();
    for (id, kind, title, parent, created_at) in children {
        if identity::is_pulse_thread(&id) {
            continue;
        }
        let session = session_from_row(
            &id,
            &kind,
            &title,
            reps.get(&id),
            &created_at,
            false,
        );
        by_parent.entry(parent).or_default().push(session);
    }
    Ok(by_parent)
}

async fn copy_group_members(
    pool: &SqlitePool,
    parent_space_id: &str,
    child_space_id: &str,
) -> Result<Option<String>, CollaborationError> {
    let _ = ensure_user_member(pool, child_space_id).await;
    let members = sqlx::query_as::<_, (Option<String>, String)>(
        r#"SELECT conversation_id, nickname
           FROM collaboration_space_members
           WHERE space_id = ? AND kind = 'agent'
           ORDER BY nickname, member_id"#,
    )
    .bind(parent_space_id)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    let parent_lead: Option<String> =
        sqlx::query_scalar("SELECT lead_member_id FROM collaboration_spaces WHERE id = ?")
            .bind(parent_space_id)
            .fetch_optional(pool)
            .await
            .map_err(db_err)?
            .flatten();
    let lead_identity: Option<String> = if let Some(lead) = parent_lead.as_deref() {
        sqlx::query_scalar::<_, String>(
            r#"SELECT tm.member_id
               FROM collaboration_space_members sm
               JOIN collaboration_thread_members tm
                 ON tm.conversation_id = sm.conversation_id
               WHERE sm.space_id = ? AND sm.member_id = ?
               LIMIT 1"#,
        )
        .bind(parent_space_id)
        .bind(lead)
        .fetch_optional(pool)
        .await
        .map_err(db_err)?
    } else {
        None
    };
    let mut child_lead_seat: Option<String> = None;
    for (conversation_raw, nickname) in members {
        let Some(conversation_id) = conversation_raw
            .as_deref()
            .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
        else {
            continue;
        };
        let record = host_add_space_member_with_options(
            pool,
            child_space_id,
            conversation_id,
            &nickname,
            Uuid::new_v4(),
            true,
        )
        .await?;
        if let (Some(identity_id), Some(child_conv)) = (
            lead_identity.as_deref(),
            record
                .conversation_id
                .as_deref()
                .and_then(|raw| Uuid::parse_str(raw).ok()),
        ) {
            let child_identity = identity::binding_of_conversation(pool, child_conv)
                .await
                .map_err(db_err)?;
            if child_identity
                .as_ref()
                .is_some_and(|binding| binding.member_id == identity_id)
            {
                child_lead_seat = Some(record.member_id);
            }
        }
    }
    Ok(child_lead_seat)
}

pub async fn create_thread_session(
    pool: &SqlitePool,
    workspace_id: Uuid,
    parent_thread_id: &str,
) -> Result<CreatedThreadSession, CollaborationError> {
    let root = family_root_thread_id(pool, parent_thread_id).await?;
    let (kind, title, thread_workspace) = load_thread_kind_title(pool, &root).await?;
    if let Some(thread_workspace) = thread_workspace.as_deref() {
        if thread_workspace != workspace_id.to_string() {
            return Err(CollaborationError::new("not_found", "thread was not found"));
        }
    }
    if kind == "direct" {
        let member_id = identity::parse_direct_member_id(&root).ok_or_else(|| {
            CollaborationError::new("invalid_input", "parent is not a Bot conversation")
        })?;
        let member = identity::load_member(pool, member_id)
            .await
            .map_err(db_err)?
            .ok_or_else(|| CollaborationError::new("not_found", "member was not found"))?;
        let extra_id = identity::insert_extra_direct_thread(pool, member_id, workspace_id)
            .await
            .map_err(|error| match error {
                identity::IdentityError::Database(error) => db_err(error),
                identity::IdentityError::NotFound(what) => {
                    CollaborationError::new("not_found", format!("{what} was not found"))
                }
            })?;
        let resolved = identity::resolve_session(pool, member_id, &extra_id)
            .await
            .map_err(|error| match error {
                identity::IdentityError::Database(error) => db_err(error),
                identity::IdentityError::NotFound(what) => {
                    CollaborationError::new("not_found", format!("{what} was not found"))
                }
            })?;
        Ok(CreatedThreadSession {
            thread_id: extra_id.clone(),
            space_id: extra_id,
            conversation_id: resolved.conversation_id.to_string(),
            name: member.name,
            kind: "dm".into(),
        })
    } else {
        let record = create_workspace_space(pool, workspace_id, &title, Uuid::new_v4()).await?;
        let child_lead = copy_group_members(pool, &root, &record.space_id).await?;
        sqlx::query(
            r#"INSERT INTO collaboration_threads (id, kind, title, workspace_id, created_at, parent_thread_id)
               SELECT id, 'group', name, workspace_id, created_at, ?
               FROM collaboration_spaces WHERE id = ?
               ON CONFLICT(id) DO UPDATE SET parent_thread_id = excluded.parent_thread_id"#,
        )
        .bind(&root)
        .bind(&record.space_id)
        .execute(pool)
        .await
        .map_err(db_err)?;
        if let Some(lead) = child_lead.as_deref() {
            let _ = set_space_lead(pool, &record.space_id, Some(lead)).await;
        }
        let reps = representative_sessions(pool, &[record.space_id.clone()]).await?;
        let conversation_id = reps
            .get(&record.space_id)
            .map(|row| row.1.clone())
            .unwrap_or_default();
        Ok(CreatedThreadSession {
            thread_id: record.space_id.clone(),
            space_id: record.space_id,
            conversation_id,
            name: title,
            kind: "group".into(),
        })
    }
}

pub async fn list_thread_sessions(
    pool: &SqlitePool,
    workspace_id: Uuid,
    thread_id: &str,
) -> Result<Vec<SidebarSession>, CollaborationError> {
    let root = family_root_thread_id(pool, thread_id).await?;
    let (kind, title, thread_workspace) = load_thread_kind_title(pool, &root).await?;
    if let Some(thread_workspace) = thread_workspace.as_deref() {
        if thread_workspace != workspace_id.to_string() {
            return Err(CollaborationError::new("not_found", "thread was not found"));
        }
    }
    let created_at: String = sqlx::query_scalar(
        "SELECT created_at FROM collaboration_threads WHERE id = ?",
    )
    .bind(&root)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?
    .or_else(|| {
        None
    })
    .unwrap_or_default();
    let space_created: Option<String> = if created_at.is_empty() {
        sqlx::query_scalar("SELECT created_at FROM collaboration_spaces WHERE id = ?")
            .bind(&root)
            .fetch_optional(pool)
            .await
            .map_err(db_err)?
    } else {
        None
    };
    let primary_created = if created_at.is_empty() {
        space_created.unwrap_or_default()
    } else {
        created_at
    };
    let mut ids = vec![root.clone()];
    let children = sqlx::query_as::<_, (String, String, String, String)>(
        r#"SELECT id, kind, title, created_at
           FROM collaboration_threads
           WHERE parent_thread_id = ?
             AND id NOT LIKE 'pulse:%'
           ORDER BY created_at, id"#,
    )
    .bind(&root)
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    ids.extend(children.iter().map(|(id, ..)| id.clone()));
    let reps = representative_sessions(pool, &ids).await?;
    let mut sessions = vec![session_from_row(
        &root,
        &kind,
        &title,
        reps.get(&root),
        &primary_created,
        true,
    )];
    for (id, child_kind, child_title, child_created) in children {
        sessions.push(session_from_row(
            &id,
            &child_kind,
            &child_title,
            reps.get(&id),
            &child_created,
            false,
        ));
    }
    Ok(sessions)
}
