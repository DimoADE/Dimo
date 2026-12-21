use super::*;

pub async fn dispatch(
    service: &BrowserService,
    plugin_id: &str,
    operation: &str,
    input: Value,
) -> Result<Value, BrowserHostError> {
    service.claim(plugin_id)?;
    match operation {
        "capabilities" => serde_json::to_value(service.capabilities())
            .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string())),
        "settings.get" => serde_json::to_value(service.settings())
            .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string())),
        "settings.set" => {
            let current = service.settings();
            let mut merged = serde_json::to_value(&current)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))?;
            if let (Some(base), Some(patch)) = (merged.as_object_mut(), input.as_object()) {
                for (k, v) in patch {
                    base.insert(k.clone(), v.clone());
                }
            }
            let next: BrowserSettings = serde_json::from_value(merged)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))?;
            let saved = service.apply_settings(next);
            serde_json::to_value(saved)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))
        }
        "policy.setRules" => {
            let rules: Vec<HostRule> = input
                .get("rules")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))?
                .unwrap_or_default();
            let mut settings = service.settings();
            settings.host_rules = rules;
            service.apply_settings(settings);
            serde_json::to_value(service.policy.status())
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))
        }
        "profile.list" => {
            let settings = service.settings();
            Ok(json!({
                "profiles": settings.profiles,
                "newTabProfile": settings.new_tab_profile,
            }))
        }
        "profile.create" => {
            let label = required_string(&input, "label")?;
            let mut settings = service.settings();
            let base_slug = slugify_profile_id(
                input
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or(label.as_str()),
            );
            let mut candidate = base_slug.clone();
            let mut seq = 2usize;
            while settings.profiles.iter().any(|p| p.id == candidate) {
                candidate = format!("{base_slug}-{seq}");
                seq += 1;
            }
            let record = BrowserProfileRecord {
                id: candidate,
                label,
            };
            settings.profiles.push(record.clone());
            service.apply_settings(settings);
            serde_json::to_value(record)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))
        }
        "profile.clear" => {
            let profile_id = required_string(&input, "profileId")?;
            let removed_tabs: Vec<(String, Arc<tokio::sync::Mutex<()>>)> = {
                let mut tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
                let ids: Vec<String> = tabs
                    .values()
                    .filter(|record| record.tab.profile_id == profile_id)
                    .map(|record| record.tab.tab_id.clone())
                    .collect();
                ids.into_iter()
                    .filter_map(|id| tabs.remove(&id).map(|record| (id, record.surface_lock)))
                    .collect()
            };
            for (tab_id, surface_lock) in removed_tabs {
                let _guard = surface_lock.lock().await;
                let _ = service.native.close(&tab_id).await;
            }
            service.native.clear_profile(&profile_id).await?;
            Ok(json!({ "cleared": true, "profileId": profile_id }))
        }
        "profile.remove" => {
            let profile_id = required_string(&input, "profileId")?;
            if profile_id == "default" {
                return Err(BrowserHostError::new(
                    "browser_invalid",
                    "the default profile cannot be removed",
                ));
            }
            let removed_tabs: Vec<(String, Arc<tokio::sync::Mutex<()>>)> = {
                let mut tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
                let ids: Vec<String> = tabs
                    .values()
                    .filter(|record| record.tab.profile_id == profile_id)
                    .map(|record| record.tab.tab_id.clone())
                    .collect();
                ids.into_iter()
                    .filter_map(|id| tabs.remove(&id).map(|record| (id, record.surface_lock)))
                    .collect()
            };
            for (tab_id, surface_lock) in removed_tabs {
                let _guard = surface_lock.lock().await;
                let _ = service.native.close(&tab_id).await;
            }
            let mut settings = service.settings();
            settings.profiles.retain(|p| p.id != profile_id);
            let saved = service.apply_settings(settings);
            service.native.remove_profile(&profile_id).await?;
            let _ = service.userdata.remove_profile_data(&profile_id);
            Ok(json!({
                "removed": true,
                "profileId": profile_id,
                "profiles": saved.profiles,
                "newTabProfile": saved.new_tab_profile,
            }))
        }
        "tab.create" => {
            let url = input.get("url").and_then(Value::as_str);
            let profile_id = input.get("profileId").and_then(Value::as_str);
            let bounds = match input.get("bounds") {
                None => BrowserBounds::default(),
                Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
                    BrowserHostError::new("browser_invalid", format!("bounds: {error}"))
                })?,
            };
            let grant = input
                .get("grant")
                .and_then(Value::as_str)
                .and_then(|value| serde_json::from_value(Value::String(value.to_string())).ok());
            let open_in_ui = input
                .get("openInUi")
                .and_then(Value::as_bool)
                .unwrap_or(!bounds.visible || bounds.width < 32.0 || bounds.height < 32.0);
            let wait_for_load = input
                .get("waitForLoad")
                .and_then(Value::as_bool)
                .unwrap_or(open_in_ui);
            let project_id = input
                .get("projectId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            let conversation_id = input
                .get("conversationId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            let tab = service.create_tab(url, profile_id, bounds, grant).await?;
            if project_id.is_some() {
                service.set_tab_project_id(&tab.tab_id, project_id.clone());
            }
            if open_in_ui {
                let mut event = json!({
                    "kind": "tab.open",
                    "url": tab.url,
                    "tabId": tab.tab_id,
                });
                if let Some(pid) = project_id {
                    event["projectId"] = json!(pid);
                }
                if let Some(cid) = conversation_id {
                    event["conversationId"] = json!(cid);
                }
                service.native.notify(event);
            }
            if wait_for_load && tab.url != "about:blank" {
                service
                    .wait_for_tab_settle(&tab.tab_id, Duration::from_millis(3500))
                    .await;
            }
            let final_tab = service.tab(&tab.tab_id).unwrap_or(tab);
            serde_json::to_value(final_tab)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))
        }
        "tab.close" => {
            let tab_id = required_string(&input, "tabId")?;
            let removed = {
                let mut tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
                tabs.remove(&tab_id)
            };
            let _guard = if let Some(record) = removed.as_ref() {
                Some(record.surface_lock.lock().await)
            } else {
                None
            };
            service.native.close(&tab_id).await?;
            service.native.notify(json!({
                "kind": "tab.closed",
                "tabId": tab_id,
            }));
            Ok(json!({ "ok": true, "tabId": tab_id }))
        }
        "tab.list" => {
            let tabs: Vec<BrowserTab> = {
                let guard = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
                guard.values().map(|record| record.tab.clone()).collect()
            };
            Ok(json!({ "tabs": tabs }))
        }
        "tab.navigate" => {
            let tab_id = service.resolve_tab_id(input.get("tabId").and_then(Value::as_str))?;
            let url = required_string(&input, "url")?;
            let parsed = Url::parse(&url)
                .map_err(|error| BrowserHostError::new("browser_bad_address", error.to_string()))?;
            if !policy::navigation_allowed(&parsed) {
                return Err(BrowserHostError::new(
                    "browser_bad_address",
                    "this address cannot load in a tab",
                ));
            }
            service.enforce_url_policy(&parsed)?;
            let surface_lock = service.surface_lock(&tab_id)?;
            {
                let _guard = surface_lock.lock().await;
                let _ = service.tab(&tab_id)?;
                service.native.navigate(&tab_id, &url).await?;
            }
            {
                let mut tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(record) = tabs.get_mut(&tab_id) {
                    let next_origin = origin_of(&parsed);
                    if record.tab.origin.as_deref() != next_origin.as_deref() {
                        record.tab.origin = next_origin;
                        BrowserService::apply_grant(&mut record.tab, record.share_level);
                    }
                    record.tab.url = url;
                    record.tab.loading = parsed.as_str() != "about:blank";
                    record.console.clear();
                    record.nav_epoch = record.nav_epoch.saturating_add(1);
                }
            }
            let wait_for_load = input
                .get("waitForLoad")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if wait_for_load && parsed.as_str() != "about:blank" {
                service
                    .wait_for_tab_settle(&tab_id, Duration::from_millis(3500))
                    .await;
            }
            serde_json::to_value(service.tab(&tab_id)?)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))
        }
        "tab.back" => {
            let tab_id = required_string(&input, "tabId")?;
            let _ = service.tab(&tab_id)?;
            service.native.go_back(&tab_id).await?;
            Ok(json!({ "ok": true }))
        }
        "tab.forward" => {
            let tab_id = required_string(&input, "tabId")?;
            let _ = service.tab(&tab_id)?;
            service.native.go_forward(&tab_id).await?;
            Ok(json!({ "ok": true }))
        }
        "tab.reload" => {
            let tab_id = required_string(&input, "tabId")?;
            let _ = service.tab(&tab_id)?;
            {
                let mut tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(record) = tabs.get_mut(&tab_id) {
                    record.console.clear();
                }
            }
            if input.get("ignoreCache").and_then(Value::as_bool) == Some(true) {
                service.native.hard_reload(&tab_id).await?;
            } else {
                service.native.reload(&tab_id).await?;
            }
            Ok(json!({ "ok": true }))
        }
        "tab.display" => {
            let tab_id = required_string(&input, "tabId")?;
            service.tab(&tab_id)?;
            service
                .native
                .set_display(&tab_id, input["display"].clone())
                .await?;
            Ok(json!({ "ok": true }))
        }
        "download.control" => {
            let tab_id = required_string(&input, "tabId")?;
            let id = required_string(&input, "id")?;
            let action = required_string(&input, "action")?;
            service.tab(&tab_id)?;
            service
                .native
                .control_download(&tab_id, &id, &action)
                .await?;
            Ok(json!({ "ok": true }))
        }
        "tab.stop" => {
            let tab_id = required_string(&input, "tabId")?;
            let _ = service.tab(&tab_id)?;
            service.native.stop(&tab_id).await?;
            Ok(json!({ "ok": true }))
        }
        "tab.find" => {
            let tab_id = required_string(&input, "tabId")?;
            let query = input
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let forward = input
                .get("forward")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let _ = service.tab(&tab_id)?;
            let found = service.native.find(&tab_id, &query, forward).await?;
            Ok(json!({ "found": found }))
        }
        "tab.zoom" => {
            let tab_id = required_string(&input, "tabId")?;
            let factor = input
                .get("factor")
                .and_then(Value::as_f64)
                .filter(|value| *value > 0.0)
                .ok_or_else(|| BrowserHostError::new("browser_invalid", "factor is required"))?;
            let _ = service.tab(&tab_id)?;
            service.native.set_zoom(&tab_id, factor).await?;
            Ok(json!({ "ok": true, "factor": factor }))
        }
        "surface.freeze" => {
            let tab_id = required_string(&input, "tabId")?;
            let _ = service.tab(&tab_id)?;
            match service.native.freeze_frame(&tab_id).await? {
                Some(frame) => serde_json::to_value(frame)
                    .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string())),
                None => Ok(json!({ "mime": null, "data": null })),
            }
        }
        "tab.devtools" => {
            if !service.settings().devtools {
                return Err(BrowserHostError::new(
                    "browser_devtools_disabled",
                    "developer tools are disabled in browser settings",
                ));
            }
            let tab_id = required_string(&input, "tabId")?;
            let _ = service.tab(&tab_id)?;
            service.native.open_devtools(&tab_id).await?;
            Ok(json!({ "ok": true }))
        }
        "tab.chrome" => {
            let tab_id = required_string(&input, "tabId")?;
            let existing = service.tab(&tab_id)?;
            let raw = tokio::time::timeout(
                Duration::from_millis(600),
                service.native.eval(
                    &tab_id,
                    r#"(function(){
  var icon = document.querySelector('link[rel="icon"]')
    || document.querySelector('link[rel="shortcut icon"]')
    || document.querySelector('link[rel*="icon"]');
  var favicon = icon && icon.href ? icon.href : (location.origin + '/favicon.ico');
  return { favicon: favicon, url: location.href, title: document.title || '' };
})()"#,
                ),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_else(|| "{}".into());
            let mut value: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
            if let Some(obj) = value.as_object_mut() {
                if obj
                    .get("url")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                    && !existing.url.trim().is_empty()
                {
                    obj.insert("url".into(), Value::String(existing.url));
                }
                if obj
                    .get("title")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                    && !existing.title.trim().is_empty()
                {
                    obj.insert("title".into(), Value::String(existing.title));
                }
                if obj
                    .get("favicon")
                    .and_then(Value::as_str)
                    .is_none_or(|s| s.trim().is_empty())
                    && let Some(favicon) = existing.favicon.filter(|s| !s.trim().is_empty())
                {
                    obj.insert("favicon".into(), Value::String(favicon));
                }
            }
            service.update_chrome(
                &tab_id,
                value.get("url").and_then(Value::as_str),
                value.get("title").and_then(Value::as_str),
                value.get("favicon").and_then(Value::as_str),
            );
            Ok(value)
        }
        "tab.title" => {
            let tab_id = required_string(&input, "tabId")?;
            let existing = service.tab(&tab_id)?;
            let raw = tokio::time::timeout(
                Duration::from_millis(600),
                service.native.eval(&tab_id, "document.title || ''"),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
            let eval_title = crate::agent::decode_eval_result(&raw).trim().to_owned();
            let title = if eval_title.is_empty() {
                existing.title
            } else {
                eval_title
            };
            service.update_chrome(&tab_id, None, Some(&title), None);
            Ok(json!({ "title": title }))
        }
        "tab.device" => {
            let tab_id = required_string(&input, "tabId")?;
            let device = required_string(&input, "device")?;
            if !matches!(device.as_str(), "desktop" | "phone" | "tablet") {
                return Err(BrowserHostError::new(
                    "browser_invalid",
                    "device must be desktop, phone, or tablet",
                ));
            }
            let _ = service.tab(&tab_id)?;
            service.native.set_device(&tab_id, &device).await?;
            Ok(json!({ "ok": true, "device": device }))
        }
        "surface.set" => {
            let tab_id = required_string(&input, "tabId")?;
            let bounds: BrowserBounds =
                serde_json::from_value(input.get("bounds").cloned().ok_or_else(|| {
                    BrowserHostError::new("browser_invalid", "bounds is required")
                })?)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))?;
            let seq = input.get("seq").and_then(Value::as_u64);
            let surface_lock = service.surface_lock(&tab_id)?;
            let _guard = surface_lock.lock().await;
            {
                let tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
                let record = tabs.get(&tab_id).ok_or_else(|| {
                    BrowserHostError::new("browser_no_such_tab", format!("no tab {tab_id}"))
                })?;
                if let Some(seq) = seq
                    && seq <= record.last_surface_seq
                {
                    return Ok(json!({ "ok": true, "stale": true }));
                }
            }
            service.native.set_bounds(&tab_id, &bounds).await?;
            {
                let mut tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(record) = tabs.get_mut(&tab_id) {
                    record.bounds = bounds;
                    if let Some(seq) = seq {
                        record.last_surface_seq = record.last_surface_seq.max(seq);
                    }
                }
            }
            Ok(json!({ "ok": true }))
        }
        "grant.set" => {
            let tab_id = required_string(&input, "tabId")?;
            let level: GrantLevel =
                serde_json::from_value(input.get("level").cloned().ok_or_else(|| {
                    BrowserHostError::new("browser_invalid", "level is required")
                })?)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))?;
            let mut tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
            let record = tabs.get_mut(&tab_id).ok_or_else(|| {
                BrowserHostError::new("browser_no_such_tab", format!("no tab {tab_id}"))
            })?;
            let origin = record.tab.origin.clone().ok_or_else(|| {
                BrowserHostError::new("browser_not_grantable", "this tab has no origin to share")
            })?;
            record.share_level = level;
            record.tab.grant = if level == GrantLevel::None {
                None
            } else {
                Some(AgentGrant {
                    level,
                    origin: origin.clone(),
                    granted_at: now_ms(),
                })
            };
            let result = serde_json::to_value(&record.tab)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))?;
            drop(tabs);
            let mut settings = service.settings();
            if level == GrantLevel::None {
                settings.origin_grants.remove(&origin);
            } else {
                settings.origin_grants.insert(origin.clone(), level);
            }
            service.apply_settings(settings);
            service.native.notify(json!({
                "kind": "tab.grant",
                "tabId": tab_id,
                "origin": origin,
                "level": level,
                "grant": result.get("grant").cloned().unwrap_or(Value::Null),
            }));
            Ok(result)
        }
        "snapshot" => {
            service.ensure_tools()?;
            snapshot(service, &input).await
        }
        "act" => {
            service.ensure_tools()?;
            act(service, &input).await
        }
        "console.read" => {
            service.ensure_tools()?;
            console_read(service, &input)
        }
        "console.push" => console_push(service, &input),
        "screenshot" | "tab.capture" => {
            service.ensure_tools()?;
            screenshot(service, &input).await
        }
        "prefer" | "tab.prefer" => {
            service.ensure_tools()?;
            prefer(service, &input).await
        }
        "eval.request" => {
            service.ensure_eval()?;
            let tab_id = service.resolve_tab_id(crate::cli_ops::extract_tab_id(&input))?;
            let code = required_string(&input, "code")?;
            eval::validate_code(&code).map_err(|bad| {
                BrowserHostError::new(
                    match bad {
                        BadCode::Empty => "browser_invalid",
                        BadCode::TooLong => "browser_invalid",
                    },
                    bad.message(),
                )
            })?;
            let tab = service.tab(&tab_id)?;
            service.require_grant(&tab, GrantLevel::Control, "eval")?;
            crate::cli_ops::enforce_expect_url(service, &tab_id, &input).await?;
            eval_ask(service, &tab, &code).await
        }
        "eval.run" => {
            service.ensure_eval()?;
            let tab_id = service.resolve_tab_id(crate::cli_ops::extract_tab_id(&input))?;
            let code = required_string(&input, "code")?;
            eval::validate_code(&code).map_err(|bad| {
                BrowserHostError::new(
                    match bad {
                        BadCode::Empty => "browser_invalid",
                        BadCode::TooLong => "browser_invalid",
                    },
                    bad.message(),
                )
            })?;
            let tab = service.tab(&tab_id)?;
            service.require_grant(&tab, GrantLevel::Control, "eval")?;
            crate::cli_ops::enforce_expect_url(service, &tab_id, &input).await?;
            let silent = service.settings().eval_approval == EvalApprovalMode::Silent;
            eval_run(service, &tab, &code, silent).await
        }
        "eval.decide" => {
            let request_id = required_string(&input, "requestId")?;
            let allow = input.get("allow").and_then(Value::as_bool).unwrap_or(false);
            service.evals.decide(&request_id, allow);
            if !allow {
                return Ok(json!({
                    "error": "browser_eval_declined",
                    "inserted": false
                }));
            }
            Ok(json!({ "ok": true }))
        }
        "pick.start" => {
            let tab_id = required_string(&input, "tabId")?;
            let _ = service.tab(&tab_id)?;
            let request_id = Uuid::new_v4().to_string();
            let id_json = serde_json::to_string(&request_id)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))?;
            let script = format!(
                r#"
if (typeof globalThis.__codegSend !== "function") {{
  globalThis.__codegSend = function (s) {{
    try {{ window.ipc.postMessage(s); }} catch (e) {{}}
  }};
}}
{}
window.__codegPicker && window.__codegPicker.start({id_json});
"#,
                include_str!("../../js/picker.js")
            );
            service.native.inject(&tab_id, &script).await?;
            Ok(json!({ "requestId": request_id, "tabId": tab_id }))
        }
        "pick.element" => {
            let tab_id = required_string(&input, "tabId")?;
            let _ = service.tab(&tab_id)?;
            let request_id = Uuid::new_v4().to_string();
            let id_json = serde_json::to_string(&request_id)
                .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))?;
            let script = format!(
                r#"
if (typeof globalThis.__codegSend !== "function") {{
  globalThis.__codegSend = function (s) {{
    try {{ window.ipc.postMessage(s); }} catch (e) {{}}
  }};
}}
{}
window.__codegPicker && window.__codegPicker.start({id_json});
"#,
                include_str!("../../js/picker.js")
            );
            service.native.inject(&tab_id, &script).await?;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                if tokio::time::Instant::now() > deadline {
                    let _ = service
                        .native
                        .inject(
                            &tab_id,
                            "window.__codegPicker && window.__codegPicker.stop();",
                        )
                        .await;
                    return Ok(json!({ "cancelled": true }));
                }
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                let raw = service
                    .native
                    .eval(
                        &tab_id,
                        r#"(function(){var q=window.__dimoPickQueue||[];window.__dimoPickQueue=[];return q;})()"#,
                    )
                    .await
                    .unwrap_or_else(|_| "[]".into());
                let messages: Vec<Value> =
                    serde_json::from_str(&raw).unwrap_or_else(|_| Vec::new());
                for message in messages {
                    let parsed = if let Some(text) = message.as_str() {
                        serde_json::from_str::<Value>(text).unwrap_or(message.clone())
                    } else {
                        message
                    };
                    if parsed.get("kind").and_then(Value::as_str) != Some("pick") {
                        continue;
                    }
                    let payload = parsed.get("payload").cloned().unwrap_or(json!({}));
                    if payload.get("cancelled").and_then(Value::as_bool) == Some(true) {
                        return Ok(json!({ "cancelled": true }));
                    }
                    return Ok(json!({
                        "cancelled": false,
                        "payload": payload
                    }));
                }
            }
        }
        "pick.take" => {
            let tab_id = required_string(&input, "tabId")?;
            let _ = service.tab(&tab_id)?;
            let raw = service
                .native
                .eval(
                    &tab_id,
                    r#"(function(){var q=window.__dimoPickQueue||[];window.__dimoPickQueue=[];return q;})()"#,
                )
                .await
                .unwrap_or_else(|_| "[]".into());
            let messages: Vec<Value> = serde_json::from_str(&raw).unwrap_or_else(|_| Vec::new());
            Ok(json!({ "messages": messages }))
        }
        "pick.cancel" => {
            let tab_id = required_string(&input, "tabId")?;
            let _ = service
                .native
                .inject(
                    &tab_id,
                    "window.__codegPicker && window.__codegPicker.stop();",
                )
                .await;
            Ok(json!({ "ok": true }))
        }
        "pick.cloak" => {
            let tab_id = required_string(&input, "tabId")?;
            let hidden = input
                .get("hidden")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let script = if hidden {
                "window.__codegPicker && window.__codegPicker.cloak(true);"
            } else {
                "window.__codegPicker && window.__codegPicker.cloak(false);"
            };
            let _ = service.native.inject(&tab_id, script).await;
            Ok(json!({ "ok": true, "hidden": hidden }))
        }
        "browser_upload" | "upload" => crate::cli_ops::upload(service, &input).await,
        "browser_dialog" | "dialog" => crate::cli_ops::dialog(service, &input).await,
        "browser_wait" | "wait" => crate::cli_ops::wait(service, &input).await,
        "browser_storage" | "storage" => crate::cli_ops::storage(service, &input).await,
        "browser_cookie" | "cookie" => crate::cli_ops::cookie(service, &input).await,
        "browser_pdf" | "pdf" => crate::cli_ops::pdf(service, &input).await,
        "browser_profile" | "profile" => crate::cli_ops::profile(service, &input).await,
        "browser_annotations" | "annotations" => crate::cli_ops::annotations(service, &input).await,
        op if op.starts_with("userdata.") => {
            crate::userdata_dispatch::dispatch_userdata(service, op, input).await
        }
        other => Err(BrowserHostError::new(
            "capability_unimplemented",
            format!("browser.{other} is not implemented"),
        )),
    }
}

pub(super) async fn snapshot(service: &BrowserService, input: &Value) -> Result<Value, BrowserHostError> {
    let tab_id = service.resolve_tab_id(input.get("tabId").and_then(Value::as_str))?;
    let tab = service.tab(&tab_id)?;
    service.require_grant(&tab, GrantLevel::Read, "read")?;
    if tab.loading && tab.url != "about:blank" {
        service
            .wait_for_tab_settle(&tab_id, Duration::from_millis(2500))
            .await;
    }
    let max_chars = input
        .get("maxChars")
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    let request = SnapshotRequest { max_chars };
    let (incarnation, nav_epoch) = {
        let tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
        let record = tabs.get(&tab_id).ok_or_else(|| {
            BrowserHostError::new("browser_no_such_tab", format!("no tab {tab_id}"))
        })?;
        (record.incarnation, record.nav_epoch)
    };
    let epoch = agent::epoch(incarnation, nav_epoch);
    let probed = service
        .native
        .eval(&tab_id, &agent::probe_and_snapshot(&request, &epoch))
        .await?;
    let raw = if agent::decode_eval_result(&probed) == agent::ENGINE_ABSENT {
        service
            .native
            .eval(&tab_id, &agent::install_and_snapshot(&request, &epoch))
            .await?
    } else {
        probed
    };
    let page = agent::parse_snapshot(&raw)?;
    service.update_chrome(&tab_id, Some(&page.url), Some(&page.title), None);
    service.note_activity(&tab_id, "read", "done");
    Ok(json!({
        "tabId": tab_id,
        "generation": page.generation,
        "url": page.url,
        "title": page.title,
        "viewport": page.viewport,
        "snapshot": page.tree,
        "tree": page.tree,
        "refsCount": page.refs_count,
        "truncated": page.truncated,
    }))
}

pub(super) async fn act(service: &BrowserService, input: &Value) -> Result<Value, BrowserHostError> {
    let tab_id = service.resolve_tab_id(crate::cli_ops::extract_tab_id(input))?;
    let tab = service.tab(&tab_id)?;
    let mut action: BrowserAction = serde_json::from_value(input.clone())
        .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))?;
    match action.kind.trim() {
        "press_key" => action.kind = "press".to_owned(),
        "select_option" => action.kind = "select".to_owned(),
        _ => {}
    }
    let kind = if action.kind.trim().is_empty() {
        "click"
    } else {
        action.kind.trim()
    };
    service.require_grant(&tab, GrantLevel::Control, kind)?;
    crate::cli_ops::enforce_expect_url(service, &tab_id, input).await?;
    let generation = action
        .generation
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let generation = generation.ok_or_else(|| {
        BrowserHostError::new(
            "browser_invalid",
            "act requires generation from the last snapshot",
        )
    })?;
    if action.kind != "press" && action.r#ref.as_deref().unwrap_or("").is_empty() {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "act requires a snapshot ref",
        ));
    }
    let current_epoch = {
        let tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
        let record = tabs.get(&tab_id).ok_or_else(|| {
            BrowserHostError::new("browser_no_such_tab", format!("no tab {tab_id}"))
        })?;
        agent::epoch(record.incarnation, record.nav_epoch)
    };
    if generation.split('.').count() == 4 && !agent::ref_is_current(generation, &current_epoch) {
        return Err(BrowserHostError::new(
            "browser_stale_ref",
            "the page has navigated since that snapshot; take a new snapshot",
        ));
    }
    let payload = agent::action_payload(&action)?;
    let raw = service
        .native
        .eval(
            &tab_id,
            &agent::act_call(generation, action.r#ref.as_deref(), &payload),
        )
        .await?;
    let outcome = agent::parse_act(&raw)?;
    if !outcome.url.is_empty() {
        service.update_chrome(&tab_id, Some(&outcome.url), None, None);
    }
    let ok = outcome.ok && outcome.error.is_none();
    service.note_activity(&tab_id, kind, if ok { "done" } else { "failed" });
    Ok(json!({
        "tabId": tab_id,
        "ok": ok,
        "url": outcome.url,
        "scrolled": outcome.scrolled,
        "fidelity": "synthetic",
        "error": outcome.error,
    }))
}

pub(super) fn console_read(service: &BrowserService, input: &Value) -> Result<Value, BrowserHostError> {
    let tab_id = service.resolve_tab_id(input.get("tabId").and_then(Value::as_str))?;
    let tab = service.tab(&tab_id)?;
    service.require_grant(&tab, GrantLevel::Read, "read")?;
    let since = input.get("since").and_then(Value::as_u64).unwrap_or(0);
    let min_level = match input
        .get("minLevel")
        .or_else(|| input.get("level"))
        .and_then(Value::as_str)
    {
        Some(raw) => Some(ConsoleLevel::parse(raw).ok_or_else(|| {
            BrowserHostError::new("browser_invalid", format!("unknown console level {raw:?}"))
        })?),
        None => None,
    };
    let limit = input
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n as usize);
    let query = ConsoleQuery {
        since,
        min_level,
        limit,
    };
    let read = {
        let tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
        let record = tabs.get(&tab_id).ok_or_else(|| {
            BrowserHostError::new("browser_no_such_tab", format!("no tab {tab_id}"))
        })?;
        let origin = record.tab.origin.as_deref().unwrap_or("");
        record.console.read(&record.tab.url, origin, &query)
    };
    service.note_activity(&tab_id, "read", "done");
    serde_json::to_value(read)
        .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))
}

pub(super) fn console_push(service: &BrowserService, input: &Value) -> Result<Value, BrowserHostError> {
    let tab_id = required_string(input, "tabId")?;
    let level_raw = input.get("level").and_then(Value::as_str).unwrap_or("log");
    let level = ConsoleLevel::parse(level_raw).unwrap_or(ConsoleLevel::Log);
    let source = input
        .get("source")
        .and_then(Value::as_str)
        .map(ConsoleSource::parse)
        .unwrap_or(ConsoleSource::Console);
    let text = input
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let url = input.get("url").and_then(Value::as_str).map(str::to_owned);
    let line = input
        .get("line")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let column = input
        .get("column")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let at = input
        .get("at")
        .and_then(Value::as_i64)
        .unwrap_or_else(now_ms);
    service.push_console_line(
        &tab_id,
        ConsoleLine {
            level,
            source,
            text,
            url,
            line,
            column,
            at,
            top: true,
            frame_origin: None,
        },
    );
    Ok(json!({ "ok": true }))
}

pub(super) fn parse_optional_preferences(
    input: &Value,
) -> Result<(Option<bool>, Option<String>), BrowserHostError> {
    let reduced_motion = match input.get("reducedMotion") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(other) => {
            return Err(BrowserHostError::new(
                "browser_invalid",
                format!("reducedMotion must be a boolean, not {other}"),
            ));
        }
    };
    let color_scheme = match input.get("colorScheme") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim().to_ascii_lowercase();
            if !matches!(trimmed.as_str(), "light" | "dark" | "no-preference") {
                return Err(BrowserHostError::new(
                    "browser_invalid",
                    format!(
                        "colorScheme must be \"light\", \"dark\", or \"no-preference\", not {s:?}"
                    ),
                ));
            }
            Some(trimmed)
        }
        Some(other) => {
            return Err(BrowserHostError::new(
                "browser_invalid",
                format!("colorScheme must be a string, not {other}"),
            ));
        }
    };
    Ok((reduced_motion, color_scheme))
}

pub(super) async fn apply_preferences(
    service: &BrowserService,
    tab_id: &str,
    reduced_motion: Option<bool>,
    color_scheme: Option<&str>,
) -> Result<(), BrowserHostError> {
    if reduced_motion.is_none() && color_scheme.is_none() {
        return Ok(());
    }
    let rm_json = match reduced_motion {
        Some(b) => b.to_string(),
        None => "null".to_string(),
    };
    let cs_json = match color_scheme {
        Some(cs) => serde_json::to_string(cs).unwrap_or_else(|_| "null".to_string()),
        None => "null".to_string(),
    };
    let script = format!(
        r#"(function(rm, cs) {{
  try {{
    var state = window.__dimoPreferState = window.__dimoPreferState || {{}};
    if (rm !== null) state.reducedMotion = !!rm;
    if (cs !== null) state.colorScheme = cs;
    var styleId = "__dimo_prefer_reduced_motion__";
    var styleEl = document.getElementById(styleId);
    if (rm === true) {{
      if (!styleEl) {{
        styleEl = document.createElement("style");
        styleEl.id = styleId;
        styleEl.textContent = "*, *::before, *::after {{ transition-duration: 0s !important; transition-delay: 0s !important; animation-duration: 0s !important; animation-delay: 0s !important; scroll-behavior: auto !important; }}";
        (document.head || document.documentElement).appendChild(styleEl);
      }}
      if (typeof document.getAnimations === "function") {{
        var anims = document.getAnimations();
        for (var i = 0; i < anims.length; i++) {{
          try {{ anims[i].finish(); }} catch (e) {{}}
        }}
      }}
    }} else if (rm === false && styleEl && styleEl.parentNode) {{
      styleEl.parentNode.removeChild(styleEl);
    }}
    if (cs !== null && document.documentElement) {{
      if (cs === "no-preference") {{
        document.documentElement.style.colorScheme = "";
        document.documentElement.removeAttribute("data-theme");
      }} else {{
        document.documentElement.style.colorScheme = cs;
        document.documentElement.setAttribute("data-theme", cs);
      }}
    }}
    if (!window.__dimoOrigMatchMedia && typeof window.matchMedia === "function") {{
      window.__dimoOrigMatchMedia = window.matchMedia.bind(window);
      window.matchMedia = function(query) {{
        var q = String(query || "");
        var mql = window.__dimoOrigMatchMedia(q);
        var st = window.__dimoPreferState || {{}};
        if (st.reducedMotion !== undefined && q.indexOf("prefers-reduced-motion") !== -1) {{
          var wantReduce = q.indexOf("reduce") !== -1 && q.indexOf("no-preference") === -1;
          var matches = st.reducedMotion ? wantReduce : !wantReduce;
          return Object.assign({{}}, mql, {{ matches: matches, media: q }});
        }}
        if (st.colorScheme && q.indexOf("prefers-color-scheme") !== -1) {{
          var matchesCs = st.colorScheme !== "no-preference" && q.indexOf(st.colorScheme) !== -1;
          return Object.assign({{}}, mql, {{ matches: matchesCs, media: q }});
        }}
        return mql;
      }};
    }}
    return JSON.stringify({{ ok: true, reducedMotion: state.reducedMotion, colorScheme: state.colorScheme }});
  }} catch (err) {{
    return JSON.stringify({{ ok: false, error: String(err) }});
  }}
}})({rm_json}, {cs_json})"#
    );
    let _ = service.native.eval(tab_id, &script).await?;
    tokio::time::sleep(Duration::from_millis(20)).await;
    Ok(())
}

pub(super) async fn prefer(service: &BrowserService, input: &Value) -> Result<Value, BrowserHostError> {
    let tab_id = service.resolve_tab_id(input.get("tabId").and_then(Value::as_str))?;
    let tab = service.tab(&tab_id)?;
    service.require_grant(&tab, GrantLevel::Control, "prefer")?;
    let (reduced_motion, color_scheme) = parse_optional_preferences(input)?;
    if reduced_motion.is_none() && color_scheme.is_none() {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "prefer requires at least one of reducedMotion or colorScheme",
        ));
    }
    apply_preferences(service, &tab_id, reduced_motion, color_scheme.as_deref()).await?;
    service.note_activity(&tab_id, "prefer", "done");
    Ok(json!({
        "ok": true,
        "tabId": tab_id,
        "reducedMotion": reduced_motion,
        "colorScheme": color_scheme,
    }))
}

pub(super) async fn screenshot(service: &BrowserService, input: &Value) -> Result<Value, BrowserHostError> {
    let tab_id = service.resolve_tab_id(input.get("tabId").and_then(Value::as_str))?;
    let tab = service.tab(&tab_id)?;
    service.require_grant(&tab, GrantLevel::Read, "read")?;
    if tab.loading && tab.url != "about:blank" {
        service
            .wait_for_tab_settle(&tab_id, Duration::from_millis(2000))
            .await;
    }
    let generation = input
        .get("generation")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let target = input
        .get("ref")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if generation.is_some() != target.is_some() {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "element screenshot requires both generation and ref",
        ));
    }
    let max_width = input
        .get("maxWidth")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let format = match input.get("format").and_then(Value::as_str) {
        Some(raw) => CaptureFormat::parse(raw).ok_or_else(|| {
            BrowserHostError::new(
                "browser_invalid",
                format!("unknown screenshot format {raw:?}"),
            )
        })?,
        None => CaptureFormat::Png,
    };
    let over_ms = match input.get("overMs") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0 && *n <= capture::MAX_BURST_OVER_MS)
                .ok_or_else(|| {
                    BrowserHostError::new(
                        "browser_invalid",
                        format!(
                            "overMs must be between 1 and {}",
                            capture::MAX_BURST_OVER_MS
                        ),
                    )
                })?;
            Some(n)
        }
    };
    let every_ms = match input.get("everyMs") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n >= capture::MIN_BURST_EVERY_MS)
                .ok_or_else(|| {
                    BrowserHostError::new(
                        "browser_invalid",
                        format!("everyMs must be at least {}", capture::MIN_BURST_EVERY_MS),
                    )
                })?;
            Some(n)
        }
    };
    if over_ms.is_some() != every_ms.is_some() {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "burst contact-sheet screenshot requires both overMs and everyMs",
        ));
    }
    if let (Some(over), Some(every)) = (over_ms, every_ms)
        && over < every
    {
        return Err(BrowserHostError::new(
            "browser_invalid",
            "overMs must be greater than or equal to everyMs",
        ));
    }
    let (reduced_motion, color_scheme) = parse_optional_preferences(input)?;
    if reduced_motion.is_some() || color_scheme.is_some() {
        apply_preferences(service, &tab_id, reduced_motion, color_scheme.as_deref()).await?;
    }
    let request = CaptureRequest {
        generation: generation.clone(),
        target: target.clone(),
        max_width,
        format,
        over_ms,
        every_ms,
        reduced_motion,
        color_scheme,
    };
    let (url, viewport, region) = if let (Some(gen_token), Some(r)) = (&generation, &target) {
        let current_epoch = {
            let tabs = service.tabs.lock().unwrap_or_else(|p| p.into_inner());
            let record = tabs.get(&tab_id).ok_or_else(|| {
                BrowserHostError::new("browser_no_such_tab", format!("no tab {tab_id}"))
            })?;
            agent::epoch(record.incarnation, record.nav_epoch)
        };
        if gen_token.split('.').count() == 4 && !agent::ref_is_current(gen_token, &current_epoch) {
            return Err(BrowserHostError::new(
                "browser_stale_ref",
                "the page has navigated since that snapshot; take a new snapshot",
            ));
        }
        let raw = service
            .native
            .eval(&tab_id, &agent::rect_call(gen_token, r))
            .await?;
        let rect = agent::parse_rect(&raw)?;
        if rect.scrolled {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        (
            if rect.url.is_empty() {
                tab.url.clone()
            } else {
                rect.url
            },
            rect.viewport.unwrap_or_default(),
            Some(CaptureRegion {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            }),
        )
    } else {
        let vp = match service.native.eval(&tab_id, agent::viewport_call()).await {
            Ok(raw) => agent::parse_viewport(&raw)
                .map(|ans| {
                    let url = if ans.url.is_empty() {
                        tab.url.clone()
                    } else {
                        ans.url
                    };
                    (url, ans.viewport)
                })
                .unwrap_or_else(|_| (tab.url.clone(), SnapshotViewport::default())),
            Err(_) => (tab.url.clone(), SnapshotViewport::default()),
        };
        (vp.0, vp.1, None)
    };
    let captured = if let (Some(over), Some(every)) = (over_ms, every_ms) {
        let mut frames = Vec::new();
        let mut ts = 0u32;
        while ts <= over {
            let png_bytes = service.native.capture_png(&tab_id).await?;
            frames.push((ts, png_bytes));
            if ts + every > over {
                break;
            }
            tokio::time::sleep(Duration::from_millis(u64::from(every))).await;
            ts += every;
        }
        capture::compose_contact_sheet_async(frames, url, viewport, region, request, over, every)
            .await
            .map_err(|error| BrowserHostError::new("browser_read_failed", error))?
    } else {
        let png_bytes = service.native.capture_png(&tab_id).await?;
        capture::finish_capture_async(png_bytes, url, viewport, region, request)
            .await
            .map_err(|error| BrowserHostError::new("browser_read_failed", error))?
    };
    service.note_activity(&tab_id, "read", "done");
    let out_path = input
        .get("outPath")
        .or_else(|| input.get("out_path"))
        .or_else(|| input.get("out"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let Some(path_str) = out_path {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(captured.data.as_bytes())
            .map_err(|err| {
                BrowserHostError::new(
                    "browser_read_failed",
                    format!("failed to decode screenshot image: {err}"),
                )
            })?;
        let path = std::path::Path::new(&path_str);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent).await.map_err(|err| {
                BrowserHostError::new(
                    "browser_action_failed",
                    format!("failed to create screenshot output directory: {err}"),
                )
            })?;
        }
        tokio::fs::write(path, &bytes).await.map_err(|err| {
            BrowserHostError::new(
                "browser_action_failed",
                format!("failed to write screenshot to `{path_str}`: {err}"),
            )
        })?;
        return Ok(json!({
            "ok": true,
            "tabId": tab_id,
            "outPath": path_str,
            "bytes": bytes.len(),
            "mime": captured.mime,
            "width": captured.width,
            "height": captured.height,
            "url": captured.url,
        }));
    }
    serde_json::to_value(captured)
        .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))
}

pub(super) fn spawn_eval_ask_timeout(
    evals: crate::confirm::EvalConsent,
    request_id: String,
    rx: tokio::sync::oneshot::Receiver<bool>,
    timeout: std::time::Duration,
) {
    tokio::spawn(async move {
        if !matches!(tokio::time::timeout(timeout, rx).await, Ok(Ok(_))) {
            evals.abandon(&request_id);
        }
    });
}

pub(super) async fn eval_ask(
    service: &BrowserService,
    tab: &BrowserTab,
    code: &str,
) -> Result<Value, BrowserHostError> {
    let request_id = Uuid::new_v4().to_string();
    let rx = service
        .evals
        .arm(&tab.tab_id, request_id.clone())
        .map_err(|refused| {
            BrowserHostError::new(
                match refused {
                    AskRefused::Busy => "browser_eval_busy",
                    AskRefused::CoolingDown => "browser_eval_busy",
                },
                "another snippet is waiting for approval",
            )
        })?;
    spawn_eval_ask_timeout(
        service.evals.clone(),
        request_id.clone(),
        rx,
        crate::confirm::EVAL_CONFIRM_TIMEOUT,
    );
    let expires_at = now_ms() + crate::confirm::EVAL_CONFIRM_TIMEOUT.as_millis() as i64;
    let plugin_id = service
        .occupant
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    service.native.notify(json!({
        "kind": "eval.request",
        "pluginId": plugin_id,
        "requestId": request_id,
        "tabId": tab.tab_id,
        "origin": tab.origin,
        "title": tab.title,
        "code": code,
        "expiresAt": expires_at,
    }));
    Ok(json!({
        "requestId": request_id,
        "tabId": tab.tab_id,
        "origin": tab.origin,
        "title": tab.title,
        "code": code,
        "pending": true,
        "expiresAt": expires_at,
    }))
}

pub(super) async fn eval_run(
    service: &BrowserService,
    tab: &BrowserTab,
    code: &str,
    silent: bool,
) -> Result<Value, BrowserHostError> {
    if !silent {
        let request_id = Uuid::new_v4().to_string();
        let rx = service
            .evals
            .arm(&tab.tab_id, request_id.clone())
            .map_err(|refused| {
                BrowserHostError::new(
                    match refused {
                        AskRefused::Busy => "browser_eval_busy",
                        AskRefused::CoolingDown => "browser_eval_busy",
                    },
                    "another snippet is waiting for approval",
                )
            })?;
        let mut consent_guard =
            crate::confirm::EvalConsentGuard::new(service.evals.clone(), request_id.clone());
        let expires_at = now_ms() + crate::confirm::EVAL_CONFIRM_TIMEOUT.as_millis() as i64;
        let plugin_id = service
            .occupant
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        service.native.notify(json!({
            "kind": "eval.request",
            "pluginId": plugin_id,
            "requestId": request_id,
            "tabId": tab.tab_id,
            "origin": tab.origin,
            "title": tab.title,
            "code": code,
            "expiresAt": expires_at,
        }));
        let allow = match tokio::time::timeout(crate::confirm::EVAL_CONFIRM_TIMEOUT, rx).await {
            Ok(Ok(value)) => {
                consent_guard.disarm();
                value
            }
            Ok(Err(_)) | Err(_) => {
                drop(consent_guard);
                false
            }
        };
        if !allow {
            service.note_activity(&tab.tab_id, "eval", "refused");
            return Err(BrowserHostError::new(
                "browser_eval_declined",
                "the snippet was not approved. Do not send the same snippet again.",
            ));
        }
    }
    let raw = service
        .native
        .eval(&tab.tab_id, &eval::eval_call(code))
        .await?;
    let decoded = agent::decode_eval_result(&raw);
    let answer: eval::EvalAnswer = serde_json::from_str(&decoded).unwrap_or(eval::EvalAnswer {
        ok: false,
        error: Some(decoded),
        ..eval::EvalAnswer::default()
    });
    let url = service
        .native
        .current_url(&tab.tab_id)
        .await
        .unwrap_or_else(|_| tab.url.clone());
    let outcome = eval::EvalOutcome::from_answer(&answer, url);
    service.note_activity(
        &tab.tab_id,
        "eval",
        if outcome.kind == eval::EVAL_KIND_EXCEPTION {
            "failed"
        } else {
            "done"
        },
    );
    serde_json::to_value(json!({
        "tabId": tab.tab_id,
        "result": outcome,
    }))
    .map_err(|error| BrowserHostError::new("browser_invalid", error.to_string()))
}

pub(crate) fn slugify_profile_id(raw: &str) -> String {
    let mut slug = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "profile".to_owned()
    } else {
        trimmed.chars().take(40).collect()
    }
}

pub(super) fn required_string(input: &Value, key: &str) -> Result<String, BrowserHostError> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| BrowserHostError::new("browser_invalid", format!("{key} is required")))
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

