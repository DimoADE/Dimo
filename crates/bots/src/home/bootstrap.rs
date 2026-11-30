//! Idempotent Host-managed `AGENTS.md` and `CLAUDE.md` bootstrap renderer (ADR-0093).

use std::{fmt::Write as _, fs, path::Path};

use api_types::bot_v2::ConnectorBindingKind;
use serde::{Deserialize, Serialize};

use super::{
    AGENTS_BOOTSTRAP_FILE, ARTIFACTS_DIR, AUTOMATIONS_DIR, BOT_MANIFEST_FILE,
    CLAUDE_BOOTSTRAP_FILE, COLLECTION_DIR, CONNECTORS_FILE, HOST_MANAGED_BOOTSTRAP_MARKER,
    MEMORY_ARCHIVE_FILE, MEMORY_FILE, MEMORY_JOURNAL_DIR, MEMORY_READD_GUARD_FILE,
    MEMORY_TOPICS_DIR, SKILLS_DIR, SOUL_FILE,
    path_safety::{atomic_write_str, resolve_safe_path},
};
use crate::error::BotResult;

/// Compact, secret-free summary of a connector binding rendered into Bot bootstrap docs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectorSummary {
    pub binding_id: String,
    pub connector_kind: ConnectorBindingKind,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub inheritable_by_workers: bool,
    pub enabled: bool,
    #[serde(default)]
    pub requires_rebind: bool,
}

/// Idempotently renders Host-managed `AGENTS.md` and `CLAUDE.md` inside `bot_home`.
///
/// Both files start with [`HOST_MANAGED_BOOTSTRAP_MARKER`] and only rewrite on disk when
/// the rendered content differs from the existing file.
pub fn render_bootstrap_files(
    bot_home: &Path,
    manifest: &super::BotManifest,
    connector_summaries: &[ConnectorSummary],
) -> BotResult<()> {
    let agents_content = render_bootstrap_markdown("AGENTS", manifest, connector_summaries);
    let claude_content = render_bootstrap_markdown("CLAUDE", manifest, connector_summaries);

    write_if_changed(
        &resolve_safe_path(bot_home, AGENTS_BOOTSTRAP_FILE)?,
        &agents_content,
    )?;
    write_if_changed(
        &resolve_safe_path(bot_home, CLAUDE_BOOTSTRAP_FILE)?,
        &claude_content,
    )?;

    Ok(())
}

fn write_if_changed(path: &Path, expected: &str) -> BotResult<()> {
    if let Ok(existing) = fs::read_to_string(path)
        && existing == expected
    {
        return Ok(());
    }
    atomic_write_str(path, expected)
}

fn render_bootstrap_markdown(
    target_name: &str,
    manifest: &super::BotManifest,
    connector_summaries: &[ConnectorSummary],
) -> String {
    let mut sorted_connectors: Vec<&ConnectorSummary> = connector_summaries.iter().collect();
    sorted_connectors.sort_by(|a, b| {
        a.binding_id
            .cmp(&b.binding_id)
            .then_with(|| a.connector_kind.as_str().cmp(b.connector_kind.as_str()))
    });

    let mut out = String::with_capacity(1536);
    let _ = writeln!(out, "{HOST_MANAGED_BOOTSTRAP_MARKER}");
    let _ = writeln!(
        out,
        "<!-- Regenerated idempotently by Dimo Host for {target_name}. Edit SOUL.md, MEMORY.md, and connectors.json instead. -->"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "# {} (`{}`)", manifest.name, manifest.slug);
    let _ = writeln!(out);
    let _ = writeln!(out, "## Bot Identity");
    let _ = writeln!(out, "- **Bot ID**: `{}`", manifest.id);
    let _ = writeln!(out, "- **Slug**: `{}`", manifest.slug);
    let _ = writeln!(out, "- **Schema Version**: `{}`", manifest.schema_version);
    if let Some(agent_id) = manifest.default_agent_id.as_deref() {
        let _ = writeln!(out, "- **Default Agent**: `{agent_id}`");
    }
    if let Some(model) = manifest.default_model.as_deref() {
        let _ = writeln!(out, "- **Default Model**: `{model}`");
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "## Bot Home Contract");
    let _ = writeln!(
        out,
        "Read `{SOUL_FILE}` and `{MEMORY_FILE}` first before taking action. Never store raw credentials or API keys inside Bot Home."
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "- `{BOT_MANIFEST_FILE}`: Declarative bot manifest synced with Dimo Host."
    );
    let _ = writeln!(
        out,
        "- `{SOUL_FILE}`: Persona, scope boundaries, communication style, and `## Never` hard constraints."
    );
    let _ = writeln!(
        out,
        "- `{MEMORY_FILE}`: L1 hot memory index (pinned undated rules + `[YYYY-MM-DD]` facts; soft cap 80 / hard cap 120 lines)."
    );
    let _ = writeln!(
        out,
        "- `{MEMORY_TOPICS_DIR}/`: L2 deep topic memory files loaded on demand."
    );
    let _ = writeln!(
        out,
        "- `{MEMORY_JOURNAL_DIR}/`: Append-only `YYYY-MM.md` interaction/decision journal."
    );
    let _ = writeln!(
        out,
        "- `{MEMORY_ARCHIVE_FILE}` & `{MEMORY_READD_GUARD_FILE}`: Archived memory and 14-day Re-add Guard ledger."
    );
    let _ = writeln!(
        out,
        "- `{CONNECTORS_FILE}`: Secret-free declarative connector bindings."
    );
    let _ = writeln!(
        out,
        "- `{SKILLS_DIR}/`: Per-Bot custom skills (`{SKILLS_DIR}/<name>/SKILL.md`)."
    );
    let _ = writeln!(
        out,
        "- `{AUTOMATIONS_DIR}/`: Built-in and custom Pulse automation definitions."
    );
    let _ = writeln!(
        out,
        "- `{ARTIFACTS_DIR}/` & `{COLLECTION_DIR}/`: Deliverables and curated reference materials."
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "## Connectors");
    if sorted_connectors.is_empty() {
        let _ = writeln!(
            out,
            "- None bound yet. Add declarative entries to `{CONNECTORS_FILE}` or propose one via `connector_offer`."
        );
    } else {
        for connector in sorted_connectors {
            let status = if connector.requires_rebind {
                "requires_rebind"
            } else if connector.enabled {
                "enabled"
            } else {
                "disabled"
            };
            let provider = connector
                .provider
                .as_deref()
                .map(|p| format!(" ({p})"))
                .unwrap_or_default();
            let worker_flag = if connector.inheritable_by_workers {
                "worker-inheritable"
            } else {
                "coordinator-only"
            };
            let mut tools = connector.allowed_tools.clone();
            tools.sort();
            let tools_summary = if tools.is_empty() {
                "default tools".to_string()
            } else {
                format!("tools: {}", tools.join(", "))
            };
            let _ = writeln!(
                out,
                "- `{}`{} — `{}` [{} | {} | {}]",
                connector.binding_id,
                provider,
                connector.connector_kind.as_str(),
                status,
                worker_flag,
                tools_summary
            );
        }
    }

    out
}
