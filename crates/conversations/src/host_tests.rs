use super::*;

#[cfg(unix)]
#[tokio::test]
async fn prompt_blocks_reject_a_symlink_that_escapes_the_workspace() {
    use std::os::unix::fs::symlink;

    let workspace = tempfile::tempdir().expect("workspace");
    let outside = tempfile::tempdir().expect("outside");
    let secret = outside.path().join("secret.png");
    std::fs::write(&secret, b"not for the workspace").expect("secret");
    symlink(&secret, workspace.path().join("linked.png")).expect("symlink");

    let error = DefaultConversationHost::default()
        .build_prompt_blocks(
            workspace.path().to_str().expect("utf8 path"),
            String::new(),
            &["linked.png".to_string()],
            &[],
        )
        .await
        .expect_err("symlink escape must fail");

    assert!(matches!(error, ConversationServiceError::BadRequest(_)));
}

#[tokio::test]
async fn prompt_blocks_emit_resource_links_for_existing_files() {
    let workspace = tempfile::tempdir().expect("workspace");
    std::fs::write(workspace.path().join("notes.md"), b"hello").expect("write");

    let blocks = DefaultConversationHost::default()
        .build_prompt_blocks(
            workspace.path().to_str().expect("utf8 path"),
            "see this".to_string(),
            &[],
            &[agents::ConversationFileRef {
                path: "notes.md".to_string(),
                start_line: Some(1),
                end_line: Some(2),
            }],
        )
        .await
        .expect("blocks");

    assert!(matches!(
        &blocks[0],
        AgentContentBlock::Text { text } if text == "see this"
    ));
    assert!(matches!(
        &blocks[1],
        AgentContentBlock::Resource { title, uri }
            if title.as_deref() == Some("notes.md:1-2") && uri.starts_with("file:")
    ));
}

#[tokio::test]
async fn prompt_blocks_emit_resource_links_for_directories() {
    let workspace = tempfile::tempdir().expect("workspace");
    std::fs::create_dir(workspace.path().join("src")).expect("dir");

    let blocks = DefaultConversationHost::default()
        .build_prompt_blocks(
            workspace.path().to_str().expect("utf8 path"),
            "see this".to_string(),
            &[],
            &[agents::ConversationFileRef {
                path: "src".to_string(),
                start_line: None,
                end_line: None,
            }],
        )
        .await
        .expect("blocks");

    assert!(matches!(
        &blocks[1],
        AgentContentBlock::Resource { title, uri }
            if title.as_deref() == Some("src") && uri.starts_with("file:")
    ));
}

#[tokio::test]
async fn prompt_blocks_reject_missing_file_refs() {
    let workspace = tempfile::tempdir().expect("workspace");
    let error = DefaultConversationHost::default()
        .build_prompt_blocks(
            workspace.path().to_str().expect("utf8 path"),
            "see this".to_string(),
            &[],
            &[agents::ConversationFileRef {
                path: "missing.md".to_string(),
                start_line: None,
                end_line: None,
            }],
        )
        .await
        .expect_err("missing file must fail");
    assert!(matches!(error, ConversationServiceError::NotFound(_)));
}

#[tokio::test]
async fn prompt_blocks_emit_resource_links_for_videos() {
    let workspace = tempfile::tempdir().expect("workspace");
    std::fs::write(workspace.path().join("clip.mp4"), b"fake-mp4").expect("write");

    let blocks = DefaultConversationHost::default()
        .build_prompt_blocks(
            workspace.path().to_str().expect("utf8 path"),
            "watch this".to_string(),
            &["clip.mp4".to_string()],
            &[],
        )
        .await
        .expect("blocks");

    assert!(matches!(
        &blocks[0],
        AgentContentBlock::Text { text } if text == "watch this"
    ));
    assert!(matches!(
        &blocks[1],
        AgentContentBlock::Resource { title, uri }
            if title.as_deref() == Some("clip.mp4") && uri.starts_with("file:")
    ));
}

#[tokio::test]
async fn prompt_blocks_emit_resource_links_for_documents() {
    let workspace = tempfile::tempdir().expect("workspace");
    std::fs::write(workspace.path().join("notes.md"), b"# hi").expect("write");
    std::fs::write(workspace.path().join("report.pdf"), b"%PDF").expect("write");

    let blocks = DefaultConversationHost::default()
        .build_prompt_blocks(
            workspace.path().to_str().expect("utf8 path"),
            "read these".to_string(),
            &["notes.md".to_string(), "report.pdf".to_string()],
            &[],
        )
        .await
        .expect("blocks");

    assert!(matches!(
        &blocks[0],
        AgentContentBlock::Text { text } if text == "read these"
    ));
    assert!(matches!(
        &blocks[1],
        AgentContentBlock::Resource { title, uri }
            if title.as_deref() == Some("notes.md") && uri.starts_with("file:")
    ));
    assert!(matches!(
        &blocks[2],
        AgentContentBlock::Resource { title, uri }
            if title.as_deref() == Some("report.pdf") && uri.starts_with("file:")
    ));
}

#[tokio::test]
async fn prompt_blocks_allow_file_links_and_images_in_linked_directories() {
    let workspace = tempfile::tempdir().expect("workspace");
    let linked = tempfile::tempdir().expect("linked");
    let linked_file = linked.path().join("schema.sql");
    let linked_image = linked.path().join("diagram.png");
    std::fs::write(&linked_file, b"SELECT 1;").expect("write sql");
    std::fs::write(&linked_image, b"\x89PNG\r\n\x1a\n").expect("write png");

    let blocks = DefaultConversationHost::default()
        .build_prompt_blocks_with_additional_directories(
            workspace.path().to_str().expect("utf8 workspace"),
            &[linked.path().to_path_buf()],
            "inspect linked assets".to_string(),
            &[linked_image.to_string_lossy().into_owned()],
            &[agents::ConversationFileRef {
                path: linked_file.to_string_lossy().into_owned(),
                start_line: Some(1),
                end_line: Some(10),
            }],
        )
        .await
        .expect("linked directory assets should be accepted");

    assert_eq!(blocks.len(), 3);
    assert!(matches!(
        &blocks[1],
        AgentContentBlock::Resource { title, uri }
            if title.as_deref() == Some("schema.sql:1-10") && uri.starts_with("file:")
    ));
    assert!(matches!(
        &blocks[2],
        AgentContentBlock::Image { mime_type, data, uri }
            if mime_type == "image/png" && !data.is_empty() && uri.is_some()
    ));
}

#[tokio::test]
async fn prompt_blocks_reject_files_and_images_outside_workspace_and_linked_directories() {
    let workspace = tempfile::tempdir().expect("workspace");
    let linked = tempfile::tempdir().expect("linked");
    let outside = tempfile::tempdir().expect("outside");
    let secret_file = outside.path().join("secret.env");
    let secret_img = outside.path().join("secret.png");
    std::fs::write(&secret_file, b"TOKEN=123").expect("write file");
    std::fs::write(&secret_img, b"fake-png").expect("write img");

    let file_err = DefaultConversationHost::default()
        .build_prompt_blocks_with_additional_directories(
            workspace.path().to_str().expect("utf8 workspace"),
            &[linked.path().to_path_buf()],
            "read secret".to_string(),
            &[],
            &[agents::ConversationFileRef {
                path: secret_file.to_string_lossy().into_owned(),
                start_line: None,
                end_line: None,
            }],
        )
        .await
        .expect_err("outside file must be rejected");
    match file_err {
        ConversationServiceError::BadRequest(msg) => {
            assert!(
                msg.contains("File path must stay inside the workspace or linked projects"),
                "unexpected error message: {msg}"
            );
        }
        other => panic!("expected BadRequest, got {other:?}"),
    }

    let img_err = DefaultConversationHost::default()
        .build_prompt_blocks_with_additional_directories(
            workspace.path().to_str().expect("utf8 workspace"),
            &[linked.path().to_path_buf()],
            String::new(),
            &[secret_img.to_string_lossy().into_owned()],
            &[],
        )
        .await
        .expect_err("outside image must be rejected");
    match img_err {
        ConversationServiceError::BadRequest(msg) => {
            assert!(
                msg.contains("File path must stay inside the workspace or linked projects"),
                "unexpected error message: {msg}"
            );
        }
        other => panic!("expected BadRequest, got {other:?}"),
    }

    // Sibling directory with shared string prefix (e.g. `linked-other` vs `linked`) must also be rejected.
    let base = tempfile::tempdir().expect("base");
    let authorized = base.path().join("proj");
    let sibling = base.path().join("proj-secret");
    std::fs::create_dir_all(&authorized).expect("authorized dir");
    std::fs::create_dir_all(&sibling).expect("sibling dir");
    let sibling_file = sibling.join("private.txt");
    std::fs::write(&sibling_file, b"nope").expect("write sibling");

    let sibling_err = DefaultConversationHost::default()
        .build_prompt_blocks_with_additional_directories(
            workspace.path().to_str().expect("utf8 workspace"),
            &[authorized],
            "read sibling".to_string(),
            &[],
            &[agents::ConversationFileRef {
                path: sibling_file.to_string_lossy().into_owned(),
                start_line: None,
                end_line: None,
            }],
        )
        .await
        .expect_err("sibling prefix directory must be rejected");
    assert!(matches!(
        sibling_err,
        ConversationServiceError::BadRequest(_)
    ));
}
