use std::sync::Arc;

use db::{DbPool, models::collaboration_host_store::CollaborationHostStore};
use plugins::CollaborationHost;
use serde_json::{Value, json};
use uuid::Uuid;

use super::HostCollaborationHost;
use crate::host::events::HostEventBus;

mod cards_and_memory;
mod sidebar_and_dm;
mod spaces_and_members;

async fn setup_pool() -> DbPool {
    CollaborationHostStore::in_memory_migrated_pool_for_tests()
        .await
        .unwrap()
}

async fn create_session(pool: &DbPool, id: Uuid, workspace: Uuid, title: &str) {
    CollaborationHostStore::from_pool(pool.clone())
        .seed_workspace_and_session_for_tests(id, workspace, title)
        .await
        .unwrap();
}

async fn sidebar_host() -> (DbPool, HostCollaborationHost, Uuid) {
    let pool = setup_pool().await;
    let host = HostCollaborationHost::new(pool.clone(), Arc::new(HostEventBus::new()));
    let workspace = Uuid::new_v4();
    create_session(&pool, Uuid::new_v4(), workspace, "seed").await;
    (pool, host, workspace)
}

async fn call(host: &HostCollaborationHost, op: &str, input: Value) -> Value {
    host.call("host", "collaboration", op, input).await.unwrap()
}

async fn new_space(host: &HostCollaborationHost, workspace: Uuid, name: &str) -> String {
    call(
        host,
        "space.create",
        json!({ "workspaceId": workspace, "name": name, "operationId": Uuid::new_v4() }),
    )
    .await["space_id"]
        .as_str()
        .unwrap()
        .to_string()
}
