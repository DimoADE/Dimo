use std::{fs, path::Path};

use serde_json::{Map, Value};

use super::{
    model::{
        CapabilityRequest, InvocationDefinition, InvocationKind, PackageSkill, PackageWarning,
        PluginEntrypoints, RuntimeContribution, RuntimeInstall, default_permission_trust_tier,
        external_runtime_target,
    },
    product_contract::safe_relative_path,
    v4_contract::{compiled_worker_runtime, worker_frame_bytes},
};
use crate::PluginError;

pub(super) fn parse_entrypoints(
    root: &Path,
    object: &Map<String, Value>,
    warnings: &mut Vec<PackageWarning>,
) -> PluginEntrypoints {
    let Some(value) = object.get("entrypoints") else {
        return PluginEntrypoints::default();
    };
    let Some(entrypoints) = value.as_object() else {
        warnings.push(PackageWarning {
            code: "entrypoint_invalid".to_owned(),
            message: "`entrypoints` must be an object".to_owned(),
            contribution: None,
        });
        return PluginEntrypoints::default();
    };
    let mut parsed = PluginEntrypoints::default();
    for (key, target) in [("worker", &mut parsed.worker), ("app", &mut parsed.app)] {
        let Some(value) = entrypoints.get(key) else {
            continue;
        };
        if key == "app" {
            if let Some(styles_path) = value
                .as_object()
                .and_then(|entrypoint| entrypoint.get("styles"))
                .and_then(Value::as_str)
            {
                if safe_relative_path(styles_path) && root.join(styles_path).is_file() {
                    parsed.app_styles = Some(styles_path.to_owned());
                } else {
                    warnings.push(PackageWarning {
                        code: "entrypoint_invalid".to_owned(),
                        message: "ignored missing or unsafe `app.styles` entrypoint".to_owned(),
                        contribution: Some("app".to_owned()),
                    });
                }
            }
            if value.as_object().is_some_and(|entrypoint| {
                entrypoint.get("root").is_none()
                    && entrypoint.get("entry").is_none()
                    && entrypoint.get("styles").is_some()
            }) {
                continue;
            }
        }
        let Some(path) = Some(value).and_then(|value| {
            value.as_str().or_else(|| {
                let entrypoint = value.as_object()?;
                if key == "worker" {
                    entrypoint.get("path")?.as_str()
                } else {
                    entrypoint
                        .get("root")
                        .or_else(|| entrypoint.get("entry"))?
                        .as_str()
                }
            })
        }) else {
            warnings.push(PackageWarning {
                code: "entrypoint_invalid".to_owned(),
                message: format!("`{key}` entrypoint requires a string path"),
                contribution: Some(key.to_owned()),
            });
            continue;
        };
        let target_exists = if key == "app" {
            root.join(path).is_dir() || root.join(path).is_file()
        } else {
            root.join(path).is_file()
        };
        if safe_relative_path(path) && target_exists {
            *target = Some(path.to_owned());
            if key == "worker" {
                parsed.worker_runtime = value
                    .as_object()
                    .and_then(|entrypoint| compiled_worker_runtime(entrypoint).ok());
                if let Some(entrypoint) = value.as_object() {
                    parsed.worker_max_frame_bytes = worker_frame_bytes(entrypoint);
                }
            }
            if key == "app" {
                let document = value
                    .as_object()
                    .and_then(|entrypoint| entrypoint.get("document"))
                    .and_then(Value::as_str);
                if let Some(document) = document {
                    let full_document = root.join(path).join(document);
                    if safe_relative_path(document) && full_document.is_file() {
                        parsed.app_document = Some(document.to_owned());
                    } else {
                        warnings.push(PackageWarning {
                            code: "entrypoint_invalid".to_owned(),
                            message: "ignored missing or unsafe `app.document` entrypoint"
                                .to_owned(),
                            contribution: Some("app".to_owned()),
                        });
                    }
                }
            }
        } else {
            warnings.push(PackageWarning {
                code: "entrypoint_invalid".to_owned(),
                message: format!("ignored missing or unsafe `{key}` entrypoint"),
                contribution: Some(key.to_owned()),
            });
        }
    }
    parsed
}

pub(super) fn parse_permissions(
    object: &Map<String, Value>,
    warnings: &mut Vec<PackageWarning>,
) -> Vec<CapabilityRequest> {
    let Some(value) = object.get("permissions") else {
        return Vec::new();
    };
    if let Some(permissions) = value.as_array() {
        return permissions
            .iter()
            .filter_map(|permission| serde_json::from_value(permission.clone()).ok())
            .collect();
    }
    let Some(permissions) = value.as_object() else {
        warnings.push(PackageWarning {
            code: "permissions_invalid".to_owned(),
            message: "ignored invalid permission declarations".to_owned(),
            contribution: None,
        });
        return Vec::new();
    };
    permissions
        .iter()
        .map(|(capability, scope)| CapabilityRequest {
            id: capability.replace('.', "-"),
            capability: capability.clone(),
            scope: scope.clone(),
            reason: String::new(),
            optional: false,
            trust_tier: default_permission_trust_tier(),
        })
        .collect()
}

pub(super) fn required_string(
    object: &Map<String, Value>,
    key: &str,
) -> Result<String, PluginError> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| PluginError::invalid_manifest(format!("missing non-empty string `{key}`")))
}

pub(super) fn parse_or_discover_skills(
    root: &Path,
    object: &Map<String, Value>,
    warnings: &mut Vec<PackageWarning>,
) -> Result<Vec<PackageSkill>, PluginError> {
    if let Some(value) = canonical_contribution(object, "agent.skills")
        .or_else(|| agent_contribution(object, "skills"))
    {
        let Some(items) = value.as_array() else {
            warnings.push(PackageWarning {
                code: "skills_invalid".to_owned(),
                message: "`skills` must be an array; falling back to discovery".to_owned(),
                contribution: None,
            });
            return discover_skills(root);
        };
        let mut skills = Vec::new();
        for item in items {
            let parsed = match item {
                Value::String(path) => skill_from_path(path),
                Value::Object(skill) => skill
                    .get("path")
                    .and_then(Value::as_str)
                    .and_then(skill_from_path)
                    .map(|mut parsed| {
                        parsed.domain = skill
                            .get("domain")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|domain| !domain.is_empty())
                            .map(str::to_owned);
                        parsed
                    }),
                _ => None,
            };
            match parsed {
                Some(mut skill) if safe_relative_path(&skill.path) => {
                    let declared = root.join(&skill.path);
                    if declared.is_dir() && declared.join("SKILL.md").is_file() {
                        skill.path = format!("{}/SKILL.md", skill.path.trim_end_matches('/'));
                        skills.push(skill);
                    } else if declared.is_file() {
                        skills.push(skill);
                    } else {
                        warnings.push(PackageWarning {
                            code: "skill_invalid".to_owned(),
                            message: "ignored invalid or missing Skill contribution".to_owned(),
                            contribution: Some(skill.id),
                        });
                    }
                }
                _ => warnings.push(PackageWarning {
                    code: "skill_invalid".to_owned(),
                    message: "ignored invalid or missing Skill contribution".to_owned(),
                    contribution: None,
                }),
            }
        }
        return Ok(skills);
    }
    discover_skills(root)
}

fn discover_skills(root: &Path) -> Result<Vec<PackageSkill>, PluginError> {
    let skills_root = root.join("skills");
    if !skills_root.is_dir() {
        return Ok(Vec::new());
    }
    let mut skills = Vec::new();
    let entries = fs::read_dir(&skills_root)
        .map_err(|error| PluginError::io("discover plugin Skills", error))?;
    for entry in entries {
        let entry = entry.map_err(|error| PluginError::io("read Skill entry", error))?;
        if !entry.path().is_dir() {
            continue;
        }
        let skill_path = entry.path().join("SKILL.md");
        if skill_path.is_file() {
            let id = entry.file_name().to_string_lossy().into_owned();
            skills.push(PackageSkill {
                path: format!("skills/{id}/SKILL.md"),
                id,
                domain: None,
            });
        }
    }
    skills.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(skills)
}

fn skill_from_path(path: &str) -> Option<PackageSkill> {
    let declared = Path::new(path);
    let id = if declared.file_name()?.to_str()? == "SKILL.md" {
        declared.parent()?.file_name()?.to_str()?.to_owned()
    } else {
        declared.file_name()?.to_str()?.to_owned()
    };
    Some(PackageSkill {
        id,
        path: path.to_owned(),
        domain: None,
    })
}

pub(super) fn parse_runtimes(
    object: &Map<String, Value>,
    warnings: &mut Vec<PackageWarning>,
) -> Vec<RuntimeContribution> {
    let Some(items) = object
        .get("runtimes")
        .or_else(|| {
            object
                .get("contributes")
                .and_then(Value::as_object)
                .and_then(|contributes| contributes.get("runtimes"))
        })
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut runtimes = Vec::new();
    for item in items {
        let contribution = item.as_object().and_then(|runtime| {
            let id = runtime.get("id")?.as_str()?.to_owned();
            let command = runtime
                .get("command")
                .or_else(|| runtime.get("entrypoint"))?
                .as_str()?
                .to_owned();
            let (install, target, content_digest) = if let Some(install) = runtime.get("install") {
                (
                    serde_json::from_value::<RuntimeInstall>(install.clone()).ok()?,
                    external_runtime_target(),
                    String::new(),
                )
            } else if runtime.get("kind").and_then(Value::as_str) == Some("existing") {
                (
                    RuntimeInstall::Existing,
                    current_runtime_target(),
                    String::new(),
                )
            } else {
                let target = current_runtime_target();
                let distribution = runtime
                    .get("distributions")
                    .and_then(Value::as_object)
                    .and_then(|items| items.get(&target))?
                    .as_object()?;
                let sha256 = distribution.get("sha256")?.as_str()?.to_owned();
                (
                    RuntimeInstall::Binary {
                        url: distribution.get("url")?.as_str()?.to_owned(),
                        sha256: Some(sha256.clone()),
                    },
                    target,
                    format!("sha256:{sha256}"),
                )
            };
            let version = runtime
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let probe = runtime
                .get("probe")
                .and_then(|value| {
                    value.as_array().or_else(|| {
                        value
                            .as_object()
                            .and_then(|probe| probe.get("argv"))
                            .and_then(Value::as_array)
                    })
                })
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            Some(RuntimeContribution {
                id,
                command,
                version,
                target,
                content_digest,
                probe,
                install,
            })
        });
        match contribution {
            Some(runtime) => runtimes.push(runtime),
            None => {
                let id = item.get("id").and_then(Value::as_str).map(str::to_owned);
                warnings.push(PackageWarning {
                    code: "runtime_unsupported".to_owned(),
                    message: "ignored invalid or unsupported Runtime contribution".to_owned(),
                    contribution: id,
                });
            }
        }
    }
    runtimes
}

fn current_runtime_target() -> String {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    format!("{os}-{arch}")
}

pub(super) fn agent_contribution<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Option<&'a Value> {
    object.get(key).or_else(|| {
        object
            .get("contributes")
            .and_then(Value::as_object)
            .and_then(|contributes| contributes.get("agent"))
            .and_then(Value::as_object)
            .and_then(|agent| agent.get(key))
    })
}

pub(super) fn canonical_contribution<'a>(
    object: &'a Map<String, Value>,
    key: &str,
) -> Option<&'a Value> {
    object
        .get("contributes")
        .and_then(Value::as_object)
        .and_then(|contributes| contributes.get(key))
}

pub(super) fn parse_canonical_invocations(
    object: &Map<String, Value>,
    warnings: &mut Vec<PackageWarning>,
) -> Vec<InvocationDefinition> {
    let Some(items) = canonical_contribution(object, "agent.invocations").and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut invocations = Vec::new();
    for item in items {
        let Some(definition) = item.as_object() else {
            warnings.push(invalid_invocation_warning(None));
            continue;
        };
        let Some(id) = definition.get("id").and_then(Value::as_str) else {
            warnings.push(invalid_invocation_warning(None));
            continue;
        };
        let label = definition
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned();
        let prompt = definition
            .get("promptBlocks")
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|block| block.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let required_skills = definition
            .get("requires")
            .and_then(Value::as_object)
            .and_then(|requires| requires.get("skills"))
            .map(|value| string_array(Some(value)))
            .unwrap_or_default();
        let required_runtimes = definition
            .get("requires")
            .and_then(Value::as_object)
            .and_then(|requires| requires.get("runtimes"))
            .map(|value| string_array(Some(value)))
            .unwrap_or_default();
        let skill = required_skills.first().cloned();
        let handler = definition
            .get("handler")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let artifact_intent = definition
            .get("artifactIntent")
            .and_then(Value::as_object)
            .and_then(|intent| {
                Some(crate::ArtifactIntent {
                    media_types: string_array(intent.get("mediaTypes")),
                    provider: intent.get("previewProvider")?.as_str()?.to_owned(),
                })
            });
        let kinds = definition
            .get("entrypoints")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|value| match value {
                "action" => Some(InvocationKind::Action),
                "command" => Some(InvocationKind::Command),
                _ => None,
            });
        for kind in kinds {
            invocations.push(InvocationDefinition {
                id: id.to_owned(),
                label: label.clone(),
                prompt: prompt.clone(),
                skill: skill.clone(),
                required_skills: required_skills.clone(),
                required_runtimes: required_runtimes.clone(),
                handler: handler.clone(),
                artifact_intent: artifact_intent.clone(),
                kind,
            });
        }
    }
    invocations
}

pub(super) fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub(super) fn parse_invocations(
    value: Option<&Value>,
    kind: InvocationKind,
    warnings: &mut Vec<PackageWarning>,
) -> Vec<InvocationDefinition> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut invocations = Vec::new();
    for item in items {
        let Some(object) = item.as_object() else {
            warnings.push(invalid_invocation_warning(None));
            continue;
        };
        let Some(id) = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
        else {
            warnings.push(invalid_invocation_warning(None));
            continue;
        };
        let label = object
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned();
        let prompt = object
            .get("prompt")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                object
                    .get("promptBlocks")
                    .and_then(Value::as_array)
                    .map(|blocks| {
                        blocks
                            .iter()
                            .filter_map(|block| block.get("text").and_then(Value::as_str))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
            })
            .unwrap_or_default();
        let skill = object
            .get("skill")
            .and_then(Value::as_str)
            .map(str::to_owned);
        invocations.push(InvocationDefinition {
            id: id.to_owned(),
            label,
            prompt,
            required_skills: skill.iter().cloned().collect(),
            required_runtimes: Vec::new(),
            skill,
            handler: object
                .get("handler")
                .and_then(Value::as_str)
                .map(str::to_owned),
            artifact_intent: None,
            kind,
        });
    }
    invocations
}

fn invalid_invocation_warning(id: Option<String>) -> PackageWarning {
    PackageWarning {
        code: "invocation_invalid".to_owned(),
        message: "ignored invalid PluginAction or Plugin Command contribution".to_owned(),
        contribution: id,
    }
}
