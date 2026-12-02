//! Unit and Axum `tower::ServiceExt::oneshot` integration tests for MCP OAuth 2.1.

use std::{collections::HashMap, fs, sync::Arc};

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use delegation::mode_limit::OrchestrationModeLimit;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;
use url::Url;

use super::*;

async fn read_json(resp: Response) -> (StatusCode, Value) {
    let st = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (st, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn get_json(app: &Router, uri: &str, headers: &[(&str, &str)]) -> (StatusCode, Value) {
    let mut b = Request::builder().uri(uri);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    read_json(
        app.clone()
            .oneshot(b.body(Body::empty()).unwrap())
            .await
            .unwrap(),
    )
    .await
}

async fn post_raw(app: &Router, uri: &str, ct: &str, body: String) -> Response {
    let req = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, ct)
        .body(Body::from(body))
        .unwrap();
    app.clone().oneshot(req).await.unwrap()
}

async fn post_json(app: &Router, uri: &str, payload: Value) -> (StatusCode, Value) {
    read_json(post_raw(app, uri, "application/json", payload.to_string()).await).await
}

async fn post_form_json(app: &Router, uri: &str, form: String) -> (StatusCode, Value) {
    read_json(post_raw(app, uri, "application/x-www-form-urlencoded", form).await).await
}

fn pkce(seed: &str) -> (String, String) {
    let v = format!("verifier_{seed}_0123456789abcdefghijklmnopqrstuvwxyz");
    (v.clone(), compute_pkce_s256_challenge(&v))
}

fn issue_grant(
    store: &McpOAuthStore,
    name: &str,
    uri: &str,
    scope: &str,
    narrow: Option<McpOAuthScope>,
) -> (String, TokenEndpointResponse) {
    let c = store
        .register_client(DynamicClientRegistrationRequest {
            client_name: Some(name.into()),
            redirect_uris: vec![uri.into()],
            ..Default::default()
        })
        .unwrap();
    let (v, ch) = pkce(name);
    let p = store
        .create_authorization_request(AuthorizeRequestParams {
            response_type: "code".into(),
            client_id: c.client_id.clone(),
            redirect_uri: uri.into(),
            code_challenge: ch,
            code_challenge_method: "S256".into(),
            scope: Some(scope.into()),
            ..Default::default()
        })
        .unwrap();
    let a = store.approve_authorization(&p.request_id, narrow).unwrap();
    let t = store
        .exchange_token(TokenEndpointRequest {
            grant_type: "authorization_code".into(),
            code: Some(a.code),
            redirect_uri: Some(uri.into()),
            client_id: Some(c.client_id.clone()),
            code_verifier: Some(v),
            ..Default::default()
        })
        .unwrap();
    (c.client_id, t)
}

#[tokio::test]
async fn discovery_metadata_matches_rfc9728_and_rfc8414() {
    let app = mcp_oauth_public_router(Arc::new(McpOAuthStore::new_in_memory()));
    let (st1, prm) = get_json(
        &app,
        "/.well-known/oauth-protected-resource",
        &[("host", "127.0.0.1:17891")],
    )
    .await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(prm["resource"], "http://127.0.0.1:17891/mcp");
    let (st1b, prm_v1) = get_json(
        &app,
        "/.well-known/oauth-protected-resource/api/v1/mcp",
        &[("host", "127.0.0.1:17891")],
    )
    .await;
    assert_eq!(st1b, StatusCode::OK);
    assert_eq!(prm_v1["resource"], "http://127.0.0.1:17891/api/v1/mcp");
    assert_eq!(
        prm["authorization_servers"],
        json!(["http://127.0.0.1:17891"])
    );
    assert_eq!(
        prm["scopes_supported"],
        json!(["mcp:read", "mcp:operate", "mcp:full"])
    );
    assert_eq!(prm["bearer_methods_supported"], json!(["header"]));

    let hdrs = [("x-forwarded-proto", "https"), ("host", "dimo.example.com")];
    let (st2, meta) = get_json(&app, "/.well-known/oauth-authorization-server", &hdrs).await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(meta["issuer"], "https://dimo.example.com");
    assert_eq!(
        meta["authorization_endpoint"],
        "https://dimo.example.com/oauth/authorize"
    );
    assert_eq!(
        meta["token_endpoint"],
        "https://dimo.example.com/oauth/token"
    );
    assert_eq!(
        meta["registration_endpoint"],
        "https://dimo.example.com/oauth/register"
    );
    assert_eq!(
        meta["revocation_endpoint"],
        "https://dimo.example.com/oauth/revoke"
    );
    assert_eq!(meta["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(
        meta["token_endpoint_auth_methods_supported"],
        json!(["none"])
    );
    assert_eq!(
        meta["grant_types_supported"],
        json!(["authorization_code", "refresh_token"])
    );
}

#[tokio::test]
async fn dynamic_client_registration_enforces_redirect_uri_policy() {
    let app = mcp_oauth_public_router(Arc::new(McpOAuthStore::new_in_memory()));
    let ok = json!({
        "client_name": "Claude Desktop",
        "redirect_uris": [
            "http://localhost:43210/cb",
            "http://127.0.0.1:43211/cb",
            "http://[::1]:43212/cb",
            "https://client.example.com/cb"
        ]
    });
    let (st, reg) = post_json(&app, "/oauth/register", ok).await;
    assert_eq!(st, StatusCode::CREATED);
    assert!(
        reg["client_id"]
            .as_str()
            .unwrap()
            .starts_with("dimo_client_")
    );
    assert_eq!(reg["token_endpoint_auth_method"], "none");

    let bad_req = json!({ "redirect_uris": ["http://example.com/cb"] });
    let (bad_st, bad) = post_json(&app, "/oauth/register", bad_req).await;
    assert_eq!(bad_st, StatusCode::BAD_REQUEST);
    assert_eq!(bad["error"], "invalid_redirect_uri");
}

#[tokio::test]
async fn full_pkce_s256_flow_rejects_wrong_verifier_and_code_replay() {
    let store = Arc::new(McpOAuthStore::new_in_memory());
    let app = mcp_oauth_public_router(Arc::clone(&store));
    let reg_body = json!({
        "client_name": "Outside Bot",
        "redirect_uris": ["http://127.0.0.1:54321/cb"]
    });
    let (_, reg) = post_json(&app, "/oauth/register", reg_body).await;
    let cid = reg["client_id"].as_str().unwrap();

    let (verifier, ch) = pkce("pkce_flow");
    let auth_uri = format!(
        "/oauth/authorize?response_type=code&client_id={cid}&redirect_uri=http%3A%2F%2F127.0.0.1%3A54321%2Fcb&code_challenge={ch}&code_challenge_method=S256&scope=mcp%3Aoperate&state=xyz"
    );
    let get_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&auth_uri)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);
    let html_bytes = axum::body::to_bytes(get_resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let html = String::from_utf8(html_bytes.to_vec()).unwrap();
    assert!(
        html.contains("Outside Bot") && html.contains("mcp:operate") && !html.contains("mcp:full")
    );

    let marker = r#"name="request_id" value=""#;
    let start = html.find(marker).unwrap() + marker.len();
    let req_id = &html[start..start + html[start..].find('"').unwrap()];

    let approve_form = format!("request_id={req_id}&decision=approve&granted_scope=mcp%3Aoperate");
    let post_resp = post_raw(
        &app,
        "/oauth/authorize",
        "application/x-www-form-urlencoded",
        approve_form,
    )
    .await;
    assert_eq!(post_resp.status(), StatusCode::SEE_OTHER);
    let loc_hdr = post_resp
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    let qp: HashMap<String, String> = Url::parse(loc_hdr)
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect();
    assert_eq!(qp.get("state").map(String::as_str), Some("xyz"));
    let code = qp.get("code").unwrap();

    let bad_v = "wrong_verifier_0123456789abcdefghijklmnopqrstuvwxyz01234";
    let bad_form = format!(
        "grant_type=authorization_code&code={code}&redirect_uri=http%3A%2F%2F127.0.0.1%3A54321%2Fcb&client_id={cid}&code_verifier={bad_v}"
    );
    let (st_bad, body_bad) = post_form_json(&app, "/oauth/token", bad_form).await;
    assert_eq!(
        (st_bad, body_bad["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("invalid_grant"))
    );

    let ok_form = format!(
        "grant_type=authorization_code&code={code}&redirect_uri=http%3A%2F%2F127.0.0.1%3A54321%2Fcb&client_id={cid}&code_verifier={verifier}"
    );
    let (st_ok, tok) = post_form_json(&app, "/oauth/token", ok_form.clone()).await;
    assert_eq!(
        (st_ok, tok["scope"].as_str()),
        (StatusCode::OK, Some("mcp:operate"))
    );
    let access = tok["access_token"].as_str().unwrap();
    let verified = store.verify_access_token(access).unwrap();
    assert_eq!(verified.scope, McpOAuthScope::Operate);
    assert_eq!(
        verified.mode_limit,
        OrchestrationModeLimit::approval_required()
    );

    // Code replay must fail AND revoke the minted grant.
    let (st_rep, _) = post_form_json(&app, "/oauth/token", ok_form).await;
    assert_eq!(st_rep, StatusCode::BAD_REQUEST);
    assert!(store.verify_access_token(access).is_none());
}

#[test]
fn scope_fidelity_and_external_tool_boundary_are_enforced() {
    let store = McpOAuthStore::new_in_memory();
    let c = store
        .register_client(DynamicClientRegistrationRequest {
            redirect_uris: vec!["http://127.0.0.1:9999/cb".into()],
            ..Default::default()
        })
        .unwrap();
    let (_, ch) = pkce("escalation");
    let p = store
        .create_authorization_request(AuthorizeRequestParams {
            response_type: "code".into(),
            client_id: c.client_id,
            redirect_uri: "http://127.0.0.1:9999/cb".into(),
            code_challenge: ch,
            code_challenge_method: "S256".into(),
            scope: Some("mcp:read".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(
        store
            .approve_authorization(&p.request_id, Some(McpOAuthScope::Operate))
            .is_err()
    );

    let (_, tok) = issue_grant(
        &store,
        "reader",
        "http://127.0.0.1:9998/cb",
        "mcp:read",
        None,
    );
    let verified = store.verify_access_token(&tok.access_token).unwrap();
    assert_eq!(verified.scope, McpOAuthScope::Read);
    assert_eq!(
        verified.mode_limit,
        OrchestrationModeLimit::approval_required()
    );
    for t in READ_ONLY_TOOLS {
        assert!(verified.allows_tool(t, &json!({})));
    }
    assert!(verified.allows_tool("pending_request", &json!({ "action": "read" })));
    assert!(!verified.allows_tool("pending_request", &json!({ "action": "approve" })));
    assert!(!verified.allows_tool("thread_launch", &json!({})));
    assert!(!verified.allows_tool("thread_send", &json!({})));

    for forbidden in EXTERNAL_DISALLOWED_TOOLS {
        let err = McpOAuthScope::Full
            .check_tool_access(forbidden, &json!({}))
            .unwrap_err();
        assert_eq!(err.error_code(), "external_tool_disallowed");
        let msg = err.to_string();
        assert!(
            msg.contains("thread_launch")
                && msg.contains("thread_wait")
                && msg.contains("thread_read")
        );
    }
    assert_eq!(
        McpOAuthScope::Full.mode_limit(),
        OrchestrationModeLimit::full()
    );
    assert!(McpOAuthScope::Full.allows_tool("thread_launch", &json!({})));
}

#[tokio::test]
async fn refresh_token_rotation_preserves_scope_detects_reuse_and_revokes() {
    let store = Arc::new(McpOAuthStore::new_in_memory());
    let app = mcp_oauth_public_router(Arc::clone(&store));
    let (cid, init) = issue_grant(
        &store,
        "bot",
        "https://bot.example.com/cb",
        "mcp:full",
        Some(McpOAuthScope::Operate),
    );
    assert_eq!(init.scope, "mcp:operate");

    // Widening scope on refresh must be rejected.
    let widen = store.exchange_token(TokenEndpointRequest {
        grant_type: "refresh_token".into(),
        client_id: Some(cid.clone()),
        refresh_token: Some(init.refresh_token.clone()),
        scope: Some("mcp:full".into()),
        ..Default::default()
    });
    assert!(widen.is_err());

    let form = format!(
        "grant_type=refresh_token&refresh_token={}&client_id={cid}",
        init.refresh_token
    );
    let (st, rot) = post_form_json(&app, "/oauth/token", form).await;
    assert_eq!(
        (st, rot["scope"].as_str()),
        (StatusCode::OK, Some("mcp:operate"))
    );
    let new_at = rot["access_token"].as_str().unwrap();
    let new_rt = rot["refresh_token"].as_str().unwrap();
    assert!(store.verify_access_token(&init.access_token).is_none());
    assert_eq!(
        store.verify_access_token(new_at).unwrap().scope,
        McpOAuthScope::Operate
    );

    // Revoking the rotated refresh token revokes the grant immediately.
    let rev = post_raw(
        &app,
        "/oauth/revoke",
        "application/x-www-form-urlencoded",
        format!("token={new_rt}"),
    )
    .await;
    assert_eq!(rev.status(), StatusCode::OK);
    assert!(store.verify_access_token(new_at).is_none());
    let after_rev = store.exchange_token(TokenEndpointRequest {
        grant_type: "refresh_token".into(),
        client_id: Some(cid),
        refresh_token: Some(new_rt.into()),
        ..Default::default()
    });
    assert!(after_rev.is_err());

    // Reusing an already-rotated refresh token revokes the active grant.
    let (cid2, g2) = issue_grant(
        &store,
        "bot2",
        "https://bot.example.com/cb2",
        "mcp:read",
        None,
    );
    let rot2 = store
        .exchange_token(TokenEndpointRequest {
            grant_type: "refresh_token".into(),
            client_id: Some(cid2.clone()),
            refresh_token: Some(g2.refresh_token.clone()),
            ..Default::default()
        })
        .unwrap();
    assert!(store.verify_access_token(&rot2.access_token).is_some());
    let replay = store.exchange_token(TokenEndpointRequest {
        grant_type: "refresh_token".into(),
        client_id: Some(cid2),
        refresh_token: Some(g2.refresh_token),
        ..Default::default()
    });
    assert!(replay.is_err());
    assert!(store.verify_access_token(&rot2.access_token).is_none());
}

#[tokio::test]
async fn persistence_roundtrip_and_admin_router_work_without_plaintext_tokens() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("mcp_oauth.json");
    let (at, rt, grant_id) = {
        let store = McpOAuthStore::with_persistence_path(&path).unwrap();
        let (_, tok) = issue_grant(
            &store,
            "persisted",
            "http://localhost:8088/cb",
            "mcp:read",
            None,
        );
        let gid = store
            .verify_access_token(&tok.access_token)
            .unwrap()
            .grant_id;
        (tok.access_token, tok.refresh_token, gid)
    };
    let raw = fs::read_to_string(&path).unwrap();
    assert!(!raw.contains(&at) && !raw.contains(&rt));

    let reloaded = Arc::new(McpOAuthStore::with_persistence_path(&path).unwrap());
    let verified = reloaded.verify_access_token(&at).expect("survives restart");
    assert_eq!(
        (verified.grant_id, verified.scope),
        (grant_id, McpOAuthScope::Read)
    );

    let admin = mcp_oauth_admin_router(Arc::clone(&reloaded));
    let (st_l, list) = get_json(&admin, "/grants", &[]).await;
    assert_eq!(
        (st_l, list["grants"].as_array().unwrap().len()),
        (StatusCode::OK, 1)
    );

    let del_req = Request::builder()
        .method("DELETE")
        .uri(format!("/grants/{grant_id}"))
        .body(Body::empty())
        .unwrap();
    let (st_d, _) = read_json(admin.oneshot(del_req).await.unwrap()).await;
    assert_eq!(st_d, StatusCode::OK);
    assert!(reloaded.verify_access_token(&at).is_none());
}

#[test]
fn unauthorized_mcp_response_sets_rfc9728_www_authenticate_header() {
    let resp = unauthorized_mcp_response("https://dimo.example.com/");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let hdr = resp
        .headers()
        .get(header::WWW_AUTHENTICATE)
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        hdr,
        r#"Bearer resource_metadata="https://dimo.example.com/.well-known/oauth-protected-resource""#
    );
}
