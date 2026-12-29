use agents::{AgentSessionControlsSnapshot, normalize_agent_controls_snapshot};
use workspace_utils::ui_locale;

// Keep the process-wide locale switch isolated from other test binaries.
#[test]
fn saved_controls_follow_the_language_but_keep_labels_from_agents() {
    let mut controls: AgentSessionControlsSnapshot = serde_json::from_value(serde_json::json!({
        "modes": [],
        "config_options": [
            { "key": "effort", "label": "推理强度" },
            { "key": "service_tier", "label": "速度" },
            { "key": "effort", "label": "Thinking" },
            { "key": "custom", "label": "速度" },
        ],
    }))
    .unwrap();
    for (language, expected) in [
        ("en", ["Reasoning effort", "Speed", "Thinking", "速度"]),
        ("zh-CN", ["推理强度", "速度", "Thinking", "速度"]),
    ] {
        ui_locale::refresh(Some(language));
        normalize_agent_controls_snapshot("codex", &mut controls);
        let labels: Vec<_> = controls
            .config_options
            .iter()
            .map(|option| option.label.as_str())
            .collect();
        assert_eq!(labels, expected);
    }
}
