use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use super::{
    PathArgs, PayloadArgs,
    files::{
        copy_dir, existing_local_file_at, existing_local_path_at, normalize_local_path_input,
        path_is_host_image_cache_file, read_file_truncated_at_path,
    },
    projects::{HostCreateProject, HostRepoTemplates, write_repo_templates},
    repos::RepoBranchArgs,
    sessions::{
        CreateProjectRootSessionArgs, CreateProjectSessionPayload, CreateSessionArgs,
        prepared_session_agent_id,
    },
    terminals::{
        CreateTerminalArgs, SnapshotTerminalArgs, TerminalSessionArgs, decode_terminal_snapshot,
    },
};
use crate::domains::parse;

#[test]
fn create_project_accepts_host_init_templates() {
    let parsed: PayloadArgs<HostCreateProject> = parse(json!({
        "payload": {
            "name": "Demo",
            "init": {
                "parentPath": "/tmp/host",
                "folderName": "demo",
                "templates": { "readme": "# Demo\n", "gitignore": "node_modules/\n" }
            }
        }
    }))
    .expect("init project payload");
    assert!(parsed.payload.repositories.is_empty());
    let init = parsed.payload.init.expect("init");
    assert_eq!(init.parent_path, "/tmp/host");
    assert_eq!(init.folder_name, "demo");
    assert_eq!(
        init.templates.expect("templates").readme.as_deref(),
        Some("# Demo\n")
    );
}

#[test]
fn create_project_still_accepts_existing_repository_payload() {
    let parsed: PayloadArgs<HostCreateProject> = parse(json!({
        "payload": {
            "name": "Existing",
            "repositories": [{
                "display_name": "Existing",
                "git_repo_path": "/tmp/existing"
            }]
        }
    }))
    .expect("existing project payload");
    assert_eq!(parsed.payload.repositories.len(), 1);
    assert!(parsed.payload.init.is_none());
    assert!(parsed.payload.linked_project_ids.is_none());
    assert!(parsed.payload.linked_external_paths.is_none());
}

#[test]
fn create_project_accepts_optional_linked_projects_and_paths() {
    let peer_id = Uuid::new_v4();
    let camel: PayloadArgs<HostCreateProject> = parse(json!({
        "payload": {
            "name": "Frontend",
            "rootPath": "/tmp/frontend",
            "linkedProjectIds": [peer_id],
            "linkedExternalPaths": ["/tmp/shared-lib"]
        }
    }))
    .expect("camelCase linked create payload");
    assert_eq!(camel.payload.linked_project_ids, Some(vec![peer_id]));
    assert_eq!(
        camel.payload.linked_external_paths,
        Some(vec!["/tmp/shared-lib".to_string()])
    );

    let snake: PayloadArgs<HostCreateProject> = parse(json!({
        "payload": {
            "name": "Frontend",
            "root_path": "/tmp/frontend",
            "linked_project_ids": [peer_id],
            "linked_external_paths": ["/tmp/shared-lib"]
        }
    }))
    .expect("legacy root_path still parses while new linked fields require camelCase");
    assert_eq!(snake.payload.root_path.as_deref(), Some("/tmp/frontend"));
    assert_eq!(snake.payload.linked_project_ids, None);
    assert_eq!(snake.payload.linked_external_paths, None);
}

#[test]
fn trash_item_payload_accepts_host_camel_case_path() {
    let parsed: PathArgs = parse(json!({ "path": "/tmp/gone.txt" })).expect("path");
    assert_eq!(parsed.path, "/tmp/gone.txt");
}

#[test]
fn binary_assets_may_read_files_inside_the_host_image_cache() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cache = dir.path().join("images");
    std::fs::create_dir_all(&cache).expect("mkdir");
    let file = cache.join("shot.png");
    std::fs::write(&file, b"png").expect("write");
    assert!(path_is_host_image_cache_file(&file, &cache));
    assert!(!path_is_host_image_cache_file(
        &dir.path().join("other.png"),
        &cache
    ));
}

#[tokio::test]
async fn repo_templates_write_only_selected_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    write_repo_templates(
        dir.path(),
        Some(&HostRepoTemplates {
            readme: Some("# Hi\n".into()),
            gitignore: None,
            license: Some("MIT\n".into()),
        }),
    )
    .await
    .expect("write");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("README.md")).expect("readme"),
        "# Hi\n"
    );
    assert!(!dir.path().join(".gitignore").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("LICENSE")).expect("license"),
        "MIT\n"
    );
}

#[test]
fn create_project_session_payload_accepts_host_camel_case() {
    let parsed: PayloadArgs<CreateProjectSessionPayload> = parse(json!({
        "payload": {
            "projectId": "11111111-1111-1111-1111-111111111111",
            "createWorkspace": true,
            "repos": [{
                "repoId": "22222222-2222-2222-2222-222222222222",
                "targetBranch": "main"
            }]
        }
    }))
    .expect("camelCase create session payload");
    assert_eq!(
        parsed.payload.project_id.to_string(),
        "11111111-1111-1111-1111-111111111111"
    );
    assert_eq!(parsed.payload.create_workspace, Some(true));
    assert_eq!(parsed.payload.repos.as_ref().map(Vec::len), Some(1));
}

#[test]
fn create_project_session_payload_accepts_legacy_snake_case() {
    let parsed: PayloadArgs<CreateProjectSessionPayload> = parse(json!({
        "payload": {
            "project_id": "11111111-1111-1111-1111-111111111111",
            "workspace_id": null,
            "create_workspace": false,
            "repos": [{
                "repo_id": "22222222-2222-2222-2222-222222222222",
                "target_branch": "main"
            }]
        }
    }))
    .expect("snake_case create session payload");
    assert_eq!(
        parsed.payload.project_id.to_string(),
        "11111111-1111-1111-1111-111111111111"
    );
    assert_eq!(parsed.payload.create_workspace, Some(false));
    assert_eq!(parsed.payload.repos.unwrap()[0].target_branch, "main");
    assert_eq!(parsed.payload.mode_override, None);
    assert_eq!(parsed.payload.config_overrides, None);
}

#[test]
fn create_project_session_payload_keeps_the_creation_mode() {
    let camel: PayloadArgs<CreateProjectSessionPayload> = parse(json!({
        "payload": {
            "projectId": "11111111-1111-1111-1111-111111111111",
            "modeOverride": "yolo",
            "configOverrides": { "model": "gemini-4-argon" }
        }
    }))
    .expect("camelCase mode");
    assert_eq!(camel.payload.mode_override.as_deref(), Some("yolo"));
    assert_eq!(
        camel
            .payload
            .config_overrides
            .as_ref()
            .and_then(|values| values.get("model"))
            .map(String::as_str),
        Some("gemini-4-argon")
    );

    let snake: PayloadArgs<CreateProjectSessionPayload> = parse(json!({
        "payload": {
            "project_id": "11111111-1111-1111-1111-111111111111",
            "mode_override": "yolo",
            "config_overrides": { "model": "gemini-4-argon" }
        }
    }))
    .expect("snake_case mode");
    assert_eq!(snake.payload.mode_override.as_deref(), Some("yolo"));
    assert_eq!(
        snake
            .payload
            .config_overrides
            .as_ref()
            .and_then(|values| values.get("model"))
            .map(String::as_str),
        Some("gemini-4-argon")
    );
}

#[test]
fn prepared_sessions_accept_open_registry_agent_ids() {
    let agent_id = prepared_session_agent_id(Some("registry.example-agent")).unwrap();
    assert_eq!(agent_id.as_str(), "registry.example-agent");
}

#[test]
fn prepared_sessions_reject_missing_or_invalid_agent_ids() {
    assert!(prepared_session_agent_id(None).is_err());
}

#[test]
fn repo_branch_args_accept_branch_name_alias() {
    let parsed: RepoBranchArgs = application::decode_command_args(json!({
        "repoId": "11111111-1111-1111-1111-111111111111",
        "branchName": "feat/host"
    }))
    .expect("branchName");
    assert_eq!(parsed.branch, "feat/host");
}

#[test]
fn events_since_unwraps_request() {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct EventsSince {
        conversation_id: String,
        after_sequence: i64,
    }
    let parsed: EventsSince = application::decode_command_args(json!({
        "request": {
            "conversationId": "c-1",
            "afterSequence": 4,
            "limit": 100
        }
    }))
    .expect("request wrap");
    assert_eq!(parsed.conversation_id, "c-1");
    assert_eq!(parsed.after_sequence, 4);
}

#[test]
fn create_terminal_args_accept_frontend_camel_case() {
    let parsed: CreateTerminalArgs = application::decode_command_args(json!({
        "workspaceId": "11111111-1111-1111-1111-111111111111",
        "cols": 120,
        "rows": 32,
        "shell": null,
        "sessionId": "22222222-2222-2222-2222-222222222222"
    }))
    .expect("create terminal args");
    assert_eq!(parsed.cols, Some(120));
    assert_eq!(parsed.rows, Some(32));
    assert_eq!(parsed.shell.as_deref(), None);
    assert_eq!(parsed.initial_command.as_deref(), None);
}

#[test]
fn terminal_snapshot_args_accept_frontend_camel_case() {
    let parsed: TerminalSessionArgs = application::decode_command_args(json!({
        "sessionId": "22222222-2222-2222-2222-222222222222"
    }))
    .expect("terminal snapshot args");
    assert_eq!(
        parsed.session_id.to_string(),
        "22222222-2222-2222-2222-222222222222"
    );
}

#[test]
fn warp_is_an_external_terminal_not_a_pty_shell() {
    let parsed: CreateTerminalArgs = application::decode_command_args(json!({
        "workspaceId": "11111111-1111-1111-1111-111111111111",
        "shell": "warp"
    }))
    .expect("warp shell");
    assert_eq!(parsed.shell.as_deref(), Some("warp"));
}

#[test]
fn prepared_sessions_reject_invalid_agent_display_names() {
    assert!(prepared_session_agent_id(Some("Registry Agent")).is_err());
}

#[tokio::test]
async fn existing_local_path_and_file_allow_non_workspace_local_paths_and_reject_traversal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("outside-workspace.md");
    std::fs::write(&file, b"# Outside workspace").expect("write");

    let resolved_dir = existing_local_path_at(&dir.path().to_string_lossy())
        .await
        .expect("existing local dir");
    assert!(resolved_dir.is_dir());

    let resolved_file = existing_local_file_at(&file.to_string_lossy())
        .await
        .expect("existing local file");
    assert!(resolved_file.is_file());

    // Directory is not a file
    assert!(
        existing_local_file_at(&dir.path().to_string_lossy())
            .await
            .is_err()
    );

    // Missing file reports an explicit File not found message
    let missing = dir.path().join("does-not-exist.md");
    let missing_err = existing_local_path_at(&missing.to_string_lossy())
        .await
        .expect_err("missing local file should error");
    assert!(
        missing_err.to_string().contains("File not found:"),
        "unexpected missing file error: {missing_err}"
    );

    // Relative paths and parent traversal are rejected
    assert!(existing_local_path_at("relative/path").await.is_err());
    let traversal = format!("{}/../outside", dir.path().display());
    assert!(existing_local_path_at(&traversal).await.is_err());
}

#[tokio::test]
async fn existing_local_file_supports_chinese_percent_encoded_file_urls_and_literal_percent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let external_dir = dir.path().join("外部目录");
    std::fs::create_dir_all(&external_dir).expect("create external dir");

    let chinese_file = external_dir.join("测试图片 1.png");
    std::fs::write(&chinese_file, b"\x89PNG\r\n\x1a\n").expect("write chinese png");

    // Direct Chinese path outside any workspace
    let resolved_direct = existing_local_file_at(&chinese_file.to_string_lossy())
        .await
        .expect("direct chinese image path");
    assert!(resolved_direct.is_file());

    // Percent-encoded Chinese path (e.g. from URL/Markdown)
    let encoded_path = format!(
        "{}/%E6%B5%8B%E8%AF%95%E5%9B%BE%E7%89%87%201.png",
        external_dir.to_string_lossy().replace('\\', "/")
    );
    let resolved_encoded = existing_local_file_at(&encoded_path)
        .await
        .expect("percent-encoded chinese image path");
    assert_eq!(resolved_encoded, resolved_direct);

    // file:// URL with percent-encoded Chinese path
    let file_url = url::Url::from_file_path(&chinese_file)
        .expect("file url")
        .to_string();
    let resolved_file_url = existing_local_file_at(&file_url)
        .await
        .expect("file:// url with chinese image");
    assert_eq!(resolved_file_url, resolved_direct);

    // Literal '%' in filename still resolves directly without corruption
    let literal_percent_file = external_dir.join("100%_完成.png");
    std::fs::write(&literal_percent_file, b"\x89PNG\r\n\x1a\n").expect("write percent png");
    let resolved_literal_percent = existing_local_file_at(&literal_percent_file.to_string_lossy())
        .await
        .expect("literal percent chinese image path");
    assert!(resolved_literal_percent.is_file());

    // Percent-encoded traversal is still rejected
    let encoded_traversal = format!(
        "{}/%2e%2e/secret.png",
        external_dir.to_string_lossy().replace('\\', "/")
    );
    assert!(existing_local_file_at(&encoded_traversal).await.is_err());
}

#[test]
fn normalize_local_path_input_handles_multibyte_utf8_across_byte_offset_seven() {
    // Byte offset 7 lands inside the second 3-byte Chinese character '试' (bytes 6..9).
    let win_backslash = "Z:\\测试\\a.md";
    let win_forward = "Z:/测试/a.md";
    let unix_offset = "/a/测试/a.md";
    assert!(!win_backslash.is_char_boundary(7));
    assert!(!win_forward.is_char_boundary(7));
    assert!(!unix_offset.is_char_boundary(7));

    // Byte offset 7 lands on a char boundary.
    let unix_boundary = "/测试/a.md";
    let win_boundary = "Z:\\测\\a.md";
    assert!(unix_boundary.is_char_boundary(7));
    assert!(win_boundary.is_char_boundary(7));

    // Non-ASCII relative path with byte offset 7 inside a char must return Err, never panic.
    let rel_multibyte = "测试中/a.md";
    assert!(!rel_multibyte.is_char_boundary(7));
    assert!(normalize_local_path_input(rel_multibyte).is_err());

    #[cfg(windows)]
    {
        assert_eq!(
            normalize_local_path_input(win_backslash).expect("Z:\\测试\\a.md"),
            std::path::PathBuf::from(win_backslash)
        );
        assert_eq!(
            normalize_local_path_input(win_forward).expect("Z:/测试/a.md"),
            std::path::PathBuf::from(win_forward)
        );
        assert_eq!(
            normalize_local_path_input(win_boundary).expect("Z:\\测\\a.md"),
            std::path::PathBuf::from(win_boundary)
        );
        // Rooted-without-drive POSIX paths are rejected as non-absolute on Windows, without panicking.
        assert!(normalize_local_path_input(unix_offset).is_err());
        assert!(normalize_local_path_input(unix_boundary).is_err());
        assert_eq!(
            normalize_local_path_input("file:///Z:/测试/a.md").expect("file:///Z:/测试/a.md"),
            std::path::PathBuf::from("Z:\\测试\\a.md")
        );
        assert_eq!(
            normalize_local_path_input("FiLe:///Z:/测试/a.md").expect("FiLe:///Z:/测试/a.md"),
            std::path::PathBuf::from("Z:\\测试\\a.md")
        );
    }

    #[cfg(not(windows))]
    {
        assert_eq!(
            normalize_local_path_input(unix_offset).expect("/a/测试/a.md"),
            std::path::PathBuf::from(unix_offset)
        );
        assert_eq!(
            normalize_local_path_input(unix_boundary).expect("/测试/a.md"),
            std::path::PathBuf::from(unix_boundary)
        );
        // Windows drive paths are not absolute on Unix, so they must return Err without panicking.
        assert!(normalize_local_path_input(win_backslash).is_err());
        assert!(normalize_local_path_input(win_forward).is_err());
        assert!(normalize_local_path_input(win_boundary).is_err());
        assert_eq!(
            normalize_local_path_input("file:///Z:/测试/a.md").expect("file:///Z:/测试/a.md"),
            std::path::PathBuf::from("/Z:/测试/a.md")
        );
        assert_eq!(
            normalize_local_path_input("FiLe:///Z:/测试/a.md").expect("FiLe:///Z:/测试/a.md"),
            std::path::PathBuf::from("/Z:/测试/a.md")
        );
    }
}

#[tokio::test]
async fn existing_local_path_at_does_not_panic_when_byte_offset_seven_is_multibyte_utf8() {
    let err = existing_local_path_at("Z:\\测试\\a.md")
        .await
        .expect_err("non-existent path must return Err instead of panicking");
    #[cfg(windows)]
    assert!(
        err.to_string().contains("File not found:")
            || err.to_string().contains("Unable to access path"),
        "unexpected error for Z:\\测试\\a.md: {err}"
    );
    #[cfg(not(windows))]
    assert!(
        err.to_string().contains("only absolute paths are accepted"),
        "unexpected error for Z:\\测试\\a.md on non-Windows: {err}"
    );
}

#[test]
fn create_session_payloads_accept_camel_and_snake_provider_instance_id() {
    let project_payload: CreateProjectSessionPayload = application::decode_command_args(json!({
        "projectId": "11111111-1111-1111-1111-111111111111",
        "executor": "claude_code",
        "providerInstanceId": "work-claude"
    }))
    .expect("camelCase project session payload");
    assert_eq!(
        project_payload.provider_instance_id.as_deref(),
        Some("work-claude")
    );

    let snake_payload: CreateSessionArgs = application::decode_command_args(json!({
        "workspaceId": "11111111-1111-1111-1111-111111111111",
        "executor": "codex",
        "provider_instance_id": "local"
    }))
    .expect("snake_case session args");
    assert_eq!(snake_payload.provider_instance_id.as_deref(), Some("local"));

    let root_payload: CreateProjectRootSessionArgs = application::decode_command_args(json!({
        "projectId": "11111111-1111-1111-1111-111111111111",
        "providerInstanceId": "team-codex"
    }))
    .expect("root session args");
    assert_eq!(
        root_payload.provider_instance_id.as_deref(),
        Some("team-codex")
    );
}

#[tokio::test]
async fn read_file_truncated_streams_bounded_prefix_and_reports_total_length() {
    let dir = tempfile::tempdir().expect("tempdir");
    let large = dir.path().join("large.log");
    let payload = "a".repeat(2 * 1024 * 1024);
    std::fs::write(&large, &payload).expect("write large file");

    let truncated = read_file_truncated_at_path(&large, 1024)
        .await
        .expect("truncated read");
    assert_eq!(truncated["truncated"], json!(true));
    assert_eq!(truncated["content"].as_str().map(str::len), Some(1024));
    assert_eq!(truncated["byteLength"], json!(2 * 1024 * 1024));

    let small = dir.path().join("small.txt");
    std::fs::write(&small, "hello world").expect("write small file");
    let full = read_file_truncated_at_path(&small, 1024)
        .await
        .expect("full read");
    assert_eq!(full["truncated"], json!(false));
    assert_eq!(full["content"], json!("hello world"));
    assert_eq!(full["byteLength"], json!(11));

    let binary = dir.path().join("bin.dat");
    std::fs::write(&binary, b"abc\0def").expect("write binary");
    assert!(read_file_truncated_at_path(&binary, 1024).await.is_err());
}

#[test]
fn copy_dir_skips_symlink_and_junction_cycles() {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = dir.path().join("src");
    let nested = src.join("nested");
    let dest = dir.path().join("dest");
    std::fs::create_dir_all(&nested).expect("create nested");
    std::fs::write(src.join("root.txt"), "root").expect("write root");
    std::fs::write(nested.join("inner.txt"), "inner").expect("write inner");

    let loop_link = nested.join("loop");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&src, &loop_link).expect("create dir symlink loop");
    }
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&loop_link)
            .arg(&src)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("spawn mklink /J");
        assert!(status.success(), "mklink /J must succeed");
    }

    let copy_result = copy_dir(&src, &dest);

    // Remove junction/symlink before TempDir cleanup on Windows.
    #[cfg(windows)]
    {
        let _ = std::fs::remove_dir(&loop_link);
    }
    #[cfg(unix)]
    {
        let _ = std::fs::remove_file(&loop_link);
    }

    copy_result.expect("copy_dir must not infinite-loop on symlink/junction cycle");
    assert_eq!(
        std::fs::read_to_string(dest.join("root.txt")).expect("copied root"),
        "root"
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("nested").join("inner.txt")).expect("copied inner"),
        "inner"
    );
    assert!(
        !dest.join("nested").join("loop").exists(),
        "symlink/junction cycle entry must not be recursively copied"
    );
}

#[test]
fn snapshot_terminal_args_and_decoder_strip_ansi_slice_lines_and_redact_secrets() {
    use base64::{Engine, engine::general_purpose::STANDARD as BASE64};

    let sid = Uuid::new_v4();
    let raw_args: SnapshotTerminalArgs = parse(json!({ "sessionId": sid })).expect("raw args");
    assert_eq!(raw_args.session_id, sid);
    assert_eq!(raw_args.lines, None);
    assert_eq!(raw_args.decode, None);

    let cli_args: SnapshotTerminalArgs =
        parse(json!({ "sessionId": sid, "lines": 2, "decode": true })).expect("cli args");
    assert_eq!(cli_args.lines, Some(2));
    assert_eq!(cli_args.decode, Some(true));

    let raw_pty = "\u{1b}[32mline-1\u{1b}[0m\r\nline-2\r\nexport TOKEN=ghp_1234567890abcdefghijklmnop1234567890\r\n\u{1b}]0;title\u{7}line-4\r\n";
    let snapshot = agents::HostTerminalSnapshot {
        data: BASE64.encode(raw_pty.as_bytes()),
        seq: 42,
        alive: true,
    };

    let decoded = decode_terminal_snapshot(sid, &snapshot, 2);
    assert_eq!(decoded["terminalId"], sid.to_string());
    assert_eq!(decoded["alive"], true);
    assert_eq!(decoded["seq"], 42);
    assert_eq!(decoded["totalLines"], 4);
    assert_eq!(decoded["linesReturned"], 2);
    assert_eq!(decoded["truncated"], true);
    let excerpt = decoded["excerpt"].as_str().expect("excerpt string");
    assert!(!excerpt.contains("line-1"));
    assert!(!excerpt.contains("line-2"));
    assert!(!excerpt.contains("\u{1b}"));
    assert!(!excerpt.contains("ghp_1234567890"));
    assert!(excerpt.contains("line-4"));
}
