use super::*;

pub(super) fn prepare_special_native_shape(
    document: &mut Value,
    patch: &NativeConfigPatch,
) -> Result<(), NativeConfigError> {
    if patch
        .values
        .get("openai_api_key")
        .and_then(|value| value.as_deref())
        .is_some_and(|value| !value.trim().is_empty())
    {
        remove_value_at_path(document, &["auth_mode"]);
    }
    prepare_codebuddy_shape(document, patch)?;
    let granular_selected = patch
        .values
        .get("codex_approval_policy")
        .and_then(|value| value.as_deref())
        == Some("granular");
    if !granular_selected {
        return Ok(());
    }

    set_value_at_path(
        document,
        &["approval_policy"],
        serde_json::json!({
            "granular": {
                "sandbox_approval": true,
                "rules": true,
                "skill_approval": true,
                "request_permissions": true,
                "mcp_elicitations": true
            }
        }),
    )
}

pub(super) fn finalize_special_native_shape(
    document: &mut Value,
    patch: &NativeConfigPatch,
) -> Result<(), NativeConfigError> {
    validate_object_field(document, patch, "opencode_providers", &["provider"])?;
    validate_object_field(document, patch, "pi_custom_providers", &["providers"])?;
    validate_object_field(document, patch, "antigravity_permissions", &["permissions"])?;
    finalize_claude_shape(document, patch)?;
    finalize_dsh_credentials_shape(document, patch)?;
    finalize_codex_shape(document, patch)?;
    finalize_grok_shape(document, patch)?;
    finalize_cursor_shape(document, patch)?;
    finalize_kimi_shape(document, patch)
}

pub(super) fn finalize_dsh_credentials_shape(
    document: &mut Value,
    patch: &NativeConfigPatch,
) -> Result<(), NativeConfigError> {
    if !patch.values.contains_key("deepseek_harness_api_key") {
        return Ok(());
    }
    let new_value = patch
        .values
        .get("deepseek_harness_api_key")
        .cloned()
        .flatten()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    if let Some(value) = &new_value
        && value.contains(['\n', '\r'])
    {
        return Err(NativeConfigError::Invalid(
            "deepseek_harness_api_key must not contain newlines".to_string(),
        ));
    }
    if let Some(root) = document.as_object_mut() {
        let stray_keys: Vec<(String, Value)> = root
            .iter()
            .filter(|(key, value)| {
                !matches!(key.as_str(), "version" | "records" | "refs") && value.is_string()
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for (key, _) in &stray_keys {
            root.remove(key);
        }
        root.insert("version".to_string(), Value::Number(Number::from(1)));
        let refs = root
            .entry("refs")
            .or_insert_with(|| Value::Object(Map::new()));
        if !refs.is_object() {
            *refs = Value::Object(Map::new());
        }
        if let Some(refs_obj) = refs.as_object_mut() {
            for (key, value) in stray_keys {
                refs_obj.entry(key).or_insert(value);
            }
            match new_value {
                Some(value) => {
                    refs_obj.insert("DEEPSEEK_API_KEY".to_string(), Value::String(value));
                }
                None => {
                    refs_obj.remove("DEEPSEEK_API_KEY");
                }
            }
        }
    }
    Ok(())
}

pub(super) fn validate_object_field(
    document: &Value,
    patch: &NativeConfigPatch,
    field_id: &str,
    path: &[&str],
) -> Result<(), NativeConfigError> {
    if !patch.values.contains_key(field_id) {
        return Ok(());
    }
    if value_at_path(document, path).is_some_and(|value| !value.is_object()) {
        return Err(NativeConfigError::Invalid(format!(
            "{field_id} must be a JSON object"
        )));
    }
    Ok(())
}

pub(super) fn finalize_codex_shape(
    document: &mut Value,
    patch: &NativeConfigPatch,
) -> Result<(), NativeConfigError> {
    if patch.values.contains_key("codex_openai_base_url") {
        // 字段写循环跳过该字段，因此这里读到的是原始文档。按 Codex 实际读取
        // 的位置归位：活跃 `[model_providers.<id>]` 表存在时写回表 `base_url`；
        // 否则跟随原始键（openai_base_url 优先，其次 api_base_url）。
        let had_openai = value_at_path(document, &["openai_base_url"]).is_some();
        let had_api = value_at_path(document, &["api_base_url"]).is_some();
        let new_value = patch.values.get("codex_openai_base_url").cloned().flatten();
        remove_value_at_path(document, &["openai_base_url"]);
        remove_value_at_path(document, &["api_base_url"]);
        let active_provider = codex_active_provider(document).map(str::to_owned);
        if let Some(provider) = active_provider {
            let path = ["model_providers", provider.as_str(), "base_url"];
            if let Some(value) = new_value {
                set_value_at_path(document, &path, Value::String(value))?;
            } else {
                // 用户清空端点时，同时移除表内旧值，避免刷新后仍显示旧端点。
                remove_value_at_path(document, &path);
            }
        } else if let Some(value) = new_value {
            let target = if had_openai {
                "openai_base_url"
            } else if had_api {
                "api_base_url"
            } else {
                "openai_base_url"
            };
            set_value_at_path(document, &[target], Value::String(value))?;
        }
    }
    if patch.values.contains_key("codex_responses_websockets") {
        // 通用写循环已把开关值同步到 legacy `features.responses_websockets_v2`。
        // 这里把同一布尔写进活跃 provider 的 `supports_websockets` —— 这才是真正
        // 控制 Codex Responses 传输层的位置。内置 provider（reserved）的配置块会被
        // 引擎忽略或限制，且没有现成表时不应凭空创建，因此仅在自定义表已存在时写入。
        if let Some(provider) = codex_active_provider(document).map(str::to_owned) {
            let provider_name = provider.as_str();
            let provider_exists = document
                .get("model_providers")
                .is_some_and(|table| table.get(provider_name).is_some());
            if !CODEX_RESERVED_PROVIDER_IDS.contains(&provider_name) && provider_exists {
                let path = ["model_providers", provider_name, "supports_websockets"];
                match patch
                    .values
                    .get("codex_responses_websockets")
                    .cloned()
                    .flatten()
                {
                    Some(value) => {
                        let enabled = value.parse::<bool>().map_err(|_| {
                            NativeConfigError::Invalid(format!("`{value}` is not a boolean"))
                        })?;
                        set_value_at_path(document, &path, Value::Bool(enabled))?;
                    }
                    None => remove_value_at_path(document, &path),
                }
            }
        }
    }
    Ok(())
}

/// Claude Code 凭据字段写回：字段写循环跳过该字段，因此这里读到的是原始
/// 文档。新值写回实际生效的位置（原 `ANTHROPIC_AUTH_TOKEN` 存在则写它，
/// 否则 `ANTHROPIC_API_KEY`），替换/清空时移除两个键，保证单一来源且清空
/// 真正生效（否则被另一个键残留遮挡）。
pub(super) fn finalize_claude_shape(
    document: &mut Value,
    patch: &NativeConfigPatch,
) -> Result<(), NativeConfigError> {
    if !patch.values.contains_key("anthropic_api_key") {
        return Ok(());
    }
    let had_token = value_at_path(document, &["env", "ANTHROPIC_AUTH_TOKEN"]).is_some();
    let new_value = patch.values.get("anthropic_api_key").cloned().flatten();
    if let Some(env) = document.get_mut("env").and_then(Value::as_object_mut) {
        env.remove("ANTHROPIC_API_KEY");
        env.remove("ANTHROPIC_AUTH_TOKEN");
    }
    if let Some(value) = new_value {
        let target = if had_token {
            "ANTHROPIC_AUTH_TOKEN"
        } else {
            "ANTHROPIC_API_KEY"
        };
        let path = ["env", target];
        set_value_at_path(document, &path, Value::String(value))?;
    }
    Ok(())
}

pub(super) fn grok_auth_field_key(field_id: &str) -> Option<&'static str> {
    match field_id {
        "grok_base_url" => Some("base_url"),
        "grok_api_key" => Some("api_key"),
        "grok_custom_model_id" => Some("model"),
        "grok_api_backend" => Some("api_backend"),
        "grok_context_window" => Some("context_window"),
        _ => None,
    }
}

pub(super) fn grok_active_model_id(document: &Value) -> Option<&str> {
    document
        .get("models")
        .and_then(|models| models.get("default"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

pub(super) fn grok_auth_field_value<'a>(document: &'a Value, field_id: &str) -> Option<&'a Value> {
    let key = grok_auth_field_key(field_id)?;
    if let Some(id) = grok_active_model_id(document)
        && let Some(value) = document
            .get("model")
            .and_then(|models| models.get(id))
            .and_then(|entry| entry.get(key))
    {
        return Some(value);
    }
    value_at_path(document, &["model", "dimo", key])
}

pub(super) fn grok_write_table_id(document: &Value) -> String {
    grok_active_model_id(document)
        .map(str::to_string)
        .unwrap_or_else(|| "dimo".to_string())
}

pub(super) fn finalize_grok_shape(
    document: &mut Value,
    patch: &NativeConfigPatch,
) -> Result<(), NativeConfigError> {
    let auth_fields: Vec<(String, Option<String>)> = patch
        .values
        .iter()
        .filter(|(field, _)| grok_auth_field_key(field).is_some())
        .map(|(field, value)| (field.clone(), value.clone()))
        .collect();
    if auth_fields.is_empty() {
        return Ok(());
    }
    let table_id = grok_write_table_id(document);
    for (field, value) in &auth_fields {
        let Some(key) = grok_auth_field_key(field) else {
            continue;
        };
        let path = ["model", table_id.as_str(), key];
        match value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(value) => {
                if matches!(field.as_str(), "grok_base_url" | "grok_api_key")
                    && value.contains(['\n', '\r'])
                {
                    return Err(NativeConfigError::Invalid(format!(
                        "{field} must not contain newlines"
                    )));
                }
                if *field == "grok_context_window" {
                    let parsed = value.parse::<i64>().map_err(|_| {
                        NativeConfigError::Invalid(format!("`{value}` is not an integer"))
                    })?;
                    if parsed <= 0 {
                        remove_value_at_path(document, &path);
                        continue;
                    }
                    set_value_at_path(document, &path, Value::Number(Number::from(parsed)))?;
                    continue;
                }
                set_value_at_path(document, &path, Value::String(value.to_string()))?;
            }
            None => remove_value_at_path(document, &path),
        }
    }
    if let Some(context) = value_at_path(document, &["model", table_id.as_str(), "context_window"])
        .and_then(Value::as_i64)
        && context <= 0
    {
        remove_value_at_path(document, &["model", table_id.as_str(), "context_window"]);
    }
    Ok(())
}

pub(super) fn finalize_cursor_shape(
    document: &mut Value,
    patch: &NativeConfigPatch,
) -> Result<(), NativeConfigError> {
    for (field, path) in [
        ("cursor_allow_rules", &["permissions", "allow"][..]),
        ("cursor_deny_rules", &["permissions", "deny"][..]),
    ] {
        if !patch.values.contains_key(field) {
            continue;
        }
        normalize_json_string_array(document, path, field)?;
    }
    Ok(())
}

pub(super) fn normalize_json_string_array(
    document: &mut Value,
    path: &[&str],
    field_id: &str,
) -> Result<Vec<String>, NativeConfigError> {
    let Some(value) = value_at_path(document, path) else {
        return Ok(Vec::new());
    };
    let values = value.as_array().ok_or_else(|| {
        NativeConfigError::Invalid(format!("{field_id} must be a JSON string array"))
    })?;
    let mut normalized = Vec::new();
    for value in values {
        let value = value.as_str().ok_or_else(|| {
            NativeConfigError::Invalid(format!("{field_id} must be a JSON string array"))
        })?;
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if value.contains(['\n', '\r']) {
            return Err(NativeConfigError::Invalid(format!(
                "{field_id} entries must not contain newlines"
            )));
        }
        if !normalized.iter().any(|existing| existing == value) {
            normalized.push(value.to_string());
        }
    }
    if normalized.is_empty() {
        remove_value_at_path(document, path);
    } else {
        set_value_at_path(
            document,
            path,
            Value::Array(normalized.iter().cloned().map(Value::String).collect()),
        )?;
    }
    Ok(normalized)
}

pub(super) fn finalize_kimi_shape(
    document: &mut Value,
    patch: &NativeConfigPatch,
) -> Result<(), NativeConfigError> {
    if !patch.values.keys().any(|field| field.starts_with("kimi_")) {
        return Ok(());
    }

    for (field, path) in [
        ("kimi_base_url", &["providers", "dimo", "base_url"][..]),
        ("kimi_api_key", &["providers", "dimo", "api_key"][..]),
    ] {
        if value_at_path(document, path)
            .and_then(Value::as_str)
            .is_some_and(|value| value.contains(['\n', '\r']))
        {
            return Err(NativeConfigError::Invalid(format!(
                "{field} must not contain newlines"
            )));
        }
    }
    if value_at_path(document, &["providers", "dimo", "env"])
        .is_some_and(|value| !value.is_object())
    {
        return Err(NativeConfigError::Invalid(
            "kimi_provider_env must be a JSON object".to_string(),
        ));
    }

    let model = value_at_path(document, &["models", "dimo", "model"])
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let Some(model) = model else {
        if value_at_path(document, &["default_model"]).and_then(Value::as_str) == Some("dimo") {
            remove_value_at_path(document, &["default_model"]);
        }
        return Ok(());
    };

    set_value_at_path(document, &["models", "dimo", "model"], Value::String(model))?;
    set_value_at_path(
        document,
        &["models", "dimo", "provider"],
        Value::String("dimo".to_string()),
    )?;
    set_value_at_path(
        document,
        &["default_model"],
        Value::String("dimo".to_string()),
    )?;

    let context = value_at_path(document, &["models", "dimo", "max_context_size"])
        .and_then(Value::as_i64)
        .filter(|value| *value > 0)
        .unwrap_or(262_144);
    set_value_at_path(
        document,
        &["models", "dimo", "max_context_size"],
        Value::Number(Number::from(context)),
    )?;

    normalize_kimi_string_array(document, &["models", "dimo", "capabilities"])?;
    let efforts = normalize_kimi_string_array(document, &["models", "dimo", "support_efforts"])?;
    let default_effort = value_at_path(document, &["models", "dimo", "default_effort"])
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if default_effort
        .as_ref()
        .is_some_and(|value| efforts.iter().any(|effort| effort == value))
    {
        set_value_at_path(
            document,
            &["models", "dimo", "default_effort"],
            Value::String(default_effort.expect("checked above")),
        )?;
    } else {
        remove_value_at_path(document, &["models", "dimo", "default_effort"]);
    }
    Ok(())
}

pub(super) fn normalize_kimi_string_array(
    document: &mut Value,
    path: &[&str],
) -> Result<Vec<String>, NativeConfigError> {
    normalize_json_string_array(document, path, &path.join("."))
}

pub(super) fn prepare_codebuddy_shape(
    document: &mut Value,
    patch: &NativeConfigPatch,
) -> Result<(), NativeConfigError> {
    let environment = patch
        .values
        .get("codebuddy_environment")
        .and_then(|value| value.as_deref());
    let base_url_patch = patch
        .values
        .get("codebuddy_base_url")
        .and_then(|value| value.as_deref())
        .map(str::trim);

    match environment {
        Some("overseas") => {
            remove_value_at_path(document, &["CODEBUDDY_INTERNET_ENVIRONMENT"]);
            remove_value_at_path(document, &["CODEBUDDY_BASE_URL"]);
        }
        Some("internal" | "ioa") => {
            remove_value_at_path(document, &["CODEBUDDY_BASE_URL"]);
        }
        Some("self_hosted") => {
            let base_url = base_url_patch
                .filter(|value| !value.is_empty())
                .or_else(|| {
                    value_at_path(document, &["CODEBUDDY_BASE_URL"])
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                })
                .ok_or_else(|| {
                    NativeConfigError::Invalid(
                        "self-hosted CodeBuddy requires CODEBUDDY_BASE_URL".to_string(),
                    )
                })?;
            validate_codebuddy_url(base_url)?;
            remove_value_at_path(document, &["CODEBUDDY_INTERNET_ENVIRONMENT"]);
        }
        _ => {
            if let Some(base_url) = base_url_patch.filter(|value| !value.is_empty()) {
                validate_codebuddy_url(base_url)?;
                remove_value_at_path(document, &["CODEBUDDY_INTERNET_ENVIRONMENT"]);
            }
        }
    }
    Ok(())
}

pub(super) fn validate_codebuddy_url(value: &str) -> Result<(), NativeConfigError> {
    let url = url::Url::parse(value).map_err(|error| {
        NativeConfigError::Invalid(format!("invalid CodeBuddy Base URL: {error}"))
    })?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(NativeConfigError::Invalid(
            "CodeBuddy Base URL must be an http(s) URL without embedded credentials".to_string(),
        ));
    }
    Ok(())
}

pub(super) fn canonical_grok_permission_mode(value: String) -> String {
    match value.as_str() {
        "bypassPermissions" => "always-approve".to_string(),
        "default" => "ask".to_string(),
        _ => value,
    }
}

pub(super) fn scalar_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(value) => Some(value.clone()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Number(value) => Some(value.to_string()),
        complex @ (Value::Array(_) | Value::Object(_)) => {
            serde_json::to_string_pretty(complex).ok()
        }
        _ => None,
    }
}

pub(super) fn parse_field_value(
    field: &NativeConfigField,
    value: &str,
) -> Result<Value, NativeConfigError> {
    match field.kind {
        NativeConfigFieldKind::Text | NativeConfigFieldKind::Secret => {
            Ok(Value::String(value.to_string()))
        }
        NativeConfigFieldKind::Select => {
            if !field.options.iter().any(|(option, _)| *option == value) {
                return Err(NativeConfigError::Invalid(format!(
                    "`{value}` is not valid for {}",
                    field.field_id
                )));
            }
            Ok(Value::String(value.to_string()))
        }
        NativeConfigFieldKind::Boolean => value
            .parse::<bool>()
            .map(Value::Bool)
            .map_err(|_| NativeConfigError::Invalid(format!("`{value}` is not a boolean"))),
        NativeConfigFieldKind::Number => value
            .parse::<i64>()
            .map(Number::from)
            .map(Value::Number)
            .map_err(|_| NativeConfigError::Invalid(format!("`{value}` is not an integer"))),
        NativeConfigFieldKind::Json => serde_json::from_str(value)
            .map_err(|error| NativeConfigError::Invalid(format!("invalid JSON: {error}"))),
    }
}

pub(super) fn parse_dotenv(bytes: &[u8]) -> Result<Value, NativeConfigError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|error| NativeConfigError::Invalid(error.to_string()))?;
    let mut object = Map::new();
    for (index, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, raw_value)) = line.split_once('=') else {
            return Err(NativeConfigError::Invalid(format!(
                "invalid dotenv line {}",
                index + 1
            )));
        };
        let key = key.trim();
        if key.is_empty() || key.contains(char::is_whitespace) {
            return Err(NativeConfigError::Invalid(format!(
                "invalid dotenv key on line {}",
                index + 1
            )));
        }
        let value = raw_value.trim();
        let value = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        object.insert(key.to_string(), Value::String(value.to_string()));
    }
    Ok(Value::Object(object))
}

pub(super) fn serialize_dotenv(document: &Value) -> Result<Vec<u8>, NativeConfigError> {
    let object = document.as_object().ok_or_else(|| {
        NativeConfigError::Invalid("dotenv document must be an object".to_string())
    })?;
    let mut output = String::new();
    for (key, value) in object {
        let value = value.as_str().ok_or_else(|| {
            NativeConfigError::Invalid(format!("dotenv value `{key}` must be text"))
        })?;
        if value.contains(['\n', '\r']) {
            return Err(NativeConfigError::Invalid(format!(
                "dotenv value `{key}` must not contain newlines"
            )));
        }
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        output.push_str(key);
        output.push_str("=\"");
        output.push_str(&escaped);
        output.push_str("\"\n");
    }
    Ok(output.into_bytes())
}

pub(super) fn serialize_dotenv_preserving(
    original: Option<&[u8]>,
    binding: &NativeConfigBinding,
    document: &Value,
    patch: &NativeConfigPatch,
) -> Result<Vec<u8>, NativeConfigError> {
    let Some(original) = original else {
        return serialize_dotenv(document);
    };
    let text = std::str::from_utf8(original)
        .map_err(|error| NativeConfigError::Invalid(error.to_string()))?;
    let mut changed = binding
        .fields
        .iter()
        .filter(|field| patch.values.contains_key(field.field_id))
        .filter_map(|field| (field.path.len() == 1).then_some(field.path[0]))
        .collect::<std::collections::BTreeSet<_>>();
    if patch.values.contains_key("codebuddy_environment") {
        changed.insert("CODEBUDDY_BASE_URL");
    }
    if patch.values.contains_key("codebuddy_base_url") {
        changed.insert("CODEBUDDY_INTERNET_ENVIRONMENT");
    }
    let object = document.as_object().ok_or_else(|| {
        NativeConfigError::Invalid("dotenv document must be an object".to_string())
    })?;
    let mut found = std::collections::BTreeSet::new();
    let mut output = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let Some((key, equals)) = dotenv_line_key(line) else {
            output.push_str(line);
            continue;
        };
        if !changed.contains(key) {
            output.push_str(line);
            continue;
        }
        found.insert(key.to_string());
        let Some(value) = object.get(key).and_then(Value::as_str) else {
            continue;
        };
        if value.contains(['\n', '\r']) {
            return Err(NativeConfigError::Invalid(format!(
                "dotenv value `{key}` must not contain newlines"
            )));
        }
        output.push_str(&replace_dotenv_value(line, equals, value));
    }
    for key in changed {
        if found.contains(key) {
            continue;
        }
        let Some(value) = object.get(key).and_then(Value::as_str) else {
            continue;
        };
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(key);
        output.push('=');
        output.push_str(&quote_dotenv_value(value, Some('"')));
        output.push('\n');
    }
    Ok(output.into_bytes())
}

pub(super) fn dotenv_line_key(line: &str) -> Option<(&str, usize)> {
    let body = line.trim_end_matches(['\r', '\n']);
    let leading = body.len() - body.trim_start().len();
    let mut candidate = &body[leading..];
    if candidate.starts_with('#') || candidate.is_empty() {
        return None;
    }
    let export_len = candidate
        .strip_prefix("export ")
        .map(|stripped| candidate.len() - stripped.len())
        .unwrap_or(0);
    candidate = &candidate[export_len..];
    let relative_equals = candidate.find('=')?;
    let key = candidate[..relative_equals].trim();
    if key.is_empty() || key.contains(char::is_whitespace) {
        return None;
    }
    Some((key, leading + export_len + relative_equals))
}

pub(super) fn replace_dotenv_value(line: &str, equals: usize, value: &str) -> String {
    let newline = if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    let body = line.trim_end_matches(['\r', '\n']);
    let after_equals = &body[equals + 1..];
    let leading_spaces = after_equals.len() - after_equals.trim_start().len();
    let raw_value = after_equals.trim_start();
    let quote = raw_value
        .chars()
        .next()
        .filter(|quote| matches!(quote, '\'' | '"'));
    let trailing = quote
        .and_then(|quote| raw_value[1..].find(quote).map(|index| index + 2))
        .map(|end| &raw_value[end..])
        .or_else(|| raw_value.find(" #").map(|comment| &raw_value[comment..]))
        .unwrap_or("");
    format!(
        "{}{}{}{}{}",
        &body[..equals + 1],
        &after_equals[..leading_spaces],
        quote_dotenv_value(value, quote),
        trailing,
        newline
    )
}

pub(super) fn quote_dotenv_value(value: &str, preferred_quote: Option<char>) -> String {
    if preferred_quote == Some('\'') && !value.contains('\'') {
        return format!("'{value}'");
    }
    if preferred_quote.is_none()
        && !value.is_empty()
        && !value
            .chars()
            .any(|character| character.is_whitespace() || matches!(character, '#' | '\'' | '"'))
    {
        return value.to_string();
    }
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

pub(super) fn field_revision(value: Option<&Value>) -> String {
    let bytes = value
        .and_then(|value| serde_json::to_vec(value).ok())
        .unwrap_or_else(|| b"null".to_vec());
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn file_revision(bytes: Option<&[u8]>) -> String {
    let mut digest = Sha256::new();
    match bytes {
        Some(bytes) => {
            digest.update([1]);
            digest.update(bytes);
        }
        None => digest.update([0]),
    }
    format!("{:x}", digest.finalize())
}

pub(super) fn value_at_path<'a>(document: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter()
        .try_fold(document, |current, segment| current.get(*segment))
}

pub(super) fn set_value_at_path(
    document: &mut Value,
    path: &[&str],
    value: Value,
) -> Result<(), NativeConfigError> {
    let Some((last, parents)) = path.split_last() else {
        return Err(NativeConfigError::Invalid(
            "field path is empty".to_string(),
        ));
    };
    let mut current = document;
    for segment in parents {
        let object = current.as_object_mut().ok_or_else(|| {
            NativeConfigError::Invalid(format!("field parent `{segment}` is not an object"))
        })?;
        current = object
            .entry((*segment).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
    }
    current
        .as_object_mut()
        .ok_or_else(|| NativeConfigError::Invalid("field parent is not an object".to_string()))?
        .insert((*last).to_string(), value);
    Ok(())
}

pub(super) fn set_discriminator(
    document: &mut Value,
    field_path: &[&str],
    key: &str,
    value: &str,
) -> Result<(), NativeConfigError> {
    let Some((_, parent)) = field_path.split_last() else {
        return Ok(());
    };
    let mut discriminator_path = parent.to_vec();
    discriminator_path.push(key);
    set_value_at_path(
        document,
        &discriminator_path,
        Value::String(value.to_string()),
    )
}

pub(super) fn remove_value_at_path(document: &mut Value, path: &[&str]) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let mut current = document;
    for segment in parents {
        let Some(next) = current.get_mut(*segment) else {
            return;
        };
        current = next;
    }
    if let Some(object) = current.as_object_mut() {
        object.remove(*last);
    }
}

pub(super) fn provider_api_key_present(document: &Value) -> bool {
    let Some(object) = document.as_object() else {
        return false;
    };
    if object
        .get("refs")
        .and_then(Value::as_object)
        .is_some_and(|refs| {
            refs.values()
                .any(|value| value.as_str().is_some_and(|text| !text.trim().is_empty()))
        })
    {
        return true;
    }
    object.values().any(|entry| {
        let Some(entry) = entry.as_object() else {
            return false;
        };
        let kind = entry
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("api_key");
        if !matches!(kind, "api" | "api_key") {
            return false;
        }
        ["key", "apiKey", "api_key"].iter().any(|name| {
            entry
                .get(*name)
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
        })
    })
}

pub(super) fn json_inline_provider_api_key_present(document: &Value) -> bool {
    let opencode_style = document
        .get("provider")
        .and_then(Value::as_object)
        .is_some_and(|providers| {
            providers.values().any(|definition| {
                let Some(options) = definition.get("options") else {
                    return false;
                };
                ["apiKey", "api_key"].iter().any(|key| {
                    options
                        .get(*key)
                        .and_then(Value::as_str)
                        .is_some_and(|value| !value.trim().is_empty())
                })
            })
        });
    if opencode_style {
        return true;
    }
    // Pi `models.json` stores custom providers under `providers.<id>.apiKey`.
    // Ignore the legacy unresolved `$PI_API_KEY` placeholder written by older Dimo versions.
    document
        .get("providers")
        .and_then(Value::as_object)
        .is_some_and(|providers| {
            providers.values().any(|definition| {
                ["apiKey", "api_key"].iter().any(|key| {
                    definition
                        .get(*key)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .is_some_and(|value| !value.is_empty() && value != "$PI_API_KEY")
                })
            })
        })
}

pub(super) fn authentication_status(
    precedence: AuthenticationPrecedence,
    account: bool,
    api_key: bool,
) -> AgentAuthenticationStatus {
    match (account, api_key) {
        (false, false) => AgentAuthenticationStatus::NotLoggedIn,
        (true, false) => AgentAuthenticationStatus::Account,
        (false, true) => AgentAuthenticationStatus::ApiKey,
        (true, true) => match precedence {
            AuthenticationPrecedence::AccountThenApiKey => AgentAuthenticationStatus::Account,
            AuthenticationPrecedence::ApiKeyThenAccount => AgentAuthenticationStatus::ApiKey,
            AuthenticationPrecedence::SingleSource => AgentAuthenticationStatus::MultipleUnknown,
        },
    }
}
