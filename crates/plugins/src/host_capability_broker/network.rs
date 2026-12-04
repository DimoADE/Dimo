use std::time::Duration;

use serde_json::{Value, json};

use super::{HostCapabilityBroker, broker_error, capability_matches};

pub(super) const NETWORK_RESPONSE_MAX_BYTES: usize = 32 * 1024 * 1024;
pub(super) const NETWORK_BODY_BASE64_ALWAYS_BELOW: usize = 4 * 1024 * 1024;
const MAX_NETWORK_FETCH_REDIRECTS: usize = 10;

impl HostCapabilityBroker {
    pub(super) async fn call_network_fetch(
        &self,
        plugin_id: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        let url = input
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| broker_error("network_invalid_url", "url is required"))?;
        let parsed_url = crate::grants::validate_network_url(url, false)?;

        let grants = self.effective_grants_for_plugin(plugin_id).await;
        let net_grants: Vec<&crate::HostCapabilityGrant> = grants
            .iter()
            .filter(|grant| capability_matches(&grant.capability, "network.fetch", "network"))
            .collect();
        let mut patterns = Vec::new();
        let mut max_bytes = NETWORK_RESPONSE_MAX_BYTES;
        for grant in &net_grants {
            crate::grants::collect_network_grant_patterns(&grant.scope, &mut patterns);
            let limit = grant.effective_limits().max_request_bytes;
            if limit > 0 && grant.effective_limits() != crate::GrantLimits::default() {
                max_bytes = max_bytes.min(limit);
            }
        }
        if !patterns.is_empty() {
            if !patterns
                .iter()
                .any(|pattern| crate::grants::url_matches_grant_pattern(&parsed_url, pattern))
            {
                return Err(broker_error(
                    "network_url_denied",
                    format!(
                        "URL `{}` is not permitted by plugin `{plugin_id}` `net.fetch` allowlist",
                        parsed_url
                    ),
                ));
            }
            let allowlisted_client = reqwest::Client::builder()
                .redirect(build_network_fetch_redirect_policy(
                    plugin_id.to_owned(),
                    patterns,
                ))
                .build()
                .map_err(|error| broker_error("network_request_failed", error))?;
            return execute_network_fetch_limited(&allowlisted_client, input, max_bytes).await;
        }

        execute_network_fetch_limited(&self.http_client, input, max_bytes).await
    }

    pub(super) async fn call_network_websocket(
        &self,
        plugin_id: &str,
        input: Value,
    ) -> Result<Value, crate::WorkerHostError> {
        let url = input
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| broker_error("network_invalid_url", "url is required"))?;
        let parsed_url = crate::grants::validate_network_url(url, true)?;

        let grants = self.effective_grants_for_plugin(plugin_id).await;
        let ws_grants: Vec<&crate::HostCapabilityGrant> = grants
            .iter()
            .filter(|grant| capability_matches(&grant.capability, "network.websocket", "network"))
            .collect();
        if ws_grants.is_empty() {
            return Err(broker_error(
                "network_url_denied",
                format!("Plugin `{plugin_id}` is not granted `net.websocket` capability"),
            ));
        }
        let mut patterns = Vec::new();
        for grant in &ws_grants {
            crate::grants::collect_network_grant_patterns(&grant.scope, &mut patterns);
        }
        if !patterns.is_empty()
            && !patterns
                .iter()
                .any(|pattern| crate::grants::url_matches_grant_pattern(&parsed_url, pattern))
        {
            return Err(broker_error(
                "network_url_denied",
                format!(
                    "WebSocket URL `{}` is not permitted by plugin `{plugin_id}` `net.websocket` allowlist",
                    parsed_url
                ),
            ));
        }

        Ok(json!({
            "allowed": true,
            "url": parsed_url.as_str(),
            "scheme": parsed_url.scheme(),
            "host": parsed_url.host_str(),
        }))
    }
}

pub(super) fn include_network_body_base64(
    explicit: bool,
    valid_utf8: bool,
    byte_len: usize,
) -> bool {
    if explicit {
        return true;
    }
    if !valid_utf8 {
        return true;
    }
    byte_len < NETWORK_BODY_BASE64_ALWAYS_BELOW
}

#[derive(Debug)]
struct RedirectPolicyError {
    code: &'static str,
    message: String,
}

impl std::fmt::Display for RedirectPolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RedirectPolicyError {}

pub(super) fn build_network_fetch_redirect_policy(
    plugin_id: String,
    patterns: Vec<String>,
) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_NETWORK_FETCH_REDIRECTS {
            return attempt.error(RedirectPolicyError {
                code: "network_too_many_redirects",
                message: format!(
                    "network fetch exceeded maximum of {MAX_NETWORK_FETCH_REDIRECTS} redirects"
                ),
            });
        }
        let parsed = match crate::grants::validate_network_url(attempt.url().as_str(), false) {
            Ok(parsed) => parsed,
            Err(err) => {
                let code = match err.code() {
                    "network_url_blocked" => "network_url_blocked",
                    "network_invalid_url" => "network_invalid_url",
                    _ => "network_url_denied",
                };
                return attempt.error(RedirectPolicyError {
                    code,
                    message: err.message().to_owned(),
                });
            }
        };
        if !patterns.is_empty()
            && !patterns
                .iter()
                .any(|pattern| crate::grants::url_matches_grant_pattern(&parsed, pattern))
        {
            return attempt.error(RedirectPolicyError {
                code: "network_url_denied",
                message: format!(
                    "redirect target URL `{parsed}` is not permitted by plugin `{plugin_id}` `net.fetch` allowlist"
                ),
            });
        }
        attempt.follow()
    })
}

fn extract_redirect_policy_error(error: &reqwest::Error) -> Option<(&'static str, String)> {
    let mut source = std::error::Error::source(error);
    while let Some(err) = source {
        if let Some(policy_err) = err.downcast_ref::<RedirectPolicyError>() {
            return Some((policy_err.code, policy_err.message.clone()));
        }
        source = err.source();
    }
    None
}

pub(super) async fn execute_network_fetch_limited(
    client: &reqwest::Client,
    input: Value,
    max_bytes: usize,
) -> Result<Value, crate::WorkerHostError> {
    use base64::Engine as _;
    let url = input
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| broker_error("network_invalid_url", "url is required"))?;
    let parsed_url = crate::grants::validate_network_url(url, false)?;
    let method_str = input
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
        .trim()
        .to_ascii_uppercase();
    let method = reqwest::Method::from_bytes(method_str.as_bytes())
        .map_err(|error| broker_error("network_invalid_method", error))?;
    let timeout_ms = input
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(30_000)
        .clamp(100, 120_000);
    let mut request = client
        .request(method, parsed_url)
        .timeout(Duration::from_millis(timeout_ms));
    if let Some(headers) = input.get("headers").and_then(Value::as_object) {
        for (name, value) in headers {
            if let Some(value_str) = value.as_str() {
                request = request.header(name.as_str(), value_str);
            }
        }
    }
    if let Some(body) = input.get("body") {
        match body {
            Value::Null => {}
            Value::String(text) => {
                request = request.body(text.clone());
            }
            other => {
                request = request
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(other.to_string());
            }
        }
    }
    let mut response = request.send().await.map_err(|error| {
        if let Some((code, message)) = extract_redirect_policy_error(&error) {
            broker_error(code, message)
        } else {
            broker_error("network_request_failed", error)
        }
    })?;
    let status = response.status().as_u16();
    let ok = response.status().is_success();
    let status_text = response
        .status()
        .canonical_reason()
        .unwrap_or("")
        .to_owned();
    let mut response_headers = serde_json::Map::new();
    for (name, value) in response.headers() {
        if let Ok(value_str) = value.to_str() {
            response_headers.insert(
                name.as_str().to_owned(),
                Value::String(value_str.to_owned()),
            );
        }
    }
    if let Some(len) = response.content_length()
        && len > max_bytes as u64
    {
        return Err(broker_error(
            "network_response_too_large",
            "Network response exceeds 32 MiB limit",
        ));
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| broker_error("network_request_failed", error))?
    {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(broker_error(
                "network_response_too_large",
                "Network response exceeds 32 MiB limit",
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    let explicit_base64 = input
        .get("responseEncoding")
        .and_then(Value::as_str)
        .is_some_and(|value| matches!(value, "base64" | "bodyBase64"));
    let byte_len = buf.len();
    match String::from_utf8(buf) {
        Ok(text) => {
            let body_base64 = include_network_body_base64(explicit_base64, true, byte_len)
                .then(|| base64::engine::general_purpose::STANDARD.encode(text.as_bytes()));
            let mut result = json!({
                "status": status,
                "ok": ok,
                "statusText": status_text,
                "headers": response_headers,
                "body": text.clone(),
                "bodyText": text,
            });
            if let Some(body_base64) = body_base64 {
                result["bodyBase64"] = Value::String(body_base64);
            }
            Ok(result)
        }
        Err(error) => {
            let bytes = error.into_bytes();
            let body = String::from_utf8_lossy(&bytes).into_owned();
            let mut result = json!({
                "status": status,
                "ok": ok,
                "statusText": status_text,
                "headers": response_headers,
                "body": body.clone(),
                "bodyText": body,
            });
            if include_network_body_base64(explicit_base64, false, byte_len) {
                result["bodyBase64"] =
                    Value::String(base64::engine::general_purpose::STANDARD.encode(&bytes));
            }
            Ok(result)
        }
    }
}
