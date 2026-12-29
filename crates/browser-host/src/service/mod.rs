use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Value, json};
use tokio::sync::Notify;
use url::Url;
use uuid::Uuid;

use crate::{
    agent::{self, SnapshotRequest, SnapshotViewport},
    capture::{self, CaptureFormat, CaptureRegion, CaptureRequest},
    confirm::{AskRefused, EvalConsent},
    console::{ConsoleLevel, ConsoleLine, ConsoleQuery, ConsoleRing, ConsoleSource},
    error::BrowserHostError,
    eval::{self, BadCode},
    grant::{AgentGrant, GrantLevel, origin_of},
    policy::{self, BrowserPolicy, HostRule, HostRuleAction},
    types::{
        BrowserAction, BrowserBounds, BrowserCapabilities, BrowserProfileRecord,
        BrowserProxyCapability, BrowserSettings, BrowserTab, EvalApprovalMode, SurfaceOverride,
    },
};

#[async_trait]
pub trait NativeTabs: Send + Sync {
    async fn open(
        &self,
        tab_id: &str,
        url: &str,
        bounds: &BrowserBounds,
        profile_id: &str,
    ) -> Result<(), BrowserHostError>;
    async fn navigate(&self, tab_id: &str, url: &str) -> Result<(), BrowserHostError>;
    async fn close(&self, tab_id: &str) -> Result<(), BrowserHostError>;
    async fn set_bounds(
        &self,
        tab_id: &str,
        bounds: &BrowserBounds,
    ) -> Result<(), BrowserHostError>;
    async fn eval(&self, tab_id: &str, expression: &str) -> Result<String, BrowserHostError>;
    async fn current_url(&self, tab_id: &str) -> Result<String, BrowserHostError>;
    async fn go_back(&self, tab_id: &str) -> Result<(), BrowserHostError>;
    async fn go_forward(&self, tab_id: &str) -> Result<(), BrowserHostError>;
    async fn reload(&self, tab_id: &str) -> Result<(), BrowserHostError>;
    async fn hard_reload(&self, _tab_id: &str) -> Result<(), BrowserHostError> {
        Err(BrowserHostError::new(
            "browser_unavailable",
            "hard reload unavailable",
        ))
    }
    async fn set_display(&self, _tab_id: &str, _display: Value) -> Result<(), BrowserHostError> {
        Err(BrowserHostError::new(
            "browser_unavailable",
            "page display unavailable",
        ))
    }
    async fn control_download(
        &self,
        _tab_id: &str,
        _id: &str,
        _action: &str,
    ) -> Result<(), BrowserHostError> {
        Err(BrowserHostError::new(
            "browser_unavailable",
            "download controls unavailable",
        ))
    }
    async fn set_zoom(&self, tab_id: &str, factor: f64) -> Result<(), BrowserHostError>;
    async fn open_devtools(&self, tab_id: &str) -> Result<(), BrowserHostError>;
    async fn set_device(&self, tab_id: &str, device: &str) -> Result<(), BrowserHostError>;
    async fn inject(&self, tab_id: &str, script: &str) -> Result<(), BrowserHostError>;
    async fn freeze_frame(
        &self,
        _tab_id: &str,
    ) -> Result<Option<crate::FrozenFrame>, BrowserHostError> {
        Ok(None)
    }
    async fn capture_png(&self, tab_id: &str) -> Result<Vec<u8>, BrowserHostError> {
        if let Some(frame) = self.freeze_frame(tab_id).await? {
            return base64::engine::general_purpose::STANDARD
                .decode(frame.data.trim())
                .map_err(|error| BrowserHostError::new("browser_read_failed", error.to_string()));
        }
        Err(BrowserHostError::new(
            "browser_unavailable",
            "screenshots are not available on this surface",
        ))
    }
    async fn print_to_pdf(&self, _tab_id: &str) -> Result<Option<Vec<u8>>, BrowserHostError> {
        Ok(None)
    }
    /// Optional native Chromium cookie-jar bridge (supports `HttpOnly`, `Secure`,
    /// `SameSite`, and cross-path cookies via Electron `session.cookies`). Returns
    /// `Ok(None)` when the surface does not implement native cookie access, allowing
    /// callers to fall back to `document.cookie`.
    async fn cookies_op(
        &self,
        _tab_id: &str,
        _request: Value,
    ) -> Result<Option<Value>, BrowserHostError> {
        Ok(None)
    }
    async fn clear_profile(&self, _profile_id: &str) -> Result<(), BrowserHostError> {
        Ok(())
    }
    async fn remove_profile(&self, _profile_id: &str) -> Result<(), BrowserHostError> {
        Ok(())
    }
    async fn reset_all(&self) -> Result<(), BrowserHostError> {
        Ok(())
    }
    fn downloads_dir(&self) -> Option<String> {
        None
    }
    fn proxy_capability(&self) -> BrowserProxyCapability {
        BrowserProxyCapability::default()
    }
    fn supports_page_load_events(&self) -> bool {
        false
    }
    fn notify(&self, _payload: Value) {}
    async fn stop(&self, tab_id: &str) -> Result<(), BrowserHostError> {
        self.inject(tab_id, "window.stop()").await
    }
    async fn find(
        &self,
        tab_id: &str,
        query: &str,
        forward: bool,
    ) -> Result<bool, BrowserHostError> {
        let encoded = serde_json::to_string(query).unwrap_or_else(|_| "\"\"".to_string());
        let back = if forward { "false" } else { "true" };
        let script = format!(
            "(function(){{try{{if(!{encoded}){{var s=window.getSelection&&window.getSelection();if(s)s.removeAllRanges();return true;}}return window.find({encoded},false,{back},true,false,true,false);}}catch(e){{return false;}}}})()"
        );
        let raw = self.eval(tab_id, &script).await.unwrap_or_default();
        Ok(raw.trim().eq_ignore_ascii_case("true"))
    }
}

pub struct UnavailableNative;

#[async_trait]
impl NativeTabs for UnavailableNative {
    async fn open(
        &self,
        _tab_id: &str,
        _url: &str,
        _bounds: &BrowserBounds,
        _profile_id: &str,
    ) -> Result<(), BrowserHostError> {
        Err(BrowserHostError::new(
            "browser_unavailable",
            "native browser tabs are not available on this Host",
        ))
    }

    async fn navigate(&self, _tab_id: &str, _url: &str) -> Result<(), BrowserHostError> {
        self.open("", "", &BrowserBounds::default(), "").await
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
        Err(BrowserHostError::new(
            "browser_unavailable",
            "native browser tabs are not available on this Host",
        ))
    }

    async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
        Err(BrowserHostError::new(
            "browser_unavailable",
            "native browser tabs are not available on this Host",
        ))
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

struct TabRecord {
    tab: BrowserTab,
    bounds: BrowserBounds,
    last_surface_seq: u64,
    surface_lock: Arc<tokio::sync::Mutex<()>>,
    incarnation: u64,
    nav_epoch: u64,
    /// Standing share for this tab. Origin changes rebind the grant; only
    /// `grant.set` or a `none` default turns sharing off.
    share_level: GrantLevel,
    console: ConsoleRing,
    dialog_disposition: Option<(String, Option<String>)>,
    annotations: Vec<Value>,
    project_id: Option<String>,
}

pub struct BrowserService {
    occupant: Mutex<Option<String>>,
    tabs: Mutex<HashMap<String, TabRecord>>,
    evals: EvalConsent,
    native: Arc<dyn NativeTabs>,
    available: bool,
    policy: BrowserPolicy,
    settings: Mutex<BrowserSettings>,
    load_notify: Notify,
    userdata: crate::userdata::UserDataManager,
}

impl BrowserService {
    pub fn new(native: Arc<dyn NativeTabs>, available: bool) -> Self {
        Self::with_data_dir(native, available, None)
    }

    pub fn with_data_dir(
        native: Arc<dyn NativeTabs>,
        available: bool,
        data_dir: Option<std::path::PathBuf>,
    ) -> Self {
        Self {
            occupant: Mutex::new(None),
            tabs: Mutex::new(HashMap::new()),
            evals: EvalConsent::new(),
            native,
            available,
            policy: BrowserPolicy::load(),
            settings: Mutex::new(BrowserSettings::default()),
            load_notify: Notify::new(),
            userdata: crate::userdata::UserDataManager::new(data_dir),
        }
    }

    pub fn unavailable() -> Self {
        Self::new(Arc::new(UnavailableNative), false)
    }

    pub(crate) fn userdata(&self) -> &crate::userdata::UserDataManager {
        &self.userdata
    }

    pub(crate) fn get_tab(&self, tab_id: &str) -> Result<BrowserTab, BrowserHostError> {
        self.tab(tab_id)
    }

    pub(crate) fn native_handle(&self) -> &dyn NativeTabs {
        self.native.as_ref()
    }

    pub fn tab_project_id(&self, tab_id: &str) -> Option<String> {
        self.tabs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(tab_id)
            .and_then(|record| record.project_id.clone())
    }

    pub fn set_tab_project_id(&self, tab_id: &str, project_id: Option<String>) {
        if let Some(record) = self
            .tabs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(tab_id)
        {
            record.project_id = project_id;
        }
    }

    pub fn policy(&self) -> &BrowserPolicy {
        &self.policy
    }

    pub fn is_available(&self) -> bool {
        self.available && self.policy.enabled()
    }

    /// Resolves the target tab (explicit `tab_id` or the sole open tab) and enforces
    /// `GrantLevel::Control` for agent-initiated mutations such as `browser_navigate` /
    /// `browser_close_tab`.
    pub fn require_agent_control_tab(
        &self,
        explicit: Option<&str>,
        action: &str,
    ) -> Result<String, BrowserHostError> {
        let tab_id = self.resolve_tab_id(explicit)?;
        let tab = self.tab(&tab_id)?;
        self.require_grant(&tab, GrantLevel::Control, action)?;
        Ok(tab_id)
    }

    pub fn settings(&self) -> BrowserSettings {
        self.settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn apply_settings(&self, mut next: BrowserSettings) -> BrowserSettings {
        next.host_rules
            .retain(|rule| policy::valid_pattern(&rule.pattern));
        if !next.profiles.iter().any(|p| p.id == "default") {
            next.profiles.insert(0, BrowserProfileRecord::default());
        }
        if next.new_tab_profile != "ephemeral"
            && !next.profiles.iter().any(|p| p.id == next.new_tab_profile)
        {
            next.new_tab_profile = "default".to_owned();
        }
        self.policy.set_user_rules(next.host_rules.clone());
        *self.settings.lock().unwrap_or_else(|p| p.into_inner()) = next.clone();
        next
    }

    pub fn can_navigate(&self, raw_url: &str) -> bool {
        if !self.policy.enabled() {
            return false;
        }
        let Ok(parsed) = Url::parse(raw_url) else {
            return false;
        };
        if !(policy::navigation_allowed(&parsed) || policy::subframe_navigation_allowed(&parsed)) {
            return false;
        }
        !self.policy.blocked(&parsed)
    }

    /// A site rule says this URL must leave the built-in browser.
    pub fn prefers_system_browser(&self, raw_url: &str) -> bool {
        let Ok(parsed) = Url::parse(raw_url) else {
            return false;
        };
        self.policy
            .rule_for(&parsed)
            .is_some_and(|rule| rule.action == HostRuleAction::System)
    }

    pub fn begin_navigation(&self, tab_id: &str, url: &str) -> bool {
        if !self.can_navigate(url) {
            return false;
        }
        if let Ok(parsed) = Url::parse(url)
            && policy::navigation_allowed(&parsed)
            && let Some(record) = self
                .tabs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .get_mut(tab_id)
        {
            record.tab.loading = parsed.as_str() != "about:blank";
        }
        true
    }

    pub fn push_console_line(&self, tab_id: &str, line: ConsoleLine) {
        if let Some(record) = self
            .tabs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(tab_id)
        {
            record.console.push(line);
        }
    }

    pub fn update_chrome(
        &self,
        tab_id: &str,
        url: Option<&str>,
        title: Option<&str>,
        favicon: Option<&str>,
    ) {
        let mut tabs = self.tabs.lock().unwrap_or_else(|p| p.into_inner());
        let Some(record) = tabs.get_mut(tab_id) else {
            return;
        };
        if let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) {
            record.tab.title = title.to_owned();
        }
        if let Some(favicon) = favicon.map(str::trim).filter(|f| !f.is_empty()) {
            record.tab.favicon = Some(favicon.to_owned());
        }
        if let Some(url) = url.map(str::trim).filter(|u| !u.is_empty())
            && let Ok(parsed) = Url::parse(url)
            && policy::navigation_allowed(&parsed)
            && !self.policy.blocked(&parsed)
        {
            let next_origin = origin_of(&parsed);
            if let Some(origin) = next_origin
                && record.tab.origin.as_deref() != Some(origin.as_str())
            {
                record.tab.origin = Some(origin);
                Self::apply_grant(&mut record.tab, record.share_level);
                record.console.clear();
            }
            if record.tab.url != url {
                record.tab.url = url.to_owned();
                record.nav_epoch = record.nav_epoch.saturating_add(1);
            }
        }
    }

    fn claim(&self, plugin_id: &str) -> Result<(), BrowserHostError> {
        let mut occupant = self.occupant.lock().unwrap_or_else(|p| p.into_inner());
        match occupant.as_deref() {
            None => {
                *occupant = Some(plugin_id.to_owned());
                Ok(())
            }
            Some(current) if current == plugin_id => Ok(()),
            Some(_) => Err(BrowserHostError::new(
                "browser_provider_denied",
                "another plugin currently owns the browser runtime",
            )),
        }
    }

    pub async fn reset_local_data(&self) {
        let removed_tabs: Vec<(String, Arc<tokio::sync::Mutex<()>>)> = {
            let mut tabs = self.tabs.lock().unwrap_or_else(|p| p.into_inner());
            tabs.drain()
                .map(|(tab_id, record)| (tab_id, record.surface_lock))
                .collect()
        };
        self.evals.reset();
        for (tab_id, surface_lock) in removed_tabs {
            let _guard = surface_lock.lock().await;
            let _ = self.native.close(&tab_id).await;
        }
        let _ = self.native.reset_all().await;
        self.occupant
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        self.policy.set_user_rules(Vec::new());
        *self.settings.lock().unwrap_or_else(|p| p.into_inner()) = BrowserSettings::default();
        self.userdata.clear_all();
        self.load_notify.notify_waiters();
    }

    /// Register a native surface the engine already created for a page-initiated
    /// window (`target=_blank` / `window.open`). The host does not navigate it.
    pub fn adopt_tab(
        &self,
        tab_id: String,
        url: String,
        profile_id: String,
        bounds: BrowserBounds,
    ) -> BrowserTab {
        let parsed = Url::parse(&url).ok();
        let mut tab = BrowserTab {
            tab_id: tab_id.clone(),
            url: url.clone(),
            title: parsed
                .as_ref()
                .and_then(|value| value.host_str())
                .unwrap_or("Browser")
                .to_owned(),
            loading: true,
            origin: parsed.as_ref().and_then(origin_of),
            grant: None,
            profile_id,
            favicon: None,
        };
        let share_level = GrantLevel::Control;
        Self::apply_grant(&mut tab, share_level);
        let mut tabs = self.tabs.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = tabs.get(&tab_id) {
            return existing.tab.clone();
        }
        tabs.insert(
            tab_id,
            TabRecord {
                tab: tab.clone(),
                bounds,
                last_surface_seq: 0,
                surface_lock: Arc::new(tokio::sync::Mutex::new(())),
                incarnation: 1,
                nav_epoch: 0,
                share_level,
                console: ConsoleRing::default(),
                dialog_disposition: None,
                annotations: Vec::new(),
                project_id: None,
            },
        );
        tab
    }

    pub fn commit_url(&self, tab_id: &str, url: &str) {
        let Ok(parsed) = Url::parse(url) else {
            self.load_notify.notify_waiters();
            return;
        };
        if !policy::navigation_allowed(&parsed) || self.policy.blocked(&parsed) {
            self.load_notify.notify_waiters();
            return;
        }
        let mut tabs = self.tabs.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(record) = tabs.get_mut(tab_id) {
            record.tab.loading = false;
            let next_origin = origin_of(&parsed);
            let Some(origin) = next_origin else {
                drop(tabs);
                self.load_notify.notify_waiters();
                return;
            };
            if record.tab.origin.as_deref() != Some(origin.as_str()) {
                record.tab.origin = Some(origin);
                Self::apply_grant(&mut record.tab, record.share_level);
                record.console.clear();
            }
            if record.tab.url != url {
                record.console.clear();
            }
            record.tab.url = url.to_owned();
            record.nav_epoch = record.nav_epoch.saturating_add(1);
        }
        drop(tabs);
        self.load_notify.notify_waiters();
    }

    pub fn capabilities(&self) -> BrowserCapabilities {
        let settings = self.settings();
        let default_surface = if cfg!(target_os = "linux") {
            "window"
        } else {
            "child"
        };
        let surface = match settings.surface_override {
            SurfaceOverride::Window => "window",
            SurfaceOverride::Auto => default_surface,
        };
        BrowserCapabilities {
            available: self.available && self.policy.enabled(),
            platform: std::env::consts::OS.to_owned(),
            surface: surface.into(),
            profiles: true,
            doc_guest: !cfg!(target_os = "linux"),
            proxy: self.native.proxy_capability(),
            downloads_dir: self.native.downloads_dir(),
            policy: self.policy.status(),
        }
    }

    fn enforce_url_policy(&self, parsed: &Url) -> Result<(), BrowserHostError> {
        if !self.policy.enabled() {
            return Err(BrowserHostError::new(
                "browser_disabled_by_policy",
                "the built-in browser is disabled by administrator policy",
            ));
        }
        if let Some(rule) = self.policy.rule_for(parsed) {
            if rule.action == HostRuleAction::Block {
                return Err(BrowserHostError::new(
                    "browser_blocked_by_policy",
                    format!(
                        "navigation to {} is blocked by site rules (matching {})",
                        parsed, rule.pattern
                    ),
                ));
            }
            if rule.action == HostRuleAction::System {
                return Err(BrowserHostError::new(
                    "browser_use_system_browser",
                    format!(
                        "site rules open {} in the system browser (matching {})",
                        parsed, rule.pattern
                    ),
                ));
            }
        }
        Ok(())
    }

    async fn create_tab(
        &self,
        url: Option<&str>,
        profile_id: Option<&str>,
        bounds: BrowserBounds,
        grant: Option<GrantLevel>,
    ) -> Result<BrowserTab, BrowserHostError> {
        if !self.available {
            return Err(BrowserHostError::new(
                "browser_unavailable",
                "native browser tabs are not available on this Host",
            ));
        }
        let url = url.unwrap_or("about:blank");
        let parsed = Url::parse(url)
            .map_err(|error| BrowserHostError::new("browser_bad_address", error.to_string()))?;
        if !policy::open_url_allowed(&parsed) {
            return Err(BrowserHostError::new(
                "browser_bad_address",
                "only http(s) addresses or about:blank can open in a tab",
            ));
        }
        self.enforce_url_policy(&parsed)?;
        let tab_id = Uuid::new_v4().to_string();
        let settings = self.settings();
        let profile_id = profile_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or(&settings.new_tab_profile)
            .to_owned();
        self.native.open(&tab_id, url, &bounds, &profile_id).await?;
        let origin = origin_of(&parsed);
        let share_level = if !settings.tools_enabled {
            GrantLevel::None
        } else {
            grant.unwrap_or_else(|| {
                origin
                    .as_deref()
                    .and_then(|o| settings.origin_grants.get(o).copied())
                    .unwrap_or(settings.default_grant)
            })
        };
        let mut tab = BrowserTab {
            tab_id: tab_id.clone(),
            url: url.to_owned(),
            title: parsed.host_str().unwrap_or("Browser").to_owned(),
            loading: parsed.as_str() != "about:blank",
            origin,
            grant: None,
            profile_id,
            favicon: None,
        };
        Self::apply_grant(&mut tab, share_level);
        self.tabs.lock().unwrap_or_else(|p| p.into_inner()).insert(
            tab_id,
            TabRecord {
                tab: tab.clone(),
                bounds,
                last_surface_seq: 0,
                surface_lock: Arc::new(tokio::sync::Mutex::new(())),
                incarnation: 1,
                nav_epoch: 0,
                share_level,
                console: ConsoleRing::default(),
                dialog_disposition: None,
                annotations: Vec::new(),
                project_id: None,
            },
        );
        Ok(tab)
    }

    async fn wait_for_tab_settle(&self, tab_id: &str, max_wait: Duration) {
        if !self.native.supports_page_load_events() {
            return;
        }
        let deadline = tokio::time::Instant::now() + max_wait;
        loop {
            let notified = self.load_notify.notified();
            let is_loading = {
                let tabs = self.tabs.lock().unwrap_or_else(|p| p.into_inner());
                tabs.get(tab_id).is_some_and(|record| record.tab.loading)
            };
            if !is_loading {
                break;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            if tokio::time::timeout(deadline - now, notified)
                .await
                .is_err()
            {
                break;
            }
        }
        // Give SPA routers / DOMContentLoaded listeners a brief grace window to render.
        tokio::time::sleep(Duration::from_millis(60)).await;
        if let Ok(raw) = self
            .native
            .eval(
                tab_id,
                "JSON.stringify({ url: String(location.href || ''), title: String(document.title || '') })",
            )
            .await
        {
            let decoded = agent::decode_eval_result(&raw);
            if let Ok(val) = serde_json::from_str::<Value>(&decoded) {
                let page_url = val.get("url").and_then(Value::as_str);
                let page_title = val.get("title").and_then(Value::as_str);
                self.update_chrome(tab_id, page_url, page_title, None);
            }
        }
        {
            let mut tabs = self.tabs.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(record) = tabs.get_mut(tab_id) {
                record.tab.loading = false;
            }
        }
    }

    fn tab(&self, tab_id: &str) -> Result<BrowserTab, BrowserHostError> {
        self.tabs
            .lock()
            .expect("browser tabs")
            .get(tab_id)
            .map(|record| record.tab.clone())
            .ok_or_else(|| BrowserHostError::new("browser_no_such_tab", format!("no tab {tab_id}")))
    }

    fn surface_lock(&self, tab_id: &str) -> Result<Arc<tokio::sync::Mutex<()>>, BrowserHostError> {
        self.tabs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(tab_id)
            .map(|record| Arc::clone(&record.surface_lock))
            .ok_or_else(|| BrowserHostError::new("browser_no_such_tab", format!("no tab {tab_id}")))
    }

    pub(crate) fn resolve_tab_id(
        &self,
        explicit: Option<&str>,
    ) -> Result<String, BrowserHostError> {
        if let Some(tab_id) = explicit.map(str::trim).filter(|id| !id.is_empty()) {
            let _ = self.tab(tab_id)?;
            return Ok(tab_id.to_owned());
        }
        let tabs = self.tabs.lock().unwrap_or_else(|p| p.into_inner());
        if tabs.len() == 1 {
            return Ok(tabs.keys().next().expect("single tab").clone());
        }
        if tabs.is_empty() {
            return Err(BrowserHostError::new(
                "browser_no_such_tab",
                "no browser tab is open; open a tab first",
            ));
        }
        Err(BrowserHostError::new(
            "browser_invalid",
            "more than one browser tab is open; pass tabId (see browser_list_tabs)",
        ))
    }

    pub(crate) fn require_grant(
        &self,
        tab: &BrowserTab,
        required: GrantLevel,
        action: &str,
    ) -> Result<(), BrowserHostError> {
        let level = tab.grant_level();
        if !level.allows(GrantLevel::Read) {
            self.note_activity(&tab.tab_id, action, "refused");
            return Err(BrowserHostError::new(
                "browser_grant_required",
                format!(
                    "Browser tab {} is not shared. Share it from the address bar.",
                    tab.tab_id
                ),
            ));
        }
        if !level.allows(required) {
            self.note_activity(&tab.tab_id, action, "refused");
            return Err(BrowserHostError::new(
                "browser_control_required",
                format!(
                    "Browser tab {} is shared for reading only. Allow actions from the address bar.",
                    tab.tab_id
                ),
            ));
        }
        Ok(())
    }

    pub(crate) fn ensure_tools(&self) -> Result<(), BrowserHostError> {
        if self.settings().tools_enabled {
            Ok(())
        } else {
            Err(BrowserHostError::new(
                "browser_tools_disabled",
                "Agent browser tools are disabled in Settings → Browser.",
            ))
        }
    }

    fn ensure_eval(&self) -> Result<(), BrowserHostError> {
        self.ensure_tools()?;
        if self.settings().eval_enabled {
            Ok(())
        } else {
            Err(BrowserHostError::new(
                "browser_eval_disabled",
                "Running page JavaScript is disabled in Settings → Browser.",
            ))
        }
    }

    pub(crate) fn note_activity(&self, tab_id: &str, action: &str, outcome: &str) {
        self.native.notify(json!({
            "kind": "agent.activity",
            "tabId": tab_id,
            "action": action,
            "outcome": outcome,
            "at": now_ms(),
        }));
    }

    pub(crate) fn set_dialog_disposition(
        &self,
        tab_id: &str,
        action: String,
        text: Option<String>,
    ) {
        if let Some(record) = self
            .tabs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(tab_id)
        {
            record.dialog_disposition = Some((action, text));
        }
    }

    pub(crate) fn tab_annotations(&self, tab_id: &str) -> Vec<Value> {
        self.tabs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(tab_id)
            .map(|record| record.annotations.clone())
            .unwrap_or_default()
    }

    pub fn push_tab_annotation(&self, tab_id: &str, annotation: Value) {
        if let Some(record) = self
            .tabs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(tab_id)
        {
            record.annotations.push(annotation);
        }
    }

    pub(crate) fn set_tab_profile(
        &self,
        tab_id: &str,
        profile_id: &str,
    ) -> Result<(), BrowserHostError> {
        let mut tabs = self.tabs.lock().unwrap_or_else(|p| p.into_inner());
        let record = tabs.get_mut(tab_id).ok_or_else(|| {
            BrowserHostError::new("browser_no_such_tab", format!("no tab {tab_id}"))
        })?;
        record.tab.profile_id = profile_id.to_owned();
        Ok(())
    }

    pub(crate) async fn remove_tabs_for_profile(&self, profile_id: &str) {
        let removed_tabs: Vec<(String, Arc<tokio::sync::Mutex<()>>)> = {
            let mut tabs = self.tabs.lock().unwrap_or_else(|p| p.into_inner());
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
            let _ = self.native.close(&tab_id).await;
        }
    }

    fn apply_grant(tab: &mut BrowserTab, level: GrantLevel) {
        let origin = tab.origin.clone();
        tab.grant = if level == GrantLevel::None || origin.is_none() {
            None
        } else {
            Some(AgentGrant {
                level,
                origin: origin.unwrap_or_default(),
                granted_at: now_ms(),
            })
        };
    }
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

mod dispatch;
pub use dispatch::dispatch;
#[allow(unused_imports)]
use dispatch::*;

#[cfg(test)]
mod tests;
