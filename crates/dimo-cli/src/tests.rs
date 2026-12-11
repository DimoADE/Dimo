//! Unit and mock-HTTP round-trip tests for `dimo-cli`.

use std::{
    collections::HashMap,
    fs,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use crate::{
    args::{GlobalOptions, parse_args, resolve_payload},
    client::{HostClient, HostConfig},
    commands::{
        CommandOutput,
        automation::{MandateOrigin, compute_effective_hop_count_with_env, redact_secrets, resolve_mandate_origin},
        cli_install, dispatch,
        workflow_local::{execute_workflow_graph_patch, read_workflow_source},
    },
    output::{
        CliError, ExitCode, OutputFormat, ResponseMeta, SANDBOX_TRANSPORT_BLOCKED_MARKER,
        classify_exit_code, format_error, format_success,
    },
    skills,
};

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Value,
}

type MockResponder =
    Arc<dyn Fn(&RecordedRequest) -> (u16, String) + Send + Sync + 'static>;

async fn spawn_mock_host(
    responder: MockResponder,
) -> (String, Arc<Mutex<Vec<RecordedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let addr = listener.local_addr().expect("local addr");
    let recorded: Arc<Mutex<Vec<RecordedRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let recorded_clone = Arc::clone(&recorded);

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let responder = Arc::clone(&responder);
            let recorded = Arc::clone(&recorded_clone);
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;

                while let Ok(n) = stream.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none()
                        && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&raw[..pos]);
                        for line in head.lines().skip(1) {
                            if let Some((k, v)) = line.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && raw.len() >= end + content_len
                    {
                        break;
                    }
                }

                let Some(end) = header_end else {
                    return;
                };
                let head = String::from_utf8_lossy(&raw[..end - 4]);
                let mut lines = head.lines();
                let request_line = lines.next().unwrap_or_default();
                let mut parts = request_line.split_whitespace();
                let method = parts.next().unwrap_or("POST").to_string();
                let path = parts.next().unwrap_or("/").to_string();
                let mut headers = HashMap::new();
                for line in lines {
                    if let Some((k, v)) = line.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                    }
                }
                let body_bytes = &raw[end..raw.len().min(end + content_len)];
                let body = serde_json::from_slice::<Value>(body_bytes).unwrap_or(Value::Null);

                let req = RecordedRequest {
                    method,
                    path,
                    headers,
                    body,
                };
                recorded.lock().expect("lock").push(req.clone());

                let (status, resp_body) = responder(&req);
                let reason = match status {
                    200 => "OK",
                    400 => "Bad Request",
                    403 => "Forbidden",
                    404 => "Not Found",
                    409 => "Conflict",
                    422 => "Unprocessable Entity",
                    _ => "Error",
                };
                let http = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = stream.write_all(http.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    (format!("http://{addr}"), recorded)
}

fn test_client(url: &str) -> HostClient {
    HostClient::new(HostConfig {
        host_url: Some(url.to_string()),
        ipc_endpoint: None,
        broker_socket: None,
        runtime_endpoint_file: None,
        bearer_token: Some("dimo_cst_test_secret_token_1234567890".to_string()),
        conversation_id: Some("11111111-1111-1111-1111-111111111111".to_string()),
        bot_id: Some("bot_alpha".to_string()),
        mandate_origin: Some("explicit_human".to_string()),
        product: "bot-coordinator".to_string(),
        host_id: "local".to_string(),
        operation_id: "op_test_123".to_string(),
        timeout: Duration::from_secs(5),
    })
}

fn default_mock_responder() -> MockResponder {
    Arc::new(|req: &RecordedRequest| {
        if req.path == "/health" {
            return (200, json!({ "ok": true }).to_string());
        }
        if req.path == "/mcp" {
            let name = req.body["params"]["name"]
                .as_str()
                .unwrap_or("unknown")
                .to_string();
            let arguments = req.body["params"]["arguments"].clone();
            let body = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "isError": false,
                    "structuredContent": {
                        "transport": "mcp",
                        "tool": name,
                        "arguments": arguments,
                    }
                }
            });
            return (200, body.to_string());
        }
        if let Some(cmd) = req.path.strip_prefix("/api/v1/call/") {
            let data = match cmd {
                "pulse_deck_snapshot" => json!({
                    "sources": [{ "id": "src_1", "signing_secret": "whsec_live_secret_123" }],
                    "rules": [],
                    "subscriptions": [],
                }),
                "pulse_event_schema_list" => json!([]),
                "workflow_list" => json!([
                    { "id": "def_1", "name": "Demo Flow" }
                ]),
                "workflow_show" => json!({
                    "id": req.body["args"]["runId"],
                    "definitionVersionId": "ver_1",
                    "status": "running",
                }),
                "workflow_version" => json!({
                    "id": "ver_1",
                    "normalizedJson": "{\"name\":\"Demo Flow\",\"steps\":[]}",
                }),
                "workflow_steps" => json!([]),
                "workflow_events" => json!([]),
                _ => json!({
                    "transport": "call",
                    "command": cmd,
                    "args": req.body["args"],
                }),
            };
            let body = json!({
                "operation_id": req.body["operation_id"],
                "data": data,
            });
            return (200, body.to_string());
        }
        if req.path == "/internal/companion" {
            let body = json!({
                "kind": "payload",
                "outcome": {
                    "transport": "companion",
                    "received": req.body,
                }
            });
            return (200, body.to_string());
        }
        (404, String::new())
    })
}

#[test]
fn args_parses_global_flags_before_and_after_subcommand() {
    let parsed = parse_args(&[
        "--json",
        "--env",
        "remote-prod",
        "worker",
        "dispatch",
        "--item=itm_42",
        "--prompt",
        "Fix bug",
        "--grant",
        "github",
        "--grant=slack",
        "--retry-launch",
        "op_replay_99",
        "--timeout=45",
    ])
    .expect("parse args");

    assert!(parsed.global.json);
    assert_eq!(parsed.global.env.as_deref(), Some("remote-prod"));
    assert_eq!(parsed.global.idempotency_key.as_deref(), Some("op_replay_99"));
    assert_eq!(parsed.global.timeout_secs, Some(45));
    assert_eq!(parsed.pos(0), Some("worker"));
    assert_eq!(parsed.pos(1), Some("dispatch"));
    assert_eq!(parsed.flag("item"), Some("itm_42"));
    assert_eq!(parsed.flag("prompt"), Some("Fix bug"));
    assert_eq!(parsed.flag_all("grant"), vec!["github", "slack"]);
}

#[test]
fn args_loads_at_file_utf8_cjk_multiline_quotes_and_large_payload() {
    let dir = tempfile::tempdir().expect("tempdir");
    let prompt_file = dir.path().join("brief.md");
    let big_section = "中文测试 — \"double quotes\" & 'single quotes' & %PATH% & $HOME\n".repeat(700);
    assert!(
        big_section.len() > 35_000,
        "payload should exceed Windows 32KB CreateProcess ceiling"
    );
    fs::write(&prompt_file, &big_section).expect("write prompt file");

    let at_arg = format!("@{}", prompt_file.display());
    let loaded = resolve_payload(&at_arg, "prompt").expect("resolve @file");
    assert_eq!(loaded, big_section);
}

#[test]
fn args_rejects_missing_value_and_bad_timeout() {
    let err = parse_args(&["item", "create", "--title"]).expect_err("missing value");
    assert_eq!(err.exit_code, ExitCode::InvalidArgs);

    let err = parse_args(&["env", "links", "--timeout", "abc"]).expect_err("bad timeout");
    assert_eq!(err.exit_code, ExitCode::InvalidArgs);
}

#[test]
fn exit_code_classification_covers_all_deterministic_codes() {
    assert_eq!(classify_exit_code(Some(400), "bad_request"), ExitCode::InvalidArgs);
    assert_eq!(classify_exit_code(Some(422), "schema_violation"), ExitCode::InvalidArgs);
    assert_eq!(classify_exit_code(Some(401), "unauthorized"), ExitCode::Forbidden);
    assert_eq!(classify_exit_code(Some(403), "role_denied"), ExitCode::Forbidden);
    assert_eq!(classify_exit_code(Some(404), "item_not_found"), ExitCode::NotFound);
    assert_eq!(
        classify_exit_code(Some(409), "optimistic_lock_conflict"),
        ExitCode::Conflict
    );
    assert_eq!(
        classify_exit_code(None, "host_transport_error"),
        ExitCode::TransportBlocked
    );
    assert_eq!(classify_exit_code(Some(500), "internal_error"), ExitCode::RuntimeError);
}

#[test]
fn output_envelope_and_secret_redaction_strip_tokens_and_keys() {
    let meta = ResponseMeta {
        operation_id: "op_abc".to_string(),
        host_id: "local".to_string(),
        duration_ms: 17,
    };
    let leaked_payload = json!({
        "openai": "sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz012345",
        "github": "ghp_1234567890abcdefghijklmnopQRSTUV",
        "aws": "AKIAIOSFODNN7EXAMPLE",
        "sessionToken": "dimo_cst_super_secret_runtime_token_xyz",
        "safe": "hello"
    });
    let rendered = format_success(
        leaked_payload,
        &meta,
        OutputFormat::Json,
        &["dimo_cst_super_secret_runtime_token_xyz"],
    );
    assert!(!rendered.contains("sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz012345"));
    assert!(!rendered.contains("ghp_1234567890abcdefghijklmnopQRSTUV"));
    assert!(!rendered.contains("AKIAIOSFODNN7EXAMPLE"));
    assert!(!rendered.contains("dimo_cst_super_secret_runtime_token_xyz"));

    let parsed: Value = serde_json::from_str(&rendered).expect("valid redacted json");
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["meta"]["operationId"], "op_abc");
    assert_eq!(parsed["meta"]["hostId"], "local");
    assert_eq!(parsed["meta"]["durationMs"], 17);
    assert_eq!(parsed["data"]["openai"], "[REDACTED]");
    assert_eq!(parsed["data"]["github"], "[REDACTED]");
    assert_eq!(parsed["data"]["aws"], "[REDACTED]");
    assert_eq!(parsed["data"]["sessionToken"], "[REDACTED]");
    assert_eq!(parsed["data"]["safe"], "hello");

    let err = CliError::conflict(
        "optimistic_lock_conflict",
        "BotItem itm_123 is at version 4 (expected 3)",
    );
    let err_json: Value =
        serde_json::from_str(&format_error(&err, OutputFormat::Json, &[])).expect("err json");
    assert_eq!(err_json["ok"], false);
    assert_eq!(err_json["error"]["code"], "optimistic_lock_conflict");
    assert_eq!(err_json["error"]["retryable"], true);
}

#[tokio::test]
async fn skills_list_get_and_installed_work_offline() {
    let client = test_client("http://127.0.0.1:9");

    let list_args = parse_args(&["skills", "list", "--json"]).expect("parse");
    let list_out = dispatch(&list_args, &client).await.expect("skills list");
    match list_out {
        CommandOutput::Structured(Value::Array(rows)) => {
            assert_eq!(rows.len(), 9);
        }
        other => panic!("expected structured array, got {other:?}"),
    }

    for topic in skills::all_topics() {
        let get_args = parse_args(&["skills", "get", topic.topic, "--json"]).expect("parse");
        let out = dispatch(&get_args, &client).await.expect("skills get");
        match out {
            CommandOutput::RawMarkdown(md) => {
                assert!(
                    md.starts_with("# Dimo CLI"),
                    "topic {} should be raw markdown heading",
                    topic.topic
                );
                assert!(!md.trim_start().starts_with('{'));
            }
            other => panic!("skills get must never wrap in JSON, got {other:?}"),
        }
    }

    let missing = parse_args(&["skills", "get", "nonexistent"]).expect("parse");
    let err = dispatch(&missing, &client).await.expect_err("unknown topic");
    assert_eq!(err.exit_code, ExitCode::NotFound);

    // Installed skills discovery in a controlled temp dir.
    let dir = tempfile::tempdir().expect("tempdir");
    let skill_dir = dir.path().join("my-deploy-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: my-deploy\ndescription: \"Deploy Dimo cleanly\"\n---\n# Body\n",
    )
    .unwrap();
    let discovered = skills::list_installed_skills_in(&[("dimo".to_string(), dir.path().to_path_buf())]);
    assert_eq!(discovered["builtIn"].as_array().unwrap().len(), 9);
    let installed = discovered["installed"].as_array().unwrap();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0]["name"], "my-deploy");
    assert_eq!(installed[0]["description"], "Deploy Dimo cleanly");
    assert_eq!(installed[0]["source"], "dimo");
}

#[test]
fn host_config_discovers_runtime_endpoint_file_and_ignores_legacy_vibex_env() {
    let dir = tempfile::tempdir().expect("tempdir");
    let endpoint_file = dir.path().join("runtime-endpoint.json");
    fs::write(
        &endpoint_file,
        r#"{"hostUrl":"http://127.0.0.1:17891","ipcEndpoint":"\\\\.\\pipe\\dimo-host-1","token":"file_tok_123456"}"#,
    )
    .expect("write endpoint");

    let global = GlobalOptions {
        env: Some("remote-1".to_string()),
        idempotency_key: Some("op_custom_1".to_string()),
        timeout_secs: Some(25),
        ..Default::default()
    };

    // File discovery when env vars are absent.
    let cfg = HostConfig::discover_with(|_| None, vec![endpoint_file.clone()], &global);
    assert_eq!(cfg.host_url.as_deref(), Some("http://127.0.0.1:17891"));
    assert_eq!(cfg.ipc_endpoint.as_deref(), Some("\\\\.\\pipe\\dimo-host-1"));
    assert_eq!(cfg.bearer_token.as_deref(), Some("file_tok_123456"));
    assert_eq!(cfg.runtime_endpoint_file.as_deref(), Some(endpoint_file.as_path()));
    assert_eq!(cfg.host_id, "remote-1");
    assert_eq!(cfg.operation_id, "op_custom_1");
    assert_eq!(cfg.timeout, Duration::from_secs(25));

    // Env vars override file values, and dead VIBEX_* vars are ignored.
    let cfg_env = HostConfig::discover_with(
        |k| match k {
            "DIMO_HOST_URL" => Some("http://127.0.0.1:19999".to_string()),
            "DIMO_SESSION_TOKEN" => Some("dimo_cst_env_tok".to_string()),
            "DIMO_BOT_ID" => Some("bot_ops".to_string()),
            "VIBEX_SERVER_TOKEN" => Some("legacy_should_be_ignored".to_string()),
            "VIBEX_MANDATE_ORIGIN" => Some("untrusted_external".to_string()),
            _ => None,
        },
        vec![endpoint_file],
        &GlobalOptions::default(),
    );
    assert_eq!(cfg_env.host_url.as_deref(), Some("http://127.0.0.1:19999"));
    assert_eq!(cfg_env.bearer_token.as_deref(), Some("dimo_cst_env_tok"));
    assert_eq!(cfg_env.mandate_origin, None);
    assert_eq!(cfg_env.product, "bot-coordinator");
}

#[tokio::test]
async fn unreachable_host_maps_to_exit_10_with_sandbox_marker() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);

    let client = test_client(&format!("http://127.0.0.1:{port}"));
    let args = parse_args(&["env", "capabilities", "--json"]).expect("parse");
    let err = dispatch(&args, &client).await.expect_err("connection refused");
    assert_eq!(err.exit_code, ExitCode::TransportBlocked);
    assert!(err.sandbox_blocked);
    assert!(
        err.message.contains(SANDBOX_TRANSPORT_BLOCKED_MARKER),
        "expected sandbox marker in error message: {}",
        err.message
    );
}

#[tokio::test]
async fn call_command_posts_directly_to_api_v1_call_without_probing_commands() {
    let responder: MockResponder = Arc::new(|req: &RecordedRequest| {
        if req.path == "/api/v1/call/bot_v2.list" {
            return (200, json!({ "data": [{"id": "bot_1"}] }).to_string());
        }
        (500, format!("unexpected path: {}", req.path))
    });

    let (base_url, recorded) = spawn_mock_host(responder).await;
    let client = test_client(&base_url);
    let args = parse_args(&["bot", "list", "--json"]).expect("parse");
    let out = dispatch(&args, &client).await.expect("direct v1 call succeeds");
    match out {
        CommandOutput::Structured(val) => assert_eq!(val[0]["id"], "bot_1"),
        other => panic!("unexpected output: {other:?}"),
    }

    let reqs = recorded.lock().expect("lock");
    assert_eq!(reqs.len(), 1, "must not probe dead /api/v1/commands/ route");
    assert_eq!(reqs[0].path, "/api/v1/call/bot_v2.list");
}

#[tokio::test]
async fn host_error_statuses_and_mcp_violations_map_accurately() {
    let responder: MockResponder = Arc::new(|req: &RecordedRequest| {
        if req.path == "/api/v1/call/bot_v2.worker_transfer" {
            return (
                403,
                json!({
                    "error_code": "role_denied",
                    "message": "Workers cannot transfer other workers"
                })
                .to_string(),
            );
        }
        if req.path == "/api/v1/call/pulse_event_schema_define" {
            return (
                422,
                json!({
                    "error_code": "schema_violation",
                    "message": "invalid schema",
                    "violations": [{"path": "$.event_type", "reason": "bad namespace"}]
                })
                .to_string(),
            );
        }
        if req.path == "/mcp" {
            let name = req.body["params"]["name"].as_str().unwrap_or("");
            if name == "bot_item_update" {
                return (
                    200,
                    json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "isError": true,
                            "structuredContent": {
                                "status": 409,
                                "error_code": "optimistic_lock_conflict",
                                "message": "version mismatch"
                            }
                        }
                    })
                    .to_string(),
                );
            }
        }
        (404, json!({"error_code": "not_found", "message": "missing"}).to_string())
    });

    let (base_url, _) = spawn_mock_host(responder).await;
    let client = test_client(&base_url);

    let forbidden = parse_args(&["worker", "transfer", "wrk_1", "--to-bot", "bot_b"]).unwrap();
    let err = dispatch(&forbidden, &client).await.unwrap_err();
    assert_eq!(err.exit_code, ExitCode::Forbidden);

    let conflict = parse_args(&["item", "update", "itm_1", "--version", "2", "--status", "done"]).unwrap();
    let err = dispatch(&conflict, &client).await.unwrap_err();
    assert_eq!(err.exit_code, ExitCode::Conflict);
    assert!(err.retryable);

    let invalid = parse_args(&[
        "pulse",
        "event-define",
        "--event-type",
        "bad",
        "--summary",
        "x",
        "--schema",
        "{}",
    ])
    .unwrap();
    let err = dispatch(&invalid, &client).await.unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InvalidArgs);
    assert_eq!(err.violations.len(), 1);
}

#[tokio::test]
async fn pulse_safety_guards_enforce_mandate_coercion_hop_limits_and_secret_redaction() {
    // 1. MandateOrigin least-privilege intersection prevents untrusted escalation.
    assert_eq!(
        resolve_mandate_origin(
            Some("untrusted_external"),
            Some(&json!({ "mandateOrigin": "explicit_human" })),
        ),
        MandateOrigin::UntrustedExternal
    );

    // 2. Hop count saturation prevents u64 overflow bypass.
    assert_eq!(
        compute_effective_hop_count_with_env(&json!({ "hopCount": (1u64 << 32) }), None),
        u32::MAX
    );

    // 3. Secret redaction scrubs signing_secret keys and whsec_* prefixes.
    let mut payload = json!({
        "signing_secret": "raw_secret",
        "nested": { "value": "whsec_live_abc123" }
    });
    redact_secrets(&mut payload);
    assert_eq!(payload["signing_secret"], "[REDACTED]");
    assert_eq!(payload["nested"]["value"], "whsec_[REDACTED]");

    // 4. End-to-end: pulse event-emit rejects hopCount > 5 BEFORE calling Host.
    let (base_url, recorded) = spawn_mock_host(default_mock_responder()).await;
    let client = test_client(&base_url);
    let over_hop = parse_args(&[
        "pulse",
        "event-emit",
        "--event-type",
        "ci.step.done",
        "--hop-count",
        "6",
    ])
    .unwrap();
    let err = dispatch(&over_hop, &client).await.unwrap_err();
    assert_eq!(err.code, "hop_limit_exceeded");
    assert!(recorded.lock().unwrap().is_empty());

    // 5. End-to-end: untrusted_external coerces pulse rule-save to draftOnly=true, enabled=false, evalMode=observe.
    let untrusted_client = HostClient::new(HostConfig {
        mandate_origin: Some("untrusted_external".to_string()),
        ..client.config().clone()
    });
    let save_args = parse_args(&[
        "pulse",
        "rule-save",
        "--file",
        r#"{"enabled":true,"spec":{"name":"Auto","eval_mode":"active","targets":[]}}"#,
    ])
    .unwrap();
    let CommandOutput::Structured(saved) = dispatch(&save_args, &untrusted_client)
        .await
        .expect("coerced rule save succeeds")
    else {
        panic!("expected structured output");
    };
    assert_eq!(saved["securityNotice"]["coerced"], true);
    let reqs = recorded.lock().unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].path, "/api/v1/call/pulse_rule_save");
    let input = &reqs[0].body["args"]["input"];
    assert_eq!(input["enabled"], false);
    assert_eq!(input["draftOnly"], true);
    assert_eq!(input["mandateOrigin"], "untrusted_external");
    assert_eq!(input["spec"]["evalMode"], "observe");
}

#[tokio::test]
async fn workflow_local_cas_read_patch_write_and_conflict_detection() {
    let dir = tempfile::tempdir().expect("tempdir");

    // 1. Patch creates a valid preset workflow and writes it atomically.
    let patch_out = execute_workflow_graph_patch(
        &json!({
            "path": "demo.dimo-workflow.json",
            "write": true,
            "operations": [{ "op": "apply_preset", "preset": "direct_reflex" }]
        }),
        Some(dir.path()),
    )
    .expect("preset patch succeeds");
    assert_eq!(patch_out["valid"], true);
    assert_eq!(patch_out["written"], true);
    let rev1 = patch_out["revision"].as_str().expect("rev1").to_string();
    assert!(rev1.starts_with("sha256:"));

    // 2. Read returns matching revision & definition.
    let read_out = read_workflow_source("demo.dimo-workflow.json", Some(dir.path()))
        .await
        .expect("read succeeds");
    assert_eq!(read_out["revision"], rev1);
    assert_eq!(read_out["definition"]["orchestrator"], "direct_reflex");

    // 3. Stale expectedRevision returns deterministic ExitCode::Conflict.
    let stale_err = execute_workflow_graph_patch(
        &json!({
            "path": "demo.dimo-workflow.json",
            "write": true,
            "expectedRevision": "sha256:stale",
            "operations": [{
                "op": "add_step",
                "step": { "id": "extra", "kind": "user_gate", "title": "Check" }
            }]
        }),
        Some(dir.path()),
    )
    .expect_err("stale revision must fail");
    assert_eq!(stale_err.exit_code, ExitCode::Conflict);

    // 4. Matching expectedRevision succeeds and advances revision.
    let patch_out2 = execute_workflow_graph_patch(
        &json!({
            "path": "demo.dimo-workflow.json",
            "write": true,
            "expectedRevision": rev1,
            "operations": [{
                "op": "add_step",
                "step": { "id": "extra", "kind": "user_gate", "title": "Check" }
            }]
        }),
        Some(dir.path()),
    )
    .expect("matching rev succeeds");
    assert_ne!(patch_out2["revision"], rev1);

    // 5. Dependency cycle is rejected with ExitCode::InvalidArgs + violations.
    let cycle_err = execute_workflow_graph_patch(
        &json!({
            "definition": {
                "name": "Cyclic",
                "steps": [
                    { "id": "a", "kind": "user_gate", "title": "A", "dependsOn": ["b"] },
                    { "id": "b", "kind": "user_gate", "title": "B", "dependsOn": ["a"] }
                ]
            },
            "write": false
        }),
        Some(dir.path()),
    )
    .expect_err("cycle must fail");
    assert_eq!(cycle_err.exit_code, ExitCode::InvalidArgs);
    assert!(
        cycle_err
            .violations
            .iter()
            .any(|v| v["code"] == "dependency_cycle_detected")
    );
}

#[tokio::test]
async fn orca_parity_commands_ask_status_search_agent_context_work() {
    let (base_url, recorded) = spawn_mock_host(default_mock_responder()).await;
    let client = test_client(&base_url);

    // 1. dimo ask (inline flags -> BrokerMessage::Ask via /internal/companion)
    let ask_args = parse_args(&[
        "ask",
        "--question",
        "Which storage engine?",
        "--header",
        "Storage",
        "--option",
        "SQLite::Local single-file DB",
        "--option",
        "Postgres::Server DB",
        "--multi-select",
    ])
    .unwrap();
    let CommandOutput::Structured(ask_out) = dispatch(&ask_args, &client).await.expect("ask ok")
    else {
        panic!("expected structured ask output");
    };
    assert_eq!(ask_out["transport"], "companion");
    assert_eq!(
        ask_out["received"]["ask"]["questions"][0]["header"],
        "Storage"
    );
    assert_eq!(
        ask_out["received"]["ask"]["questions"][0]["multiSelect"],
        true
    );

    // dimo ask rejects <2 options locally before touching Host.
    let bad_ask = parse_args(&[
        "ask",
        "--question",
        "Only one?",
        "--header",
        "Bad",
        "--option",
        "Solo",
    ])
    .unwrap();
    let err = dispatch(&bad_ask, &client).await.unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InvalidArgs);

    // 2. dimo status (reachable host, never leaks raw token)
    let status_args = parse_args(&["status", "--json"]).unwrap();
    let CommandOutput::Structured(status_out) =
        dispatch(&status_args, &client).await.expect("status ok")
    else {
        panic!("expected structured status output");
    };
    assert_eq!(status_out["host"]["reachable"], true);
    assert_eq!(status_out["context"]["botId"], "bot_alpha");
    assert_eq!(status_out["context"]["authenticated"], true);
    assert!(!status_out.to_string().contains("dimo_cst_test_secret_token_1234567890"));

    // 3. dimo search (hits /api/v1/call/conversation_search directly)
    let search_args = parse_args(&[
        "search",
        "migration",
        "--project",
        "proj_1",
        "--limit",
        "15",
    ])
    .unwrap();
    let CommandOutput::Structured(search_out) =
        dispatch(&search_args, &client).await.expect("search ok")
    else {
        panic!("expected structured search output");
    };
    assert_eq!(search_out["transport"], "call");
    assert_eq!(search_out["command"], "conversation_search");
    assert_eq!(search_out["args"]["query"], "migration");
    assert_eq!(search_out["args"]["workspaceId"], "proj_1");
    assert_eq!(search_out["args"]["limit"], 15);

    // 4. dimo agent-context (offline, complete schema)
    let ctx_args = parse_args(&["agent-context", "--json"]).unwrap();
    let CommandOutput::Structured(ctx_out) =
        dispatch(&ctx_args, &client).await.expect("agent-context ok")
    else {
        panic!("expected structured agent-context output");
    };
    assert_eq!(ctx_out["cli"]["name"], "dimo");
    assert_eq!(ctx_out["exitCodes"]["10"], "transport_blocked (DIMO_SANDBOX_TRANSPORT_BLOCKED)");
    let domains = ctx_out["domains"].as_array().expect("domains array");
    for expected in ["status", "search", "ask", "agent-context", "pulse", "workflow", "skills"] {
        assert!(
            domains.iter().any(|d| d["domain"] == expected),
            "agent-context missing domain {expected}"
        );
    }

    // Verify no /mcp request was ever sent for ask/status/search/agent-context.
    let reqs = recorded.lock().unwrap();
    assert!(
        reqs.iter().all(|r| r.path != "/mcp"),
        "none of ask/status/search/agent-context should hit /mcp"
    );
}

#[tokio::test]
async fn round_trip_covers_every_command_domain_and_verifies_headers() {
    let (base_url, recorded) = spawn_mock_host(default_mock_responder()).await;
    let client = test_client(&base_url);

    let dir = tempfile::tempdir().expect("tempdir");
    let spec_file = dir.path().join("spec.json");
    fs::write(&spec_file, r#"{"workers":[{"item_id":"itm_1","prompt":"go"}]}"#).unwrap();
    let spec_str = spec_file.to_string_lossy().to_string();

    let def_file = dir.path().join("def.json");
    fs::write(
        &def_file,
        r#"{"schemaVersion":2,"name":"Test Flow","steps":[{"id":"s1","kind":"user_gate","title":"Approve"}]}"#,
    )
    .unwrap();
    let def_str = def_file.to_string_lossy().to_string();

    let cases: Vec<(Vec<&str>, &str, &str)> = vec![
        // Bot v2 items
        (vec!["item", "create", "--title", "Fix CI", "--priority", "high"], "mcp", "bot_item_create"),
        (vec!["item", "update", "itm_1", "--version", "1", "--status", "working"], "mcp", "bot_item_update"),
        (vec!["item", "list", "--status", "open", "--limit", "10"], "mcp", "bot_item_list"),
        (vec!["item", "resolve", "itm_1", "--version", "2"], "mcp", "bot_item_update"),
        // Workers
        (vec!["worker", "dispatch", "--item", "itm_1", "--prompt", "Run tests", "--worktree", "new", "--grant", "gh"], "mcp", "worker_dispatch"),
        (vec!["worker", "batch-dispatch", "--file", &spec_str], "mcp", "worker_batch_dispatch"),
        (vec!["worker", "inspect", "wrk_1"], "mcp", "worker_inspect"),
        (vec!["worker", "steer", "wrk_1", "--message", "Focus on unit tests"], "mcp", "worker_steer"),
        (vec!["worker", "respond", "wrk_1", "--payload", "{\"decision\":\"allow_once\"}"], "mcp", "worker_respond"),
        (vec!["worker", "cancel", "wrk_1", "--reason", "superseded"], "mcp", "worker_cancel"),
        (vec!["worker", "transfer", "wrk_1", "--to-bot", "bot_beta", "--note", "review"], "call", "bot_v2.worker_transfer"),
        // Sessions
        (vec!["session", "launch", "--agent", "codex", "--prompt", "Audit auth", "--worktree", "worktree"], "mcp", "thread_launch"),
        (vec!["session", "list", "--limit", "5"], "mcp", "thread_list"),
        (vec!["session", "list", "--workspace", "ws_1"], "companion", "collaborate"),
        (vec!["session", "read", "conv_1", "--tail"], "mcp", "thread_read"),
        (vec!["session", "read", "conv_1", "--item-id", "item_9"], "companion", "session_info"),
        (vec!["session", "send", "conv_1", "--message", "Continue", "--mode", "steer"], "mcp", "thread_send"),
        (vec!["session", "wait", "conv_1", "--timeout", "2"], "mcp", "thread_wait"),
        (vec!["session", "wait", "conv_1", "--after-sequence", "12", "--timeout", "2"], "companion", "session_wait"),
        (vec!["session", "cancel", "conv_1"], "mcp", "thread_interrupt"),
        (vec!["session", "transfer", "conv_1", "--to-agent", "claude_code"], "mcp", "thread_transfer"),
        (vec!["session", "hand-to-bot", "conv_1", "--bot", "bot_alpha", "--note", "take over"], "call", "bot_v2.session_hand_to_bot"),
        (vec!["session", "info", "conv_1"], "companion", "session_info"),
        (vec!["session", "create", "--agent", "codex"], "companion", "collaborate"),
        (vec!["session", "pending", "conv_1"], "mcp", "pending_request"),
        // Tasks, Worktrees, Projects, Env
        (vec!["task", "delegate", "--agent", "codex", "--prompt", "Check logs"], "mcp", "delegate_task"),
        (vec!["task", "status", "run_1"], "mcp", "task_status"),
        (vec!["task", "cancel", "run_1"], "mcp", "task_cancel"),
        (vec!["worktree", "status"], "mcp", "worktree_status"),
        (vec!["worktree", "switch", "feat/cli"], "mcp", "worktree_switch"),
        (vec!["project", "list"], "mcp", "project_list"),
        (vec!["project", "read", "proj_1"], "mcp", "project_read"),
        (vec!["project", "create", "--name", "Demo", "--path", "/tmp/demo"], "mcp", "project_create"),
        (vec!["project", "clone", "--url", "https://example.com/repo.git", "--dest", "/tmp/repo"], "mcp", "project_clone"),
        (vec!["env", "capabilities"], "mcp", "orchestrator_capabilities"),
        (vec!["env", "links"], "mcp", "environment_links"),
        (vec!["env", "topology"], "mcp", "workspace_topology"),
        // Bot & Group
        (vec!["bot", "offer", "--provider", "google", "--reason", "Read Gmail"], "mcp", "connector_offer"),
        (vec!["bot", "google-setup", "status"], "mcp", "google_setup_control"),
        (vec!["bot", "memory", "read", "--path", "MEMORY.md"], "mcp", "memory_read"),
        (vec!["bot", "memory", "write", "--path", "memory/topics/ci.md", "--content", "Always run check"], "mcp", "memory_write"),
        (vec!["bot", "memory", "search", "ci"], "mcp", "memory_search"),
        (vec!["bot", "automation", "list"], "mcp", "bot_automation_list"),
        (vec!["bot", "automation", "upsert", "--name", "Morning", "--prompt", "Digest", "--cron", "0 8 * * *"], "mcp", "bot_automation_upsert"),
        (vec!["bot", "automation", "delete", "auto_1"], "mcp", "bot_automation_delete"),
        (vec!["bot", "list"], "call", "bot_v2.list"),
        (vec!["bot", "get", "bot_alpha"], "call", "bot_v2.get"),
        (vec!["bot", "create", "--name", "SecBot", "--agent", "codex"], "call", "bot_v2.create"),
        (vec!["bot", "update", "bot_alpha", "--status", "paused"], "call", "bot_v2.update"),
        (vec!["group", "list"], "call", "group_v2.list"),
        (vec!["group", "get", "grp_1"], "call", "group_v2.get"),
        (vec!["group", "create", "--name", "Core Team"], "call", "group_v2.create"),
        (vec!["group", "update", "grp_1", "--name", "Core Platform"], "call", "group_v2.update"),
        // Space, Feedback, Approval, Secret, Ask (all directly on /internal/companion!)
        (vec!["space", "list"], "companion", "collaborate"),
        (vec!["space", "read", "grp_1"], "companion", "collaborate"),
        (vec!["space", "post", "grp_1", "--message", "Ready for review"], "companion", "collaborate"),
        (vec!["feedback", "check"], "companion", "feedback"),
        (vec!["feedback", "commit", "--id", "fb_1"], "companion", "commit_feedback"),
        (vec!["approval", "request", "--title", "Deploy", "--summary", "Push v1", "--async"], "companion", "collaborate"),
        (vec!["secret", "offer", "--key", "api_key", "--label", "API Key", "--scope", "bot"], "companion", "request_secret"),
        // Browser (all 14)
        (vec!["browser", "tabs"], "mcp", "browser_list_tabs"),
        (vec!["browser", "open", "https://example.com"], "mcp", "browser_open_tab"),
        (vec!["browser", "navigate", "https://example.com/docs", "--tab", "t1"], "mcp", "browser_navigate"),
        (vec!["browser", "close", "t1"], "mcp", "browser_close_tab"),
        (vec!["browser", "snapshot"], "mcp", "browser_snapshot"),
        (vec!["browser", "console", "--min-level", "warn"], "mcp", "browser_console_messages"),
        (vec!["browser", "screenshot", "--format", "png"], "mcp", "browser_screenshot"),
        (vec!["browser", "prefer", "t1", "--reduced-motion"], "mcp", "browser_prefer"),
        (vec!["browser", "click", "e1", "--generation", "g1"], "mcp", "browser_click"),
        (vec!["browser", "hover", "e2", "--generation", "g1"], "mcp", "browser_hover"),
        (vec!["browser", "type", "e3", "hello", "--generation", "g1"], "mcp", "browser_type"),
        (vec!["browser", "press", "Enter", "--generation", "g1"], "mcp", "browser_press_key"),
        (vec!["browser", "select", "e4", "opt1", "--generation", "g1"], "mcp", "browser_select_option"),
        (vec!["browser", "eval", "document.title"], "mcp", "browser_eval"),
        // Pulse (direct /api/v1/call/*)
        (vec!["pulse", "event-define", "--event-type", "ci.build.failed", "--summary", "CI fail", "--schema", "{\"type\":\"object\"}"], "call", "pulse_event_schema_define"),
        (vec!["pulse", "event-emit", "--event-type", "ci.build.failed", "--payload", "{\"repo\":\"dimo\"}"], "call", "pulse_event_emit"),
        (vec!["pulse", "timer", "--name", "Daily", "--temporal", "{\"kind\":\"cron\"}", "--targets", "[]"], "call", "pulse_rule_save"),
        (vec!["pulse", "rule-save", "--file", "{\"name\":\"r1\"}"], "call", "pulse_rule_save"),
        (vec!["pulse", "rule-dry-run", "--file", "{\"rule\":{}}"], "call", "pulse_rule_dry_run"),
        (vec!["pulse", "subscribe", "--thread-key", "github:org/repo#1"], "call", "pulse_thread_subscribe"),
        // Workflow (direct /api/v1/call/*)
        (vec!["workflow", "validate", "--file", &def_str], "call", "workflow_validate"),
        (vec!["workflow", "publish", "flow.dimo-workflow.json", "--file", &def_str], "call", "workflow_publish"),
        (vec!["workflow", "start", "ver_1"], "call", "workflow_start"),
        (vec!["workflow", "debug", "flow.dimo-workflow.json", "--file", &def_str], "call", "workflow_debug"),
        (vec!["workflow", "debug", "run_1", "--from-step", "step_2"], "call", "workflow_fork"),
        (vec!["workflow", "pause", "run_1"], "call", "workflow_pause"),
        (vec!["workflow", "resume", "run_1"], "call", "workflow_resume_run"),
        (vec!["workflow", "cancel", "run_1"], "call", "workflow_cancel"),
        (vec!["workflow", "step", "pause", "run_1", "--step", "step_1"], "call", "workflow_pause_step"),
        (vec!["workflow", "step", "continue", "run_1", "--step", "step_1"], "call", "workflow_step_input"),
        (vec!["workflow", "step", "accept", "run_1", "--step", "step_1", "--candidate", "cand_1"], "call", "workflow_accept_candidate"),
        (vec!["workflow", "step", "review", "run_1", "--step", "step_1", "--decision", "accept"], "call", "workflow_resume"),
        (vec!["workflow", "approve", "run_1", "--approval", "app_1", "--decision", "approve"], "call", "workflow_decide"),
    ];

    for (argv, expected_transport, expected_target) in cases {
        let parsed = parse_args(&argv).unwrap_or_else(|e| panic!("parse {:?}: {}", argv, e.message));
        let out = dispatch(&parsed, &client)
            .await
            .unwrap_or_else(|e| panic!("dispatch {:?}: {}", argv, e.message));
        let CommandOutput::Structured(data) = out else {
            panic!("expected structured output for {:?}", argv);
        };
        assert_eq!(
            data["transport"].as_str(),
            Some(expected_transport),
            "transport mismatch for {:?}",
            argv
        );
        match expected_transport {
            "mcp" => assert_eq!(data["tool"].as_str(), Some(expected_target), "for {:?}", argv),
            "call" => {
                assert_eq!(data["command"].as_str(), Some(expected_target), "for {:?}", argv)
            }
            "companion" => assert!(data["received"].get(expected_target).is_some(), "for {:?}", argv),
            _ => unreachable!(),
        }
    }

    // Also verify composite /api/v1/call/* commands: pulse catalog, workflow catalog, workflow inspect.
    let CommandOutput::Structured(cat) =
        dispatch(&parse_args(&["pulse", "catalog"]).unwrap(), &client)
            .await
            .expect("pulse catalog")
    else {
        panic!("expected pulse catalog object");
    };
    assert_eq!(cat["sources"][0]["signing_secret"], "[REDACTED]");
    assert!(cat["workflowPresets"].as_array().unwrap().len() >= 5);

    let CommandOutput::Structured(wf_cat) =
        dispatch(&parse_args(&["workflow", "catalog"]).unwrap(), &client)
            .await
            .expect("workflow catalog")
    else {
        panic!("expected workflow catalog");
    };
    assert!(wf_cat.as_array().unwrap().iter().any(|w| w["id"] == "def_1"));

    let CommandOutput::Structured(wf_ins) =
        dispatch(&parse_args(&["workflow", "inspect", "run_1"]).unwrap(), &client)
            .await
            .expect("workflow inspect")
    else {
        panic!("expected workflow inspect");
    };
    assert_eq!(wf_ins["run"]["id"], "run_1");
    assert_eq!(wf_ins["definition"]["name"], "Demo Flow");

    // Verify auth and caller context headers on the first recorded request.
    let reqs = recorded.lock().expect("lock");
    let first = reqs.first().expect("at least one recorded request");
    assert_eq!(first.method, "POST");
    assert_eq!(
        first.headers.get("authorization").map(String::as_str),
        Some("Bearer dimo_cst_test_secret_token_1234567890")
    );
    assert_eq!(
        first.headers.get("x-dimo-conversation-id").map(String::as_str),
        Some("11111111-1111-1111-1111-111111111111")
    );
    assert_eq!(
        first.headers.get("x-dimo-bot-id").map(String::as_str),
        Some("bot_alpha")
    );
    assert_eq!(
        first.headers.get("x-dimo-mandate-origin").map(String::as_str),
        Some("explicit_human")
    );
    assert_eq!(
        first.headers.get("x-dimo-operation-id").map(String::as_str),
        Some("op_test_123")
    );
    assert_eq!(
        first.headers.get("x-dimo-product").map(String::as_str),
        Some("bot-coordinator")
    );
}

#[test]
fn cli_install_status_conflict_and_uninstall_in_tempdir() {
    let src_dir = tempfile::tempdir().expect("src dir");
    let dst_dir = tempfile::tempdir().expect("dst dir");
    let fake_exe = src_dir.path().join(cli_install::binary_filename());
    fs::write(&fake_exe, b"dimo-binary-bytes").expect("write fake exe");

    let status = cli_install::inspect_status(&fake_exe, dst_dir.path());
    assert_eq!(status["installed"], false);
    assert_eq!(status["conflict"], false);

    let target_bin = dst_dir.path().join(cli_install::binary_filename());
    fs::write(&target_bin, b"foreign-binary").expect("write foreign");
    let conflict_status = cli_install::inspect_status(&fake_exe, dst_dir.path());
    assert_eq!(conflict_status["conflict"], true);

    let err = cli_install::install_into(&fake_exe, dst_dir.path(), false, false)
        .expect_err("must refuse non-Dimo binary");
    assert_eq!(err.exit_code, ExitCode::Conflict);

    let installed = cli_install::install_into(&fake_exe, dst_dir.path(), true, false)
        .expect("force install");
    assert_eq!(installed["installed"], true);

    let post_status = cli_install::inspect_status(&fake_exe, dst_dir.path());
    assert_eq!(post_status["installed"], true);
    assert_eq!(post_status["conflict"], false);
    assert_eq!(post_status["stale"], false);

    let removed = cli_install::uninstall_from(dst_dir.path()).expect("uninstall");
    assert_eq!(removed["uninstalled"], true);
    assert!(!target_bin.exists());
}

#[test]
fn command_spec_single_source_of_truth_and_command_aware_flags() {
    use std::collections::BTreeSet;

    // 1. RESERVED_OFFICIAL_DOMAINS has no duplicates and covers all declared specs.
    let mut seen = BTreeSet::new();
    for domain in crate::spec::RESERVED_OFFICIAL_DOMAINS {
        assert!(seen.insert(*domain), "duplicate reserved domain: {domain}");
    }
    for required in [
        "status",
        "open",
        "serve",
        "host",
        "agent",
        "search",
        "ask",
        "agent-context",
        "skills",
        "cli",
        "item",
        "worker",
        "bot",
        "group",
        "session",
        "task",
        "worktree",
        "file",
        "terminal",
        "project",
        "env",
        "space",
        "feedback",
        "approval",
        "secret",
        "browser",
        "pulse",
        "workflow",
        "connector",
        "google",
        "slack",
        "linear",
        "github",
        "plugin",
        "x",
        "ext",
        "help",
        "version",
    ] {
        assert!(
            seen.contains(required),
            "RESERVED_OFFICIAL_DOMAINS missing `{required}`"
        );
    }

    for spec in crate::spec::all_commands() {
        assert!(
            seen.contains(spec.domain),
            "CommandSpec domain `{}` not in RESERVED_OFFICIAL_DOMAINS",
            spec.domain
        );
        assert!(!spec.summary.is_empty(), "empty summary on {}", spec.domain);
        assert!(!spec.usage.is_empty(), "empty usage on {}", spec.domain);
    }

    // 2. Command-aware `--tail`: Bool in `session read`, U64 in `plugin logs`.
    let session_read = parse_args(&["session", "read", "conv_1", "--tail"]).expect("session read");
    assert!(session_read.has_bool("tail"));
    assert_eq!(session_read.flag("tail"), None);

    let plugin_logs =
        parse_args(&["plugin", "logs", "acme.notes", "--tail", "50"]).expect("plugin logs");
    assert!(!plugin_logs.has_bool("tail"));
    assert_eq!(plugin_logs.flag_u64("tail").unwrap(), Some(50));

    // 3. Help rendering from spec.rs covers top-level, domain, and subcommand.
    let top = crate::spec::render_top_level_help();
    assert!(top.contains("worktree"));
    assert!(top.contains("connector"));
    assert!(top.contains("plugin"));
    assert!(top.contains("dimo x"));

    let sub_help = crate::spec::render_domain_help("browser", Some("upload"));
    assert!(sub_help.contains("dimo browser upload"));
    assert!(sub_help.contains("--expect-url"));
}

#[tokio::test]
async fn agent_context_schema_domain_filter_and_dynamic_plugin_x_merge() {
    let responder: MockResponder = Arc::new(|req: &RecordedRequest| {
        if req.path == "/api/v1/call/plugin_cli_catalog" {
            return (
                200,
                json!({
                    "data": {
                        "namespaces": [
                            { "namespace": "notes", "status": "unique", "plugin": "acme/notes" },
                            { "namespace": "dup", "status": "conflict", "candidates": ["a/dup", "b/dup"] }
                        ],
                        "commands": [
                            {
                                "namespace": "notes",
                                "plugin": "acme/notes",
                                "name": "sync",
                                "summary": "Sync notes to workspace",
                                "flags": [{ "name": "folder", "type": "string", "required": true }]
                            }
                        ]
                    }
                })
                .to_string(),
            );
        }
        (404, String::new())
    });

    let (base_url, _) = spawn_mock_host(responder).await;
    let client = test_client(&base_url);

    // Full agent-context merges active `dimo x` plugin commands.
    let full_args = parse_args(&["agent-context", "--json"]).unwrap();
    let CommandOutput::Structured(ctx) = dispatch(&full_args, &client).await.expect("ctx") else {
        panic!("expected structured");
    };
    assert_eq!(ctx["schemaVersion"], 1);
    let cmds = ctx["commands"].as_array().expect("commands array");
    assert_eq!(ctx["commandCount"].as_u64().unwrap() as usize, cmds.len());
    assert!(
        cmds.iter()
            .any(|c| c["source"] == "plugin" && c["command"] == "dimo x notes sync"),
        "expected merged plugin command in agent-context"
    );
    assert!(ctx["globalFlags"].as_array().unwrap().len() >= 5);
    assert!(ctx["skillTopics"].as_array().unwrap().len() == 9);

    // Filtered `--domain browser` omits plugin commands and includes only browser specs.
    let filtered_args = parse_args(&["agent-context", "--domain", "browser", "--json"]).unwrap();
    let CommandOutput::Structured(fctx) = dispatch(&filtered_args, &client).await.expect("fctx")
    else {
        panic!("expected structured");
    };
    let fcmds = fctx["commands"].as_array().unwrap();
    assert_eq!(fcmds.len(), 22);
    assert!(fcmds.iter().all(|c| c["domain"] == "browser"));

    // `dimo x --help` appends live active namespaces and conflicts.
    let x_help_args = parse_args(&["x", "--help"]).unwrap();
    let CommandOutput::RawMarkdown(x_help) = dispatch(&x_help_args, &client).await.expect("x help")
    else {
        panic!("expected raw markdown");
    };
    assert!(x_help.contains("ACTIVE PLUGIN NAMESPACES"));
    assert!(x_help.contains("notes"));
    assert!(x_help.contains("[CONFLICT]"));

    // Offline Host: `dimo agent-context` gracefully skips `plugin_cli_catalog` without failing.
    let offline_client = test_client("http://127.0.0.1:9");
    let CommandOutput::Structured(offline_ctx) =
        dispatch(&full_args, &offline_client).await.expect("offline ok")
    else {
        panic!("expected structured");
    };
    assert_eq!(offline_ctx["schemaVersion"], 1);
    assert!(offline_ctx["commandCount"].as_u64().unwrap() > 50);
}

#[tokio::test]
async fn phase1_open_host_validation_and_agent_commands() {
    let responder: MockResponder = Arc::new(|req: &RecordedRequest| {
        if req.path == "/health" {
            return (200, json!({ "status": "ok" }).to_string());
        }
        if let Some(cmd) = req.path.strip_prefix("/api/v1/call/") {
            let data = match cmd {
                "agent_management_bar" => json!([
                    {
                        "agentId": "codex",
                        "displayName": "Codex",
                        "engineMode": "native",
                        "installed": true,
                        "enabled": true,
                        "retired": false,
                        "authStatus": "authenticated"
                    },
                    {
                        "agentId": "legacy_bot",
                        "displayName": "Legacy",
                        "installed": false,
                        "enabled": false,
                        "retired": true
                    }
                ]),
                "agent_capability_catalogs_snapshot" => json!({
                    "codex": { "defaultModel": "gpt-5.4" }
                }),
                "agent_capability_catalog" | "agent_refresh_capability_catalog" => json!({
                    "defaultModel": "gpt-5.4",
                    "controls": [
                        {
                            "id": "model",
                            "defaultValue": "gpt-5.4",
                            "options": [{ "value": "gpt-5.4" }, { "value": "gpt-5.4-mini" }]
                        },
                        {
                            "id": "reasoning_effort",
                            "defaultValue": "high",
                            "options": [{ "value": "low" }, { "value": "high" }]
                        }
                    ]
                }),
                _ => json!({
                    "transport": "call",
                    "command": cmd,
                    "args": req.body["args"],
                }),
            };
            return (200, json!({ "data": data }).to_string());
        }
        (404, String::new())
    });

    let (base_url, recorded) = spawn_mock_host(responder).await;
    let client = test_client(&base_url);

    // 1. dimo open detects already-running Host via /health.
    let CommandOutput::Structured(opened) =
        dispatch(&parse_args(&["open", "--json"]).unwrap(), &client)
            .await
            .expect("open")
    else {
        panic!("expected structured");
    };
    assert_eq!(opened["alreadyRunning"], true);
    assert_eq!(opened["reachable"], true);

    // 2. dimo agent list filters retired agents by default; --all includes them.
    let CommandOutput::Structured(listed) =
        dispatch(&parse_args(&["agent", "list", "--json"]).unwrap(), &client)
            .await
            .expect("agent list")
    else {
        panic!("expected structured");
    };
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["agents"][0]["agentId"], "codex");
    assert_eq!(listed["agents"][0]["defaultModel"], "gpt-5.4");

    let CommandOutput::Structured(listed_all) =
        dispatch(&parse_args(&["agent", "list", "--all", "--json"]).unwrap(), &client)
            .await
            .expect("agent list --all")
    else {
        panic!("expected structured");
    };
    assert_eq!(listed_all["count"], 2);

    // 3. dimo agent models <id> & --refresh.
    let CommandOutput::Structured(models) = dispatch(
        &parse_args(&["agent", "models", "codex", "--json"]).unwrap(),
        &client,
    )
    .await
    .expect("agent models")
    else {
        panic!("expected structured");
    };
    assert_eq!(models["defaultModel"], "gpt-5.4");
    assert_eq!(models["models"].as_array().unwrap().len(), 2);
    assert_eq!(models["reasoningControls"].as_array().unwrap().len(), 1);

    let _ = dispatch(
        &parse_args(&["agent", "models", "codex", "--refresh", "--json"]).unwrap(),
        &client,
    )
    .await
    .expect("agent models --refresh");

    // 4. dimo agent detail & install.
    let CommandOutput::Structured(detail) = dispatch(
        &parse_args(&["agent", "detail", "codex", "--json"]).unwrap(),
        &client,
    )
    .await
    .expect("agent detail")
    else {
        panic!("expected structured");
    };
    assert_eq!(detail["command"], "agent_management_detail");
    assert_eq!(detail["args"]["agentId"], "codex");

    let CommandOutput::Structured(inst) = dispatch(
        &parse_args(&["agent", "install", "codex", "--yes", "--json"]).unwrap(),
        &client,
    )
    .await
    .expect("agent install")
    else {
        panic!("expected structured");
    };
    assert_eq!(inst["command"], "agent_registry_add_and_install");
    assert_eq!(inst["args"]["agentId"], "codex");
    assert_eq!(inst["args"]["yes"], true);

    // 5. Invalid `dimo host` subcommand fails with InvalidArgs.
    let bad_host = parse_args(&["host", "unknown-op"]).unwrap();
    let err = dispatch(&bad_host, &client).await.unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InvalidArgs);

    // Verify `--refresh` calls `agent_refresh_capability_catalog` directly with canonical `agentId`.
    let reqs = recorded.lock().unwrap();
    assert!(reqs.iter().any(|r| {
        r.path == "/api/v1/call/agent_refresh_capability_catalog"
            && r.body["args"]["agentId"] == "codex"
            && r.body["args"].get("agentType").is_none()
    }));
}

#[tokio::test]
async fn phase2_workbench_worktree_file_terminal_and_browser_deepening() {
    let (base_url, recorded) = spawn_mock_host(default_mock_responder()).await;
    let client = test_client(&base_url);

    let cases: Vec<(Vec<&str>, &str, &str)> = vec![
        // Expanded worktree
        (vec!["worktree", "list", "--limit", "5"], "call", "get_workspaces"),
        (vec!["worktree", "list", "--project", "proj_1"], "call", "get_project_workspaces"),
        (vec!["worktree", "show", "ws_42"], "call", "get_workspace"),
        (vec!["worktree", "create", "--project", "proj_1", "--branch", "feat/x", "--base-ref", "main"], "call", "worktree_create"),
        (vec!["worktree", "rm", "ws_42", "--force"], "call", "delete_workspace"),
        (vec!["worktree", "git-status", "ws_42"], "call", "get_workspace_git_status"),
        (vec!["worktree", "diff", "ws_42", "--file", "src/main.rs"], "call", "get_workspace_file_diffs"),
        (vec!["worktree", "ps", "--limit", "10", "--project", "proj_1"], "call", "workspace_ps"),
        // File
        (vec!["file", "open", "src/main.rs", "--line", "10", "--column", "2", "--focus"], "call", "ui.open_file"),
        (vec!["file", "diff", "src/main.rs", "--staged", "--workspace", "ws_42"], "call", "ui.open_diff"),
        (vec!["file", "open-changed", "--mode", "both", "--focus"], "call", "ui.open_changed_files"),
        // Terminal
        (vec!["terminal", "list", "--workspace", "ws_42"], "call", "terminal_list"),
        (vec!["terminal", "create", "--workspace", "ws_42", "--title", "Dev", "--command", "cargo test"], "call", "create_terminal"),
        (vec!["terminal", "read", "term_1", "--lines", "40"], "call", "terminal_snapshot"),
        (vec!["terminal", "send", "term_1", "--text", "ls", "--enter"], "call", "terminal_send"),
        (vec!["terminal", "send", "term_1", "--interrupt"], "call", "terminal_send"),
        (vec!["terminal", "wait", "term_1", "--for", "pattern", "--pattern", "READY", "--timeout", "5"], "call", "terminal_wait"),
        (vec!["terminal", "close", "term_1"], "call", "close_terminal"),
        // 8 new CLI-native browser operations route directly through `browser.dispatch`
        (vec!["browser", "upload", "--ref", "e5", "--files", "a.pdf,b.png", "--expect-url", "https://app.test/up"], "call", "browser.dispatch"),
        (vec!["browser", "dialog", "accept", "--text", "ok", "--tab", "t1"], "call", "browser.dispatch"),
        (vec!["browser", "wait", "--selector", "#done", "--idle", "--timeout", "3000"], "call", "browser.dispatch"),
        (vec!["browser", "storage", "local", "set", "--key", "k1", "--value", "v1"], "call", "browser.dispatch"),
        (vec!["browser", "cookie", "list", "--domain", "example.com"], "call", "browser.dispatch"),
        (vec!["browser", "pdf", "--out", "out.pdf", "--tab", "t1"], "call", "browser.dispatch"),
        (vec!["browser", "profile", "create", "--name", "work"], "call", "browser.dispatch"),
        (vec!["browser", "annotations", "--tab", "t1"], "call", "browser.dispatch"),
        (vec!["browser", "click", "e1", "--expect-url", "https://app.test"], "mcp", "browser_click"),
        (vec!["browser", "type", "e2", "hi", "--expect-url", "https://app.test"], "mcp", "browser_type"),
        (vec!["browser", "press", "Enter", "--expect-url", "https://app.test"], "mcp", "browser_press_key"),
        (vec!["browser", "select", "e3", "opt", "--expect-url", "https://app.test"], "mcp", "browser_select_option"),
        (vec!["browser", "eval", "1+1", "--expect-url", "https://app.test"], "mcp", "browser_eval"),
    ];

    for (argv, expected_transport, expected_target) in cases {
        let parsed = parse_args(&argv).unwrap_or_else(|e| panic!("parse {:?}: {}", argv, e.message));
        let CommandOutput::Structured(data) = dispatch(&parsed, &client)
            .await
            .unwrap_or_else(|e| panic!("dispatch {:?}: {}", argv, e.message))
        else {
            panic!("expected structured for {:?}", argv);
        };
        assert_eq!(data["transport"].as_str(), Some(expected_transport), "for {:?}", argv);
        match expected_transport {
            "call" => assert_eq!(data["command"].as_str(), Some(expected_target), "for {:?}", argv),
            "mcp" => assert_eq!(data["tool"].as_str(), Some(expected_target), "for {:?}", argv),
            _ => unreachable!(),
        }
    }

    // Verify worktree create with --agent invokes both worktree_create and conversation_create.
    let CommandOutput::Structured(created_combo) = dispatch(
        &parse_args(&[
            "worktree",
            "create",
            "--project",
            "proj_1",
            "--branch",
            "feat/combo",
            "--agent",
            "codex",
            "--prompt",
            "Build feature",
        ])
        .unwrap(),
        &client,
    )
    .await
    .expect("worktree create + agent")
    else {
        panic!("expected structured");
    };
    assert_eq!(created_combo["workspace"]["command"], "worktree_create");
    assert_eq!(created_combo["conversation"]["command"], "conversation_create");
    assert_eq!(created_combo["conversation"]["args"]["agentId"], "codex");

    // Verify `--expect-url`, `--files`, and `outPath` on recorded `browser.dispatch` requests.
    let reqs = recorded.lock().unwrap();
    let upload_req = reqs
        .iter()
        .find(|r| {
            r.path == "/api/v1/call/browser.dispatch"
                && r.body["args"]["operation"] == "browser_upload"
        })
        .expect("browser_upload recorded");
    assert_eq!(
        upload_req.body["args"]["input"]["files"],
        json!(["a.pdf", "b.png"])
    );
    assert_eq!(
        upload_req.body["args"]["input"]["expectUrl"],
        "https://app.test/up"
    );
    let pdf_req = reqs
        .iter()
        .find(|r| {
            r.path == "/api/v1/call/browser.dispatch"
                && r.body["args"]["operation"] == "browser_pdf"
        })
        .expect("browser_pdf recorded");
    assert_eq!(pdf_req.body["args"]["input"]["outPath"], "out.pdf");
}

#[tokio::test]
async fn phase3_connectors_and_saas_shortcuts() {
    let (base_url, _) = spawn_mock_host(default_mock_responder()).await;
    let client = test_client(&base_url);

    // Universal connector gateway
    let CommandOutput::Structured(list_out) = dispatch(
        &parse_args(&["connector", "list", "--provider", "google"]).unwrap(),
        &client,
    )
    .await
    .expect("connector list")
    else {
        panic!("expected structured");
    };
    assert_eq!(list_out["command"], "connector.list");
    assert_eq!(list_out["args"]["provider"], "google");

    let CommandOutput::Structured(tools_out) =
        dispatch(&parse_args(&["connector", "tools", "slack"]).unwrap(), &client)
            .await
            .expect("connector tools")
    else {
        panic!("expected structured");
    };
    assert_eq!(tools_out["command"], "connector.list");
    assert_eq!(tools_out["args"]["provider"], "slack");

    let CommandOutput::Structured(call_out) = dispatch(
        &parse_args(&[
            "connector",
            "call",
            "slack",
            "slack_list_channels",
            "--payload",
            "{\"limit\":10}",
        ])
        .unwrap(),
        &client,
    )
    .await
    .expect("connector call")
    else {
        panic!("expected structured");
    };
    assert_eq!(call_out["command"], "connector.call");
    assert_eq!(call_out["args"]["provider"], "slack");
    assert_eq!(call_out["args"]["tool"], "slack_list_channels");
    assert_eq!(call_out["args"]["arguments"]["limit"], 10);

    // Google status -> connector.list
    let CommandOutput::Structured(g_status) =
        dispatch(&parse_args(&["google", "status"]).unwrap(), &client)
            .await
            .expect("google status")
    else {
        panic!("expected structured");
    };
    assert_eq!(g_status["command"], "connector.list");
    assert_eq!(g_status["args"]["provider"], "google");

    // All ergonomic SaaS shortcuts -> connector.call with exact provider + tool names.
    let tool_cases: Vec<(Vec<&str>, &str, &str)> = vec![
        // Google (14 tools)
        (vec!["google", "mail", "search", "is:unread", "--max-results", "5"], "google", "gmail_search_messages"),
        (vec!["google", "mail", "read", "msg_1"], "google", "gmail_get_message"),
        (vec!["google", "mail", "draft", "--to", "a@b.com", "--subject", "Hi", "--body", "Body"], "google", "gmail_create_draft"),
        (vec!["google", "mail", "send", "--draft-id", "drf_1"], "google", "gmail_send_message"),
        (vec!["google", "calendar", "list", "--max-results", "10"], "google", "google_calendar_list_events"),
        (vec!["google", "calendar", "create", "--summary", "Sync", "--start", "2026-12-11T10:00:00Z", "--end", "2026-12-11T11:00:00Z"], "google", "google_calendar_create_event"),
        (vec!["google", "calendar", "update", "ev_1", "--summary", "Updated"], "google", "google_calendar_update_event"),
        (vec!["google", "calendar", "delete", "ev_1"], "google", "google_calendar_delete_event"),
        (vec!["google", "drive", "search", "Q4"], "google", "google_drive_search_files"),
        (vec!["google", "drive", "read", "file_1"], "google", "google_drive_read_file"),
        (vec!["google", "docs", "append", "doc_1", "--text", "Notes"], "google", "google_docs_append_text"),
        (vec!["google", "sheets", "read", "sheet_1", "Sheet1!A1:B5"], "google", "google_sheets_read_range"),
        (vec!["google", "sheets", "update", "sheet_1", "Sheet1!A1:B1", "--values", "[[\"a\",\"b\"]]"], "google", "google_sheets_update_range"),
        (vec!["google", "contacts", "search", "alice", "--limit", "5"], "google", "google_contacts_search"),
        // Slack (5 tools)
        (vec!["slack", "channels", "--limit", "20"], "slack", "slack_list_channels"),
        (vec!["slack", "users", "--limit", "20"], "slack", "slack_list_users"),
        (vec!["slack", "read", "C123", "--limit", "15"], "slack", "slack_read_channel_history"),
        (vec!["slack", "post", "C123", "--text", "Hello", "--thread-ts", "123.456"], "slack", "slack_post_message"),
        (vec!["slack", "search", "deploy", "--count", "10"], "slack", "slack_search_messages"),
        // Linear (6 tools)
        (vec!["linear", "teams"], "linear", "linear_list_teams"),
        (vec!["linear", "search", "auth", "--limit", "10"], "linear", "linear_search_issues"),
        (vec!["linear", "get", "ENG-123"], "linear", "linear_get_issue"),
        (vec!["linear", "create", "--team", "team_1", "--title", "Bug", "--priority", "2"], "linear", "linear_create_issue"),
        (vec!["linear", "update", "ENG-123", "--title", "Fixed", "--priority", "1"], "linear", "linear_update_issue"),
        (vec!["linear", "comment", "ENG-123", "--body", "Done"], "linear", "linear_add_comment"),
        // GitHub (8 tools)
        (vec!["github", "repos", "--per-page", "10"], "github", "github_list_repos"),
        (vec!["github", "file", "acme/app", "README.md", "--ref", "main"], "github", "github_get_file"),
        (vec!["github", "issues", "repo:acme/app is:open"], "github", "github_search_issues"),
        (vec!["github", "issue-get", "acme/app", "42"], "github", "github_get_issue"),
        (vec!["github", "issue-create", "acme/app", "--title", "Crash", "--label", "bug"], "github", "github_create_issue"),
        (vec!["github", "comment", "acme/app", "42", "--body", "Fixed"], "github", "github_add_comment"),
        (vec!["github", "prs", "acme/app", "--state", "open"], "github", "github_list_prs"),
        (vec!["github", "runs", "acme/app", "--per-page", "5"], "github", "github_list_workflow_runs"),
    ];

    for (argv, expected_provider, expected_tool) in tool_cases {
        let parsed = parse_args(&argv).unwrap_or_else(|e| panic!("parse {:?}: {}", argv, e.message));
        let CommandOutput::Structured(data) = dispatch(&parsed, &client)
            .await
            .unwrap_or_else(|e| panic!("dispatch {:?}: {}", argv, e.message))
        else {
            panic!("expected structured for {:?}", argv);
        };
        assert_eq!(data["command"], "connector.call", "for {:?}", argv);
        assert_eq!(data["args"]["provider"], expected_provider, "for {:?}", argv);
        assert_eq!(data["args"]["tool"], expected_tool, "for {:?}", argv);
    }
}

#[tokio::test]
async fn phase4_plugin_runtime_and_isolated_dimo_x_routing() {
    let (base_url, _) = spawn_mock_host(default_mock_responder()).await;
    let client = test_client(&base_url);

    let dir = tempfile::tempdir().expect("tempdir");
    let payload_file = dir.path().join("note.txt");
    fs::write(&payload_file, "hello from file").unwrap();
    let at_file = format!("@{}", payload_file.display());

    // 1. Plugin runtime HostCommandRegistry routes
    let plugin_cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["plugin", "list"], "plugin_control_catalog"),
        (vec!["plugin", "info", "acme.notes"], "plugin_product_detail"),
        (vec!["plugin", "enable", "acme.notes"], "plugin_control_set_enabled"),
        (vec!["plugin", "disable", "acme.notes"], "plugin_control_set_enabled"),
        (vec!["plugin", "install", "./local-plugin"], "plugin_control_import"),
        (vec!["plugin", "install", "acme/notes", "--tag", "v1.2.0"], "plugin_marketplace_install"),
        (vec!["plugin", "update", "acme.notes"], "plugin_control_update"),
        (vec!["plugin", "uninstall", "acme.notes", "--delete-data"], "plugin_control_uninstall"),
        (vec!["plugin", "logs", "acme.notes", "--tail", "25"], "plugin_control_logs"),
        (vec!["plugin", "doctor", "acme.notes"], "plugin_control_diagnostics"),
        (vec!["plugin", "marketplace", "notes"], "plugin_marketplace_catalog"),
        (vec!["plugin", "mcp-status", "acme.notes"], "plugin_mcp_status"),
        (vec!["plugin", "invoke", "acme.notes", "sync", "--payload", "{\"full\":true}"], "plugin_command_invoke"),
        (vec!["plugin", "cli-alias", "list"], "plugin_cli_alias_list"),
        (vec!["plugin", "cli-alias", "set", "notes", "acme/notes"], "plugin_cli_alias_set"),
        (vec!["plugin", "cli-alias", "clear", "notes"], "plugin_cli_alias_clear"),
    ];

    for (argv, expected_cmd) in plugin_cases {
        let parsed = parse_args(&argv).unwrap_or_else(|e| panic!("parse {:?}: {}", argv, e.message));
        let CommandOutput::Structured(data) = dispatch(&parsed, &client)
            .await
            .unwrap_or_else(|e| panic!("dispatch {:?}: {}", argv, e.message))
        else {
            panic!("expected structured for {:?}", argv);
        };
        assert_eq!(data["command"], expected_cmd, "for {:?}", argv);
    }

    // Verify uninstall `--delete-data` sets `retainData: false`.
    let CommandOutput::Structured(uninst) = dispatch(
        &parse_args(&["plugin", "uninstall", "acme.notes", "--delete-data"]).unwrap(),
        &client,
    )
    .await
    .unwrap()
    else {
        panic!("expected structured");
    };
    assert_eq!(uninst["args"]["retainData"], false);

    // 2. `dimo x` and `dimo x list` -> `plugin_cli_catalog`.
    for argv in [vec!["x"], vec!["x", "list"]] {
        let CommandOutput::Structured(cat) =
            dispatch(&parse_args(&argv).unwrap(), &client).await.unwrap()
        else {
            panic!("expected structured");
        };
        assert_eq!(cat["command"], "plugin_cli_catalog");
    }

    // 3. `dimo x <namespace> <subcmd>` -> `plugin_cli_invoke` with kind=namespace.
    let CommandOutput::Structured(ns_inv) = dispatch(
        &parse_args(&[
            "x",
            "notes",
            "sync",
            "--folder",
            "inbox",
            "--text",
            &at_file,
            "--verbose",
        ])
        .unwrap(),
        &client,
    )
    .await
    .expect("dimo x namespace")
    else {
        panic!("expected structured");
    };
    assert_eq!(ns_inv["command"], "plugin_cli_invoke");
    assert_eq!(ns_inv["args"]["target"], json!({ "kind": "namespace", "namespace": "notes" }));
    assert_eq!(ns_inv["args"]["subcommand"], "sync");
    assert_eq!(ns_inv["args"]["arguments"]["folder"], "inbox");
    assert_eq!(ns_inv["args"]["arguments"]["text"], "hello from file");
    assert_eq!(ns_inv["args"]["arguments"]["verbose"], true);

    // 4. `dimo x <publisher>/<plugin-id> <subcmd>` -> `plugin_cli_invoke` with kind=canonical.
    let CommandOutput::Structured(can_inv) = dispatch(
        &parse_args(&[
            "x",
            "acme/notes",
            "create",
            "--meta",
            "{\"tag\":\"v1\"}",
            "--json",
        ])
        .unwrap(),
        &client,
    )
    .await
    .expect("dimo x canonical")
    else {
        panic!("expected structured");
    };
    assert_eq!(can_inv["command"], "plugin_cli_invoke");
    assert_eq!(
        can_inv["args"]["target"],
        json!({ "kind": "canonical", "plugin": "acme/notes" })
    );
    assert_eq!(can_inv["args"]["subcommand"], "create");
    assert_eq!(can_inv["args"]["arguments"]["meta"], json!({ "tag": "v1" }));
}

#[test]
fn zero_hardcoded_plugin_ids_in_dimo_cli_sources() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_dir = manifest_dir.join("src");
    let forbidden_a = ["dimo", "plugin", "computer", "use"].join("-");
    let forbidden_b = ["computer", "use"].join("-");

    fn check_dir(dir: &std::path::Path, forbidden_a: &str, forbidden_b: &str) {
        for entry in fs::read_dir(dir).expect("read dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                check_dir(&path, forbidden_a, forbidden_b);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let text = fs::read_to_string(&path).expect("read rs");
                assert!(
                    !text.contains(forbidden_a),
                    "Hardcoded plugin ID found in {}",
                    path.display()
                );
                assert!(
                    !text.contains(forbidden_b),
                    "Hardcoded plugin reference found in {}",
                    path.display()
                );
            }
        }
    }

    check_dir(&src_dir, &forbidden_a, &forbidden_b);
}
