//! Shared pooled `reqwest::Client` singletons and response-draining hygiene.
//!
//! Building a fresh `reqwest::Client` per call leaks connection pools and leaves
//! half-closed `CLOSE_WAIT` sockets behind local TUN proxies when response bodies
//! are dropped unread. Use the shared singletons here (or [`configured_client_builder`]
//! when per-client customization such as DNS pinning or custom User-Agent is needed)
//! and pass any ignored [`reqwest::Response`] to [`drain_response_body`].

use std::{sync::LazyLock, time::Duration};

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(20);
pub const DEFAULT_POOL_MAX_IDLE_PER_HOST: usize = 4;
pub const DEFAULT_TCP_KEEPALIVE: Duration = Duration::from_secs(30);
pub const MAX_DRAIN_BODY_BYTES: usize = 64 * 1024;
const DRAIN_BODY_TIMEOUT: Duration = Duration::from_secs(2);

/// Returns a [`reqwest::ClientBuilder`] pre-configured with connection pooling,
/// idle eviction, TCP keepalive, and default connect/request timeouts.
pub fn configured_client_builder() -> reqwest::ClientBuilder {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    reqwest::Client::builder()
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .timeout(DEFAULT_REQUEST_TIMEOUT)
        .pool_idle_timeout(DEFAULT_POOL_IDLE_TIMEOUT)
        .pool_max_idle_per_host(DEFAULT_POOL_MAX_IDLE_PER_HOST)
        .tcp_keepalive(DEFAULT_TCP_KEEPALIVE)
}

/// Returns a [`reqwest::ClientBuilder`] with pool hygiene and TCP keepalive but
/// without a total request body timeout (for long-lived streaming / SSE calls).
pub fn configured_streaming_client_builder() -> reqwest::ClientBuilder {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    reqwest::Client::builder()
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .pool_idle_timeout(DEFAULT_POOL_IDLE_TIMEOUT)
        .pool_max_idle_per_host(DEFAULT_POOL_MAX_IDLE_PER_HOST)
        .tcp_keepalive(DEFAULT_TCP_KEEPALIVE)
}

fn build_or_fallback(builder: reqwest::ClientBuilder, label: &str) -> reqwest::Client {
    match builder.build() {
        Ok(client) => client,
        Err(error) => {
            tracing::error!(%error, client = label, "failed to build pooled reqwest client; falling back to default");
            reqwest::Client::new()
        }
    }
}

static SHARED_HTTP_CLIENT: LazyLock<reqwest::Client> =
    LazyLock::new(|| build_or_fallback(configured_client_builder(), "shared_http_client"));

static SHARED_NO_REDIRECT_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    build_or_fallback(
        configured_client_builder().redirect(reqwest::redirect::Policy::none()),
        "shared_no_redirect_http_client",
    )
});

static SHARED_LOOPBACK_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    build_or_fallback(
        configured_client_builder().no_proxy(),
        "shared_loopback_http_client",
    )
});

static SHARED_PREVIEW_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    build_or_fallback(
        configured_streaming_client_builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none()),
        "shared_preview_http_client",
    )
});

static SHARED_DOWNLOAD_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    build_or_fallback(
        configured_streaming_client_builder(),
        "shared_download_http_client",
    )
});

/// General-purpose outbound HTTP client singleton with bounded pool hygiene.
pub fn shared_http_client() -> &'static reqwest::Client {
    &SHARED_HTTP_CLIENT
}

/// Outbound HTTP client singleton that never follows `3xx` redirects.
pub fn shared_no_redirect_http_client() -> &'static reqwest::Client {
    &SHARED_NO_REDIRECT_HTTP_CLIENT
}

/// Loopback / LAN HTTP client singleton with `no_proxy()` enabled.
pub fn shared_loopback_http_client() -> &'static reqwest::Client {
    &SHARED_LOOPBACK_HTTP_CLIENT
}

/// Loopback-only, no-redirect HTTP client singleton suitable for streaming SSE
/// preview proxy responses while maintaining pool hygiene and TCP keepalive.
pub fn shared_preview_http_client() -> &'static reqwest::Client {
    &SHARED_PREVIEW_HTTP_CLIENT
}

/// Outbound HTTP client singleton without a fixed total request timeout, for
/// large streamed artifact downloads that enforce per-chunk idle timeouts.
pub fn shared_download_http_client() -> &'static reqwest::Client {
    &SHARED_DOWNLOAD_HTTP_CLIENT
}

/// Consumes up to [`MAX_DRAIN_BODY_BYTES`] of an ignored response body within a
/// short bounded timeout so Hyper can reuse or cleanly close the TCP connection
/// instead of stranding sockets in `CLOSE_WAIT`.
pub async fn drain_response_body(mut resp: reqwest::Response) {
    let _ = tokio::time::timeout(DRAIN_BODY_TIMEOUT, async move {
        let mut drained: usize = 0;
        while drained < MAX_DRAIN_BODY_BYTES {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    drained = drained.saturating_add(chunk.len());
                }
                Ok(None) | Err(_) => break,
            }
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use axum::{Router, routing::get};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn shared_clients_initialize_once_without_panicking() {
        assert!(std::ptr::eq(shared_http_client(), shared_http_client()));
        assert!(std::ptr::eq(
            shared_no_redirect_http_client(),
            shared_no_redirect_http_client()
        ));
        assert!(std::ptr::eq(
            shared_loopback_http_client(),
            shared_loopback_http_client()
        ));
        assert!(std::ptr::eq(
            shared_preview_http_client(),
            shared_preview_http_client()
        ));
        assert!(std::ptr::eq(
            shared_download_http_client(),
            shared_download_http_client()
        ));
    }

    #[tokio::test]
    async fn drain_response_body_handles_small_and_oversized_payloads_cleanly() {
        let oversized = vec![b'x'; MAX_DRAIN_BODY_BYTES * 3];
        let app = Router::new()
            .route("/small", get(|| async { "ok" }))
            .route(
                "/large",
                get({
                    let oversized = oversized.clone();
                    move || {
                        let body = oversized.clone();
                        async move { body }
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let small_resp = shared_loopback_http_client()
            .get(format!("http://{addr}/small"))
            .send()
            .await
            .expect("small request");
        assert!(small_resp.status().is_success());
        drain_response_body(small_resp).await;

        let large_resp = shared_loopback_http_client()
            .get(format!("http://{addr}/large"))
            .send()
            .await
            .expect("large request");
        assert!(large_resp.status().is_success());
        drain_response_body(large_resp).await;

        server.abort();
    }

    #[tokio::test]
    async fn per_request_timeout_aborts_stalled_upstream() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let stall = tokio::spawn(async move {
            if let Ok((_socket, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });

        let started = Instant::now();
        let err = shared_loopback_http_client()
            .get(format!("http://{addr}/hang"))
            .timeout(Duration::from_millis(200))
            .send()
            .await
            .expect_err("stalled upstream should time out");
        assert!(err.is_timeout(), "expected timeout error, got: {err}");
        assert!(started.elapsed() < Duration::from_secs(5));

        stall.abort();
    }
}
