use serde_json::json;

use super::*;

#[test]
fn import_preview_accepts_frontend_camel_case_without_source_ids() {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ImportPreviewArgs {
        agent_id: AgentId,
        source: AgentModelProviderImportSource,
    }
    let parsed: ImportPreviewArgs = parse(json!({
        "agentId": "claude_code",
        "source": "native"
    }))
    .expect("preview args");
    assert_eq!(parsed.agent_id.as_str(), "claude_code");
    assert_eq!(parsed.source, AgentModelProviderImportSource::Native);
}

#[test]
fn import_apply_accepts_request_wrapper_and_flat_camel_case() {
    let wrapped: AgentModelProviderImportRequest = parse(json!({
        "request": {
            "agent_id": "codex",
            "source": "cc_switch",
            "source_ids": ["a"]
        }
    }))
    .expect("wrapped import");
    assert_eq!(wrapped.agent_id.as_str(), "codex");
    assert_eq!(wrapped.source_ids, vec!["a"]);

    let flat: AgentModelProviderImportRequest = parse(json!({
        "agentId": "codex",
        "source": "native"
    }))
    .expect("flat camelCase import");
    assert_eq!(flat.agent_id.as_str(), "codex");
    assert!(flat.source_ids.is_empty());
}

#[test]
fn bind_accepts_null_provider_id_to_unbind() {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct BindArgs {
        agent_id: AgentId,
        provider_id: Option<String>,
    }
    let parsed: BindArgs = parse(json!({
        "agentId": "codex",
        "providerId": null
    }))
    .expect("unbind");
    assert_eq!(parsed.agent_id.as_str(), "codex");
    assert_eq!(parsed.provider_id, None);
}

#[test]
fn dsh_discover_accepts_request_wrapper_and_flat_camel_case() {
    let wrapped: DshDiscoverArgs = parse_request(json!({
        "request": {
            "baseUrl": "https://api.deepseek.com",
            "apiKey": "sk-test",
            "providerId": "deepseek-official"
        }
    }))
    .expect("wrapped dsh discover");
    assert_eq!(wrapped.base_url, "https://api.deepseek.com");
    assert_eq!(wrapped.api_key.as_deref(), Some("sk-test"));
    assert_eq!(wrapped.provider_id.as_deref(), Some("deepseek-official"));

    let flat: DshDiscoverArgs = parse_request(json!({
        "baseUrl": "https://api.deepseek.com/v1",
        "apiKey": null,
        "providerId": "custom-1"
    }))
    .expect("flat dsh discover");
    assert_eq!(flat.base_url, "https://api.deepseek.com/v1");
    assert_eq!(flat.api_key, None);
    assert_eq!(flat.provider_id.as_deref(), Some("custom-1"));
}

#[test]
fn dsh_provider_save_accepts_request_wrapper_and_flat_camel_case() {
    let wrapped: DshProviderSaveRequest = parse_request(json!({
        "request": {
            "id": "deepseek-official",
            "displayName": "DeepSeek Official",
            "notes": null,
            "api": null,
            "baseUrl": "https://api.deepseek.com",
            "apiKey": "sk-123",
            "models": [{"id": "deepseek-v4-flash", "name": "DeepSeek-V4-Flash"}],
            "setDefault": true,
            "defaultModel": "deepseek-v4-flash"
        }
    }))
    .expect("wrapped dsh save");
    assert_eq!(wrapped.id, "deepseek-official");
    assert_eq!(wrapped.display_name.as_deref(), Some("DeepSeek Official"));
    assert_eq!(
        wrapped.base_url.as_deref(),
        Some("https://api.deepseek.com")
    );
    assert_eq!(wrapped.api_key.as_deref(), Some("sk-123"));
    assert!(wrapped.set_default);
    assert_eq!(wrapped.default_model.as_deref(), Some("deepseek-v4-flash"));

    let flat: DshProviderSaveRequest = parse_request(json!({
        "id": "custom-provider",
        "displayName": "Custom Provider",
        "notes": null,
        "api": "openai-completions",
        "baseUrl": "https://example.com/v1",
        "apiKey": null,
        "models": [],
        "setDefault": false,
        "defaultModel": null
    }))
    .expect("flat dsh save");
    assert_eq!(flat.id, "custom-provider");
    assert_eq!(flat.api.as_deref(), Some("openai-completions"));
    assert!(!flat.set_default);
}
