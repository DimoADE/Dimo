use super::*;
use crate::PluginSourceKind;

fn sample_command(name: &str, tool: &str) -> CliExtensionCommandSpec {
    CliExtensionCommandSpec {
        name: name.to_owned(),
        summary: format!("Run {name}"),
        binding: CliExtensionBinding::Mcp {
            tool: tool.to_owned(),
        },
        positionals: Vec::new(),
        flags: vec![CliExtensionFlagSpec {
            name: "target-id".to_owned(),
            flag_type: CliExtensionFlagType::String,
            required: true,
            repeatable: false,
            description: Some("Target identifier".to_owned()),
            allowed_values: Vec::new(),
            param: Some("targetId".to_owned()),
        }],
        examples: vec![format!("dimo x alpha {name} --target-id t1 --json")],
        timeout_seconds: None,
    }
}

fn sample_entry(publisher: &str, plugin_id: &str, namespace: &str) -> CliExtensionEntry {
    CliExtensionEntry {
        plugin_id: plugin_id.to_owned(),
        publisher: publisher.to_owned(),
        canonical_key: canonical_plugin_key(Some(publisher), plugin_id),
        namespace: namespace.to_owned(),
        summary: Some(format!("{plugin_id} CLI")),
        commands: vec![sample_command("ping", &format!("{plugin_id}_ping"))],
    }
}

fn write_fixture(root: &Path, relative: &str, content: &str) {
    let full = root.join(relative);
    fs::create_dir_all(full.parent().expect("parent")).expect("create parent");
    fs::write(full, content).expect("write fixture");
}

fn write_minimal_v4_plugin(
    root: &Path,
    namespace: &str,
    cli_json: &str,
    mcp_tools: &[&str],
    with_worker: bool,
) {
    let mut integrations = vec![json!({
        "id": "demo-cli",
        "kind": "cli.command",
        "namespace": namespace,
        "resource": "contents/cli/demo.json"
    })];
    if !mcp_tools.is_empty() {
        integrations.push(json!({
            "id": "demo-mcp",
            "kind": "content.mcp",
            "resource": "contents/mcps/demo.json"
        }));
    }
    let mut manifest = json!({
        "manifestVersion": 4,
        "apiVersion": "2.0",
        "id": "demo-plugin",
        "publisher": "acme",
        "version": "1.0.0",
        "name": "Demo Plugin",
        "readme": "README.md",
        "content": {
            "root": "contents",
            "index": ".dimo-plugin/content.index.json"
        },
        "config": {
            "schema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        "engines": {
            "dimo": ">=0.1.3 <1.0.0",
            "pluginSdk": "^2.0.0"
        },
        "integrations": integrations
    });
    if with_worker {
        manifest["entrypoints"] = json!({
            "worker": {
                "path": "dist/worker.mjs",
                "runtime": "node",
                "protocol": "1.1"
            }
        });
        write_fixture(root, "dist/worker.mjs", "export default {};\n");
    }
    write_fixture(
        root,
        ".dimo-plugin/plugin.json",
        &serde_json::to_string_pretty(&manifest).expect("manifest json"),
    );
    write_fixture(
        root,
        "README.md",
        "---\nsummary: Demo CLI plugin.\n---\n# Demo\n",
    );
    write_fixture(root, "config.json", "{}\n");
    write_fixture(root, "contents/cli/demo.json", cli_json);
    let mut index_items = vec![json!({
        "path": "contents/cli/demo.json",
        "kind": "cli",
        "title": "Demo CLI"
    })];
    if !mcp_tools.is_empty() {
        write_fixture(root, "dist/mcp/demo.mjs", "export {};\n");
        let tools: Vec<Value> = mcp_tools
            .iter()
            .map(|name| json!({ "name": name, "group": "demo" }))
            .collect();
        write_fixture(
            root,
            "contents/mcps/demo.json",
            &serde_json::to_string_pretty(&json!({
                "managedRuntime": {
                    "entrypoint": "dist/mcp/demo.mjs",
                    "protocolRevision": "2026-07-28",
                    "defaultBinding": "all-compatible-agents"
                },
                "tools": tools
            }))
            .expect("mcp json"),
        );
        index_items.push(json!({
            "path": "contents/mcps/demo.json",
            "kind": "mcp",
            "title": "Demo MCP"
        }));
    }
    write_fixture(
        root,
        ".dimo-plugin/content.index.json",
        &serde_json::to_string_pretty(&json!({
            "schemaVersion": 1,
            "items": index_items
        }))
        .expect("content index json"),
    );
}

#[test]
fn reserved_official_domains_are_rejected() {
    for reserved in RESERVED_OFFICIAL_DOMAINS {
        let err = validate_cli_namespace(reserved)
            .expect_err("reserved official domain must be rejected");
        assert_eq!(err.code(), "cli_command_namespace_reserved");
    }
    assert!(validate_cli_namespace("computer").is_ok());
    assert!(validate_cli_namespace("my-tool-2").is_ok());

    for bad in ["dimo/computer", "Computer", "a", "1tool", "bad_name"] {
        let err = validate_cli_namespace(bad).expect_err("invalid namespace must fail");
        assert_eq!(err.code(), "cli_command_namespace_invalid");
    }
}

#[test]
fn package_inspect_rejects_reserved_domain_and_unowned_bindings() {
    let reserved_dir = tempfile::tempdir().expect("tempdir");
    let valid_cli = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "summary": "Demo",
        "commands": [{
            "name": "ping",
            "summary": "Ping",
            "binding": { "type": "mcp", "tool": "demo_ping" }
        }]
    }))
    .unwrap();
    write_minimal_v4_plugin(
        reserved_dir.path(),
        "browser",
        &valid_cli,
        &["demo_ping"],
        false,
    );
    let err = PluginPackage::inspect(reserved_dir.path(), PluginSourceKind::Snapshot)
        .expect_err("reserved namespace must fail package inspect");
    assert_eq!(err.code(), "cli_command_namespace_reserved");

    // Unowned MCP tool binding must fail
    let unowned_mcp_dir = tempfile::tempdir().expect("tempdir");
    let unowned_mcp_cli = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "commands": [{
            "name": "steal",
            "summary": "Reference foreign tool",
            "binding": { "type": "mcp", "tool": "foreign_tool" }
        }]
    }))
    .unwrap();
    write_minimal_v4_plugin(
        unowned_mcp_dir.path(),
        "demo",
        &unowned_mcp_cli,
        &["demo_ping"],
        false,
    );
    let err = PluginPackage::inspect(unowned_mcp_dir.path(), PluginSourceKind::Snapshot)
        .expect_err("unowned MCP tool must fail inspect");
    assert_eq!(err.code(), "cli_command_binding_unowned");

    // Worker binding without worker entrypoint must fail
    let no_worker_dir = tempfile::tempdir().expect("tempdir");
    let worker_cli = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "commands": [{
            "name": "run",
            "summary": "Run worker",
            "binding": { "type": "worker", "handler": "cli.run" }
        }]
    }))
    .unwrap();
    write_minimal_v4_plugin(no_worker_dir.path(), "demo", &worker_cli, &[], false);
    let err = PluginPackage::inspect(no_worker_dir.path(), PluginSourceKind::Snapshot)
        .expect_err("worker binding without worker entrypoint must fail inspect");
    assert_eq!(err.code(), "cli_command_binding_unowned");

    // Duplicate command names must fail
    let dup_dir = tempfile::tempdir().expect("tempdir");
    let dup_cli = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "commands": [
            { "name": "ping", "summary": "First", "binding": { "type": "mcp", "tool": "demo_ping" } },
            { "name": "ping", "summary": "Second", "binding": { "type": "mcp", "tool": "demo_ping" } }
        ]
    }))
    .unwrap();
    write_minimal_v4_plugin(dup_dir.path(), "demo", &dup_cli, &["demo_ping"], false);
    let err = PluginPackage::inspect(dup_dir.path(), PluginSourceKind::Snapshot)
        .expect_err("duplicate command names must fail inspect");
    assert_eq!(err.code(), "cli_command_duplicate_name");

    // Valid MCP + worker plugin succeeds
    let ok_dir = tempfile::tempdir().expect("tempdir");
    let ok_cli = serde_json::to_string(&json!({
        "schemaVersion": 1,
        "summary": "Demo CLI",
        "commands": [
            { "name": "ping", "summary": "Ping via MCP", "binding": { "type": "mcp", "tool": "demo_ping" } },
            { "name": "run", "summary": "Run via worker", "binding": { "type": "worker", "handler": "cli.run" } }
        ]
    }))
    .unwrap();
    write_minimal_v4_plugin(ok_dir.path(), "demo", &ok_cli, &["demo_ping"], true);
    let pkg = PluginPackage::inspect(ok_dir.path(), PluginSourceKind::Snapshot)
        .expect("valid cli.command plugin must inspect");
    assert_eq!(pkg.app.cli_commands.len(), 1);
    assert_eq!(pkg.app.cli_commands[0].namespace, "demo");
    assert_eq!(pkg.app.cli_commands[0].commands.len(), 2);
}

#[test]
fn unique_namespace_resolves_short_and_canonical_targets() {
    let entry = sample_entry("acme", "alpha-plugin", "alpha");
    let registry = CliExtensionRegistry::build(vec![entry], &BTreeMap::new());

    assert_eq!(
        registry.get_namespace("alpha"),
        Some(&NamespaceResolution::Unique("acme/alpha-plugin".to_owned()))
    );
    assert!(registry.conflicts().is_empty());

    let by_ns = registry
        .resolve_invocation(CliExtensionTarget::namespace("alpha"), "ping")
        .expect("unique namespace resolves");
    assert_eq!(by_ns.canonical_key, "acme/alpha-plugin");
    assert_eq!(by_ns.plugin_id, "alpha-plugin");
    assert!(!by_ns.via_canonical);

    let by_canon = registry
        .resolve_invocation(CliExtensionTarget::canonical("acme/alpha-plugin"), "ping")
        .expect("canonical key resolves");
    assert_eq!(by_canon.canonical_key, "acme/alpha-plugin");
    assert!(by_canon.via_canonical);

    let catalog = registry.catalog_json();
    assert_eq!(catalog["canonicalEntries"].as_array().unwrap().len(), 1);
    assert_eq!(catalog["conflicts"].as_array().unwrap().len(), 0);
    assert_eq!(catalog["namespaces"]["alpha"]["status"], "unique");
    assert_eq!(catalog["commands"][0]["namespaceActive"], true);
}

#[test]
fn two_plugins_claiming_same_namespace_fail_closed_while_canonical_works() {
    let first = sample_entry("acme", "plugin-a", "shared");
    let second = sample_entry("beta", "plugin-b", "shared");
    let registry = CliExtensionRegistry::build(vec![first, second], &BTreeMap::new());

    assert_eq!(
        registry.get_namespace("shared"),
        Some(&NamespaceResolution::Conflict(vec![
            "acme/plugin-a".to_owned(),
            "beta/plugin-b".to_owned(),
        ]))
    );

    let err = registry
        .resolve_invocation(CliExtensionTarget::namespace("shared"), "ping")
        .expect_err("colliding short namespace must fail closed");
    assert_eq!(
        err,
        CliExtensionResolveError::Conflict {
            namespace: "shared".to_owned(),
            candidates: vec!["acme/plugin-a".to_owned(), "beta/plugin-b".to_owned()],
        }
    );

    // Canonical addresses ALWAYS continue resolving cleanly during conflict.
    let resolved_a = registry
        .resolve_invocation(CliExtensionTarget::canonical("acme/plugin-a"), "ping")
        .expect("canonical A resolves during conflict");
    assert_eq!(resolved_a.plugin_id, "plugin-a");
    assert!(resolved_a.via_canonical);

    let resolved_b = registry
        .resolve_invocation(CliExtensionTarget::canonical("beta/plugin-b"), "ping")
        .expect("canonical B resolves during conflict");
    assert_eq!(resolved_b.plugin_id, "plugin-b");
    assert!(resolved_b.via_canonical);

    let catalog = registry.catalog_json();
    assert_eq!(catalog["conflicts"].as_array().unwrap().len(), 1);
    assert_eq!(catalog["namespaces"]["shared"]["status"], "conflict");
    assert_eq!(catalog["commands"][0]["namespaceActive"], false);
    assert_eq!(catalog["commands"][1]["namespaceActive"], false);
}

#[test]
fn user_alias_pin_resolves_conflict_and_disabling_plugin_cleans_up() {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = CliAliasStore::new(dir.path());
    assert!(store.list().unwrap().is_empty());

    let aliases = store.set("shared", "beta/plugin-b").expect("pin alias");
    assert_eq!(
        aliases.get("shared").map(String::as_str),
        Some("beta/plugin-b")
    );

    let first = sample_entry("acme", "plugin-a", "shared");
    let second = sample_entry("beta", "plugin-b", "shared");
    let registry = CliExtensionRegistry::build(vec![first.clone(), second], &aliases);

    assert_eq!(
        registry.get_namespace("shared"),
        Some(&NamespaceResolution::Pinned("beta/plugin-b".to_owned()))
    );
    let resolved = registry
        .resolve_invocation(CliExtensionTarget::namespace("shared"), "ping")
        .expect("pinned namespace resolves");
    assert_eq!(resolved.canonical_key, "beta/plugin-b");
    assert!(!resolved.via_canonical);

    // Disable/uninstall beta/plugin-b: prune alias and rebuild registry without plugin-b
    let cleared = store.prune_for_plugin("beta/plugin-b").expect("prune");
    assert_eq!(cleared, vec!["shared".to_owned()]);
    assert!(store.list().unwrap().is_empty());

    // With only plugin-a remaining, namespace becomes unique to plugin-a.
    let after_disable = CliExtensionRegistry::build(vec![first], &store.list().unwrap());
    assert_eq!(
        after_disable.get_namespace("shared"),
        Some(&NamespaceResolution::Unique("acme/plugin-a".to_owned()))
    );

    // With all plugins disabled, namespace returns NotFound.
    let empty = CliExtensionRegistry::build(Vec::new(), &store.list().unwrap());
    let missing = empty
        .resolve_invocation(CliExtensionTarget::namespace("shared"), "ping")
        .expect_err("disabled plugin must return NotFound");
    assert!(matches!(missing, CliExtensionResolveError::NotFound { .. }));

    // Also test clear() directly.
    store.set("shared", "acme/plugin-a").unwrap();
    assert!(store.clear("shared").unwrap());
    assert!(!store.clear("shared").unwrap());
}

#[test]
fn stale_pin_pointing_to_disabled_plugin_does_not_bypass_conflict() {
    let mut aliases = BTreeMap::new();
    aliases.insert("shared".to_owned(), "gamma/disabled-plugin".to_owned());

    let first = sample_entry("acme", "plugin-a", "shared");
    let second = sample_entry("beta", "plugin-b", "shared");
    let registry = CliExtensionRegistry::build(vec![first, second], &aliases);

    assert_eq!(
        registry.get_namespace("shared"),
        Some(&NamespaceResolution::Conflict(vec![
            "acme/plugin-a".to_owned(),
            "beta/plugin-b".to_owned(),
        ]))
    );
}

#[test]
fn from_installed_plugins_excludes_disabled_plugins() {
    let dir = tempfile::tempdir().expect("tempdir");
    let pkg = PluginPackage::for_test(
        "alpha-plugin",
        "Alpha",
        "1.0.0",
        PluginSourceKind::Snapshot,
        dir.path(),
    );
    let mut enabled_pkg = pkg.clone();
    enabled_pkg.publisher = Some("acme".to_owned());
    enabled_pkg.app.cli_commands.push(CliCommandContribution {
        id: "alpha-cli".to_owned(),
        namespace: "alpha".to_owned(),
        resource: "contents/cli/alpha.json".to_owned(),
        summary: Some("Alpha CLI".to_owned()),
        commands: vec![sample_command("ping", "alpha_ping")],
    });

    let mut disabled_pkg = enabled_pkg.clone();
    disabled_pkg.id = crate::PluginId::from_string("beta-plugin".to_owned());
    disabled_pkg.publisher = Some("beta".to_owned());

    let plugins = vec![
        InstalledPlugin {
            package: enabled_pkg,
            activation: PluginActivation::Enabled,
            package_digest: "digest-a".to_owned(),
        },
        InstalledPlugin {
            package: disabled_pkg,
            activation: PluginActivation::Disabled,
            package_digest: "digest-b".to_owned(),
        },
    ];

    let registry = CliExtensionRegistry::from_installed_plugins(&plugins, &BTreeMap::new());
    assert_eq!(
        registry.get_namespace("alpha"),
        Some(&NamespaceResolution::Unique("acme/alpha-plugin".to_owned()))
    );
    assert!(
        registry
            .resolve_invocation(CliExtensionTarget::canonical("beta/beta-plugin"), "ping")
            .is_err()
    );
}

#[test]
fn computer_use_dogfood_package_inspects_and_resolves_all_19_commands() {
    let plugin_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/computer-use");
    let package = PluginPackage::inspect(&plugin_root, PluginSourceKind::Snapshot)
        .expect("plugins/computer-use must pass Rust package inspection");
    assert_eq!(package.app.cli_commands.len(), 1);
    let contribution = &package.app.cli_commands[0];
    assert_eq!(contribution.id, "computer-cli");
    assert_eq!(contribution.namespace, "computer");
    assert_eq!(contribution.commands.len(), 19);

    let entries = CliExtensionEntry::from_package(&package);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].canonical_key, "dimo/dimo-plugin-computer-use");

    let registry = CliExtensionRegistry::build(entries, &BTreeMap::new());
    assert_eq!(
        registry.get_namespace("computer"),
        Some(&NamespaceResolution::Unique(
            "dimo/dimo-plugin-computer-use".to_owned()
        ))
    );

    let expected_commands = [
        "apps",
        "windows",
        "request-control",
        "snapshot",
        "screenshot",
        "verify",
        "click",
        "drag",
        "scroll",
        "type",
        "press-key",
        "hold-key",
        "set-value",
        "restore",
        "invoke-menu",
        "launch-app",
        "set-window-frame",
        "clipboard-read",
        "clipboard-write",
    ];
    for name in expected_commands {
        let via_ns = registry
            .resolve_invocation(CliExtensionTarget::namespace("computer"), name)
            .unwrap_or_else(|err| panic!("short namespace `{name}` should resolve: {err}"));
        assert!(!via_ns.via_canonical);
        let via_canon = registry
            .resolve_invocation(
                CliExtensionTarget::canonical("dimo/dimo-plugin-computer-use"),
                name,
            )
            .unwrap_or_else(|err| panic!("canonical `{name}` should resolve: {err}"));
        assert!(via_canon.via_canonical);
        assert_eq!(via_ns.command.binding, via_canon.command.binding);
        if name == "request-control" {
            assert_eq!(
                via_ns.command.binding,
                CliExtensionBinding::Worker {
                    handler: "cli.requestControl".to_owned(),
                }
            );
            assert_eq!(via_ns.command.timeout_seconds, Some(195));
        }
    }
}
