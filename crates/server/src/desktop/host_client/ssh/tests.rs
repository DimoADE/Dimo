use sqlx::SqlitePool;
use tempfile::tempdir;

use super::{
    HISTORY_KEY, HISTORY_LIMIT, SshHistoryRecord, SshHostRuntime, append_job_log,
    download::{
        glibc_too_old, node_archive_name, node_download_urls, normalize_tag, platform_from_probe,
        release_urls, tag_from_release_url,
    },
    empty_job, mark_job_step,
    pipeline::{
        connectable_origin, is_loopback_origin, is_managed_install_path,
        origin_allows_plaintext_http, parse_probe_output, pick_durable_origin,
        remote_unpack_node_script, sanitize_remote_output, should_reuse_remote_server,
    },
    profile_name, replace_history,
    transport::{SshDestination, redact_secret, secret_key, session_cache_key, ssh_argv},
    upsert_history,
};

#[test]
fn ssh_argv_builds_password_and_key_modes() {
    let key_dest = SshDestination {
        host: "10.0.0.5".into(),
        user: "dev".into(),
        port: 2222,
        jump: "bastion@10.0.0.1".into(),
        password: String::new(),
    };
    let key_args = ssh_argv(&key_dest, &[], Some("uname -a"));
    assert!(key_args.contains(&"BatchMode=yes".to_string()));
    assert!(key_args.contains(&"-J".to_string()));
    assert!(key_args.contains(&"bastion@10.0.0.1".to_string()));
    assert_eq!(key_args.last().map(String::as_str), Some("uname -a"));

    let pw_dest = SshDestination {
        password: "secret".into(),
        ..key_dest
    };
    let pw_args = ssh_argv(&pw_dest, &[], None);
    assert!(pw_args.contains(&"PubkeyAuthentication=no".to_string()));
    assert!(!pw_args.contains(&"BatchMode=yes".to_string()));
}

#[test]
fn glibc_and_platform_checks() {
    assert!(glibc_too_old("2.31"));
    assert!(!glibc_too_old("2.34"));
    assert!(!glibc_too_old("2.39"));

    assert_eq!(
        platform_from_probe("linux", "amd64").unwrap(),
        "linux-x86_64"
    );
    assert_eq!(
        platform_from_probe("darwin", "arm64").unwrap(),
        "darwin-aarch64"
    );
    assert!(platform_from_probe("freebsd", "x86_64").is_err());
}

#[test]
fn probe_parsing_and_reuse_detection() {
    let raw = "\
os=linux
arch=x86_64
glibc=2.35
/home/dev/.local/bin/dimo
node=/usr/bin/node
npm=/usr/bin/npm
home=/home/dev
health={\"status\":\"ok\"}
exe=/opt/custom/dimo-server
execstart=
";
    let parsed = parse_probe_output(raw).unwrap();
    assert_eq!(parsed.os, "linux");
    assert_eq!(parsed.arch, "x86_64");
    assert!(parsed.has_node);
    assert!(parsed.running);
    assert!(parsed.installed);
    assert!(should_reuse_remote_server(&parsed));
    assert!(is_managed_install_path(
        "/home/dev/.dimo/host-family/v0.5.5/linux-x86_64/family/dimo-server"
    ));
    assert!(!is_managed_install_path("/opt/custom/dimo-server"));

    let old_glibc = "os=linux\narch=x86_64\nglibc=2.28\n";
    assert!(parse_probe_output(old_glibc).is_err());
}

#[test]
fn download_urls_and_node_artifacts_align_with_managed_toolchain() {
    assert_eq!(normalize_tag("0.5.5"), "v0.5.5");
    assert_eq!(
        tag_from_release_url("https://github.com/DimoADE/Dimo/releases/tag/v0.5.5").as_deref(),
        Some("v0.5.5")
    );
    let urls = release_urls("https://github.com/DimoADE/Dimo/releases/latest");
    assert!(urls.len() >= 2);
    assert_eq!(urls[0], "https://github.com/DimoADE/Dimo/releases/latest");

    let archive = node_archive_name("linux-x86_64").unwrap();
    assert!(archive.contains("linux-x64.tar.gz"));
    let node_urls = node_download_urls("linux-x86_64").unwrap();
    assert!(node_urls.iter().any(|u| u.contains("nodejs.org")));
    assert!(node_urls.iter().any(|u| u.contains("npmmirror.com")));

    let unpack = remote_unpack_node_script("/tmp/node.tar.gz", "linux-x86_64").unwrap();
    assert!(unpack.contains("write_shim node"));
    assert!(unpack.contains("write_shim npm"));
}

#[test]
fn origin_helpers_and_log_sanitization() {
    assert!(is_loopback_origin("http://127.0.0.1:17891"));
    assert!(origin_allows_plaintext_http("http://192.168.1.5:17891"));
    assert!(!origin_allows_plaintext_http("http://8.8.8.8:17891"));
    assert_eq!(
        connectable_origin("https://host.example.com/"),
        "https://host.example.com"
    );
    assert_eq!(
        pick_durable_origin(
            &[
                "http://127.0.0.1:17891".into(),
                "http://10.0.0.9:17891".into()
            ],
            "10.0.0.9",
            17891
        ),
        "http://10.0.0.9:17891"
    );

    let cleaned = sanitize_remote_output("\x1b[32mhello\x1b[0m\n#=#=#\n====\nworld\r\n");
    assert_eq!(cleaned, vec!["hello", "world"]);
    assert_eq!(redact_secret("pw=hunter2 ok", "hunter2"), "pw=******** ok");
    assert_eq!(secret_key("alice", "10.0.0.2", 22), "ssh:alice@10.0.0.2:22");
    assert_ne!(
        session_cache_key("alice", "10.0.0.2", 22, "a"),
        session_cache_key("alice", "10.0.0.2", 22, "b")
    );
}

#[test]
fn job_progress_and_history_helpers() {
    let mut job = empty_job("job-1".into());
    assert_eq!(job.steps.len(), 7);
    mark_job_step(&mut job, "probe", "running", "");
    append_job_log(&mut job, "line one\nline two\n", Some("probe"), "stdout");
    assert_eq!(job.log.len(), 2);
    assert_eq!(job.steps[0].detail, "line two");

    let r1 = SshHistoryRecord {
        name: profile_name("", "dev", "10.0.0.5"),
        host: "10.0.0.5".into(),
        port: 22,
        user: "dev".into(),
        password: "p1".into(),
        jump: String::new(),
        profile_id: "prof-1".into(),
        origin: "http://10.0.0.5:17891".into(),
        status: "completed".into(),
        at: 100,
    };
    let list = upsert_history(&[], r1, HISTORY_LIMIT);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "dev@10.0.0.5");

    let updated = replace_history(
        &list,
        0,
        SshHistoryRecord {
            name: "Prod".into(),
            host: "10.0.0.5".into(),
            port: 22,
            user: "dev".into(),
            password: String::new(),
            jump: String::new(),
            profile_id: String::new(),
            origin: String::new(),
            status: "completed".into(),
            at: 200,
        },
        HISTORY_LIMIT,
    );
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].name, "Prod");
    assert_eq!(updated[0].password, "p1");
    assert_eq!(updated[0].profile_id, "prof-1");
}

#[tokio::test]
async fn migrates_legacy_plugin_kv_storage_and_config_on_first_load() {
    let dir = tempdir().expect("tempdir");
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::query(
        "CREATE TABLE plugin_kv_storage (
            plugin_id TEXT NOT NULL,
            key TEXT NOT NULL,
            value_json TEXT NOT NULL,
            updated_at TEXT NOT NULL DEFAULT (datetime('now', 'subsec')),
            PRIMARY KEY (plugin_id, key)
        )",
    )
    .execute(&pool)
    .await
    .unwrap();

    let legacy_history = serde_json::json!([
        {
            "name": "GPU Box",
            "host": "10.1.2.3",
            "port": 2222,
            "user": "ubuntu",
            "password": "",
            "jump": "bastion@10.1.0.1",
            "profileId": "prof-gpu",
            "origin": "http://10.1.2.3:17891",
            "status": "completed",
            "at": 1700000000000i64
        }
    ]);
    sqlx::query("INSERT INTO plugin_kv_storage (plugin_id, key, value_json) VALUES (?, ?, ?)")
        .bind("dimo.remote-ssh")
        .bind(HISTORY_KEY)
        .bind(legacy_history.to_string())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO plugin_kv_storage (plugin_id, key, value_json) VALUES (?, ?, ?)")
        .bind("dimo.remote-ssh")
        .bind("ssh:ubuntu@10.1.2.3:2222")
        .bind(serde_json::to_string("legacy-pw-123").unwrap())
        .execute(&pool)
        .await
        .unwrap();

    // Also place a legacy config.json file to verify settings import.
    let legacy_cfg_dir = dir.path().join("plugins").join("dimo.remote-ssh");
    std::fs::create_dir_all(&legacy_cfg_dir).unwrap();
    std::fs::write(
        legacy_cfg_dir.join("config.json"),
        serde_json::json!({
            "name": "GPU Box",
            "host": "10.1.2.3",
            "port": 2222,
            "user": "ubuntu",
            "jump": "bastion@10.1.0.1",
            "rememberPassword": true
        })
        .to_string(),
    )
    .unwrap();

    let rt = SshHostRuntime::with_path(dir.path().join("ssh-host-cache.json"));
    let loaded = rt.load(Some(&pool)).await.unwrap();
    assert_eq!(loaded.settings.host, "10.1.2.3");
    assert_eq!(loaded.settings.port, 2222);
    assert_eq!(loaded.settings.user, "ubuntu");
    assert!(loaded.settings.remember_password);
    assert_eq!(loaded.history.len(), 1);
    assert_eq!(loaded.history[0].name, "GPU Box");
    assert_eq!(loaded.history[0].password, "legacy-pw-123");
    assert_eq!(loaded.history[0].profile_id, "prof-gpu");

    // Verify migrated cache was persisted to ssh-host-cache.json and works even without SQLite rows.
    sqlx::query("DELETE FROM plugin_kv_storage")
        .execute(&pool)
        .await
        .unwrap();
    let rt2 = SshHostRuntime::with_path(dir.path().join("ssh-host-cache.json"));
    let reloaded = rt2.load(Some(&pool)).await.unwrap();
    assert_eq!(reloaded.history.len(), 1);
    assert_eq!(reloaded.history[0].password, "legacy-pw-123");
}
