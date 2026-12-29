use super::*;

#[test]
fn google_authorize_url_always_includes_contacts_offline_and_pkce() {
    let challenge = compute_pkce_s256("test-verifier");
    let (url_str, scopes) = build_authorize_url(
        BuiltinConnectorProvider::Google,
        "12345.apps.googleusercontent.com",
        "http://127.0.0.1:43821/oauth/callback",
        "state-xyz",
        &challenge,
        &["gmail".to_string()],
    )
    .expect("build google authorize url");

    assert!(scopes.iter().any(|s| s.ends_with("/contacts.readonly")));
    assert!(
        scopes
            .iter()
            .any(|s| s.ends_with("/contacts.other.readonly"))
    );
    assert!(scopes.iter().any(|s| s.ends_with("/gmail.readonly")));
    assert!(scopes.iter().any(|s| s.ends_with("/gmail.compose")));
    assert!(scopes.iter().any(|s| s.ends_with("/gmail.send")));
    assert!(!scopes.iter().any(|s| s.ends_with("/calendar")));
    assert!(!scopes.iter().any(|s| s.ends_with("/drive")));

    let parsed = Url::parse(&url_str).expect("parse url");
    let params: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
    assert_eq!(
        params.get("access_type").map(String::as_str),
        Some("offline")
    );
    assert_eq!(params.get("prompt").map(String::as_str), Some("consent"));
    assert_eq!(
        params.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert_eq!(
        params.get("code_challenge").map(String::as_str),
        Some(challenge.as_str())
    );
    assert_eq!(params.get("state").map(String::as_str), Some("state-xyz"));
}

#[test]
fn slack_linear_github_authorize_urls_map_selected_services_cleanly() {
    let challenge = compute_pkce_s256("v");

    let (slack_url, slack_scopes) = build_authorize_url(
        BuiltinConnectorProvider::Slack,
        "slack-client",
        "http://127.0.0.1:43821/oauth/callback",
        "st1",
        &challenge,
        &["channels_read".to_string(), "search".to_string()],
    )
    .expect("slack url");
    assert!(slack_scopes.iter().any(|s| s == "channels:history"));
    assert!(slack_url.contains("user_scope=search%3Aread"));

    let (linear_url, linear_scopes) = build_authorize_url(
        BuiltinConnectorProvider::Linear,
        "linear-client",
        "http://127.0.0.1:43821/oauth/callback",
        "st2",
        &challenge,
        &["read".to_string(), "write".to_string()],
    )
    .expect("linear url");
    assert_eq!(linear_scopes, vec!["read".to_string(), "write".to_string()]);
    assert!(linear_url.contains("code_challenge_method=S256"));

    let (gh_url, gh_scopes) = build_authorize_url(
        BuiltinConnectorProvider::GitHub,
        "gh-client",
        "http://127.0.0.1:43821/oauth/callback",
        "st3",
        &challenge,
        &["repo_read".to_string(), "actions".to_string()],
    )
    .expect("github url");
    assert!(gh_scopes.iter().any(|s| s == "repo"));
    assert!(gh_scopes.iter().any(|s| s == "workflow"));
    assert!(gh_url.starts_with("https://github.com/login/oauth/authorize"));
}

async fn build_test_oauth_manager(
    idle_ttl: Duration,
    post_callback_grace: Duration,
) -> ConnectorOAuthManager {
    let pool = sqlx::SqlitePool::connect("sqlite::memory:")
        .await
        .expect("sqlite memory pool");
    db::models::bot_v2::ensure_bot_v2_schema(&pool)
        .await
        .expect("bot_v2 schema");
    let connectors = Arc::new(DefaultBotConnectorService::new(
        pool,
        Arc::new(services::vault::MemoryVault::new()),
    ));
    ConnectorOAuthManager::new(connectors).with_timeouts_for_tests(idle_ttl, post_callback_grace)
}

#[tokio::test]
async fn on_demand_oauth_server_shuts_down_after_callback_and_on_idle_expiry() {
    let manager =
        build_test_oauth_manager(Duration::from_millis(200), Duration::from_millis(60)).await;
    assert!(
        !manager.is_loopback_server_running().await,
        "OAuth loopback server must not bind before a flow starts"
    );

    let started = manager
        .start_oauth(ConnectorOAuthStartRequest {
            bot_id: "bot-1".to_string(),
            provider: "github".to_string(),
            client_id: "test-client".to_string(),
            client_secret: None,
            selected_services: vec!["repo_read".to_string()],
            inheritable_by_workers: Some(false),
            offer_id: None,
            custom_redirect_uri: None,
        })
        .await
        .expect("start oauth");
    assert!(manager.is_loopback_server_running().await);

    let parsed = Url::parse(&started.authorize_url).expect("authorize url");
    let state = parsed
        .query_pairs()
        .find_map(|(k, v)| (k == "state").then(|| v.into_owned()))
        .expect("state query param");

    // Trigger callback with error=access_denied so the session settles cleanly without external HTTP.
    let callback_url = format!("{}?state={state}&error=access_denied", started.redirect_uri);
    let resp = crate::http_client::shared_loopback_http_client()
        .get(&callback_url)
        .send()
        .await
        .expect("callback request");
    assert!(resp.status().is_success());
    crate::http_client::drain_response_body(resp).await;

    // Wait for post-callback graceful shutdown.
    for _ in 0..40 {
        if !manager.is_loopback_server_running().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !manager.is_loopback_server_running().await,
        "OAuth loopback server should shut down cleanly after all flows finish"
    );

    // Starting again via ensure_redirect_uri without a flow should shut down after idle_ttl.
    let _uri = manager
        .ensure_redirect_uri()
        .await
        .expect("rebind on demand");
    assert!(manager.is_loopback_server_running().await);
    for _ in 0..40 {
        if !manager.is_loopback_server_running().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        !manager.is_loopback_server_running().await,
        "idle OAuth loopback server should shut down after idle TTL"
    );
}

#[tokio::test]
async fn oauth_session_maps_stay_bounded() {
    let manager = build_test_oauth_manager(Duration::from_secs(60), Duration::from_secs(60)).await;
    for idx in 0..(MAX_OAUTH_SESSIONS + 24) {
        let _ = manager
            .start_oauth(ConnectorOAuthStartRequest {
                bot_id: format!("bot-{idx}"),
                provider: "github".to_string(),
                client_id: "test-client".to_string(),
                client_secret: None,
                selected_services: vec!["repo_read".to_string()],
                inheritable_by_workers: Some(false),
                offer_id: None,
                custom_redirect_uri: Some("http://127.0.0.1:9/callback".to_string()),
            })
            .await
            .expect("start oauth");
    }
    assert!(
        manager.sessions.read().await.len() <= MAX_OAUTH_SESSIONS,
        "sessions map exceeded cap"
    );
    assert!(
        manager.state_to_session.read().await.len() <= MAX_OAUTH_SESSIONS,
        "state_to_session map exceeded cap"
    );
}
