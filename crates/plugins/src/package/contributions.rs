use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::model::PluginContentDocument;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileOpenerContribution {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub file_name_suffixes: Vec<String>,
    #[serde(default)]
    pub media_types: Vec<String>,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub target: FileOpenerTarget,
    pub handler: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOpenerTarget {
    #[default]
    PreviewProvider,
    AppSurface,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageAppContributions {
    #[serde(default)]
    pub file_openers: Vec<FileOpenerContribution>,
    #[serde(default)]
    pub preview_providers: Vec<PreviewProviderContribution>,
    #[serde(default)]
    pub surfaces: Vec<AppSurfaceContribution>,
    #[serde(default)]
    pub commands: Vec<AppCommandContribution>,
    #[serde(default)]
    pub toolbar_items: Vec<AppToolbarContribution>,
    #[serde(default)]
    pub status_items: Vec<AppStatusContribution>,
    #[serde(default)]
    pub composer_slash: Vec<AppComposerSlashContribution>,
    #[serde(default)]
    pub timeline_cards: Vec<AppTimelineCardContribution>,
    #[serde(default)]
    pub settings_sections: Vec<AppSettingsSectionContribution>,
    #[serde(default)]
    pub host_services: Vec<HostServiceContribution>,
    #[serde(default)]
    pub provider_import_sources: Vec<ProviderImportSourceContribution>,
    #[serde(default)]
    pub provider_catalogs: Vec<crate::ProviderCatalogContribution>,
    #[serde(default)]
    pub panels: Vec<AppPanelContribution>,
    #[serde(default)]
    pub tabs: Vec<AppTabContribution>,
    #[serde(default)]
    pub kanban_views: Vec<AppKanbanViewContribution>,
    #[serde(default)]
    pub settings_pages: Vec<AppSettingsPageContribution>,
    #[serde(default)]
    pub composer_actions: Vec<AppComposerActionContribution>,
    #[serde(default)]
    pub remote_provisioners: Vec<RemoteProvisionerContribution>,
    #[serde(default)]
    pub rail_sections: Vec<AppRailSectionContribution>,
    #[serde(default)]
    pub cli_commands: Vec<crate::CliCommandContribution>,
}

impl PackageAppContributions {
    pub(super) fn is_empty(&self) -> bool {
        self.file_openers.is_empty()
            && self.preview_providers.is_empty()
            && self.surfaces.is_empty()
            && self.commands.is_empty()
            && self.toolbar_items.is_empty()
            && self.status_items.is_empty()
            && self.composer_slash.is_empty()
            && self.timeline_cards.is_empty()
            && self.settings_sections.is_empty()
            && self.host_services.is_empty()
            && self.provider_import_sources.is_empty()
            && self.provider_catalogs.is_empty()
            && self.panels.is_empty()
            && self.tabs.is_empty()
            && self.kanban_views.is_empty()
            && self.settings_pages.is_empty()
            && self.composer_actions.is_empty()
            && self.remote_provisioners.is_empty()
            && self.rail_sections.is_empty()
            && self.cli_commands.is_empty()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSurfaceContribution {
    pub id: String,
    pub label: String,
    pub slot: String,
    pub app_entrypoint: String,
    #[serde(default)]
    pub route: Option<String>,
    pub handler: String,
    #[serde(default)]
    pub allowed_methods: Vec<String>,
    #[serde(default)]
    pub min_height: Option<u32>,
    #[serde(default)]
    pub native_renderer: Option<String>,
}

/// Icon names the Host renders for plugin-contributed chrome. Plugins pick a
/// name instead of shipping markup, so no plugin asset reaches Host DOM.
/// Mirrored by `packages/plugin-contract/catalog/icons.v1.json` and the
/// frontend icon map; all three are asserted equal by tests.
pub const CONTRIBUTION_ICONS: &[&str] = &[
    "activity",
    "alert-triangle",
    "bell",
    "bookmark",
    "bot",
    "calendar",
    "chart-bar",
    "check-circle",
    "clock",
    "cloud",
    "code",
    "database",
    "file-text",
    "filter",
    "flag",
    "folder",
    "gauge",
    "git-branch",
    "globe",
    "info",
    "key",
    "layers",
    "link",
    "list",
    "message-square",
    "monitor",
    "package",
    "play",
    "plug",
    "puzzle",
    "refresh-cw",
    "search",
    "settings",
    "shield",
    "sparkles",
    "star",
    "tag",
    "terminal",
    "timer",
    "user",
    "zap",
];

/// Command palette entry. The Host renders the row and calls `handler`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppCommandContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub shortcut: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    pub handler: String,
}

/// Main toolbar button.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppToolbarContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub handler: String,
}

pub(super) fn default_status_slot() -> String {
    "status.main".to_owned()
}

/// Status bar item. When `refresh_seconds` is set the Host polls `handler`
/// for `{ text, tooltip }` so the item can track live state.
///
/// `slot` is `status.main` (left of the MCP icon, icon plus text) or
/// `status.after-mcp` (icon button immediately right of the MCP icon).
/// A `remote` on the latter opens that surface instead of invoking `handler`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatusContribution {
    pub id: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    pub handler: String,
    #[serde(default)]
    pub refresh_seconds: Option<u32>,
    #[serde(default = "default_status_slot")]
    pub slot: String,
    #[serde(default)]
    pub remote: Option<RemoteModuleRef>,
}

/// Composer slash command. Selecting it inserts `prompt` into the draft;
/// there is no Worker round trip.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppComposerSlashContribution {
    pub id: String,
    pub command: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub prompt: String,
}

/// Card pinned above the conversation timeline, rendered as an App surface.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppTimelineCardContribution {
    pub id: String,
    pub label: String,
    pub handler: String,
    #[serde(default)]
    pub allowed_methods: Vec<String>,
    #[serde(default)]
    pub min_height: Option<u32>,
}

/// Block embedded in the general settings page, rendered as an App surface.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsSectionContribution {
    pub id: String,
    pub title: String,
    pub handler: String,
    #[serde(default)]
    pub allowed_methods: Vec<String>,
    #[serde(default)]
    pub min_height: Option<u32>,
}

/// Background job the Host ticks on an interval while the plugin is enabled.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostServiceContribution {
    pub id: String,
    pub handler: String,
    pub interval_seconds: u64,
}

/// An entry in the "import from…" menu of the model provider settings.
///
/// ADR-0063 originally fixed the import sources to a closed enum; ADR-0069
/// turns that enum into this contribution so a plugin can teach Dimo to read
/// a provider layout it has never heard of.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderImportSourceContribution {
    pub id: String,
    pub label: String,
    pub icon: Option<String>,
    /// Worker handler returning the presets it discovered.
    pub handler: String,
    /// Agents this source can import for. Empty means every agent.
    pub agents: Vec<String>,
    /// Shown under the menu entry so the user can tell two sources apart.
    pub description: Option<String>,
}

/// Federated module a structure-surface contribution can load instead of an iframe.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteModuleRef {
    pub name: String,
    pub entry: String,
    #[serde(default = "default_remote_module")]
    pub module: String,
}

pub(super) fn default_remote_module() -> String {
    "./view".to_owned()
}

pub(super) fn default_panel_position() -> String {
    "left".to_owned()
}

fn default_tab_hides_bottom_dock() -> bool {
    true
}

/// Dockable workspace panel contributed by a plugin.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPanelContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub handler: String,
    #[serde(default = "default_panel_position")]
    pub default_position: String,
    #[serde(default)]
    pub hides_bottom_dock: bool,
    #[serde(default)]
    pub remote: Option<RemoteModuleRef>,
    /// When true, each open request mints a new Dockview panel instance.
    #[serde(default)]
    pub multi_instance: bool,
    /// Host-owned native engine chrome, e.g. `host-browser`.
    #[serde(default)]
    pub engine: Option<String>,
    /// Extra Worker handlers the panel chrome may invoke.
    #[serde(default)]
    pub allowed_methods: Vec<String>,
}

/// Right activity-rail item that opens a contributed panel.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRailSectionContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub opens_kind: String,
    pub opens_id: String,
    #[serde(default = "default_rail_instance")]
    pub opens_instance: String,
}

pub(super) fn default_rail_instance() -> String {
    "focus".to_owned()
}

/// Top-level Host tab that replaces the workspace/kanban content area.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppTabContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub handler: String,
    #[serde(default)]
    pub allowed_methods: Vec<String>,
    #[serde(default = "default_tab_hides_bottom_dock")]
    pub hides_bottom_dock: bool,
    #[serde(default)]
    pub remote: Option<RemoteModuleRef>,
}

/// One page in the Kanban view container.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppKanbanViewContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub handler: String,
    #[serde(default = "default_tab_hides_bottom_dock")]
    pub hides_bottom_dock: bool,
    #[serde(default)]
    pub remote: Option<RemoteModuleRef>,
}

/// Full settings page listed in the settings sidebar.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettingsPageContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub handler: String,
    #[serde(default)]
    pub remote: Option<RemoteModuleRef>,
    #[serde(default)]
    pub engine: Option<String>,
    #[serde(default)]
    pub allowed_methods: Vec<String>,
}

/// Action listed in the Composer `@` panel.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppComposerActionContribution {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub handler: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
}

/// Restores reachability for a saved Host whose `provisionKind` matches.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteProvisionerContribution {
    pub id: String,
    pub provision_kind: String,
    pub label: String,
    #[serde(default)]
    pub icon: Option<String>,
    pub handler: String,
    #[serde(default = "default_provisioner_timeout_seconds")]
    pub timeout_seconds: u64,
}

pub(super) fn default_provisioner_timeout_seconds() -> u64 {
    120
}

/// App surface slot synthesized for a timeline card contribution.
pub const TIMELINE_CARD_SLOT: &str = "conversation.timeline.card";
/// App surface slot synthesized for a settings section contribution.
pub const SETTINGS_SECTION_SLOT: &str = "app.settings.section";
/// App surface slot synthesized for a settings page contribution.
pub const SETTINGS_PAGE_SLOT: &str = "app.settings.page";
/// App surface slot synthesized for a workspace panel contribution.
pub const APP_PANEL_SLOT: &str = "app.panel";
/// App surface slot synthesized for a top-level tab contribution.
pub const APP_TAB_SLOT: &str = "app.tab";
/// App surface slot synthesized for a kanban view contribution.
pub const KANBAN_VIEW_SLOT: &str = "app.kanban.view";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewProviderContribution {
    pub id: String,
    #[serde(default)]
    pub media_types: Vec<String>,
    #[serde(default)]
    pub runtime: Option<String>,
    #[serde(default = "default_preview_concurrency")]
    pub max_concurrent_previews: u32,
    pub handler: String,
    #[serde(default)]
    pub process: Option<PreviewProcessContribution>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewProcessContribution {
    pub argv: Vec<String>,
    #[serde(default = "default_preview_ready_timeout_seconds")]
    pub ready_timeout_seconds: u64,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
}

fn default_preview_ready_timeout_seconds() -> u64 {
    15
}

fn default_preview_concurrency() -> u32 {
    4
}

pub(super) fn app_content_documents(app: &PackageAppContributions) -> Vec<PluginContentDocument> {
    let bound_handlers: std::collections::BTreeSet<&str> = app
        .file_openers
        .iter()
        .map(|opener| opener.handler.as_str())
        .collect();
    let mut documents = Vec::new();
    for opener in &app.file_openers {
        let mut suffixes = opener
            .extensions
            .iter()
            .map(|ext| format!(".{ext}"))
            .chain(opener.file_name_suffixes.iter().cloned())
            .collect::<Vec<_>>();
        suffixes.sort();
        suffixes.dedup();
        documents.push(PluginContentDocument {
            path: format!("app/openers/{}.md", opener.id),
            kind: "file_opener".to_owned(),
            title: opener.label.clone(),
            content: if suffixes.is_empty() {
                opener.label.clone()
            } else {
                format!("{}\n{}", opener.label, suffixes.join(" "))
            },
        });
    }
    for provider in &app.preview_providers {
        if bound_handlers.contains(provider.id.as_str()) {
            continue;
        }
        documents.push(PluginContentDocument {
            path: format!("app/previews/{}.md", provider.id),
            kind: "preview_provider".to_owned(),
            title: provider.id.clone(),
            content: provider.id.clone(),
        });
    }
    for surface in &app.surfaces {
        // Cards and sections synthesize a surface; they get their own document.
        if bound_handlers.contains(surface.id.as_str())
            || matches!(
                surface.slot.as_str(),
                TIMELINE_CARD_SLOT
                    | SETTINGS_SECTION_SLOT
                    | SETTINGS_PAGE_SLOT
                    | APP_PANEL_SLOT
                    | APP_TAB_SLOT
                    | KANBAN_VIEW_SLOT
            )
        {
            continue;
        }
        documents.push(PluginContentDocument {
            path: format!("app/surfaces/{}.md", surface.id),
            kind: "app_surface".to_owned(),
            title: surface.label.clone(),
            content: surface.label.clone(),
        });
    }
    for command in &app.commands {
        documents.push(chrome_document(
            "commands",
            "command",
            &command.id,
            &command.title,
        ));
    }
    for item in &app.toolbar_items {
        documents.push(chrome_document("toolbar", "toolbar", &item.id, &item.title));
    }
    for item in &app.status_items {
        let title = item.text.clone().unwrap_or_else(|| item.id.clone());
        documents.push(chrome_document("status", "status", &item.id, &title));
    }
    for item in &app.composer_slash {
        documents.push(chrome_document(
            "composer",
            "composer_slash",
            &item.id,
            &format!("/{} {}", item.command, item.title),
        ));
    }
    for card in &app.timeline_cards {
        documents.push(chrome_document(
            "timeline",
            "timeline_card",
            &card.id,
            &card.label,
        ));
    }
    for section in &app.settings_sections {
        documents.push(chrome_document(
            "settings",
            "settings_section",
            &section.id,
            &section.title,
        ));
    }
    for service in &app.host_services {
        documents.push(chrome_document(
            "services",
            "host_service",
            &service.id,
            &format!("{} ({}s)", service.handler, service.interval_seconds),
        ));
    }
    for source in &app.provider_import_sources {
        documents.push(chrome_document(
            "provider-imports",
            "provider_import_source",
            &source.id,
            &source.label,
        ));
    }
    for catalog in &app.provider_catalogs {
        documents.push(chrome_document(
            "provider-catalogs",
            "provider_model_catalog",
            &catalog.id,
            &catalog.label,
        ));
    }
    for panel in &app.panels {
        documents.push(chrome_document(
            "panels",
            "app_panel",
            &panel.id,
            &panel.title,
        ));
    }
    for tab in &app.tabs {
        documents.push(chrome_document("tabs", "app_tab", &tab.id, &tab.title));
    }
    for view in &app.kanban_views {
        documents.push(chrome_document(
            "kanban-views",
            "kanban_view",
            &view.id,
            &view.title,
        ));
    }
    for page in &app.settings_pages {
        documents.push(chrome_document(
            "settings-pages",
            "settings_page",
            &page.id,
            &page.title,
        ));
    }
    for action in &app.composer_actions {
        documents.push(chrome_document(
            "composer-actions",
            "composer_action",
            &action.id,
            &action.title,
        ));
    }
    for provisioner in &app.remote_provisioners {
        documents.push(chrome_document(
            "remote-provisioners",
            "remote_provisioner",
            &provisioner.id,
            &provisioner.label,
        ));
    }
    for section in &app.rail_sections {
        documents.push(chrome_document(
            "rail-sections",
            "app_rail_section",
            &section.id,
            &section.title,
        ));
    }
    documents
}

fn chrome_document(folder: &str, kind: &str, id: &str, title: &str) -> PluginContentDocument {
    PluginContentDocument {
        path: format!("app/{folder}/{id}.md"),
        kind: kind.to_owned(),
        title: title.to_owned(),
        content: title.to_owned(),
    }
}
