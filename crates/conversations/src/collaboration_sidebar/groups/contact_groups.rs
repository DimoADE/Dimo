use super::*;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContactGroup {
    pub group_id: String,
    pub workspace_id: String,
    pub name: String,
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

pub(in crate::collaboration_sidebar) type ContactGroupRow =
    (String, String, String, i64, String, String);

pub(in crate::collaboration_sidebar) fn contact_group(row: ContactGroupRow) -> ContactGroup {
    let (group_id, workspace_id, name, sort_order, created_at, updated_at) = row;
    ContactGroup {
        group_id,
        workspace_id,
        name,
        sort_order,
        created_at,
        updated_at,
    }
}

pub(in crate::collaboration_sidebar) fn contact_group_name(
    name: &str,
) -> Result<String, CollaborationError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CollaborationError::new(
            "invalid_input",
            "group name is required",
        ));
    }
    Ok(name.to_string())
}

pub async fn list_contact_groups(
    pool: &SqlitePool,
    workspace_id: Uuid,
) -> Result<Vec<ContactGroup>, CollaborationError> {
    let rows = sqlx::query_as::<_, ContactGroupRow>(
        r#"SELECT id, workspace_id, name, sort_order, created_at, updated_at
           FROM collaboration_contact_groups WHERE workspace_id = ?
           ORDER BY sort_order, created_at, id"#,
    )
    .bind(workspace_id.to_string())
    .fetch_all(pool)
    .await
    .map_err(db_err)?;
    Ok(rows.into_iter().map(contact_group).collect())
}

pub async fn get_contact_group(
    pool: &SqlitePool,
    group_id: &str,
) -> Result<ContactGroup, CollaborationError> {
    sqlx::query_as::<_, ContactGroupRow>(
        r#"SELECT id, workspace_id, name, sort_order, created_at, updated_at
           FROM collaboration_contact_groups WHERE id = ?"#,
    )
    .bind(group_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?
    .map(contact_group)
    .ok_or_else(|| CollaborationError::new("not_found", "contact group was not found"))
}

/// New group goes last.
pub async fn create_contact_group(
    pool: &SqlitePool,
    workspace_id: Uuid,
    name: &str,
) -> Result<ContactGroup, CollaborationError> {
    let name = contact_group_name(name)?;
    let id = Uuid::new_v4().to_string();
    let now = now_stamp();
    sqlx::query(
        r#"INSERT INTO collaboration_contact_groups
           (id, workspace_id, name, sort_order, created_at, updated_at)
           VALUES (?, ?, ?, (SELECT COALESCE(MAX(sort_order), -1) + 1
                             FROM collaboration_contact_groups WHERE workspace_id = ?), ?, ?)"#,
    )
    .bind(&id)
    .bind(workspace_id.to_string())
    .bind(&name)
    .bind(workspace_id.to_string())
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await
    .map_err(db_err)?;
    get_contact_group(pool, &id).await
}

pub async fn rename_contact_group(
    pool: &SqlitePool,
    group_id: &str,
    name: &str,
) -> Result<ContactGroup, CollaborationError> {
    let name = contact_group_name(name)?;
    let updated = sqlx::query(
        "UPDATE collaboration_contact_groups SET name = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&name)
    .bind(now_stamp())
    .bind(group_id)
    .execute(pool)
    .await
    .map_err(db_err)?;
    if updated.rows_affected() == 0 {
        return Err(CollaborationError::new(
            "not_found",
            "contact group was not found",
        ));
    }
    get_contact_group(pool, group_id).await
}

/// Deletes the group; its chats fall back to ungrouped. Returns those thread ids.
pub async fn delete_contact_group(
    pool: &SqlitePool,
    group_id: &str,
) -> Result<Vec<String>, CollaborationError> {
    get_contact_group(pool, group_id).await?;
    let mut tx = pool.begin().await.map_err(db_err)?;
    let threads = sqlx::query_scalar::<_, String>(
        "SELECT thread_id FROM collaboration_thread_contact_groups WHERE group_id = ? ORDER BY thread_id",
    )
    .bind(group_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(db_err)?;
    sqlx::query("DELETE FROM collaboration_thread_contact_groups WHERE group_id = ?")
        .bind(group_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    sqlx::query("DELETE FROM collaboration_contact_groups WHERE id = ?")
        .bind(group_id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    tx.commit().await.map_err(db_err)?;
    Ok(threads)
}

/// `group_ids` is the new order; it must list every group of the workspace once.
pub async fn reorder_contact_groups(
    pool: &SqlitePool,
    workspace_id: Uuid,
    group_ids: &[String],
) -> Result<Vec<ContactGroup>, CollaborationError> {
    let existing = list_contact_groups(pool, workspace_id).await?;
    let mut want: Vec<&str> = group_ids.iter().map(String::as_str).collect();
    let mut have: Vec<&str> = existing.iter().map(|g| g.group_id.as_str()).collect();
    want.sort_unstable();
    have.sort_unstable();
    if want != have {
        return Err(CollaborationError::new(
            "invalid_input",
            "groupIds must list every contact group of the workspace exactly once",
        ));
    }
    let now = now_stamp();
    let mut tx = pool.begin().await.map_err(db_err)?;
    for (index, id) in group_ids.iter().enumerate() {
        sqlx::query(
            "UPDATE collaboration_contact_groups SET sort_order = ?, updated_at = ? WHERE id = ?",
        )
        .bind(index as i64)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(db_err)?;
    }
    tx.commit().await.map_err(db_err)?;
    list_contact_groups(pool, workspace_id).await
}

/// Workspace of a sidebar thread: a group (space id) or `direct:<member>`.
pub(in crate::collaboration_sidebar) async fn thread_workspace(
    pool: &SqlitePool,
    thread_id: &str,
) -> Result<String, CollaborationError> {
    let workspace: Option<Option<String>> = sqlx::query_scalar(
        r#"SELECT workspace_id FROM collaboration_spaces WHERE id = ?
           UNION ALL
           SELECT workspace_id FROM collaboration_threads WHERE id = ?
           LIMIT 1"#,
    )
    .bind(thread_id)
    .bind(thread_id)
    .fetch_optional(pool)
    .await
    .map_err(db_err)?;
    match workspace {
        Some(Some(workspace)) => Ok(workspace),
        Some(None) => Ok(String::new()),
        None => Err(CollaborationError::new("not_found", "thread was not found")),
    }
}

/// File a chat under a contact group, or `None` for ungrouped.
pub async fn set_thread_contact_group(
    pool: &SqlitePool,
    thread_id: &str,
    group_id: Option<&str>,
) -> Result<(), CollaborationError> {
    let workspace = thread_workspace(pool, thread_id).await?;
    match group_id {
        None => {
            sqlx::query("DELETE FROM collaboration_thread_contact_groups WHERE thread_id = ?")
                .bind(thread_id)
                .execute(pool)
                .await
                .map_err(db_err)?;
        }
        Some(group_id) => {
            let group = get_contact_group(pool, group_id).await?;
            if !workspace.is_empty() && group.workspace_id != workspace {
                return Err(CollaborationError::new(
                    "invalid_input",
                    "contact group belongs to another workspace",
                ));
            }
            sqlx::query(
                r#"INSERT INTO collaboration_thread_contact_groups (thread_id, group_id, updated_at)
                   VALUES (?, ?, ?)
                   ON CONFLICT(thread_id) DO UPDATE SET
                     group_id = excluded.group_id,
                     updated_at = excluded.updated_at"#,
            )
            .bind(thread_id)
            .bind(group_id)
            .bind(now_stamp())
            .execute(pool)
            .await
            .map_err(db_err)?;
        }
    }
    Ok(())
}

pub(in crate::collaboration_sidebar) fn input_optional_text(
    input: &serde_json::Value,
    keys: &[&str],
) -> Option<String> {
    keys.iter()
        .find_map(|key| input.get(*key).and_then(serde_json::Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

pub(in crate::collaboration_sidebar) fn input_required_text(
    input: &serde_json::Value,
    keys: &[&str],
) -> Result<String, CollaborationError> {
    let field = keys.first().copied().unwrap_or("value");
    input_optional_text(input, keys)
        .ok_or_else(|| CollaborationError::new("invalid_input", format!("{field} is required")))
}

pub(in crate::collaboration_sidebar) fn input_required_uuid(
    input: &serde_json::Value,
    keys: &[&str],
) -> Result<Uuid, CollaborationError> {
    let raw = input_required_text(input, keys)?;
    let field = keys.first().copied().unwrap_or("id");
    Uuid::parse_str(&raw)
        .map_err(|err| CollaborationError::new("invalid_input", format!("invalid {field}: {err}")))
}

/// Execute a sidebar / contactGroup / member list host operation and return `(payload, changed_space_id)`.
pub async fn execute_sidebar_op(
    pool: &SqlitePool,
    op: &str,
    input: &serde_json::Value,
) -> Result<(serde_json::Value, Option<String>), CollaborationError> {
    match op {
        "contactGroup.list" => {
            let workspace_id = input_required_uuid(input, &["workspaceId", "workspace_id"])?;
            let groups = list_contact_groups(pool, workspace_id).await?;
            Ok((serde_json::json!({ "groups": groups }), None))
        }
        "contactGroup.create" => {
            let workspace_id = input_required_uuid(input, &["workspaceId", "workspace_id"])?;
            let name = input_required_text(input, &["name"])?;
            let group = create_contact_group(pool, workspace_id, &name).await?;
            Ok((serde_json::json!({ "group": group }), None))
        }
        "contactGroup.rename" => {
            let group_id = input_required_text(input, &["groupId", "group_id"])?;
            let name = input_required_text(input, &["name"])?;
            let group = rename_contact_group(pool, &group_id, &name).await?;
            Ok((serde_json::json!({ "group": group }), None))
        }
        "contactGroup.delete" => {
            let group_id = input_required_text(input, &["groupId", "group_id"])?;
            let ungrouped = delete_contact_group(pool, &group_id).await?;
            Ok((
                serde_json::json!({ "groupId": group_id, "deleted": true, "ungroupedThreadIds": ungrouped }),
                None,
            ))
        }
        "contactGroup.reorder" => {
            let workspace_id = input_required_uuid(input, &["workspaceId", "workspace_id"])?;
            let group_ids = input
                .get("groupIds")
                .or_else(|| input.get("group_ids"))
                .and_then(serde_json::Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .ok_or_else(|| CollaborationError::new("invalid_input", "groupIds is required"))?;
            let groups = reorder_contact_groups(pool, workspace_id, &group_ids).await?;
            Ok((serde_json::json!({ "groups": groups }), None))
        }
        "thread.setGroup" => {
            let thread_id = input_required_text(input, &["threadId", "thread_id"])?;
            let group_id = input_optional_text(input, &["groupId", "group_id"]);
            set_thread_contact_group(pool, &thread_id, group_id.as_deref()).await?;
            Ok((
                serde_json::json!({ "threadId": thread_id, "groupId": group_id }),
                None,
            ))
        }
        "thread.listSidebar" => {
            let workspace_id = input_required_uuid(input, &["workspaceId", "workspace_id"])?;
            let items = list_sidebar(pool, workspace_id).await?;
            let supervisor_member_id = workspace_supervisor_member(pool, workspace_id)
                .await?
                .map(|(id, _)| id);
            Ok((
                serde_json::json!({
                    "items": items,
                    "supervisorMemberId": supervisor_member_id,
                    "supervisor_member_id": supervisor_member_id,
                }),
                None,
            ))
        }
        "thread.createSession" => {
            let workspace_id = input_required_uuid(input, &["workspaceId", "workspace_id"])?;
            let parent_thread_id = input_required_text(
                input,
                &[
                    "parentThreadId",
                    "parent_thread_id",
                    "threadId",
                    "thread_id",
                ],
            )?;
            let created =
                super::super::create_thread_session(pool, workspace_id, &parent_thread_id).await?;
            Ok((
                serde_json::to_value(&created).unwrap_or(serde_json::json!({})),
                Some(created.space_id),
            ))
        }
        "thread.listSessions" => {
            let workspace_id = input_required_uuid(input, &["workspaceId", "workspace_id"])?;
            let thread_id = input_required_text(
                input,
                &[
                    "threadId",
                    "thread_id",
                    "parentThreadId",
                    "parent_thread_id",
                    "spaceId",
                    "space_id",
                ],
            )?;
            let sessions =
                super::super::list_thread_sessions(pool, workspace_id, &thread_id).await?;
            Ok((serde_json::json!({ "sessions": sessions }), None))
        }
        "thread.markRead" => {
            let thread_id =
                input_required_text(input, &["threadId", "thread_id", "spaceId", "space_id"])?;
            let seq = input.get("seq").and_then(serde_json::Value::as_i64);
            let last_read_seq = mark_thread_read(pool, &thread_id, seq).await?;
            Ok((
                serde_json::json!({ "threadId": thread_id, "lastReadSeq": last_read_seq }),
                None,
            ))
        }
        "thread.markUnread" => {
            let thread_id =
                input_required_text(input, &["threadId", "thread_id", "spaceId", "space_id"])?;
            let last_read_seq = mark_thread_unread(pool, &thread_id).await?;
            Ok((
                serde_json::json!({ "threadId": thread_id, "lastReadSeq": last_read_seq }),
                None,
            ))
        }
        "thread.update" => {
            let space_id =
                input_required_text(input, &["threadId", "thread_id", "spaceId", "space_id"])?;
            let tag_color = input_optional_text(input, &["tagColor", "tag_color"]);
            set_space_tag_color(pool, &space_id, tag_color.as_deref()).await?;
            Ok((
                serde_json::json!({ "threadId": space_id, "tagColor": tag_color }),
                Some(space_id),
            ))
        }
        "member.list" => {
            let workspace_id = input_required_uuid(input, &["workspaceId", "workspace_id"])?;
            let members = list_members(pool, workspace_id).await?;
            Ok((serde_json::json!({ "members": members }), None))
        }
        _ => Err(CollaborationError::new(
            "invalid_input",
            format!("unknown sidebar op: {op}"),
        )),
    }
}
