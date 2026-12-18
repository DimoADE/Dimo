use std::str::FromStr;

use agents::AgentId;
use db::models::session::{CreateSession, Session};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use super::*;

async fn setup_pool() -> SqlitePool {
    let options = SqliteConnectOptions::from_str("sqlite::memory:")
        .unwrap()
        .foreign_keys(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .unwrap();
    sqlx::migrate!("../db/migrations").run(&pool).await.unwrap();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .unwrap();
    pool
}

async fn create_session(pool: &SqlitePool, id: Uuid, workspace: Uuid, name: &str) {
    let input = CreateSession {
        executor: None,
        agent_id: Some(AgentId::parse("codex").unwrap()),
        provider_instance_id: None,
        task_id: None,
        name: Some(name.to_string()),
        initial_prompt: None,
        status: None,
    };
    Session::create(pool, &input, id, workspace).await.unwrap();
}

/// Space with members A (asker) and B; C is a live session outside the space.
async fn fixture() -> (SqlitePool, String, Uuid, Uuid, Uuid) {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    create_session(&pool, a, workspace, "小A").await;
    create_session(&pool, b, workspace, "小B").await;
    create_session(&pool, c, workspace, "小C").await;
    let space = collaboration::create_collaboration_space(&pool, a, "群", Uuid::new_v4())
        .await
        .unwrap();
    collaboration::add_space_member(&pool, a, &space.space_id, a, "小A", Uuid::new_v4())
        .await
        .unwrap();
    collaboration::add_space_member(&pool, a, &space.space_id, b, "小B", Uuid::new_v4())
        .await
        .unwrap();
    (pool, space.space_id, a, b, c)
}

fn ask(caller: Uuid, space: &str, op: Uuid) -> PostCard {
    PostCard {
        caller_id: caller,
        space_id: space.to_string(),
        kind: CardKind::Ask,
        payload: json!({ "question": "用哪个 <分支>？", "options": ["main", "dev"] }),
        operation_id: op,
    }
}

fn approval(caller: Uuid, space: &str) -> PostCard {
    PostCard {
        caller_id: caller,
        space_id: space.to_string(),
        kind: CardKind::Approval,
        payload: json!({ "action": "run", "command": "rm -rf dist", "reason": "clean" }),
        operation_id: Uuid::new_v4(),
    }
}

#[tokio::test]
async fn post_ask_card_creates_pending_card_and_message() {
    let (pool, space, a, _, _) = fixture().await;
    let d = DeliveryContext::default();
    let op = Uuid::new_v4();
    let card = post_card(&pool, ask(a, &space, op), &d).await.unwrap();
    assert_eq!(card.id, op.to_string());
    assert_eq!(card.kind, CardKind::Ask);
    assert_eq!(card.status, "pending");
    assert_eq!(card.from_conversation_id, a.to_string());
    assert!(card.message_id.is_some());
    assert!(card.resolution.is_none() && card.resolved_at.is_none());
    // idempotent per operation id
    let again = post_card(&pool, ask(a, &space, op), &d).await.unwrap();
    assert_eq!(again.id, card.id);
    assert_eq!(
        list_cards(&pool, Some(&space), false).await.unwrap().len(),
        1
    );
    // same op id reused for a different kind conflicts
    let mut conflict = approval(a, &space);
    conflict.operation_id = op;
    assert_eq!(
        post_card(&pool, conflict, &d).await.unwrap_err().code,
        "operation_conflict"
    );
}

#[tokio::test]
async fn post_validates_required_field_and_membership() {
    let (pool, space, a, _, c) = fixture().await;
    let d = DeliveryContext::default();
    let mut empty = ask(a, &space, Uuid::new_v4());
    empty.payload = json!({ "question": "   " });
    assert!(post_card(&pool, empty, &d).await.is_err());
    let mut no_action = approval(a, &space);
    no_action.payload = json!({ "command": "ls" });
    assert!(post_card(&pool, no_action, &d).await.is_err());
    assert!(list_cards(&pool, None, false).await.unwrap().is_empty());
    // C is not a member of the space and cannot post into it
    assert!(
        post_card(&pool, ask(c, &space, Uuid::new_v4()), &d)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn card_from_dm_cannot_use_shared_group_space_id() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workspaces (id, task_id, branch) VALUES (?, ?, 'main')")
        .bind(workspace)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();
    let created_a = collaboration::host_create_space_member(
        &pool,
        collaboration::HostCreateSpaceMember {
            workspace_id: workspace,
            space_id: None,
            nickname: "Faker".to_string(),
            role_id: None,
            agent_id: Some("codex".to_string()),
            team_id: None,
            persona_prompt: None,
            mode_id: None,
            config_values: None,
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .unwrap();
    let a_conv = Uuid::parse_str(created_a.conversation_id.as_deref().unwrap()).unwrap();
    let group =
        collaboration::create_collaboration_space(&pool, a_conv, "海鸥计划", Uuid::new_v4())
            .await
            .unwrap();
    let mut card = ask(a_conv, &group.space_id, Uuid::new_v4());
    card.payload = json!({ "question": "用哪个分支？" });
    let error = post_card(&pool, card, &DeliveryContext::default())
        .await
        .expect_err("DM session must not post a card with a group space_id");
    assert_eq!(error.code, "invalid_origin_space");
}

#[test]
fn render_card_escapes_markup_for_both_kinds() {
    let ask = render_card(
        "x",
        CardKind::Ask,
        &json!({ "question": "<b>hi</b>", "options": ["a<", "b"] }),
    );
    assert!(ask.contains("&lt;b&gt;hi&lt;/b&gt;"));
    assert!(ask.contains("<options>a&lt;|b</options>"));
    let appr = render_card(
        "y",
        CardKind::Approval,
        &json!({ "action": "go", "command": "x>y" }),
    );
    assert!(appr.starts_with("<card kind=\"approval\" id=\"y\">"));
    assert!(appr.contains("x&gt;y"));
}

#[test]
fn render_card_includes_ask_user_question_payload() {
    let rendered = render_card(
        "qid",
        CardKind::Ask,
        &json!({
            "question": "用哪个方案？",
            "options": ["Patch (Recommended)", "Rewrite"],
            "question_id": "qid",
            "questions": [{
                "question": "用哪个方案？",
                "header": "方案",
                "multiSelect": false,
                "options": [
                    { "label": "Patch (Recommended)", "description": "小改。" },
                    { "label": "Rewrite", "description": "重写。" }
                ]
            }]
        }),
    );
    assert!(rendered.contains("<questions>"));
    assert!(rendered.contains("Patch (Recommended)"));
    assert!(rendered.contains(r#""header""#));
    assert!(rendered.contains("</questions>"));
}

#[tokio::test]
async fn blocking_user_question_posts_to_member_thread_and_skips_reply_delivery() {
    let (pool, space, a, _, _) = fixture().await;
    let d = DeliveryContext::default();
    let question_id = Uuid::new_v4().to_string();
    let questions = json!([{
        "question": "用哪个方案？",
        "header": "方案",
        "multiSelect": false,
        "options": [
            { "label": "A", "description": "one" },
            { "label": "B", "description": "two" }
        ]
    }]);
    let card = post_blocking_user_question(&pool, a, &questions, &question_id, &d)
        .await
        .unwrap();
    assert_eq!(card.id, question_id);
    assert_eq!(card.space_id, space);
    assert_eq!(card.payload["question_id"], json!(question_id));
    assert_eq!(card.payload["options"], json!(["A", "B"]));
    assert!(render_card(&card.id, card.kind, &card.payload).contains("<questions>"));

    let resolved = resolve_card(&pool, &card.id, CardActor::User, None, Some("A"), &d)
        .await
        .unwrap();
    assert_eq!(resolved.status, "resolved");
    assert!(resolved.reply_message_id.is_none());
}

#[test]
fn elicitation_schema_keeps_dimo_questions_for_the_im_card() {
    let schema = json!({
        "type": "object",
        "x-dimo-questions": [{
            "id": "q1",
            "header": "方案",
            "question": "用哪个方案？",
            "options": [
                { "label": "Patch", "description": "小改" },
                { "label": "Rewrite", "description": "重写" }
            ]
        }]
    });
    let questions = questions_from_elicitation_schema(Some(&schema), "fallback");
    assert_eq!(questions[0]["question"], json!("用哪个方案？"));
    assert_eq!(questions[0]["options"][0]["label"], json!("Patch"));
    let synthesized = questions_from_elicitation_schema(None, "Pick one");
    assert_eq!(synthesized[0]["question"], json!("Pick one"));
}

#[test]
fn elicitation_schema_extracts_claude_code_properties_and_custom_companions() {
    let schema = json!({
        "type": "object",
        "properties": {
            "auth": {
                "type": "string",
                "title": "服务器登录",
                "description": "如何连接服务器？",
                "oneOf": [
                    {
                        "const": "ssh_key",
                        "title": "我生成专用密钥，你贴一条命令装上（推荐）",
                        "description": "全程免密自动化部署。"
                    },
                    {
                        "const": "password",
                        "title": "直接把 root 密码给我",
                        "description": "密码会进入会话上下文。"
                    }
                ]
            },
            "auth_custom": {
                "type": "string",
                "title": "Other"
            },
            "checks": {
                "type": "array",
                "title": "验证项",
                "items": {
                    "anyOf": [
                        { "const": "lint", "title": "Lint", "description": "" },
                        { "const": "test", "title": "Tests", "description": "" }
                    ]
                }
            },
            "checks_custom": {
                "type": "string",
                "title": "Other"
            }
        },
        "required": ["auth", "checks"]
    });
    let questions = questions_from_elicitation_schema(Some(&schema), "需要你回答 2 个问题");
    let items = questions.as_array().expect("questions array");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], json!("auth"));
    assert_eq!(items[0]["fieldName"], json!("auth"));
    assert_eq!(items[0]["customFieldName"], json!("auth_custom"));
    assert_eq!(items[0]["header"], json!("服务器登录"));
    assert_eq!(items[0]["question"], json!("如何连接服务器？"));
    assert_eq!(items[0]["multiSelect"], json!(false));
    assert_eq!(items[0]["options"].as_array().unwrap().len(), 2);
    assert_eq!(items[0]["options"][0]["value"], json!("ssh_key"));
    assert_eq!(
        items[0]["options"][0]["label"],
        json!("我生成专用密钥，你贴一条命令装上（推荐）")
    );

    assert_eq!(items[1]["id"], json!("checks"));
    assert_eq!(items[1]["customFieldName"], json!("checks_custom"));
    assert_eq!(items[1]["header"], json!("验证项"));
    assert_eq!(items[1]["question"], json!("验证项"));
    assert_eq!(items[1]["multiSelect"], json!(true));
    assert_eq!(items[1]["options"].as_array().unwrap().len(), 2);
}

#[test]
fn elicitation_schema_extracts_antigravity_other_companions() {
    let schema = json!({
        "type": "object",
        "properties": {
            "q1": {
                "type": "string",
                "title": "Color?",
                "description": "Color?",
                "oneOf": [
                    { "const": "1", "title": "Red" },
                    { "const": "2", "title": "Blue" }
                ]
            },
            "q1_other": {
                "type": "string",
                "title": "Other"
            }
        },
        "required": ["q1"]
    });
    let questions = questions_from_elicitation_schema(Some(&schema), "The agent has a question.");
    let items = questions.as_array().expect("questions array");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], json!("q1"));
    assert_eq!(items[0]["customFieldName"], json!("q1_other"));
    assert_eq!(items[0]["question"], json!("Color?"));
}

#[tokio::test]
async fn native_elicitation_posts_an_im_card_only_for_seated_members() {
    let (pool, space, a, _, _) = fixture().await;
    let d = DeliveryContext::default();
    let question_id = Uuid::new_v4().to_string();
    let schema = json!({
        "type": "object",
        "x-dimo-questions": [{
            "question": "用哪个方案？",
            "header": "方案",
            "options": [
                { "label": "A", "description": "one" },
                { "label": "B", "description": "two" }
            ]
        }]
    });
    let card = post_elicitation_question_if_seated(
        &pool,
        a,
        &question_id,
        "用哪个方案？",
        Some(&schema),
        &d,
    )
    .await
    .unwrap()
    .expect("seated member gets an IM card");
    assert_eq!(card.id, question_id);
    assert_eq!(card.space_id, space);
    assert_eq!(card.payload["options"], json!(["A", "B"]));

    resolve_elicitation_question_card(&pool, &question_id, "A", &d)
        .await
        .unwrap();
    resolve_elicitation_question_card(&pool, &question_id, "A", &d)
        .await
        .expect("already-resolved IM card is ignored");

    let outsider = Uuid::new_v4();
    assert!(
        post_elicitation_question_if_seated(
            &pool,
            outsider,
            &Uuid::new_v4().to_string(),
            "hello",
            None,
            &d,
        )
        .await
        .unwrap()
        .is_none()
    );
}

#[tokio::test]
async fn list_filters_by_space_and_pending() {
    let (pool, space, a, b, _) = fixture().await;
    let d = DeliveryContext::default();
    let first = post_card(&pool, ask(a, &space, Uuid::new_v4()), &d)
        .await
        .unwrap();
    let second = post_card(&pool, approval(b, &space), &d).await.unwrap();
    let all = list_cards(&pool, Some(&space), false).await.unwrap();
    assert_eq!(
        all.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
        vec![second.id.clone(), first.id.clone()]
    );
    assert!(
        list_cards(&pool, Some("nope"), false)
            .await
            .unwrap()
            .is_empty()
    );
    resolve_card(&pool, &first.id, CardActor::User, None, Some("dev"), &d)
        .await
        .unwrap();
    let pending = list_cards(&pool, Some(&space), true).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, second.id);
    assert_eq!(list_cards(&pool, None, false).await.unwrap().len(), 2);
}

#[tokio::test]
async fn resolve_ask_replies_to_asker_and_second_resolve_is_rejected() {
    let (pool, space, a, _, _) = fixture().await;
    let d = DeliveryContext::default();
    let card = post_card(&pool, ask(a, &space, Uuid::new_v4()), &d)
        .await
        .unwrap();
    assert!(
        resolve_card(&pool, &card.id, CardActor::User, None, None, &d)
            .await
            .is_err(),
        "answer required"
    );
    assert!(
        resolve_card(&pool, &card.id, CardActor::User, None, Some("  "), &d)
            .await
            .is_err()
    );
    let resolved = resolve_card(&pool, &card.id, CardActor::User, None, Some(" dev "), &d)
        .await
        .unwrap();
    assert_eq!(resolved.status, "resolved");
    assert_eq!(resolved.resolution, Some(json!({ "answer": "dev" })));
    assert!(resolved.resolved_at.is_some());
    let reply = resolved.reply_message_id.clone().expect("reply posted");
    let messages = collaboration::list_space_messages(
        &pool,
        &space,
        None,
        None,
        collaboration::MessageAudience::User,
    )
    .await
    .unwrap();
    let reply_msg = messages
        .iter()
        .find(|m| m.envelope.to_string().contains(&reply))
        .expect("reply message in stream");
    let text = reply_msg.envelope.to_string();
    assert!(text.contains("@小A"), "reply addressed to asker: {text}");
    assert!(!text.contains("@小B"));
    // resolving twice is rejected and leaves the first resolution intact
    let err = resolve_card(&pool, &card.id, CardActor::User, None, Some("main"), &d)
        .await
        .unwrap_err();
    assert!(err.message.contains("already resolved"));
    let stored = load_card(&pool, &card.id).await.unwrap().unwrap();
    assert_eq!(stored.resolution, Some(json!({ "answer": "dev" })));
    assert_eq!(stored.reply_message_id, Some(reply));
}

#[tokio::test]
async fn resolve_approval_validates_decision_and_rejects_twice() {
    let (pool, space, a, _, _) = fixture().await;
    let d = DeliveryContext::default();
    let card = post_card(&pool, approval(a, &space), &d).await.unwrap();
    assert_eq!(card.kind, CardKind::Approval);
    assert!(
        resolve_card(&pool, &card.id, CardActor::User, Some("maybe"), None, &d)
            .await
            .is_err()
    );
    assert!(
        resolve_card(&pool, &card.id, CardActor::User, None, None, &d)
            .await
            .is_err()
    );
    let resolved = resolve_card(
        &pool,
        &card.id,
        CardActor::User,
        Some("allow_once"),
        Some("ok"),
        &d,
    )
    .await
    .unwrap();
    assert_eq!(
        resolved.resolution,
        Some(json!({ "decision": "allow_once", "note": "ok" }))
    );
    assert!(resolved.reply_message_id.is_some());
    assert!(
        resolve_card(&pool, &card.id, CardActor::User, Some("deny"), None, &d)
            .await
            .is_err()
    );
    assert_eq!(
        load_card(&pool, &card.id)
            .await
            .unwrap()
            .unwrap()
            .resolution
            .unwrap()["decision"],
        json!("allow_once")
    );
}

#[tokio::test]
async fn resolve_unknown_card_is_not_found() {
    let (pool, _, _, _, _) = fixture().await;
    let err = resolve_card(
        &pool,
        "missing",
        CardActor::User,
        None,
        Some("x"),
        &DeliveryContext::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "not_found");
}

#[tokio::test]
async fn user_can_resolve_ask_to_user() {
    let (pool, space, a, _, _) = fixture().await;
    let d = DeliveryContext::default();
    let to_user = post_card(&pool, ask(a, &space, Uuid::new_v4()), &d)
        .await
        .unwrap();
    let resolved = resolve_card(&pool, &to_user.id, CardActor::User, None, Some("ok"), &d)
        .await
        .unwrap();
    assert_eq!(resolved.status, "resolved");
}

#[tokio::test]
async fn member_cannot_resolve_ask_addressed_to_user() {
    let (pool, space, a, b, _) = fixture().await;
    let d = DeliveryContext::default();
    let to_user = post_card(&pool, ask(a, &space, Uuid::new_v4()), &d)
        .await
        .unwrap();
    let err = resolve_card(
        &pool,
        &to_user.id,
        CardActor::Member(b),
        None,
        Some("x"),
        &d,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "permission_denied");
    assert!(err.message.contains("only the user"), "{}", err.message);
    assert_eq!(
        load_card(&pool, &to_user.id).await.unwrap().unwrap().status,
        "pending"
    );
}

#[tokio::test]
async fn member_cannot_resolve_approval() {
    let (pool, space, a, b, _) = fixture().await;
    let d = DeliveryContext::default();
    let card = post_card(&pool, approval(a, &space), &d).await.unwrap();
    for member in [a, b] {
        let err = resolve_card(
            &pool,
            &card.id,
            CardActor::Member(member),
            Some("allow_once"),
            None,
            &d,
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "permission_denied");
        assert!(err.message.contains("only the user"), "{}", err.message);
    }
    assert_eq!(
        load_card(&pool, &card.id).await.unwrap().unwrap().status,
        "pending"
    );
    assert!(
        resolve_card(&pool, &card.id, CardActor::User, Some("deny"), None, &d)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn approval_card_in_direct_space_keeps_delivery_open_and_resolves_dm_nickname() {
    let pool = setup_pool().await;
    let workspace = Uuid::new_v4();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO workspaces (id, task_id, branch) VALUES (?, ?, 'main')")
        .bind(workspace)
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .unwrap();
    let created = collaboration::host_create_space_member(
        &pool,
        collaboration::HostCreateSpaceMember {
            workspace_id: workspace,
            space_id: None,
            nickname: "Faker".to_string(),
            role_id: None,
            agent_id: Some("codex".to_string()),
            team_id: None,
            persona_prompt: None,
            mode_id: None,
            config_values: None,
            operation_id: Uuid::new_v4(),
        },
    )
    .await
    .unwrap();
    let bot_conv = Uuid::parse_str(created.conversation_id.as_deref().unwrap()).unwrap();
    let direct_space = collaboration::thread_id_for_conversation(&pool, bot_conv)
        .await
        .unwrap()
        .expect("bot has direct thread");
    let d = DeliveryContext::default();

    // Simulate user message delivered to the bot in its direct space.
    let (user_post, _, _) = collaboration::post_direct_message_with(
        &pool,
        collaboration::PostDirectMessage {
            thread_id: direct_space.clone(),
            content: "请删除旧Bot".to_string(),
            summary: None,
            in_reply_to: None,
            operation_id: Uuid::new_v4(),
        },
        &d,
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE collaboration_space_deliveries SET receipt_state = 'processing', status = 'dispatched' WHERE space_message_id = ?",
    )
    .bind(&user_post.message_id)
    .execute(&pool)
    .await
    .unwrap();

    // Bot posts an approval card mid-turn: the processing delivery MUST remain open!
    let card = post_card(&pool, approval(bot_conv, &direct_space), &d)
        .await
        .unwrap();
    let receipt_state: String = sqlx::query_scalar(
        "SELECT receipt_state FROM collaboration_space_deliveries WHERE space_message_id = ?",
    )
    .bind(&user_post.message_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        receipt_state, "processing",
        "posting an approval card mid-turn must not close the active delivery"
    );

    // Resolving the card in a direct:<member_id> space must find the DM nickname ("Faker")
    // and post the reply message.
    let resolved = resolve_card(
        &pool,
        &card.id,
        CardActor::User,
        Some("allow_once"),
        None,
        &d,
    )
    .await
    .unwrap();
    assert_eq!(resolved.status, "resolved");
    assert!(
        resolved.reply_message_id.is_some(),
        "direct space approval resolution must deliver reply message to DM bot"
    );
}
