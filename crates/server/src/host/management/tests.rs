use super::*;

async fn probe_pool(
    agent_id: &str,
    lifecycle: &str,
    authentication: &str,
    authentication_required: i64,
) -> db::DbPool {
    db::models::agent_host_store::create_test_agent_probe_pool(
        agent_id,
        lifecycle,
        authentication,
        authentication_required,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn persisting_api_key_observation_clears_needs_auth() {
    let pool = probe_pool("claude_code", "needs_auth", "not_logged_in", 1).await;
    let agent_id = AgentId::parse("claude_code").unwrap();
    persist_authentication_probe(&pool, &agent_id, AgentAuthenticationStatus::ApiKey)
        .await
        .unwrap();
    let row = db::models::agent_host_store::find_agent_probe_auth_state(&pool, agent_id.as_str())
        .await
        .unwrap()
        .expect("agent_probe row");
    assert_eq!(
        (
            row.lifecycle,
            row.authentication,
            row.authentication_required
        ),
        ("ready".into(), "api_key".into(), false)
    );
}

#[tokio::test]
async fn codebuddy_subscription_preflight_and_probe_do_not_require_static_account_evidence() {
    let pool = probe_pool("codebuddy", "needs_auth", "not_logged_in", 1).await;
    let agent_id = AgentId::parse("codebuddy").unwrap();
    persist_authentication_probe(&pool, &agent_id, AgentAuthenticationStatus::NotLoggedIn)
        .await
        .unwrap();
    let row = db::models::agent_host_store::find_agent_probe_auth_state(&pool, agent_id.as_str())
        .await
        .unwrap()
        .expect("agent_probe row");
    assert_eq!(
        (
            row.lifecycle,
            row.authentication,
            row.authentication_required
        ),
        ("ready".into(), "not_logged_in".into(), false)
    );

    let temp = tempfile::tempdir().unwrap();
    let env = HashMap::from([
        (
            "CODEBUDDY_CONFIG_DIR".to_string(),
            temp.path().display().to_string(),
        ),
        (
            "CODEBUDDY_AUTH_MODE".to_string(),
            "official_subscription".to_string(),
        ),
    ]);
    let item = auth_mode_preflight_item(
        &pool,
        &agent_id,
        &env,
        AgentAuthenticationStatus::NotLoggedIn,
    )
    .await
    .unwrap()
    .expect("codebuddy auth mode preflight item");
    assert_eq!(item.status, "pass");
    assert_eq!(item.version.as_deref(), Some("official_subscription"));

    let api_env = HashMap::from([
        (
            "CODEBUDDY_CONFIG_DIR".to_string(),
            temp.path().display().to_string(),
        ),
        (
            "CODEBUDDY_AUTH_MODE".to_string(),
            "official_api".to_string(),
        ),
    ]);
    let api_item = auth_mode_preflight_item(
        &pool,
        &agent_id,
        &api_env,
        AgentAuthenticationStatus::NotLoggedIn,
    )
    .await
    .unwrap()
    .expect("codebuddy official_api preflight item");
    assert_eq!(api_item.status, "fail");
}

async fn lock_pool(agent_id: &str, components: &[(&str, &Path)]) -> db::DbPool {
    db::models::agent_host_store::create_test_agent_lock_pool(agent_id, components)
        .await
        .unwrap()
}

fn two_entry_action() -> agents::ProfileManagementAction {
    agents::ProfileManagementAction {
        id: "login",
        label: "登录",
        description: "登录",
        kind: ProfileManagementActionKind::Login,
        programs: &[
            agents::ProfileManagementProgram {
                program: "dimo-test-agent-cli",
                args: &["cli-login"],
            },
            agents::ProfileManagementProgram {
                program: "dimo-test-agent-acp",
                args: &["--cli", "adapter-login"],
            },
        ],
        url: None,
    }
}

#[tokio::test]
async fn management_action_falls_back_to_the_adapter_entry_point() {
    let temp = tempfile::tempdir().unwrap();
    let adapter = temp.path().join("dimo-test-agent-acp.cmd");
    std::fs::write(&adapter, []).unwrap();
    let pool = lock_pool("dimo_test_agent", &[("acp_adapter", &adapter)]).await;
    let agent_id = AgentId::parse("dimo_test_agent").unwrap();

    let resolved =
        resolve_management_action_program(&pool, &agent_id, &two_entry_action(), &HashMap::new())
            .await
            .expect("the adapter entry point resolves");

    assert_eq!(resolved.path, adapter);
    assert_eq!(resolved.args, vec!["--cli", "adapter-login"]);
}

#[tokio::test]
async fn management_action_prefers_the_standalone_cli_entry_point() {
    let temp = tempfile::tempdir().unwrap();
    let cli = temp.path().join("dimo-test-agent-cli.cmd");
    std::fs::write(&cli, []).unwrap();
    let pool = lock_pool("dimo_test_agent", &[("agent_runtime", &cli)]).await;
    let agent_id = AgentId::parse("dimo_test_agent").unwrap();

    let resolved =
        resolve_management_action_program(&pool, &agent_id, &two_entry_action(), &HashMap::new())
            .await
            .expect("the standalone entry point resolves");

    assert_eq!(resolved.path, cli);
    assert_eq!(resolved.args, vec!["cli-login"]);
}

#[tokio::test]
async fn antigravity_missing_acp_token_clears_stale_recorded_account() {
    let pool = probe_pool("antigravity", "ready", "account", 1).await;
    let temp = tempfile::tempdir().unwrap();
    let agent_id = AgentId::parse("antigravity").unwrap();
    let env = HashMap::from([("GEMINI_HOME".to_string(), temp.path().display().to_string())]);

    let observed = observed_authentication(&pool, &agent_id, &env).await;
    assert_eq!(observed, AgentAuthenticationStatus::NotLoggedIn);
}

#[tokio::test]
async fn antigravity_logout_removes_acp_token_and_marks_signed_out() {
    let pool = probe_pool("antigravity", "ready", "account", 1).await;
    let temp = tempfile::tempdir().unwrap();
    let acp_dir = temp.path().join("antigravity-acp");
    std::fs::create_dir_all(&acp_dir).unwrap();
    let token_path = acp_dir.join("acp_token.json");
    std::fs::write(
        &token_path,
        r#"{"email":"old@gmail.com","refresh_token":"tok"}"#,
    )
    .unwrap();

    let agent_id = AgentId::parse("antigravity").unwrap();
    let env = HashMap::from([("GEMINI_HOME".to_string(), temp.path().display().to_string())]);
    persist_agent_environment(&pool, &agent_id, &env)
        .await
        .unwrap();
    db::models::agent_capability_catalog::AgentCapabilityCatalogRecord::replace(
        &pool,
        "antigravity",
        "stale-fp",
        "{}",
    )
    .await
    .unwrap();

    let bus = Arc::new(crate::host::events::HostEventBus::new());
    let receipt = crate::host::events::bind_host_events(
        bus,
        run_action(&pool, agent_id.clone(), "logout".to_string()),
    )
    .await
    .unwrap();
    assert!(receipt.launched);
    assert!(!token_path.exists());
    assert_eq!(
        recorded_authentication(&pool, &agent_id).await,
        AgentAuthenticationStatus::NotLoggedIn
    );
    assert!(
        AgentManagementApplicationService::new(pool.clone())
            .account_signed_out(&agent_id)
            .await
            .unwrap()
    );
    assert!(
        db::models::agent_capability_catalog::AgentCapabilityCatalogRecord::find_matching(
            &pool,
            "antigravity",
            "stale-fp",
        )
        .await
        .unwrap()
        .is_none(),
        "logout must clear stale cached models for the previous account"
    );
}

#[tokio::test]
async fn antigravity_login_finalization_replaces_stale_catalog_with_new_account_models() {
    let db_service = db::DBService::new_in_memory_for_tests().await.unwrap();
    let pool = db_service.pool.clone();

    let temp = tempfile::tempdir().unwrap();
    let acp_dir = temp.path().join("antigravity-acp");
    std::fs::create_dir_all(&acp_dir).unwrap();
    std::fs::write(
        acp_dir.join("acp_token.json"),
        r#"{"email":"ultra@gmail.com","project_id":"aicode-consumers","refresh_token":"tok"}"#,
    )
    .unwrap();

    let now = "2026-11-30T03:00:00Z";
    let exe_path = std::env::current_exe().unwrap();
    let lock_payload = serde_json::json!({
        "absolute_acp_program": exe_path,
        "args": [],
        "env": {},
        "runtime_version": "1.5.2",
        "acp_version": "1.5.2"
    })
    .to_string();
    let agent_id = AgentId::parse("antigravity").unwrap();
    let env = HashMap::from([
        ("GEMINI_HOME".to_string(), temp.path().display().to_string()),
        ("AGY_AUTH_METHOD".to_string(), "oauth-personal".to_string()),
    ]);
    db::models::agent_management::InstallationRepository::new(pool.clone())
        .set_current_lock(
            &db::models::agent_management::InstallLockRecord {
                id: uuid::Uuid::new_v4(),
                agent_id: agent_id.clone(),
                registry_version: "1.5.2".to_string(),
                platform: "test".to_string(),
                distribution_kind: "binary".to_string(),
                resolved_json: lock_payload,
                created_at: now.to_string(),
            },
            "external",
            "ready",
        )
        .await
        .unwrap();
    AgentManagementApplicationService::new(pool.clone())
        .sync_authentication(
            &agent_id,
            AgentAuthenticationStatus::NotLoggedIn,
            Some(true),
        )
        .await
        .unwrap();
    persist_agent_environment(&pool, &agent_id, &env)
        .await
        .unwrap();

    // Seed a stale 2-model catalog from an earlier free-tier account.
    db::models::agent_capability_catalog::AgentCapabilityCatalogRecord::replace(
        &pool,
        "antigravity",
        "old-free-account-fp",
        &serde_json::json!({
            "modes": [],
            "current_mode": null,
            "config_options": [{
                "key": "model",
                "label": "Model",
                "category": "model",
                "value": "gemini-4-hydrogen",
                "choices": [
                    { "value": "gemini-4-hydrogen", "label": "Gemini 4 Hydrogen" },
                    { "value": "gemini-3.8-flash", "label": "Gemini 3.8 Flash" }
                ]
            }]
        })
        .to_string(),
    )
    .await
    .unwrap();

    let captured_controls = agents::AgentSessionControlsSnapshot {
        modes: vec![agents::AgentSessionMode {
            id: "default".to_string(),
            label: "Default".to_string(),
            description: None,
        }],
        current_mode: Some("default".to_string()),
        config_options: vec![agents::AgentSessionConfigOption {
            key: "model".to_string(),
            label: "Model".to_string(),
            category: Some("model".to_string()),
            description: None,
            value: Some(serde_json::json!("gemini-4-neon")),
            choices: vec![
                agents::AgentSessionConfigChoice {
                    value: serde_json::json!("gemini-4-neon"),
                    label: "Gemini 4 Neon".to_string(),
                    description: None,
                },
                agents::AgentSessionConfigChoice {
                    value: serde_json::json!("gemini-4-carbon"),
                    label: "Gemini 4 Carbon".to_string(),
                    description: None,
                },
                agents::AgentSessionConfigChoice {
                    value: serde_json::json!("gemini-4-hydrogen"),
                    label: "Gemini 4 Hydrogen".to_string(),
                    description: None,
                },
                agents::AgentSessionConfigChoice {
                    value: serde_json::json!("gemini-3.8-flash"),
                    label: "Gemini 3.8 Flash".to_string(),
                    description: None,
                },
            ],
            dependency: None,
        }],
        ..Default::default()
    };

    account_catalog_sync::finalize_antigravity_login_success(
        &pool,
        None,
        &agent_id,
        None,
        &env,
        temp.path(),
        Some(captured_controls),
    )
    .await;

    let resolved = conversations::resolve_instant_capability_catalog_for_provider_instance(
        &pool, &agent_id, None,
    )
    .await
    .unwrap();
    assert_eq!(
        resolved.source,
        Some(conversations::CatalogResolutionSource::Cached),
        "captured catalog must match the settled post-login fingerprint exactly"
    );
    let models: Vec<String> = resolved
        .snapshot
        .expect("fresh catalog snapshot")
        .config_options
        .into_iter()
        .find(|opt| opt.key == "model")
        .map(|opt| opt.choices)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|choice| choice.value.as_str().map(str::to_string))
        .collect();
    assert_eq!(
        models,
        vec![
            "gemini-4-neon",
            "gemini-4-carbon",
            "gemini-4-hydrogen",
            "gemini-3.8-flash"
        ]
    );
}
