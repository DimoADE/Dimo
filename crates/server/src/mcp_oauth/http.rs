//! HTTP routers, Axum handlers, RFC 9728 `WWW-Authenticate` helper, and HTML consent page
//! for Dimo's external MCP OAuth 2.1 server.

use std::sync::Arc;

use axum::{
    Form, Json, Router,
    body::Bytes,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{
    AuthorizeRequestParams, DynamicClientRegistrationRequest, McpOAuthError, McpOAuthStore,
    PendingAuthorizationSummary, RevokeTokenRequest, TokenEndpointRequest, bad_req, no_store,
    normalize_origin, opt_trimmed, parse_optional_scope,
};

/// Public router exposing MCP OAuth 2.1 discovery, DCR, authorization, token, and revocation.
pub fn mcp_oauth_public_router(store: Arc<McpOAuthStore>) -> Router {
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(well_known_protected_resource),
        )
        .route(
            "/.well-known/oauth-protected-resource/{*suffix}",
            get(well_known_protected_resource_with_suffix),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(well_known_authorization_server),
        )
        .route("/oauth/register", post(register_client_handler))
        .route(
            "/oauth/authorize",
            get(authorize_get_handler).post(authorize_post_handler),
        )
        .route("/oauth/token", post(token_handler))
        .route("/oauth/revoke", post(revoke_handler))
        .with_state(store)
}

/// Host-authenticated admin router for managing MCP OAuth grants and pending consents.
pub fn mcp_oauth_admin_router(store: Arc<McpOAuthStore>) -> Router {
    Router::new()
        .route("/grants", get(admin_list_grants))
        .route("/grants/{grant_id}", delete(admin_revoke_grant))
        .route("/pending", get(admin_list_pending))
        .route("/pending/{request_id}/approve", post(admin_approve_pending))
        .route("/pending/{request_id}/deny", post(admin_deny_pending))
        .with_state(store)
}

/// Returns `401 Unauthorized` with RFC 9728 `WWW-Authenticate` discovery metadata header.
pub fn unauthorized_mcp_response(issuer_origin: &str) -> Response {
    let origin = normalize_origin(issuer_origin);
    let challenge =
        format!(r#"Bearer resource_metadata="{origin}/.well-known/oauth-protected-resource""#);
    let body = json!({
        "error": "unauthorized",
        "error_description": "Missing or invalid MCP OAuth bearer token",
    });
    let mut resp = no_store((StatusCode::UNAUTHORIZED, Json(body)).into_response());
    if let Ok(val) = HeaderValue::from_str(&challenge) {
        resp.headers_mut().insert(header::WWW_AUTHENTICATE, val);
    }
    resp
}

pub fn resolve_request_origin(headers: &HeaderMap, fallback_origin: Option<&str>) -> String {
    if let Some(explicit) = opt_trimmed(fallback_origin) {
        return normalize_origin(explicit);
    }
    let host = first_header_csv(headers, "x-forwarded-host")
        .or_else(|| first_header_csv(headers, header::HOST.as_str()))
        .unwrap_or("127.0.0.1");
    let bare = host
        .strip_prefix('[')
        .and_then(|r| r.split(']').next())
        .unwrap_or_else(|| host.split(':').next().unwrap_or(host));
    let is_local = bare.eq_ignore_ascii_case("localhost") || bare == "127.0.0.1" || bare == "::1";
    let proto = first_header_csv(headers, "x-forwarded-proto")
        .filter(|p| *p == "http" || *p == "https")
        .unwrap_or(if is_local { "http" } else { "https" });
    normalize_origin(&format!("{proto}://{host}"))
}

async fn well_known_protected_resource(
    State(s): State<Arc<McpOAuthStore>>,
    h: HeaderMap,
) -> Response {
    let origin = resolve_request_origin(&h, s.issuer_origin());
    Json(s.protected_resource_metadata(&origin)).into_response()
}

async fn well_known_protected_resource_with_suffix(
    State(s): State<Arc<McpOAuthStore>>,
    AxumPath(suffix): AxumPath<String>,
    h: HeaderMap,
) -> Response {
    let origin = resolve_request_origin(&h, s.issuer_origin());
    let resource_path = match suffix.trim().trim_matches('/') {
        "mcp" => Some("/mcp"),
        "api/v1/mcp" => Some("/api/v1/mcp"),
        _ => None,
    };
    Json(s.protected_resource_metadata_for_path(&origin, resource_path)).into_response()
}

async fn well_known_authorization_server(
    State(s): State<Arc<McpOAuthStore>>,
    h: HeaderMap,
) -> Response {
    let origin = resolve_request_origin(&h, s.issuer_origin());
    Json(s.authorization_server_metadata(&origin)).into_response()
}

async fn register_client_handler(
    State(s): State<Arc<McpOAuthStore>>,
    Json(req): Json<DynamicClientRegistrationRequest>,
) -> Response {
    match s.register_client(req) {
        Ok(reg) => (StatusCode::CREATED, Json(reg)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn authorize_get_handler(
    State(s): State<Arc<McpOAuthStore>>,
    Query(params): Query<AuthorizeRequestParams>,
) -> Response {
    match s.create_authorization_request(params) {
        Ok(pending) => html_response(StatusCode::OK, render_consent_page(&pending)),
        Err(err) => html_response(err.status, render_error_page(err.error, &err.description)),
    }
}

#[derive(Debug, Deserialize)]
struct AuthorizeDecisionForm {
    request_id: String,
    decision: String,
    #[serde(default)]
    granted_scope: Option<String>,
}

async fn authorize_post_handler(
    State(s): State<Arc<McpOAuthStore>>,
    Form(form): Form<AuthorizeDecisionForm>,
) -> Response {
    let result = match form.decision.trim() {
        "deny" => s.deny_authorization(&form.request_id),
        "approve" => parse_optional_scope(form.granted_scope.as_deref())
            .and_then(|scope| s.approve_authorization(&form.request_id, scope))
            .map(|approved| approved.redirect_url),
        other => Err(bad_req(
            "invalid_request",
            format!("invalid decision '{other}'"),
        )),
    };
    match result {
        Ok(url) => Redirect::to(&url).into_response(),
        Err(e) => html_response(e.status, render_error_page(e.error, &e.description)),
    }
}

async fn token_handler(State(s): State<Arc<McpOAuthStore>>, h: HeaderMap, body: Bytes) -> Response {
    let req = match parse_form_or_json::<TokenEndpointRequest>(&h, &body) {
        Ok(r) if !r.grant_type.trim().is_empty() => r,
        Ok(_) => return bad_req("invalid_request", "grant_type is required").into_response(),
        Err(e) => return e.into_response(),
    };
    match s.exchange_token(req) {
        Ok(tok) => {
            let mut resp = no_store((StatusCode::OK, Json(tok)).into_response());
            resp.headers_mut()
                .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
            resp
        }
        Err(e) => e.into_response(),
    }
}

async fn revoke_handler(
    State(s): State<Arc<McpOAuthStore>>,
    h: HeaderMap,
    body: Bytes,
) -> Response {
    let req = match parse_form_or_json::<RevokeTokenRequest>(&h, &body) {
        Ok(r) if !r.token.trim().is_empty() => r,
        Ok(_) => return bad_req("invalid_request", "token is required").into_response(),
        Err(e) => return e.into_response(),
    };
    let _ = s.revoke_token(&req.token, req.client_id.as_deref());
    no_store(StatusCode::OK.into_response())
}

async fn admin_list_grants(State(s): State<Arc<McpOAuthStore>>) -> Json<Value> {
    Json(json!({ "grants": s.list_grants() }))
}

async fn admin_revoke_grant(
    State(s): State<Arc<McpOAuthStore>>,
    AxumPath(id): AxumPath<Uuid>,
) -> Response {
    if s.revoke_grant(id) {
        (
            StatusCode::OK,
            Json(json!({ "revoked": true, "grant_id": id })),
        )
            .into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(json!({ "revoked": false, "error": "grant_not_found" })),
        )
            .into_response()
    }
}

async fn admin_list_pending(State(s): State<Arc<McpOAuthStore>>) -> Json<Value> {
    Json(json!({ "pending": s.list_pending_authorizations() }))
}

async fn admin_approve_pending(
    State(s): State<Arc<McpOAuthStore>>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<Value>>,
) -> Response {
    let raw = body
        .as_ref()
        .and_then(|Json(v)| v.get("granted_scope").and_then(Value::as_str));
    match parse_optional_scope(raw).and_then(|sc| s.approve_authorization(&id, sc)) {
        Ok(approved) => (StatusCode::OK, Json(approved)).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn admin_deny_pending(
    State(s): State<Arc<McpOAuthStore>>,
    AxumPath(id): AxumPath<String>,
) -> Response {
    match s.deny_authorization(&id) {
        Ok(url) => (StatusCode::OK, Json(json!({ "redirect_url": url }))).into_response(),
        Err(e) => e.into_response(),
    }
}

fn first_header_csv<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_form_or_json<T: DeserializeOwned>(
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<T, McpOAuthError> {
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.to_ascii_lowercase().contains("application/json"));
    if is_json {
        return serde_json::from_slice(body)
            .map_err(|e| bad_req("invalid_request", format!("malformed JSON: {e}")));
    }
    let map: Map<String, Value> = url::form_urlencoded::parse(body.as_ref())
        .map(|(k, v)| (k.into_owned(), Value::String(v.into_owned())))
        .collect();
    serde_json::from_value(Value::Object(map))
        .map_err(|e| bad_req("invalid_request", format!("malformed form: {e}")))
}

fn html_response(status: StatusCode, body: String) -> Response {
    let mut resp = no_store((status, Html(body)).into_response());
    let h = resp.headers_mut();
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'",
        ),
    );
    resp
}

fn html_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn render_consent_page(pending: &PendingAuthorizationSummary) -> String {
    let opts: String = pending
        .requested_scope
        .narrowable_scopes()
        .into_iter()
        .map(|s| {
            let checked = if s == pending.requested_scope { " checked" } else { "" };
            let badge = if s == pending.requested_scope { " (requested)" } else { " (narrowed)" };
            format!(
                r#"<label class="s"><input type="radio" name="granted_scope" value="{}"{checked}><span><b>{}</b>{badge}<small>{}</small></span></label>"#,
                s.as_str(),
                s.as_str(),
                html_escape(s.description())
            )
        })
        .collect();
    format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Authorize MCP Client - Dimo</title><style>body{{font-family:system-ui,sans-serif;background:#0f1115;color:#eceef2;margin:0;padding:24px;display:flex;justify-content:center}}.c{{max-width:480px;width:100%;background:#171a21;border:1px solid #2a2f3a;border-radius:12px;padding:24px}}h1{{font-size:18px;margin:0 0 8px}}.m{{font-size:13px;color:#9aa4b2;margin:0 0 18px;word-break:break-all}}.s{{display:flex;gap:10px;padding:10px 12px;border:1px solid #2a2f3a;border-radius:8px;margin-bottom:10px;cursor:pointer}}.s small{{display:block;font-size:12px;color:#9aa4b2;margin-top:2px}}.a{{display:flex;gap:10px;margin-top:18px}}button{{flex:1;padding:10px 14px;border-radius:8px;border:1px solid transparent;font-size:14px;font-weight:600;cursor:pointer}}.ok{{background:#2f81f7;color:#fff}}.no{{background:transparent;color:#eceef2;border-color:#3a4150}}</style></head><body><main class="c"><h1>Authorize {}</h1><p class="m">Client: <code>{}</code><br>Redirect: <code>{}</code></p><form method="post" action="/oauth/authorize"><input type="hidden" name="request_id" value="{}">{opts}<div class="a"><button class="no" type="submit" name="decision" value="deny">Deny</button><button class="ok" type="submit" name="decision" value="approve">Approve</button></div></form></main></body></html>"#,
        html_escape(&pending.client_name),
        html_escape(&pending.client_id),
        html_escape(&pending.redirect_uri),
        html_escape(&pending.request_id),
    )
}

fn render_error_page(error: &str, description: &str) -> String {
    format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>Authorization Error - Dimo</title></head><body style="font-family:sans-serif;background:#0f1115;color:#eceef2;padding:32px"><h1>Authorization Error</h1><p><b>{}</b>: {}</p></body></html>"#,
        html_escape(error),
        html_escape(description),
    )
}
