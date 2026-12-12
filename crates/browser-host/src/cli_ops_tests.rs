use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};

use super::url_matches_expected;
use crate::{
    BrowserBounds, BrowserHostError, BrowserService, BrowserSettings, EvalApprovalMode, NativeTabs,
    dispatch,
};

struct DeepeningMockNative {
    url: Mutex<String>,
    eval_log: Mutex<Vec<String>>,
    notifications: Mutex<Vec<Value>>,
    png: Option<Vec<u8>>,
}

impl DeepeningMockNative {
    fn new(url: &str) -> Self {
        const VALID_1X1_PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        Self {
            url: Mutex::new(url.to_owned()),
            eval_log: Mutex::new(Vec::new()),
            notifications: Mutex::new(Vec::new()),
            png: Some(VALID_1X1_PNG.to_vec()),
        }
    }
}

#[async_trait]
impl NativeTabs for DeepeningMockNative {
    async fn open(
        &self,
        _tab_id: &str,
        url: &str,
        _bounds: &BrowserBounds,
        _profile_id: &str,
    ) -> Result<(), BrowserHostError> {
        *self.url.lock().unwrap() = url.to_owned();
        Ok(())
    }
    async fn navigate(&self, _tab_id: &str, url: &str) -> Result<(), BrowserHostError> {
        *self.url.lock().unwrap() = url.to_owned();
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
        self.eval_log.lock().unwrap().push(expression.to_owned());
        let current = self.url.lock().unwrap().clone();
        if expression.contains(".act(") {
            return Ok(json!({ "ok": true, "url": current }).to_string());
        }
        if expression.contains("DataTransfer") {
            return Ok(json!({ "ok": true, "count": 1, "url": current }).to_string());
        }
        if expression.contains("__dimoDialogState") {
            return Ok(json!({ "ok": true, "lastDialog": null }).to_string());
        }
        if expression.contains("selectorMatched") {
            return Ok(json!({
                "selectorMatched": true,
                "textMatched": true,
                "readyState": "complete",
                "url": current,
            })
            .to_string());
        }
        if expression.contains("localStorage") || expression.contains("sessionStorage") {
            return Ok(json!({ "ok": true, "key": "theme", "value": "dark" }).to_string());
        }
        if expression.contains("document.cookie") {
            return Ok(json!({
                "ok": true,
                "cookies": [{ "name": "sid", "value": "abc", "domain": "example.test" }],
                "url": current,
            })
            .to_string());
        }
        if expression.contains("__dimoAnnotations") {
            return Ok(json!({
                "annotations": [{ "id": "a1", "text": "check header" }],
                "url": current,
                "title": "Example",
            })
            .to_string());
        }
        Ok(json!({ "ok": true, "kind": "string", "value": "42" }).to_string())
    }
    async fn current_url(&self, _tab_id: &str) -> Result<String, BrowserHostError> {
        Ok(self.url.lock().unwrap().clone())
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
        self.png
            .clone()
            .ok_or_else(|| BrowserHostError::new("browser_unavailable", "no png"))
    }
    fn notify(&self, payload: Value) {
        self.notifications.lock().unwrap().push(payload);
    }
}

#[test]
fn expect_url_exact_and_prefix_matching() {
    assert!(url_matches_expected(
        "https://example.test/app/settings",
        "https://example.test/app/settings"
    ));
    assert!(url_matches_expected(
        "https://example.test/app/settings?tab=1",
        "https://example.test/app"
    ));
    assert!(url_matches_expected(
        "https://example.test",
        "https://example.test/"
    ));
    assert!(!url_matches_expected(
        "https://evil.test/phish",
        "https://example.test/"
    ));
}

#[tokio::test]
async fn expect_url_guard_rejects_mismatched_act_eval_and_upload() {
    let native = Arc::new(DeepeningMockNative::new("https://example.test/dashboard"));
    let service = BrowserService::new(native, true);
    service.apply_settings(BrowserSettings {
        eval_approval: EvalApprovalMode::Silent,
        ..Default::default()
    });
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/dashboard", "waitForLoad": false }),
    )
    .await
    .expect("create tab");
    let tab_id = tab["tabId"].as_str().unwrap().to_owned();

    // Matching prefix succeeds on act.
    let ok_act = dispatch(
        &service,
        "dimo.browser",
        "act",
        json!({
            "tab_id": tab_id,
            "kind": "click",
            "generation": "doc.1.1.0",
            "ref": "e1",
            "expect_url": "https://example.test/"
        }),
    )
    .await
    .expect("matching prefix");
    assert_eq!(ok_act["ok"], true);

    // Mismatched expectUrl fails with browser_url_mismatch.
    let err_act = dispatch(
        &service,
        "dimo.browser",
        "act",
        json!({
            "tabId": tab_id,
            "kind": "type",
            "generation": "doc.1.1.0",
            "ref": "e2",
            "text": "hi",
            "expectUrl": "https://other.test/login"
        }),
    )
    .await
    .expect_err("must reject mismatch");
    assert_eq!(err_act.code(), "browser_url_mismatch");

    // Mismatched expect_url fails on eval.run.
    let err_eval = dispatch(
        &service,
        "dimo.browser",
        "eval.run",
        json!({
            "tab_id": tab_id,
            "code": "1+1",
            "expect_url": "https://other.test/"
        }),
    )
    .await
    .expect_err("must reject mismatch on eval");
    assert_eq!(err_eval.code(), "browser_url_mismatch");

    // Mismatched expect_url fails on browser_upload.
    let tmp = tempfile::NamedTempFile::new().expect("tmp");
    std::fs::write(tmp.path(), b"hello").expect("write");
    let err_upload = dispatch(
        &service,
        "dimo.browser",
        "browser_upload",
        json!({
            "tab_id": tab_id,
            "ref": "e3",
            "files": [tmp.path().to_string_lossy()],
            "expect_url": "https://other.test/"
        }),
    )
    .await
    .expect_err("must reject mismatch on upload");
    assert_eq!(err_upload.code(), "browser_url_mismatch");
}

#[tokio::test]
async fn all_eight_deepened_browser_operations_work_through_dispatch() {
    let native = Arc::new(DeepeningMockNative::new("https://example.test/form"));
    let service = BrowserService::new(native.clone(), true);
    let tab = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/form", "waitForLoad": false }),
    )
    .await
    .expect("open");
    let tab_id = tab["tabId"].as_str().unwrap().to_owned();
    service.commit_url(&tab_id, "https://example.test/form");

    // 1. browser_upload
    let tmp = tempfile::NamedTempFile::new().expect("tmp");
    std::fs::write(tmp.path(), b"sample-file-content").expect("write");
    let uploaded = dispatch(
        &service,
        "dimo.browser",
        "browser_upload",
        json!({
            "tab_id": tab_id,
            "ref": "e1",
            "files": [tmp.path().to_string_lossy()],
            "expect_url": "https://example.test/"
        }),
    )
    .await
    .expect("upload");
    assert_eq!(uploaded["ok"], true);
    assert_eq!(uploaded["files"].as_array().unwrap().len(), 1);

    // 2. browser_dialog
    let dialog = dispatch(
        &service,
        "dimo.browser",
        "browser_dialog",
        json!({ "tab_id": tab_id, "action": "accept", "text": "confirmed" }),
    )
    .await
    .expect("dialog");
    assert_eq!(dialog["ok"], true);
    assert_eq!(dialog["action"], "accept");

    // 3. browser_wait
    let waited = dispatch(
        &service,
        "dimo.browser",
        "browser_wait",
        json!({
            "tab_id": tab_id,
            "selector": "#submit",
            "text": "Submit",
            "url": "https://example.test/",
            "idle": true,
            "timeout_ms": 2000
        }),
    )
    .await
    .expect("wait");
    assert_eq!(waited["matched"], true);

    // 4. browser_storage
    let storage = dispatch(
        &service,
        "dimo.browser",
        "browser_storage",
        json!({ "tab_id": tab_id, "area": "local", "action": "get", "key": "theme" }),
    )
    .await
    .expect("storage");
    assert_eq!(storage["value"], "dark");

    // 5. browser_cookie
    let cookie = dispatch(
        &service,
        "dimo.browser",
        "browser_cookie",
        json!({ "tab_id": tab_id, "action": "list" }),
    )
    .await
    .expect("cookie");
    assert_eq!(cookie["cookies"][0]["name"], "sid");

    // 6. browser_pdf (to disk and inline base64)
    let pdf_dir = tempfile::tempdir().expect("pdf dir");
    let pdf_path = pdf_dir.path().join("out.pdf");
    let pdf = dispatch(
        &service,
        "dimo.browser",
        "browser_pdf",
        json!({ "tab_id": tab_id, "out_path": pdf_path.to_string_lossy() }),
    )
    .await
    .expect("pdf");
    assert_eq!(pdf["ok"], true);
    let written = std::fs::read(&pdf_path).expect("read pdf");
    assert!(written.starts_with(b"%PDF-1.4"));
    assert!(written.ends_with(b"%%EOF\n"));

    // 7. browser_profile (create -> list -> set -> delete)
    let created = dispatch(
        &service,
        "dimo.browser",
        "browser_profile",
        json!({ "action": "create", "name": "Work" }),
    )
    .await
    .expect("create profile");
    assert_eq!(created["profile"]["id"], "work");
    let set_res = dispatch(
        &service,
        "dimo.browser",
        "browser_profile",
        json!({ "action": "set", "name": "work", "tab_id": tab_id }),
    )
    .await
    .expect("set profile");
    assert_eq!(set_res["profileId"], "work");
    let deleted = dispatch(
        &service,
        "dimo.browser",
        "browser_profile",
        json!({ "action": "delete", "name": "work" }),
    )
    .await
    .expect("delete profile");
    assert_eq!(deleted["deleted"], true);

    // 8. browser_annotations (reopen tab since profile delete closed the work tab)
    let tab2 = dispatch(
        &service,
        "dimo.browser",
        "tab.create",
        json!({ "url": "https://example.test/form", "waitForLoad": false }),
    )
    .await
    .expect("reopen");
    let tab2_id = tab2["tabId"].as_str().unwrap().to_owned();
    service.push_tab_annotation(&tab2_id, json!({ "id": "host-1", "text": "pin note" }));
    let ann = dispatch(
        &service,
        "dimo.browser",
        "browser_annotations",
        json!({ "tab_id": tab2_id }),
    )
    .await
    .expect("annotations");
    assert_eq!(ann["count"], 2);
}
