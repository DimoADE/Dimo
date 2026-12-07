use std::collections::VecDeque;

use serde::Serialize;

/// One abnormal Worker exit, kept so the plugin detail panel can show evidence
/// after the fact instead of asking the user to reproduce it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCrash {
    pub plugin_id: String,
    pub message: String,
    pub at_unix_ms: u64,
}

pub fn subscribe_worker_crashes() -> tokio::sync::broadcast::Receiver<String> {
    worker_crash_bus().subscribe()
}

fn worker_crash_bus() -> &'static tokio::sync::broadcast::Sender<String> {
    static BUS: std::sync::OnceLock<tokio::sync::broadcast::Sender<String>> =
        std::sync::OnceLock::new();
    BUS.get_or_init(|| tokio::sync::broadcast::channel(64).0)
}

pub fn record_plugin_crash(plugin_id: &str, message: impl Into<String>) {
    let _ = worker_crash_bus().send(plugin_id.to_owned());
    let Ok(mut crashes) = PLUGIN_CRASHES.lock() else {
        return;
    };
    crashes.push(PluginCrash {
        plugin_id: plugin_id.to_owned(),
        message: message.into(),
        at_unix_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
    });
    let overflow = crashes.len().saturating_sub(MAX_PLUGIN_CRASHES);
    if overflow > 0 {
        crashes.drain(0..overflow);
    }
}

pub fn recent_plugin_crashes(plugin_id: &str) -> Vec<PluginCrash> {
    let Ok(crashes) = PLUGIN_CRASHES.lock() else {
        return Vec::new();
    };
    crashes
        .iter()
        .filter(|crash| crash.plugin_id == plugin_id)
        .cloned()
        .collect()
}

pub fn clear_plugin_crashes(plugin_id: &str) {
    let Ok(mut crashes) = PLUGIN_CRASHES.lock() else {
        return;
    };
    crashes.retain(|crash| crash.plugin_id != plugin_id);
}

const MAX_PLUGIN_CRASHES: usize = 50;

static PLUGIN_CRASHES: std::sync::Mutex<Vec<PluginCrash>> = std::sync::Mutex::new(Vec::new());

const MAX_PLUGIN_LOG_LINES: usize = 2000;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginLogLine {
    pub seq: u64,
    pub plugin_id: String,
    pub stream: String,
    pub text: String,
    pub at_unix_ms: u64,
}

struct PluginLogBuffer {
    seq: u64,
    lines: VecDeque<PluginLogLine>,
}

static PLUGIN_LOGS: std::sync::Mutex<PluginLogBuffer> = std::sync::Mutex::new(PluginLogBuffer {
    seq: 0,
    lines: VecDeque::new(),
});

pub fn record_plugin_log(plugin_id: &str, stream: &str, text: impl Into<String>) {
    let Ok(mut logs) = PLUGIN_LOGS.lock() else {
        return;
    };
    logs.seq += 1;
    let seq = logs.seq;
    logs.lines.push_back(PluginLogLine {
        seq,
        plugin_id: plugin_id.to_owned(),
        stream: stream.to_owned(),
        text: text.into(),
        at_unix_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
    });
    while logs.lines.len() > MAX_PLUGIN_LOG_LINES {
        logs.lines.pop_front();
    }
}

pub fn recent_plugin_logs(plugin_id: &str, after: u64) -> Vec<PluginLogLine> {
    let Ok(logs) = PLUGIN_LOGS.lock() else {
        return Vec::new();
    };
    logs.lines
        .iter()
        .filter(|line| line.plugin_id == plugin_id && line.seq > after)
        .cloned()
        .collect()
}
