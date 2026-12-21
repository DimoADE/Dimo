//! In-process built-in browser MCP tools (`browser_*`) backed directly by
//! `Arc<browser_host::BrowserService>`.
//!
//! Exposed globally through `product_mcp.rs` so ordinary Workspace sessions,
//! SuperAgent, Workflow, Delegation, Bot Coordinator, and browser-granted Bot
//! Workers all share the same native browser runtime without spawning a
//! plugin Node stdio process.

mod render;

use std::sync::Arc;

use browser_host::BrowserService;
use delegation::SecretVault;
use delegation_proto::browser_tool_schemas;
use render::format_tool_output;
use serde_json::{Map, Value, json};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::host::catalog::browser::BUILTIN_BROWSER_CALLER_ID;

/// Late-bound holder for the Host's [`BrowserService`] shared with `product_mcp`.
#[derive(Clone, Default)]
pub struct BrowserMcpToolsHost {
    service: Arc<RwLock<Option<Arc<BrowserService>>>>,
}

impl BrowserMcpToolsHost {
    pub async fn attach(&self, service: Arc<BrowserService>) {
        *self.service.write().await = Some(service);
    }

    pub async fn service(&self) -> Option<Arc<BrowserService>> {
        self.service.read().await.clone()
    }
}

/// Returns the currently advertised built-in browser tool schemas for `service`.
/// When `tools_enabled` is false, returns an empty list immediately.
pub fn browser_tool_schemas_for_service(service: &BrowserService) -> Vec<Value> {
    let settings = service.settings();
    if !settings.tools_enabled {
        return Vec::new();
    }
    browser_tool_schemas(settings.eval_enabled)
}

/// Execute one built-in `browser_*` MCP tool directly against `service` and
/// return a standard MCP `tools/call` result (`{ content, isError }`).
pub async fn call_browser_mcp_tool(
    service: &BrowserService,
    secret_vault: &SecretVault,
    conversation_id: Option<Uuid>,
    tool_name: &str,
    arguments: Value,
) -> Value {
    call_browser_mcp_tool_with_project(
        service,
        secret_vault,
        conversation_id,
        None,
        tool_name,
        arguments,
    )
    .await
}

/// Execute one built-in `browser_*` MCP tool with optional authoritative
/// `project_id` resolved from the calling conversation so UI-opened tabs
/// route to the conversation's project rather than whichever project is
/// currently focused.
pub async fn call_browser_mcp_tool_with_project(
    service: &BrowserService,
    secret_vault: &SecretVault,
    conversation_id: Option<Uuid>,
    project_id: Option<Uuid>,
    tool_name: &str,
    arguments: Value,
) -> Value {
    let settings = service.settings();
    if !settings.tools_enabled {
        return tool_error(
            "browser_tools_disabled: Agent browser tools are disabled in Settings → Browser.",
        );
    }
    if tool_name == "browser_eval" && !settings.eval_enabled {
        return tool_error(
            "browser_eval_disabled: Running page JavaScript is disabled in Settings → Browser.",
        );
    }

    let Some(operation) = operation_for_tool(tool_name) else {
        return tool_error(&format!("browser_invalid: unknown browser tool '{tool_name}'"));
    };

    if !service.policy().enabled() {
        return tool_error(
            "browser_disabled_by_policy: Built-in browser is disabled by administrator policy.",
        );
    }
    if !service.is_available() && tool_name != "browser_list_tabs" {
        return tool_error(
            "browser_unavailable: Built-in browser is unavailable in headless mode without a connected desktop bridge.",
        );
    }

    let mut args = match arguments {
        Value::Object(map) => map,
        Value::Null => Map::new(),
        _ => {
            return tool_error("browser_invalid: tool arguments must be a JSON object");
        }
    };

    let mut resolved_secret: Option<String> = None;

    match tool_name {
        "browser_click" => {
            args.insert("kind".into(), json!("click"));
        }
        "browser_hover" => {
            args.insert("kind".into(), json!("hover"));
        }
        "browser_type" => {
            args.insert("kind".into(), json!("type"));
            match prepare_browser_type_secret(&mut args, secret_vault, conversation_id) {
                Ok(secret) => resolved_secret = secret,
                Err(message) => return tool_error(&message),
            }
        }
        "browser_press_key" => {
            args.insert("kind".into(), json!("press"));
        }
        "browser_select_option" => {
            args.insert("kind".into(), json!("select"));
            if let Some(single) = args.remove("value") {
                match single.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(v) => {
                        args.insert("values".into(), json!([v]));
                    }
                    None => {
                        return tool_error(
                            "browser_invalid: browser_select_option `value` must be a non-empty string",
                        );
                    }
                }
            } else if !matches!(args.get("values"), Some(Value::Array(arr)) if !arr.is_empty()) {
                return tool_error(
                    "browser_invalid: browser_select_option requires a non-empty `value`",
                );
            }
        }
        "browser_open_tab" => {
            let raw_url = args
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let valid_http = url::Url::parse(raw_url)
                .ok()
                .is_some_and(|u| matches!(u.scheme(), "http" | "https"));
            if !valid_http {
                return tool_error(
                    "browser_invalid: browser_open_tab requires an http:// or https:// url",
                );
            }
            // Never allow callers to escalate tab share grant, hide UI, or inject raw bounds;
            // BrowserService::create_tab resolves `origin_grants -> default_grant` and
            // `new_tab_profile` authoritatively.
            args.remove("grant");
            args.remove("bounds");
            args.remove("projectId");
            args.remove("conversationId");
            args.insert("openInUi".into(), json!(true));
            if let Some(pid) = project_id {
                args.insert("projectId".into(), json!(pid.to_string()));
            }
            if let Some(cid) = conversation_id {
                args.insert("conversationId".into(), json!(cid.to_string()));
            }
            if !args.contains_key("waitForLoad") {
                args.insert("waitForLoad".into(), json!(true));
            }
        }
        "browser_navigate" => {
            let explicit_tab = args
                .get("tabId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match service.require_agent_control_tab(explicit_tab, tool_name) {
                Ok(verified_tab_id) => {
                    args.insert("tabId".into(), json!(verified_tab_id));
                }
                Err(error) => {
                    return tool_error(&format!("{}: {}", error.code(), error.message()));
                }
            }
            if !args.contains_key("waitForLoad") {
                args.insert("waitForLoad".into(), json!(true));
            }
        }
        "browser_close_tab" => {
            let explicit_tab = args
                .get("tabId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match service.require_agent_control_tab(explicit_tab, tool_name) {
                Ok(verified_tab_id) => {
                    args.insert("tabId".into(), json!(verified_tab_id));
                }
                Err(error) => {
                    return tool_error(&format!("{}: {}", error.code(), error.message()));
                }
            }
        }
        "browser_prefer" => {
            if !args.contains_key("settle") {
                args.insert("settle".into(), json!(true));
            }
        }
        _ => {}
    }

    let dispatch_result = browser_host::dispatch(
        service,
        BUILTIN_BROWSER_CALLER_ID,
        operation,
        Value::Object(args),
    )
    .await;

    let mut result = match dispatch_result {
        Ok(value) => value,
        Err(error) => {
            let raw = format!("{}: {}", error.code(), error.message());
            let safe = match resolved_secret.as_deref() {
                Some(secret) => redact_secret_string(&raw, secret),
                None => raw,
            };
            return tool_error(&safe);
        }
    };

    if let Some(secret) = resolved_secret.as_deref() {
        result = redact_secret_value(result, secret);
    }

    match format_tool_output(tool_name, &result) {
        Ok(content) => json!({
            "content": content,
            "isError": false,
        }),
        Err(err_msg) => {
            let safe = match resolved_secret.as_deref() {
                Some(secret) => redact_secret_string(&err_msg, secret),
                None => err_msg,
            };
            tool_error(&safe)
        }
    }
}

fn operation_for_tool(tool_name: &str) -> Option<&'static str> {
    match tool_name {
        "browser_list_tabs" => Some("tab.list"),
        "browser_open_tab" => Some("tab.create"),
        "browser_navigate" => Some("tab.navigate"),
        "browser_close_tab" => Some("tab.close"),
        "browser_snapshot" => Some("snapshot"),
        "browser_console_messages" => Some("console.read"),
        "browser_screenshot" => Some("screenshot"),
        "browser_prefer" => Some("prefer"),
        "browser_click"
        | "browser_hover"
        | "browser_type"
        | "browser_press_key"
        | "browser_select_option" => Some("act"),
        "browser_eval" => Some("eval.run"),
        _ => None,
    }
}

fn prepare_browser_type_secret(
    args: &mut Map<String, Value>,
    secret_vault: &SecretVault,
    conversation_id: Option<Uuid>,
) -> Result<Option<String>, String> {
    let has_text = args.get("text").and_then(Value::as_str).is_some();
    let has_secret_ref_prop = matches!(args.get("secretRef"), Some(v) if !v.is_null());
    let secret_ref = args
        .get("secretRef")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let has_secret_ref = !secret_ref.is_empty();

    if has_secret_ref_prop && !has_secret_ref {
        return Err("browser_invalid: browser_type secretRef must be a non-empty string".into());
    }
    if !has_text && !has_secret_ref {
        return Err("browser_invalid: browser_type requires either text or secretRef".into());
    }
    if has_text && has_secret_ref {
        return Err(
            "browser_invalid: browser_type accepts either text or secretRef, not both".into(),
        );
    }
    if !has_secret_ref {
        return Ok(None);
    }

    let secret_ref_owned = secret_ref.to_owned();
    let Some(plaintext) = secret_vault.resolve_secret_ref(&secret_ref_owned, conversation_id)
    else {
        return Err(
            "secret_ref_resolve_failed: secret_not_found: secretRef could not be resolved".into(),
        );
    };
    args.remove("secretRef");
    args.insert("text".into(), json!(plaintext.clone()));
    Ok(Some(plaintext))
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}

fn redact_secret_string(input: &str, secret: &str) -> String {
    if secret.is_empty() {
        return input.to_owned();
    }
    let mut variants = vec![secret.to_owned()];
    if let Ok(json_escaped) = serde_json::to_string(secret) {
        let trimmed = json_escaped.trim_matches('"').to_owned();
        if !trimmed.is_empty() && !variants.contains(&trimmed) {
            variants.push(trimmed);
        }
    }
    let encoded: String = url::form_urlencoded::byte_serialize(secret.as_bytes()).collect();
    if !encoded.is_empty() {
        if !variants.contains(&encoded) {
            variants.push(encoded.clone());
        }
        let pct20 = encoded.replace('+', "%20");
        if !variants.contains(&pct20) {
            variants.push(pct20);
        }
    }
    let mut out = input.to_owned();
    for variant in variants {
        if out.contains(&variant) {
            out = out.replace(&variant, "[REDACTED]");
        }
    }
    out
}

fn redact_secret_value(value: Value, secret: &str) -> Value {
    if secret.is_empty() {
        return value;
    }
    match value {
        Value::String(s) => Value::String(redact_secret_string(&s, secret)),
        Value::Array(arr) => Value::Array(
            arr.into_iter()
                .map(|item| redact_secret_value(item, secret))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, redact_secret_value(v, secret)))
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use browser_host::{BrowserBounds, BrowserHostError, BrowserSettings, NativeTabs};

    use super::*;

    struct FakeNative {
        eval_response: Mutex<String>,
        png: Vec<u8>,
    }

    impl FakeNative {
        fn new(eval_response: &str) -> Self {
            // Minimal valid 1x1 transparent PNG (67 bytes).
            const VALID_1X1_PNG: &[u8] = &[
                0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
                0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
                0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
                0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
                0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
            ];
            Self {
                eval_response: Mutex::new(eval_response.to_owned()),
                png: VALID_1X1_PNG.to_vec(),
            }
        }
    }

    #[async_trait]
    impl NativeTabs for FakeNative {
        async fn open(
            &self,
            _tab_id: &str,
            _url: &str,
            _bounds: &BrowserBounds,
            _profile_id: &str,
        ) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn navigate(&self, _tab_id: &str, _url: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn close(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn set_bounds(
            &self,
            _tab_id: &str,
            _bounds: &BrowserBounds,
        ) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn eval(&self, _tab_id: &str, _expression: &str) -> Result<String, BrowserHostError> {
            Ok(self.eval_response.lock().unwrap().clone())
        }
        async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
            Ok("https://example.com/".to_owned())
        }
        async fn go_back(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn go_forward(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn reload(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn set_zoom(&self, _tab_id: &str, _factor: f64) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn open_devtools(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn set_device(&self, _tab_id: &str, _device: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn inject(&self, _tab_id: &str, _script: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn capture_png(&self, _tab_id: &str) -> Result<Vec<u8>, BrowserHostError> {
            Ok(self.png.clone())
        }
    }

    #[tokio::test]
    async fn browser_mcp_tools_respect_tools_enabled_and_eval_enabled_toggles() {
        let service = BrowserService::new(Arc::new(FakeNative::new("{}")), true);
        let vault = SecretVault::new();

        assert_eq!(browser_tool_schemas_for_service(&service).len(), 14);

        let mut settings = BrowserSettings {
            eval_enabled: false,
            ..Default::default()
        };
        service.apply_settings(settings.clone());
        assert_eq!(browser_tool_schemas_for_service(&service).len(), 13);
        let eval_err = call_browser_mcp_tool(
            &service,
            &vault,
            None,
            "browser_eval",
            json!({ "code": "1+1" }),
        )
        .await;
        assert_eq!(eval_err["isError"], true);
        assert!(
            eval_err["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("browser_eval_disabled")
        );

        settings.tools_enabled = false;
        service.apply_settings(settings);
        assert!(browser_tool_schemas_for_service(&service).is_empty());
        let disabled_err =
            call_browser_mcp_tool(&service, &vault, None, "browser_list_tabs", json!({})).await;
        assert_eq!(disabled_err["isError"], true);
        assert!(
            disabled_err["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("browser_tools_disabled")
        );
    }

    #[tokio::test]
    async fn browser_mcp_tools_open_list_snapshot_and_headless_graceful_error() {
        let native = Arc::new(FakeNative::new(
            r#"{"generation":"1.0.1.abc","title":"Example","url":"https://example.com/","viewport":{"width":1280,"height":800,"dpr":1.0},"tree":"- button \"Continue\" [ref=e1]","refsCount":1,"truncated":false}"#,
        ));
        let service = BrowserService::new(native, true);
        let vault = SecretVault::new();

        let opened = call_browser_mcp_tool(
            &service,
            &vault,
            None,
            "browser_open_tab",
            json!({ "url": "https://example.com/", "waitForLoad": false }),
        )
        .await;
        assert_eq!(opened["isError"], false);
        assert!(
            opened["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("### Tab opened")
        );

        let listed =
            call_browser_mcp_tool(&service, &vault, None, "browser_list_tabs", json!({})).await;
        assert_eq!(listed["isError"], false);
        assert!(
            listed["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("Open tabs (1)")
        );

        let snap =
            call_browser_mcp_tool(&service, &vault, None, "browser_snapshot", json!({})).await;
        assert_eq!(snap["isError"], false);
        assert!(
            snap["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("Continue")
        );

        let shot =
            call_browser_mcp_tool(&service, &vault, None, "browser_screenshot", json!({})).await;
        assert_eq!(shot["isError"], false);
        let blocks = shot["content"].as_array().expect("content array");
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1]["type"], "image");
        assert_eq!(blocks[1]["mimeType"], "image/png");

        // Headless server returns graceful MCP error without crashing.
        let headless = BrowserService::unavailable();
        let headless_open = call_browser_mcp_tool(
            &headless,
            &vault,
            None,
            "browser_open_tab",
            json!({ "url": "https://example.com/" }),
        )
        .await;
        assert_eq!(headless_open["isError"], true);
        assert!(
            headless_open["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("browser_unavailable")
        );
    }

    #[tokio::test]
    async fn browser_type_resolves_secret_ref_and_redacts_output() {
        let native = Arc::new(FakeNative::new(
            r#"{"ok":false,"error":"failed typing super-secret-pw-42 into field"}"#,
        ));
        let service = BrowserService::new(native, true);
        let vault = SecretVault::new();
        let conv_id = Uuid::new_v4();
        let spec = delegation_proto::SecretRequestSpec {
            title: "Login".to_owned(),
            reason: None,
            fields: vec![delegation_proto::SecretFieldSpec {
                id: "password".to_owned(),
                label: "Password".to_owned(),
                description: None,
                placeholder: None,
                required: true,
                delivery: delegation_proto::SecretDeliveryMode::SecretRef,
            }],
        };
        let (req_id, _rx) = vault.create_request(conv_id, spec);
        let mut values = std::collections::HashMap::new();
        values.insert("password".to_owned(), "super-secret-pw-42".to_owned());
        let summary = vault.submit_request(&req_id, values).expect("submit");
        let secret_ref = match &summary.fields[0] {
            delegation::DeliveredSecretField::SecretRef { secret_ref, .. } => secret_ref.clone(),
            other => panic!("expected SecretRef delivery, got {other:?}"),
        };

        let opened = call_browser_mcp_tool(
            &service,
            &vault,
            Some(conv_id),
            "browser_open_tab",
            json!({ "url": "https://example.com/", "waitForLoad": false }),
        )
        .await;
        assert_eq!(opened["isError"], false);

        let typed = call_browser_mcp_tool(
            &service,
            &vault,
            Some(conv_id),
            "browser_type",
            json!({
                "ref": "e1",
                "generation": "gen-1",
                "secretRef": secret_ref,
            }),
        )
        .await;
        assert_eq!(typed["isError"], true);
        let text = typed["content"][0]["text"].as_str().unwrap_or_default();
        assert!(!text.contains("super-secret-pw-42"));
    }

    #[tokio::test]
    async fn enforces_grants_on_open_navigate_close_and_maps_select_option_and_eval_output() {
        let native = Arc::new(FakeNative::new(
            r#"{"ok":true,"fidelity":"synthetic","url":"https://example.com/","scrolled":{"by":42,"top":100,"max":500}}"#,
        ));
        let service = BrowserService::new(native, true);
        let vault = SecretVault::new();

        // Restrict default_grant to Read and verify caller cannot escalate via grant="control".
        service.apply_settings(BrowserSettings {
            default_grant: browser_host::GrantLevel::Read,
            ..Default::default()
        });
        let bad_url = call_browser_mcp_tool(
            &service,
            &vault,
            None,
            "browser_open_tab",
            json!({ "url": "javascript:alert(1)" }),
        )
        .await;
        assert_eq!(bad_url["isError"], true);

        let opened = call_browser_mcp_tool(
            &service,
            &vault,
            None,
            "browser_open_tab",
            json!({ "url": "https://example.com/", "grant": "control", "openInUi": false, "waitForLoad": false }),
        )
        .await;
        assert_eq!(opened["isError"], false);

        // Read-only tab must reject browser_navigate and browser_close_tab.
        let nav_denied = call_browser_mcp_tool(
            &service,
            &vault,
            None,
            "browser_navigate",
            json!({ "url": "https://example.org/", "waitForLoad": false }),
        )
        .await;
        assert_eq!(nav_denied["isError"], true);
        assert!(
            nav_denied["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("browser_control_required")
        );

        let close_denied = call_browser_mcp_tool(
            &service,
            &vault,
            None,
            "browser_close_tab",
            json!({}),
        )
        .await;
        assert_eq!(close_denied["isError"], true);
        assert!(
            close_denied["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .contains("browser_control_required")
        );

        // Upgrade grant to Control and verify select_option converts `value` -> `values: [val]`.
        let list = browser_host::dispatch(&service, BUILTIN_BROWSER_CALLER_ID, "tab.list", json!({}))
            .await
            .unwrap();
        let tab_id = list["tabs"][0]["tabId"].as_str().unwrap().to_owned();
        browser_host::dispatch(
            &service,
            BUILTIN_BROWSER_CALLER_ID,
            "grant.set",
            json!({ "tabId": tab_id, "level": "control" }),
        )
        .await
        .unwrap();

        let selected = call_browser_mcp_tool(
            &service,
            &vault,
            None,
            "browser_select_option",
            json!({ "ref": "e3", "generation": "gen-1", "value": "opt-a" }),
        )
        .await;
        assert_eq!(selected["isError"], false);
        let select_text = selected["content"][0]["text"].as_str().unwrap_or_default();
        assert!(select_text.contains("scrolled by=42, top=100/500"));

        // Verify render_eval_result reads nested /result/value instead of "undefined".
        let eval_blocks = render::render_eval_result(&json!({
            "tabId": "tab-1",
            "result": {
                "kind": "string",
                "value": "hello-world",
                "url": "https://example.com/",
                "truncated": false
            }
        }));
        let eval_text = eval_blocks[0]["text"].as_str().unwrap_or_default();
        assert!(eval_text.contains("- Value: hello-world"));
        assert!(eval_text.contains("- Kind: `string`"));
        assert!(eval_text.contains("- URL: https://example.com/"));

        // Verify %20 percent-encoded secrets are redacted.
        assert_eq!(
            redact_secret_string("failed: my%20secret%20token", "my secret token"),
            "failed: [REDACTED]"
        );
    }

    #[tokio::test]
    async fn browser_open_tab_injects_authoritative_project_and_conversation_scope() {
        let service = BrowserService::new(Arc::new(FakeNative::new("ok")), true);
        let vault = SecretVault::new();
        let conversation_id = Uuid::new_v4();
        let project_id = Uuid::new_v4();

        let opened = call_browser_mcp_tool_with_project(
            &service,
            &vault,
            Some(conversation_id),
            Some(project_id),
            "browser_open_tab",
            json!({
                "url": "https://example.com/",
                "waitForLoad": false,
                "projectId": "spoofed-project",
                "conversationId": "spoofed-conversation"
            }),
        )
        .await;
        assert_eq!(opened["isError"], false);

        let list = browser_host::dispatch(&service, BUILTIN_BROWSER_CALLER_ID, "tab.list", json!({}))
            .await
            .unwrap();
        let tab_id = list["tabs"][0]["tabId"].as_str().unwrap();
        assert_eq!(
            service.tab_project_id(tab_id),
            Some(project_id.to_string()),
            "tab must record the authoritative server-resolved project_id"
        );
    }
}
