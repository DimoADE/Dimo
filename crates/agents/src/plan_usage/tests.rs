use super::*;

#[test]
fn codex_rate_limits_prefer_by_limit_id_snapshot() {
    let result = json!({
        "rateLimits": { "planType": "plus", "primary": { "usedPercent": 10.0 } },
        "rateLimitsByLimitId": {
            "codex": {
                "planType": "pro",
                "primary": {
                    "usedPercent": 42.5,
                    "windowDurationMins": 300,
                    "resetsAt": 1_760_000_000
                },
                "secondary": {
                    "usedPercent": 12.0,
                    "windowDurationMins": 10_080,
                    "resetsAt": 1_760_000_000_000_i64
                },
                "credits": { "hasCredits": true, "unlimited": false, "balance": "12.50" }
            }
        }
    });

    let usage = map_codex_rate_limits(&result).expect("snapshot expected");
    assert_eq!(usage.plan_type.as_deref(), Some("pro"));
    assert_eq!(usage.windows.len(), 2);
    assert_eq!(usage.windows[0].id, "primary");
    assert_eq!(usage.windows[0].used_percent, Some(42.5));
    assert_eq!(usage.windows[0].window_minutes, Some(300));
    // Seconds-resolution reset normalized to ms.
    assert_eq!(usage.windows[0].resets_at_ms, Some(1_760_000_000_000));
    // Millisecond-resolution reset preserved as-is.
    assert_eq!(usage.windows[1].resets_at_ms, Some(1_760_000_000_000));
    let credits = usage.credits.expect("credits expected");
    assert_eq!(credits.balance.as_deref(), Some("12.50"));
    assert!(!credits.unlimited);
}

#[test]
fn codex_rate_limits_fall_back_to_top_level_snapshot() {
    let result = json!({
        "rateLimits": {
            "planType": "plus",
            "primary": { "usedPercent": 55.0 }
        }
    });

    let usage = map_codex_rate_limits(&result).expect("snapshot expected");
    assert_eq!(usage.plan_type.as_deref(), Some("plus"));
    assert_eq!(usage.windows.len(), 1);
    assert!(usage.credits.is_none());
}

#[test]
fn codex_rate_limits_missing_snapshot_returns_none() {
    assert!(map_codex_rate_limits(&json!({})).is_none());
    assert!(map_codex_rate_limits(&json!({ "rateLimits": null })).is_none());
}

#[test]
fn claude_usage_maps_windows_and_skips_null() {
    let value = json!({
        "five_hour": { "utilization": 34.0, "resets_at": "2026-07-07T12:00:00Z" },
        "seven_day": { "utilization": 61.5, "resets_at": "2026-07-10T00:00:00+00:00" },
        "seven_day_opus": null,
        "seven_day_sonnet": { "utilization": 5.0, "resets_at": "2026-07-10T00:00:00Z" },
        "extra_usage": { "is_enabled": false, "monthly_limit": null, "used_credits": null, "utilization": null }
    });

    let usage = map_claude_usage(&value, Some("max".to_string()));
    assert_eq!(usage.plan_type.as_deref(), Some("Max"));
    let ids: Vec<&str> = usage.windows.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, vec!["five_hour", "seven_day", "seven_day_sonnet"]);
    assert_eq!(usage.windows[0].used_percent, Some(34.0));
    assert!(usage.windows[0].resets_at_ms.is_some());
    assert!(usage.credits.is_none());
}

#[test]
fn claude_usage_includes_enabled_extra_usage_window() {
    let value = json!({
        "five_hour": { "utilization": 10.0, "resets_at": "2026-07-07T12:00:00Z" },
        "extra_usage": { "is_enabled": true, "monthly_limit": 50, "used_credits": 20, "utilization": 40.0 }
    });

    let usage = map_claude_usage(&value, None);
    let extra = usage
        .windows
        .iter()
        .find(|window| window.id == "extra_usage")
        .expect("extra usage window expected");
    assert_eq!(extra.used_percent, Some(40.0));
    assert!(usage.plan_type.is_none());
}

#[test]
fn claude_credentials_parse_and_expiry() {
    let raw = r#"{
        "claudeAiOauth": {
            "accessToken": "sk-ant-oat01-abc",
            "refreshToken": "sk-ant-ort01-def",
            "expiresAt": 1751900000000,
            "subscriptionType": "max"
        }
    }"#;

    let credentials = parse_claude_credentials_json(raw).expect("credentials expected");
    assert_eq!(credentials.access_token, "sk-ant-oat01-abc");
    assert_eq!(credentials.subscription_type.as_deref(), Some("max"));
    assert!(is_token_expired(
        credentials.expires_at_ms,
        1_751_900_000_001
    ));
    assert!(!is_token_expired(
        credentials.expires_at_ms,
        1_751_899_999_999
    ));
    assert!(!is_token_expired(None, i64::MAX));
}

#[test]
fn claude_credentials_reject_missing_or_empty_token() {
    assert!(parse_claude_credentials_json("{}").is_none());
    assert!(parse_claude_credentials_json(r#"{"claudeAiOauth":{"accessToken":""}}"#).is_none());
    assert!(parse_claude_credentials_json("not json").is_none());
}

#[test]
fn grok_session_credentials_prefer_oidc_jwt() {
    let raw = r#"{
        "https://auth.x.ai::client": {
            "key": "eyJhbGciOiJub25lIn0.eyJleHAiOjE3ODcwNDE1MDYsInRpZXIiOjV9.sig",
            "auth_mode": "oidc",
            "refresh_token": "refresh-1",
            "oidc_client_id": "client",
            "user_id": "user-1",
            "email": "user@example.com",
            "expires_at": "2026-08-18T08:25:06.366514Z"
        }
    }"#;
    let credentials = parse_grok_session_credentials(raw).expect("credentials");
    assert!(credentials.access_token.starts_with("eyJ"));
    assert_eq!(credentials.refresh_token.as_deref(), Some("refresh-1"));
    assert_eq!(credentials.client_id.as_deref(), Some("client"));
    assert_eq!(credentials.user_id.as_deref(), Some("user-1"));
    assert_eq!(credentials.email.as_deref(), Some("user@example.com"));
    assert!(credentials.expires_at_ms.is_some());
}

#[test]
fn grok_session_credentials_reject_empty_store() {
    assert!(parse_grok_session_credentials("{}").is_none());
    assert!(parse_grok_session_credentials(r#"{"x":{"key":""}}"#).is_none());
    assert!(parse_grok_session_credentials("not json").is_none());
}

#[test]
fn grok_usage_maps_weekly_subscription_period() {
    let settings = json!({ "subscription_tier_display": "SuperGrok Heavy" });
    let billing = json!({
        "config": {
            "currentPeriod": {
                "type": "USAGE_PERIOD_TYPE_WEEKLY",
                "start": "2026-08-28T13:59:50.639993+00:00",
                "end": "2026-09-04T13:59:50.639993+00:00"
            },
            "creditUsagePercent": 100.0,
            "onDemandCap": { "val": 0 },
            "onDemandUsed": { "val": 0 },
            "prepaidBalance": { "val": 0 },
            "billingPeriodStart": "2026-08-28T13:59:50.639993+00:00",
            "billingPeriodEnd": "2026-09-04T13:59:50.639993+00:00"
        }
    });
    let usage = map_grok_plan_usage(&settings, &billing);
    assert_eq!(usage.plan_type.as_deref(), Some("SuperGrok Heavy"));
    assert_eq!(usage.windows.len(), 1);
    assert_eq!(usage.windows[0].id, "weekly");
    assert_eq!(usage.windows[0].used_percent, Some(100.0));
    assert_eq!(usage.windows[0].window_minutes, Some(10_080));
    assert!(usage.windows[0].resets_at_ms.is_some());
    assert!(usage.credits.is_none());
}

#[test]
fn grok_usage_maps_monthly_period_and_on_demand_remainder() {
    let settings = json!({ "subscription_tier_display": "SuperGrok" });
    let billing = json!({
        "config": {
            "currentPeriod": {
                "type": "USAGE_PERIOD_TYPE_MONTHLY",
                "start": "2026-08-01T00:00:00Z",
                "end": "2026-09-01T00:00:00Z"
            },
            "creditUsagePercent": 25.0,
            "onDemandCap": { "val": 25 },
            "onDemandUsed": { "val": 10 }
        }
    });
    let usage = map_grok_plan_usage(&settings, &billing);
    assert_eq!(usage.windows.len(), 1);
    assert_eq!(usage.windows[0].id, "monthly");
    assert_eq!(usage.windows[0].used_percent, Some(25.0));
    assert_eq!(usage.windows[0].window_minutes, Some(44_640));
    assert_eq!(usage.credits.unwrap().balance.as_deref(), Some("15.00"));
}

#[test]
fn grok_usage_prefers_prepaid_balance_and_falls_back_to_duration_label() {
    let settings = json!({});
    let billing = json!({
        "config": {
            "creditUsagePercent": 12.5,
            "prepaidBalance": { "val": 40 },
            "onDemandCap": { "val": 25 },
            "onDemandUsed": { "val": 10 }
        }
    });
    let usage = map_grok_plan_usage(&settings, &billing);
    assert!(usage.plan_type.is_none());
    assert_eq!(usage.windows[0].id, "plan_period");
    assert_eq!(usage.windows[0].window_minutes, None);
    assert_eq!(usage.credits.unwrap().balance.as_deref(), Some("40.00"));
}

#[test]
fn grok_usage_keeps_weekly_window_when_credits_percent_is_omitted() {
    let settings = json!({ "subscription_tier_display": "SuperGrok Heavy" });
    let billing = json!({
        "config": {
            "currentPeriod": {
                "type": "USAGE_PERIOD_TYPE_WEEKLY",
                "start": "2026-09-04T13:59:50.639993+00:00",
                "end": "2026-09-11T13:59:50.639993+00:00"
            },
            "onDemandCap": { "val": 0 },
            "onDemandUsed": { "val": 0 },
            "isUnifiedBillingUser": true,
            "prepaidBalance": { "val": 0 },
            "billingPeriodStart": "2026-09-04T13:59:50.639993+00:00",
            "billingPeriodEnd": "2026-09-11T13:59:50.639993+00:00"
        }
    });
    let usage = map_grok_plan_usage(&settings, &billing);
    assert_eq!(usage.windows.len(), 1);
    assert_eq!(usage.windows[0].id, "weekly");
    assert_eq!(usage.windows[0].used_percent, None);
    assert_eq!(usage.windows[0].window_minutes, Some(10_080));
    assert!(usage.windows[0].resets_at_ms.is_some());
}

#[test]
fn grok_usage_reads_product_percent_when_overall_percent_is_absent() {
    let settings = json!({ "subscription_tier_display": "SuperGrok" });
    let billing = json!({
        "config": {
            "currentPeriod": {
                "type": "USAGE_PERIOD_TYPE_WEEKLY",
                "start": "2026-06-01T00:00:00Z",
                "end": "2026-06-08T00:00:00Z"
            },
            "productUsage": [
                { "product": "PRODUCT_GROK", "usagePercent": 10.0 },
                { "product": "PRODUCT_GROK_BUILD", "usagePercent": 61.2 }
            ]
        }
    });
    let usage = map_grok_plan_usage(&settings, &billing);
    assert_eq!(usage.windows.len(), 1);
    assert_eq!(usage.windows[0].id, "weekly");
    assert_eq!(usage.windows[0].used_percent, Some(61.2));
}

#[test]
fn grok_usage_ignores_chat_free_tier_when_coding_window_exists() {
    let settings = json!({ "subscription_tier_display": "Free" });
    let billing = json!({
        "config": {
            "currentPeriod": {
                "type": "USAGE_PERIOD_TYPE_WEEKLY",
                "start": "2026-09-04T13:59:50.639993+00:00",
                "end": "2026-09-11T13:59:50.639993+00:00"
            }
        }
    });
    let usage = map_grok_plan_usage(&settings, &billing);
    assert!(usage.plan_type.is_none());
    assert_eq!(usage.windows.len(), 1);
    assert_eq!(usage.windows[0].id, "weekly");
}

#[test]
fn grok_usage_reads_heavy_from_jwt_when_settings_report_free() {
    let settings = json!({ "subscription_tier_display": "Free" });
    let billing = json!({
        "config": {
            "currentPeriod": {
                "type": "USAGE_PERIOD_TYPE_WEEKLY",
                "start": "2026-09-04T13:59:50.639993+00:00",
                "end": "2026-09-11T13:59:50.639993+00:00"
            }
        }
    });
    let token = "eyJhbGciOiJub25lIn0.eyJleHAiOjE3ODcwNDE1MDYsInRpZXIiOjV9.sig";
    let usage = map_grok_plan_usage_for(&settings, &billing, Some(token));
    assert_eq!(usage.plan_type.as_deref(), Some("SuperGrok Heavy"));
    assert_eq!(usage.windows[0].id, "weekly");
}

#[test]
fn grok_usage_skips_payg_month_without_a_usable_limit() {
    let settings = json!({ "subscription_tier_display": "SuperGrok Heavy" });
    let billing = json!({
        "config": {
            "monthlyLimit": { "val": 0 },
            "used": { "val": 157 },
            "onDemandCap": { "val": 0 },
            "billingPeriodStart": "2026-09-01T00:00:00+00:00",
            "billingPeriodEnd": "2026-10-01T00:00:00+00:00"
        }
    });
    let usage = map_grok_plan_usage(&settings, &billing);
    assert!(usage.windows.is_empty());
}

#[test]
fn cursor_usage_maps_official_pools_and_plan() {
    let period = json!({
        "billingCycleStart": "1786771054000",
        "billingCycleEnd": "1789449454000",
        "planUsage": {
            "remaining": 32000,
            "limit": 40000,
            "autoPercentUsed": 12.5,
            "apiPercentUsed": 40.0,
            "totalPercentUsed": 20.0
        }
    });
    let plan_info = json!({
        "planInfo": { "planName": "Ultra", "includedAmountCents": 40000 }
    });
    let usage = map_cursor_plan_usage(&period, Some(&plan_info));
    assert_eq!(usage.plan_type.as_deref(), Some("Ultra"));
    assert_eq!(usage.windows.len(), 2);
    assert_eq!(usage.windows[0].id, "cursor_models");
    assert_eq!(usage.windows[0].used_percent, Some(12.5));
    assert_eq!(usage.windows[1].id, "other_models");
    assert_eq!(usage.windows[1].used_percent, Some(40.0));
    assert_eq!(usage.credits.unwrap().balance.as_deref(), Some("320.00"));
}

#[test]
fn cursor_usage_falls_back_to_total_percent() {
    let period = json!({
        "billingCycleEnd": 1_789_449_454_000_i64,
        "planUsage": { "totalPercentUsed": 8.0 }
    });
    let usage = map_cursor_plan_usage(&period, None);
    assert_eq!(usage.windows.len(), 1);
    assert_eq!(usage.windows[0].id, "monthly");
    assert_eq!(usage.windows[0].used_percent, Some(8.0));
    assert!(usage.plan_type.is_none());
}

#[test]
fn opencode_go_usage_maps_percent_windows() {
    let value = json!({
        "usage": {
            "rolling": { "status": "ok", "percent": 12.0, "resetsAt": "2026-10-20T12:00:00Z" },
            "weekly": { "status": "ok", "percent": 40, "resetsAt": 1_761_000_000_000_i64 },
            "monthly": { "status": "ok", "percent": 0.5 }
        }
    });
    let usage = map_opencode_go_usage(&value).expect("windows");
    assert_eq!(usage.windows.len(), 3);
    assert_eq!(usage.windows[0].id, "rolling");
    assert_eq!(usage.windows[0].used_percent, Some(12.0));
    assert!(usage.windows[0].resets_at_ms.is_some());
    assert_eq!(usage.windows[1].used_percent, Some(40.0));
    assert_eq!(usage.windows[2].used_percent, Some(0.5));
}

#[test]
fn opencode_go_usage_scales_fractional_percents() {
    let value = json!({
        "rolling": { "percent": 0.12 },
        "weekly": { "percent": 1.0 },
        "monthly": { "percent": 0.0 }
    });
    let usage = map_opencode_go_usage(&value).expect("windows");
    assert_eq!(usage.windows[0].used_percent, Some(12.0));
    assert_eq!(usage.windows[1].used_percent, Some(100.0));
    assert_eq!(usage.windows[2].used_percent, Some(0.0));
}

#[test]
fn kimi_usage_maps_limit_windows_and_membership() {
    let value = json!({
        "usage": { "limit": "100", "remaining": "74", "resetTime": "2026-02-11T17:32:50.757941Z" },
        "limits": [{
            "window": { "duration": 300, "timeUnit": "TIME_UNIT_MINUTE" },
            "detail": { "limit": "100", "remaining": "85", "resetTime": "2026-02-07T12:32:50Z" }
        }],
        "user": { "membership": { "level": "LEVEL_INTERMEDIATE" } }
    });
    let usage = map_kimi_usage(&value).expect("quota");
    assert_eq!(usage.plan_type.as_deref(), Some("intermediate"));
    assert_eq!(usage.windows.len(), 1);
    assert_eq!(usage.windows[0].window_minutes, Some(300));
    assert_eq!(usage.windows[0].used_percent, Some(15.0));
}

#[test]
fn kimi_credentials_skip_the_local_gate_token() {
    let path = PathBuf::from("kimi-code.json");
    assert!(
        kimi_credentials_from_json(
            path.clone(),
            r#"{"access_token":"dimo-local-gate","_dimo_synthetic":true}"#
        )
        .is_none()
    );
    let credentials = kimi_credentials_from_json(
        path,
        r#"{"access_token":"live","refresh_token":"refresh","expires_at":1769861835.0}"#,
    )
    .expect("credentials");
    assert_eq!(credentials.access_token, "live");
    assert_eq!(credentials.refresh_token.as_deref(), Some("refresh"));
    assert!(credentials.expires_at_ms.unwrap() > 1_000_000_000_000);
}

#[test]
fn unsupported_agents_report_unavailable() {
    let agent_id = AgentId::parse("gemini").expect("valid agent id");
    let result = tokio_test_block_on(probe_plan_usage(&agent_id));
    assert_eq!(
        result,
        PlanUsageResult::Unavailable {
            reason: PlanUsageUnavailableReason::UnsupportedAgent
        }
    );
}

#[test]
fn fresh_plan_usage_cache_short_circuits_probe_until_ttl_expires() {
    let agent_id = AgentId::parse("test_plan_usage_cache_agent").expect("valid agent id");
    let expected = AgentPlanUsage {
        plan_type: Some("pro".into()),
        windows: vec![PlanUsageWindow {
            id: "primary".into(),
            used_percent: Some(42.0),
            window_minutes: Some(300),
            resets_at_ms: None,
        }],
        credits: None,
    };

    {
        let mut cache = plan_usage_cache().lock().expect("lock");
        cache.insert(
            agent_id.clone(),
            CachedPlanUsage {
                usage: expected.clone(),
                cached_at: std::time::Instant::now(),
            },
        );
    }

    let fresh = tokio_test_block_on(probe_plan_usage(&agent_id));
    assert_eq!(fresh, PlanUsageResult::Ok { usage: expected });

    // Simulate expired cache entry: probe should fall through to UnsupportedAgent
    // while `cached_plan_usage` still retains the last known snapshot.
    {
        let mut cache = plan_usage_cache().lock().expect("lock");
        if let Some(entry) = cache.get_mut(&agent_id) {
            entry.cached_at = std::time::Instant::now()
                .checked_sub(PLAN_USAGE_CACHE_TTL + Duration::from_secs(1))
                .unwrap_or(entry.cached_at);
        }
    }
    assert!(cached_plan_usage(&agent_id).is_some());
    let stale = tokio_test_block_on(probe_plan_usage(&agent_id));
    assert_eq!(
        stale,
        PlanUsageResult::Unavailable {
            reason: PlanUsageUnavailableReason::UnsupportedAgent
        }
    );

    let mut cache = plan_usage_cache().lock().expect("lock");
    cache.remove(&agent_id);
}

fn tokio_test_block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(future)
}
