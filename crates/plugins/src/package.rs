//! Plugin package manifest inspection, normalization, validation, and materialization.

mod contributions;
mod inspect;
mod manifest_parse;
mod model;
mod normalize;
mod product_contract;
mod ui_contributions;
mod v4_contract;

pub use contributions::{
    APP_PANEL_SLOT, APP_TAB_SLOT, AppCommandContribution, AppComposerActionContribution,
    AppComposerSlashContribution, AppKanbanViewContribution, AppPanelContribution,
    AppRailSectionContribution, AppSettingsPageContribution, AppSettingsSectionContribution,
    AppStatusContribution, AppSurfaceContribution, AppTabContribution, AppTimelineCardContribution,
    AppToolbarContribution, CONTRIBUTION_ICONS, FileOpenerContribution, FileOpenerTarget,
    HostServiceContribution, KANBAN_VIEW_SLOT, PackageAppContributions, PreviewProcessContribution,
    PreviewProviderContribution, ProviderImportSourceContribution, RemoteModuleRef,
    RemoteProvisionerContribution, SETTINGS_PAGE_SLOT, SETTINGS_SECTION_SLOT, TIMELINE_CARD_SLOT,
};
pub use model::{
    CapabilityRequest, InvocationDefinition, InvocationKind, PackageFormat, PackageSkill,
    PackageWarning, PluginContentDocument, PluginContentIndex, PluginContentItem, PluginDependency,
    PluginEntrypoints, PluginPackage, PluginProductDetail, PluginSource, PluginSourceKind,
    RuntimeContribution, RuntimeInstall,
};
pub(crate) use product_contract::checked_package_path;

pub use crate::digest::package_content_digest;

/// Canonical v4 integration kind identifiers consumed by package manifest normalization.
///
/// Retained at the `package` module root so `scripts/generate-contribution-kinds.mjs`
/// continues to verify the host consumer seam for these kinds.
const INTEGRATION_KIND_CONTENT_SKILL: &str = "content.skill";
const INTEGRATION_KIND_CONTENT_MCP: &str = "content.mcp";
const INTEGRATION_KIND_WORKFLOW_BINDING: &str = "workflow.binding";
const INTEGRATION_KIND_FILE_OPENER: &str = "file.opener";
const INTEGRATION_KIND_CLI_COMMAND: &str = "cli.command";

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn legacy_vibe_x_package_format_deserializes_as_dimo_and_serializes_as_dimo() {
        let mut package = PluginPackage::for_test(
            "dimo.legacy-format",
            "Legacy Format",
            "1.0.0",
            PluginSourceKind::Snapshot,
            Path::new("/tmp/legacy-format"),
        );
        package.formats = vec![PackageFormat::Dimo, PackageFormat::Codex];

        let mut value = serde_json::to_value(&package).expect("serialize package");
        value["formats"] = serde_json::json!(["vibe_x", "codex"]);

        let decoded: PluginPackage =
            serde_json::from_value(value).expect("deserialize legacy vibe_x formats");
        assert_eq!(
            decoded.formats,
            vec![PackageFormat::Dimo, PackageFormat::Codex]
        );

        let reserialized = serde_json::to_value(&decoded).expect("re-serialize package");
        assert_eq!(
            reserialized["formats"],
            serde_json::json!(["dimo", "codex"])
        );
    }
}
