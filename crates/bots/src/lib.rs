//! Core Dimo Bot v2 domain crate (`ADR-0093`..`ADR-0096`, `docs/specs/dimo-bot-v2.md`).
//!
//! Organizes Bot Home management (`home`), persistent `BotItem` + observable
//! multi-worker orchestration (`items`), guarded four-tier memory & live turn-context
//! diffing (`memory`), per-Bot connector bindings & loopback MCP relay authorization
//! (`connectors`), global multi-Bot `GroupSpace` governance (`group`), and legacy
//! migration (`migration`).

pub mod cleanup_outbox;
pub mod connectors;
pub mod error;
pub mod group;
pub mod home;
pub mod items;
pub mod memory;
pub mod migration;

pub use cleanup_outbox::{
    CleanupOutboxEntry, CleanupResourceKind, CleanupRetryReport, retry_pending_cleanups,
};
pub use connectors::BotConnectorService;
pub use error::{BotError, BotResult};
pub use group::GroupSpaceV2Service;
pub use home::BotHomeService;
pub use items::{BotItemService, BotWorkerOrchestrator};
pub use memory::BotMemoryService;
pub use migration::BotV2Migrator;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_traits_are_object_safe() {
        fn assert_send_sync<T: ?Sized + Send + Sync>() {}

        assert_send_sync::<dyn BotHomeService>();
        assert_send_sync::<dyn BotItemService>();
        assert_send_sync::<dyn BotWorkerOrchestrator>();
        assert_send_sync::<dyn BotMemoryService>();
        assert_send_sync::<dyn BotConnectorService>();
        assert_send_sync::<dyn GroupSpaceV2Service>();
        assert_send_sync::<dyn BotV2Migrator>();
    }
}
