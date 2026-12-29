//! Host HTTP routes for zero-context `request_secret` fulfillment and dual-auth MCP
//! (OAuth 2.1 + paired host/device bearer token).

use std::{collections::HashMap, sync::Arc};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use delegation::SecretVaultError;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::runtime::ServerState;

#[derive(Debug, Deserialize)]
struct PendingSecretsQuery {
    conversation_id: String,
}

#[derive(Debug, Deserialize)]
struct SubmitSecretBody {
    #[serde(default)]
    values: HashMap<String, String>,
}

/// Protected routes mounted under `/api/v1` (behind `require_token`) for interactive
/// secret collection UI.
pub(crate) fn secret_routes<R: Send + Sync + 'static>() -> Router<Arc<ServerState<R>>> {
    Router::new()
        .route("/secrets/pending", get(list_pending_secrets::<R>))
        .route("/secrets/{request_id}/submit", post(submit_secret::<R>))
        .route("/secrets/{request_id}/decline", post(decline_secret::<R>))
}

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, max-age=0"),
    );
    response
}

async fn list_pending_secrets<R>(
    State(state): State<Arc<ServerState<R>>>,
    Query(query): Query<PendingSecretsQuery>,
) -> Response {
    let Ok(conversation_id) = Uuid::parse_str(query.conversation_id.trim()) else {
        return no_store(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error_code": "invalid_conversation_id",
                    "message": "conversation_id must be a valid UUID",
                })),
            )
                .into_response(),
        );
    };
    let requests = state.secret_vault.list_pending(conversation_id);
    no_store((StatusCode::OK, Json(json!({ "requests": requests }))).into_response())
}

async fn submit_secret<R>(
    State(state): State<Arc<ServerState<R>>>,
    Path(request_id): Path<String>,
    Json(body): Json<SubmitSecretBody>,
) -> Response {
    match state.secret_vault.submit_request(&request_id, body.values) {
        Ok(summary) => {
            no_store((StatusCode::OK, Json(json!({ "summary": summary }))).into_response())
        }
        Err(SecretVaultError::MissingRequiredFields(missing)) => no_store(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "error_code": "missing_required_fields",
                    "missing_fields": missing,
                })),
            )
                .into_response(),
        ),
        Err(SecretVaultError::NotFound(id)) => no_store(
            (
                StatusCode::NOT_FOUND,
                Json(json!({
                    "error_code": "not_found",
                    "message": format!("secret request `{id}` not found"),
                })),
            )
                .into_response(),
        ),
        Err(SecretVaultError::Expired(id)) => no_store(
            (
                StatusCode::GONE,
                Json(json!({
                    "error_code": "expired",
                    "message": format!("secret request `{id}` has expired"),
                })),
            )
                .into_response(),
        ),
        Err(SecretVaultError::Io(err)) => no_store(
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error_code": "secret_storage_error",
                    "message": err.to_string(),
                })),
            )
                .into_response(),
        ),
    }
}

async fn decline_secret<R>(
    State(state): State<Arc<ServerState<R>>>,
    Path(request_id): Path<String>,
) -> Response {
    match state.secret_vault.decline_request(&request_id) {
        Ok(()) => no_store((StatusCode::OK, Json(json!({ "declined": true }))).into_response()),
        Err(SecretVaultError::NotFound(id)) => no_store(
            (
                StatusCode::NOT_FOUND,
                Json(json!({
                    "error_code": "not_found",
                    "message": format!("secret request `{id}` not found"),
                })),
            )
                .into_response(),
        ),
        Err(SecretVaultError::Expired(id)) => no_store(
            (
                StatusCode::GONE,
                Json(json!({
                    "error_code": "expired",
                    "message": format!("secret request `{id}` has expired"),
                })),
            )
                .into_response(),
        ),
        Err(err) => no_store(
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error_code": "secret_decline_error",
                    "message": err.to_string(),
                })),
            )
                .into_response(),
        ),
    }
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = token.trim();
    (!token.is_empty()).then_some(token)
}

fn parse_mcp_json_body(body: &Bytes) -> Result<Value, Box<Response>> {
    serde_json::from_slice::<Value>(body).map_err(|err| {
        Box::new(
            (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("Invalid JSON-RPC payload: {err}"),
                    },
                })),
            )
                .into_response(),
        )
    })
}

/// Dual-auth MCP endpoint mounted at both `/mcp` and `/api/v1/mcp`:
/// 1. Validates OAuth 2.1 access tokens first (enforcing scope, external-tool
///    disallowance, and mode-limit ceiling).
/// 2. Falls back to existing paired host/device bearer tokens for backward
///    compatibility.
/// 3. Returns RFC 9728 `401 Unauthorized` with `WWW-Authenticate: Bearer
///    resource_metadata="..."` when unauthenticated or invalid.
pub(crate) async fn dual_auth_mcp_handler<R: Send + Sync + 'static>(
    State(state): State<Arc<ServerState<R>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(bearer) = extract_bearer_token(&headers) {
        if let Some(verified) = state.mcp_oauth.verify_access_token(bearer) {
            let payload = match parse_mcp_json_body(&body) {
                Ok(value) => value,
                Err(resp) => return *resp,
            };
            return crate::product_mcp::remote_mcp_jsonrpc_with_auth(
                headers,
                Json(payload),
                Some(verified),
            )
            .await;
        }

        match state.authenticate_bearer_token(bearer, &headers).await {
            Ok(Some(credential)) => match state.is_credential_active(&credential).await {
                Ok(true) => {
                    let payload = match parse_mcp_json_body(&body) {
                        Ok(value) => value,
                        Err(resp) => return *resp,
                    };
                    return crate::product_mcp::remote_mcp_jsonrpc_with_auth(
                        headers,
                        Json(payload),
                        None,
                    )
                    .await;
                }
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!(%err, "failed to verify credential activity for MCP endpoint");
                    return StatusCode::SERVICE_UNAVAILABLE.into_response();
                }
            },
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(%err, "failed to authenticate bearer token for MCP endpoint");
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
        }
    }

    let origin =
        crate::mcp_oauth::resolve_request_origin(&headers, state.mcp_oauth.issuer_origin());
    crate::mcp_oauth::unauthorized_mcp_response(&origin)
}

#[cfg(test)]
mod tests {
    use std::{str::FromStr, sync::Arc};

    use application::{ApplicationCore, SqliteConversationRepository};
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use delegation::{SecretVault, SecretVaultConfig};
    use delegation_proto::{SecretDeliveryMode, SecretFieldSpec, SecretRequestSpec};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    use tower::ServiceExt;
    use uuid::Uuid;

    use crate::{
        ServerConfig, ServerRuntime, ServerToken,
        mcp_oauth::{
            AuthorizeRequestParams, DynamicClientRegistrationRequest, McpOAuthScope, McpOAuthStore,
            TokenEndpointRequest,
        },
    };

    const TEST_HOST_TOKEN: &str = "secret-routes-test-token-with-32-bytes";

    async fn test_runtime(
        token: &ServerToken,
        vault: Arc<SecretVault>,
        oauth: Arc<McpOAuthStore>,
    ) -> ServerRuntime<SqliteConversationRepository> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .expect("sqlite options")
            .foreign_keys(false);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("memory database");
        let core = ApplicationCore::new(SqliteConversationRepository::new(pool));
        ServerRuntime::new(ServerConfig::default(), token.clone(), core)
            .with_secret_vault(vault)
            .with_mcp_oauth(oauth)
    }

    async fn read_json(resp: axum::response::Response) -> Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn issue_oauth_token(store: &McpOAuthStore, scope: McpOAuthScope) -> String {
        let client = store
            .register_client(DynamicClientRegistrationRequest {
                client_name: Some("Test MCP Client".into()),
                redirect_uris: vec!["http://127.0.0.1:4321/callback".into()],
                grant_types: None,
                response_types: None,
                token_endpoint_auth_method: None,
                scope: Some(scope.as_str().into()),
            })
            .expect("register client");
        let verifier = "test-pkce-verifier-0123456789abcdefghijklmnopqrstuvwxyz";
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let pending = store
            .create_authorization_request(AuthorizeRequestParams {
                response_type: "code".into(),
                client_id: client.client_id.clone(),
                redirect_uri: "http://127.0.0.1:4321/callback".into(),
                scope: Some(scope.as_str().into()),
                state: Some("state-123".into()),
                code_challenge: challenge,
                code_challenge_method: "S256".into(),
                resource: None,
            })
            .expect("create authorization request");
        let approved = store
            .approve_authorization(&pending.request_id, Some(scope))
            .expect("approve authorization");
        let tokens = store
            .exchange_token(TokenEndpointRequest {
                grant_type: "authorization_code".into(),
                code: Some(approved.code),
                redirect_uri: Some("http://127.0.0.1:4321/callback".into()),
                client_id: Some(client.client_id),
                code_verifier: Some(verifier.into()),
                refresh_token: None,
                scope: None,
            })
            .expect("exchange token");
        tokens.access_token
    }

    #[tokio::test]
    async fn secrets_routes_list_submit_validate_and_decline() {
        let token = ServerToken::new(TEST_HOST_TOKEN);
        let vault = Arc::new(SecretVault::with_config(SecretVaultConfig {
            temp_root: Some(std::env::temp_dir()),
            ..Default::default()
        }));
        let oauth = Arc::new(McpOAuthStore::new_in_memory());
        let app = test_runtime(&token, Arc::clone(&vault), oauth)
            .await
            .router();
        let conversation_id = Uuid::new_v4();

        let (request_id, mut rx) = vault.create_request(
            conversation_id,
            SecretRequestSpec {
                title: "Cloud credentials".into(),
                reason: Some("Needed for deploy".into()),
                fields: vec![
                    SecretFieldSpec {
                        id: "api_key".into(),
                        label: "API Key".into(),
                        description: None,
                        required: true,
                        placeholder: None,
                        delivery: SecretDeliveryMode::SecretRef,
                    },
                    SecretFieldSpec {
                        id: "optional_note".into(),
                        label: "Optional".into(),
                        description: None,
                        required: false,
                        placeholder: None,
                        delivery: SecretDeliveryMode::SecretRef,
                    },
                ],
            },
        );

        // Unauthenticated request is rejected by require_token.
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/secrets/pending?conversation_id={conversation_id}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Authenticated list returns the pending request.
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/secrets/pending?conversation_id={conversation_id}"
                    ))
                    .header(header::AUTHORIZATION, format!("Bearer {}", token.as_str()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let listed = read_json(list_resp).await;
        assert_eq!(listed["requests"].as_array().unwrap().len(), 1);
        assert_eq!(listed["requests"][0]["request_id"], request_id);

        // Missing required fields returns 400 with missing_fields and keeps request open.
        let missing_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/secrets/{request_id}/submit"))
                    .header(header::AUTHORIZATION, format!("Bearer {}", token.as_str()))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "values": {} }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_resp.status(), StatusCode::BAD_REQUEST);
        let missing_body = read_json(missing_resp).await;
        assert_eq!(missing_body["error_code"], "missing_required_fields");
        assert_eq!(missing_body["missing_fields"], json!(["api_key"]));

        // Submitting required field succeeds and NEVER echoes plaintext.
        let submit_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/secrets/{request_id}/submit"))
                    .header(header::AUTHORIZATION, format!("Bearer {}", token.as_str()))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "values": { "api_key": "super-secret-value" } }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(submit_resp.status(), StatusCode::OK);
        assert!(
            submit_resp
                .headers()
                .get(header::CACHE_CONTROL)
                .unwrap()
                .to_str()
                .unwrap()
                .contains("no-store")
        );
        let submit_body = read_json(submit_resp).await;
        assert!(!submit_body.to_string().contains("super-secret-value"));
        let secret_ref = submit_body["summary"]["fields"][0]["secret_ref"]
            .as_str()
            .expect("secret_ref present");
        assert!(secret_ref.starts_with("sec_"));
        assert_eq!(
            vault
                .resolve_secret_ref(secret_ref, Some(conversation_id))
                .as_deref(),
            Some("super-secret-value")
        );
        assert!(rx.try_recv().is_ok());

        // Second request can be declined.
        let (decline_id, mut decline_rx) = vault.create_request(
            conversation_id,
            SecretRequestSpec {
                title: "Declinable".into(),
                reason: None,
                fields: vec![SecretFieldSpec {
                    id: "tok".into(),
                    label: "Token".into(),
                    description: None,
                    required: true,
                    placeholder: None,
                    delivery: SecretDeliveryMode::SecretRef,
                }],
            },
        );
        let decline_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/secrets/{decline_id}/decline"))
                    .header(header::AUTHORIZATION, format!("Bearer {}", token.as_str()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(decline_resp.status(), StatusCode::OK);
        assert_eq!(read_json(decline_resp).await["declined"], json!(true));
        assert!(decline_rx.try_recv().is_ok());
    }

    #[tokio::test]
    async fn oauth_public_admin_and_dual_auth_mcp_routes_work_end_to_end() {
        let host_token = ServerToken::new(TEST_HOST_TOKEN);
        let vault = Arc::new(SecretVault::new());
        let oauth =
            Arc::new(McpOAuthStore::new_in_memory().with_issuer_origin("https://dimo.test"));
        let app = test_runtime(&host_token, vault, Arc::clone(&oauth))
            .await
            .router();

        // 1. Public discovery endpoints require no bearer token.
        let prm = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/.well-known/oauth-protected-resource")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(prm.status(), StatusCode::OK);
        let prm_json = read_json(prm).await;
        assert_eq!(
            prm_json["authorization_servers"],
            json!(["https://dimo.test"])
        );

        let asm = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/.well-known/oauth-authorization-server")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(asm.status(), StatusCode::OK);
        let asm_json = read_json(asm).await;
        assert_eq!(asm_json["issuer"], "https://dimo.test");

        // 2. Admin grants endpoint is behind require_token at /api/v1/mcp-oauth/grants.
        let unauth_admin = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/mcp-oauth/grants")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth_admin.status(), StatusCode::UNAUTHORIZED);

        let auth_admin = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/mcp-oauth/grants")
                    .header(
                        header::AUTHORIZATION,
                        format!("Bearer {}", host_token.as_str()),
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(auth_admin.status(), StatusCode::OK);

        // 3. Unauthenticated /mcp and /api/v1/mcp return 401 with RFC 9728 WWW-Authenticate.
        for path in ["/mcp", "/api/v1/mcp"] {
            let unauth_mcp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(path)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(unauth_mcp.status(), StatusCode::UNAUTHORIZED, "path={path}");
            let www_auth = unauth_mcp
                .headers()
                .get(header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default();
            assert!(
                www_auth.contains("https://dimo.test/.well-known/oauth-protected-resource"),
                "unexpected WWW-Authenticate on {path}: {www_auth}"
            );
        }

        // 4. Existing paired/host bearer token continues to work on both /mcp and /api/v1/mcp.
        let tools_list_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {}
        });
        for path in ["/mcp", "/api/v1/mcp"] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(path)
                        .header(
                            header::AUTHORIZATION,
                            format!("Bearer {}", host_token.as_str()),
                        )
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(tools_list_req.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "path={path}");
            let body = read_json(resp).await;
            let tools = body["result"]["tools"].as_array().unwrap();
            assert!(
                tools.iter().any(|t| t["name"] == "thread_launch"),
                "host token should list thread_launch on {path}"
            );
        }

        // 5. OAuth `mcp:read` token filters tools/list and blocks write/external-disallowed tools.
        let read_token = issue_oauth_token(&oauth, McpOAuthScope::Read);
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::AUTHORIZATION, format!("Bearer {read_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(tools_list_req.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_body = read_json(list_resp).await;
        let names: Vec<&str> = list_body["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"project_list"));
        assert!(names.contains(&"pending_request"));
        assert!(!names.contains(&"thread_launch"));
        assert!(!names.contains(&"delegate_task"));
        assert!(!names.contains(&"request_secret"));

        // Calling a write tool with `mcp:read` returns isError=true with insufficient_scope.
        let call_write = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::AUTHORIZATION, format!("Bearer {read_token}"))
                    .header("X-Dimo-Mode-Limit", "full")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "tools/call",
                            "params": { "name": "thread_launch", "arguments": {} }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(call_write.status(), StatusCode::OK);
        let call_write_body = read_json(call_write).await;
        assert_eq!(call_write_body["result"]["isError"], json!(true));
        let text = call_write_body["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("insufficient_scope"));

        // Even with `mcp:full`, external disallowed tools (`request_secret`, `delegate_task`) are blocked.
        let full_token = issue_oauth_token(&oauth, McpOAuthScope::Full);
        let call_disallowed = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::AUTHORIZATION, format!("Bearer {full_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "tools/call",
                            "params": { "name": "request_secret", "arguments": {} }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(call_disallowed.status(), StatusCode::OK);
        let call_disallowed_body = read_json(call_disallowed).await;
        assert_eq!(call_disallowed_body["result"]["isError"], json!(true));
        let text = call_disallowed_body["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains("external_tool_disallowed"));
    }
}
