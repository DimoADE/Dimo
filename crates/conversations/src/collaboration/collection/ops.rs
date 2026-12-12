use super::*;

pub async fn add_to_space_collection(
    pool: &SqlitePool,
    input: AddSpaceCollectionItem,
) -> Result<SpaceCollectionItemRecord, CollaborationError> {
    add_to_space_collection_with(pool, input, &DeliveryContext::default()).await
}

pub async fn add_to_space_collection_with(
    pool: &SqlitePool,
    input: AddSpaceCollectionItem,
    delivery: &DeliveryContext,
) -> Result<SpaceCollectionItemRecord, CollaborationError> {
    use base64::Engine as _;

    let space_id = input.space_id.trim();
    if space_id.is_empty() {
        return Err(CollaborationError::new(
            "invalid_argument",
            "space_id is required",
        ));
    }
    let space = load_space_or_unassigned(pool, space_id).await?;
    let (creator_kind, creator_conversation_id, creator_nickname) = match input.caller_id {
        Some(caller_id) => {
            let member = caller_seat(pool, space_id, caller_id).await?;
            (
                "agent".to_string(),
                Some(caller_id.to_string()),
                member.nickname,
            )
        }
        None => {
            let _ = ensure_user_member(pool, space_id).await;
            ("user".to_string(), None, "User".to_string())
        }
    };

    if input.caller_id.is_some()
        && input
            .base64_data
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty())
    {
        return Err(CollaborationError::new(
            "invalid_argument",
            "agents cannot store raw binary blobs in space collection; pass content or source_path",
        ));
    }

    let note = input
        .note
        .as_deref()
        .map(str::trim)
        .unwrap_or_default()
        .to_string();
    let request = json!({
        "caller_id": input.caller_id,
        "space_id": space_id,
        "content": input.content,
        "source_path": input.source_path,
        "file_name": input.file_name,
        "note": note,
        "has_base64": input.base64_data.as_deref().is_some_and(|v| !v.trim().is_empty()),
    });
    if let Some(stored) = load_stored_operation(pool, &input.operation_id.to_string()).await? {
        return decode_replay(accept_space_replay(&stored, Some(space_id), &request)?);
    }

    let has_content = input
        .content
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty());
    let has_source = input
        .source_path
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty());
    let has_base64 = input
        .base64_data
        .as_deref()
        .is_some_and(|v| !v.trim().is_empty());
    let provided_count =
        usize::from(has_content) + usize::from(has_source) + usize::from(has_base64);
    if provided_count == 0 {
        return Err(CollaborationError::new(
            "invalid_argument",
            "either content or source_path must be provided",
        ));
    }
    if provided_count > 1 {
        return Err(CollaborationError::new(
            "invalid_argument",
            "provide only one of content, source_path, or base64_data",
        ));
    }

    if is_synthetic_unassigned_space_id(space_id) {
        return Err(CollaborationError::new(
            "invalid_argument",
            "synthetic unassigned spaces cannot own a filesystem collection directory",
        ));
    }
    let project_id = resolve_space_project_id(pool, &space.workspace_id).await;

    let item_id = input.operation_id.to_string();
    let (file_name, dest_path, mime_type, item_kind, byte_size) = if has_source {
        let raw_source = input.source_path.as_deref().unwrap_or_default().trim();
        let src_path =
            resolve_collection_source_path(pool, &space.workspace_id, raw_source).await?;
        let metadata = tokio::fs::metadata(&src_path).await.map_err(|_| {
            CollaborationError::new(
                "not_found",
                format!("source file was not found: {raw_source}"),
            )
        })?;
        if !metadata.is_file() {
            return Err(CollaborationError::new(
                "invalid_argument",
                "source_path must point to a regular file",
            ));
        }
        let len = metadata.len();
        if len > SPACE_COLLECTION_MAX_BYTES {
            return Err(CollaborationError::new(
                "file_too_large",
                "file exceeds maximum allowed size of 200MB",
            ));
        }
        let collection_dir = ensure_space_collection_dir_async(space_id).await?;
        migrate_legacy_collection_files(pool, space_id, &space.workspace_id, &collection_dir).await;
        let desired_name = input
            .file_name
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .or_else(|| src_path.file_name().and_then(|v| v.to_str()))
            .unwrap_or("file");
        let (final_name, dest) = allocate_collection_file_path(&collection_dir, desired_name, None);
        if src_path != dest {
            tokio::fs::copy(&src_path, &dest).await.map_err(|error| {
                CollaborationError::new(
                    "conversation_control_failed",
                    format!("failed to copy file to space collection: {error}"),
                )
            })?;
        }
        let (mime, kind) = collection_mime_and_kind(&dest, false);
        (
            final_name,
            dest,
            mime.to_string(),
            kind.to_string(),
            len as i64,
        )
    } else if has_base64 {
        let raw_b64 = input.base64_data.as_deref().unwrap_or_default().trim();
        let payload_b64 = raw_b64
            .split_once(";base64,")
            .map(|(_, data)| data)
            .unwrap_or(raw_b64);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload_b64)
            .map_err(|error| {
                CollaborationError::new("invalid_argument", format!("invalid base64 data: {error}"))
            })?;
        if (bytes.len() as u64) > SPACE_COLLECTION_MAX_BYTES {
            return Err(CollaborationError::new(
                "file_too_large",
                "file exceeds maximum allowed size of 200MB",
            ));
        }
        let collection_dir = ensure_space_collection_dir_async(space_id).await?;
        migrate_legacy_collection_files(pool, space_id, &space.workspace_id, &collection_dir).await;
        let desired_name = input
            .file_name
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("attachment");
        let (final_name, dest) = allocate_collection_file_path(&collection_dir, desired_name, None);
        tokio::fs::write(&dest, &bytes).await.map_err(|error| {
            CollaborationError::new(
                "conversation_control_failed",
                format!("failed to write collection file: {error}"),
            )
        })?;
        let (mime, kind) = collection_mime_and_kind(&dest, false);
        (
            final_name,
            dest,
            mime.to_string(),
            kind.to_string(),
            bytes.len() as i64,
        )
    } else {
        let text = input.content.as_deref().unwrap_or_default().trim();
        let bytes = text.as_bytes();
        if (bytes.len() as u64) > SPACE_COLLECTION_MAX_BYTES {
            return Err(CollaborationError::new(
                "file_too_large",
                "content exceeds maximum allowed size of 200MB",
            ));
        }
        let collection_dir = ensure_space_collection_dir_async(space_id).await?;
        migrate_legacy_collection_files(pool, space_id, &space.workspace_id, &collection_dir).await;
        let mut title_end = 8.min(item_id.len());
        while title_end > 0 && !item_id.is_char_boundary(title_end) {
            title_end -= 1;
        }
        let default_title = format!("note-{}", &item_id[..title_end]);
        let desired_name = input
            .file_name
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&default_title);
        let (final_name, dest) =
            allocate_collection_file_path(&collection_dir, desired_name, Some("md"));
        tokio::fs::write(&dest, bytes).await.map_err(|error| {
            CollaborationError::new(
                "conversation_control_failed",
                format!("failed to write text collection file: {error}"),
            )
        })?;
        let (mime, kind) = collection_mime_and_kind(&dest, true);
        (
            final_name,
            dest,
            mime.to_string(),
            kind.to_string(),
            bytes.len() as i64,
        )
    };

    let created_at = now_stamp();
    let file_path_str = dest_path.to_string_lossy().replace('\\', "/");
    {
        let mut tx = ::db::begin_immediate_tx(pool).await.map_err(db)?;
        let add_outcome = async {
            sqlx::query(
                r#"INSERT INTO collaboration_space_collection_items
                   (id, space_id, workspace_id, project_id, creator_kind, creator_conversation_id,
                    creator_nickname, item_kind, file_name, file_path, mime_type, byte_size, note, created_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
            )
            .bind(&item_id)
            .bind(space_id)
            .bind(&space.workspace_id)
            .bind(&project_id)
            .bind(&creator_kind)
            .bind(creator_conversation_id.as_deref())
            .bind(&creator_nickname)
            .bind(&item_kind)
            .bind(&file_name)
            .bind(&file_path_str)
            .bind(&mime_type)
            .bind(byte_size)
            .bind(&note)
            .bind(&created_at)
            .execute(&mut *tx)
            .await?;
            append_space_event_tx(
                &mut tx,
                space_id,
                "space",
                None,
                &json!({
                    "action": "collection_added",
                    "item_id": item_id,
                }),
                &created_at,
            )
            .await?;
            Ok::<(), CollaborationError>(())
        }
        .await;
        finish_tx(tx, add_outcome).await?;
    }

    let audience = if input.caller_id.is_some() {
        MessageAudience::Agent
    } else {
        MessageAudience::User
    };
    let record = hydrate_collection_item(
        pool,
        SpaceCollectionItemRow {
            id: item_id.clone(),
            space_id: space_id.to_string(),
            workspace_id: space.workspace_id.clone(),
            project_id,
            creator_kind,
            creator_conversation_id,
            creator_nickname,
            item_kind,
            file_name,
            file_path: file_path_str,
            mime_type,
            byte_size,
            note,
            created_at,
        },
        audience,
    )
    .await?;

    let mut stored_record = record.clone();
    stored_record.text_content = None;
    store_operation(
        pool,
        &input.operation_id.to_string(),
        Some(space_id),
        &request,
        &stored_record,
    )
    .await?;

    if let Ok(workspace_uuid) = Uuid::parse_str(&space.workspace_id) {
        let ev = latest_space_changed_event(pool, workspace_uuid, space_id, None).await;
        delivery.notify_space_changed(ev);
    }
    let _ = crate::member_memory::sync_space_memory_files(pool, space_id, None).await;

    Ok(record)
}

pub async fn list_space_collection(
    pool: &SqlitePool,
    space_id: &str,
    caller_id: Option<Uuid>,
    limit: Option<i64>,
    audience: MessageAudience,
) -> Result<Vec<SpaceCollectionItemRecord>, CollaborationError> {
    list_space_collection_with(
        pool,
        space_id,
        caller_id,
        limit,
        audience,
        &DeliveryContext::default(),
    )
    .await
}

pub async fn list_space_collection_with(
    pool: &SqlitePool,
    space_id: &str,
    caller_id: Option<Uuid>,
    limit: Option<i64>,
    audience: MessageAudience,
    delivery: &DeliveryContext,
) -> Result<Vec<SpaceCollectionItemRecord>, CollaborationError> {
    let space = load_space_or_unassigned(pool, space_id).await?;
    let caller_member = match caller_id {
        Some(cid) => Some(caller_seat(pool, space_id, cid).await?),
        None => None,
    };
    let limit = limit
        .unwrap_or(SPACE_LIST_DEFAULT)
        .clamp(1, SPACE_LIST_HARD_CAP) as usize;
    let (_dir, mut rows) =
        collect_space_collection_rows(pool, space_id, &space.workspace_id).await?;
    if rows.len() > limit {
        rows.truncate(limit);
    }

    if let (Some(cid), Some(member)) = (caller_id, caller_member.as_ref())
        && audience == MessageAudience::Agent
        && !rows.is_empty()
    {
        let reader_key = format!("agent:{cid}");
        let cid_str = cid.to_string();
        for row in &rows {
            let _ = record_collection_item_read(
                pool,
                &row.id,
                &reader_key,
                "agent",
                Some(&cid_str),
                &member.nickname,
            )
            .await;
        }
        let _ = append_space_event(
            pool,
            space_id,
            "space",
            None,
            &json!({ "action": "collection_read" }),
        )
        .await;
        if let Ok(workspace_uuid) = Uuid::parse_str(&space.workspace_id) {
            let ev = latest_space_changed_event(pool, workspace_uuid, space_id, None).await;
            delivery.notify_space_changed(ev);
        }
    }

    hydrate_collection_items(pool, rows, audience).await
}

pub async fn read_space_collection_item(
    pool: &SqlitePool,
    space_id: &str,
    item_id: &str,
    caller_id: Option<Uuid>,
    audience: MessageAudience,
) -> Result<SpaceCollectionItemRecord, CollaborationError> {
    read_space_collection_item_with(
        pool,
        space_id,
        item_id,
        caller_id,
        audience,
        &DeliveryContext::default(),
    )
    .await
}

pub async fn read_space_collection_item_with(
    pool: &SqlitePool,
    space_id: &str,
    item_id: &str,
    caller_id: Option<Uuid>,
    audience: MessageAudience,
    delivery: &DeliveryContext,
) -> Result<SpaceCollectionItemRecord, CollaborationError> {
    let (workspace_id, _dir, row) = resolve_collection_item_row(pool, space_id, item_id).await?;
    let (reader_key, reader_kind, reader_cid, reader_nickname) = match caller_id {
        Some(cid) => {
            let member = caller_seat(pool, space_id, cid).await?;
            (
                format!("agent:{cid}"),
                "agent".to_string(),
                Some(cid.to_string()),
                member.nickname,
            )
        }
        None => (
            "user".to_string(),
            "user".to_string(),
            None,
            "你".to_string(),
        ),
    };

    record_collection_item_read(
        pool,
        &row.id,
        &reader_key,
        &reader_kind,
        reader_cid.as_deref(),
        &reader_nickname,
    )
    .await?;
    let _ = append_space_event(
        pool,
        space_id,
        "space",
        None,
        &json!({ "action": "collection_read", "item_id": row.id }),
    )
    .await;

    if let Ok(workspace_uuid) = Uuid::parse_str(&workspace_id) {
        let ev = latest_space_changed_event(pool, workspace_uuid, space_id, None).await;
        delivery.notify_space_changed(ev);
    }

    hydrate_collection_item(pool, row, audience).await
}

pub async fn update_space_collection_item_note(
    pool: &SqlitePool,
    space_id: &str,
    item_id: &str,
    note: &str,
    audience: MessageAudience,
) -> Result<SpaceCollectionItemRecord, CollaborationError> {
    update_space_collection_item_note_with(
        pool,
        space_id,
        item_id,
        note,
        audience,
        &DeliveryContext::default(),
    )
    .await
}

pub async fn update_space_collection_item_note_with(
    pool: &SqlitePool,
    space_id: &str,
    item_id: &str,
    note: &str,
    audience: MessageAudience,
    delivery: &DeliveryContext,
) -> Result<SpaceCollectionItemRecord, CollaborationError> {
    let (workspace_id, dir, row) = resolve_collection_item_row(pool, space_id, item_id).await?;
    let trimmed_note = note.trim();
    write_sidecar_note(&dir, &row.file_name, trimmed_note).await?;
    sqlx::query(
        r#"UPDATE collaboration_space_collection_items
           SET note = ?
           WHERE space_id = ? AND (id = ? OR file_name = ?)"#,
    )
    .bind(trimmed_note)
    .bind(space_id)
    .bind(&row.id)
    .bind(&row.file_name)
    .execute(pool)
    .await
    .map_err(db)?;
    let _ = append_space_event(
        pool,
        space_id,
        "space",
        None,
        &json!({
            "action": "collection_updated",
            "item_id": row.id,
        }),
    )
    .await;

    if let Ok(workspace_uuid) = Uuid::parse_str(&workspace_id) {
        let ev = latest_space_changed_event(pool, workspace_uuid, space_id, None).await;
        delivery.notify_space_changed(ev);
    }

    let mut updated = row;
    updated.note = trimmed_note.to_string();
    let _ = crate::member_memory::sync_space_memory_files(pool, space_id, None).await;
    hydrate_collection_item(pool, updated, audience).await
}

pub async fn remove_space_collection_item(
    pool: &SqlitePool,
    space_id: &str,
    item_id: &str,
) -> Result<(), CollaborationError> {
    remove_space_collection_item_with(pool, space_id, item_id, &DeliveryContext::default()).await
}

pub async fn remove_space_collection_item_with(
    pool: &SqlitePool,
    space_id: &str,
    item_id: &str,
    delivery: &DeliveryContext,
) -> Result<(), CollaborationError> {
    let trimmed_id = item_id.trim();
    if trimmed_id.is_empty() {
        return Err(CollaborationError::new(
            "invalid_argument",
            "item_id is required",
        ));
    }
    let (workspace_id, dir, row) = resolve_collection_item_row(pool, space_id, trimmed_id).await?;

    let path = std::path::Path::new(&row.file_path);
    if is_team_space_collection_file(path) {
        let _ = tokio::fs::remove_file(path).await;
    }
    let named = dir.join(&row.file_name);
    if named.exists() {
        let _ = tokio::fs::remove_file(&named).await;
    }
    if dir.join(COLLECTION_NOTES_FILE).exists() {
        let _ = write_sidecar_note(&dir, &row.file_name, "").await;
    }

    sqlx::query("DELETE FROM collaboration_space_collection_reads WHERE item_id = ?")
        .bind(&row.id)
        .execute(pool)
        .await
        .map_err(db)?;
    sqlx::query(
        "DELETE FROM collaboration_space_collection_items
         WHERE space_id = ? AND (id = ? OR file_name = ? OR file_path = ?)",
    )
    .bind(space_id)
    .bind(&row.id)
    .bind(&row.file_name)
    .bind(&row.file_path)
    .execute(pool)
    .await
    .map_err(db)?;
    let _ = append_space_event(
        pool,
        space_id,
        "space",
        None,
        &json!({
            "action": "collection_removed",
            "item_id": row.id,
        }),
    )
    .await;

    if let Ok(workspace_uuid) = Uuid::parse_str(&workspace_id) {
        let ev = latest_space_changed_event(pool, workspace_uuid, space_id, None).await;
        delivery.notify_space_changed(ev);
    }
    let _ = crate::member_memory::sync_space_memory_files(pool, space_id, None).await;

    Ok(())
}

