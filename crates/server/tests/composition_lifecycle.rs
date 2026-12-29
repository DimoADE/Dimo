use std::{net::SocketAddr, time::Duration};

use axum::{Router, routing::get};
use server::{HeadlessServer, ServerBootstrapConfig, ServerConfig, ServerToken};
use tokio::{net::TcpListener, sync::oneshot};
use uuid::Uuid;

#[test]
fn composition_serves_previews_and_plugin_artifacts_on_main_port_and_shuts_down_on_4mib_stack() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .thread_stack_size(4 * 1024 * 1024)
        .build()
        .expect("build 4 MiB stack runtime");

    runtime.block_on(async {
        let temp = tempfile::tempdir().expect("tempdir");
        let token = ServerToken::try_new("composition-lifecycle-test-token-123456".to_string())
            .expect("valid token");

        let mut bootstrap = ServerBootstrapConfig::new(temp.path())
            .with_desktop_mode(true)
            .with_desktop_token(token.clone())
            .with_autostart_web_service(false);
        bootstrap.server = ServerConfig::default()
            .with_listen_addr(SocketAddr::from(([127, 0, 0, 1], 0)), false)
            .expect("loopback config")
            .with_desktop_mode(true);

        let server = HeadlessServer::bootstrap(bootstrap)
            .await
            .expect("bootstrap headless server");
        let preview_registry = server.runtime().preview_proxy_registry();

        // Register a mock upstream preview service on loopback.
        let upstream_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind upstream");
        let upstream_port = upstream_listener
            .local_addr()
            .expect("upstream addr")
            .port();
        let upstream_task = tokio::spawn(async move {
            let app = Router::new().route("/", get(|| async { "preview-ok" }));
            let _ = axum::serve(upstream_listener, app).await;
        });

        let lease_id = Uuid::new_v4();
        let capability = "cap-token-0123456789abcdef";
        let expires_at_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_millis() as u64
            + 60_000;
        preview_registry
            .register(lease_id, upstream_port, capability, expires_at_unix_ms)
            .await
            .expect("register preview lease");

        let (ready_tx, ready_rx) = oneshot::channel::<SocketAddr>();
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let serve_task = tokio::spawn(async move {
            server
                .serve_with_ready_and_shutdown(
                    move |addr| {
                        let _ = ready_tx.send(addr);
                    },
                    async move {
                        let _ = shutdown_rx.await;
                    },
                )
                .await
        });

        let bound_addr = tokio::time::timeout(Duration::from_secs(10), ready_rx)
            .await
            .expect("server ready timeout")
            .expect("bound addr");

        // 1. Preview URL resolves to the main server port (no duplicate listener).
        let preview_url = preview_registry
            .preview_url(lease_id, capability)
            .await
            .expect("preview url set on desktop server bind");
        assert!(
            preview_url.starts_with(&format!(
                "http://127.0.0.1:{}/api/v1/previews/",
                bound_addr.port()
            )),
            "expected preview URL on main server port {}, got {preview_url}",
            bound_addr.port()
        );

        let client = server::http_client::shared_loopback_http_client();
        let preview_resp = client
            .get(&preview_url)
            .send()
            .await
            .expect("fetch preview on main port");
        assert_eq!(preview_resp.status(), reqwest::StatusCode::OK);
        let preview_body = preview_resp.text().await.expect("preview body");
        assert_eq!(preview_body, "preview-ok");

        // 2. Plugin artifacts route is mounted on the main server port and requires auth.
        let artifact_url = format!(
            "http://127.0.0.1:{}/api/v1/plugin-artifacts/nonexistent.plugin/index.js",
            bound_addr.port()
        );
        let unauth = client
            .get(&artifact_url)
            .send()
            .await
            .expect("unauth artifact request");
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
        server::http_client::drain_response_body(unauth).await;

        let authed = client
            .get(&artifact_url)
            .bearer_auth(token.as_str())
            .send()
            .await
            .expect("authed artifact request");
        assert_eq!(authed.status(), reqwest::StatusCode::NOT_FOUND);
        server::http_client::drain_response_body(authed).await;

        // 3. Exercise command dispatch on the 4 MiB stack runtime.
        let call_resp = client
            .post(format!(
                "http://127.0.0.1:{}/api/v1/call/automation_engine_status",
                bound_addr.port()
            ))
            .bearer_auth(token.as_str())
            .json(&serde_json::json!({
                "operation_id": Uuid::new_v4(),
                "args": {}
            }))
            .send()
            .await
            .expect("command call");
        assert_eq!(call_resp.status(), reqwest::StatusCode::OK);
        server::http_client::drain_response_body(call_resp).await;

        // 4. Graceful shutdown completes promptly and stops all tracked background tasks.
        let _ = shutdown_tx.send(());
        let serve_result = tokio::time::timeout(Duration::from_secs(10), serve_task)
            .await
            .expect("graceful shutdown must finish within 10s")
            .expect("serve task join");
        assert!(
            serve_result.is_ok(),
            "serve returned error: {serve_result:?}"
        );

        upstream_task.abort();
    });
}
