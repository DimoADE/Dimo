use super::*;

struct MemoryNative;

#[async_trait]
impl NativeTabs for MemoryNative {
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
    async fn eval(&self, _tab_id: &str, expression: &str) -> Result<String, BrowserHostError> {
        if expression.contains(".act(") {
            return Ok(r#"{"ok":true,"url":"https://example.test/"}"#.into());
        }
        Ok(
            r#"{"generation":"w.1.0","url":"https://example.test/","title":"Example","tree":"- heading \"Example\" [ref=e1]","refsCount":1,"truncated":false}"#.into(),
        )
    }
    async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
        Ok("https://example.test/".into())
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
}

#[tokio::test]
async fn user_address_bar_navigation_does_not_need_a_share_grant() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/" }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap();
    let next = dispatch(
        &service,
        "dimo.browser",
        "tab.navigate",
        json!({ "tabId": tab_id, "url": "https://example.test/docs" }),
    )
    .await
    .expect("user navigation");
    assert_eq!(next["url"], "https://example.test/docs");
    dispatch(
        &service,
        "dimo.browser",
        "grant.set",
        json!({ "tabId": tab_id, "level": "control" }),
    )
    .await
    .expect("grant");
    let same_origin = dispatch(
        &service,
        "dimo.browser",
        "tab.navigate",
        json!({ "tabId": tab_id, "url": "https://example.test/about" }),
    )
    .await
    .expect("same origin");
    assert_eq!(same_origin["grant"]["level"], "control");
    let other_origin = dispatch(
        &service,
        "dimo.browser",
        "tab.navigate",
        json!({ "tabId": tab_id, "url": "https://other.test/" }),
    )
    .await
    .expect("new origin");
    assert_eq!(other_origin["grant"]["level"], "control");
    dispatch(
        &service,
        "dimo.browser",
        "snapshot",
        json!({ "tabId": tab_id }),
    )
    .await
    .expect("standing share follows the tab");
}

#[tokio::test]
async fn tab_create_can_share_the_page_for_agents() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/", "grant": "control" }),
    )
    .await
    .expect("open");
    assert_eq!(tab["grant"]["level"], "control");
}

#[tokio::test]
async fn commit_url_keeps_a_share_across_blank_and_same_origin_loads() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/", "grant": "control" }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap();
    service.commit_url(tab_id, "about:blank");
    let after_blank = service.tab(tab_id).expect("tab");
    assert_eq!(after_blank.url, "https://example.test/");
    assert_eq!(
        after_blank.grant.as_ref().map(|grant| grant.level),
        Some(GrantLevel::Control)
    );
    assert!(!after_blank.loading);
    service.commit_url(tab_id, "https://example.test/search");
    let same = service.tab(tab_id).expect("tab");
    assert_eq!(same.url, "https://example.test/search");
    assert_eq!(
        same.grant.as_ref().map(|grant| grant.level),
        Some(GrantLevel::Control)
    );
    service.commit_url(tab_id, "https://other.test/");
    let other = service.tab(tab_id).expect("tab");
    assert_eq!(
        other.grant.as_ref().map(|grant| grant.level),
        Some(GrantLevel::Control)
    );
    assert_eq!(other.origin.as_deref(), Some("https://other.test"));
    assert_eq!(
        other.grant.as_ref().map(|grant| grant.origin.as_str()),
        Some("https://other.test")
    );
}

#[tokio::test]
async fn tab_create_defaults_to_control_share() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/" }),
    )
    .await
    .expect("open");
    assert_eq!(tab["grant"]["level"], "control");
}

#[tokio::test]
async fn stopping_share_survives_origin_changes() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/", "grant": "control" }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap();
    dispatch(
        &service,
        "dimo.browser",
        "grant.set",
        json!({ "tabId": tab_id, "level": "none" }),
    )
    .await
    .expect("stop sharing");
    service.commit_url(tab_id, "https://other.test/");
    let other = service.tab(tab_id).expect("tab");
    assert!(other.grant.is_none());
    let snap = dispatch(
        &service,
        "dimo.browser",
        "snapshot",
        json!({ "tabId": tab_id }),
    )
    .await
    .expect_err("stopped share");
    assert_eq!(snap.code(), "browser_grant_required");
}

#[test]
fn adopt_tab_registers_an_engine_created_popup_without_native_open() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let tab = service.adopt_tab(
        "opener-p1".into(),
        "https://github.com/xintaofei/codeg".into(),
        "default".into(),
        BrowserBounds::default(),
    );
    assert_eq!(tab.tab_id, "opener-p1");
    assert_eq!(tab.url, "https://github.com/xintaofei/codeg");
    assert_eq!(
        service.tab("opener-p1").expect("adopted").url,
        "https://github.com/xintaofei/codeg"
    );
    let again = service.adopt_tab(
        "opener-p1".into(),
        "https://example.test/".into(),
        "default".into(),
        BrowserBounds::default(),
    );
    assert_eq!(again.url, "https://github.com/xintaofei/codeg");
}

#[test]
fn default_bounds_do_not_open_a_full_size_overlay() {
    let bounds = BrowserBounds::default();
    assert!(bounds.width <= 1.0);
    assert!(bounds.height <= 1.0);
    assert!(!bounds.visible);
}

struct RecordingNative {
    bounds: Mutex<Vec<BrowserBounds>>,
    events: Mutex<Vec<Value>>,
}

#[async_trait]
impl NativeTabs for RecordingNative {
    async fn open(
        &self,
        _tab_id: &str,
        _url: &str,
        bounds: &BrowserBounds,
        _profile_id: &str,
    ) -> Result<(), BrowserHostError> {
        self.bounds.lock().expect("bounds").push(bounds.clone());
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
        bounds: &BrowserBounds,
    ) -> Result<(), BrowserHostError> {
        self.bounds.lock().expect("bounds").push(bounds.clone());
        Ok(())
    }
    async fn eval(&self, _tab_id: &str, _expression: &str) -> Result<String, BrowserHostError> {
        Ok("{}".into())
    }
    async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
        Ok("https://example.test/".into())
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
    fn notify(&self, payload: Value) {
        self.events.lock().expect("events").push(payload);
    }
}

#[tokio::test]
async fn tab_create_forwards_panel_bounds_to_the_native_surface() {
    let native = Arc::new(RecordingNative {
        bounds: Mutex::new(Vec::new()),
        events: Mutex::new(Vec::new()),
    });
    let service = BrowserService::new(native.clone(), true);
    dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({
            "url": "https://example.test/",
            "bounds": {
                "x": 120.0,
                "y": 80.0,
                "width": 640.0,
                "height": 480.0,
                "scale": 2.0,
                "visible": true
            }
        }),
    )
    .await
    .expect("create");
    let bounds = native.bounds.lock().expect("bounds")[0].clone();
    assert_eq!(bounds.x, 120.0);
    assert_eq!(bounds.y, 80.0);
    assert_eq!(bounds.width, 640.0);
    assert_eq!(bounds.height, 480.0);
    assert!(bounds.visible);
    assert!(native.events.lock().expect("events").is_empty());
}

#[tokio::test]
async fn tab_create_without_panel_bounds_asks_the_ui_to_open_a_tab() {
    let native = Arc::new(RecordingNative {
        bounds: Mutex::new(Vec::new()),
        events: Mutex::new(Vec::new()),
    });
    let service = BrowserService::new(native.clone(), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://github.com/" }),
    )
    .await
    .expect("create");
    let events = native.events.lock().expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], "tab.open");
    assert_eq!(events[0]["url"], "https://github.com/");
    assert_eq!(events[0]["tabId"], tab["tabId"]);
}

#[tokio::test]
async fn tab_create_propagates_project_and_conversation_scope_to_tab_open() {
    let native = Arc::new(RecordingNative {
        bounds: Mutex::new(Vec::new()),
        events: Mutex::new(Vec::new()),
    });
    let service = BrowserService::new(native.clone(), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({
            "url": "https://example.test/docs",
            "projectId": "proj-a",
            "conversationId": "conv-a",
        }),
    )
    .await
    .expect("create");
    let tab_id = tab["tabId"].as_str().expect("tabId");
    assert_eq!(service.tab_project_id(tab_id).as_deref(), Some("proj-a"));
    let events = native.events.lock().expect("events");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], "tab.open");
    assert_eq!(events[0]["projectId"], "proj-a");
    assert_eq!(events[0]["conversationId"], "conv-a");
}

#[tokio::test]
async fn tab_create_rejects_malformed_bounds_instead_of_hiding_the_surface() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let error = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({
            "url": "https://example.test/",
            "bounds": "not-a-rect"
        }),
    )
    .await
    .expect_err("malformed bounds");
    assert_eq!(error.code(), "browser_invalid");
}

#[tokio::test]
async fn occupant_and_scheme_gates() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "file:///etc/passwd" }),
    )
    .await
    .expect_err("file refused");
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/", "grant": "none" }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap();
    let denied = dispatch(&service, "other.plugin", "tab.list", json!({}))
        .await
        .expect_err("other plugin");
    assert_eq!(denied.code(), "browser_provider_denied");
    let snap = dispatch(
        &service,
        "dimo.browser",
        "snapshot",
        json!({ "tabId": tab_id }),
    )
    .await
    .expect_err("unshared");
    assert_eq!(snap.code(), "browser_grant_required");
    dispatch(
        &service,
        "dimo.browser",
        "grant.set",
        json!({ "tabId": tab_id, "level": "read" }),
    )
    .await
    .expect("grant");
    let snap = dispatch(
        &service,
        "dimo.browser",
        "snapshot",
        json!({ "tabId": tab_id }),
    )
    .await
    .expect("read");
    assert_eq!(snap["snapshot"], "- heading \"Example\" [ref=e1]");
    assert_eq!(snap["generation"], "w.1.0");
    dispatch(
        &service,
        "dimo.browser",
        "grant.set",
        json!({ "tabId": tab_id, "level": "control" }),
    )
    .await
    .expect("control");
    let clicked = dispatch(
        &service,
        "dimo.browser",
        "act",
        json!({
            "tabId": tab_id,
            "kind": "click",
            "generation": "w.1.0",
            "ref": "e1"
        }),
    )
    .await
    .expect("click");
    assert_eq!(clicked["ok"], true);
    let stale = dispatch(
        &service,
        "dimo.browser",
        "act",
        json!({ "tabId": tab_id, "kind": "click", "ref": "e1" }),
    )
    .await
    .expect_err("generation required");
    assert_eq!(stale.code(), "browser_invalid");
}

struct EvalRecorder {
    last: Mutex<String>,
}

#[async_trait]
impl NativeTabs for EvalRecorder {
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
    async fn eval(&self, _tab_id: &str, expression: &str) -> Result<String, BrowserHostError> {
        *self.last.lock().expect("eval") = expression.to_owned();
        Ok("started".into())
    }
    async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
        Ok("https://example.test/".into())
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
    async fn inject(&self, _tab_id: &str, script: &str) -> Result<(), BrowserHostError> {
        *self.last.lock().expect("eval") = script.to_owned();
        Ok(())
    }
}

#[tokio::test]
async fn pick_start_arms_the_injected_picker() {
    let native = Arc::new(EvalRecorder {
        last: Mutex::new(String::new()),
    });
    let service = BrowserService::new(native.clone(), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/" }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap();
    dispatch(
        &service,
        "dimo.browser",
        "pick.start",
        json!({ "tabId": tab_id }),
    )
    .await
    .expect("pick");
    let script = native.last.lock().expect("eval").clone();
    assert!(script.contains("__codegSend"));
    assert!(script.contains("__codegPicker.start"));
}

#[tokio::test]
async fn settings_profiles_and_host_rules_are_enforced() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let updated = dispatch(
        &service,
        "dimo.browser",
        "settings.set",
        json!({
            "hostRules": [
                { "pattern": "blocked.example", "action": "block" }
            ],
            "evalEnabled": true,
            "evalApproval": "silent"
        }),
    )
    .await
    .expect("settings.set");
    assert_eq!(updated["evalEnabled"], true);
    assert_eq!(updated["evalApproval"], "silent");

    let blocked = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://blocked.example/path" }),
    )
    .await
    .expect_err("blocked domain refused");
    assert_eq!(blocked.code(), "browser_blocked_by_policy");

    let created_profile = dispatch(
        &service,
        "dimo.browser",
        "profile.create",
        json!({ "label": "Work Account" }),
    )
    .await
    .expect("profile.create");
    assert_eq!(created_profile["id"], "work-account");
    assert_eq!(created_profile["label"], "Work Account");

    let listed = dispatch(&service, "dimo.browser", "profile.list", json!({}))
        .await
        .expect("profile.list");
    assert_eq!(listed["profiles"].as_array().unwrap().len(), 2);

    let default_remove = dispatch(
        &service,
        "dimo.browser",
        "profile.remove",
        json!({ "profileId": "default" }),
    )
    .await
    .expect_err("default profile cannot be removed");
    assert_eq!(default_remove.code(), "browser_invalid");

    let removed = dispatch(
        &service,
        "dimo.browser",
        "profile.remove",
        json!({ "profileId": "work-account" }),
    )
    .await
    .expect("profile.remove");
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["profiles"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn settings_page_values_reach_tab_create_and_agent_tools() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let updated = dispatch(
        &service,
        "dimo.browser",
        "settings.set",
        json!({
            "newTabProfile": "ephemeral",
            "defaultGrant": "read",
            "hostRules": [
                { "pattern": "https://*.example.com:8443", "action": "system" },
                { "pattern": "blocked.example", "action": "block" }
            ]
        }),
    )
    .await
    .expect("settings.set");
    assert_eq!(updated["newTabProfile"], "ephemeral");
    assert_eq!(updated["defaultGrant"], "read");
    assert_eq!(updated["devtools"], true);
    assert_eq!(updated["evalEnabled"], true);
    assert_eq!(updated["hostRules"].as_array().unwrap().len(), 2);

    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/" }),
    )
    .await
    .expect("open");
    assert_eq!(tab["grant"]["level"], "read");
    assert_eq!(tab["profileId"], "ephemeral");

    let external = dispatch(
        &service,
        "dimo.browser",
        "tab.navigate",
        json!({ "tabId": tab["tabId"], "url": "https://a.example.com:8443/login" }),
    )
    .await
    .expect_err("system rule");
    assert_eq!(external.code(), "browser_use_system_browser");

    dispatch(
        &service,
        "dimo.browser",
        "settings.set",
        json!({ "toolsEnabled": false, "evalEnabled": false }),
    )
    .await
    .expect("disable tools");
    let unshared = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/next", "grant": "control" }),
    )
    .await
    .expect("open unshared");
    assert!(unshared["grant"].is_null());
    let refused = dispatch(
        &service,
        "dimo.browser",
        "snapshot",
        json!({ "tabId": unshared["tabId"] }),
    )
    .await
    .expect_err("tools off");
    assert_eq!(refused.code(), "browser_tools_disabled");

    dispatch(
        &service,
        "dimo.browser",
        "settings.set",
        json!({ "toolsEnabled": true, "evalEnabled": false, "defaultGrant": "control" }),
    )
    .await
    .expect("eval off");
    let shared = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/eval" }),
    )
    .await
    .expect("open shared");
    let eval_off = dispatch(
        &service,
        "dimo.browser",
        "eval.run",
        json!({
            "tabId": shared["tabId"],
            "code": "1+1",
            "evalApproval": "silent"
        }),
    )
    .await
    .expect_err("eval disabled");
    assert_eq!(eval_off.code(), "browser_eval_disabled");

    dispatch(
        &service,
        "dimo.browser",
        "settings.set",
        json!({ "evalEnabled": true, "evalApproval": "silent" }),
    )
    .await
    .expect("silent eval");
    let ran = dispatch(
        &service,
        "dimo.browser",
        "eval.run",
        json!({
            "tabId": shared["tabId"],
            "code": "1+1",
            "evalApproval": "ask"
        }),
    )
    .await
    .expect("setting silent wins over the request");
    assert_eq!(ran["tabId"], shared["tabId"]);
}

#[tokio::test]
async fn console_ring_reads_and_clears_on_navigation() {
    let service = BrowserService::new(Arc::new(MemoryNative), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/" }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap();

    dispatch(
        &service,
        "dimo.browser",
        "console.push",
        json!({
            "tabId": tab_id,
            "level": "warn",
            "text": "deprecation warning",
            "line": 12
        }),
    )
    .await
    .expect("push warn");
    dispatch(
        &service,
        "dimo.browser",
        "console.push",
        json!({
            "tabId": tab_id,
            "level": "error",
            "source": "error",
            "text": "ReferenceError: x is not defined",
            "line": 42
        }),
    )
    .await
    .expect("push error");

    let errors_only = dispatch(
        &service,
        "dimo.browser",
        "console.read",
        json!({ "tabId": tab_id, "minLevel": "error" }),
    )
    .await
    .expect("read errors");
    let entries = errors_only["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["text"], "ReferenceError: x is not defined");

    dispatch(
        &service,
        "dimo.browser",
        "tab.navigate",
        json!({ "tabId": tab_id, "url": "https://example.test/next" }),
    )
    .await
    .expect("navigate");
    let after_nav = dispatch(
        &service,
        "dimo.browser",
        "console.read",
        json!({ "tabId": tab_id }),
    )
    .await
    .expect("read after nav");
    assert_eq!(after_nav["entries"].as_array().unwrap().len(), 0);
}

struct CaptureNative {
    evals: Mutex<Vec<String>>,
}

impl CaptureNative {
    fn sample_png_bytes() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(120, 80, image::Rgba([40, 120, 220, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .expect("encode png");
        out
    }
}

#[async_trait]
impl NativeTabs for CaptureNative {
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
    async fn eval(&self, _tab_id: &str, expression: &str) -> Result<String, BrowserHostError> {
        self.evals
            .lock()
            .expect("evals")
            .push(expression.to_owned());
        Ok(
            r#"{"url":"https://example.test/","viewport":{"width":120,"height":80,"dpr":1}}"#
                .into(),
        )
    }
    async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
        Ok("https://example.test/".into())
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
        Ok(Self::sample_png_bytes())
    }
}

#[tokio::test]
async fn prefer_and_burst_contact_sheet_screenshot_work() {
    let native = Arc::new(CaptureNative {
        evals: Mutex::new(Vec::new()),
    });
    let service = BrowserService::new(native.clone(), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/" }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap();

    let pref = dispatch(
        &service,
        "dimo.browser",
        "prefer",
        json!({
            "tabId": tab_id,
            "reducedMotion": true,
            "colorScheme": "dark"
        }),
    )
    .await
    .expect("prefer");
    assert_eq!(pref["ok"], true);
    assert_eq!(pref["reducedMotion"], true);
    assert_eq!(pref["colorScheme"], "dark");

    let burst = dispatch(
        &service,
        "dimo.browser",
        "screenshot",
        json!({
            "tabId": tab_id,
            "overMs": 100,
            "everyMs": 50,
            "reducedMotion": true,
            "colorScheme": "light"
        }),
    )
    .await
    .expect("burst screenshot");
    assert_eq!(burst["framesCount"], 3);
    assert_eq!(burst["overMs"], 100);
    assert_eq!(burst["everyMs"], 50);
    assert_eq!(burst["timestampsMs"], json!([0, 50, 100]));
    assert_eq!(burst["columns"], 2);
    assert_eq!(burst["rows"], 2);
    assert!(burst["data"].as_str().is_some_and(|s| !s.is_empty()));

    let evals = native.evals.lock().expect("evals");
    assert!(evals.iter().any(|e| e.contains("__dimoPreferState")));
}

#[tokio::test]
async fn reset_local_data_closes_live_tabs_and_resets_native_runtime() {
    #[derive(Default)]
    struct ResetTrackingNative {
        closed: Mutex<Vec<String>>,
        reset_calls: Mutex<usize>,
    }

    #[async_trait]
    impl NativeTabs for ResetTrackingNative {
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
        async fn close(&self, tab_id: &str) -> Result<(), BrowserHostError> {
            self.closed.lock().unwrap().push(tab_id.to_owned());
            Ok(())
        }
        async fn reset_all(&self) -> Result<(), BrowserHostError> {
            *self.reset_calls.lock().unwrap() += 1;
            Ok(())
        }
        async fn set_bounds(
            &self,
            _tab_id: &str,
            _bounds: &BrowserBounds,
        ) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn eval(
            &self,
            _tab_id: &str,
            _expression: &str,
        ) -> Result<String, BrowserHostError> {
            Ok("{}".into())
        }
        async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
            Ok("https://example.test/".into())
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
        async fn set_device(
            &self,
            _tab_id: &str,
            _device: &str,
        ) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn inject(&self, _tab_id: &str, _script: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
    }

    let native = Arc::new(ResetTrackingNative::default());
    let service = BrowserService::new(native.clone(), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/" }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap().to_owned();

    service.reset_local_data().await;

    assert_eq!(*native.closed.lock().unwrap(), vec![tab_id]);
    assert_eq!(*native.reset_calls.lock().unwrap(), 1);
    let listed = dispatch(&service, "dimo.browser", "tab.list", json!({}))
        .await
        .expect("list after reset");
    assert_eq!(listed["tabs"], json!([]));
}

#[tokio::test]
async fn surface_set_serializes_with_close_and_rejects_stale_seq() {
    use tokio::sync::Notify;

    struct OrderingNative {
        events: Mutex<Vec<String>>,
        close_gate: Arc<Notify>,
        close_started: Arc<Notify>,
    }

    #[async_trait]
    impl NativeTabs for OrderingNative {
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
            self.events.lock().unwrap().push("navigate".into());
            Ok(())
        }
        async fn close(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
            self.events.lock().unwrap().push("close:start".into());
            self.close_started.notify_one();
            self.close_gate.notified().await;
            self.events.lock().unwrap().push("close:end".into());
            Ok(())
        }
        async fn set_bounds(
            &self,
            _tab_id: &str,
            bounds: &BrowserBounds,
        ) -> Result<(), BrowserHostError> {
            self.events
                .lock()
                .unwrap()
                .push(format!("bounds:{}", bounds.visible));
            Ok(())
        }
        async fn eval(
            &self,
            _tab_id: &str,
            _expression: &str,
        ) -> Result<String, BrowserHostError> {
            Ok("{}".into())
        }
        async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
            Ok("https://example.test/".into())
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
        async fn set_device(
            &self,
            _tab_id: &str,
            _device: &str,
        ) -> Result<(), BrowserHostError> {
            Ok(())
        }
        async fn inject(&self, _tab_id: &str, _script: &str) -> Result<(), BrowserHostError> {
            Ok(())
        }
    }

    let close_gate = Arc::new(Notify::new());
    let close_started = Arc::new(Notify::new());
    let native = Arc::new(OrderingNative {
        events: Mutex::new(Vec::new()),
        close_gate: Arc::clone(&close_gate),
        close_started: Arc::clone(&close_started),
    });
    let service = Arc::new(BrowserService::new(native.clone(), true));
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/" }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap().to_owned();

    // Newer seq hides the tab; older seq trying to show it must be ignored.
    dispatch(
        &service,
        "dimo.browser",
        "surface.set",
        json!({
            "tabId": tab_id,
            "seq": 2,
            "bounds": { "x": 0, "y": 0, "width": 1, "height": 1, "scale": 1, "visible": false }
        }),
    )
    .await
    .expect("hide");
    dispatch(
        &service,
        "dimo.browser",
        "surface.set",
        json!({
            "tabId": tab_id,
            "seq": 1,
            "bounds": { "x": 10, "y": 10, "width": 800, "height": 600, "scale": 1, "visible": true }
        }),
    )
    .await
    .expect("stale show");
    assert_eq!(*native.events.lock().unwrap(), vec!["bounds:false"]);

    // Starting tab.close must block any concurrent surface.set from resurrecting bounds.
    let svc_close = Arc::clone(&service);
    let close_tab_id = tab_id.clone();
    let close_task = tokio::spawn(async move {
        dispatch(
            &svc_close,
            "dimo.browser",
            "tab.close",
            json!({ "tabId": close_tab_id }),
        )
        .await
    });
    close_started.notified().await;

    let res = dispatch(
        &service,
        "dimo.browser",
        "surface.set",
        json!({
            "tabId": tab_id,
            "seq": 3,
            "bounds": { "x": 10, "y": 10, "width": 800, "height": 600, "scale": 1, "visible": true }
        }),
    )
    .await;
    assert!(res.is_err(), "surface.set during/after tab.close must fail");
    close_gate.notify_one();
    close_task.await.unwrap().expect("close");

    assert_eq!(
        *native.events.lock().unwrap(),
        vec!["bounds:false", "close:start", "close:end"]
    );
}

#[tokio::test]
async fn tab_create_with_open_in_ui_false_skips_tab_open_notification() {
    let native = Arc::new(RecordingNative {
        bounds: Mutex::new(Vec::new()),
        events: Mutex::new(Vec::new()),
    });
    let service = BrowserService::new(native.clone(), true);

    let created = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({
            "url": "https://example.test/",
            "openInUi": false,
            "bounds": {
                "x": 0.0,
                "y": 0.0,
                "width": 1.0,
                "height": 1.0,
                "scale": 1.0,
                "visible": false
            }
        }),
    )
    .await
    .expect("tab.create should succeed");

    assert!(created["tabId"].as_str().is_some());
    let emitted = native.events.lock().expect("events");
    assert!(
        emitted
            .iter()
            .all(|event| event.get("kind").and_then(Value::as_str) != Some("tab.open")),
        "UI-initiated tab.create with openInUi=false must not emit tab.open: {emitted:?}"
    );
}

#[tokio::test]
async fn eval_ask_timeout_task_abandons_unanswered_slot() {
    let evals = crate::confirm::EvalConsent::new();
    let rx = evals.arm("tab-1", "req-timeout".into()).expect("arm tab-1");
    spawn_eval_ask_timeout(
        evals.clone(),
        "req-timeout".into(),
        rx,
        std::time::Duration::from_millis(25),
    );

    assert_eq!(
        evals.arm("tab-2", "req-busy".into()).err(),
        Some(AskRefused::Busy)
    );

    tokio::time::sleep(std::time::Duration::from_millis(80)).await;

    assert_eq!(
        evals.arm("tab-1", "req-cool".into()).err(),
        Some(AskRefused::CoolingDown),
        "timed-out tab must enter decline cooldown"
    );
    assert!(
        evals.arm("tab-2", "req-after-timeout".into()).is_ok(),
        "global EvalConsent slot must be freed after eval_ask TTL expires"
    );
}

#[tokio::test]
async fn eval_run_cancellation_releases_pending_consent_slot() {
    let native = Arc::new(RecordingNative {
        bounds: Mutex::new(Vec::new()),
        events: Mutex::new(Vec::new()),
    });
    let service = Arc::new(BrowserService::new(native.clone(), true));

    let tab1_json = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/one", "openInUi": false }),
    )
    .await
    .expect("create tab1");
    let tab2_json = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/two", "openInUi": false }),
    )
    .await
    .expect("create tab2");

    let tab1_id = tab1_json["tabId"].as_str().unwrap().to_owned();
    let tab2_id = tab2_json["tabId"].as_str().unwrap().to_owned();
    let tab1 = service.tab(&tab1_id).expect("tab1 exists");

    // Start eval_run awaiting user consent, then cancel/drop the task mid-flight.
    let svc_clone = Arc::clone(&service);
    let tab1_clone = tab1.clone();
    let handle = tokio::spawn(async move {
        let _ = eval_run(&svc_clone, &tab1_clone, "document.title", false).await;
    });

    // Wait until eval_run arms the pending slot and emits eval.request.
    for _ in 0..50 {
        let requested = native
            .events
            .lock()
            .expect("events")
            .iter()
            .any(|event| event.get("kind").and_then(Value::as_str) == Some("eval.request"));
        if requested {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(
        service.evals.arm(&tab2_id, "probe".into()).err(),
        Some(AskRefused::Busy),
        "slot must be held while eval_run is awaiting consent"
    );

    handle.abort();
    let _ = handle.await;

    assert!(
        service.evals.arm(&tab2_id, "after-cancel".into()).is_ok(),
        "dropping/cancelling eval_run must release the global EvalConsent slot via RAII Drop"
    );
}

struct CapturingNative {
    png: Vec<u8>,
}

#[async_trait]
impl NativeTabs for CapturingNative {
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
        Ok(
            r#"{"url":"https://example.test/","viewport":{"width":16,"height":12,"dpr":1,"scrollX":0,"scrollY":0}}"#
                .into(),
        )
    }
    async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
        Ok("https://example.test/".into())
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
async fn screenshot_writes_file_when_out_path_provided() {
    let mut png = Vec::new();
    let img = image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 255]));
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("encode test png");

    let service = BrowserService::new(Arc::new(CapturingNative { png }), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/" }),
    )
    .await
    .expect("create tab");
    let tab_id = tab["tabId"].as_str().unwrap();
    dispatch(
        &service,
        "dimo.browser",
        "grant.set",
        json!({ "tabId": tab_id, "level": "read" }),
    )
    .await
    .expect("grant read");

    let dir = tempfile::tempdir().expect("tempdir");
    let out_file = dir.path().join("nested").join("shot.png");
    let res = dispatch(
        &service,
        "dimo.browser",
        "screenshot",
        json!({ "tabId": tab_id, "outPath": out_file.to_string_lossy() }),
    )
    .await
    .expect("screenshot with outPath");

    assert_eq!(res["ok"], true);
    assert_eq!(res["tabId"], tab_id);
    assert_eq!(res["mime"], "image/png");
    assert_eq!(res["width"], 4);
    assert_eq!(res["height"], 3);
    assert_eq!(res["url"], "https://example.test/");
    assert!(res.get("data").is_none(), "must not dump base64 data to response");

    let written = std::fs::read(&out_file).expect("written screenshot file");
    assert_eq!(res["bytes"].as_u64(), Some(written.len() as u64));
    assert!(written.starts_with(b"\x89PNG\r\n\x1a\n"), "file must be valid PNG");
}
