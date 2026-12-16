use std::collections::HashMap;

use agents::SessionLaunchLock;

use super::*;

async fn fingerprint_pool() -> SqlitePool {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    for statement in [
        r#"CREATE TABLE agent_setting (
             agent_type TEXT PRIMARY KEY,
             updated_at TEXT NOT NULL,
             config_json TEXT,
             env_json TEXT
           )"#,
        r#"CREATE TABLE agent_config_binding (
             agent_id TEXT NOT NULL,
             provider_id TEXT NOT NULL,
             revision TEXT NOT NULL,
             fingerprint TEXT NOT NULL,
             updated_at TEXT NOT NULL
           )"#,
        r#"CREATE TABLE agent_probe (
             agent_id TEXT PRIMARY KEY,
             authentication TEXT NOT NULL,
             probed_at TEXT NOT NULL,
             observation_generation INTEGER NOT NULL DEFAULT 0,
             runtime_available INTEGER NOT NULL,
             acp_handshake INTEGER NOT NULL,
             authentication_required INTEGER NOT NULL
           )"#,
    ] {
        sqlx::query(statement).execute(&pool).await.unwrap();
    }
    pool
}

fn launch() -> AgentRuntimeLaunchSettings {
    AgentRuntimeLaunchSettings {
        auto_approve_mode: Default::default(),
        env: HashMap::new(),
        launch_lock: SessionLaunchLock {
            agent_id: AgentId::parse("catalog-agent").unwrap(),
            absolute_acp_program: PathBuf::from("/managed/catalog-agent"),
            args: vec!["acp".to_string()],
            // Production install locks carry only PATH.
            env: BTreeMap::from([("PATH".to_string(), "/usr/bin".to_string())]),
            runtime_version: "1.0.0".to_string(),
            acp_version: "0.8".to_string(),
        },
    }
}

/// A launch whose Agent home is a scratch directory, set the way
/// production sets it: in the Agent settings env, never the lock env.
fn launch_at_home(agent_id: &str, home: &Path) -> AgentRuntimeLaunchSettings {
    let mut launch = launch();
    launch.launch_lock.agent_id = AgentId::parse(agent_id).unwrap();
    for key in ["HOME", "USERPROFILE"] {
        launch
            .env
            .insert(key.to_string(), home.to_string_lossy().into_owned());
    }
    // Clear ambient home-override env vars so scratch-home tests do not
    // resolve into the host runner's configured directory (e.g. GEMINI_HOME).
    for key in [
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "PI_CODING_AGENT_DIR",
        "PI_HOME",
        "GROK_HOME",
        "OPENCLAW_HOME",
        "XDG_CONFIG_HOME",
        "GEMINI_HOME",
    ] {
        launch.env.insert(key.to_string(), String::new());
    }
    launch
}

#[test]
fn capability_probe_directory_is_writable_under_host_temp() {
    let agent_id = AgentId::parse("grok").unwrap();
    let session_id = AgentSessionId::new();
    let dir = capability_probe_working_dir(&agent_id, session_id);
    let host = utils::path::get_dimo_temp_dir();
    assert_eq!(
        dir,
        host.join("agent-capability-probe")
            .join("grok")
            .join(session_id.to_string())
    );
    std::fs::create_dir_all(&dir).expect("capability probe directory must be writable");
    std::fs::write(dir.join(".write-probe"), b"ok")
        .expect("capability probe directory must accept a write");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pi_model_sources_follow_the_directory_pi_actually_reads() {
    let home = Path::new("/home/developer");
    let mut environment = BTreeMap::from([
        (
            "PI_CODING_AGENT_DIR".to_string(),
            "/custom/pi-agent".to_string(),
        ),
        // A stale `PI_HOME` must not win over the variable pi reads.
        ("PI_HOME".to_string(), "/legacy/pi".to_string()),
    ]);
    let dir = |environment: &BTreeMap<String, String>| {
        native_model_source("pi", environment, home).map(|source| source.dir)
    };
    assert_eq!(dir(&environment), Some(PathBuf::from("/custom/pi-agent")));

    // A lock written before Dimo read `PI_CODING_AGENT_DIR` keeps hashing
    // the directory it always did.
    environment.remove("PI_CODING_AGENT_DIR");
    assert_eq!(dir(&environment), Some(PathBuf::from("/legacy/pi")));

    environment.clear();
    assert_eq!(dir(&environment), Some(home.join(".pi/agent")));
}

#[tokio::test]
async fn fingerprint_includes_probe_generation_not_probe_time() {
    let pool = fingerprint_pool().await;
    let launch = launch();
    sqlx::query(
        r#"INSERT INTO agent_probe
    VALUES (?, 'not_required', '2026-07-30T01:00:00Z', 7, 1, 1, 0)"#,
    )
    .bind(launch.launch_lock.agent_id.as_str())
    .execute(&pool)
    .await
    .unwrap();
    let before = open_capability_catalog_fingerprint(&pool, &launch)
        .await
        .unwrap();

    sqlx::query("UPDATE agent_probe SET probed_at = '2026-07-30T02:00:00Z'")
        .execute(&pool)
        .await
        .unwrap();
    let after = open_capability_catalog_fingerprint(&pool, &launch)
        .await
        .unwrap();
    assert_eq!(before, after);

    sqlx::query("UPDATE agent_probe SET observation_generation = 8")
        .execute(&pool)
        .await
        .unwrap();
    let next = open_capability_catalog_fingerprint(&pool, &launch)
        .await
        .unwrap();
    assert_ne!(after, next);
}

#[tokio::test]
async fn fingerprint_includes_agent_settings() {
    let pool = fingerprint_pool().await;
    let launch = launch();
    let without_settings = open_capability_catalog_fingerprint(&pool, &launch)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO agent_setting (agent_type, updated_at, config_json, env_json)
    VALUES (?, '2026-07-30T01:00:00Z', '{"model":"grok"}', '{}')"#,
    )
    .bind(launch.launch_lock.agent_id.as_str())
    .execute(&pool)
    .await
    .unwrap();
    let with_settings = open_capability_catalog_fingerprint(&pool, &launch)
        .await
        .unwrap();
    assert_ne!(without_settings, with_settings);
}

/// Editing an Agent's native model config outside Dimo must invalidate
/// the catalog even though the install lock env carries only `PATH`.
#[tokio::test]
async fn fingerprint_tracks_native_model_config_edits_for_every_agent() {
    let pool = fingerprint_pool().await;
    let cases = [
        ("claude_code", ".claude/settings.json"),
        ("codex", ".codex/config.toml"),
        ("pi", ".pi/agent/models.json"),
        ("omp", ".omp/agent/config.yml"),
        ("grok", ".grok/config.toml"),
        ("opencode", ".config/opencode/opencode.json"),
        ("antigravity", ".gemini/antigravity-acp/settings.json"),
    ];
    let mut stale = Vec::new();
    for (agent_id, relative) in cases {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "before").unwrap();
        let launch = launch_at_home(agent_id, home.path());
        let before = open_capability_catalog_fingerprint(&pool, &launch)
            .await
            .unwrap();
        std::fs::write(&file, "after").unwrap();
        let after = open_capability_catalog_fingerprint(&pool, &launch)
            .await
            .unwrap();
        if before == after {
            stale.push(agent_id);
        }
    }
    assert!(
        stale.is_empty(),
        "catalog ignores native config edits for {stale:?}"
    );
}

#[tokio::test]
async fn fingerprint_tracks_omp_logins_but_not_usage_writes() {
    let pool = fingerprint_pool().await;
    let home = tempfile::tempdir().unwrap();
    let agent_dir = home.path().join(".omp").join("agent");
    std::fs::create_dir_all(&agent_dir).unwrap();
    let db = rusqlite_free_db(&agent_dir);
    let launch = launch_at_home("omp", home.path());
    let fingerprint = || open_capability_catalog_fingerprint(&pool, &launch);

    let logged_out = fingerprint().await.unwrap();
    db("INSERT INTO auth_credentials VALUES ('google-antigravity', 'oauth', NULL)");
    let logged_in = fingerprint().await.unwrap();
    assert_ne!(logged_out, logged_in);

    db("INSERT INTO model_usage VALUES ('google-antigravity/x', 1)");
    assert_eq!(logged_in, fingerprint().await.unwrap());

    db("UPDATE auth_credentials SET disabled_cause = 'logout'");
    assert_eq!(logged_out, fingerprint().await.unwrap());
}

/// OMP's `agent.db` driven through the `sqlite3`-compatible schema subset
/// the fingerprint reads, without adding a SQLite client to this crate.
fn rusqlite_free_db(agent_dir: &Path) -> impl Fn(&str) {
    let url = format!("sqlite://{}?mode=rwc", agent_dir.join("agent.db").display());
    let run = move |sql: &str| {
        let url = url.clone();
        let sql = sql.to_string();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    let pool = SqlitePool::connect(&url).await.unwrap();
                    sqlx::query(&sql).execute(&pool).await.unwrap();
                    pool.close().await;
                })
        })
        .join()
        .unwrap();
    };
    run("CREATE TABLE auth_credentials (provider TEXT, credential_type TEXT, disabled_cause TEXT)");
    run("CREATE TABLE model_usage (model_key TEXT, last_used_at INTEGER)");
    run
}

#[test]
fn stale_catalog_controls_are_not_read() {
    let now = Utc::now();
    let record = AgentCapabilityCatalogRecord {
        agent_type: "catalog-agent".to_string(),
        fingerprint: "fingerprint".to_string(),
        generation: 1,
        controls_json: serde_json::to_string(&AgentSessionControlsSnapshot::default()).unwrap(),
        retrieved_at: (now - Duration::minutes(11)).to_rfc3339(),
        refresh_error_code: None,
    };
    assert!(catalog_controls_if_fresh(record, now).is_none());
}

#[test]
fn matching_catalog_still_validates_defaults_after_ttl() {
    let now = Utc::now();
    let record = AgentCapabilityCatalogRecord {
        agent_type: "antigravity".to_string(),
        fingerprint: "fingerprint".to_string(),
        generation: 2,
        controls_json: serde_json::to_string(&AgentSessionControlsSnapshot::default()).unwrap(),
        retrieved_at: (now - Duration::minutes(11)).to_rfc3339(),
        refresh_error_code: None,
    };
    assert!(catalog_controls_if_fresh(record.clone(), now).is_none());
    assert!(catalog_controls_for_defaults(record).is_some());
}

#[test]
fn session_control_ui_reads_last_matching_catalog_after_ttl() {
    let now = Utc::now();
    let snapshot = AgentSessionControlsSnapshot {
        modes: vec![agents::AgentSessionMode {
            id: "agent".to_string(),
            label: "Agent".to_string(),
            description: None,
        }],
        current_mode: Some("agent".to_string()),
        ..Default::default()
    };
    let record = AgentCapabilityCatalogRecord {
        agent_type: "codex".to_string(),
        fingerprint: "fingerprint".to_string(),
        generation: 3,
        controls_json: serde_json::to_string(&snapshot).unwrap(),
        retrieved_at: (now - Duration::minutes(11)).to_rfc3339(),
        refresh_error_code: None,
    };
    assert!(catalog_controls_if_fresh(record.clone(), now).is_none());
    let kept = catalog_controls_for_defaults(record).expect("last matching catalog");
    assert_eq!(kept.current_mode.as_deref(), Some("agent"));
    assert_eq!(kept.modes[0].id, "agent");
}

#[tokio::test]
async fn fingerprint_separates_local_and_custom_provider_instances_and_tracks_instance_files() {
    let pool = fingerprint_pool().await;
    sqlx::query(
        r#"CREATE TABLE provider_instances (
            agent_id TEXT NOT NULL,
            instance_id TEXT NOT NULL,
            auth_mode TEXT NOT NULL DEFAULT 'subscription',
            secret_bindings_json TEXT,
            updated_at TEXT NOT NULL
        )"#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let mut local_launch = launch_at_home("codex", home.path());
    local_launch.env.insert(
        "DIMO_PROVIDER_INSTANCES_ROOT".to_string(),
        root.path().to_string_lossy().into_owned(),
    );
    local_launch
        .env
        .insert("DIMO_PROVIDER_INSTANCE_ID".to_string(), "local".to_string());

    let mut custom_launch = local_launch.clone();
    custom_launch.env.insert(
        "DIMO_PROVIDER_INSTANCE_ID".to_string(),
        "work-profile".to_string(),
    );

    let local_fp = open_capability_catalog_fingerprint(&pool, &local_launch)
        .await
        .unwrap();
    let custom_fp_1 = open_capability_catalog_fingerprint(&pool, &custom_launch)
        .await
        .unwrap();
    assert_ne!(local_fp, custom_fp_1);

    let instance_dir = crate::host_isolation::isolated_instance_root(
        &AgentId::parse("codex").unwrap(),
        "work-profile",
        Some(root.path()),
    )
    .unwrap();
    std::fs::create_dir_all(&instance_dir).unwrap();
    std::fs::write(
        instance_dir.join("instance-env.json"),
        r#"{"OPENAI_BASE_URL":"https://api.example.com/v1"}"#,
    )
    .unwrap();
    let custom_fp_2 = open_capability_catalog_fingerprint(&pool, &custom_launch)
        .await
        .unwrap();
    assert_ne!(custom_fp_1, custom_fp_2);

    std::fs::write(
        instance_dir.join("agent-model-providers.json"),
        r#"{"providers":[{"id":"p1"}]}"#,
    )
    .unwrap();
    let custom_fp_3 = open_capability_catalog_fingerprint(&pool, &custom_launch)
        .await
        .unwrap();
    assert_ne!(custom_fp_2, custom_fp_3);

    // Changing local agent_probe only affects local, not custom instance fingerprint.
    sqlx::query(
        r#"INSERT INTO agent_probe
           VALUES ('codex', 'logged_in', '2026-11-16T00:00:00Z', 1, 1, 1, 0)"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let local_fp_after_probe = open_capability_catalog_fingerprint(&pool, &local_launch)
        .await
        .unwrap();
    let custom_fp_after_probe = open_capability_catalog_fingerprint(&pool, &custom_launch)
        .await
        .unwrap();
    assert_ne!(local_fp, local_fp_after_probe);
    assert_eq!(custom_fp_3, custom_fp_after_probe);
}

#[tokio::test]
async fn singleflight_refresh_coalesces_concurrent_callers_and_recovers_on_drop() {
    let agent_id = AgentId::parse("codex").unwrap();
    let fingerprint = format!("singleflight-test-{}", Uuid::new_v4());

    let leader = match register_or_join_catalog_refresh(&agent_id, &fingerprint) {
        CatalogRefreshRegistration::Leader(guard) => guard,
        CatalogRefreshRegistration::Follower(_) => {
            panic!("first caller should be leader")
        }
    };
    let mut follower = match register_or_join_catalog_refresh(&agent_id, &fingerprint) {
        CatalogRefreshRegistration::Follower(rx) => rx,
        CatalogRefreshRegistration::Leader(_) => {
            panic!("second concurrent caller should join as follower")
        }
    };

    let waiter = tokio::spawn(async move {
        follower
            .wait_for(|value| value.is_some())
            .await
            .unwrap()
            .as_ref()
            .unwrap()
            .clone()
    });

    let finish_result = leader.finish(Ok(true));
    assert!(finish_result.unwrap());
    assert!(waiter.await.unwrap().unwrap());

    // Dropping an unfinished leader notifies followers with an error and cleans up the slot
    // so subsequent refreshes can acquire leadership again.
    let dropped_leader = match register_or_join_catalog_refresh(&agent_id, &fingerprint) {
        CatalogRefreshRegistration::Leader(guard) => guard,
        CatalogRefreshRegistration::Follower(_) => {
            panic!("slot should be free after previous leader finished")
        }
    };
    let mut dropped_follower = match register_or_join_catalog_refresh(&agent_id, &fingerprint) {
        CatalogRefreshRegistration::Follower(rx) => rx,
        CatalogRefreshRegistration::Leader(_) => {
            panic!("concurrent caller should join dropped leader")
        }
    };
    drop(dropped_leader);

    let cancel_err = dropped_follower
        .wait_for(|value| value.is_some())
        .await
        .unwrap()
        .as_ref()
        .unwrap()
        .clone()
        .unwrap_err();
    assert!(cancel_err.to_string().contains("cancelled"));

    match register_or_join_catalog_refresh(&agent_id, &fingerprint) {
        CatalogRefreshRegistration::Leader(guard) => {
            let _ = guard.finish(Ok(true));
        }
        CatalogRefreshRegistration::Follower(_) => {
            panic!("slot should be cleaned up on drop")
        }
    }
}

#[tokio::test]
async fn invalidate_for_provider_instance_only_removes_target_instance_catalog() {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();

    let agent_id = AgentId::parse("codex").unwrap();
    let now = "2026-11-16T00:00:00Z";
    let instances_root = tempfile::tempdir().unwrap();
    let exe_path = std::env::current_exe().unwrap();
    let lock_payload = serde_json::json!({
        "absolute_acp_program": exe_path,
        "args": ["acp"],
        "env": {},
        "runtime_version": "1.0.0",
        "acp_version": "0.8"
    })
    .to_string();
    let setting_env = serde_json::json!({
        "DIMO_PROVIDER_INSTANCES_ROOT": instances_root.path().to_string_lossy()
    })
    .to_string();

    sqlx::query(
        r#"INSERT OR IGNORE INTO agent_membership (
               agent_id, source, built_in, retired, enabled, position, created_at, updated_at
           ) VALUES ('codex', 'built_in_profile', 1, 0, 1, 0, ?, ?)"#,
    )
    .bind(now)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO agent_install_lock (
               id, agent_id, registry_version, platform, distribution_kind, resolved_json, created_at
           ) VALUES ('lock-codex', 'codex', '1.0.0', 'test', 'binary', ?, ?)"#,
    )
    .bind(&lock_payload)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT OR REPLACE INTO agent_installation (
               agent_id, ownership, lifecycle, current_lock_id, rollback_lock_id, active_operation, updated_at
           ) VALUES ('codex', 'external', 'ready', 'lock-codex', NULL, NULL, ?)"#,
    )
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT OR REPLACE INTO agent_probe (
               agent_id, lifecycle, authentication, detail_json, probed_at
           ) VALUES ('codex', 'ready', 'logged_in', '{}', ?)"#,
    )
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT OR REPLACE INTO agent_setting (
               agent_type, updated_at, config_json, env_json
           ) VALUES ('codex', ?, '{}', ?)"#,
    )
    .bind(now)
    .bind(&setting_env)
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        r#"INSERT INTO provider_instances (
               agent_id, instance_id, display_name, auth_mode, is_default, created_at, updated_at
           ) VALUES
               ('codex', 'work-a', 'Work A', 'api_key', 0, ?, ?),
               ('codex', 'work-b', 'Work B', 'api_key', 0, ?, ?)"#,
    )
    .bind(now)
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();

    let snapshot = AgentSessionControlsSnapshot::default();
    let launch_local =
        resolve_agent_runtime_launch_settings_for_provider_instance(&pool, &agent_id, None)
            .await
            .unwrap();
    let launch_a = resolve_agent_runtime_launch_settings_for_provider_instance(
        &pool,
        &agent_id,
        Some("work-a"),
    )
    .await
    .unwrap();
    let launch_b = resolve_agent_runtime_launch_settings_for_provider_instance(
        &pool,
        &agent_id,
        Some("work-b"),
    )
    .await
    .unwrap();

    record_open_capability_catalog(&pool, &agent_id, &launch_local, &snapshot)
        .await
        .unwrap();
    record_open_capability_catalog(&pool, &agent_id, &launch_a, &snapshot)
        .await
        .unwrap();
    record_open_capability_catalog(&pool, &agent_id, &launch_b, &snapshot)
        .await
        .unwrap();

    invalidate_open_capability_catalog_for_provider_instance(&pool, &agent_id, Some("work-a"))
        .await
        .unwrap();

    let fp_local = open_capability_catalog_fingerprint(&pool, &launch_local)
        .await
        .unwrap();
    let fp_a = open_capability_catalog_fingerprint(&pool, &launch_a)
        .await
        .unwrap();
    let fp_b = open_capability_catalog_fingerprint(&pool, &launch_b)
        .await
        .unwrap();

    assert!(
        AgentCapabilityCatalogRecord::find_matching(&pool, agent_id.as_str(), &fp_a)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        AgentCapabilityCatalogRecord::find_matching(&pool, agent_id.as_str(), &fp_local)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        AgentCapabilityCatalogRecord::find_matching(&pool, agent_id.as_str(), &fp_b)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn instant_catalog_returns_bundled_baseline_on_empty_db_for_native_engines_only() {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();

    let claude = resolve_instant_capability_catalog_for_provider_instance(
        &pool,
        &AgentId::parse("claude_code").unwrap(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(claude.source, Some(CatalogResolutionSource::Bundled));
    assert_eq!(
        claude.refresh_policy,
        CatalogRefreshPolicy::BackgroundNativeProbe
    );
    let claude_controls = claude.snapshot.expect("claude bundled baseline");
    assert!(!claude_controls.modes.is_empty());
    assert!(
        claude_controls
            .config_options
            .iter()
            .any(|o| o.key == "model")
    );

    let codex = resolve_instant_capability_catalog_for_provider_instance(
        &pool,
        &AgentId::parse("codex").unwrap(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(codex.source, Some(CatalogResolutionSource::Bundled));
    let codex_controls = codex.snapshot.expect("codex bundled baseline");
    assert!(
        codex_controls
            .config_options
            .iter()
            .any(|o| o.key == "model")
    );

    let agy = resolve_instant_capability_catalog_for_provider_instance(
        &pool,
        &AgentId::parse("antigravity").unwrap(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(agy.refresh_policy, CatalogRefreshPolicy::PassiveOnly);
    assert!(!agy.needs_background_refresh);
    assert!(agy.snapshot.is_none());
}

#[tokio::test]
async fn instant_catalog_serves_expired_cache_and_never_schedules_passive_only_refresh() {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();

    let now = "2026-11-16T00:00:00Z";
    let expired = (Utc::now() - Duration::hours(2)).to_rfc3339();
    let exe_path = std::env::current_exe().unwrap();
    let lock_payload = serde_json::json!({
        "absolute_acp_program": exe_path,
        "args": ["acp"],
        "env": {},
        "runtime_version": "1.0.0",
        "acp_version": "0.8"
    })
    .to_string();

    for agent in ["codex", "antigravity"] {
        let lock_id = format!("lock-{agent}");
        sqlx::query(
            r#"INSERT OR IGNORE INTO agent_membership (
                   agent_id, source, built_in, retired, enabled, position, created_at, updated_at
               ) VALUES (?, 'built_in_profile', 1, 0, 1, 0, ?, ?)"#,
        )
        .bind(agent)
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT INTO agent_install_lock (
                   id, agent_id, registry_version, platform, distribution_kind, resolved_json, created_at
               ) VALUES (?, ?, '1.0.0', 'test', 'binary', ?, ?)"#,
        )
        .bind(&lock_id)
        .bind(agent)
        .bind(&lock_payload)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT OR REPLACE INTO agent_installation (
                   agent_id, ownership, lifecycle, current_lock_id, rollback_lock_id, active_operation, updated_at
               ) VALUES (?, 'external', 'ready', ?, NULL, NULL, ?)"#,
        )
        .bind(agent)
        .bind(&lock_id)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            r#"INSERT OR REPLACE INTO agent_probe (
                   agent_id, lifecycle, authentication, detail_json, probed_at
               ) VALUES (?, 'ready', 'logged_in', '{}', ?)"#,
        )
        .bind(agent)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        let agent_id = AgentId::parse(agent).unwrap();
        let launch =
            resolve_agent_runtime_launch_settings_for_provider_instance(&pool, &agent_id, None)
                .await
                .unwrap();
        let fp = open_capability_catalog_fingerprint(&pool, &launch)
            .await
            .unwrap();
        let snapshot = AgentSessionControlsSnapshot {
            current_mode: Some("cached-mode".to_string()),
            ..Default::default()
        };
        let controls_json = serde_json::to_string(&snapshot).unwrap();
        sqlx::query(
            r#"INSERT INTO agent_capability_catalog (
                   agent_type, fingerprint, generation, controls_json, retrieved_at, refresh_error_code
               ) VALUES (?, ?, 1, ?, ?, NULL)"#,
        )
        .bind(agent)
        .bind(&fp)
        .bind(&controls_json)
        .bind(&expired)
        .execute(&pool)
        .await
        .unwrap();
    }

    let codex_id = AgentId::parse("codex").unwrap();
    let codex = resolve_instant_capability_catalog_for_provider_instance(&pool, &codex_id, None)
        .await
        .unwrap();
    assert_eq!(codex.source, Some(CatalogResolutionSource::Cached));
    assert!(codex.needs_background_refresh);
    assert_eq!(
        codex
            .snapshot
            .as_ref()
            .and_then(|s| s.current_mode.as_deref()),
        Some("cached-mode")
    );
    assert!(
        !capability_catalog_is_fresh_for_provider_instance(&pool, &codex_id, None)
            .await
            .unwrap()
    );

    let agy_id = AgentId::parse("antigravity").unwrap();
    let agy = resolve_instant_capability_catalog_for_provider_instance(&pool, &agy_id, None)
        .await
        .unwrap();
    assert_eq!(agy.source, Some(CatalogResolutionSource::Cached));
    assert!(!agy.needs_background_refresh);
    assert_eq!(
        agy.snapshot
            .as_ref()
            .and_then(|s| s.current_mode.as_deref()),
        Some("cached-mode")
    );
    assert!(
        capability_catalog_is_fresh_for_provider_instance(&pool, &agy_id, None)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn record_open_capability_catalog_broadcasts_update_event() {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();
    let mut rx = subscribe_capability_catalog_updates();
    let agent_id = AgentId::parse("antigravity").unwrap();
    let mut launch = launch();
    launch.launch_lock.agent_id = agent_id.clone();
    let controls = AgentSessionControlsSnapshot {
        current_mode: Some("planning".to_string()),
        ..Default::default()
    };
    record_open_capability_catalog(&pool, &agent_id, &launch, &controls)
        .await
        .unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            match rx.recv().await {
                Ok(ev) if ev.agent_id == "antigravity" => return ev,
                Ok(_) => continue,
                Err(error) => panic!("broadcast receive failed: {error}"),
            }
        }
    })
    .await
    .expect("timed out waiting for catalog update event");
    assert_eq!(event.provider_instance_id, None);
    assert_eq!(event.kind, CapabilityCatalogEventKind::Updated);
    assert!(!event.refreshing);
    assert_eq!(
        event
            .controls
            .as_ref()
            .and_then(|controls| controls.current_mode.as_deref()),
        Some("planning")
    );
}

#[tokio::test]
async fn invalidate_local_catalog_clears_stale_prior_fingerprint_while_preserving_custom_instances()
{
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();
    let agent_id = AgentId::parse("codex").unwrap();
    let now = "2026-12-01T00:00:00Z";
    sqlx::query(
        r#"INSERT OR IGNORE INTO agent_membership (
               agent_id, source, built_in, retired, enabled, position, created_at, updated_at
           ) VALUES ('codex', 'built_in_profile', 1, 0, 1, 0, ?, ?)"#,
    )
    .bind(now)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();
    let exe_path = std::env::current_exe().unwrap();
    let lock_payload = serde_json::json!({
        "absolute_acp_program": exe_path,
        "args": [],
        "env": {},
        "runtime_version": "1.5.2",
        "acp_version": "1.5.2"
    })
    .to_string();
    db::models::agent_management::InstallationRepository::new(pool.clone())
        .set_current_lock(
            &db::models::agent_management::InstallLockRecord {
                id: Uuid::new_v4(),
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
    db::models::provider_instance::ProviderInstanceRecord::create(
        &pool,
        db::models::provider_instance::CreateProviderInstanceInput {
            id: None,
            agent_id: "codex",
            instance_id: "work-a",
            display_name: "Work A",
            auth_mode: r#"{"mode":"OfficialOAuth"}"#,
            is_default: false,
        },
    )
    .await
    .unwrap();

    let snapshot = AgentSessionControlsSnapshot {
        current_mode: Some("default".to_string()),
        ..Default::default()
    };
    let launch_a = resolve_agent_runtime_launch_settings_for_provider_instance(
        &pool,
        &agent_id,
        Some("work-a"),
    )
    .await
    .unwrap();
    record_open_capability_catalog(&pool, &agent_id, &launch_a, &snapshot)
        .await
        .unwrap();
    // Seed a stale local row from a previous auth mode / provider fingerprint.
    AgentCapabilityCatalogRecord::replace(
        &pool,
        "codex",
        "stale-prior-local-fp",
        &serde_json::to_string(&snapshot).unwrap(),
    )
    .await
    .unwrap();

    invalidate_open_capability_catalog_for_provider_instance(&pool, &agent_id, None)
        .await
        .unwrap();

    let fp_a = open_capability_catalog_fingerprint(&pool, &launch_a)
        .await
        .unwrap();
    assert!(
        AgentCapabilityCatalogRecord::find_matching(&pool, "codex", "stale-prior-local-fp")
            .await
            .unwrap()
            .is_none(),
        "local invalidation must remove prior local fingerprints so fallback lookup cannot resurrect them"
    );
    assert!(
        AgentCapabilityCatalogRecord::find_matching(&pool, "codex", &fp_a)
            .await
            .unwrap()
            .is_some(),
        "local invalidation must preserve custom provider instance catalogs"
    );
}

#[tokio::test]
async fn catalog_invalidation_and_refresh_events_broadcast_lifecycle_fields() {
    let mut rx = subscribe_capability_catalog_updates();
    let agent_id = AgentId::parse("opencode").unwrap();

    emit_capability_catalog_invalidated(&agent_id, Some("local"), true);
    emit_capability_catalog_refresh_failed(&agent_id, Some("work-1"));

    let mut seen = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while seen.len() < 2 {
            if let Ok(ev) = rx.recv().await
                && ev.agent_id == "opencode"
            {
                seen.push(ev);
            }
        }
    })
    .await
    .expect("timed out waiting for lifecycle events");

    assert_eq!(seen[0].kind, CapabilityCatalogEventKind::Invalidated);
    assert_eq!(seen[0].provider_instance_id, None);
    assert!(seen[0].refreshing);
    assert!(seen[0].controls.is_none());

    assert_eq!(seen[1].kind, CapabilityCatalogEventKind::RefreshFailed);
    assert_eq!(seen[1].provider_instance_id.as_deref(), Some("work-1"));
    assert!(!seen[1].refreshing);
    assert!(seen[1].controls.is_none());
}

#[tokio::test]
async fn antigravity_fingerprint_tracks_account_identity_without_token_churn() {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();
    let gemini_home = tempfile::tempdir().unwrap();
    let acp_dir = gemini_home.path().join("antigravity-cli");
    std::fs::create_dir_all(&acp_dir).unwrap();
    let token_path = acp_dir.join("antigravity-oauth-token");

    let mut launch = launch();
    launch.launch_lock.agent_id = AgentId::parse("antigravity").unwrap();
    launch.env.insert(
        "GEMINI_HOME".to_string(),
        gemini_home.path().display().to_string(),
    );

    let signed_out = open_capability_catalog_fingerprint(&pool, &launch)
        .await
        .unwrap();

    std::fs::write(
        &token_path,
        r#"{"email":"free@gmail.com","project_id":"aicode-consumers","access_token":"tok-1","refresh_token":"ref-1"}"#,
    )
    .unwrap();
    let free_account = open_capability_catalog_fingerprint(&pool, &launch)
        .await
        .unwrap();
    assert_ne!(signed_out, free_account);

    std::fs::write(
        &token_path,
        r#"{"email":"free@gmail.com","project_id":"aicode-consumers","access_token":"tok-2","refresh_token":"ref-2"}"#,
    )
    .unwrap();
    let free_account_refreshed = open_capability_catalog_fingerprint(&pool, &launch)
        .await
        .unwrap();
    assert_eq!(
        free_account, free_account_refreshed,
        "rotating volatile OAuth tokens must not bust the Antigravity catalog cache"
    );

    std::fs::write(
        &token_path,
        r#"{"email":"ultra@gmail.com","project_id":"aicode-consumers","access_token":"tok-3","refresh_token":"ref-3"}"#,
    )
    .unwrap();
    let ultra_account = open_capability_catalog_fingerprint(&pool, &launch)
        .await
        .unwrap();
    assert_ne!(
        free_account, ultra_account,
        "switching Google accounts must produce a new Antigravity catalog fingerprint"
    );
}
