use std::sync::Arc;

use serde_json::json;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::HostCapabilityBroker;
use crate::{
    CapabilityBroker, ExternalProcessPreviewHost, PluginControlPlane, SqlitePluginRegistry,
};

async fn sqlite_broker() -> HostCapabilityBroker {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(":memory:"))
        .await
        .expect("memory sqlite pool");
    let control_plane = Arc::new(PluginControlPlane::new(Arc::new(
        SqlitePluginRegistry::new(pool),
    )));
    let previews = Arc::new(ExternalProcessPreviewHost::new(control_plane.clone()));
    HostCapabilityBroker::new(control_plane, previews)
}

#[tokio::test]
async fn storage_kv_persists_to_sqlite_and_isolates_plugins() {
    let broker = sqlite_broker().await;

    let missing = broker
        .call(
            "dimo.git",
            1,
            "storage",
            "kv.get",
            json!({ "key": "branch" }),
        )
        .await
        .expect("kv.get missing");
    assert_eq!(missing, serde_json::Value::Null);

    let stored = broker
        .call(
            "dimo.git",
            1,
            "storage",
            "kv.put",
            json!({ "key": "branch", "value": { "name": "main", "dirty": false } }),
        )
        .await
        .expect("kv.put");
    assert_eq!(stored, json!({ "name": "main", "dirty": false }));

    broker
        .call(
            "dimo.git",
            1,
            "storage",
            "kv.put",
            json!({ "key": "stash.0", "value": "wip" }),
        )
        .await
        .expect("kv.put stash");

    broker
        .call(
            "dimo.other",
            1,
            "storage",
            "kv.put",
            json!({ "key": "branch", "value": "other-branch" }),
        )
        .await
        .expect("kv.put other");

    let read_back = broker
        .call(
            "dimo.git",
            1,
            "storage",
            "kv.get",
            json!({ "key": "branch" }),
        )
        .await
        .expect("kv.get");
    assert_eq!(read_back, json!({ "name": "main", "dirty": false }));

    let listed = broker
        .call(
            "dimo.git",
            1,
            "storage",
            "kv.list",
            json!({ "prefix": "stash." }),
        )
        .await
        .expect("kv.list prefix");
    assert_eq!(listed, json!(["stash.0"]));

    broker
        .call(
            "dimo.git",
            1,
            "storage",
            "kv.delete",
            json!({ "key": "branch" }),
        )
        .await
        .expect("kv.delete");
    let after_delete = broker
        .call(
            "dimo.git",
            1,
            "storage",
            "kv.get",
            json!({ "key": "branch" }),
        )
        .await
        .expect("kv.get after delete");
    assert_eq!(after_delete, serde_json::Value::Null);

    let other_intact = broker
        .call(
            "dimo.other",
            1,
            "storage",
            "kv.get",
            json!({ "key": "branch" }),
        )
        .await
        .expect("other plugin kv intact");
    assert_eq!(other_intact, json!("other-branch"));
}

#[tokio::test]
async fn network_fetch_executes_http_requests_through_host() {
    let broker = sqlite_broker().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut buf = [0u8; 512];
        let _ = stream.read(&mut buf).await;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 15\r\nconnection: close\r\n\r\n{\"hello\":\"ok!\"}",
            )
            .await
            .expect("write");
        let _ = stream.shutdown().await;
    });

    let response = broker
        .call(
            "dimo.git",
            1,
            "network",
            "fetch",
            json!({
                "url": format!("http://{addr}/test"),
                "method": "POST",
                "headers": { "x-plugin": "dimo.git" },
                "body": { "ping": true }
            }),
        )
        .await
        .expect("network.fetch");

    assert_eq!(response["status"], 200);
    assert_eq!(response["ok"], true);
    assert_eq!(response["body"], "{\"hello\":\"ok!\"}");
    assert_eq!(response["bodyText"], "{\"hello\":\"ok!\"}");
    assert!(response["bodyBase64"].as_str().is_some());
    server.await.expect("server task");
}

#[test]
fn network_body_base64_policy_avoids_triple_copy_on_large_text() {
    assert!(super::network::include_network_body_base64(false, true, 15));
    assert!(super::network::include_network_body_base64(
        false,
        true,
        super::network::NETWORK_BODY_BASE64_ALWAYS_BELOW - 1
    ));
    assert!(!super::network::include_network_body_base64(
        false,
        true,
        super::network::NETWORK_BODY_BASE64_ALWAYS_BELOW
    ));
    assert!(!super::network::include_network_body_base64(
        false,
        true,
        9 * 1024 * 1024
    ));
    assert!(super::network::include_network_body_base64(
        true,
        true,
        9 * 1024 * 1024
    ));
    assert!(super::network::include_network_body_base64(
        false,
        false,
        9 * 1024 * 1024
    ));
}

#[tokio::test]
async fn network_fetch_rejects_content_length_over_limit() {
    let broker = sqlite_broker().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let too_large = super::network::NETWORK_RESPONSE_MAX_BYTES as u64 + 1;
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut buf = [0u8; 512];
        let _ = stream.read(&mut buf).await;
        let header =
            format!("HTTP/1.1 200 OK\r\nContent-Length: {too_large}\r\nConnection: close\r\n\r\n");
        stream.write_all(header.as_bytes()).await.expect("write");
        let _ = stream.shutdown().await;
    });

    let error = broker
        .call(
            "dimo.git",
            1,
            "network",
            "fetch",
            json!({ "url": format!("http://{addr}/big") }),
        )
        .await
        .expect_err("oversize Content-Length must be rejected");
    assert_eq!(error.code(), "network_response_too_large");
    let _ = server.await;
}

#[tokio::test]
async fn network_fetch_aborts_streamed_body_over_limit() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf).await;
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            )
            .await
            .expect("headers");
        for _ in 0..8 {
            stream
                .write_all(b"20\r\nxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r\n")
                .await
                .expect("chunk");
        }
        stream.write_all(b"0\r\n\r\n").await.expect("end");
        let _ = stream.shutdown().await;
    });

    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = reqwest::Client::new();
    let error = super::network::execute_network_fetch_limited(
        &client,
        json!({ "url": format!("http://{addr}/stream") }),
        64,
    )
    .await
    .expect_err("streamed body over the limit must abort");
    assert_eq!(error.code(), "network_response_too_large");
    let _ = server.await;
}

#[tokio::test]
async fn exec_without_grant_is_denied() {
    let broker = sqlite_broker().await;
    for op in ["run", "spawn", "status", "kill"] {
        let err = broker
            .call(
                "dimo.ungranted-exec",
                1,
                "exec",
                op,
                json!({ "program": "echo", "processId": "p1" }),
            )
            .await
            .expect_err("ungranted exec must be denied");
        assert_eq!(err.code(), "exec_permission_denied");
    }
}

#[tokio::test]
async fn exec_spawn_reaps_exited_processes_and_enforces_concurrency_limit() {
    let broker = sqlite_broker().await;
    let plugin = "dimo.exec-limit";
    broker
        .grant_capability(plugin, crate::HostCapabilityGrant::new("exec", json!({})))
        .await;
    broker
        .grant_capability(
            "dimo.other-exec",
            crate::HostCapabilityGrant::new("exec", json!({})),
        )
        .await;
    let (program, short_args, long_args): (&str, Vec<&str>, Vec<&str>) = if cfg!(windows) {
        (
            "cmd",
            vec!["/C", "exit", "0"],
            vec!["/C", "ping", "-n", "30", "127.0.0.1"],
        )
    } else {
        ("sh", vec!["-c", "exit 0"], vec!["-c", "sleep 30"])
    };

    for _ in 0..super::exec::MAX_SPAWNED_PROCESSES_PER_PLUGIN {
        broker
            .call(
                plugin,
                1,
                "exec",
                "spawn",
                json!({ "program": program, "args": short_args }),
            )
            .await
            .expect("short-lived spawn");
    }

    let mut running = 0usize;
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(5);
    while running < super::exec::MAX_SPAWNED_PROCESSES_PER_PLUGIN {
        match broker
            .call(
                plugin,
                1,
                "exec",
                "spawn",
                json!({ "program": program, "args": long_args }),
            )
            .await
        {
            Ok(_) => running += 1,
            Err(error) if error.code() == "exec_limit_exceeded" => {
                if tokio::time::Instant::now() >= deadline {
                    panic!("short-lived processes were not reaped before spawn limit");
                }
                tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
            }
            Err(error) => panic!("unexpected spawn error: {error}"),
        }
    }

    let exceeded = broker
        .call(
            plugin,
            1,
            "exec",
            "spawn",
            json!({ "program": program, "args": long_args }),
        )
        .await
        .expect_err("17th concurrent process must be rejected");
    assert_eq!(exceeded.code(), "exec_limit_exceeded");

    broker
        .call(
            "dimo.other-exec",
            1,
            "exec",
            "spawn",
            json!({ "program": program, "args": long_args }),
        )
        .await
        .expect("limit is per plugin");

    broker
        .call(plugin, 1, "exec", "kill", json!({}))
        .await
        .expect("kill plugin processes");
    broker
        .call("dimo.other-exec", 1, "exec", "kill", json!({}))
        .await
        .expect("kill other plugin processes");
}

#[tokio::test]
async fn exec_run_and_notify_toast_execute_through_host_broker() {
    let broker = sqlite_broker().await;
    broker
        .grant_capability(
            "dimo.git",
            crate::HostCapabilityGrant::new("exec", json!({})),
        )
        .await;

    let toast = broker
        .call(
            "dimo.git",
            1,
            "app",
            "notify.toast",
            json!({
                "title": "Git Ready",
                "message": "Repository initialized",
                "variant": "success"
            }),
        )
        .await
        .expect("app.notify.toast");
    assert_eq!(toast["notified"], true);
    assert_eq!(toast["title"], "Git Ready");

    let (program, args) = if cfg!(windows) {
        ("cmd", vec!["/C", "echo", "hello-exec"])
    } else {
        ("sh", vec!["-c", "echo hello-exec"])
    };

    let exec_res = broker
        .call(
            "dimo.git",
            1,
            "exec",
            "run",
            json!({
                "program": program,
                "args": args,
            }),
        )
        .await
        .expect("exec.run");
    assert_eq!(exec_res["success"], true);
    assert!(
        exec_res["stdout"]
            .as_str()
            .unwrap_or_default()
            .contains("hello-exec")
    );
}

#[tokio::test]
async fn files_capabilities_enforce_roots_prevent_traversal_and_respect_limits() {
    use base64::Engine as _;

    let broker = sqlite_broker().await;
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace_dir = temp.path().join("workspace");
    let outside_dir = temp.path().join("outside");
    std::fs::create_dir_all(&workspace_dir).expect("create workspace");
    std::fs::create_dir_all(&outside_dir).expect("create outside");
    let outside_file = outside_dir.join("secret.txt");
    std::fs::write(&outside_file, "classified").expect("write outside");

    // Without any grant, files.* must fail closed with files_root_denied
    let denied = broker
        .call(
            "dimo.files-test",
            1,
            "files",
            "read",
            json!({ "path": "notes.txt" }),
        )
        .await
        .expect_err("ungranted plugin must be denied");
    assert_eq!(denied.code(), "files_root_denied");

    broker
        .grant_capability(
            "dimo.files-test",
            crate::HostCapabilityGrant::new(
                "files.*",
                json!({
                    "workspace_root": workspace_dir.to_string_lossy(),
                    "max_request_bytes": 256,
                }),
            ),
        )
        .await;

    // 1. Atomic write with automatic parent directory creation
    let write_res = broker
        .call(
            "dimo.files-test",
            1,
            "files",
            "write",
            json!({
                "path": "nested/dir/hello.txt",
                "content": "hello world",
                "encoding": "utf8",
            }),
        )
        .await
        .expect("files.write utf8");
    assert_eq!(write_res["bytesWritten"], 11);

    // 2. Read back as utf8 and base64
    let read_utf8 = broker
        .call(
            "dimo.files-test",
            1,
            "files",
            "read",
            json!({
                "path": "nested/dir/hello.txt",
                "encoding": "utf8",
            }),
        )
        .await
        .expect("files.read utf8");
    assert_eq!(read_utf8["content"], "hello world");
    assert_eq!(read_utf8["size"], 11);

    let read_b64 = broker
        .call(
            "dimo.files-test",
            1,
            "files",
            "read",
            json!({
                "path": "nested/dir/hello.txt",
                "encoding": "base64",
            }),
        )
        .await
        .expect("files.read base64");
    assert_eq!(
        read_b64["content"],
        base64::engine::general_purpose::STANDARD.encode(b"hello world")
    );

    // 3. Stat file and directory
    let stat_res = broker
        .call(
            "dimo.files-test",
            1,
            "files",
            "stat",
            json!({ "path": "nested/dir/hello.txt" }),
        )
        .await
        .expect("files.stat");
    assert_eq!(stat_res["size"], 11);
    assert_eq!(stat_res["is_file"], true);
    assert_eq!(stat_res["is_dir"], false);
    assert!(stat_res["modified_at_ms"].as_u64().unwrap_or(0) > 0);

    // 4. List directory
    let list_res = broker
        .call(
            "dimo.files-test",
            1,
            "files",
            "list",
            json!({ "path": "nested/dir" }),
        )
        .await
        .expect("files.list");
    let entries = list_res["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "hello.txt");
    assert_eq!(entries[0]["is_file"], true);

    // 5. Reject `..` path traversal
    let traversal_err = broker
        .call(
            "dimo.files-test",
            1,
            "files",
            "read",
            json!({ "path": "../outside/secret.txt" }),
        )
        .await
        .expect_err("path traversal must be blocked");
    assert_eq!(traversal_err.code(), "files_root_denied");

    // 6. Reject absolute path outside authorized root
    let outside_err = broker
        .call(
            "dimo.files-test",
            1,
            "files",
            "read",
            json!({ "path": outside_file.to_string_lossy() }),
        )
        .await
        .expect_err("outside root must be blocked");
    assert_eq!(outside_err.code(), "files_root_denied");

    // 7. Enforce GrantLimits.max_request_bytes
    let oversized = "x".repeat(512);
    let limit_err = broker
        .call(
            "dimo.files-test",
            1,
            "files",
            "write",
            json!({
                "path": "nested/oversized.txt",
                "content": oversized,
            }),
        )
        .await
        .expect_err("oversized write must be rejected");
    assert_eq!(limit_err.code(), "files_limit_exceeded");
}

#[tokio::test]
async fn secrets_capabilities_isolate_namespaces_persist_and_redact_audit_logs() {
    let broker = sqlite_broker().await;
    let super_secret = "sk-live-998877665544332211-top-secret-value";

    // Initially absent
    let initial = broker
        .call(
            "dimo.plugin-a",
            1,
            "secrets",
            "get",
            json!({ "key": "openai_api_key" }),
        )
        .await
        .expect("secrets.get initial");
    assert_eq!(initial, json!({ "present": false, "value": null }));

    // Store secret for plugin-a
    let put_res = broker
        .call(
            "dimo.plugin-a",
            1,
            "secrets",
            "put",
            json!({
                "key": "openai_api_key",
                "value": super_secret,
            }),
        )
        .await
        .expect("secrets.put");
    assert_eq!(put_res, json!({ "present": true }));

    // Read back from plugin-a
    let get_a = broker
        .call(
            "dimo.plugin-a",
            1,
            "secrets",
            "get",
            json!({ "key": "openai_api_key" }),
        )
        .await
        .expect("secrets.get plugin-a");
    assert_eq!(
        get_a,
        json!({
            "present": true,
            "value": super_secret,
        })
    );

    // Cross-plugin isolation: plugin-b cannot read plugin-a's secret
    let get_b = broker
        .call(
            "dimo.plugin-b",
            1,
            "secrets",
            "get",
            json!({ "key": "openai_api_key" }),
        )
        .await
        .expect("secrets.get plugin-b");
    assert_eq!(get_b, json!({ "present": false, "value": null }));

    // Verify audit logs recorded the secret key and outcome, but NEVER the plaintext secret value
    let audits = broker
        .plugins
        .audit_events("dimo.plugin-a")
        .await
        .expect("list audit");
    assert!(!audits.is_empty());
    for entry in &audits {
        let serialized = serde_json::to_string(&entry.evidence).expect("serialize evidence");
        assert!(
            !serialized.contains(super_secret),
            "Audit entry leaked plaintext secret: {serialized}"
        );
        assert_eq!(entry.evidence["secretKey"], "openai_api_key");
    }

    // Delete secret
    let delete_res = broker
        .call(
            "dimo.plugin-a",
            1,
            "secrets",
            "delete",
            json!({ "key": "openai_api_key" }),
        )
        .await
        .expect("secrets.delete");
    assert_eq!(delete_res, json!({ "present": false, "deleted": true }));

    let after_delete = broker
        .call(
            "dimo.plugin-a",
            1,
            "secrets",
            "get",
            json!({ "key": "openai_api_key" }),
        )
        .await
        .expect("secrets.get after delete");
    assert_eq!(after_delete, json!({ "present": false, "value": null }));
}

#[tokio::test]
async fn events_subscribe_and_ack_track_monotonic_cursors_and_topic_filters() {
    let broker = sqlite_broker().await;

    let initial = broker
        .call("dimo.git", 1, "events", "subscribe", json!({}))
        .await
        .expect("initial subscribe");
    assert_eq!(initial["cursor"], 0);
    assert_eq!(initial["events"], json!([]));

    let c1 = broker
        .publish_event("git", "branch.changed", &json!({ "branch": "main" }))
        .await
        .expect("publish 1");
    let c2 = broker
        .publish_event("workspace", "file.saved", &json!({ "path": "src/lib.rs" }))
        .await
        .expect("publish 2");
    let c3 = broker
        .publish_event("git", "commit.created", &json!({ "sha": "abc1234" }))
        .await
        .expect("publish 3");
    assert_eq!((c1, c2, c3), (1, 2, 3));

    // Filter by topic = "git"
    let git_batch = broker
        .call(
            "dimo.git",
            1,
            "events",
            "subscribe",
            json!({ "topic": "git" }),
        )
        .await
        .expect("subscribe git topic");
    assert_eq!(git_batch["cursor"], 3);
    let events = git_batch["events"].as_array().expect("events array");
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["cursor"], 1);
    assert_eq!(events[0]["eventType"], "branch.changed");
    assert_eq!(events[1]["cursor"], 3);
    assert_eq!(events[1]["eventType"], "commit.created");

    // Ack cursor 1 on topic "git"
    let ack_res = broker
        .call(
            "dimo.git",
            1,
            "events",
            "ack",
            json!({ "topic": "git", "cursor": 1 }),
        )
        .await
        .expect("ack cursor 1");
    assert_eq!(ack_res["cursor"], 1);

    // Subsequent subscribe for topic "git" without explicit cursor resumes after acked cursor 1
    let next_batch = broker
        .call(
            "dimo.git",
            1,
            "events",
            "subscribe",
            json!({ "topic": "git" }),
        )
        .await
        .expect("subscribe after ack");
    let next_events = next_batch["events"].as_array().expect("next events");
    assert_eq!(next_events.len(), 1);
    assert_eq!(next_events[0]["cursor"], 3);
    assert_eq!(next_batch["ackedCursor"], 1);
}

#[tokio::test]
async fn agent_invoke_enforces_grants_visibility_and_dispatches_handlers() {
    let broker = sqlite_broker().await;

    broker
        .register_agent_handler_fn(
            "code.summarize",
            Some(vec!["dimo.authorized".to_owned()]),
            |caller, handler_id, input| async move {
                Ok(json!({
                    "caller": caller,
                    "handler": handler_id,
                    "echo": input,
                }))
            },
        )
        .await;

    // 1. Plugin without `agent.invoke` grant gets permission_denied
    let ungranted = broker
        .call(
            "dimo.authorized",
            1,
            "agent",
            "invoke",
            json!({
                "handler": "code.summarize",
                "input": { "file": "main.rs" },
            }),
        )
        .await
        .expect_err("missing grant must fail");
    assert_eq!(ungranted.code(), "permission_denied");

    // Grant `agent.invoke` to both `dimo.authorized` and `dimo.other`
    for plugin_id in ["dimo.authorized", "dimo.other"] {
        broker
            .grant_capability(
                plugin_id,
                crate::HostCapabilityGrant::new("agent.invoke", json!({ "handlers": ["code.*"] })),
            )
            .await;
    }

    // 2. Authorized + visible plugin succeeds
    let ok_res = broker
        .call(
            "dimo.authorized",
            1,
            "agent",
            "invoke",
            json!({
                "handler": "code.summarize",
                "input": { "file": "main.rs" },
            }),
        )
        .await
        .expect("authorized agent.invoke");
    assert_eq!(ok_res["caller"], "dimo.authorized");
    assert_eq!(ok_res["handler"], "code.summarize");
    assert_eq!(ok_res["echo"], json!({ "file": "main.rs" }));

    // 3. Granted plugin that is not in handler's visibility list gets handler_not_visible
    let invisible = broker
        .call(
            "dimo.other",
            1,
            "agent",
            "invoke",
            json!({
                "handler": "code.summarize",
                "input": { "file": "main.rs" },
            }),
        )
        .await
        .expect_err("invisible handler must fail");
    assert_eq!(invisible.code(), "handler_not_visible");
}

#[tokio::test]
async fn dynamic_plugin_command_router_validates_active_generation_and_dispatches_handler() {
    let control_plane = Arc::new(PluginControlPlane::new(Arc::new(
        crate::InMemoryPluginRegistry::default(),
    )));
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(temp.path().join("README.md"), "# Dynamic Command Test").expect("readme");
    let mut package = crate::PluginPackage::for_test(
        "dimo.dynamic-test",
        "Dynamic Command Test",
        "1.0.0",
        crate::PluginSourceKind::Snapshot,
        temp.path(),
    );
    package.invocations.push(crate::InvocationDefinition {
        id: "ping".to_owned(),
        label: "Ping".to_owned(),
        prompt: "Ping".to_owned(),
        skill: None,
        required_skills: Vec::new(),
        required_runtimes: Vec::new(),
        handler: Some("ping".to_owned()),
        artifact_intent: None,
        kind: crate::InvocationKind::Command,
    });
    control_plane
        .import(package, crate::ConflictDecision::Replace)
        .await
        .expect("import plugin");

    control_plane
        .register_command_fn(
            "dimo.dynamic-test",
            "ping",
            |plugin_id, command, input| async move {
                Ok(json!({
                    "pluginId": plugin_id,
                    "command": command,
                    "pong": input,
                }))
            },
        )
        .expect("register command handler");

    // While disabled / no active generation, invoking must fail with plugin_not_active
    let inactive_err = control_plane
        .invoke_plugin_command("dimo.dynamic-test", "ping", json!({ "seq": 1 }))
        .await
        .expect_err("inactive plugin command must fail");
    assert_eq!(inactive_err.code(), "plugin_not_active");

    // Enable plugin so it publishes an active generation
    control_plane
        .set_enabled("dimo.dynamic-test", true)
        .await
        .expect("enable plugin");

    // Resolve `<plugin_id>.<command_name>` dynamically
    let resolved = control_plane
        .resolve_dynamic_command_target("dimo.dynamic-test.ping")
        .await
        .expect("resolve dynamic command")
        .expect("matched target");
    assert_eq!(
        resolved,
        ("dimo.dynamic-test".to_owned(), "ping".to_owned())
    );

    let result = control_plane
        .invoke_plugin_command(&resolved.0, &resolved.1, json!({ "seq": 42 }))
        .await
        .expect("invoke active plugin command");
    assert_eq!(
        result,
        json!({
            "pluginId": "dimo.dynamic-test",
            "command": "ping",
            "pong": { "seq": 42 },
        })
    );
}

#[tokio::test]
async fn dynamic_plugin_command_router_forwards_to_active_worker_slot() {
    let Some(node) = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|directory| directory.join(if cfg!(windows) { "node.exe" } else { "node" }))
            .find(|candidate| candidate.is_file())
    }) else {
        return;
    };
    let control_plane = Arc::new(PluginControlPlane::new(Arc::new(
        crate::InMemoryPluginRegistry::default(),
    )));
    let previews = Arc::new(ExternalProcessPreviewHost::new(control_plane.clone()));
    let broker = Arc::new(HostCapabilityBroker::new(control_plane.clone(), previews));
    let temp = tempfile::tempdir().expect("tempdir");
    std::fs::write(
        temp.path().join("worker.mjs"),
        r#"import{createInterface}from'node:readline';for await(const l of createInterface({input:process.stdin})){const m=JSON.parse(l);const result=m.method==='initialize'?{protocolVersion:'1.1',sdkVersion:'1.0.0',registrations:['rpc.echo'],requestedFeatures:[]}:m.method==='activate'?{handlers:['rpc.echo']}:m.method==='invoke'?{slotHandled:true,handler:m.params?.handler,echo:m.params?.input}:null;console.log(JSON.stringify({id:m.id,ok:true,result}));}"#,
    )
    .expect("write worker.mjs");

    let mut package = crate::PluginPackage::for_test(
        "dimo.worker-rpc",
        "Worker RPC Test",
        "1.0.0",
        crate::PluginSourceKind::DeveloperLink,
        temp.path(),
    );
    package.entrypoints.worker = Some("worker.mjs".to_owned());
    package.invocations.push(crate::InvocationDefinition {
        id: "rpc.echo".to_owned(),
        label: "Echo".to_owned(),
        prompt: "Echo".to_owned(),
        skill: None,
        required_skills: Vec::new(),
        required_runtimes: Vec::new(),
        handler: Some("rpc.echo".to_owned()),
        artifact_intent: None,
        kind: crate::InvocationKind::Command,
    });

    control_plane
        .import(package, crate::ConflictDecision::Replace)
        .await
        .expect("import worker plugin");
    control_plane
        .activate_and_enable(&node, "dimo.worker-rpc", &[], broker.clone())
        .await
        .expect("activate worker plugin");

    let resolved = control_plane
        .resolve_dynamic_command_target("dimo.worker-rpc.rpc.echo")
        .await
        .expect("resolve worker command")
        .expect("matched worker target");
    assert_eq!(
        resolved,
        ("dimo.worker-rpc".to_owned(), "rpc.echo".to_owned())
    );

    let response = control_plane
        .invoke_plugin_command(&resolved.0, &resolved.1, json!({ "hello": "worker" }))
        .await
        .expect("invoke worker slot command");
    assert_eq!(response["slotHandled"], true);
    assert_eq!(response["handler"], "rpc.echo");
    assert_eq!(response["echo"], json!({ "hello": "worker" }));

    control_plane
        .deactivate_worker("dimo.worker-rpc")
        .await
        .expect("deactivate worker");
}

#[tokio::test]
async fn broker_enforces_fine_grained_grants_env_isolation_and_url_path_boundaries() {
    let broker = sqlite_broker().await;

    let temp = tempfile::tempdir().expect("tempdir");
    let allowed_dir = temp.path().join("user");
    let sibling_dir = temp.path().join("user2");
    std::fs::create_dir_all(&allowed_dir).expect("create allowed dir");
    std::fs::create_dir_all(&sibling_dir).expect("create sibling dir");
    std::fs::write(allowed_dir.join("hello.txt"), "allowed-content").expect("write allowed");
    std::fs::write(sibling_dir.join("secret.txt"), "sibling-secret").expect("write sibling");

    let manifest = crate::PermissionManifest {
        net_fetch: vec!["https://api.example.com".to_owned()],
        net_websocket: vec!["wss://realtime.example.com".to_owned()],
        fs_read: vec![allowed_dir.clone()],
        fs_write: Vec::new(),
        env_read: vec!["PATH".to_owned()],
        secret_keep: Vec::new(),
        storage_kv: true,
    };
    for grant in manifest.to_capability_grants() {
        broker.grant_capability("dimo.grants-guard", grant).await;
    }

    // 1. fs.read allows reading inside `allowed_dir`, denies writing, denies sibling `user2`, and denies `..`
    let read_ok = broker
        .call(
            "dimo.grants-guard",
            1,
            "files",
            "read",
            json!({ "path": allowed_dir.join("hello.txt").to_string_lossy() }),
        )
        .await
        .expect("fs.read inside allowed_dir");
    assert_eq!(read_ok["content"], "allowed-content");

    let write_denied = broker
        .call(
            "dimo.grants-guard",
            1,
            "files",
            "write",
            json!({
                "path": allowed_dir.join("out.txt").to_string_lossy(),
                "content": "nope"
            }),
        )
        .await
        .expect_err("fs.read must not grant fs.write");
    assert_eq!(write_denied.code(), "files_root_denied");

    let sibling_denied = broker
        .call(
            "dimo.grants-guard",
            1,
            "files",
            "read",
            json!({ "path": sibling_dir.join("secret.txt").to_string_lossy() }),
        )
        .await
        .expect_err("sibling dir /user2 must not match /user");
    assert_eq!(sibling_denied.code(), "files_root_denied");

    let traversal_denied = broker
        .call(
            "dimo.grants-guard",
            1,
            "files",
            "read",
            json!({
                "path": format!("{}/../user2/secret.txt", allowed_dir.to_string_lossy())
            }),
        )
        .await
        .expect_err("parent traversal `..` must be rejected immediately");
    assert_eq!(traversal_denied.code(), "files_root_denied");
    assert!(traversal_denied.message().contains("`..`"));

    // 2. net.fetch rejects `@` userinfo, blocks SSRF metadata IPs, and enforces host allowlist
    let deceptive_err = broker
        .call(
            "dimo.grants-guard",
            1,
            "network",
            "fetch",
            json!({ "url": "https://api.example.com@evil.com/steal" }),
        )
        .await
        .expect_err("deceptive @ url must fail");
    assert_eq!(deceptive_err.code(), "network_invalid_url");

    let ssrf_err = broker
        .call(
            "dimo.grants-guard",
            1,
            "network",
            "fetch",
            json!({ "url": "http://169.254.169.254/latest/meta-data/" }),
        )
        .await
        .expect_err("metadata SSRF IP must be blocked");
    assert_eq!(ssrf_err.code(), "network_url_blocked");

    let unlisted_host_err = broker
        .call(
            "dimo.grants-guard",
            1,
            "network",
            "fetch",
            json!({ "url": "https://unlisted.example.org/data" }),
        )
        .await
        .expect_err("unlisted host must be denied by net.fetch allowlist");
    assert_eq!(unlisted_host_err.code(), "network_url_denied");

    // 3. net.websocket validates allowlist and rejects unlisted or SSRF hosts
    let ws_ok = broker
        .call(
            "dimo.grants-guard",
            1,
            "network",
            "websocket",
            json!({ "url": "wss://realtime.example.com/stream" }),
        )
        .await
        .expect("allowed websocket URL");
    assert_eq!(ws_ok["allowed"], true);

    // 4. env.read returns only explicitly granted environment variables
    let env_denied = broker
        .call(
            "dimo.grants-guard",
            1,
            "env",
            "read",
            json!({ "key": "UNGRANTED_SECRET_TOKEN" }),
        )
        .await
        .expect_err("ungranted env var must be denied");
    assert_eq!(env_denied.code(), "env_denied");

    let env_snapshot = broker
        .call("dimo.grants-guard", 1, "env", "read", json!({}))
        .await
        .expect("env snapshot");
    let env_obj = env_snapshot["env"].as_object().expect("env object");
    assert!(env_obj.len() <= 1);
}

#[tokio::test]
async fn net_fetch_revalidates_redirects_against_allowlist_and_ssrf_rules() {
    use std::sync::atomic::{AtomicBool, Ordering};

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    let allowed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let allowed_port = allowed_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = allowed_listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let _ = socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nallowed-ok",
                )
                .await;
        }
    });

    let disallowed_hit = Arc::new(AtomicBool::new(false));
    let disallowed_hit_flag = Arc::clone(&disallowed_hit);
    let disallowed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let disallowed_port = disallowed_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = disallowed_listener.accept().await {
            disallowed_hit_flag.store(true, Ordering::SeqCst);
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let _ = socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nsecret",
                )
                .await;
        }
    });

    let redirect_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_port = redirect_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = redirect_listener.accept().await {
            let mut buf = [0u8; 2048];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let location = if req.starts_with("GET /to-allowed ") {
                format!("http://127.0.0.1:{allowed_port}/ok")
            } else if req.starts_with("GET /to-disallowed ") {
                format!("http://127.0.0.1:{disallowed_port}/secret")
            } else {
                "http://169.254.169.254/latest/meta-data/".to_owned()
            };
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    let broker = sqlite_broker().await;
    let manifest = crate::PermissionManifest {
        net_fetch: vec![
            format!("http://127.0.0.1:{redirect_port}"),
            format!("http://127.0.0.1:{allowed_port}"),
        ],
        net_websocket: Vec::new(),
        fs_read: Vec::new(),
        fs_write: Vec::new(),
        env_read: Vec::new(),
        secret_keep: Vec::new(),
        storage_kv: false,
    };
    for grant in manifest.to_capability_grants() {
        broker
            .grant_capability("dimo.redirect-allowlist", grant)
            .await;
    }

    // 1. Allowlisted redirect target succeeds.
    let allowed_res = broker
        .call(
            "dimo.redirect-allowlist",
            1,
            "network",
            "fetch",
            json!({ "url": format!("http://127.0.0.1:{redirect_port}/to-allowed") }),
        )
        .await
        .expect("redirect to allowlisted local origin must succeed");
    assert_eq!(allowed_res["status"], 200);
    assert_eq!(allowed_res["body"], "allowed-ok");

    // 2. Redirect escaping the allowlist is denied before contacting the disallowed origin.
    let denied_err = broker
        .call(
            "dimo.redirect-allowlist",
            1,
            "network",
            "fetch",
            json!({ "url": format!("http://127.0.0.1:{redirect_port}/to-disallowed") }),
        )
        .await
        .expect_err("redirect outside net.fetch allowlist must be denied");
    assert_eq!(denied_err.code(), "network_url_denied");
    assert!(
        !disallowed_hit.load(Ordering::SeqCst),
        "disallowed redirect target must never be contacted"
    );

    // 3. Redirect to cloud metadata IP is blocked by validate_network_url.
    let ssrf_err = broker
        .call(
            "dimo.redirect-allowlist",
            1,
            "network",
            "fetch",
            json!({ "url": format!("http://127.0.0.1:{redirect_port}/to-metadata") }),
        )
        .await
        .expect_err("redirect to cloud metadata IP must be blocked");
    assert_eq!(ssrf_err.code(), "network_url_blocked");

    // 4. Full-trust plugin (no allowlist) retains local redirect access while still blocking metadata SSRF.
    let full_trust_ok = broker
        .call(
            "dimo.redirect-full-trust",
            1,
            "network",
            "fetch",
            json!({ "url": format!("http://127.0.0.1:{redirect_port}/to-allowed") }),
        )
        .await
        .expect("full-trust plugin must retain local redirect access");
    assert_eq!(full_trust_ok["status"], 200);
    assert_eq!(full_trust_ok["body"], "allowed-ok");

    let full_trust_ssrf = broker
        .call(
            "dimo.redirect-full-trust",
            1,
            "network",
            "fetch",
            json!({ "url": format!("http://127.0.0.1:{redirect_port}/to-metadata") }),
        )
        .await
        .expect_err("full-trust redirect to metadata IP must still be blocked");
    assert_eq!(full_trust_ssrf.code(), "network_url_blocked");
}
