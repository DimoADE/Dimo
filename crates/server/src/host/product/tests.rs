use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use db::models::scratch::{CreateScratch, ScratchType, UpdateScratch};
use serde_json::{Value, json};

use super::{
    preferences_and_assets::{read_agent_plan_usage, read_binary_asset_bounded},
    records::ScratchWriteArgs,
    workflow_source::enforce_single_unnamed_draft,
    workspace_git::map_push_workspace_error,
};
use crate::{
    domains::{parse, serialize},
    dto::AttentionDismissArgs,
};

#[test]
fn attention_dismiss_rejects_batches_containing_blockers_or_local_notices() {
    let session = uuid::Uuid::new_v4();
    for kind in [
        "PENDING_PERMISSION",
        "PENDING_QUESTION",
        "TURN_COMPLETED",
        "SESSION_NOTICE",
    ] {
        let error = parse::<AttentionDismissArgs>(json!({"items": [
            {"kind": "TURN_FAILED", "sessionId": session, "happenedAtMs": null},
            {"kind": kind, "sessionId": session, "happenedAtMs": 3}
        ]}))
        .unwrap_err();
        assert_eq!(
            error.envelope().code,
            remote_protocol::ErrorCode::BadRequest
        );
    }
}

#[test]
fn attention_dismiss_accepts_interrupted_turns_without_a_timestamp() {
    let session = uuid::Uuid::new_v4();
    let args = parse::<AttentionDismissArgs>(json!({"items": [
        {"kind": "TURN_INTERRUPTED", "sessionId": session, "happenedAtMs": null}
    ]}))
    .unwrap();
    assert_eq!(args.items[0].session_id, session);
    assert_eq!(args.items[0].happened_at_ms, None);
}

#[tokio::test]
async fn unsupported_agent_returns_typed_unavailable_not_null() {
    let value = read_agent_plan_usage(None, json!({ "agentId": "gemini" }))
        .await
        .expect("plan usage");
    assert_eq!(
        value,
        json!({
            "type": "UNAVAILABLE",
            "reason": "UNSUPPORTED_AGENT"
        })
    );
}

#[tokio::test]
async fn payload_wrapped_agent_id_is_accepted() {
    let value = read_agent_plan_usage(None, json!({ "payload": { "agentId": "gemini" } }))
        .await
        .expect("plan usage");
    assert_eq!(value["type"], "UNAVAILABLE");
    assert_ne!(value, Value::Null);
}

#[test]
fn unnamed_draft_directory_keeps_a_single_new_task_file() {
    let dir = std::env::temp_dir().join(format!(
        "dimo-unnamed-draft-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let keep = dir.join("新建任务.dimo-workflow.json");
    let extra = dir.join("other.dimo-workflow.json");
    let named = dir.join("ci-fix.dimo-workflow.json");
    std::fs::write(&keep, r#"{"name":"新建任务"}"#).unwrap();
    std::fs::write(&extra, r#"{"name":"New Task"}"#).unwrap();
    std::fs::write(&named, r#"{"name":"CI 修复"}"#).unwrap();
    enforce_single_unnamed_draft(&dir, &keep, "新建任务");
    assert!(keep.exists());
    assert!(!extra.exists());
    assert!(named.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scratch_update_accepts_frontend_nested_payload_wrapper() {
    let args: ScratchWriteArgs<UpdateScratch> = parse(json!({
        "scratchType": "DRAFT_FOLLOW_UP",
        "id": "11111111-1111-1111-1111-111111111111",
        "payload": {
            "payload": {
                "type": "DRAFT_FOLLOW_UP",
                "data": {
                    "message": "",
                    "images": [],
                    "executor_config": { "executor": "codex" },
                    "queued": false,
                    "config_overrides": {}
                }
            }
        }
    }))
    .expect("frontend update_scratch args");
    assert_eq!(args.scratch_type, ScratchType::DraftFollowUp);
    assert!(matches!(
        args.payload.payload,
        db::models::scratch::ScratchPayload::DraftFollowUp(_)
    ));
}

#[test]
fn scratch_create_accepts_frontend_nested_payload_wrapper() {
    let args: ScratchWriteArgs<CreateScratch> = parse(json!({
        "scratchType": "WORKSPACE_NOTES",
        "id": "11111111-1111-1111-1111-111111111111",
        "payload": {
            "payload": {
                "type": "WORKSPACE_NOTES",
                "data": { "content": "hello" }
            }
        }
    }))
    .expect("frontend create_scratch args");
    assert_eq!(args.scratch_type, ScratchType::WorkspaceNotes);
    assert!(matches!(
        args.payload.payload,
        db::models::scratch::ScratchPayload::WorkspaceNotes(_)
    ));
}

#[test]
fn push_workspace_error_maps_rejected_non_force_to_structured_force_push_required() {
    let err = map_push_workspace_error(
        git::GitServiceError::GitCLI(git::GitCliError::PushRejected("non-fast-forward".into())),
        false,
    );
    assert_eq!(
        err.envelope().details,
        Some(json!({ "type": "force_push_required" }))
    );

    let forced_err = map_push_workspace_error(
        git::GitServiceError::GitCLI(git::GitCliError::PushRejected(
            "rejected even with force".into(),
        )),
        true,
    );
    assert!(forced_err.envelope().details.is_none());
}

#[test]
fn repo_commit_diffs_returns_diff_array_distinct_from_commit_detail() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = git2::Repository::init(dir.path()).expect("init repo");
    let sig = git2::Signature::now("Test", "test@example.com").expect("sig");
    std::fs::write(dir.path().join("base.txt"), "base\n").expect("write base");
    let mut index = repo.index().expect("index");
    index
        .add_path(std::path::Path::new("base.txt"))
        .expect("add base");
    index.write().expect("write index");
    let base_tree_id = index.write_tree().expect("write base tree");
    let base_tree = repo.find_tree(base_tree_id).expect("find base tree");
    let parent_oid = repo
        .commit(Some("HEAD"), &sig, &sig, "Initial commit", &base_tree, &[])
        .expect("initial commit");
    let parent_commit = repo.find_commit(parent_oid).expect("find parent");

    std::fs::write(dir.path().join("hello.txt"), "hello world\n").expect("write file");
    index
        .add_path(std::path::Path::new("hello.txt"))
        .expect("add");
    index.write().expect("write index");
    let tree_id = index.write_tree().expect("write tree");
    let tree = repo.find_tree(tree_id).expect("find tree");
    let commit_oid = repo
        .commit(
            Some("HEAD"),
            &sig,
            &sig,
            "Add hello.txt",
            &tree,
            &[&parent_commit],
        )
        .expect("commit");
    let sha = commit_oid.to_string();

    let git = git::GitService::new();
    let detail = git
        .get_commit_detail(dir.path(), &sha)
        .expect("commit detail");
    let detail_json = serialize(detail).expect("serialize detail");
    assert!(detail_json.is_object());

    let diffs = git
        .get_diffs(
            git::DiffTarget::Commit {
                repo_path: dir.path(),
                commit_sha: &sha,
            },
            None,
        )
        .expect("commit diffs");
    let diffs_json = serialize(diffs).expect("serialize diffs");
    let arr = diffs_json.as_array().expect("diffs must be a JSON array");
    assert_eq!(arr.len(), 1);
}

#[test]
fn pull_result_serializes_non_null_contract() {
    let value = serialize(git::PullResult {
        success: true,
        new_commits: 2,
        error: None,
    })
    .expect("serialize PullResult");
    assert!(value.is_object());
    assert_eq!(value["success"], json!(true));
    assert_eq!(value["new_commits"], json!(2));
    assert_eq!(value["error"], Value::Null);
}

#[tokio::test]
async fn read_binary_asset_bounded_enforces_max_bytes_limit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("sample.png");
    let payload = vec![0x89u8; 64];
    std::fs::write(&file, &payload).expect("write payload");

    let too_large = read_binary_asset_bounded(&file, Some(32))
        .await
        .expect("too_large response");
    assert_eq!(too_large["too_large"], json!(true));
    assert_eq!(too_large["size_bytes"], json!(64));
    assert_eq!(too_large["data_base64"], json!(""));

    let exact = read_binary_asset_bounded(&file, Some(64))
        .await
        .expect("exact limit response");
    assert_eq!(exact["too_large"], json!(false));
    assert_eq!(exact["size_bytes"], json!(64));
    assert_eq!(exact["data_base64"], json!(BASE64.encode(&payload)));

    let within = read_binary_asset_bounded(&file, Some(128))
        .await
        .expect("within limit response");
    assert_eq!(within["too_large"], json!(false));
    assert_eq!(within["size_bytes"], json!(64));
    assert_eq!(within["mime_type"], json!("image/png"));
    assert_eq!(within["data_base64"], json!(BASE64.encode(&payload)));
}
