use std::sync::Arc;

use conversations::collaboration;
use db::models::collaboration_host_store::CollaborationHostStore;
use plugins::CollaborationHost;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{create_session, setup_pool};
use crate::host::{
    collaboration::HostCollaborationHost,
    events::{COLLABORATION_SPACE_CHANGED_EVENT, HostEventBus},
};

#[tokio::test]
async fn member_session_resolve_is_per_thread_and_idempotent() {
    let pool = setup_pool().await;
    let host = HostCollaborationHost::new(pool.clone(), Arc::new(HostEventBus::new()));
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, "A").await;
    let mut spaces = Vec::new();
    for name in ["g1", "g2"] {
        let space = host
            .call(
                "host",
                "collaboration",
                "space.create",
                json!({ "workspaceId": workspace, "name": name, "operationId": Uuid::new_v4() }),
            )
            .await
            .unwrap();
        spaces.push(space["space_id"].as_str().unwrap().to_string());
    }
    host.call(
        "host",
        "collaboration",
        "space.addMember",
        json!({ "spaceId": spaces[0], "conversationId": a, "nickname": "A", "operationId": Uuid::new_v4() }),
    )
    .await
    .unwrap();
    let b = Uuid::new_v4();
    create_session(&pool, b, workspace, "B").await;
    host.call(
        "host",
        "collaboration",
        "space.addMember",
        json!({ "spaceId": spaces[1], "conversationId": b, "nickname": "B", "operationId": Uuid::new_v4() }),
    )
    .await
    .unwrap();
    let member = db::models::collaboration_identity::member_id_for_conversation(a);
    let resolve = |thread: String| {
        let host = &host;
        let member = member.clone();
        async move {
            host.call(
                "host",
                "collaboration",
                "member.session.resolve",
                json!({ "memberId": member, "threadId": thread }),
            )
            .await
            .unwrap()["conversationId"]
                .as_str()
                .unwrap()
                .to_string()
        }
    };
    assert_eq!(resolve(spaces[0].clone()).await, a.to_string());
    let created = resolve(spaces[1].clone()).await;
    assert_ne!(created, a.to_string());
    assert_eq!(resolve(spaces[1].clone()).await, created);
}

#[tokio::test]
async fn joining_a_group_keeps_the_direct_session_in_the_direct_chat() {
    let pool = setup_pool().await;
    let host = HostCollaborationHost::new(pool.clone(), Arc::new(HostEventBus::new()));
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, "A").await;
    let direct_space = collaboration::unassigned_space_id(workspace);
    host.call(
        "host",
        "collaboration",
        "space.addMember",
        json!({ "spaceId": direct_space, "conversationId": a, "nickname": "A", "operationId": Uuid::new_v4() }),
    )
    .await
    .unwrap();
    let group = host
        .call(
            "host",
            "collaboration",
            "space.create",
            json!({ "workspaceId": workspace, "name": "g", "operationId": Uuid::new_v4() }),
        )
        .await
        .unwrap()["space_id"]
        .as_str()
        .unwrap()
        .to_string();
    let seat = host
        .call(
            "host",
            "collaboration",
            "space.addMember",
            json!({ "spaceId": group, "conversationId": a, "nickname": "A", "operationId": Uuid::new_v4() }),
        )
        .await
        .unwrap();
    let group_conversation = seat["conversation_id"].as_str().unwrap().to_string();
    assert_ne!(
        group_conversation,
        a.to_string(),
        "group seat must not take the direct session"
    );
    let direct_seat = CollaborationHostStore::from_pool(pool.clone())
        .find_space_member_conversation_id(&direct_space, &a.to_string())
        .await
        .unwrap();
    assert_eq!(direct_seat.as_deref(), Some(a.to_string().as_str()));
    let member = db::models::collaboration_identity::member_id_for_conversation(a);
    let direct = host
        .call(
            "host",
            "collaboration",
            "member.session.resolve",
            json!({ "memberId": member, "threadId": direct_space }),
        )
        .await
        .unwrap();
    assert_eq!(
        direct["conversationId"].as_str(),
        Some(a.to_string().as_str())
    );
}

#[tokio::test]
async fn host_collaboration_set_identity_and_space_events_round_trip() {
    let pool = setup_pool().await;
    let events = Arc::new(HostEventBus::new());
    let mut rx = events.subscribe();
    let host = HostCollaborationHost::new(pool.clone(), events);

    let workspace = Uuid::new_v4();
    let other_workspace = Uuid::new_v4();
    let member_a = Uuid::new_v4();
    let member_b = Uuid::new_v4();
    let outsider = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    create_session(&pool, member_a, workspace, "小A").await;
    create_session(&pool, member_b, workspace, "小B").await;
    create_session(&pool, outsider, workspace, "路人").await;
    create_session(&pool, foreign, other_workspace, "外区").await;

    let created = host
        .call(
            "host",
            "collaboration",
            "space.create",
            json!({
                "workspaceId": workspace,
                "name": "主空间",
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap();
    let space_id = created["space_id"].as_str().unwrap().to_string();
    let create_event = rx.try_recv().unwrap();
    assert_eq!(create_event.channel, COLLABORATION_SPACE_CHANGED_EVENT);
    assert_eq!(create_event.payload["workspaceId"], json!(workspace));
    assert_eq!(create_event.payload["spaceId"], json!(space_id));

    let listed = host
        .call(
            "host",
            "collaboration",
            "space.list",
            json!({ "workspaceId": workspace }),
        )
        .await
        .unwrap();
    assert_eq!(listed["spaces"][0]["space_id"], json!(space_id));
    assert_eq!(listed["spaces"][0]["name"], json!("主空间"));

    let added_a = host
        .call(
            "host",
            "collaboration",
            "space.addMember",
            json!({
                "spaceId": space_id,
                "conversationId": member_a,
                "nickname": "小A",
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap();
    let join_event = rx.try_recv().unwrap();
    assert_eq!(join_event.channel, COLLABORATION_SPACE_CHANGED_EVENT);
    assert_eq!(join_event.payload["workspaceId"], json!(workspace));
    assert_eq!(join_event.payload["spaceId"], json!(space_id));
    assert_eq!(join_event.payload["memberId"], added_a["member_id"]);
    assert_eq!(join_event.payload["seq"], json!(5));
    assert_eq!(join_event.payload["kind"], json!("message"));
    assert_eq!(join_event.payload["generation"], json!(1));

    host.call(
        "host",
        "collaboration",
        "space.add_member",
        json!({
            "space_id": space_id,
            "conversation_id": member_b,
            "nickname": "小B",
            "operation_id": Uuid::new_v4(),
        }),
    )
    .await
    .unwrap();
    let _ = rx.try_recv().unwrap();

    let rename_op = Uuid::new_v4();
    let renamed = host
        .call(
            "host",
            "collaboration",
            "space.setIdentity",
            json!({
                "spaceId": space_id,
                "conversationId": member_b,
                "nickname": "评审B",
                "operationId": rename_op,
            }),
        )
        .await
        .unwrap();
    assert_eq!(renamed["nickname"], "评审B");
    let rename_event = rx.try_recv().unwrap();
    assert_eq!(rename_event.channel, COLLABORATION_SPACE_CHANGED_EVENT);
    assert_eq!(rename_event.payload["workspaceId"], json!(workspace));
    assert_eq!(rename_event.payload["spaceId"], json!(space_id));
    assert_eq!(rename_event.payload["memberId"], renamed["member_id"]);

    let replay = host
        .call(
            "host",
            "collaboration",
            "space.set_identity",
            json!({
                "space_id": space_id,
                "conversation_id": member_b,
                "nickname": "评审B",
                "operation_id": rename_op,
            }),
        )
        .await
        .unwrap();
    assert_eq!(replay, renamed);
    let _ = rx.try_recv().unwrap();

    let conflict = host
        .call(
            "host",
            "collaboration",
            "space.setIdentity",
            json!({
                "spaceId": space_id,
                "conversationId": member_b,
                "nickname": "小A",
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), "nickname_taken");

    let outside = host
        .call(
            "host",
            "collaboration",
            "space.setIdentity",
            json!({
                "spaceId": space_id,
                "conversationId": outsider,
                "nickname": "路人甲",
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(outside.code(), "not_found");

    let wrong_ws = host
        .call(
            "host",
            "collaboration",
            "space.setIdentity",
            json!({
                "spaceId": space_id,
                "conversationId": foreign,
                "nickname": "外区甲",
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(wrong_ws.code(), "not_found");

    let post_op = Uuid::new_v4();
    let posted = host
        .call(
            "host",
            "collaboration",
            "space.post",
            json!({
                "spaceId": space_id,
                "content": "@评审B 请检查迁移",
                "to": ["评审B"],
                "operationId": post_op,
            }),
        )
        .await
        .unwrap();
    assert_eq!(posted["seq"], 2);
    assert_eq!(posted["receipts"][0]["nickname"], "评审B");

    let post_event = rx.try_recv().unwrap();
    assert_eq!(post_event.channel, COLLABORATION_SPACE_CHANGED_EVENT);
    assert_eq!(post_event.payload["workspaceId"], json!(workspace));
    assert_eq!(post_event.payload["spaceId"], json!(space_id));
    assert_eq!(post_event.payload["seq"], json!(10));
    assert_eq!(post_event.payload["kind"], json!("turn"));
    assert_eq!(post_event.payload["generation"], json!(1));
    assert!(post_event.payload.get("content").is_none());

    let post_replay = host
        .call(
            "host",
            "collaboration",
            "space.post",
            json!({
                "spaceId": space_id,
                "content": "@评审B 请检查迁移",
                "to": ["评审B"],
                "operationId": post_op,
            }),
        )
        .await
        .unwrap();
    assert_eq!(post_replay["message_id"], posted["message_id"]);
    assert_eq!(post_replay["seq"], posted["seq"]);
}

#[tokio::test]
async fn host_list_messages_carries_id_origin_and_in_reply_to() {
    let pool = setup_pool().await;
    let host = HostCollaborationHost::new(pool.clone(), Arc::new(HostEventBus::new()));
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, "小A").await;
    let space = host
        .call(
            "host",
            "collaboration",
            "space.create",
            json!({ "workspaceId": workspace, "name": "群1", "operationId": Uuid::new_v4() }),
        )
        .await
        .unwrap();
    let space_id = space["space_id"].as_str().unwrap().to_string();
    host.call(
        "host",
        "collaboration",
        "space.addMember",
        json!({ "spaceId": space_id, "conversationId": a, "nickname": "小A", "operationId": Uuid::new_v4() }),
    )
    .await
    .unwrap();
    let first = host
        .call(
            "host",
            "collaboration",
            "space.post",
            json!({ "spaceId": space_id, "content": "@小A 看下", "to": ["小A"], "operationId": Uuid::new_v4() }),
        )
        .await
        .unwrap();
    let first_id = first["message_id"].as_str().unwrap().to_string();
    let second = host
        .call(
            "host",
            "collaboration",
            "space.post",
            json!({
                "spaceId": space_id,
                "content": "@小A 补充",
                "to": ["小A"],
                "inReplyTo": first_id,
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap();
    let listed = host
        .call(
            "host",
            "collaboration",
            "space.listMessages",
            json!({ "spaceId": space_id }),
        )
        .await
        .unwrap();
    let messages: Vec<&Value> = listed["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["origin"] != json!("system"))
        .collect();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["id"], json!(first_id));
    assert_eq!(messages[0]["origin"], json!("user"));
    assert!(messages[0].get("in_reply_to").is_none());
    assert_eq!(messages[1]["id"], second["message_id"]);
    assert_eq!(messages[1]["in_reply_to"], json!(first_id));
}

#[tokio::test]
async fn host_space_react_toggles_user_emoji_and_lists_it_on_the_envelope() {
    let pool = setup_pool().await;
    let host = HostCollaborationHost::new(pool.clone(), Arc::new(HostEventBus::new()));
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    create_session(&pool, a, workspace, "小A").await;
    let space = host
        .call(
            "host",
            "collaboration",
            "space.create",
            json!({ "workspaceId": workspace, "name": "群1", "operationId": Uuid::new_v4() }),
        )
        .await
        .unwrap();
    let space_id = space["space_id"].as_str().unwrap().to_string();
    host.call(
        "host",
        "collaboration",
        "space.addMember",
        json!({ "spaceId": space_id, "conversationId": a, "nickname": "小A", "operationId": Uuid::new_v4() }),
    )
    .await
    .unwrap();
    let posted = host
        .call(
            "host",
            "collaboration",
            "space.post",
            json!({ "spaceId": space_id, "content": "你好", "to": ["小A"], "operationId": Uuid::new_v4() }),
        )
        .await
        .unwrap();
    let message_id = posted["message_id"].as_str().unwrap().to_string();
    let reacted = host
        .call(
            "host",
            "collaboration",
            "space.react",
            json!({ "spaceId": space_id, "messageId": message_id, "emoji": "👍" }),
        )
        .await
        .unwrap();
    assert_eq!(reacted["reactions"][0]["emoji"], json!("👍"));
    assert_eq!(reacted["reactions"][0]["actor"], json!("user"));
    let listed = host
        .call(
            "host",
            "collaboration",
            "space.listMessages",
            json!({ "spaceId": space_id }),
        )
        .await
        .unwrap();
    let listed_posted = listed["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == json!(message_id))
        .expect("posted message should be listed");
    assert_eq!(
        listed_posted["envelope"]["reactions"][0]["emoji"],
        json!("👍")
    );
    let cleared = host
        .call(
            "host",
            "collaboration",
            "space.react",
            json!({ "spaceId": space_id, "messageId": message_id, "emoji": "👍" }),
        )
        .await
        .unwrap();
    assert_eq!(cleared["reactions"], json!([]));
}

#[tokio::test]
async fn host_collaboration_create_member_and_move_between_spaces_and_unassigned() {
    let pool = setup_pool().await;
    let events = Arc::new(HostEventBus::new());
    let host = HostCollaborationHost::new(pool.clone(), events);

    let workspace = Uuid::new_v4();
    let seed_session = Uuid::new_v4();
    create_session(&pool, seed_session, workspace, "种子会话").await;

    let unassigned_id = format!("unassigned:{workspace}");
    let created_member = host
        .call(
            "host",
            "collaboration",
            "space.createMember",
            json!({
                "workspaceId": workspace,
                "nickname": "Alex",
                "agentId": "codex",
                "personaPrompt": "负责前端评审",
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(created_member["nickname"], "Alex");
    let member_conv_id =
        Uuid::parse_str(created_member["conversation_id"].as_str().unwrap()).unwrap();

    let unassigned_members = host
        .call(
            "host",
            "collaboration",
            "space.listMembers",
            json!({ "spaceId": unassigned_id }),
        )
        .await
        .unwrap();
    assert_eq!(unassigned_members["members"].as_array().unwrap().len(), 1);
    assert_eq!(unassigned_members["members"][0]["nickname"], "Alex");

    let space_a = host
        .call(
            "host",
            "collaboration",
            "space.create",
            json!({
                "workspaceId": workspace,
                "name": "前端组",
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap()["space_id"]
        .as_str()
        .unwrap()
        .to_string();

    let moved_to_space = host
        .call(
            "host",
            "collaboration",
            "space.moveMember",
            json!({
                "fromSpaceId": unassigned_id,
                "toSpaceId": space_a,
                "conversationId": member_conv_id,
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(moved_to_space["nickname"], "Alex");

    let unassigned_after = host
        .call(
            "host",
            "collaboration",
            "space.listMembers",
            json!({ "spaceId": unassigned_id }),
        )
        .await
        .unwrap();
    assert!(unassigned_after["members"].as_array().unwrap().is_empty());

    let space_a_members = host
        .call(
            "host",
            "collaboration",
            "space.listMembers",
            json!({ "spaceId": space_a }),
        )
        .await
        .unwrap();
    assert_eq!(space_a_members["members"].as_array().unwrap().len(), 1);

    let moved_back = host
        .call(
            "host",
            "collaboration",
            "space.moveMember",
            json!({
                "fromSpaceId": space_a,
                "toSpaceId": unassigned_id,
                "conversationId": member_conv_id,
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(moved_back["nickname"], "Alex");
}

#[tokio::test]
async fn host_collaboration_batch_delete_moves_unselected_members_to_unassigned_and_archives_selected()
 {
    let pool = setup_pool().await;
    let events = Arc::new(HostEventBus::new());
    let host = HostCollaborationHost::new(pool.clone(), events);

    let workspace = Uuid::new_v4();
    let conv_keep = Uuid::new_v4();
    let conv_archive = Uuid::new_v4();
    create_session(&pool, conv_keep, workspace, "保留成员会话").await;
    create_session(&pool, conv_archive, workspace, "归档成员会话").await;

    let space_a = host
        .call(
            "host",
            "collaboration",
            "space.create",
            json!({
                "workspaceId": workspace,
                "name": "待删空间",
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap()["space_id"]
        .as_str()
        .unwrap()
        .to_string();

    host.call(
        "host",
        "collaboration",
        "space.addMember",
        json!({
            "spaceId": space_a,
            "conversationId": conv_keep,
            "nickname": "KeepBot",
            "operationId": Uuid::new_v4(),
        }),
    )
    .await
    .unwrap();
    host.call(
        "host",
        "collaboration",
        "space.addMember",
        json!({
            "spaceId": space_a,
            "conversationId": conv_archive,
            "nickname": "ArchiveBot",
            "operationId": Uuid::new_v4(),
        }),
    )
    .await
    .unwrap();

    let delete_res = host
        .call(
            "host",
            "collaboration",
            "space.batchDelete",
            json!({
                "workspaceId": workspace,
                "spaceIds": [space_a],
                "memberTargets": [{
                    "spaceId": space_a,
                    "conversationId": conv_archive,
                }],
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(delete_res["deleted_space_ids"].as_array().unwrap().len(), 1);
    assert_eq!(
        delete_res["archived_conversation_ids"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        delete_res["unassigned_conversation_ids"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let spaces_after = host
        .call(
            "host",
            "collaboration",
            "space.list",
            json!({ "workspaceId": workspace }),
        )
        .await
        .unwrap();
    assert!(spaces_after["spaces"].as_array().unwrap().is_empty());

    let unassigned_id = format!("unassigned:{workspace}");
    let unassigned_members = host
        .call(
            "host",
            "collaboration",
            "space.listMembers",
            json!({ "spaceId": unassigned_id }),
        )
        .await
        .unwrap();
    let members_arr = unassigned_members["members"].as_array().unwrap();
    assert_eq!(members_arr.len(), 1);
    assert_eq!(members_arr[0]["nickname"], "KeepBot");

    let archived_status = CollaborationHostStore::from_pool(pool.clone())
        .find_session_status(conv_archive)
        .await
        .unwrap();
    assert_eq!(archived_status, "archived");
}

#[tokio::test]
async fn compat_create_member_without_agent_or_config_uses_defaults() {
    let pool = setup_pool().await;
    let host = HostCollaborationHost::new(pool.clone(), Arc::new(HostEventBus::new()));
    let workspace = Uuid::new_v4();
    create_session(&pool, Uuid::new_v4(), workspace, "seed").await;
    // no agentId / modeId / configValues / personaPrompt / operationId
    let member = host
        .call(
            "host",
            "collaboration",
            "space.createMember",
            json!({ "workspaceId": workspace, "nickname": "Bare" }),
        )
        .await
        .unwrap();
    assert_eq!(member["nickname"], "Bare");
    assert!(member["member_id"].as_str().is_some());
    assert!(member["space_id"].as_str().is_some());
    let conv = Uuid::parse_str(member["conversation_id"].as_str().unwrap()).unwrap();
    let agent = CollaborationHostStore::from_pool(pool.clone())
        .find_session_agent_id(conv)
        .await
        .unwrap();
    assert!(
        agent.is_some_and(|a| !a.is_empty()),
        "default agent applied"
    );

    // explicit agent with no config still works (old frontend agent source)
    let explicit = host
        .call(
            "host",
            "collaboration",
            "space.createMember",
            json!({
                "workspaceId": workspace,
                "nickname": "Explicit",
                "agentId": "codex",
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap();
    assert_eq!(explicit["nickname"], "Explicit");
}

#[tokio::test]
async fn cancel_turn_allows_the_owner_and_rejects_other_members() {
    let pool = setup_pool().await;
    let host = HostCollaborationHost::new(pool.clone(), Arc::new(HostEventBus::new()));
    let workspace = Uuid::new_v4();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    create_session(&pool, a, workspace, "小A").await;
    create_session(&pool, b, workspace, "小B").await;
    let space = host
        .call(
            "host",
            "collaboration",
            "space.create",
            json!({ "workspaceId": workspace, "name": "评审", "operationId": Uuid::new_v4() }),
        )
        .await
        .unwrap()["space_id"]
        .as_str()
        .unwrap()
        .to_string();
    let seat_a = host
        .call(
            "host",
            "collaboration",
            "space.addMember",
            json!({ "spaceId": space, "conversationId": a, "nickname": "小A", "operationId": Uuid::new_v4() }),
        )
        .await
        .unwrap();
    let seat_b = host
        .call(
            "host",
            "collaboration",
            "space.addMember",
            json!({ "spaceId": space, "conversationId": b, "nickname": "小B", "operationId": Uuid::new_v4() }),
        )
        .await
        .unwrap();
    let conv_a = seat_a
        .get("conversation_id")
        .or_else(|| seat_a.get("conversationId"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| a.to_string());
    let conv_b = seat_b
        .get("conversation_id")
        .or_else(|| seat_b.get("conversationId"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| b.to_string());
    let posted = host
        .call(
            "host",
            "collaboration",
            "space.post",
            json!({
                "spaceId": space,
                "content": "@小A 请处理",
                "to": ["小A"],
                "operationId": Uuid::new_v4(),
            }),
        )
        .await
        .unwrap();
    let message_id = posted["message_id"].as_str().unwrap().to_string();
    CollaborationHostStore::from_pool(pool.clone())
        .set_space_delivery_receipt_state_for_tests(&message_id, "processing")
        .await
        .unwrap();
    let denied = host
        .call(
            "host",
            "collaboration",
            "space.cancelTurn",
            json!({
                "spaceId": space,
                "messageId": message_id,
                "callerId": conv_b,
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(denied.code(), "out_of_scope");
    let cancelled = host
        .call(
            "host",
            "collaboration",
            "space.cancel_turn",
            json!({
                "spaceId": space,
                "messageId": message_id,
                "callerId": conv_a,
            }),
        )
        .await
        .unwrap();
    assert_eq!(cancelled["cancelled"].as_array().unwrap().len(), 1);
    let receipts = host
        .call(
            "host",
            "collaboration",
            "space.receipts",
            json!({ "messageId": message_id }),
        )
        .await
        .unwrap();
    let state = receipts["receipts"][0]["state"].as_str().unwrap();
    assert_eq!(state, "cancelled");
    assert_eq!(
        receipts["receipts"][0]["outcome"].as_str(),
        Some("cancelled")
    );
}
