use std::sync::Arc;

use agents::AgentElicitationResponse;
use conversations::collaboration::{self, DeliveryContext};
use db::DbPool;
use delegation::{DelegationScope, InMemoryCompanionFeatures};
use plugins::CollaborationHost;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{create_session, setup_pool};
use crate::host::{
    collaboration::{
        HostCollaborationHost, cards_and_collections::elicitation_response_from_card_answer,
    },
    events::HostEventBus,
};

#[tokio::test]
async fn host_member_memory_view_edit_delete_round_trip() {
    use conversations::member_memory::{self as memory, FactScope, FirstSentencesSummarizer};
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
    let member = db::models::collaboration_identity::member_id_for_conversation(a);
    memory::record_activity(
        &pool,
        a,
        Some(Uuid::new_v4()),
        "修好了分页。",
        &FirstSentencesSummarizer,
    )
    .await
    .unwrap();
    let global = memory::create_fact(
        &pool,
        &member,
        "统一用 pnpm",
        &FactScope::Global,
        None,
        "agent",
    )
    .await
    .unwrap();
    memory::create_fact(
        &pool,
        &member,
        "用户生日五月一日",
        &FactScope::Private,
        None,
        "agent",
    )
    .await
    .unwrap();

    let listed = host
        .call(
            "host",
            "collaboration",
            "member.memory.list",
            json!({ "memberId": member }),
        )
        .await
        .unwrap();
    assert_eq!(
        listed["facts"].as_array().unwrap().len(),
        2,
        "user view includes private"
    );
    let only_private = host
        .call(
            "host",
            "collaboration",
            "member.memory.list",
            json!({ "memberId": member, "scope": "private" }),
        )
        .await
        .unwrap();
    assert_eq!(only_private["facts"].as_array().unwrap().len(), 1);
    let activity = host
        .call(
            "host",
            "collaboration",
            "member.activity.list",
            json!({ "memberId": member }),
        )
        .await
        .unwrap();
    assert_eq!(activity["activity"][0]["summary"], json!("修好了分页。"));

    let updated = host
        .call(
            "host",
            "collaboration",
            "member.memory.update",
            json!({ "memberId": member, "factId": global.id, "content": "统一用 pnpm 9", "scope": format!("thread:{space_id}") }),
        )
        .await
        .unwrap();
    assert_eq!(updated["fact"]["content"], json!("统一用 pnpm 9"));
    assert_eq!(
        updated["fact"]["scope"],
        json!(format!("thread:{space_id}"))
    );
    assert!(
        host.call(
            "host",
            "collaboration",
            "member.memory.update",
            json!({ "memberId": member, "factId": global.id, "scope": "bogus" })
        )
        .await
        .is_err()
    );
    let deleted = host
        .call(
            "host",
            "collaboration",
            "member.memory.delete",
            json!({ "memberId": member, "factId": global.id }),
        )
        .await
        .unwrap();
    assert_eq!(deleted["deleted"], json!(true));
    let again = host
        .call(
            "host",
            "collaboration",
            "member.memory.delete",
            json!({ "memberId": member, "factId": global.id }),
        )
        .await
        .unwrap();
    assert_eq!(again["deleted"], json!(false));
    let left = host
        .call(
            "host",
            "collaboration",
            "member.memory.list",
            json!({ "memberId": member }),
        )
        .await
        .unwrap();
    assert_eq!(left["facts"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn host_cards_ask_and_approval_round_trip() {
    use conversations::collaboration_cards::{self as cards, CardKind, PostCard};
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
    let delivery = DeliveryContext::default();
    let op = Uuid::new_v4();
    let ask = cards::post_card(
        &pool,
        PostCard {
            caller_id: a,
            space_id: space_id.clone(),
            kind: CardKind::Ask,
            payload: json!({ "question": "用哪个分支？", "options": ["main", "dev"] }),
            operation_id: op,
        },
        &delivery,
    )
    .await
    .unwrap();
    let again = cards::post_card(
        &pool,
        PostCard {
            caller_id: a,
            space_id: space_id.clone(),
            kind: CardKind::Ask,
            payload: json!({ "question": "用哪个分支？" }),
            operation_id: op,
        },
        &delivery,
    )
    .await
    .unwrap();
    assert_eq!(ask.id, again.id, "idempotent per operation id");
    let approval = cards::post_card(
        &pool,
        PostCard {
            caller_id: a,
            space_id: space_id.clone(),
            kind: CardKind::Approval,
            payload: json!({ "action": "run", "command": "rm -rf dist", "reason": "clean" }),
            operation_id: Uuid::new_v4(),
        },
        &delivery,
    )
    .await
    .unwrap();
    let pending = host
        .call(
            "host",
            "collaboration",
            "card.list",
            json!({ "threadId": space_id, "pendingOnly": true }),
        )
        .await
        .unwrap();
    assert_eq!(pending["cards"].as_array().unwrap().len(), 2);
    assert!(
        host.call(
            "host",
            "collaboration",
            "card.resolve",
            json!({ "cardId": ask.id })
        )
        .await
        .is_err(),
        "ask needs an answer"
    );
    let resolved = host
        .call(
            "host",
            "collaboration",
            "card.resolve",
            json!({ "cardId": ask.id, "answer": "dev" }),
        )
        .await
        .unwrap();
    assert_eq!(resolved["card"]["status"], json!("resolved"));
    assert!(
        resolved["card"]["reply_message_id"].is_string()
            || resolved["card"]["replyMessageId"].is_string()
    );
    assert!(
        host.call(
            "host",
            "collaboration",
            "card.resolve",
            json!({ "cardId": ask.id, "answer": "x" })
        )
        .await
        .is_err(),
        "double resolve rejected"
    );
    assert!(
        host.call(
            "host",
            "collaboration",
            "card.resolve",
            json!({ "cardId": approval.id, "decision": "maybe" })
        )
        .await
        .is_err()
    );
    host.call(
        "host",
        "collaboration",
        "card.resolve",
        json!({ "cardId": approval.id, "decision": "deny" }),
    )
    .await
    .unwrap();
    let pending = host
        .call(
            "host",
            "collaboration",
            "card.list",
            json!({ "threadId": space_id, "pendingOnly": true }),
        )
        .await
        .unwrap();
    assert!(pending["cards"].as_array().unwrap().is_empty());
}

// ---- Compat shims for the pre-redesign frontend --------------------------

#[tokio::test]
async fn compat_template_ops_return_empty_list_and_noop_success() {
    let pool = setup_pool().await;
    let host = HostCollaborationHost::new(pool, Arc::new(HostEventBus::new()));
    for op in ["template.list", "team.template.list", "member.templates"] {
        let listed = host
            .call("host", "collaboration", op, json!({}))
            .await
            .unwrap();
        assert_eq!(listed["templates"], json!([]), "{op}");
        assert_eq!(listed["items"], json!([]), "{op}");
    }
    for op in ["template.create", "template.delete", "team.template.apply"] {
        let done = host
            .call("host", "collaboration", op, json!({ "id": "x" }))
            .await
            .unwrap();
        assert_eq!(done["ok"], json!(true), "{op}");
    }
}

async fn card_fixture() -> (DbPool, HostCollaborationHost, String, Uuid) {
    let pool = setup_pool().await;
    let host = HostCollaborationHost::new(pool.clone(), Arc::new(HostEventBus::new()));
    let workspace = Uuid::new_v4();
    let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
    create_session(&pool, a, workspace, "A").await;
    create_session(&pool, b, workspace, "B").await;
    let space = collaboration::create_collaboration_space(&pool, a, "room", Uuid::new_v4())
        .await
        .unwrap();
    collaboration::add_space_member(&pool, a, &space.space_id, a, "Asker", Uuid::new_v4())
        .await
        .unwrap();
    collaboration::add_space_member(&pool, a, &space.space_id, b, "MemberB", Uuid::new_v4())
        .await
        .unwrap();
    (pool, host, space.space_id, a)
}

async fn post_ask(pool: &DbPool, space: &str, caller: Uuid, payload: Value) -> String {
    conversations::collaboration_cards::post_card(
        pool,
        conversations::collaboration_cards::PostCard {
            caller_id: caller,
            space_id: space.to_string(),
            kind: conversations::collaboration_cards::CardKind::Ask,
            payload,
            operation_id: Uuid::new_v4(),
        },
        &DeliveryContext::default(),
    )
    .await
    .unwrap()
    .id
}

#[tokio::test]
async fn compat_card_resolve_without_actor_defaults_to_user() {
    let (pool, host, space, a) = card_fixture().await;
    let card_id = post_ask(&pool, &space, a, json!({ "question": "branch?" })).await;
    let resolved = host
        .call(
            "host",
            "collaboration",
            "card.resolve",
            json!({ "cardId": card_id, "answer": "dev" }),
        )
        .await
        .unwrap();
    assert_eq!(resolved["card"]["status"], "resolved");

    let explicit = post_ask(&pool, &space, a, json!({ "question": "again?" })).await;
    let ok = host
        .call(
            "host",
            "collaboration",
            "card.resolve",
            json!({ "cardId": explicit, "actor": "user", "answer": "yes" }),
        )
        .await
        .unwrap();
    assert_eq!(ok["card"]["status"], "resolved");

    let other = post_ask(&pool, &space, a, json!({ "question": "third?" })).await;
    let err = host
        .call(
            "host",
            "collaboration",
            "card.resolve",
            json!({ "cardId": other, "actor": "member", "answer": "no" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "permission_denied");
}

#[tokio::test]
async fn host_card_resolve_completes_blocking_ask_user_question() {
    let (pool, host, _space, a) = card_fixture().await;
    let memory = Arc::new(InMemoryCompanionFeatures::new());
    host.install_companion_memory(memory.clone());
    let questions = json!([{
        "question": "用哪个方案？",
        "header": "方案",
        "multiSelect": false,
        "options": [
            { "label": "A", "description": "one" },
            { "label": "B", "description": "two" }
        ]
    }]);
    let wait = memory
        .begin_question(
            DelegationScope {
                parent_connection_id: Uuid::new_v4().to_string(),
                parent_conversation_id: a,
            },
            questions.clone(),
        )
        .await
        .unwrap();
    let question_id = wait.question().id.clone();
    conversations::collaboration_cards::post_blocking_user_question(
        &pool,
        a,
        &questions,
        &question_id,
        &DeliveryContext::default(),
    )
    .await
    .unwrap();
    host.call(
        "host",
        "collaboration",
        "card.resolve",
        json!({
            "cardId": question_id,
            "answers": [{ "questionId": "question-1", "labels": ["A"] }],
            "answer": "A",
        }),
    )
    .await
    .unwrap();
    let answered = wait.wait().await.unwrap();
    assert_eq!(answered[0]["labels"][0], json!("A"));
}

#[test]
fn card_answers_become_elicitation_content() {
    let answers = json!([{ "questionId": "q1", "labels": ["A"] }]);
    assert_eq!(
        elicitation_response_from_card_answer(false, &answers),
        AgentElicitationResponse::Accept {
            content: json!({
                "answers": answers,
                "q1": "A",
            }),
        }
    );
    assert_eq!(
        elicitation_response_from_card_answer(true, &answers),
        AgentElicitationResponse::Decline
    );
}

#[tokio::test]
async fn compat_ask_person_without_to_is_addressed_to_user() {
    let (pool, host, space, a) = card_fixture().await;
    // no `to` at all, and the empty `to` the MCP bridge sends when omitted
    for payload in [
        json!({ "question": "which branch?" }),
        json!({ "question": "which env?", "to": "" }),
    ] {
        let card_id = post_ask(&pool, &space, a, payload).await;
        let listed = host
            .call(
                "host",
                "collaboration",
                "card.list",
                json!({ "spaceId": space }),
            )
            .await
            .unwrap();
        let card = listed["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == json!(card_id))
            .cloned()
            .unwrap();
        assert!(card["payload"].get("target_member_id").is_none());
        // and the user can answer it without an actor param
        host.call(
            "host",
            "collaboration",
            "card.resolve",
            json!({ "cardId": card_id, "answer": "main" }),
        )
        .await
        .unwrap();
    }
}
