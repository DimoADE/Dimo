use serde_json::Value;

use super::*;

#[test]
fn copied_diagnostics_include_only_declared_checks_and_path() {
    let agent_id = AgentId::parse("codex").unwrap();
    let sections = vec![section(
        "runtime",
        "agents.environmentDiagnosticRuntime",
        vec![check(
            "shell",
            "agents.environmentDiagnosticShell",
            "/bin/zsh".to_string(),
            AgentEnvironmentDiagnosticLevel::Info,
            None,
        )],
    )];
    let report = render_plain_text(
        &agent_id,
        "ok",
        &sections,
        "2026-08-05T00:00:00Z",
        &[PathBuf::from("/usr/bin")],
    );
    assert!(report.contains("agent: codex"));
    assert!(report.contains("shell [Info]: /bin/zsh"));
    assert!(report.contains("/usr/bin"));
    assert!(!report.contains("API_KEY"));
}

#[test]
fn dependency_requirement_uses_minimum_version() {
    assert!(dependency_version_ok(">=18.0.0", "v20.11.0"));
    assert!(!dependency_version_ok(">=20.0.0", "v18.0.0"));
}

#[test]
fn empty_environment_projects_entries_array_not_raw_object() {
    let view = project_agent_environment(AgentId::parse("codex").unwrap(), &HashMap::new());
    let value = serde_json::to_value(&view).expect("serialize");
    assert!(value.get("entries").and_then(Value::as_array).is_some());
    assert_eq!(view.entries.len(), 0);
    assert!(!view.revision.is_empty());
}

#[test]
fn secret_environment_values_are_masked() {
    let mut environment = HashMap::new();
    environment.insert("MODEL".to_string(), "gpt-5".to_string());
    environment.insert("OPENAI_API_KEY".to_string(), "sk-secret".to_string());
    let view = project_agent_environment(AgentId::parse("codex").unwrap(), &environment);
    let model = view
        .entries
        .iter()
        .find(|entry| entry.name == "MODEL")
        .expect("model");
    let secret = view
        .entries
        .iter()
        .find(|entry| entry.name == "OPENAI_API_KEY")
        .expect("secret");
    assert_eq!(model.value.as_deref(), Some("gpt-5"));
    assert!(!model.secret);
    assert_eq!(secret.value, None);
    assert!(secret.secret);
    assert_eq!(secret.masked_value.as_deref(), Some("••••••••"));
}

fn replacement_mutation(
    path: &Path,
    expected: &[u8],
    replacement: &[u8],
) -> NativeFileMutation {
    NativeFileMutation {
        path: path.to_path_buf(),
        expected: Some(expected.to_vec()),
        replacement: Some(replacement.to_vec()),
        sensitive: false,
    }
}

#[tokio::test]
async fn a_failed_launch_takes_the_configuration_transition_back() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config.toml");
    let original = b"default_model = \"dimo\"\n".to_vec();
    tokio::fs::write(&path, &original).await.unwrap();

    let error = apply_config_transition_then(
        vec![replacement_mutation(
            &path,
            &original,
            b"default_model = \"kimi\"\n",
        )],
        || async {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no terminal emulator",
            ))
        },
    )
    .await
    .unwrap_err();

    assert!(error.envelope().message.contains("no terminal emulator"));
    assert_eq!(tokio::fs::read(&path).await.unwrap(), original);
}

#[tokio::test]
async fn a_failed_launch_recreates_a_credential_the_transition_removed() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("kimi-code.json");
    let original = br#"{"access_token":"dimo-local-gate"}"#.to_vec();
    tokio::fs::write(&path, &original).await.unwrap();

    apply_config_transition_then(
        vec![NativeFileMutation {
            path: path.clone(),
            expected: Some(original.clone()),
            replacement: None,
            sensitive: true,
        }],
        || async { Err(std::io::Error::other("no terminal emulator")) },
    )
    .await
    .unwrap_err();

    assert_eq!(tokio::fs::read(&path).await.unwrap(), original);
}

#[tokio::test]
async fn a_failed_launch_cancels_the_registered_account_flow() {
    let temp = tempfile::tempdir().unwrap();
    let kimi_home = temp.path().join("kimi");
    tokio::fs::create_dir_all(&kimi_home).await.unwrap();
    tokio::fs::write(kimi_home.join("config.toml"), "= not toml =")
        .await
        .unwrap();
    let agent_id = AgentId::parse("kimi_code").unwrap();
    let environment = HashMap::from([(
        "KIMI_CODE_HOME".to_string(),
        kimi_home.display().to_string(),
    )]);
    let result_path = temp.path().join("flow.exit");
    account_flow::register_account_flow(
        &agent_id,
        "login",
        ProfileManagementActionKind::Login,
        result_path.clone(),
    );

    launch_watched_management_action_for_instance(
        &agent_id,
        None,
        "login",
        &environment,
        "kimi acp --login",
        Some(&result_path),
    )
    .await
    .unwrap_err();

    assert!(account_flow::peek_account_flow(&agent_id).is_none());
}

#[tokio::test]
async fn a_transition_that_launches_stays_applied() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("config.toml");
    let original = b"default_model = \"dimo\"\n".to_vec();
    tokio::fs::write(&path, &original).await.unwrap();

    apply_config_transition_then(
        vec![replacement_mutation(&path, &original, b"")],
        || async { Ok(()) },
    )
    .await
    .unwrap();

    assert!(tokio::fs::read(&path).await.unwrap().is_empty());
}

#[test]
fn management_terminal_receives_saved_home_but_never_saved_secrets() {
    let environment = HashMap::from([
        ("CODEX_HOME".to_string(), "/tmp/codex home".to_string()),
        (
            "OPENAI_BASE_URL".to_string(),
            "https://example.test".to_string(),
        ),
        ("OPENAI_API_KEY".to_string(), "sk-secret".to_string()),
    ]);

    let assignments = management_environment_assignments(&environment).join(" ");

    assert!(assignments.contains("CODEX_HOME"));
    assert!(assignments.contains("OPENAI_BASE_URL"));
    assert!(!assignments.contains("OPENAI_API_KEY"));
    assert!(!assignments.contains("sk-secret"));
}

#[tokio::test]
async fn openclaw_gateway_endpoint_resolves_env_config_and_default() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();

    let default_ep = resolve_openclaw_gateway_endpoint(Some(home), &HashMap::new()).await;
    assert_eq!(default_ep.connect_addr, OPENCLAW_DEFAULT_GATEWAY_ENDPOINT);
    assert!(default_ep.is_local);

    let openclaw_dir = home.join(".openclaw");
    tokio::fs::create_dir_all(&openclaw_dir).await.unwrap();
    tokio::fs::write(
        openclaw_dir.join("openclaw.json"),
        br#"{"gateway":{"remote":{"url":"ws://127.0.0.1:19999/ws"}}}"#,
    )
    .await
    .unwrap();
    let from_config = resolve_openclaw_gateway_endpoint(Some(home), &HashMap::new()).await;
    assert_eq!(from_config.connect_addr, "127.0.0.1:19999");
    assert!(from_config.is_local);

    let env = HashMap::from([(
        "OPENCLAW_GATEWAY_URL".to_string(),
        "https://gw.example.com:8443/acp".to_string(),
    )]);
    let from_env = resolve_openclaw_gateway_endpoint(Some(home), &env).await;
    assert_eq!(from_env.connect_addr, "gw.example.com:8443");
    assert!(!from_env.is_local);
}

#[tokio::test]
async fn openclaw_gateway_tcp_probe_distinguishes_listening_from_closed() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let listening_ep = parse_openclaw_gateway_endpoint(&format!("ws://{addr}")).unwrap();
    let listening_probe = probe_openclaw_gateway_endpoint(listening_ep).await;
    assert!(listening_probe.reachable);
    assert!(listening_probe.error.is_none());

    drop(listener);
    let closed_ep = parse_openclaw_gateway_endpoint(&format!("ws://{addr}")).unwrap();
    let closed_probe = probe_openclaw_gateway_endpoint(closed_ep).await;
    assert!(!closed_probe.reachable);
    assert!(closed_probe.error.is_some());
}

#[tokio::test]
async fn openclaw_gateway_endpoint_supports_json5_local_port_and_overrides() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let openclaw_dir = home.join(".openclaw");
    tokio::fs::create_dir_all(&openclaw_dir).await.unwrap();

    // JSON5 comments, trailing commas, and local mode overriding stale remote.url
    tokio::fs::write(
        openclaw_dir.join("openclaw.json"),
        br#"{
            // local gateway on custom port
            "gateway": {
                "mode": "local",
                "port": 19001,
                /* stale remote entry must not override local mode */
                "remote": {
                    "url": "wss://stale.example.com:18789",
                },
            },
        }"#,
    )
    .await
    .unwrap();
    let local_port = resolve_openclaw_gateway_endpoint(Some(home), &HashMap::new()).await;
    assert_eq!(local_port.connect_addr, "127.0.0.1:19001");
    assert!(local_port.is_local);

    // OPENCLAW_GATEWAY_PORT takes precedence over config gateway.port
    let env_port = HashMap::from([("OPENCLAW_GATEWAY_PORT".to_string(), "19002".to_string())]);
    let from_env_port = resolve_openclaw_gateway_endpoint(Some(home), &env_port).await;
    assert_eq!(from_env_port.connect_addr, "127.0.0.1:19002");
    assert!(from_env_port.is_local);

    // OPENCLAW_CONFIG_PATH points directly to an alternate config with custom bind host
    let custom_cfg = temp.path().join("custom-openclaw.json");
    tokio::fs::write(
        &custom_cfg,
        br#"{"gateway":{"bind":"custom","customBindHost":"192.168.10.5","port":"19444"}}"#,
    )
    .await
    .unwrap();
    let env_cfg = HashMap::from([(
        "OPENCLAW_CONFIG_PATH".to_string(),
        custom_cfg.display().to_string(),
    )]);
    let from_custom = resolve_openclaw_gateway_endpoint(Some(home), &env_cfg).await;
    assert_eq!(from_custom.connect_addr, "192.168.10.5:19444");
    assert!(!from_custom.is_local);
}

#[tokio::test]
async fn openclaw_gateway_local_probe_detects_ipv6_loopback_listener() {
    let Ok(listener) = tokio::net::TcpListener::bind("[::1]:0").await else {
        return;
    };
    let port = listener.local_addr().unwrap().port();
    let endpoint = OpenClawGatewayEndpoint {
        display: format!("127.0.0.1:{port}"),
        connect_addr: format!("127.0.0.1:{port}"),
        is_local: true,
    };
    let probe = probe_openclaw_gateway_endpoint(endpoint).await;
    assert!(
        probe.reachable,
        "local probe must detect IPv6 loopback [::1]:{port}, got error: {:?}",
        probe.error
    );
}

#[tokio::test]
async fn probe_candidate_executable_health_rejects_broken_darwin_arm64_enoent() {
    let temp = tempfile::tempdir().unwrap();
    #[cfg(windows)]
    let script = {
        let path = temp.path().join("grok.cmd");
        tokio::fs::write(
            &path,
            "@echo off\r\necho Error: spawn C:\\x\\vendor\\darwin-arm64\\grok ENOENT 1>&2\r\nexit /b 1\r\n",
        )
        .await
        .unwrap();
        path
    };
    #[cfg(not(windows))]
    let script = {
        use std::os::unix::fs::PermissionsExt;
        let path = temp.path().join("grok");
        tokio::fs::write(
            &path,
            "#!/bin/sh\necho 'Error: spawn /opt/vendor/darwin-arm64/grok ENOENT' >&2\nexit 1\n",
        )
        .await
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };

    let err = probe_candidate_executable_health(&script, &["--version"])
        .await
        .expect_err("broken darwin-arm64 ENOENT executable must be rejected");
    assert!(
        err.contains("ENOENT") && err.contains("darwin-arm64"),
        "unexpected probe error detail: {err}"
    );
}
