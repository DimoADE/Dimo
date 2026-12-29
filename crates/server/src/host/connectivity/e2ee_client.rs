//! Rust E2EE v1/v2 client matching `crates/server/src/e2ee.rs` and `crates/server/src/ws.rs`.
//!
//! Used by `RemoteDesktopRegistry` and `host_client` so Desktop <-> Remote Host traffic over
//! relays and untrusted networks is end-to-end encrypted with ephemeral ECDH P-256 + HKDF-SHA256
//! + AES-256-GCM, and authenticated via Host Ed25519 handshake signatures (E2EE v2).

use std::time::{SystemTime, UNIX_EPOCH};

use base64::{
    Engine as _,
    engine::general_purpose::{
        STANDARD as BASE64, STANDARD_NO_PAD as BASE64_NO_PAD, URL_SAFE as BASE64_URL_PAD,
        URL_SAFE_NO_PAD as BASE64_URL,
    },
};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use ring::{
    agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral},
    rand::SystemRandom,
};

use crate::{
    e2ee::{
        AAD_AUTH, AAD_REQ, AAD_RESP, AAD_WS, E2EE_HANDSHAKE_VERSION_V2, E2EE_VERSION, HEADER_E2EE,
        HEADER_E2EE_AUTH, HEADER_E2EE_CLIENT_PUB, HEADER_E2EE_HOST_ID, HEADER_E2EE_HOST_PUB,
        HEADER_E2EE_SERVER_PUB, HEADER_E2EE_SERVER_SIG, HEADER_E2EE_SESSION, HEADER_E2EE_TS,
        HEADER_E2EE_VERSION, decrypt_payload, derive_aes256_key, encrypt_payload,
    },
    host::connectivity::host_identity::{build_e2ee_v2_transcript, verify_e2ee_v2_signature},
};

pub const MAX_E2EE_V2_CLOCK_SKEW_SECS: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E2eeHandshakeVersion {
    V1,
    V2,
}

#[derive(Debug, Clone, Default)]
pub struct E2eeHandshakeOptions {
    pub expected_host_id: Option<String>,
    pub expected_host_pubkey: Option<String>,
    pub now_unix_sec: Option<u64>,
}

#[derive(Clone)]
pub struct E2eeClientSession {
    pub session_id: String,
    pub key: [u8; 32],
    pub client_pub_b64: String,
    pub version: E2eeHandshakeVersion,
    pub host_id: Option<String>,
    pub host_identity_pubkey: Option<String>,
}

impl std::fmt::Debug for E2eeClientSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("E2eeClientSession")
            .field("session_id", &self.session_id)
            .field("version", &self.version)
            .field("host_id", &self.host_id)
            .field("host_identity_pubkey", &self.host_identity_pubkey)
            .field("key", &"[REDACTED]")
            .finish()
    }
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn header_trimmed<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

fn decode_b64_flexible(input: &str) -> Option<Vec<u8>> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    BASE64_URL
        .decode(trimmed)
        .or_else(|_| BASE64_URL_PAD.decode(trimmed))
        .or_else(|_| BASE64_NO_PAD.decode(trimmed))
        .or_else(|_| BASE64.decode(trimmed))
        .ok()
}

fn decode_ed25519_pubkey(input: &str, label: &str) -> Result<Vec<u8>, String> {
    let bytes = decode_b64_flexible(input)
        .ok_or_else(|| format!("invalid {label} Ed25519 public key encoding"))?;
    if bytes.len() != 32 {
        return Err(format!(
            "invalid {label} Ed25519 public key length: expected 32 bytes, got {}",
            bytes.len()
        ));
    }
    Ok(bytes)
}

struct VerifiedHandshakeMetadata {
    version: E2eeHandshakeVersion,
    host_id: Option<String>,
    host_identity_pubkey: Option<String>,
}

fn verify_handshake_response_headers(
    headers: &HeaderMap,
    session_id: &str,
    client_pub_b64: &str,
    server_pub_b64: &str,
    options: &E2eeHandshakeOptions,
) -> Result<VerifiedHandshakeMetadata, String> {
    let version_header = header_trimmed(headers, HEADER_E2EE_VERSION);
    let server_sig_header = header_trimmed(headers, HEADER_E2EE_SERVER_SIG);
    let is_v2 = version_header.is_some_and(|v| v.eq_ignore_ascii_case(E2EE_HANDSHAKE_VERSION_V2))
        || server_sig_header.is_some();

    let expected_host_id = options
        .expected_host_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let expected_host_pubkey = options
        .expected_host_pubkey
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());

    if !is_v2 {
        if expected_host_pubkey.is_some() {
            return Err(
                "remote Host attempted unsigned E2EE v1 handshake; refusing downgrade for pinned v2 Host"
                    .to_string(),
            );
        }
        return Ok(VerifiedHandshakeMetadata {
            version: E2eeHandshakeVersion::V1,
            host_id: None,
            host_identity_pubkey: None,
        });
    }

    let host_id = header_trimmed(headers, HEADER_E2EE_HOST_ID).unwrap_or("");
    let host_pub = header_trimmed(headers, HEADER_E2EE_HOST_PUB)
        .ok_or_else(|| "E2EE v2 handshake response missing x-dimo-e2ee-host-pub".to_string())?;
    let ts_raw = header_trimmed(headers, HEADER_E2EE_TS)
        .ok_or_else(|| "E2EE v2 handshake response missing x-dimo-e2ee-ts".to_string())?;
    let unix_ts = ts_raw
        .parse::<u64>()
        .map_err(|_| format!("E2EE v2 handshake response has invalid x-dimo-e2ee-ts: {ts_raw}"))?;
    let server_sig = server_sig_header
        .ok_or_else(|| "E2EE v2 handshake response missing x-dimo-e2ee-server-sig".to_string())?;

    let now = options.now_unix_sec.unwrap_or_else(current_unix_secs);
    if now.abs_diff(unix_ts) > MAX_E2EE_V2_CLOCK_SKEW_SECS {
        return Err(format!(
            "E2EE v2 handshake timestamp skew exceeds {MAX_E2EE_V2_CLOCK_SKEW_SECS}s (server={unix_ts}, local={now})"
        ));
    }

    if let Some(expected_id) = expected_host_id
        && !host_id.is_empty()
        && host_id != expected_id
    {
        return Err(format!(
            "E2EE v2 host identity mismatch: expected '{expected_id}', got '{host_id}'"
        ));
    }

    let presented_pub_bytes = decode_ed25519_pubkey(host_pub, "presented Host")?;
    if let Some(expected_pub) = expected_host_pubkey {
        let expected_pub_bytes = decode_ed25519_pubkey(expected_pub, "pinned Host")?;
        if presented_pub_bytes != expected_pub_bytes {
            return Err(
                "E2EE v2 Host identity public key mismatch (pinned key differs from presented key)"
                    .to_string(),
            );
        }
    }

    let transcript =
        build_e2ee_v2_transcript(host_id, session_id, client_pub_b64, server_pub_b64, unix_ts);
    verify_e2ee_v2_signature(host_pub, &transcript, server_sig)?;

    Ok(VerifiedHandshakeMetadata {
        version: E2eeHandshakeVersion::V2,
        host_id: (!host_id.is_empty()).then(|| host_id.to_string()),
        host_identity_pubkey: Some(BASE64_URL.encode(&presented_pub_bytes)),
    })
}

pub async fn handshake_with_options(
    client: &reqwest::Client,
    base_url: &str,
    options: E2eeHandshakeOptions,
) -> Result<E2eeClientSession, String> {
    let rng = SystemRandom::new();
    let client_priv = EphemeralPrivateKey::generate(&ECDH_P256, &rng)
        .map_err(|_| "failed to generate E2EE P-256 keypair".to_string())?;
    let client_pub = client_priv
        .compute_public_key()
        .map_err(|_| "failed to compute E2EE public key".to_string())?;
    let client_pub_b64 = BASE64.encode(client_pub.as_ref());

    let clean_base = base_url.trim_end_matches('/');
    let handshake_url = format!("{clean_base}/api/v1/e2ee/handshake");
    let mut response = client
        .get(&handshake_url)
        .header(HEADER_E2EE_CLIENT_PUB, &client_pub_b64)
        .send()
        .await
        .map_err(|error| format!("E2EE handshake request to {handshake_url} failed: {error}"))?;

    // Older Host versions and some reverse proxies expose the same signed
    // handshake headers on /health without mounting the dedicated route.
    if matches!(response.status().as_u16(), 404 | 405) {
        let health_url = format!("{clean_base}/health");
        response = client
            .get(&health_url)
            .header(HEADER_E2EE_CLIENT_PUB, &client_pub_b64)
            .send()
            .await
            .map_err(|error| format!("E2EE handshake request to {health_url} failed: {error}"))?;
    }

    if !response.status().is_success() {
        return Err(format!(
            "E2EE handshake returned HTTP {} at {}",
            response.status().as_u16(),
            response.url()
        ));
    }

    let session_id = header_trimmed(response.headers(), HEADER_E2EE_SESSION)
        .ok_or_else(|| "remote Host did not return x-dimo-e2ee-session".to_string())?
        .to_string();
    let server_pub_b64 = header_trimmed(response.headers(), HEADER_E2EE_SERVER_PUB)
        .ok_or_else(|| "remote Host did not return x-dimo-e2ee-server-pub".to_string())?
        .to_string();

    let verified = verify_handshake_response_headers(
        response.headers(),
        &session_id,
        &client_pub_b64,
        &server_pub_b64,
        &options,
    )?;

    let server_pub_bytes = BASE64
        .decode(&server_pub_b64)
        .map_err(|_| "invalid server E2EE public key encoding".to_string())?;
    let key = agree_ephemeral(
        client_priv,
        &UnparsedPublicKey::new(&ECDH_P256, &server_pub_bytes),
        derive_aes256_key,
    )
    .map_err(|_| "E2EE ECDH key agreement failed".to_string())?;

    Ok(E2eeClientSession {
        session_id,
        key,
        client_pub_b64,
        version: verified.version,
        host_id: verified.host_id,
        host_identity_pubkey: verified.host_identity_pubkey,
    })
}

pub fn build_encrypted_headers(
    session: &E2eeClientSession,
    bearer_token: Option<&str>,
) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static(HEADER_E2EE),
        HeaderValue::from_static(E2EE_VERSION),
    );
    headers.insert(
        HeaderName::from_static(HEADER_E2EE_SESSION),
        HeaderValue::from_str(&session.session_id).map_err(|e| e.to_string())?,
    );
    headers.insert(
        HeaderName::from_static(HEADER_E2EE_CLIENT_PUB),
        HeaderValue::from_str(&session.client_pub_b64).map_err(|e| e.to_string())?,
    );
    if let Some(token) = bearer_token {
        let auth_plaintext = format!("Bearer {token}");
        let enc_auth = encrypt_payload(&session.key, AAD_AUTH, auth_plaintext.as_bytes())
            .map_err(str::to_string)?;
        headers.insert(
            HeaderName::from_static(HEADER_E2EE_AUTH),
            HeaderValue::from_str(&enc_auth).map_err(|e| e.to_string())?,
        );
    }
    headers.remove(AUTHORIZATION);
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    Ok(headers)
}

pub fn encrypt_request_body(
    session: &E2eeClientSession,
    plaintext: &[u8],
) -> Result<String, String> {
    encrypt_payload(&session.key, AAD_REQ, plaintext).map_err(str::to_string)
}

pub fn decrypt_response_bytes(
    session: &E2eeClientSession,
    headers: &HeaderMap,
    raw_body: &[u8],
) -> Result<Vec<u8>, String> {
    let is_e2ee = headers
        .get(HEADER_E2EE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case(E2EE_VERSION));
    if !is_e2ee || raw_body.is_empty() {
        return Ok(raw_body.to_vec());
    }
    let encoded = std::str::from_utf8(raw_body)
        .map_err(|_| "E2EE response body was not valid UTF-8".to_string())?;
    decrypt_payload(&session.key, AAD_RESP, encoded.trim()).map_err(str::to_string)
}

pub fn encrypt_ws_text(
    session: &E2eeClientSession,
    plaintext_json: &str,
) -> Result<String, String> {
    let cipher =
        encrypt_payload(&session.key, AAD_WS, plaintext_json.as_bytes()).map_err(str::to_string)?;
    Ok(serde_json::json!({
        "type": "e2ee",
        "d": cipher,
    })
    .to_string())
}

pub fn decrypt_ws_text(session: &E2eeClientSession, wire_text: &str) -> Result<String, String> {
    let parsed: serde_json::Value =
        serde_json::from_str(wire_text).map_err(|e| format!("invalid WS JSON frame: {e}"))?;
    if parsed.get("type").and_then(|v| v.as_str()) == Some("e2ee") {
        let cipher = parsed
            .get("d")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "missing E2EE WS ciphertext field".to_string())?;
        let plain = decrypt_payload(&session.key, AAD_WS, cipher).map_err(str::to_string)?;
        return String::from_utf8(plain).map_err(|e| format!("invalid E2EE WS UTF-8: {e}"));
    }
    Err("expected encrypted E2EE WebSocket frame".to_string())
}

pub fn ws_e2ee_subprotocol(session: &E2eeClientSession) -> String {
    format!("dimo.e2ee.{}", session.session_id)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        Router,
        http::{HeaderMap as AxumHeaderMap, HeaderValue as AxumHeaderValue, StatusCode},
        response::IntoResponse,
        routing::get,
    };

    use super::*;
    use crate::host::connectivity::host_identity::HostIdentity;

    fn make_v2_headers(
        identity: &HostIdentity,
        host_id: &str,
        session_id: &str,
        client_pub_b64: &str,
        server_pub_b64: &str,
        unix_ts: u64,
    ) -> HeaderMap {
        let sig = identity.sign_e2ee_v2_handshake(
            host_id,
            session_id,
            client_pub_b64,
            server_pub_b64,
            unix_ts,
        );
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static(HEADER_E2EE_VERSION),
            HeaderValue::from_static(E2EE_HANDSHAKE_VERSION_V2),
        );
        headers.insert(
            HeaderName::from_static(HEADER_E2EE_HOST_ID),
            HeaderValue::from_str(host_id).unwrap(),
        );
        headers.insert(
            HeaderName::from_static(HEADER_E2EE_HOST_PUB),
            HeaderValue::from_str(&identity.public_key_b64url()).unwrap(),
        );
        headers.insert(
            HeaderName::from_static(HEADER_E2EE_TS),
            HeaderValue::from_str(&unix_ts.to_string()).unwrap(),
        );
        headers.insert(
            HeaderName::from_static(HEADER_E2EE_SERVER_SIG),
            HeaderValue::from_str(&sig).unwrap(),
        );
        headers
    }

    #[test]
    fn verifies_v2_signature_and_rejects_tampering_skew_mismatch_and_downgrade() {
        let dir = tempfile::tempdir().expect("tempdir");
        let host_id = "host-v2-test";
        let session_id = "sess-0123456789abcdef";
        let client_pub = "BClientPubExample==";
        let server_pub = "BServerPubExample==";
        let now_ts = 1_750_000_000u64;

        let identity =
            HostIdentity::load_or_create_at(&dir.path().join("id1.json")).expect("identity");
        let other_identity =
            HostIdentity::load_or_create_at(&dir.path().join("id2.json")).expect("other identity");
        let pub_b64 = identity.public_key_b64url();

        let headers = make_v2_headers(
            &identity, host_id, session_id, client_pub, server_pub, now_ts,
        );

        // 1. Valid v2 handshake verifies and pins identity.
        let verified = verify_handshake_response_headers(
            &headers,
            session_id,
            client_pub,
            server_pub,
            &E2eeHandshakeOptions {
                expected_host_id: Some(host_id.to_string()),
                expected_host_pubkey: Some(pub_b64.clone()),
                now_unix_sec: Some(now_ts + 30),
            },
        )
        .expect("valid v2 handshake");
        assert_eq!(verified.version, E2eeHandshakeVersion::V2);
        assert_eq!(verified.host_id.as_deref(), Some(host_id));
        assert_eq!(
            verified.host_identity_pubkey.as_deref(),
            Some(pub_b64.as_str())
        );

        // 2. Standard base64 pinned pubkey matches base64url presented pubkey.
        let pub_std = BASE64.encode(BASE64_URL.decode(&pub_b64).unwrap());
        verify_handshake_response_headers(
            &headers,
            session_id,
            client_pub,
            server_pub,
            &E2eeHandshakeOptions {
                expected_host_id: Some(host_id.to_string()),
                expected_host_pubkey: Some(pub_std),
                now_unix_sec: Some(now_ts),
            },
        )
        .expect("standard base64 pinned pubkey must match");

        // 3. Tampered server_pub_b64 fails signature verification.
        let err = verify_handshake_response_headers(
            &headers,
            session_id,
            client_pub,
            "BMitmServerPub==",
            &E2eeHandshakeOptions {
                expected_host_id: Some(host_id.to_string()),
                expected_host_pubkey: Some(pub_b64.clone()),
                now_unix_sec: Some(now_ts),
            },
        )
        .err()
        .expect("tampered server pub must fail");
        assert!(err.contains("signature verification failed"), "got: {err}");

        // 4. Clock skew > 120s (past or future) fails closed.
        let past_err = verify_handshake_response_headers(
            &headers,
            session_id,
            client_pub,
            server_pub,
            &E2eeHandshakeOptions {
                now_unix_sec: Some(now_ts + 121),
                ..Default::default()
            },
        )
        .err()
        .expect("stale timestamp must fail");
        assert!(past_err.contains("skew"), "got: {past_err}");

        let future_err = verify_handshake_response_headers(
            &headers,
            session_id,
            client_pub,
            server_pub,
            &E2eeHandshakeOptions {
                now_unix_sec: Some(now_ts - 121),
                ..Default::default()
            },
        )
        .err()
        .expect("future timestamp must fail");
        assert!(future_err.contains("skew"), "got: {future_err}");

        // 5. Pinned pubkey mismatch fails closed.
        let mismatch_err = verify_handshake_response_headers(
            &headers,
            session_id,
            client_pub,
            server_pub,
            &E2eeHandshakeOptions {
                expected_host_pubkey: Some(other_identity.public_key_b64url()),
                now_unix_sec: Some(now_ts),
                ..Default::default()
            },
        )
        .err()
        .expect("pinned pubkey mismatch must fail");
        assert!(mismatch_err.contains("mismatch"), "got: {mismatch_err}");

        // 6. Expected host_id mismatch fails closed.
        let host_id_err = verify_handshake_response_headers(
            &headers,
            session_id,
            client_pub,
            server_pub,
            &E2eeHandshakeOptions {
                expected_host_id: Some("host-other".to_string()),
                now_unix_sec: Some(now_ts),
                ..Default::default()
            },
        )
        .err()
        .expect("host_id mismatch must fail");
        assert!(
            host_id_err.contains("host identity mismatch"),
            "got: {host_id_err}"
        );

        // 7. V2 -> V1 downgrade rejected when host pubkey is pinned.
        let v1_headers = HeaderMap::new();
        let downgrade_err = verify_handshake_response_headers(
            &v1_headers,
            session_id,
            client_pub,
            server_pub,
            &E2eeHandshakeOptions {
                expected_host_pubkey: Some(pub_b64),
                now_unix_sec: Some(now_ts),
                ..Default::default()
            },
        )
        .err()
        .expect("v2->v1 downgrade must fail closed");
        assert!(downgrade_err.contains("downgrade"), "got: {downgrade_err}");

        // 8. Unpinned legacy v1 handshake succeeds as V1.
        let legacy = verify_handshake_response_headers(
            &v1_headers,
            session_id,
            client_pub,
            server_pub,
            &E2eeHandshakeOptions::default(),
        )
        .expect("unpinned v1 allowed");
        assert_eq!(legacy.version, E2eeHandshakeVersion::V1);
        assert!(legacy.host_identity_pubkey.is_none());
    }

    #[tokio::test]
    async fn handshake_with_options_end_to_end_v2_and_downgrade_rejection() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let dir = tempfile::tempdir().expect("tempdir");
        let identity = Arc::new(
            HostIdentity::load_or_create_at(&dir.path().join("host-id.json")).expect("identity"),
        );
        let expected_pub = identity.public_key_b64url();
        let host_id = "host-e2e-v2";

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let id_clone = Arc::clone(&identity);
        let router = Router::new().route(
            "/api/v1/e2ee/handshake",
            get(move |headers: AxumHeaderMap| {
                let id_clone = Arc::clone(&id_clone);
                async move {
                    let client_pub = headers
                        .get(HEADER_E2EE_CLIENT_PUB)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let session = crate::e2ee::get_or_create_session_for_client_pub(&client_pub)
                        .expect("e2ee session");
                    let unix_ts = current_unix_secs();
                    let sig = id_clone.sign_e2ee_v2_handshake(
                        host_id,
                        &session.session_id,
                        &client_pub,
                        &session.server_pub_b64,
                        unix_ts,
                    );
                    let mut resp = StatusCode::NO_CONTENT.into_response();
                    let h = resp.headers_mut();
                    h.insert(
                        HEADER_E2EE_SESSION,
                        AxumHeaderValue::from_str(&session.session_id).unwrap(),
                    );
                    h.insert(
                        HEADER_E2EE_SERVER_PUB,
                        AxumHeaderValue::from_str(&session.server_pub_b64).unwrap(),
                    );
                    h.insert(
                        HEADER_E2EE_VERSION,
                        AxumHeaderValue::from_static(E2EE_HANDSHAKE_VERSION_V2),
                    );
                    h.insert(HEADER_E2EE_HOST_ID, AxumHeaderValue::from_static(host_id));
                    h.insert(
                        HEADER_E2EE_HOST_PUB,
                        AxumHeaderValue::from_str(&id_clone.public_key_b64url()).unwrap(),
                    );
                    h.insert(
                        HEADER_E2EE_TS,
                        AxumHeaderValue::from_str(&unix_ts.to_string()).unwrap(),
                    );
                    h.insert(
                        HEADER_E2EE_SERVER_SIG,
                        AxumHeaderValue::from_str(&sig).unwrap(),
                    );
                    resp
                }
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, router).await });

        let client = reqwest::Client::new();
        let base_url = format!("http://{addr}");
        let session = handshake_with_options(
            &client,
            &base_url,
            E2eeHandshakeOptions {
                expected_host_id: Some(host_id.to_string()),
                expected_host_pubkey: Some(expected_pub.clone()),
                now_unix_sec: None,
            },
        )
        .await
        .expect("v2 handshake succeeds");

        assert_eq!(session.version, E2eeHandshakeVersion::V2);
        assert_eq!(session.host_id.as_deref(), Some(host_id));
        assert_eq!(
            session.host_identity_pubkey.as_deref(),
            Some(expected_pub.as_str())
        );

        let wrong_id = HostIdentity::load_or_create_at(&dir.path().join("other.json")).unwrap();
        let err = handshake_with_options(
            &client,
            &base_url,
            E2eeHandshakeOptions {
                expected_host_id: Some(host_id.to_string()),
                expected_host_pubkey: Some(wrong_id.public_key_b64url()),
                now_unix_sec: None,
            },
        )
        .await
        .expect_err("wrong pinned key must fail");
        assert!(err.contains("mismatch"), "got: {err}");

        task.abort();
    }

    #[tokio::test]
    async fn handshake_falls_back_to_health_when_dedicated_route_is_missing() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let dir = tempfile::tempdir().expect("tempdir");
        let identity = Arc::new(
            HostIdentity::load_or_create_at(&dir.path().join("host-id.json")).expect("identity"),
        );
        let identity_for_health = Arc::clone(&identity);
        let host_id = "host-health-fallback";
        let router = Router::new().route(
            "/health",
            get(move |headers: AxumHeaderMap| {
                let identity = Arc::clone(&identity_for_health);
                async move {
                    let client_pub = headers
                        .get(HEADER_E2EE_CLIENT_PUB)
                        .and_then(|value| value.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let session = crate::e2ee::get_or_create_session_for_client_pub(&client_pub)
                        .expect("E2EE session");
                    let unix_ts = current_unix_secs();
                    let mut response = StatusCode::NO_CONTENT.into_response();
                    let response_headers = response.headers_mut();
                    response_headers.extend(make_v2_headers(
                        &identity,
                        host_id,
                        &session.session_id,
                        &client_pub,
                        &session.server_pub_b64,
                        unix_ts,
                    ));
                    response_headers.insert(
                        HeaderName::from_static(HEADER_E2EE_SESSION),
                        AxumHeaderValue::from_str(&session.session_id).unwrap(),
                    );
                    response_headers.insert(
                        HeaderName::from_static(HEADER_E2EE_SERVER_PUB),
                        AxumHeaderValue::from_str(&session.server_pub_b64).unwrap(),
                    );
                    response
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("address");
        let task = tokio::spawn(async move { axum::serve(listener, router).await });

        let session = handshake_with_options(
            &reqwest::Client::new(),
            &format!("http://{address}"),
            E2eeHandshakeOptions {
                expected_host_id: Some(host_id.to_string()),
                expected_host_pubkey: Some(identity.public_key_b64url()),
                now_unix_sec: None,
            },
        )
        .await
        .expect("health handshake succeeds");

        assert_eq!(session.version, E2eeHandshakeVersion::V2);
        assert_eq!(session.host_id.as_deref(), Some(host_id));
        task.abort();
    }
}
