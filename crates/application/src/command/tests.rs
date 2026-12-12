use super::{HostCommandKind, RegisteredCommand};
use crate::ArgShape;

#[test]
fn host_command_names_are_unique_and_parseable() {
    let names = RegisteredCommand::host_command_names();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), names.len());
    for name in &names {
        let command = name.parse::<RegisteredCommand>().expect(name);
        assert_eq!(command.as_str(), *name);
        assert!(!command.required_scope().is_empty());
    }
    assert!(
        names.contains(&"conversation_attach"),
        "conversation_attach must be a Host command"
    );
    assert!(
        names.contains(&"trash_item"),
        "trash_item must be a Host command"
    );
}

#[test]
fn conversation_attach_is_core_with_request_shape() {
    let command: RegisteredCommand = "conversation_attach".parse().expect("command");
    let descriptor = command.descriptor();
    assert_eq!(descriptor.kind, HostCommandKind::Core);
    assert_eq!(descriptor.scope, "conversation.attach");
    assert_eq!(descriptor.arg_shape, ArgShape::Request);
}

#[tokio::test]
async fn command_registry_shares_the_core_arc() {
    use std::sync::Arc;

    use crate::{ApplicationCore, CommandRegistry, SqliteConversationRepository};

    let pool = db::DbPool::connect_lazy("sqlite::memory:").expect("pool");
    let core = Arc::new(ApplicationCore::new(SqliteConversationRepository::new(
        pool,
    )));
    let registry = CommandRegistry::from_core(core.clone());
    assert!(Arc::ptr_eq(registry.core(), &core));
    let cloned = registry.clone();
    assert!(Arc::ptr_eq(cloned.core(), &core));
}

#[tokio::test]
async fn dynamic_plugin_commands_route_through_domain_port_and_aliases_parse() {
    use std::sync::Arc;

    use async_trait::async_trait;
    use remote_protocol::OperationId;
    use serde_json::{Value, json};

    use crate::{
        ApplicationCore, ApplicationDomainPort, ApplicationError, CommandRegistry,
        DomainCommand, Principal, SqliteConversationRepository,
    };

    struct FakeDomainPort;

    #[async_trait]
    impl ApplicationDomainPort for FakeDomainPort {
        async fn execute(
            &self,
            _principal: &Principal,
            command: DomainCommand,
            args: Value,
        ) -> Result<Value, ApplicationError> {
            match command {
                DomainCommand::PluginCommandInvoke => Ok(json!({
                    "routed": "static_plugin_command_invoke",
                    "args": args,
                })),
                DomainCommand::CancelEnhancePrompt => Ok(json!({
                    "routed": "cancel_prompt_enhancement",
                    "args": args,
                })),
                other => Err(ApplicationError::capability_unavailable(other.as_str())),
            }
        }

        async fn execute_dynamic(
            &self,
            _principal: &Principal,
            command_name: &str,
            args: Value,
        ) -> Result<Value, ApplicationError> {
            if command_name == "dimo.custom.echo" {
                Ok(json!({
                    "routed": "dynamic_plugin_command",
                    "command": command_name,
                    "args": args,
                }))
            } else {
                Err(ApplicationError::not_found(format!(
                    "unsupported command: {command_name}"
                )))
            }
        }
    }

    assert_eq!(
        "plugin.command.invoke"
            .parse::<RegisteredCommand>()
            .expect("alias")
            .as_str(),
        "plugin_command_invoke"
    );
    assert_eq!(
        "cancel_prompt_enhancement"
            .parse::<RegisteredCommand>()
            .expect("alias")
            .as_str(),
        "cancel_enhance_prompt"
    );

    let pool = db::DbPool::connect_lazy("sqlite::memory:").expect("pool");
    let core = ApplicationCore::with_domains(
        SqliteConversationRepository::new(pool),
        Arc::new(FakeDomainPort),
    );
    let registry = CommandRegistry::new(core);
    let principal = Principal::local_desktop();

    let alias_res = registry
        .execute_name(
            &principal,
            "plugin.command.invoke",
            OperationId::new(),
            json!({ "pluginId": "dimo.custom", "command": "echo", "input": { "x": 1 } }),
        )
        .await
        .expect("plugin.command.invoke should route");
    assert_eq!(
        alias_res.data["routed"],
        json!("static_plugin_command_invoke")
    );

    let dynamic_res = registry
        .execute_name(
            &principal,
            "dimo.custom.echo",
            OperationId::new(),
            json!({ "hello": "world" }),
        )
        .await
        .expect("dynamic plugin command should route via execute_dynamic");
    assert_eq!(dynamic_res.data["routed"], json!("dynamic_plugin_command"));
    assert_eq!(dynamic_res.data["command"], json!("dimo.custom.echo"));
    assert_eq!(dynamic_res.data["args"]["hello"], json!("world"));
}
