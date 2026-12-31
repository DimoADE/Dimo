use std::sync::Arc;

use plugins::{
    ConflictDecision, PluginControlPlane, PluginConversationErrorCode, PluginConversationHost,
    PluginPackage, PluginSourceKind,
};

use super::*;
use crate::HostPluginConversationHost;

const SCOPED: &str = "test.scp-scoped";
const UNSCOPED: &str = "test.scp-unscoped";

struct Fixture {
    _root: tempfile::TempDir,
    pool: DbPool,
    plane: Arc<PluginControlPlane>,
    sessions: PluginSessionMcp,
    conversations: HostPluginConversationHost,
}

async fn install(plane: &PluginControlPlane, root: &std::path::Path, id: &str, mcp: Value) {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let mut package = PluginPackage::for_test(id, id, "1.0.0", PluginSourceKind::Snapshot, &dir);
    package.mcp = mcp;
    plane
        .import(package, ConflictDecision::Replace)
        .await
        .unwrap();
    plane.set_enabled(id, true).await.unwrap();
}

impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let pool = PluginHostStore::in_memory_migrated_pool_for_tests()
            .await
            .unwrap();
        let plane = Arc::new(with_session_bindings(
            PluginControlPlane::new(Arc::new(plugins::SqlitePluginRegistry::new(pool.clone()))),
            pool.clone(),
        ));
        install(
            &plane,
            root.path(),
            SCOPED,
            json!({"scp": {"managedRuntime": {
                "entrypoint": "runtime/scp-mcp.mjs",
                "hostScopes": ["conversation.read", "conversation.steer"]
            }}}),
        )
        .await;
        install(
            &plane,
            root.path(),
            UNSCOPED,
            json!({"tools": {"managedRuntime": {
                "entrypoint": "runtime/tools.mjs",
                "hostScopes": ["storage.kv"]
            }}}),
        )
        .await;
        let sessions = PluginSessionMcp::new(
            pool.clone(),
            plane.clone(),
            Arc::new(plugins::PluginWorkerRuntimeProvider::new(
                root.path().into(),
            )),
            plugins::PluginHostCall::new(Arc::new(plugins::DenyCapabilityBroker))
                .bind_loopback()
                .await
                .unwrap(),
        );
        let conversations = HostPluginConversationHost::new(pool.clone(), root.path().into());
        Self {
            _root: root,
            pool,
            plane,
            sessions,
            conversations,
        }
    }

    async fn admit(
        &self,
        conversation_id: Uuid,
    ) -> Option<(InjectedMcpServer, Vec<(String, String)>)> {
        // Stand in for the pinned Node executable, then use the same host.call
        // injection and admission as a managed MCP prompt.
        let spec = json!({
            "type": "stdio",
            "command": "/managed/node",
            "args": ["/plugins/scp/runtime/scp-mcp.mjs"],
            "env": {
                "DIMO_PLUGIN_MCP_TOKEN": "{}",
                CONVERSATION_ID_ENV: "stale-prewarm-id"
            }
        });
        let plugin = self.plane.plugin(SCOPED).await.unwrap()?;
        let materialized = super::super::plugin_projections::inject_plugin_host_call(
            &self.plane,
            &self.sessions.host_call,
            &plugin,
            spec,
        )
        .await
        .unwrap()?;
        self.sessions
            .admit(
                &plugin,
                "scp",
                "plugin-scp",
                &materialized,
                conversation_id,
                &AgentId::parse("claude_code").unwrap(),
            )
            .await
    }

    /// `listInputs` checks the binding before touching the (unattached) core:
    /// a bound Conversation fails with `Unavailable`, an unbound one with
    /// `ScopeDenied`.
    async fn access(&self, plugin_id: &str, conversation_id: Uuid) -> PluginConversationErrorCode {
        self.conversations
            .list_inputs(plugin_id, &conversation_id.to_string())
            .await
            .expect_err("core is not attached")
            .code()
    }

    async fn audit_count(&self, event: &str) -> usize {
        self.plane
            .audit_events(SCOPED)
            .await
            .unwrap()
            .iter()
            .filter(|audit| audit.event == event)
            .count()
    }
}

#[tokio::test]
async fn only_conversation_scoped_plugin_mcp_is_delivered_per_session() {
    let fx = Fixture::new().await;
    let candidates = fx
        .sessions
        .candidates(&AgentId::parse("claude_code").unwrap())
        .await;
    let ids = candidates
        .iter()
        .map(|(plugin, server, _)| (plugin.id().to_owned(), server.clone()))
        .collect::<Vec<_>>();
    assert_eq!(ids, vec![(SCOPED.to_owned(), "scp".to_owned())]);
}

#[tokio::test]
async fn session_delivery_binds_only_that_conversation_to_that_plugin() {
    let fx = Fixture::new().await;
    let injected = Uuid::new_v4();
    let other = Uuid::new_v4();

    assert_eq!(
        fx.access(SCOPED, injected).await,
        PluginConversationErrorCode::ScopeDenied
    );

    let (server, env) = fx.admit(injected).await.expect("delivered");
    assert_eq!(server.name, "plugin-scp");
    let conversation_env = env
        .iter()
        .filter(|(key, _)| key == CONVERSATION_ID_ENV)
        .map(|(_, value)| value.clone())
        .collect::<Vec<_>>();
    assert_eq!(conversation_env, vec![injected.to_string()]);

    assert_eq!(
        fx.access(SCOPED, injected).await,
        PluginConversationErrorCode::Unavailable
    );
    assert_eq!(
        fx.access(SCOPED, other).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(
        fx.access(UNSCOPED, injected).await,
        PluginConversationErrorCode::ScopeDenied
    );

    // A second prompt must keep the entire stdio spec, including credentials.
    assert!(
        env.iter()
            .any(|(key, value)| key == plugins::HOST_CALL_TOKEN_ENV && !value.is_empty())
    );
    assert_eq!(fx.admit(injected).await.unwrap(), (server, env));
    assert_eq!(fx.audit_count("conversation.binding.granted").await, 1);
}

#[tokio::test]
async fn revoking_session_bindings_keeps_conversations_the_plugin_created() {
    let fx = Fixture::new().await;
    let injected = Uuid::new_v4();
    let created = Uuid::new_v4();
    let store = PluginHostStore::from_pool(fx.pool.clone());
    store.bind_conversation(SCOPED, created).await.unwrap();
    fx.admit(injected).await.expect("delivered");

    fx.plane.set_enabled(SCOPED, false).await.unwrap();
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
    assert_eq!(
        fx.access(SCOPED, injected).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(
        fx.access(SCOPED, created).await,
        PluginConversationErrorCode::Unavailable
    );
}

#[tokio::test]
async fn disabled_plugin_is_neither_delivered_nor_bound() {
    let fx = Fixture::new().await;
    fx.plane.set_enabled(SCOPED, false).await.unwrap();
    let conversation = Uuid::new_v4();

    assert!(
        fx.sessions
            .candidates(&AgentId::parse("claude_code").unwrap())
            .await
            .is_empty()
    );
    assert!(fx.admit(conversation).await.is_none());
    assert_eq!(
        fx.access(SCOPED, conversation).await,
        PluginConversationErrorCode::ScopeDenied
    );

    // A refused delivery leaves existing bindings intact.
    let created = Uuid::new_v4();
    PluginHostStore::from_pool(fx.pool.clone())
        .bind_conversation(SCOPED, created)
        .await
        .unwrap();
    assert!(fx.admit(created).await.is_none());
    assert_eq!(
        fx.access(SCOPED, created).await,
        PluginConversationErrorCode::Unavailable
    );
}

#[tokio::test]
async fn saved_agent_selection_limits_session_delivery() {
    let fx = Fixture::new().await;
    let store = PluginHostStore::from_pool(fx.pool.clone());
    store
        .save_plugin_mcp_bindings(&[db::models::plugin_host_store::PluginMcpBindingWrite {
            plugin_id: SCOPED,
            mcp_id: "scp",
            agent_id: "codex",
            desired: true,
            applied: true,
            error_code: None,
            error_message: None,
        }])
        .await
        .unwrap();

    let for_codex = fx
        .sessions
        .candidates(&AgentId::parse("codex").unwrap())
        .await;
    let for_claude = fx
        .sessions
        .candidates(&AgentId::parse("claude_code").unwrap())
        .await;
    assert_eq!(for_codex.len(), 1);
    assert!(for_claude.is_empty());

    // A linked reload can add a server before its rows are saved.
    let mut package = PluginPackage::for_test(
        SCOPED,
        SCOPED,
        "2.0.0",
        PluginSourceKind::Snapshot,
        &fx._root.path().join(SCOPED),
    );
    package.mcp = json!({"renamed": {"managedRuntime": {
        "entrypoint": "runtime/scp-mcp.mjs", "hostScopes": ["conversation"]
    }}});
    fx.plane
        .update_and_activate(
            std::path::Path::new("node"),
            package,
            &[],
            Arc::new(plugins::DenyCapabilityBroker),
        )
        .await
        .unwrap();
    for (agent, expected) in [("codex", 1), ("claude_code", 0)] {
        let agent = AgentId::parse(agent).unwrap();
        assert_eq!(fx.sessions.candidates(&agent).await.len(), expected);
    }
}

#[test]
fn conversation_scope_detection_reads_managed_host_scopes() {
    use super::plugin_mcp_is_conversation_scoped as scoped;
    assert!(scoped(
        &json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["conversation"]}})
    ));
    assert!(scoped(
        &json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["conversation.steer"]}})
    ));
    assert!(!scoped(
        &json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["conversations.x", "storage.kv"]}})
    ));
    assert!(!scoped(
        &json!({"managedRuntime": {"kind": "workerHttp", "handler": "h", "hostScopes": ["conversation.steer"]}})
    ));
    assert!(!scoped(&json!({"command": "node", "args": ["x.mjs"]})));
}

#[tokio::test]
async fn quarantine_revokes_session_access_until_redelivery() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    let first = fx.admit(id).await.unwrap();
    fx.plane
        .quarantine_plugin(SCOPED, "repeated crashes")
        .await
        .unwrap();
    fx.plane.set_enabled(SCOPED, true).await.unwrap();
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
    assert_ne!(first, fx.admit(id).await.unwrap());
    assert_eq!(fx.audit_count("conversation.binding.granted").await, 2);
}

#[tokio::test]
async fn a_withdrawn_plugin_has_no_session_access_when_revocation_fails() {
    for quarantine in [true, false] {
        let fx = Fixture::new().await;
        let store = PluginHostStore::from_pool(fx.pool.clone());
        let (injected, created) = (Uuid::new_v4(), Uuid::new_v4());
        store.bind_conversation(SCOPED, created).await.unwrap();
        fx.admit(injected).await.unwrap();
        store.fail_audit_writes_for_tests(true).await.unwrap();
        let withdrawn = if quarantine {
            fx.plane.quarantine_plugin(SCOPED, "repeated crashes").await
        } else {
            fx.plane.withdraw_live_generation(SCOPED).await
        };
        assert!(withdrawn.is_err());
        assert_eq!(
            fx.access(SCOPED, injected).await,
            PluginConversationErrorCode::ScopeDenied
        );
        assert_eq!(
            store.list_bound_conversation_ids(SCOPED).await.unwrap(),
            [created]
        );
    }
}

#[tokio::test]
async fn a_renamed_server_keeps_the_agent_selection_until_the_new_one_is_saved() {
    let fx = Fixture::new().await;
    let store = PluginHostStore::from_pool(fx.pool.clone());
    store
        .save_plugin_mcp_bindings(&[db::models::plugin_host_store::PluginMcpBindingWrite {
            plugin_id: SCOPED,
            mcp_id: "previous-name",
            agent_id: "codex",
            desired: true,
            applied: true,
            error_code: None,
            error_message: None,
        }])
        .await
        .unwrap();
    store.fail_mcp_binding_writes_for_tests().await.unwrap();
    let catalog = fx.plane.catalog().await.unwrap();
    let plugin = catalog.iter().find(|item| item.id() == SCOPED).unwrap();
    let errors = crate::host::plugin_projections::configure_plugin_mcp(
        &store,
        &fx.plane,
        &fx.sessions.worker_runtime,
        &fx.sessions.host_call,
        plugin,
        crate::host::plugin_projections::McpProjectionSelection::Refresh,
    )
    .await;
    assert!(!errors.is_empty());
    for (agent, expected) in [("codex", 1), ("claude_code", 0)] {
        let agent = AgentId::parse(agent).unwrap();
        assert_eq!(fx.sessions.candidates(&agent).await.len(), expected);
    }
}

#[tokio::test]
async fn withdrawing_a_live_generation_revokes_even_when_enable_intent_remains() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    fx.admit(id).await.unwrap();
    fx.plane.withdraw_live_generation(SCOPED).await.unwrap();
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
    assert!(fx.admit(id).await.is_none());
}

#[tokio::test]
async fn uninstall_revokes_and_audits_session_bindings() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    fx.admit(id).await.unwrap();
    fx.plane.uninstall(SCOPED).await.unwrap();
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
}

#[tokio::test]
async fn stale_delivery_cannot_grant_after_reenable_or_disturb_a_new_grant() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    let plugin = fx.plane.plugin(SCOPED).await.unwrap().unwrap();
    let old = super::super::plugin_projections::inject_plugin_host_call(
        &fx.plane,
        &fx.sessions.host_call,
        &plugin,
        json!({"command":"node"}),
    )
    .await
    .unwrap()
    .unwrap();
    fx.plane.set_enabled(SCOPED, false).await.unwrap();
    fx.plane.set_enabled(SCOPED, true).await.unwrap();
    let agent = AgentId::parse("claude_code").unwrap();
    let stale = || {
        fx.sessions
            .admit(&plugin, "scp", "plugin-scp", &old, id, &agent)
    };
    assert!(stale().await.is_none());
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    fx.admit(id).await.unwrap();
    assert!(stale().await.is_none());
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::Unavailable
    );
    assert_eq!(fx.audit_count("conversation.binding.granted").await, 1);
}

#[tokio::test]
async fn live_update_dropping_conversation_scope_revokes_session_grants() {
    let fx = Fixture::new().await;
    let id = Uuid::new_v4();
    fx.admit(id).await.unwrap();
    let next = tempfile::tempdir().unwrap();
    let package = PluginPackage::for_test(
        SCOPED,
        SCOPED,
        "2.0.0",
        PluginSourceKind::Snapshot,
        next.path(),
    );
    fx.plane
        .update_and_activate(
            std::path::Path::new("node"),
            package,
            &[],
            Arc::new(plugins::DenyCapabilityBroker),
        )
        .await
        .unwrap();
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    assert_eq!(fx.audit_count("conversation.binding.revoked").await, 1);
}

#[tokio::test]
async fn access_is_not_granted_without_its_audit_record() {
    let fx = Fixture::new().await;
    let store = PluginHostStore::from_pool(fx.pool.clone());
    store.fail_audit_writes_for_tests(true).await.unwrap();
    let id = Uuid::new_v4();
    assert!(fx.admit(id).await.is_none());
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    store.fail_audit_writes_for_tests(false).await.unwrap();
    assert!(fx.admit(id).await.is_some());
    assert_eq!(fx.audit_count("conversation.binding.granted").await, 1);
}

fn next_version(root: &std::path::Path, mcp: Value) -> PluginPackage {
    let mut package =
        PluginPackage::for_test(SCOPED, SCOPED, "2.0.0", PluginSourceKind::Snapshot, root);
    package.mcp = mcp;
    package
}

async fn update(
    fx: &Fixture,
    package: PluginPackage,
) -> Result<plugins::InstalledPlugin, plugins::WorkerHostError> {
    fx.plane
        .update_and_activate(
            std::path::Path::new("node"),
            package,
            &[],
            Arc::new(plugins::DenyCapabilityBroker),
        )
        .await
}

#[tokio::test]
async fn a_failed_publication_keeps_session_access_and_a_successful_one_ends_it() {
    let fx = Fixture::new().await;
    let store = PluginHostStore::from_pool(fx.pool.clone());
    let id = Uuid::new_v4();
    fx.admit(id).await.unwrap();

    // Two commands with one id pass inspection but cannot be published.
    let next = tempfile::tempdir().unwrap();
    let mut duplicate = next_version(next.path(), json!({}));
    let command: plugins::AppCommandContribution =
        serde_json::from_value(json!({"id": "same", "title": "Same", "handler": "same"})).unwrap();
    duplicate.app.commands = vec![command.clone(), command];
    assert!(update(&fx, duplicate).await.is_err());
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::Unavailable
    );

    // The new version starts without the old grants, even if removing them fails.
    store.fail_audit_writes_for_tests(true).await.unwrap();
    let _ = update(&fx, next_version(next.path(), json!({}))).await;
    assert_eq!(
        fx.plane.plugin(SCOPED).await.unwrap().unwrap().version,
        "2.0.0"
    );
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::ScopeDenied
    );
    store.fail_audit_writes_for_tests(false).await.unwrap();
    fx.admit(id).await.unwrap();
    assert_eq!(
        fx.access(SCOPED, id).await,
        PluginConversationErrorCode::Unavailable
    );
    assert_eq!(fx.audit_count("conversation.binding.granted").await, 2);
}

#[tokio::test]
async fn the_agent_selection_survives_a_version_without_servers() {
    let fx = Fixture::new().await;
    let store = PluginHostStore::from_pool(fx.pool.clone());
    store
        .save_plugin_mcp_bindings(&[db::models::plugin_host_store::PluginMcpBindingWrite {
            plugin_id: SCOPED,
            mcp_id: "scp",
            agent_id: "codex",
            desired: true,
            applied: true,
            error_code: None,
            error_message: None,
        }])
        .await
        .unwrap();
    let next = tempfile::tempdir().unwrap();
    let scoped = json!({"scp": {"managedRuntime": {
        "entrypoint": "runtime/scp-mcp.mjs", "hostScopes": ["conversation"]
    }}});
    for mcp in [json!({}), scoped] {
        update(&fx, next_version(next.path(), mcp)).await.unwrap();
        // As after an update in the app: a plugin without rows is not refreshed.
        if store.count_plugin_mcp_bindings(SCOPED).await.unwrap() == 0 {
            continue;
        }
        let plugin = fx.plane.plugin(SCOPED).await.unwrap().unwrap();
        crate::host::plugin_projections::configure_plugin_mcp(
            &store,
            &fx.plane,
            &fx.sessions.worker_runtime,
            &fx.sessions.host_call,
            &plugin,
            crate::host::plugin_projections::McpProjectionSelection::Refresh,
        )
        .await;
    }
    for (agent, expected) in [("codex", 1), ("claude_code", 0)] {
        let agent = AgentId::parse(agent).unwrap();
        assert_eq!(fx.sessions.candidates(&agent).await.len(), expected);
    }
}

#[tokio::test]
async fn servers_with_one_projected_name_reach_and_bind_only_one_plugin() {
    let fx = Fixture::new().await;
    let scoped = json!({"chat": {"managedRuntime": {
        "entrypoint": "runtime/chat.mjs", "hostScopes": ["conversation"]
    }}});
    for id in ["acme.tools", "acme.tools-chat"] {
        install(&fx.plane, fx._root.path(), id, scoped.clone()).await;
        assert_eq!(
            plugins::projected_mcp_server_id(id, "chat", &scoped["chat"]),
            "acme-tools-chat"
        );
    }
    let delivered = fx
        .sessions
        .candidates(&AgentId::parse("codex").unwrap())
        .await
        .into_iter()
        .filter(|(plugin, ..)| plugin.id() != SCOPED)
        .count();
    assert_eq!(delivered, 1);

    // A shared server keeps the name, also when its plugin comes later.
    let shared = json!({"chat": {"managedRuntime": {
        "entrypoint": "runtime/chat.mjs", "hostScopes": ["storage.kv"]
    }}});
    install(&fx.plane, fx._root.path(), "acme.tools-chat", shared).await;
    let codex = AgentId::parse("codex").unwrap();
    let left = fx.sessions.candidates(&codex).await;
    assert!(left.iter().all(|(plugin, ..)| plugin.id() == SCOPED));
}

#[tokio::test]
async fn all_agents_includes_agents_that_cannot_be_selected_one_by_one() {
    let fx = Fixture::new().await;
    let store = PluginHostStore::from_pool(fx.pool.clone());
    let registry_agent = AgentId::parse("acme-registry-agent").unwrap();
    let known = agents::skills::skill_capable_agent_ids();
    for (excluded, expected) in [(None, 1), (Some("codex"), 0)] {
        let rows = known
            .iter()
            .map(
                |agent_id| db::models::plugin_host_store::PluginMcpBindingWrite {
                    plugin_id: SCOPED,
                    mcp_id: "scp",
                    agent_id,
                    desired: Some(agent_id.as_str()) != excluded,
                    applied: true,
                    error_code: None,
                    error_message: None,
                },
            )
            .collect::<Vec<_>>();
        store.save_plugin_mcp_bindings(&rows).await.unwrap();
        assert_eq!(
            fx.sessions.candidates(&registry_agent).await.len(),
            expected
        );
    }
}

fn register_shared(name: &str, plugin_id: &str) {
    crate::bot_mcp_relay::global_shared_plugin_mcp_relay()
        .register_stateless_server(
            name,
            crate::bot_mcp_relay::SharedPluginMcpSpec {
                command: "node".into(),
                args: Vec::new(),
                cwd: None,
                env: [(
                    plugins::HOST_CALL_PLUGIN_ID_ENV.to_owned(),
                    plugin_id.to_owned(),
                )]
                .into(),
                stateless: Some(true),
            },
        )
        .unwrap();
}

#[tokio::test]
async fn a_reload_that_renames_and_scopes_a_server_removes_its_shared_copy() {
    let fx = Fixture::new().await;
    let relay = crate::bot_mcp_relay::global_shared_plugin_mcp_relay();
    let id = format!("test.reload-{}", Uuid::new_v4());
    let shared = json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["storage.kv"]}});
    let scoped = json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["conversation"]}});
    install(
        &fx.plane,
        fx._root.path(),
        &id,
        json!({"tools": shared.clone()}),
    )
    .await;
    let name = plugins::projected_mcp_server_id(&id, "tools", &shared);
    register_shared(&name, &id);
    // Cleanup reads the developer's own configs: only watch a random plugin id.
    fx.plane.uninstall(SCOPED).await.unwrap();
    let watch = watch_shared_copies(fx.plane.clone());
    let root = fx._root.path().join(&id);
    let mut package = PluginPackage::for_test(&id, &id, "2.0.0", PluginSourceKind::Snapshot, &root);
    package.mcp = json!({"chat": scoped});
    update(&fx, package).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while relay.is_registered(&name) {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("shared copy removed");
    watch.abort();
}

#[tokio::test]
async fn removing_shared_copies_keeps_entries_of_the_user_and_other_plugins() {
    let fx = Fixture::new().await;
    // Short enough that the projected names are not shortened to a hash.
    let suffix = Uuid::new_v4().simple().to_string()[..6].to_owned();
    let (first, second) = (format!("t{suffix}.a"), format!("t{suffix}.a-chat"));
    let scoped = json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["conversation"]}});
    let shared = json!({"managedRuntime": {"entrypoint": "a.mjs", "hostScopes": ["storage.kv"]}});
    install(
        &fx.plane,
        fx._root.path(),
        &first,
        json!({"chat": shared.clone()}),
    )
    .await;
    // Claims the first plugin's name, and has a scoped server of its own.
    install(
        &fx.plane,
        fx._root.path(),
        &second,
        json!({"chat": scoped.clone()}),
    )
    .await;
    let taken = plugins::projected_mcp_server_id(&second, "chat", &scoped);
    assert_eq!(
        taken,
        plugins::projected_mcp_server_id(&first, "chat", &shared)
    );
    register_shared(&taken, &first);
    let relay = crate::bot_mcp_relay::global_shared_plugin_mcp_relay();
    // The second plugin's own copies, from versions with other server names.
    let old = format!("t{suffix}-old");
    register_shared(&old, &second);

    let codex = tempfile::tempdir().unwrap();
    let config = codex.path().join("config.toml");
    let entry = |name: &str, owner: &str| {
        format!(
            "[mcp_servers.{name}]\ncommand = \"x\"\n[mcp_servers.{name}.env]\nDIMO_PLUGIN_ID = \"{owner}\"\n"
        )
    };
    // Written here and not with `upsert_local_server`, which probes every MCP
    // server in the developer's own configs.
    let relay_entry = |name: &str| {
        let spec = relay.http_mcp_client_config("http://127.0.0.1:4000", name);
        let headers = toml::Value::try_from(&spec["headers"]).unwrap();
        format!(
            "[mcp_servers.{name}]\nurl = {}\nhttp_headers = {headers}\n",
            spec["url"]
        )
    };
    let user = taken.to_uppercase();
    std::fs::write(
        &config,
        [
            relay_entry(&taken),
            relay_entry(&old),
            entry("renamed-since", &second),
            format!("[mcp_servers.{user}]\ncommand = \"mine\"\n"),
            "[mcp_servers.mine-too]\nurl = \"http://127.0.0.1:4000/mcp/plugin/mine-too\"\n".into(),
        ]
        .concat(),
    )
    .unwrap();
    // As in a new Host process, which only has the entry to go by.
    relay.unregister_stateless_server(&old);
    let environment = [("CODEX_HOME".to_owned(), codex.path().display().to_string())];
    let store = PluginHostStore::from_pool(fx.pool.clone());
    let plugin = fx.plane.plugin(&second).await.unwrap().unwrap();
    // Cleanup also reads the developer's other configs: only pass random plugin ids.
    let mut catalog = fx.plane.catalog().await.unwrap();
    catalog.retain(|plugin| [&first, &second].contains(&&plugin.id().to_owned()));
    services::services::mcp::with_saved_agent_environment(environment.into(), async {
        crate::host::plugin_projections::configure_plugin_mcp(
            &store,
            &fx.plane,
            &fx.sessions.worker_runtime,
            &fx.sessions.host_call,
            &plugin,
            crate::host::plugin_projections::McpProjectionSelection::Refresh,
        )
        .await;
        remove_shared_copies(catalog);
    })
    .await;

    let left: toml::Table = std::fs::read_to_string(&config).unwrap().parse().unwrap();
    let mut left = left["mcp_servers"]
        .as_table()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    left.sort();
    let mut expected = vec![user, "mine-too".to_owned(), taken.clone()];
    expected.sort();
    assert_eq!(left, expected);
    assert!(relay.unregister_stateless_server(&taken));
}

#[test]
fn a_session_server_replaces_the_shared_copy_of_the_same_name() {
    let server = |name: &str, conversation: &str| {
        let own = InjectedMcpServer {
            name: name.into(),
            command: "node".into(),
            args: Vec::new(),
        };
        (own, vec![("ID".to_owned(), conversation.to_owned())])
    };
    let mut servers = vec![server("acme-tools", ""), server("other", "")];
    add_session_servers(&mut servers, vec![server("acme-tools", "c1")]);
    assert_eq!(servers, [server("other", ""), server("acme-tools", "c1")]);
}
