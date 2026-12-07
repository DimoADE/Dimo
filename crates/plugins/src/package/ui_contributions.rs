use std::path::Path;

use serde_json::{Map, Value};

use super::{
    contributions::{
        APP_PANEL_SLOT, APP_TAB_SLOT, AppCommandContribution, AppComposerActionContribution,
        AppComposerSlashContribution, AppKanbanViewContribution, AppPanelContribution,
        AppRailSectionContribution, AppSettingsPageContribution, AppSettingsSectionContribution,
        AppStatusContribution, AppSurfaceContribution, AppTabContribution,
        AppTimelineCardContribution, AppToolbarContribution, CONTRIBUTION_ICONS,
        FileOpenerContribution, FileOpenerTarget, HostServiceContribution, KANBAN_VIEW_SLOT,
        PackageAppContributions, ProviderImportSourceContribution, RemoteModuleRef,
        RemoteProvisionerContribution, SETTINGS_PAGE_SLOT, SETTINGS_SECTION_SLOT,
        TIMELINE_CARD_SLOT, default_panel_position, default_provisioner_timeout_seconds,
        default_rail_instance, default_remote_module, default_status_slot,
    },
    manifest_parse::{canonical_contribution, string_array},
    model::PackageWarning,
};

pub(super) fn parse_app_contributions(
    root: &Path,
    object: &Map<String, Value>,
    warnings: &mut Vec<PackageWarning>,
) -> PackageAppContributions {
    let file_openers = canonical_contribution(object, "app.fileOpeners")
        .or_else(|| {
            object
                .get("contributes")
                .and_then(Value::as_object)
                .and_then(|contributes| contributes.get("app"))
                .and_then(Value::as_object)
                .and_then(|app| app.get("fileOpeners"))
        })
        .and_then(Value::as_array);
    let mut parsed = Vec::new();
    for value in file_openers.into_iter().flatten() {
        let candidate = value
            .as_object()
            .and_then(|opener| {
                let id = opener.get("id")?.as_str()?.to_owned();
                let (handler, target) = match (
                    opener.get("previewProvider").and_then(Value::as_str),
                    opener.get("editorSurface").and_then(Value::as_str),
                ) {
                    (Some(handler), None) => {
                        (handler.to_owned(), FileOpenerTarget::PreviewProvider)
                    }
                    (None, Some(handler)) => (handler.to_owned(), FileOpenerTarget::AppSurface),
                    (None, None) => (
                        opener.get("handler")?.as_str()?.to_owned(),
                        FileOpenerTarget::PreviewProvider,
                    ),
                    (Some(_), Some(_)) => return None,
                };
                Some(FileOpenerContribution {
                    label: opener
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_owned(),
                    handler,
                    target,
                    extensions: string_array(opener.get("extensions")),
                    file_name_suffixes: string_array(opener.get("fileNameSuffixes")),
                    media_types: string_array(opener.get("mediaTypes")),
                    priority: opener
                        .get("priority")
                        .and_then(Value::as_i64)
                        .and_then(|value| i32::try_from(value).ok())
                        .unwrap_or_default(),
                    id,
                })
            })
            .filter(|opener| {
                !opener.id.trim().is_empty()
                    && !opener.handler.trim().is_empty()
                    && (!opener.extensions.is_empty()
                        || !opener.file_name_suffixes.is_empty()
                        || !opener.media_types.is_empty())
                    && opener.extensions.iter().all(|extension| {
                        !extension.is_empty()
                            && extension
                                .chars()
                                .all(|character| character.is_ascii_alphanumeric())
                    })
                    && opener.file_name_suffixes.iter().all(|suffix| {
                        suffix.starts_with('.')
                            && suffix.len() > 1
                            && suffix.chars().all(|character| {
                                character.is_ascii_alphanumeric()
                                    || matches!(character, '.' | '-' | '_')
                            })
                    })
            });
        match candidate {
            Some(mut opener) => {
                opener.extensions = opener
                    .extensions
                    .into_iter()
                    .map(|extension| extension.to_ascii_lowercase())
                    .collect();
                opener.file_name_suffixes = opener
                    .file_name_suffixes
                    .into_iter()
                    .map(|suffix| suffix.to_ascii_lowercase())
                    .collect();
                parsed.push(opener);
            }
            None => warnings.push(PackageWarning {
                code: "app_file_opener_invalid".to_owned(),
                message: "ignored invalid App file opener contribution".to_owned(),
                contribution: value.get("id").and_then(Value::as_str).map(str::to_owned),
            }),
        }
    }
    let preview_providers = canonical_contribution(object, "artifact.previewProviders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| serde_json::from_value(value.clone()).ok())
        .collect();
    let surface_values = canonical_contribution(object, "app.surfaces").and_then(Value::as_array);
    let mut surfaces = Vec::new();
    for value in surface_values.into_iter().flatten() {
        let candidate = (|| {
            let surface = value.as_object()?;
            let id = surface.get("id")?.as_str()?.to_owned();
            let label = surface
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_owned();
            let slot = surface.get("slot")?.as_str()?.to_owned();
            let app_entrypoint = surface.get("appEntrypoint")?.as_str()?.to_owned();
            let handler = surface.get("handler")?.as_str()?.to_owned();
            let allowed_methods = string_array(surface.get("allowedMethods"));
            let min_height = surface
                .get("minHeight")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok());
            let route = surface
                .get("route")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let native_renderer = surface
                .get("nativeRenderer")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let valid = !id.is_empty()
                && matches!(slot.as_str(), "plugin.detail.panel" | "artifact.editor")
                && app_entrypoint == "app"
                && handler == "surface.createSession"
                && allowed_methods.iter().all(|method| {
                    !method.is_empty()
                        && method.chars().all(|character| {
                            character.is_ascii_alphanumeric()
                                || matches!(character, '.' | '-' | '_')
                        })
                })
                && min_height.is_none_or(|height| (240..=900).contains(&height))
                && route
                    .as_deref()
                    .is_none_or(|route| route.starts_with('/') && !route.starts_with("//"))
                && native_renderer.as_deref().is_none_or(|renderer| {
                    renderer == "host.renderer.workflow.studio" || renderer == "workflow.studio"
                });
            valid.then_some(AppSurfaceContribution {
                id,
                label,
                slot,
                app_entrypoint,
                route,
                handler,
                allowed_methods,
                min_height,
                native_renderer,
            })
        })();
        if let Some(surface) = candidate {
            surfaces.push(surface);
        } else {
            warnings.push(PackageWarning {
                code: "app_surface_invalid".to_owned(),
                message: "ignored invalid App surface contribution".to_owned(),
                contribution: value.get("id").and_then(Value::as_str).map(str::to_owned),
            });
        }
    }
    let mut contributions = PackageAppContributions {
        file_openers: parsed,
        preview_providers,
        surfaces,
        ..PackageAppContributions::default()
    };
    parse_v4_ui_contributions(root, object, warnings, &mut contributions);
    contributions
}

/// Parses the v4-native integration kinds the Host renders itself or schedules.
/// These have no legacy `contributes` shape, so the authored `integrations`
/// array stays their single source of truth.
fn parse_v4_ui_contributions(
    root: &Path,
    object: &Map<String, Value>,
    warnings: &mut Vec<PackageWarning>,
    contributions: &mut PackageAppContributions,
) {
    let is_v2 = object.get("apiVersion").and_then(Value::as_str) == Some("2.0");
    let integrations = object
        .get("integrations")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for value in integrations {
        let Some(integration) = value.as_object() else {
            continue;
        };
        let Some(kind) = integration.get("kind").and_then(Value::as_str) else {
            continue;
        };
        let accepted = match kind {
            "app.command" => parse_command_contribution(integration, is_v2)
                .map(|item| contributions.commands.push(item))
                .is_some(),
            "app.toolbar" => parse_toolbar_contribution(integration, is_v2)
                .map(|item| contributions.toolbar_items.push(item))
                .is_some(),
            "app.status" => parse_status_contribution(integration, is_v2)
                .map(|item| contributions.status_items.push(item))
                .is_some(),
            "app.composer.slash" => parse_composer_slash_contribution(integration, is_v2)
                .map(|item| contributions.composer_slash.push(item))
                .is_some(),
            "app.timeline.card" => parse_timeline_card_contribution(integration)
                .map(|item| {
                    contributions.surfaces.push(synthesized_surface(
                        &item.id,
                        &item.label,
                        TIMELINE_CARD_SLOT,
                        &item.handler,
                        item.allowed_methods.clone(),
                        item.min_height,
                    ));
                    contributions.timeline_cards.push(item);
                })
                .is_some(),
            "app.settings.section" => parse_settings_section_contribution(integration)
                .map(|item| {
                    contributions.surfaces.push(synthesized_surface(
                        &item.id,
                        &item.title,
                        SETTINGS_SECTION_SLOT,
                        &item.handler,
                        item.allowed_methods.clone(),
                        item.min_height,
                    ));
                    contributions.settings_sections.push(item);
                })
                .is_some(),
            "host.service" => parse_host_service_contribution(integration)
                .map(|item| contributions.host_services.push(item))
                .is_some(),
            "provider.model.importSource" => parse_provider_import_source(integration)
                .map(|item| contributions.provider_import_sources.push(item))
                .is_some(),
            "provider.model.catalog" => {
                if contributions.provider_catalogs.len()
                    >= crate::provider_catalog::MAX_CATALOGS_PER_PLUGIN
                {
                    warnings.push(PackageWarning {
                        code: "provider_catalog_truncated".to_owned(),
                        message: format!(
                            "ignored catalog contribution beyond {} per plugin",
                            crate::provider_catalog::MAX_CATALOGS_PER_PLUGIN
                        ),
                        contribution: integration
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    });
                    true
                } else {
                    crate::provider_catalog::load_provider_catalog_contribution(
                        root,
                        integration,
                        warnings,
                    )
                    .map(|item| contributions.provider_catalogs.push(item))
                    .is_some()
                }
            }
            "app.panel" => parse_panel_contribution(integration)
                .map(|item| {
                    contributions.surfaces.push(synthesized_surface(
                        &item.id,
                        &item.title,
                        APP_PANEL_SLOT,
                        &item.handler,
                        item.allowed_methods.clone(),
                        None,
                    ));
                    contributions.panels.push(item);
                })
                .is_some(),
            "app.tab" => parse_tab_contribution(integration)
                .map(|item| {
                    contributions.surfaces.push(synthesized_surface(
                        &item.id,
                        &item.title,
                        APP_TAB_SLOT,
                        &item.handler,
                        item.allowed_methods.clone(),
                        None,
                    ));
                    contributions.tabs.push(item);
                })
                .is_some(),
            "app.kanban.view" => parse_kanban_view_contribution(integration, is_v2)
                .map(|item| {
                    contributions.surfaces.push(synthesized_surface(
                        &item.id,
                        &item.title,
                        KANBAN_VIEW_SLOT,
                        &item.handler,
                        Vec::new(),
                        None,
                    ));
                    contributions.kanban_views.push(item);
                })
                .is_some(),
            "app.settings.page" => parse_settings_page_contribution(integration)
                .map(|item| {
                    contributions.surfaces.push(synthesized_surface(
                        &item.id,
                        &item.title,
                        SETTINGS_PAGE_SLOT,
                        &item.handler,
                        item.allowed_methods.clone(),
                        None,
                    ));
                    contributions.settings_pages.push(item);
                })
                .is_some(),
            "app.composer.action" => parse_composer_action_contribution(integration, is_v2)
                .map(|item| contributions.composer_actions.push(item))
                .is_some(),
            "provider.remote.provisioner" => parse_remote_provisioner_contribution(integration)
                .map(|item| contributions.remote_provisioners.push(item))
                .is_some(),
            "app.rail.section" => parse_rail_section_contribution(integration)
                .map(|item| contributions.rail_sections.push(item))
                .is_some(),
            // Accepted by the manifest schema but wired to nothing: no package
            // field, no contribution, no consumer. Say so at inspect time
            // instead of letting an author ship a hook that never fires.
            "content.hook" => {
                warnings.push(PackageWarning {
                    code: "hook_contribution_unsupported".to_owned(),
                    message: "`content.hook` is declared but this Host has no hook runtime; the hook will never fire".to_owned(),
                    contribution: integration
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                });
                continue;
            }
            _ => continue,
        };
        if !accepted {
            warnings.push(PackageWarning {
                code: format!("{}_invalid", contribution_warning_code(kind)),
                message: format!("ignored invalid `{kind}` contribution"),
                contribution: integration
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            });
        }
    }
}

fn contribution_warning_code(kind: &str) -> String {
    kind.replace(['.', '-'], "_")
}

fn synthesized_surface(
    id: &str,
    label: &str,
    slot: &str,
    handler: &str,
    allowed_methods: Vec<String>,
    min_height: Option<u32>,
) -> AppSurfaceContribution {
    AppSurfaceContribution {
        id: id.to_owned(),
        label: label.to_owned(),
        slot: slot.to_owned(),
        app_entrypoint: "app".to_owned(),
        route: None,
        handler: handler.to_owned(),
        allowed_methods,
        min_height,
        native_renderer: None,
    }
}

fn contribution_id(integration: &Map<String, Value>) -> Option<String> {
    integration
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

fn contribution_text(integration: &Map<String, Value>, key: &str) -> Option<String> {
    integration
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// Rejects unknown icon names outright so a typo degrades to no icon at
/// authoring time rather than to a blank glyph at render time.
fn contribution_icon(integration: &Map<String, Value>) -> Result<Option<String>, ()> {
    match integration.get("icon") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(name)) if CONTRIBUTION_ICONS.contains(&name.as_str()) => {
            Ok(Some(name.clone()))
        }
        Some(_) => Err(()),
    }
}

fn contribution_allowed_methods(integration: &Map<String, Value>) -> Option<Vec<String>> {
    let methods = string_array(integration.get("allowedMethods"));
    methods
        .iter()
        .all(|method| {
            !method.is_empty()
                && method.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_')
                })
        })
        .then_some(methods)
}

fn contribution_min_height(integration: &Map<String, Value>) -> Result<Option<u32>, ()> {
    match integration.get("minHeight") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|height| u32::try_from(height).ok())
            .filter(|height| (240..=900).contains(height))
            .map(Some)
            .ok_or(()),
    }
}

/// App surfaces reach the Worker through one fixed entry handler; the card and
/// section kinds synthesize surfaces, so they carry the same requirement.
fn surface_handler(integration: &Map<String, Value>) -> Option<String> {
    contribution_text(integration, "handler").filter(|handler| handler == "surface.createSession")
}

fn parse_command_contribution(
    integration: &Map<String, Value>,
    is_v2: bool,
) -> Option<AppCommandContribution> {
    Some(AppCommandContribution {
        id: contribution_id(integration)?,
        title: contribution_text(integration, "title").or_else(|| {
            is_v2
                .then(|| contribution_text(integration, "label"))
                .flatten()
        })?,
        subtitle: contribution_text(integration, "subtitle"),
        shortcut: contribution_text(integration, "shortcut"),
        icon: contribution_icon(integration).ok()?,
        handler: contribution_text(integration, "handler")
            .or_else(|| is_v2.then(|| "app.activate".to_owned()))?,
    })
}

fn parse_toolbar_contribution(
    integration: &Map<String, Value>,
    is_v2: bool,
) -> Option<AppToolbarContribution> {
    let slot = contribution_text(integration, "slot");
    if slot.as_deref().is_some_and(|slot| slot != "toolbar.main") {
        return None;
    }
    Some(AppToolbarContribution {
        id: contribution_id(integration)?,
        title: contribution_text(integration, "title").or_else(|| {
            is_v2
                .then(|| contribution_text(integration, "label"))
                .flatten()
        })?,
        icon: contribution_icon(integration).ok()?,
        handler: contribution_text(integration, "handler")
            .or_else(|| is_v2.then(|| "app.activate".to_owned()))?,
    })
}

fn parse_status_contribution(
    integration: &Map<String, Value>,
    is_v2: bool,
) -> Option<AppStatusContribution> {
    let slot = contribution_text(integration, "slot").unwrap_or_else(default_status_slot);
    if slot != "status.main" && slot != "status.after-mcp" {
        return None;
    }
    let refresh_seconds = match integration.get("refreshSeconds") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .and_then(|seconds| u32::try_from(seconds).ok())
                .filter(|seconds| (5..=3600).contains(seconds))?,
        ),
    };
    Some(AppStatusContribution {
        id: contribution_id(integration)?,
        text: contribution_text(integration, "text").or_else(|| {
            is_v2
                .then(|| {
                    contribution_text(integration, "label")
                        .or_else(|| contribution_text(integration, "title"))
                })
                .flatten()
        }),
        icon: contribution_icon(integration).ok()?,
        handler: contribution_text(integration, "handler")
            .or_else(|| is_v2.then(|| "app.activate".to_owned()))?,
        refresh_seconds,
        slot,
        remote: parse_remote(integration).ok()?,
    })
}

fn parse_composer_slash_contribution(
    integration: &Map<String, Value>,
    is_v2: bool,
) -> Option<AppComposerSlashContribution> {
    let id = contribution_id(integration)?;
    let command = contribution_text(integration, "command")
        .unwrap_or_else(|| id.clone())
        .trim_start_matches('/')
        .to_owned();
    let valid_command = !command.is_empty()
        && command.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        });
    if !valid_command {
        return None;
    }
    Some(AppComposerSlashContribution {
        title: contribution_text(integration, "title").or_else(|| {
            is_v2
                .then(|| contribution_text(integration, "label").or_else(|| Some(command.clone())))
                .flatten()
        })?,
        description: contribution_text(integration, "description"),
        prompt: contribution_text(integration, "prompt").or_else(|| {
            is_v2
                .then(|| {
                    contribution_text(integration, "description")
                        .or_else(|| Some(format!("/{command}")))
                })
                .flatten()
        })?,
        command,
        id,
    })
}

fn parse_timeline_card_contribution(
    integration: &Map<String, Value>,
) -> Option<AppTimelineCardContribution> {
    let id = contribution_id(integration)?;
    Some(AppTimelineCardContribution {
        label: contribution_text(integration, "label")
            .or_else(|| contribution_text(integration, "title"))
            .unwrap_or_else(|| id.clone()),
        handler: surface_handler(integration)?,
        allowed_methods: contribution_allowed_methods(integration)?,
        min_height: contribution_min_height(integration).ok()?,
        id,
    })
}

fn parse_settings_section_contribution(
    integration: &Map<String, Value>,
) -> Option<AppSettingsSectionContribution> {
    Some(AppSettingsSectionContribution {
        id: contribution_id(integration)?,
        title: contribution_text(integration, "title")?,
        handler: surface_handler(integration)?,
        allowed_methods: contribution_allowed_methods(integration)?,
        min_height: contribution_min_height(integration).ok()?,
    })
}

fn parse_host_service_contribution(
    integration: &Map<String, Value>,
) -> Option<HostServiceContribution> {
    let interval_seconds = match integration.get("intervalSeconds") {
        None | Some(Value::Null) => 30,
        Some(value) => value
            .as_u64()
            .filter(|seconds| (5..=86_400).contains(seconds))?,
    };
    Some(HostServiceContribution {
        id: contribution_id(integration)?,
        handler: contribution_text(integration, "handler")?,
        interval_seconds,
    })
}

fn parse_remote(integration: &Map<String, Value>) -> Result<Option<RemoteModuleRef>, ()> {
    match integration.get("remote") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(remote)) => {
            let name = contribution_text(remote, "name").ok_or(())?;
            let entry = contribution_text(remote, "entry").ok_or(())?;
            let module = contribution_text(remote, "module").unwrap_or_else(default_remote_module);
            Ok(Some(RemoteModuleRef {
                name,
                entry,
                module,
            }))
        }
        Some(_) => Err(()),
    }
}

fn parse_hides_bottom_dock(integration: &Map<String, Value>, default: bool) -> Result<bool, ()> {
    match integration.get("hidesBottomDock") {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(()),
    }
}

fn parse_panel_contribution(integration: &Map<String, Value>) -> Option<AppPanelContribution> {
    let default_position =
        contribution_text(integration, "defaultPosition").unwrap_or_else(default_panel_position);
    if default_position != "left" && default_position != "center" {
        return None;
    }
    Some(AppPanelContribution {
        id: contribution_id(integration)?,
        title: contribution_text(integration, "title")?,
        icon: contribution_icon(integration).ok()?,
        handler: surface_handler(integration)?,
        default_position,
        hides_bottom_dock: parse_hides_bottom_dock(integration, false).ok()?,
        remote: parse_remote(integration).ok()?,
        multi_instance: match integration.get("multiInstance") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => return None,
        },
        engine: contribution_text(integration, "engine"),
        allowed_methods: contribution_allowed_methods(integration)?,
    })
}

fn parse_rail_section_contribution(
    integration: &Map<String, Value>,
) -> Option<AppRailSectionContribution> {
    let opens = integration.get("opens").and_then(Value::as_object)?;
    let opens_kind = opens.get("kind").and_then(Value::as_str)?.to_owned();
    if opens_kind != "app.panel" {
        return None;
    }
    let opens_id = opens.get("id").and_then(Value::as_str)?.to_owned();
    if opens_id.is_empty() {
        return None;
    }
    let opens_instance = match opens.get("instance").and_then(Value::as_str) {
        None => default_rail_instance(),
        Some("focus" | "new") => opens
            .get("instance")
            .and_then(Value::as_str)
            .unwrap_or("focus")
            .to_owned(),
        Some(_) => return None,
    };
    Some(AppRailSectionContribution {
        id: contribution_id(integration)?,
        title: contribution_text(integration, "title")?,
        icon: contribution_icon(integration).ok()?,
        opens_kind,
        opens_id,
        opens_instance,
    })
}

fn parse_tab_contribution(integration: &Map<String, Value>) -> Option<AppTabContribution> {
    Some(AppTabContribution {
        id: contribution_id(integration)?,
        title: contribution_text(integration, "title")?,
        icon: contribution_icon(integration).ok()?,
        handler: surface_handler(integration)?,
        allowed_methods: contribution_allowed_methods(integration).unwrap_or_default(),
        hides_bottom_dock: parse_hides_bottom_dock(integration, true).ok()?,
        remote: parse_remote(integration).ok()?,
    })
}

fn parse_kanban_view_contribution(
    integration: &Map<String, Value>,
    is_v2: bool,
) -> Option<AppKanbanViewContribution> {
    Some(AppKanbanViewContribution {
        id: contribution_id(integration)?,
        title: contribution_text(integration, "title").or_else(|| {
            is_v2
                .then(|| contribution_text(integration, "label"))
                .flatten()
        })?,
        icon: contribution_icon(integration).ok()?,
        handler: surface_handler(integration)
            .or_else(|| is_v2.then(|| "app.activate".to_owned()))?,
        hides_bottom_dock: parse_hides_bottom_dock(integration, true).ok()?,
        remote: parse_remote(integration).ok()?,
    })
}

fn parse_settings_page_contribution(
    integration: &Map<String, Value>,
) -> Option<AppSettingsPageContribution> {
    Some(AppSettingsPageContribution {
        id: contribution_id(integration)?,
        title: contribution_text(integration, "title")?,
        icon: contribution_icon(integration).ok()?,
        handler: surface_handler(integration)?,
        remote: parse_remote(integration).ok()?,
        engine: contribution_text(integration, "engine"),
        allowed_methods: contribution_allowed_methods(integration)?,
    })
}

fn parse_composer_action_contribution(
    integration: &Map<String, Value>,
    is_v2: bool,
) -> Option<AppComposerActionContribution> {
    let mut handler = contribution_text(integration, "handler");
    let prompt = contribution_text(integration, "prompt");
    if handler.is_none() && prompt.is_none() {
        if is_v2 {
            handler = Some("app.activate".to_owned());
        } else {
            return None;
        }
    }
    Some(AppComposerActionContribution {
        id: contribution_id(integration)?,
        title: contribution_text(integration, "title").or_else(|| {
            is_v2
                .then(|| contribution_text(integration, "label"))
                .flatten()
        })?,
        icon: contribution_icon(integration).ok()?,
        handler,
        prompt,
    })
}

fn parse_remote_provisioner_contribution(
    integration: &Map<String, Value>,
) -> Option<RemoteProvisionerContribution> {
    let provision_kind = contribution_text(integration, "provisionKind")?;
    if !provision_kind
        .chars()
        .enumerate()
        .all(|(index, character)| {
            if index == 0 {
                character.is_ascii_lowercase()
            } else {
                character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
            }
        })
        || provision_kind.len() > 32
    {
        return None;
    }
    let timeout_seconds = match integration.get("timeoutSeconds") {
        None | Some(Value::Null) => default_provisioner_timeout_seconds(),
        Some(Value::Number(value)) => {
            let timeout = value.as_u64()?;
            if (5..=600).contains(&timeout) {
                timeout
            } else {
                return None;
            }
        }
        Some(_) => return None,
    };
    Some(RemoteProvisionerContribution {
        id: contribution_id(integration)?,
        provision_kind,
        label: contribution_text(integration, "label")?,
        icon: contribution_icon(integration).ok()?,
        handler: contribution_text(integration, "handler")?,
        timeout_seconds,
    })
}

fn parse_provider_import_source(
    integration: &Map<String, Value>,
) -> Option<ProviderImportSourceContribution> {
    let agents = match integration.get("agents") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?,
        Some(_) => return None,
    };
    Some(ProviderImportSourceContribution {
        id: contribution_id(integration)?,
        label: contribution_text(integration, "label")?,
        icon: contribution_icon(integration).ok()?,
        handler: contribution_text(integration, "handler")?,
        agents,
        description: integration
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}
