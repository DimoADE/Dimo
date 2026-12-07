use serde_json::{Map, Value};

use super::{
    contributions::PackageAppContributions,
    manifest_parse::string_array,
    model::{
        CapabilityRequest, PackageWarning, PluginEntrypoints, RuntimeContribution, RuntimeInstall,
        default_worker_max_frame_bytes,
    },
};
use crate::PluginError;

pub(super) struct V4Contract<'a> {
    pub(super) object: &'a Map<String, Value>,
    pub(super) api_version: &'a str,
    pub(super) publisher: Option<&'a str>,
    pub(super) entrypoints: &'a PluginEntrypoints,
    pub(super) app: &'a PackageAppContributions,
    pub(super) permissions: &'a [CapabilityRequest],
    pub(super) runtimes: &'a [RuntimeContribution],
    pub(super) warnings: &'a [PackageWarning],
}

pub(super) fn validate_v4_contract(contract: V4Contract<'_>) -> Result<(), PluginError> {
    let V4Contract {
        object,
        api_version,
        publisher,
        entrypoints,
        app,
        permissions,
        runtimes,
        warnings,
    } = contract;
    const TOP_LEVEL_V1: &[&str] = &[
        "$schema",
        "manifestVersion",
        "apiVersion",
        "id",
        "publisher",
        "version",
        "name",
        "description",
        "readme",
        "content",
        "config",
        "_productContract",
        "_pluginDependencies",
        "engines",
        "entrypoints",
        "permissions",
        "integrations",
        "contributes",
        "interface",
    ];
    const TOP_LEVEL_V2_EXTRA: &[&str] = &[
        "settingsSchema",
        "themes",
        "main",
        "styles",
        "slashCommands",
        "commands",
        "toolbarItems",
        "statusItems",
        "composerActions",
    ];
    if let Some(field) = object.keys().find(|field| {
        !(TOP_LEVEL_V1.contains(&field.as_str())
            || api_version == "2.0" && TOP_LEVEL_V2_EXTRA.contains(&field.as_str()))
    }) {
        return Err(PluginError::invalid_manifest(format!(
            "unknown v4 manifest field `{field}`"
        )));
    }
    if !matches!(api_version, "1.0" | "2.0") {
        return Err(PluginError::invalid_manifest(format!(
            "unsupported v4 apiVersion `{api_version}`"
        )));
    }
    if publisher.is_none_or(str::is_empty) {
        return Err(PluginError::invalid_manifest(
            "v4 plugins require a non-empty publisher",
        ));
    }
    if api_version == "1.0"
        && !app.surfaces.is_empty()
        && (entrypoints.app.is_none()
            || entrypoints.app_document.is_none()
            || entrypoints.worker.is_none())
    {
        return Err(PluginError::invalid_manifest(
            "v4 App surfaces require valid App and Worker entrypoints",
        ));
    }
    if !app.preview_providers.is_empty() && entrypoints.worker.is_none() {
        return Err(PluginError::invalid_manifest(
            "v4 preview providers require a Worker entrypoint",
        ));
    }
    if let Some(entrypoints_value) = object.get("entrypoints") {
        let entrypoints_object = entrypoints_value
            .as_object()
            .ok_or_else(|| PluginError::invalid_manifest("v4 entrypoints must be an object"))?;
        if let Some(kind) = entrypoints_object
            .keys()
            .find(|kind| !matches!(kind.as_str(), "worker" | "app"))
        {
            return Err(PluginError::invalid_manifest(format!(
                "unknown v4 entrypoint `{kind}`"
            )));
        }
        if let Some(worker) = entrypoints_object.get("worker") {
            let worker = worker.as_object().ok_or_else(|| {
                PluginError::invalid_manifest("worker entrypoint must be an object")
            })?;
            let compiled_runtime = compiled_worker_runtime(worker)?;
            if !matches!(compiled_runtime.as_str(), "node" | "python" | "native") {
                return Err(PluginError::invalid_manifest(
                    "Worker must declare runtime node|python|native and protocol 1.1",
                ));
            }
            validate_v4_object_keys(
                entrypoints_object.get("worker").expect("worker entrypoint"),
                "Worker entrypoint",
                &["path", "runtime", "protocol", "maxFrameMiB"],
            )?;
            if let Some(value) = worker.get("maxFrameMiB") {
                let mib = value.as_u64();
                if mib.is_none_or(|mib| !(1..=128).contains(&mib)) {
                    return Err(PluginError::invalid_manifest(
                        "entrypoints.worker.maxFrameMiB must be an integer from 1 to 128",
                    ));
                }
            }
        }
        if let Some(app) = entrypoints_object.get("app") {
            validate_v4_object_keys(
                app,
                "App entrypoint",
                &["root", "document", "entry", "styles", "protocol"],
            )?;
            let app = app.as_object().expect("validated object");
            let protocol = app.get("protocol").and_then(Value::as_str);
            if api_version == "2.0" {
                let has_doc_or_entry_or_styles =
                    app.get("document").and_then(Value::as_str).is_some()
                        || app.get("entry").and_then(Value::as_str).is_some()
                        || app.get("styles").and_then(Value::as_str).is_some();
                if !matches!(protocol, Some("1.0" | "2.0") | None) || !has_doc_or_entry_or_styles {
                    return Err(PluginError::invalid_manifest(
                        "v4 App entrypoint in apiVersion 2.0 requires entry, styles, or document",
                    ));
                }
            } else if protocol != Some("1.0")
                || app.get("document").and_then(Value::as_str).is_none()
            {
                return Err(PluginError::invalid_manifest(
                    "v4 App entrypoint requires document and protocol 1.0",
                ));
            }
        }
    }
    if let Some(warning) = warnings.iter().find(|warning| {
        matches!(
            warning.code.as_str(),
            "entrypoint_invalid"
                | "permissions_invalid"
                | "runtime_unsupported"
                | "app_file_opener_invalid"
                | "app_surface_invalid"
                | "preview_provider_invalid"
                | "invocation_invalid"
        )
    }) {
        return Err(PluginError::invalid_manifest(format!(
            "v4 package is incompatible: {}",
            warning.message
        )));
    }
    let declared_permission_count = object
        .get("permissions")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if declared_permission_count != permissions.len() {
        return Err(PluginError::invalid_manifest(
            "v4 package contains an invalid permission declaration",
        ));
    }
    if let Some(declarations) = object.get("permissions").and_then(Value::as_array) {
        let mut ids = std::collections::BTreeSet::new();
        let mut capabilities = std::collections::BTreeSet::new();
        for declaration in declarations {
            validate_v4_object_keys(
                declaration,
                "permission",
                &[
                    "id",
                    "capability",
                    "scope",
                    "reason",
                    "optional",
                    "trustTier",
                ],
            )?;
            let id = declaration
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| PluginError::invalid_manifest("v4 permission id is required"))?;
            if !ids.insert(id) {
                return Err(PluginError::invalid_manifest(format!(
                    "duplicate v4 permission `{id}`"
                )));
            }
            let capability = declaration
                .get("capability")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    PluginError::invalid_manifest("v4 permission capability is required")
                })?;
            if !capabilities.insert(capability) {
                return Err(PluginError::invalid_manifest(format!(
                    "duplicate v4 capability `{capability}`"
                )));
            }
        }
    }
    const CAPABILITIES: &[&str] = &[
        "runtime.execute",
        "runtime.lock",
        "artifact.preview",
        "net.fetch",
        "net.websocket",
        "fs.read",
        "fs.write",
        "env.read",
        "secret.keep",
        "storage.kv",
    ];
    if let Some(permission) = permissions
        .iter()
        .find(|permission| !CAPABILITIES.contains(&permission.capability.as_str()))
    {
        return Err(PluginError::invalid_manifest(format!(
            "unknown v4 capability `{}`",
            permission.capability
        )));
    }
    if let Some(contributes) = object.get("contributes").and_then(Value::as_object) {
        const KINDS: &[&str] = &[
            "agent.skills",
            "agent.invocations",
            "agent.mcp",
            "app.fileOpeners",
            "app.surfaces",
            "artifact.previewProviders",
            "runtimes",
        ];
        if let Some(kind) = contributes
            .keys()
            .find(|kind| !KINDS.contains(&kind.as_str()))
        {
            return Err(PluginError::invalid_manifest(format!(
                "unknown required contribution kind `{kind}`"
            )));
        }
        for (kind, declarations) in contributes {
            if kind == "agent.mcp" {
                continue;
            }
            let declarations = declarations.as_array().ok_or_else(|| {
                PluginError::invalid_manifest(format!("v4 contribution `{kind}` must be an array"))
            })?;
            let mut ids = std::collections::BTreeSet::new();
            for declaration in declarations {
                validate_v4_contribution(kind, declaration)?;
                let id = declaration
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        PluginError::invalid_manifest(format!(
                            "v4 contribution `{kind}` requires id"
                        ))
                    })?;
                if !ids.insert(id) {
                    return Err(PluginError::invalid_manifest(format!(
                        "duplicate v4 contribution `{kind}/{id}`"
                    )));
                }
            }
        }
        validate_v4_contribution_references(contributes)?;
    }
    let engines_opt = object.get("engines");
    if engines_opt.is_none() && api_version != "2.0" {
        return Err(PluginError::invalid_manifest("v4 plugins require engines"));
    }
    if let Some(engines_val) = engines_opt {
        let engines = engines_val
            .as_object()
            .ok_or_else(|| PluginError::invalid_manifest("v4 plugins require engines"))?;
        let mut canonical_engines = std::collections::BTreeMap::<&str, &str>::new();
        for (name, value) in engines {
            let canonical = match name.as_str() {
                // Packages published before the Dimo rename declare `engines.vibex`.
                "vibex" => "dimo",
                other => other,
            };
            if !matches!(canonical, "dimo" | "pluginSdk") {
                return Err(PluginError::invalid_manifest(format!(
                    "unknown v4 engine `{name}`"
                )));
            }
            let Some(requirement) = value.as_str() else {
                return Err(PluginError::invalid_manifest(format!(
                    "engines.{name} must be a version requirement"
                )));
            };
            if canonical_engines.contains_key(canonical) && name != canonical {
                continue;
            }
            canonical_engines.insert(canonical, requirement);
        }
        for (name, supported) in [
            ("dimo", &[env!("CARGO_PKG_VERSION")][..]),
            ("pluginSdk", &["1.0.0", "2.0.0"][..]),
        ] {
            let Some(requirement) = canonical_engines.get(name).copied() else {
                if api_version == "2.0" {
                    continue;
                }
                return Err(PluginError::invalid_manifest(format!(
                    "engines.{name} is required"
                )));
            };
            let normalized_requirement = requirement
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(", ");
            let requirement =
                semver::VersionReq::parse(&normalized_requirement).map_err(|error| {
                    PluginError::invalid_manifest(format!("invalid engines.{name}: {error}"))
                })?;
            let mut matched = false;
            let mut first_actual = None;
            for actual_str in supported {
                let actual = semver::Version::parse(actual_str).map_err(|error| {
                    PluginError::invalid_manifest(format!("invalid host {name} version: {error}"))
                })?;
                if first_actual.is_none() {
                    first_actual = Some(actual.clone());
                }
                if requirement.matches(&actual) {
                    matched = true;
                    break;
                }
            }
            if !matched {
                let actual = first_actual.expect("at least one supported version");
                return Err(PluginError::invalid_manifest(format!(
                    "engines.{name} does not support {actual}"
                )));
            }
        }
    }
    if runtimes.iter().any(|runtime| {
        !matches!(
            runtime.install,
            RuntimeInstall::Existing
                | RuntimeInstall::Binary { .. }
                | RuntimeInstall::Archive { .. }
        )
    }) {
        return Err(PluginError::invalid_manifest(
            "v4 Runtime contributions must use existing, verified binary, or verified archive installers",
        ));
    }
    Ok(())
}

pub(super) fn worker_frame_bytes(worker: &Map<String, Value>) -> usize {
    worker
        .get("maxFrameMiB")
        .and_then(Value::as_u64)
        .filter(|mib| (1..=128).contains(mib))
        .map(|mib| (mib as usize) * 1024 * 1024)
        .unwrap_or_else(default_worker_max_frame_bytes)
}

pub(super) fn compiled_worker_runtime(worker: &Map<String, Value>) -> Result<String, PluginError> {
    if let Some(runtime) = worker.get("runtime").and_then(Value::as_str) {
        if worker.contains_key("format") {
            return Err(PluginError::invalid_manifest(
                "Worker format is not a public field; write runtime only",
            ));
        }
        if worker.get("protocol").and_then(Value::as_str) != Some("1.1") {
            return Err(PluginError::invalid_manifest(
                "Worker protocol must be 1.1 when runtime is declared",
            ));
        }
        return Ok(runtime.to_owned());
    }
    Err(PluginError::invalid_manifest(
        "Worker must declare runtime node|python|native and protocol 1.1",
    ))
}

fn validate_v4_contribution_references(
    contributes: &Map<String, Value>,
) -> Result<(), PluginError> {
    let ids = |kind: &str| {
        contributes
            .get(kind)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item.get("id").and_then(Value::as_str))
            .collect::<std::collections::BTreeSet<_>>()
    };
    let skills = ids("agent.skills");
    let runtimes = ids("runtimes");
    let previews = ids("artifact.previewProviders");
    let surfaces = ids("app.surfaces");
    let require_reference =
        |kind: &str, reference: &str, available: &std::collections::BTreeSet<&str>| {
            if available.contains(reference) {
                Ok(())
            } else {
                Err(PluginError::invalid_manifest(format!(
                    "v4 {kind} references missing contribution `{reference}`"
                )))
            }
        };
    for opener in contributes
        .get("app.fileOpeners")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(provider) = opener.get("previewProvider").and_then(Value::as_str) {
            require_reference("file opener", provider, &previews)?;
        }
        if let Some(surface) = opener.get("editorSurface").and_then(Value::as_str) {
            require_reference("file opener", surface, &surfaces)?;
            let editor_surface = contributes
                .get("app.surfaces")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|candidate| candidate.get("id").and_then(Value::as_str) == Some(surface));
            if editor_surface
                .and_then(|candidate| candidate.get("slot"))
                .and_then(Value::as_str)
                != Some("artifact.editor")
            {
                return Err(PluginError::invalid_manifest(format!(
                    "v4 file opener references non-editor App surface `{surface}`"
                )));
            }
        }
    }
    for provider in contributes
        .get("artifact.previewProviders")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(runtime) = provider.get("runtime").and_then(Value::as_str) {
            require_reference("preview provider", runtime, &runtimes)?;
        }
    }
    for invocation in contributes
        .get("agent.invocations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(requires) = invocation.get("requires") {
            for skill in string_array(requires.get("skills")) {
                require_reference("invocation Skill", &skill, &skills)?;
            }
            for runtime in string_array(requires.get("runtimes")) {
                require_reference("invocation Runtime", &runtime, &runtimes)?;
            }
        }
        if let Some(provider) = invocation
            .pointer("/artifactIntent/previewProvider")
            .and_then(Value::as_str)
        {
            require_reference("invocation preview", provider, &previews)?;
        }
    }
    Ok(())
}

fn validate_v4_contribution(kind: &str, declaration: &Value) -> Result<(), PluginError> {
    let keys: &[&str] = match kind {
        "agent.skills" => &["id", "kindVersion", "path", "targets", "required", "domain"],
        "agent.invocations" => &[
            "id",
            "kindVersion",
            "label",
            "entrypoints",
            "handler",
            "promptBlocks",
            "requires",
            "artifactIntent",
            "required",
        ],
        "app.fileOpeners" => &[
            "id",
            "kindVersion",
            "label",
            "extensions",
            "fileNameSuffixes",
            "mediaTypes",
            "priority",
            "previewProvider",
            "editorSurface",
            "required",
        ],
        "app.surfaces" => &[
            "id",
            "kindVersion",
            "label",
            "slot",
            "appEntrypoint",
            "route",
            "handler",
            "allowedMethods",
            "minHeight",
            "nativeRenderer",
            "required",
        ],
        "artifact.previewProviders" => &[
            "id",
            "kindVersion",
            "mediaTypes",
            "runtime",
            "maxConcurrentPreviews",
            "handler",
            "process",
            "required",
        ],
        "runtimes" => &[
            "id",
            "kindVersion",
            "kind",
            "version",
            "command",
            "entrypoint",
            "distributions",
            "probe",
            "required",
        ],
        _ => return Ok(()),
    };
    validate_v4_object_keys(declaration, kind, keys)?;
    if declaration.get("kindVersion").and_then(Value::as_u64) != Some(1) {
        return Err(PluginError::invalid_manifest(format!(
            "unsupported v4 contribution version for `{kind}`"
        )));
    }
    match kind {
        "app.fileOpeners" => {
            let has_preview = declaration
                .get("previewProvider")
                .and_then(Value::as_str)
                .is_some();
            let has_editor = declaration
                .get("editorSurface")
                .and_then(Value::as_str)
                .is_some();
            if has_preview == has_editor {
                return Err(PluginError::invalid_manifest(
                    "v4 file opener requires exactly one of previewProvider or editorSurface",
                ));
            }
        }
        "agent.invocations" => {
            if let Some(requires) = declaration.get("requires") {
                validate_v4_object_keys(requires, "invocation requires", &["skills", "runtimes"])?;
            }
            if let Some(intent) = declaration.get("artifactIntent") {
                validate_v4_object_keys(
                    intent,
                    "invocation artifactIntent",
                    &["mediaTypes", "previewProvider"],
                )?;
            }
            if let Some(blocks) = declaration.get("promptBlocks").and_then(Value::as_array) {
                for block in blocks {
                    validate_v4_object_keys(block, "invocation prompt block", &["type", "text"])?;
                }
            }
        }
        "artifact.previewProviders" => {
            if let Some(process) = declaration.get("process") {
                validate_v4_object_keys(
                    process,
                    "preview process",
                    &["argv", "readyTimeoutSeconds", "environment"],
                )?;
            }
        }
        "runtimes" => {
            if let Some(probe) = declaration.get("probe") {
                if probe.as_array().is_some() {
                    if probe
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|item| !item.is_string())
                    {
                        return Err(PluginError::invalid_manifest(
                            "v4 Runtime probe array must contain strings",
                        ));
                    }
                } else {
                    validate_v4_object_keys(
                        probe,
                        "Runtime probe",
                        &["argv", "timeoutSeconds", "versionPattern"],
                    )?;
                }
            }
            if let Some(distributions) = declaration.get("distributions").and_then(Value::as_object)
            {
                for distribution in distributions.values() {
                    validate_v4_object_keys(
                        distribution,
                        "Runtime distribution",
                        &["url", "sha256"],
                    )?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_v4_object_keys(value: &Value, label: &str, keys: &[&str]) -> Result<(), PluginError> {
    let object = value
        .as_object()
        .ok_or_else(|| PluginError::invalid_manifest(format!("v4 {label} must be an object")))?;
    if let Some(field) = object.keys().find(|field| !keys.contains(&field.as_str())) {
        return Err(PluginError::invalid_manifest(format!(
            "unknown v4 {label} field `{field}`"
        )));
    }
    Ok(())
}
