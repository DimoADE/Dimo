use super::*;

// ── Grok: official CLI chat-proxy settings + billing ───────────────────────

pub(super) struct GrokSessionCredentials {
    pub(super) access_token: String,
    pub(super) refresh_token: Option<String>,
    pub(super) client_id: Option<String>,
    pub(super) expires_at_ms: Option<i64>,
    pub(super) user_id: Option<String>,
    pub(super) email: Option<String>,
}

pub(super) fn grok_home_dir() -> Option<PathBuf> {
    env::var_os("GROK_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".grok")))
}

pub(super) fn grok_auth_path() -> Option<PathBuf> {
    grok_home_dir().map(|home| home.join("auth.json"))
}

pub(super) fn jwt_payload(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let padded = match payload.len() % 4 {
        0 => payload.to_string(),
        rest => format!("{payload}{}", "=".repeat(4 - rest)),
    };
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(padded.trim_end_matches('='))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&padded))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn parse_grok_session_credentials(raw: &str) -> Option<GrokSessionCredentials> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let entries = value.as_object()?;
    let mut fallback = None;
    for entry in entries.values() {
        let Some(access_token) = entry.get("key").and_then(Value::as_str) else {
            continue;
        };
        if access_token.is_empty() {
            continue;
        }
        let credentials = GrokSessionCredentials {
            access_token: access_token.to_string(),
            refresh_token: entry
                .get("refresh_token")
                .and_then(Value::as_str)
                .filter(|token| !token.is_empty())
                .map(str::to_string),
            client_id: entry
                .get("oidc_client_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_string),
            expires_at_ms: entry
                .get("expires_at")
                .and_then(parse_rfc3339_ms)
                .or_else(|| {
                    jwt_payload(access_token)
                        .and_then(|payload| payload.get("exp").and_then(json_i64))
                        .map(|seconds| seconds.saturating_mul(1000))
                }),
            user_id: entry
                .get("user_id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_string),
            email: entry
                .get("email")
                .and_then(Value::as_str)
                .filter(|email| !email.is_empty())
                .map(str::to_string),
        };
        if entry.get("auth_mode").and_then(Value::as_str) == Some("oidc")
            || access_token.starts_with("eyJ")
        {
            return Some(credentials);
        }
        if fallback.is_none() {
            fallback = Some(credentials);
        }
    }
    fallback
}

pub(super) async fn persist_grok_access_token(access_token: &str, expires_at_ms: Option<i64>) {
    let Some(path) = grok_auth_path() else {
        return;
    };
    let Ok(raw) = tokio::fs::read_to_string(&path).await else {
        return;
    };
    let Ok(mut value) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let Some(entries) = value.as_object_mut() else {
        return;
    };
    for entry in entries.values_mut() {
        let Some(object) = entry.as_object_mut() else {
            continue;
        };
        if object.get("key").and_then(Value::as_str).is_none() {
            continue;
        }
        object.insert("key".to_string(), Value::String(access_token.to_string()));
        if let Some(expires_at_ms) = expires_at_ms
            && let Some(expires_at) =
                chrono::DateTime::<chrono::Utc>::from_timestamp_millis(expires_at_ms)
        {
            object.insert(
                "expires_at".to_string(),
                Value::String(expires_at.to_rfc3339()),
            );
        }
        break;
    }
    if let Ok(serialized) = serde_json::to_string_pretty(&value) {
        let _ = tokio::fs::write(&path, serialized).await;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).await;
        }
    }
}

pub(super) async fn refresh_grok_access_token(
    client: &reqwest::Client,
    refresh_token: &str,
    client_id: &str,
) -> Result<(String, Option<i64>), PlanUsageResult> {
    let discovery = match client.get(GROK_OIDC_DISCOVERY_URL).send().await {
        Ok(response) => response,
        Err(error) => return Err(PlanUsageResult::error(error.to_string())),
    };
    if !discovery.status().is_success() {
        return Err(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::TokenExpired,
        ));
    }
    let token_endpoint = match discovery.json::<Value>().await {
        Ok(value) => value
            .get("token_endpoint")
            .and_then(Value::as_str)
            .map(str::to_string),
        Err(error) => return Err(PlanUsageResult::error(error.to_string())),
    };
    let Some(token_endpoint) = token_endpoint else {
        return Err(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::TokenExpired,
        ));
    };

    let response = match client
        .post(token_endpoint)
        .header("User-Agent", GROK_USAGE_USER_AGENT)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
        ])
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return Err(PlanUsageResult::error(error.to_string())),
    };
    if !response.status().is_success() {
        return Err(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::TokenExpired,
        ));
    }
    let value = match response.json::<Value>().await {
        Ok(value) => value,
        Err(error) => return Err(PlanUsageResult::error(error.to_string())),
    };
    let access_token = value
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| PlanUsageResult::unavailable(PlanUsageUnavailableReason::TokenExpired))?;
    let expires_at_ms = value
        .get("expires_in")
        .and_then(json_i64)
        .map(|seconds| chrono::Utc::now().timestamp_millis() + seconds.saturating_mul(1000));
    Ok((access_token.to_string(), expires_at_ms))
}

pub(super) async fn load_grok_session(
    client: &reqwest::Client,
) -> Result<GrokSessionCredentials, PlanUsageResult> {
    let Some(path) = grok_auth_path() else {
        return Err(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::NotLoggedIn,
        ));
    };
    let Ok(raw) = tokio::fs::read_to_string(&path).await else {
        return Err(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::NotLoggedIn,
        ));
    };
    let Some(mut credentials) = parse_grok_session_credentials(&raw) else {
        return Err(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::NotLoggedIn,
        ));
    };

    let now_ms = chrono::Utc::now().timestamp_millis();
    if !is_token_expired(credentials.expires_at_ms, now_ms) {
        return Ok(credentials);
    }

    let (Some(refresh_token), Some(client_id)) = (
        credentials.refresh_token.as_deref(),
        credentials.client_id.as_deref(),
    ) else {
        return Err(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::TokenExpired,
        ));
    };
    let (access_token, expires_at_ms) =
        refresh_grok_access_token(client, refresh_token, client_id).await?;
    persist_grok_access_token(&access_token, expires_at_ms).await;
    credentials.access_token = access_token;
    credentials.expires_at_ms = expires_at_ms;
    Ok(credentials)
}

pub(super) async fn grok_authorized_json(
    client: &reqwest::Client,
    url: &str,
    credentials: &GrokSessionCredentials,
) -> Result<Value, PlanUsageResult> {
    let mut request = client
        .get(url)
        .header(
            "Authorization",
            format!("Bearer {}", credentials.access_token),
        )
        .header("User-Agent", GROK_USAGE_USER_AGENT)
        .header("Accept", "application/json")
        .header("X-XAI-Token-Auth", GROK_TOKEN_AUTH_HEADER)
        .header("x-grok-client-version", GROK_CLIENT_VERSION);
    if let Some(user_id) = credentials.user_id.as_deref() {
        request = request.header("x-userid", user_id);
    }
    if let Some(email) = credentials.email.as_deref() {
        request = request.header("x-email", email);
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => return Err(PlanUsageResult::error(error.to_string())),
    };
    if let Some(result) = plan_usage_from_status(response.status(), "Grok") {
        return Err(result);
    }
    response
        .json::<Value>()
        .await
        .map_err(|error| PlanUsageResult::error(error.to_string()))
}

pub(super) fn grok_restricted_tier_name(tier: &str) -> bool {
    let tier = tier.trim().to_ascii_lowercase();
    tier.is_empty() || tier == "free" || tier == "x basic" || tier == "x_basic"
}

pub(super) fn grok_jwt_tier_display(token: &str) -> Option<String> {
    let tier = jwt_payload(token)?.get("tier").and_then(json_i64)?;
    Some(
        match tier {
            0 => "Free",
            1 => "SuperGrok",
            2 => "X Basic",
            3 => "X Premium",
            4 => "X Premium+",
            5 => "SuperGrok Heavy",
            6 => "SuperGrok Lite",
            7 => "SuperGrok Plus",
            _ => return None,
        }
        .to_string(),
    )
}

pub(super) fn grok_settings_plan_type(settings: &Value) -> Option<String> {
    settings
        .get("subscription_tier_display")
        .and_then(Value::as_str)
        .or_else(|| settings.get("subscription_tier").and_then(Value::as_str))
        .map(str::trim)
        .filter(|plan| !plan.is_empty())
        .map(str::to_string)
}

pub(super) fn grok_plan_type(
    settings: &Value,
    access_token: Option<&str>,
    has_coding_window: bool,
) -> Option<String> {
    let display = grok_settings_plan_type(settings);
    if let Some(display) = display
        && !(has_coding_window && grok_restricted_tier_name(&display))
    {
        return Some(display);
    }
    access_token
        .and_then(grok_jwt_tier_display)
        .filter(|plan| !(has_coding_window && grok_restricted_tier_name(plan)))
}

pub(super) fn grok_window_id(period_type: Option<&str>) -> &'static str {
    match period_type {
        Some("USAGE_PERIOD_TYPE_WEEKLY") => "weekly",
        Some("USAGE_PERIOD_TYPE_MONTHLY") => "monthly",
        _ => "plan_period",
    }
}

pub(super) fn grok_product_usage_percent(config: &Value) -> Option<f64> {
    let products = config.get("productUsage")?.as_array()?;
    let grok_build = products.iter().find(|product| {
        product.get("product").and_then(Value::as_str) == Some("PRODUCT_GROK_BUILD")
    });
    grok_build
        .or_else(|| products.first())
        .and_then(|product| product.get("usagePercent").and_then(wrapped_number))
}

pub(super) fn grok_used_percent(config: &Value) -> Option<f64> {
    config
        .get("creditUsagePercent")
        .and_then(wrapped_number)
        .or_else(|| grok_product_usage_percent(config))
        .or_else(|| {
            let limit = config
                .get("monthlyLimit")
                .and_then(wrapped_number)
                .filter(|limit| *limit > 0.0)?;
            let used = config.get("used").and_then(wrapped_number).unwrap_or(0.0);
            Some((used / limit) * 100.0)
        })
}

/// Remaining pay-as-you-go allowance: prepaid credits first, then whatever is
/// left under the on-demand spending cap.
pub(super) fn grok_credits(config: &Value) -> Option<PlanCredits> {
    let amount = config
        .get("prepaidBalance")
        .and_then(wrapped_number)
        .filter(|balance| *balance > 0.0)
        .or_else(|| {
            let cap = config
                .get("onDemandCap")
                .and_then(wrapped_number)
                .filter(|cap| *cap > 0.0)?;
            let used = config
                .get("onDemandUsed")
                .and_then(wrapped_number)
                .unwrap_or(0.0);
            Some((cap - used).max(0.0))
        })?;
    Some(PlanCredits {
        balance: Some(format!("{amount:.2}")),
        unlimited: false,
    })
}

#[cfg(test)]
pub(super) fn map_grok_plan_usage(settings: &Value, billing: &Value) -> AgentPlanUsage {
    map_grok_plan_usage_for(settings, billing, None)
}

pub(super) fn map_grok_plan_usage_for(
    settings: &Value,
    billing: &Value,
    access_token: Option<&str>,
) -> AgentPlanUsage {
    let config = billing.get("config").unwrap_or(billing);
    let period = config.get("currentPeriod");
    let period_bound = |period_key: &str, config_key: &str| {
        period
            .and_then(|period| period.get(period_key))
            .and_then(parse_rfc3339_ms)
            .or_else(|| config.get(config_key).and_then(parse_rfc3339_ms))
    };
    let period_start = period_bound("start", "billingPeriodStart");
    let period_end = period_bound("end", "billingPeriodEnd");
    let window_minutes = match (period_start, period_end) {
        (Some(start), Some(end)) if end > start => Some((end - start) / 60_000),
        _ => None,
    };

    // proto3 omits a 0.0 `creditUsagePercent` after a period reset. The weekly
    // window is still present on `currentPeriod`; keep it and leave the percent
    // missing instead of dropping the only quota the account returned.
    let used_percent = grok_used_percent(config);
    let windows = if used_percent.is_some() || period.is_some() {
        vec![PlanUsageWindow {
            id: grok_window_id(
                period
                    .and_then(|period| period.get("type"))
                    .and_then(Value::as_str),
            )
            .to_string(),
            used_percent,
            window_minutes,
            resets_at_ms: period_end,
        }]
    } else {
        Vec::new()
    };

    AgentPlanUsage {
        plan_type: grok_plan_type(settings, access_token, !windows.is_empty()),
        windows,
        credits: grok_credits(config),
    }
}

pub(super) async fn probe_grok_plan_usage() -> PlanUsageResult {
    let client = match http_client(GROK_USAGE_TIMEOUT_SECS) {
        Ok(client) => client,
        Err(result) => return result,
    };
    let credentials = match load_grok_session(&client).await {
        Ok(credentials) => credentials,
        Err(result) => return result,
    };

    let settings = match grok_authorized_json(&client, GROK_SETTINGS_URL, &credentials).await {
        Ok(value) => value,
        Err(result) => return result,
    };
    let billing = match grok_authorized_json(&client, GROK_BILLING_URL, &credentials).await {
        Ok(value) => value,
        Err(result) => return result,
    };

    PlanUsageResult::Ok {
        usage: map_grok_plan_usage_for(&settings, &billing, Some(&credentials.access_token)),
    }
}

// ── Cursor: official DashboardService period usage ──────────────────────────

pub(super) async fn load_cursor_access_token() -> Result<String, PlanUsageResult> {
    if let Ok(token) = env::var("CURSOR_API_KEY")
        && !token.trim().is_empty()
    {
        return Ok(token.trim().to_string());
    }
    if let Some(token) = cursor_auth::cursor_account_token().await {
        return Ok(token);
    }
    Err(PlanUsageResult::unavailable(
        PlanUsageUnavailableReason::NotLoggedIn,
    ))
}

pub(super) async fn cursor_authorized_json(
    client: &reqwest::Client,
    url: &str,
    access_token: &str,
) -> Result<Value, PlanUsageResult> {
    let response = match client
        .post(url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("User-Agent", CURSOR_USAGE_USER_AGENT)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .body("{}")
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return Err(PlanUsageResult::error(error.to_string())),
    };
    if let Some(result) = plan_usage_from_status(response.status(), "Cursor") {
        return Err(result);
    }
    response
        .json::<Value>()
        .await
        .map_err(|error| PlanUsageResult::error(error.to_string()))
}

pub(super) fn map_cursor_window(
    id: &str,
    used_percent: Option<f64>,
    window_minutes: Option<i64>,
    resets_at_ms: Option<i64>,
) -> Option<PlanUsageWindow> {
    used_percent.map(|used_percent| PlanUsageWindow {
        id: id.to_string(),
        used_percent: Some(used_percent),
        window_minutes,
        resets_at_ms,
    })
}

pub(super) fn map_cursor_plan_usage(period: &Value, plan_info: Option<&Value>) -> AgentPlanUsage {
    let plan_usage = period.get("planUsage").unwrap_or(period);
    let cycle_start = period.get("billingCycleStart").and_then(json_i64);
    let cycle_end = period.get("billingCycleEnd").and_then(json_i64);
    let window_minutes = match (cycle_start, cycle_end) {
        (Some(start), Some(end)) if end > start => Some((end - start) / 60_000),
        _ => None,
    };

    let mut windows = Vec::new();
    if let Some(window) = map_cursor_window(
        "cursor_models",
        plan_usage.get("autoPercentUsed").and_then(Value::as_f64),
        window_minutes,
        cycle_end,
    ) {
        windows.push(window);
    }
    if let Some(window) = map_cursor_window(
        "other_models",
        plan_usage.get("apiPercentUsed").and_then(Value::as_f64),
        window_minutes,
        cycle_end,
    ) {
        windows.push(window);
    }
    if windows.is_empty()
        && let Some(window) = map_cursor_window(
            "monthly",
            plan_usage.get("totalPercentUsed").and_then(Value::as_f64),
            window_minutes,
            cycle_end,
        )
    {
        windows.push(window);
    }

    let plan_type = plan_info
        .and_then(|value| value.get("planInfo"))
        .and_then(|info| info.get("planName"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_string);

    let remaining = plan_usage.get("remaining").and_then(json_i64);
    let limit = plan_usage.get("limit").and_then(json_i64);
    let credits = match (remaining, limit) {
        (Some(remaining), Some(limit)) if limit > 0 => Some(PlanCredits {
            balance: Some(format!("{:.2}", remaining as f64 / 100.0)),
            unlimited: false,
        }),
        _ => None,
    };

    AgentPlanUsage {
        plan_type,
        windows,
        credits,
    }
}

pub(super) async fn probe_cursor_plan_usage() -> PlanUsageResult {
    let access_token = match load_cursor_access_token().await {
        Ok(token) => token,
        Err(result) => return result,
    };
    let client = match http_client(CURSOR_USAGE_TIMEOUT_SECS) {
        Ok(client) => client,
        Err(result) => return result,
    };

    let period = match cursor_authorized_json(&client, CURSOR_PERIOD_USAGE_URL, &access_token).await
    {
        Ok(value) => value,
        Err(result) => return result,
    };
    let plan_info = cursor_authorized_json(&client, CURSOR_PLAN_INFO_URL, &access_token)
        .await
        .ok();

    PlanUsageResult::Ok {
        usage: map_cursor_plan_usage(&period, plan_info.as_ref()),
    }
}

// ── OpenCode Go: official usage API with the stored Go key ────────────────

pub(super) fn form_escape(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub(super) fn json_string_field<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    })
}

pub(super) fn json_f64(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_i64().map(|number| number as f64))
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

pub(super) fn opencode_auth_candidates(context: &PlanProbeContext) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut push = |path: PathBuf| {
        if !paths.contains(&path) {
            paths.push(path);
        }
    };
    if let Some(path) = metadata::opencode_auth_path_from_env(&context.environment) {
        push(path);
    }
    if let Some(appdata) = env::var_os("APPDATA") {
        push(PathBuf::from(appdata).join("opencode").join("auth.json"));
    }
    paths
}

pub(super) fn opencode_key_from_auth(value: &Value) -> Option<String> {
    let object = value.as_object()?;
    let preferred = [
        "opencode-go",
        "opencodego",
        "opencode",
        "cc-switch-open-code-go",
    ];
    for name in preferred {
        if let Some(key) = object
            .get(name)
            .and_then(|entry| json_string_field(entry, &["key", "apiKey", "api_key", "access"]))
        {
            return Some(key.to_string());
        }
    }
    for (name, entry) in object {
        if !name.to_ascii_lowercase().contains("go") {
            continue;
        }
        if let Some(key) = json_string_field(entry, &["key", "apiKey", "api_key", "access"]) {
            return Some(key.to_string());
        }
    }
    None
}

pub(super) fn opencode_key_from_config(value: &Value) -> Option<String> {
    let providers = value.get("provider")?.as_object()?;
    for (id, provider) in providers {
        let options = provider.get("options")?;
        let base = json_string_field(options, &["baseURL", "base_url", "baseUrl"]);
        let looks_go = id.to_ascii_lowercase().contains("go")
            || base.is_some_and(|url| url.contains("opencode.ai/zen/go"));
        if !looks_go {
            continue;
        }
        if let Some(key) = json_string_field(options, &["apiKey", "api_key"]) {
            return Some(key.to_string());
        }
    }
    None
}

pub(super) async fn load_opencode_go_api_key(context: &PlanProbeContext) -> Option<String> {
    if let Some(key) = context_env(context, "OPENCODE_GO_API_KEY") {
        return Some(key);
    }
    for path in opencode_auth_candidates(context) {
        if let Ok(raw) = tokio::fs::read_to_string(&path).await
            && let Ok(value) = serde_json::from_str::<Value>(&raw)
            && let Some(key) = opencode_key_from_auth(&value)
        {
            return Some(key);
        }
    }
    let config_dir = metadata::opencode_config_dir_from_env(&context.environment)?;
    for name in ["opencode.json", "opencode.jsonc"] {
        let path = config_dir.join(name);
        if let Ok(raw) = tokio::fs::read_to_string(&path).await
            && let Ok(value) = serde_json::from_str::<Value>(&raw)
            && let Some(key) = opencode_key_from_config(&value)
        {
            return Some(key);
        }
    }
    None
}

pub(super) fn parse_resets_at_ms(value: &Value) -> Option<i64> {
    if let Some(number) = json_f64(value) {
        return Some(normalize_epoch_ms(number));
    }
    let text = value.as_str()?;
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|parsed| parsed.timestamp_millis())
}

pub(super) fn opencode_window(
    id: &str,
    window: &Value,
    scale_fractions: bool,
) -> Option<PlanUsageWindow> {
    if !window.is_object() {
        return None;
    }
    let percent = window.get("percent").and_then(json_f64).map(|value| {
        if scale_fractions && value <= 1.0 {
            value * 100.0
        } else {
            value
        }
    });
    Some(PlanUsageWindow {
        id: id.to_string(),
        used_percent: percent,
        window_minutes: None,
        resets_at_ms: window.get("resetsAt").and_then(parse_resets_at_ms),
    })
}

pub(crate) fn map_opencode_go_usage(value: &Value) -> Option<AgentPlanUsage> {
    let nested = value.get("usage").filter(|usage| {
        usage.get("rolling").is_some()
            || usage.get("weekly").is_some()
            || usage.get("monthly").is_some()
    });
    let root = nested.unwrap_or(value);
    let ids = ["rolling", "weekly", "monthly"];
    let percents: Vec<f64> = ids
        .iter()
        .filter_map(|id| {
            root.get(*id)
                .and_then(|window| window.get("percent"))
                .and_then(json_f64)
        })
        .collect();
    if percents.is_empty() {
        return None;
    }
    let scale_fractions = percents.iter().all(|value| *value <= 1.0);
    let windows = ids
        .iter()
        .filter_map(|id| {
            root.get(*id)
                .and_then(|window| opencode_window(id, window, scale_fractions))
        })
        .collect::<Vec<_>>();
    if windows.is_empty() {
        return None;
    }
    Some(AgentPlanUsage {
        plan_type: value
            .get("plan")
            .or_else(|| value.get("planType"))
            .and_then(Value::as_str)
            .map(str::to_string),
        windows,
        credits: None,
    })
}

pub(super) async fn probe_opencode_go_plan_usage(context: &PlanProbeContext) -> PlanUsageResult {
    let Some(api_key) = load_opencode_go_api_key(context).await else {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
    };
    let client = match http_client(OPENCODE_GO_USAGE_TIMEOUT_SECS) {
        Ok(client) => client,
        Err(result) => return result,
    };
    let response = match client
        .get(OPENCODE_GO_USAGE_URL)
        .header("Authorization", format!("Bearer {api_key}"))
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return PlanUsageResult::error(error.to_string()),
    };
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
    }
    if !status.is_success() {
        return PlanUsageResult::error(format!("OpenCode Go usage endpoint returned {status}."));
    }
    match response.json::<Value>().await {
        Ok(value) => match map_opencode_go_usage(&value) {
            Some(usage) => PlanUsageResult::Ok { usage },
            None => PlanUsageResult::error("OpenCode Go usage endpoint returned no windows."),
        },
        Err(error) => PlanUsageResult::error(error.to_string()),
    }
}

// ── Kimi Code: official coding `/usages` with the subscription token ───────

pub(super) struct KimiCredentialFile {
    pub(super) path: PathBuf,
    pub(super) value: Value,
    pub(super) access_token: String,
    pub(super) refresh_token: Option<String>,
    pub(super) expires_at_ms: Option<i64>,
}

pub(super) fn kimi_expires_at_ms(value: &Value) -> Option<i64> {
    let number = value
        .get("expires_at")
        .or_else(|| value.get("expiresAt"))
        .and_then(json_f64)?;
    Some(normalize_epoch_ms(number))
}

pub(super) fn kimi_credentials_from_json(path: PathBuf, raw: &str) -> Option<KimiCredentialFile> {
    let value: Value = serde_json::from_str(raw).ok()?;
    if value.get("_dimo_synthetic").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let access_token = value.get("access_token").and_then(Value::as_str)?.trim();
    if access_token.is_empty() || access_token == "dimo-local-gate" {
        return None;
    }
    Some(KimiCredentialFile {
        path,
        refresh_token: value
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_string),
        expires_at_ms: kimi_expires_at_ms(&value),
        access_token: access_token.to_string(),
        value,
    })
}

pub(super) fn kimi_credential_candidates(context: &PlanProbeContext) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut push = |path: PathBuf| {
        if !paths.contains(&path) {
            paths.push(path);
        }
    };
    if let Some(home) = context_env(context, "KIMI_CODE_HOME") {
        push(
            PathBuf::from(home)
                .join("credentials")
                .join("kimi-code.json"),
        );
    }
    if let Some(home) = dirs::home_dir() {
        push(
            home.join(".kimi-code")
                .join("credentials")
                .join("kimi-code.json"),
        );
        push(
            home.join(".kimi")
                .join("credentials")
                .join("kimi-code.json"),
        );
    }
    paths
}

pub(super) async fn load_kimi_credentials(
    context: &PlanProbeContext,
) -> Option<KimiCredentialFile> {
    for path in kimi_credential_candidates(context) {
        if let Ok(raw) = tokio::fs::read_to_string(&path).await
            && let Some(credentials) = kimi_credentials_from_json(path, &raw)
        {
            return Some(credentials);
        }
    }
    None
}

pub(super) fn kimi_coding_base(context: &PlanProbeContext) -> String {
    let hinted = context_env(context, "KIMI_CODE_BASE_URL")
        .or_else(|| context_env(context, "KIMI_BASE_URL"));
    match hinted.as_deref() {
        Some(url) if url.contains("api.kimi.ai") => KIMI_CODING_BASE_GLOBAL.to_string(),
        _ => KIMI_CODING_BASE_CN.to_string(),
    }
}

pub(super) fn kimi_window_minutes(window: &Value) -> Option<i64> {
    let duration = window.get("duration").and_then(json_f64)? as i64;
    let unit = window
        .get("timeUnit")
        .and_then(Value::as_str)
        .unwrap_or("TIME_UNIT_MINUTE");
    let minutes = match unit {
        "TIME_UNIT_SECOND" => duration.div_euclid(60),
        "TIME_UNIT_HOUR" => duration.saturating_mul(60),
        "TIME_UNIT_DAY" => duration.saturating_mul(24 * 60),
        _ => duration,
    };
    (minutes > 0).then_some(minutes)
}

pub(super) fn kimi_used_percent(limit: f64, remaining: f64) -> Option<f64> {
    if limit <= 0.0 {
        return None;
    }
    let used = (limit - remaining).clamp(0.0, limit);
    Some(used / limit * 100.0)
}

pub(super) fn kimi_quota_window(
    id: &str,
    detail: &Value,
    window_minutes: Option<i64>,
) -> Option<PlanUsageWindow> {
    let limit = detail.get("limit").and_then(json_f64)?;
    let remaining = detail.get("remaining").and_then(json_f64).unwrap_or(0.0);
    Some(PlanUsageWindow {
        id: id.to_string(),
        used_percent: kimi_used_percent(limit, remaining),
        window_minutes,
        resets_at_ms: detail.get("resetTime").and_then(parse_resets_at_ms),
    })
}

pub(crate) fn map_kimi_usage(value: &Value) -> Option<AgentPlanUsage> {
    let mut windows = Vec::new();
    if let Some(limits) = value.get("limits").and_then(Value::as_array) {
        for (index, limit) in limits.iter().enumerate() {
            let detail = limit.get("detail").unwrap_or(limit);
            let minutes = limit.get("window").and_then(kimi_window_minutes);
            if let Some(window) = kimi_quota_window(&format!("kimi_limit_{index}"), detail, minutes)
            {
                windows.push(window);
            }
        }
    }
    if windows.is_empty()
        && let Some(usage) = value.get("usage")
        && let Some(window) = kimi_quota_window("primary", usage, None)
    {
        windows.push(window);
    }
    if windows.is_empty() {
        return None;
    }
    let plan_type = value
        .get("user")
        .and_then(|user| user.get("membership"))
        .and_then(|membership| membership.get("level"))
        .and_then(Value::as_str)
        .map(|level| level.trim_start_matches("LEVEL_").to_ascii_lowercase());
    Some(AgentPlanUsage {
        plan_type,
        windows,
        credits: None,
    })
}

pub(super) async fn refresh_kimi_credentials(
    client: &reqwest::Client,
    credentials: &mut KimiCredentialFile,
) -> Result<(), PlanUsageResult> {
    let Some(refresh_token) = credentials.refresh_token.clone() else {
        return Err(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::TokenExpired,
        ));
    };
    let body = format!(
        "client_id={}&grant_type=refresh_token&refresh_token={}",
        form_escape(KIMI_OAUTH_CLIENT_ID),
        form_escape(&refresh_token)
    );
    let response = client
        .post(KIMI_TOKEN_URL)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|error| PlanUsageResult::error(error.to_string()))?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(PlanUsageResult::unavailable(
            PlanUsageUnavailableReason::TokenExpired,
        ));
    }
    if !status.is_success() {
        return Err(PlanUsageResult::error(format!(
            "Kimi token endpoint returned {status}."
        )));
    }
    let value = response
        .json::<Value>()
        .await
        .map_err(|error| PlanUsageResult::error(error.to_string()))?;
    let access_token = value
        .get("access_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| PlanUsageResult::error("Kimi token endpoint returned no access token."))?
        .to_string();
    if let Some(object) = credentials.value.as_object_mut() {
        object.insert(
            "access_token".to_string(),
            Value::String(access_token.clone()),
        );
        if let Some(refresh) = value.get("refresh_token").and_then(Value::as_str) {
            object.insert(
                "refresh_token".to_string(),
                Value::String(refresh.to_string()),
            );
            credentials.refresh_token = Some(refresh.to_string());
        }
        if let Some(expires_in) = value.get("expires_in").and_then(json_f64) {
            let expires_at = chrono::Utc::now().timestamp() as f64 + expires_in;
            object.insert("expires_at".to_string(), Value::from(expires_at));
            credentials.expires_at_ms = Some(normalize_epoch_ms(expires_at));
        }
    }
    credentials.access_token = access_token;
    if let Ok(raw) = serde_json::to_string_pretty(&credentials.value) {
        let _ = tokio::fs::write(&credentials.path, raw).await;
    }
    Ok(())
}

pub(super) async fn probe_kimi_plan_usage(context: &PlanProbeContext) -> PlanUsageResult {
    let Some(mut credentials) = load_kimi_credentials(context).await else {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::NotLoggedIn);
    };
    let client = match http_client(KIMI_USAGE_TIMEOUT_SECS) {
        Ok(client) => client,
        Err(result) => return result,
    };
    let now_ms = chrono::Utc::now().timestamp_millis();
    if is_token_expired(credentials.expires_at_ms, now_ms + 5 * 60 * 1000)
        && let Err(result) = refresh_kimi_credentials(&client, &mut credentials).await
    {
        return result;
    }
    let url = format!("{}/usages", kimi_coding_base(context));
    let response = match client
        .get(url)
        .header(
            "Authorization",
            format!("Bearer {}", credentials.access_token),
        )
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return PlanUsageResult::error(error.to_string()),
    };
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return PlanUsageResult::unavailable(PlanUsageUnavailableReason::TokenExpired);
    }
    if !status.is_success() {
        return PlanUsageResult::error(format!("Kimi usage endpoint returned {status}."));
    }
    match response.json::<Value>().await {
        Ok(value) => match map_kimi_usage(&value) {
            Some(usage) => PlanUsageResult::Ok { usage },
            None => PlanUsageResult::error("Kimi usage endpoint returned no quota."),
        },
        Err(error) => PlanUsageResult::error(error.to_string()),
    }
}
