//! Zero-latency bundled session controls synthesis for dedicated native engines.
//!
//! Produces the same `AgentSessionControlsSnapshot` structure (`modes`, `model`,
//! `effort`, `capabilities`, `available_commands`) as `seed_native_session_controls`
//! without spawning any child process or requiring an active `EngineHandle`.

use std::collections::HashMap;

use serde_json::Value;

use crate::{
    AgentAvailableCommand, AgentSessionConfigChoice, AgentSessionConfigOption,
    AgentSessionControlsSnapshot, AgentSessionMode,
    conversation::{AcpCapabilitySnapshot, AgentPromptCapabilities, DeliveryChannel},
    engine::{EngineModelInfo, EngineRegistry, EngineRuntimePreference, NativeEngineDriver},
};

/// Builds an `AgentSessionControlsSnapshot` from a native engine driver's static
/// capabilities, a model list, and launch environment overrides without touching
/// any live process.
pub fn build_native_controls_snapshot(
    driver: &dyn NativeEngineDriver,
    models: &[EngineModelInfo],
    env: &HashMap<String, String>,
    yolo: bool,
) -> AgentSessionControlsSnapshot {
    let engine_caps = driver.capabilities();

    let modes: Vec<AgentSessionMode> = engine_caps
        .modes
        .modes
        .iter()
        .map(|choice| AgentSessionMode {
            id: choice.id.clone(),
            label: choice.label.clone(),
            description: choice
                .description
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string),
        })
        .collect();

    let current_mode = if yolo {
        engine_caps.modes.yolo_mode_id.clone()
    } else {
        engine_caps.modes.default_mode_id.clone()
    };

    let mut effective_models = models.to_vec();
    driver.apply_env_to_models(&mut effective_models, env);

    let default_model_env = env
        .get("DIMO_DEFAULT_MODEL")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| driver.resolve_default_model(env));

    let mut config_options = Vec::new();

    if !modes.is_empty() {
        let mode_choices = modes
            .iter()
            .map(|mode| AgentSessionConfigChoice {
                value: Value::String(mode.id.clone()),
                label: mode.label.clone(),
                description: mode.description.clone(),
            })
            .collect();
        config_options.push(AgentSessionConfigOption {
            key: "mode".to_string(),
            label: "Mode".to_string(),
            description: None,
            category: Some("mode".to_string()),
            value: Some(Value::String(current_mode.clone())),
            choices: mode_choices,
            dependency: None,
        });
    }

    let mut model_choices: Vec<AgentSessionConfigChoice> = effective_models
        .iter()
        .filter(|m| !m.id.trim().is_empty())
        .map(|m| AgentSessionConfigChoice {
            value: Value::String(m.id.clone()),
            label: m.label.clone(),
            description: m
                .description
                .as_deref()
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_string),
        })
        .collect();
    if let Some(pref) = default_model_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !model_choices.iter().any(|c| c.value.as_str() == Some(pref))
    {
        model_choices.insert(
            0,
            AgentSessionConfigChoice {
                value: Value::String(pref.to_string()),
                label: pref.to_string(),
                description: None,
            },
        );
    }
    let mut current_model_id: Option<String> = None;
    if !model_choices.is_empty() {
        let current_model = default_model_env
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                effective_models
                    .iter()
                    .find(|m| m.is_default)
                    .map(|m| m.id.clone())
            })
            .or_else(|| model_choices[0].value.as_str().map(str::to_string))
            .unwrap_or_default();
        current_model_id = Some(current_model.clone());
        config_options.push(AgentSessionConfigOption {
            key: "model".to_string(),
            label: "Model".to_string(),
            description: None,
            category: Some("model".to_string()),
            value: Some(Value::String(current_model)),
            choices: model_choices,
            dependency: None,
        });
    }

    if let Some(effort_spec) = engine_caps.effort.as_ref() {
        let to_config_choices = |choices: &[crate::engine::EngineSelectChoice]| {
            choices
                .iter()
                .map(|choice| AgentSessionConfigChoice {
                    value: Value::String(choice.id.clone()),
                    label: choice.label.clone(),
                    description: choice
                        .description
                        .as_deref()
                        .map(str::trim)
                        .filter(|d| !d.is_empty())
                        .map(str::to_string),
                })
                .collect::<Vec<_>>()
        };
        let fallback_choices = to_config_choices(&effort_spec.choices);
        let has_per_model_efforts = effective_models
            .iter()
            .any(|m| !m.supported_efforts.is_empty());
        let dependency = if has_per_model_efforts {
            let mut by_model = std::collections::BTreeMap::new();
            for model in &effective_models {
                let choices = if model.supported_efforts.is_empty() {
                    fallback_choices.clone()
                } else {
                    to_config_choices(&model.supported_efforts)
                };
                by_model.insert(model.id.clone(), choices);
            }
            if let Some(ref cur) = current_model_id
                && !by_model.contains_key(cur)
            {
                by_model.insert(cur.clone(), fallback_choices.clone());
            }
            Some(crate::events::AgentSessionConfigDependency {
                parent_key: "model".to_string(),
                choices_by_parent_value: by_model,
            })
        } else {
            None
        };
        let active_model = current_model_id
            .as_deref()
            .and_then(|id| effective_models.iter().find(|m| m.id == id));
        let effort_choices = active_model
            .filter(|m| !m.supported_efforts.is_empty())
            .map(|m| to_config_choices(&m.supported_efforts))
            .unwrap_or(fallback_choices);
        let default_value = active_model
            .and_then(|m| m.default_effort.clone())
            .filter(|eff| effort_choices.iter().any(|c| c.value.as_str() == Some(eff)))
            .or_else(|| {
                effort_choices
                    .iter()
                    .any(|c| c.value.as_str() == Some(effort_spec.default_value.as_str()))
                    .then(|| effort_spec.default_value.clone())
            })
            .or_else(|| {
                effort_choices
                    .first()
                    .and_then(|c| c.value.as_str().map(str::to_string))
            })
            .unwrap_or_else(|| effort_spec.default_value.clone());
        config_options.push(AgentSessionConfigOption {
            key: "effort".to_string(),
            label: crate::localized_text::EFFORT_LABEL.to_string(),
            description: None,
            category: Some("thought_level".to_string()),
            value: Some(Value::String(default_value)),
            choices: effort_choices,
            dependency,
        });
    }

    let has_service_tiers = effective_models.iter().any(|m| !m.service_tiers.is_empty());
    if has_service_tiers {
        let to_tier_choices = |choices: &[crate::engine::EngineSelectChoice]| {
            choices
                .iter()
                .map(|choice| AgentSessionConfigChoice {
                    value: Value::String(choice.id.clone()),
                    label: choice.label.clone(),
                    description: choice
                        .description
                        .as_deref()
                        .map(str::trim)
                        .filter(|d| !d.is_empty())
                        .map(str::to_string),
                })
                .collect::<Vec<_>>()
        };
        let mut by_model = std::collections::BTreeMap::new();
        for model in &effective_models {
            if !model.service_tiers.is_empty() {
                by_model.insert(model.id.clone(), to_tier_choices(&model.service_tiers));
            }
        }
        let active_model = current_model_id
            .as_deref()
            .and_then(|id| effective_models.iter().find(|m| m.id == id));
        let active_choices = active_model
            .filter(|m| !m.service_tiers.is_empty())
            .map(|m| to_tier_choices(&m.service_tiers))
            .unwrap_or_default();
        let default_tier = active_model
            .and_then(|m| m.default_service_tier.clone())
            .filter(|tier| {
                active_choices
                    .iter()
                    .any(|c| c.value.as_str() == Some(tier))
            })
            .or_else(|| {
                active_choices
                    .first()
                    .and_then(|c| c.value.as_str().map(str::to_string))
            })
            .unwrap_or_else(|| "default".to_string());
        config_options.push(AgentSessionConfigOption {
            key: "service_tier".to_string(),
            label: crate::localized_text::SPEED_LABEL.to_string(),
            description: None,
            category: Some("service_tier".to_string()),
            value: Some(Value::String(default_tier)),
            choices: active_choices,
            dependency: Some(crate::events::AgentSessionConfigDependency {
                parent_key: "model".to_string(),
                choices_by_parent_value: by_model,
            }),
        });
    }

    let available_commands: Vec<AgentAvailableCommand> = engine_caps
        .default_commands
        .iter()
        .map(|cmd| AgentAvailableCommand {
            name: cmd.name.clone(),
            description: (!cmd.description.trim().is_empty()).then(|| cmd.description.clone()),
            input_schema: None,
        })
        .collect();

    let capabilities = AcpCapabilitySnapshot {
        protocol_version: Some("native-v1".to_string()),
        prompt: AgentPromptCapabilities {
            text: true,
            image: true,
            audio: false,
            resource: true,
            resource_link: true,
        },
        load_session: true,
        resume_session: true,
        close_session: true,
        fork_session: engine_caps.supports_native_fork,
        list_sessions: false,
        delete_session: false,
        steering: engine_caps.supports_native_steer,
        delivery_channel: DeliveryChannel::Native,
        terminal: true,
        additional_directories: true,
        filesystem_requests: true,
        mcp_stdio: true,
        mcp_http: true,
        mcp_sse: true,
        modes: modes.clone(),
        current_mode: Some(current_mode.clone()),
        config_options: config_options.clone(),
        available_commands: available_commands.clone(),
        ..Default::default()
    };

    AgentSessionControlsSnapshot {
        modes,
        current_mode: Some(current_mode),
        config_options,
        capabilities: Some(capabilities),
        available_commands: Some(available_commands),
        ..Default::default()
    }
}

/// Returns the zero-latency bundled baseline controls snapshot for a dedicated
/// native engine (ClaudeCode, Codex) when no persisted catalog exists yet.
/// Returns `None` for ACP-only agents (e.g. Antigravity) or engines without a
/// bundled model list.
pub fn bundled_controls_snapshot(
    agent_id: &str,
    env: &HashMap<String, String>,
    yolo: bool,
) -> Option<AgentSessionControlsSnapshot> {
    let driver = EngineRegistry::bundled().resolve_driver_for_agent(
        agent_id,
        EngineRuntimePreference::NativeFirst,
        None,
    )?;
    let models = driver.bundled_models();
    if models.is_empty() {
        return None;
    }
    Some(build_native_controls_snapshot(
        driver.as_ref(),
        &models,
        env,
        yolo,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{CatalogRefreshPolicy, catalog_refresh_policy_for_agent};

    #[test]
    fn bundled_controls_snapshot_returns_complete_controls_for_claude_and_codex() {
        let env = HashMap::new();
        for agent_id in ["claude_code", "codex"] {
            let snapshot = bundled_controls_snapshot(agent_id, &env, false)
                .unwrap_or_else(|| panic!("expected bundled baseline for {agent_id}"));
            assert!(!snapshot.modes.is_empty(), "expected modes for {agent_id}");
            let expected_highest = if agent_id == "claude_code" {
                "bypassPermissions"
            } else {
                "full-access"
            };
            assert_eq!(
                snapshot.current_mode.as_deref(),
                Some(expected_highest),
                "bundled baseline should default to highest permission mode for {agent_id}"
            );
            assert!(
                snapshot
                    .config_options
                    .iter()
                    .any(|o| o.key == "model" && !o.choices.is_empty()),
                "expected model choices for {agent_id}"
            );
            assert!(
                snapshot
                    .config_options
                    .iter()
                    .any(|o| o.key == "effort" && !o.choices.is_empty()),
                "expected effort choices for {agent_id}"
            );
            if agent_id == "codex" {
                let effort = snapshot
                    .config_options
                    .iter()
                    .find(|o| o.key == "effort")
                    .expect("codex effort option");
                let ids: Vec<&str> = effort
                    .choices
                    .iter()
                    .filter_map(|c| c.value.as_str())
                    .collect();
                assert!(
                    ids.contains(&"max") && ids.contains(&"ultra"),
                    "codex baseline effort must include max and ultra, got {ids:?}"
                );
            }
        }
    }

    #[test]
    fn native_controls_snapshot_emits_per_model_effort_dependency_when_models_advertise_efforts() {
        let driver = EngineRegistry::bundled()
            .resolve_driver_for_agent("codex", EngineRuntimePreference::NativeFirst, None)
            .expect("codex driver");
        let models = vec![
            crate::engine::EngineModelInfo {
                id: "gpt-5.6-sol".to_string(),
                label: "GPT-5.6 Sol".to_string(),
                description: None,
                is_default: true,
                supported_efforts: vec![
                    crate::engine::EngineSelectChoice {
                        id: "high".to_string(),
                        label: "High".to_string(),
                        description: None,
                    },
                    crate::engine::EngineSelectChoice {
                        id: "max".to_string(),
                        label: "Max".to_string(),
                        description: None,
                    },
                    crate::engine::EngineSelectChoice {
                        id: "ultra".to_string(),
                        label: "Ultra".to_string(),
                        description: None,
                    },
                ],
                default_effort: Some("high".to_string()),
                service_tiers: vec![
                    crate::engine::EngineSelectChoice {
                        id: "default".to_string(),
                        label: "Standard".to_string(),
                        description: None,
                    },
                    crate::engine::EngineSelectChoice {
                        id: "fast".to_string(),
                        label: "Fast".to_string(),
                        description: None,
                    },
                ],
                default_service_tier: Some("default".to_string()),
            },
            crate::engine::EngineModelInfo {
                id: "gpt-5.4".to_string(),
                label: "GPT-5.4".to_string(),
                description: None,
                is_default: false,
                supported_efforts: vec![
                    crate::engine::EngineSelectChoice {
                        id: "medium".to_string(),
                        label: "Medium".to_string(),
                        description: None,
                    },
                    crate::engine::EngineSelectChoice {
                        id: "xhigh".to_string(),
                        label: "Extra High".to_string(),
                        description: None,
                    },
                ],
                default_effort: Some("medium".to_string()),
                service_tiers: Vec::new(),
                default_service_tier: None,
            },
        ];

        let env = HashMap::from([("DIMO_DEFAULT_MODEL".to_string(), "gpt-5.6-sol".to_string())]);
        let snapshot = build_native_controls_snapshot(driver.as_ref(), &models, &env, false);
        let effort = snapshot
            .config_options
            .iter()
            .find(|o| o.key == "effort")
            .expect("effort option");
        let top_ids: Vec<&str> = effort
            .choices
            .iter()
            .filter_map(|c| c.value.as_str())
            .collect();
        assert_eq!(top_ids, vec!["high", "max", "ultra"]);
        let dep = effort
            .dependency
            .as_ref()
            .expect("model -> effort dependency");
        assert_eq!(dep.parent_key, "model");
        let sol_ids: Vec<&str> = dep.choices_by_parent_value["gpt-5.6-sol"]
            .iter()
            .filter_map(|c| c.value.as_str())
            .collect();
        let gpt54_ids: Vec<&str> = dep.choices_by_parent_value["gpt-5.4"]
            .iter()
            .filter_map(|c| c.value.as_str())
            .collect();
        assert_eq!(sol_ids, vec!["high", "max", "ultra"]);
        assert_eq!(gpt54_ids, vec!["medium", "xhigh"]);
    }

    #[test]
    fn bundled_controls_snapshot_returns_none_for_acp_agents() {
        let env = HashMap::new();
        assert!(bundled_controls_snapshot("antigravity", &env, false).is_none());
        assert!(bundled_controls_snapshot("opencode", &env, false).is_none());
        assert_eq!(
            catalog_refresh_policy_for_agent("antigravity"),
            CatalogRefreshPolicy::PassiveOnly
        );
        assert_eq!(
            catalog_refresh_policy_for_agent("claude_code"),
            CatalogRefreshPolicy::BackgroundNativeProbe
        );
        assert_eq!(
            catalog_refresh_policy_for_agent("codex"),
            CatalogRefreshPolicy::BackgroundNativeProbe
        );
    }
}
