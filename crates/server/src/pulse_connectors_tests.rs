use super::{infer_github_api_base_from_repo_url, normalize_github_repo};

#[test]
fn normalize_github_repo_accepts_full_urls_ssh_and_legacy_slugs() {
    assert_eq!(
        normalize_github_repo("https://github.com/octocat/Hello-World"),
        Some("octocat/Hello-World".to_string())
    );
    assert_eq!(
        normalize_github_repo("https://github.com/octocat/Hello-World.git/"),
        Some("octocat/Hello-World".to_string())
    );
    assert_eq!(
        normalize_github_repo(
            "https://github.com/octocat/Hello-World/actions?query=branch%3Amain#run"
        ),
        Some("octocat/Hello-World".to_string())
    );
    assert_eq!(
        normalize_github_repo("git@github.com:octocat/Hello-World.git"),
        Some("octocat/Hello-World".to_string())
    );
    assert_eq!(
        normalize_github_repo("https://ghe.internal.example/org/service"),
        Some("org/service".to_string())
    );
    assert_eq!(
        normalize_github_repo("octocat/Hello-World"),
        Some("octocat/Hello-World".to_string())
    );
    assert_eq!(normalize_github_repo("https://github.com/only-owner"), None);
    assert_eq!(normalize_github_repo("octocat/Hello-World/extra"), None);
    assert_eq!(normalize_github_repo(""), None);
}

#[test]
fn infer_github_api_base_detects_enterprise_hosts_only() {
    assert_eq!(
        infer_github_api_base_from_repo_url("https://github.com/octocat/Hello-World"),
        None
    );
    assert_eq!(
        infer_github_api_base_from_repo_url("octocat/Hello-World"),
        None
    );
    assert_eq!(
        infer_github_api_base_from_repo_url("https://ghe.internal.example/org/service"),
        Some("https://ghe.internal.example/api/v3".to_string())
    );
}

#[test]
fn github_last_poll_epoch_evicts_beyond_cap() {
    use super::{
        GITHUB_LAST_POLL_EPOCH, MAX_GITHUB_POLL_EPOCH_ENTRIES, Uuid, should_poll_github_source,
    };

    let prefix = format!("gh-poll-cap-{}", Uuid::new_v4().simple());
    let base_epoch = 1_750_000_000i64;
    for i in 0..(MAX_GITHUB_POLL_EPOCH_ENTRIES + 32) {
        assert!(should_poll_github_source(
            &format!("{prefix}-{i}"),
            base_epoch + i as i64,
            30,
        ));
    }
    let len = GITHUB_LAST_POLL_EPOCH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .len();
    assert!(
        len <= MAX_GITHUB_POLL_EPOCH_ENTRIES,
        "GITHUB_LAST_POLL_EPOCH len {len} exceeded cap {MAX_GITHUB_POLL_EPOCH_ENTRIES}"
    );
}
