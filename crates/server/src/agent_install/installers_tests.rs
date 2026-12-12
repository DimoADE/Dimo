use super::*;

#[test]
fn npm_global_install_command_disables_hermes_auto_setup() {
    let temp = tempfile::tempdir().unwrap();
    let user_env = UserEnvironmentLayout::for_home(temp.path());
    let component = PlannedInstallComponent {
        component_id: "combined_runtime".to_string(),
        distribution_kind: PlannedDistributionKind::Npx,
        version: "0.22.2".to_string(),
        resolved_source: "hermes-agent@0.22.2".to_string(),
        command: "hermes".to_string(),
        args: vec!["acp".to_string()],
        env: BTreeMap::new(),
        trust: agents::ArtifactTrust::Tofu,
    };

    let command = build_npm_global_install_command(
        Path::new("npm"),
        &component,
        &user_env,
        None,
        "https://registry.npmjs.org",
    );

    let envs: Vec<(String, Option<String>)> = command
        .as_std()
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|val| val.to_string_lossy().into_owned()),
            )
        })
        .collect();
    if std::env::var_os("HERMES_NPM_AUTO_SETUP").is_none() {
        assert!(
            envs.iter()
                .any(|(k, v)| k == "HERMES_NPM_AUTO_SETUP" && v.as_deref() == Some("0")),
            "expected HERMES_NPM_AUTO_SETUP=0 in npm install command env, got: {envs:?}"
        );
    }
    assert!(
        envs.iter().any(|(k, _)| k == "npm_config_prefix"),
        "expected npm_config_prefix in npm install command env"
    );
}

#[test]
fn cleanup_stale_npm_staging_dirs_removes_matching_unscoped_and_scoped_temps_only() {
    let temp = tempfile::tempdir().unwrap();
    let modules = temp.path().join("node_modules");
    std::fs::create_dir_all(modules.join(".openclaw-AbCd1234")).unwrap();
    std::fs::create_dir_all(modules.join("openclaw")).unwrap();
    std::fs::create_dir_all(modules.join(".otherpkg-1234")).unwrap();

    let removed = cleanup_stale_npm_staging_dirs(temp.path(), "openclaw");
    assert_eq!(removed, 1);
    assert!(!modules.join(".openclaw-AbCd1234").exists());
    assert!(modules.join("openclaw").exists());
    assert!(modules.join(".otherpkg-1234").exists());

    let scope = modules.join("@xai-official");
    std::fs::create_dir_all(scope.join(".grok-9999")).unwrap();
    std::fs::create_dir_all(scope.join("grok")).unwrap();
    let scoped_removed = cleanup_stale_npm_staging_dirs(temp.path(), "@xai-official/grok");
    assert_eq!(scoped_removed, 1);
    assert!(!scope.join(".grok-9999").exists());
    assert!(scope.join("grok").exists());
}

#[test]
fn format_npm_lock_error_mentions_locks_and_antivirus() {
    let err = format_npm_lock_error(
        &anyhow::anyhow!("EPERM: operation not permitted, rename"),
        Path::new(r"C:\Users\dev\AppData\Roaming\npm"),
    );
    let text = err.to_string();
    assert!(text.contains("EPERM/EBUSY"));
    assert!(text.contains("杀毒软件") || text.contains("Windows Defender"));
}
