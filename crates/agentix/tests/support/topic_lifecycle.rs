use super::*;
use agentix_codex::ClientRegistry;
use agentix_core::{AgentKind, AgentRegistry, SessionId, SessionRef};
use serde_json::{Value, json};
use std::path::Path;

#[test]
fn feishu_topic_receives_codex_exit_and_resume_before_its_first_prompt() {
    with_feishu_sdk_stack(feishu_topic_session_lifecycle_scenario());
}

async fn feishu_topic_session_lifecycle_scenario() {
    let session = "thr_topic_lifecycle";
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new(session, "Review the lifecycle", "/work"))
        .await;
    let registry = ClientRegistry::default();
    let client = Arc::new(
        CodexClient::connect_with_registry(
            codex.endpoint(),
            Path::new("must-not-launch"),
            Path::new("/work"),
            false,
            registry.clone(),
        )
        .await
        .unwrap(),
    );
    let register = || {
        let connection = registry.connect(None);
        registry.client_message(connection, &json!({"id": 1, "method": "thread/resume"}));
        registry.server_message(
            connection,
            &json!({"id": 1, "result": {"thread": {"id": session}}}),
        );
        connection
    };
    let connection = register();
    let api = MockFeishuApi::start().await;
    let shutdown = CancellationToken::new();
    let agents = Arc::new(AgentRegistry::new(vec![(AgentKind::Codex, client)]).unwrap());
    let stack = run_stack(agents, adapter(&api), shutdown.clone()).await;
    let root = open_feishu_topic(&api, &now()).await;
    let offset = api.requests().await.len();

    registry.disconnect(connection);
    wait_until(|| async {
        api.requests().await.iter().skip(offset).any(|request| {
            request.method == "POST"
                && card(request)["header"]["title"]["content"] == "Codex session exited"
        })
    })
    .await;
    register();
    wait_until(|| async {
        api.requests().await.iter().skip(offset).any(|request| {
            request.method == "POST"
                && card(request)["header"]["title"]["content"] == "Codex session resumed"
        })
    })
    .await;

    shutdown.cancel();
    join_stack(stack).await;

    let requests = api.requests().await;
    let replies: Vec<_> = requests
        .iter()
        .skip(offset)
        .filter(|request| {
            request.method == "POST" && request.target.starts_with("/open-apis/im/v1/messages")
        })
        .collect();
    assert_eq!(replies.len(), 2, "lifecycle message requests: {replies:?}");
    for (reply, title) in replies
        .into_iter()
        .zip(["Codex session exited", "Codex session resumed"])
    {
        assert_eq!(
            reply.target,
            format!("/open-apis/im/v1/messages/{root}/reply")
        );
        assert_eq!(payload(reply)["reply_in_thread"], true);
        assert_eq!(card(reply)["header"]["title"]["content"], title);
    }
    assert!(
        !codex
            .request_methods()
            .await
            .iter()
            .any(|method| method == "thread/resume" || method == "turn/start")
    );
}

#[test]
fn feishu_server_presence_reaches_only_the_verified_direct_chat() {
    with_feishu_sdk_stack(feishu_server_presence_scenario());
}

async fn feishu_server_presence_scenario() {
    let codex = MockCodexAppServer::start();
    let api = MockFeishuApi::start().await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let timestamp = now();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("agentix.sqlite3");
    let state = SqliteState::open(&path).await.unwrap();
    let channel = adapter(&api);
    let engine = Arc::new(Engine::new(
        client.clone(),
        state.clone(),
        vec![channel.clone()],
    ));
    assert_eq!(engine.restore_bindings().await.unwrap(), 0);
    let shutdown = CancellationToken::new();
    let stack = spawn_channel_stack(client.clone(), channel, shutdown.clone(), engine);

    let mut private = feishu_message("private-help", &timestamp, "/help");
    private["event"]["message"]["chat_id"] = "oc_private".into();
    api.push_event(private).await;
    api.push_event(group_help(&timestamp)).await;
    for chat in ["oc_private", "oc_mock_chat"] {
        wait_until(|| async {
            api.requests().await.iter().any(|request| {
                request.sent_message_id.is_some() && payload(request)["receive_id"] == chat
            })
        })
        .await;
    }
    shutdown.cancel();
    join_stack(stack).await;

    let topics = [
        ("oc_private", "thr_dm", "om_dm"),
        ("oc_mock_chat", "thr_first", "om_first"),
        ("oc_mock_chat", "thr_second", "om_second"),
    ];
    for (chat, session, root) in topics {
        let parent = ConversationRef::new(ChannelKind::Feishu, chat);
        codex
            .add_thread(MockThread::new(session, "", "/work"))
            .await;
        let id = SessionId::new(session);
        state.save_session_topic(&parent, &id, root).await.unwrap();
        state
            .attach(&parent.with_topic_root(root), &id)
            .await
            .unwrap();
    }
    drop(state);
    let channel = adapter(&api);
    let restarted = Arc::new(Engine::new(
        client,
        SqliteState::open(&path).await.unwrap(),
        vec![channel],
    ));
    let after = api.requests().await.len();
    assert_eq!(restarted.restore_bindings().await.unwrap(), topics.len());
    let notified = agentix::shutdown_engine(restarted, ROUND_TRIP_TIMEOUT)
        .await
        .unwrap();

    let presence: Vec<_> = api
        .requests()
        .await
        .into_iter()
        .skip(after)
        .filter(|request| card(request)["header"]["title"]["content"] == "Agentix serve")
        .collect();
    assert_eq!(
        presence
            .iter()
            .map(|request| payload(request)["receive_id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>(),
        [Some("oc_private".into()), Some("oc_private".into())],
        "only the parent private chat should receive service notices: {presence:?}",
    );
    assert_eq!(
        card(&presence[0])["header"]["subtitle"]["content"],
        "Online"
    );
    assert_eq!(
        card(&presence[1])["header"]["subtitle"]["content"],
        "Offline"
    );
    assert_eq!(notified, 1);
}

#[test]
fn feishu_limits_session_discovery_to_the_parent_chat_and_hides_flat_chat_commands() {
    with_feishu_sdk_stack(feishu_command_scope_scenario());
}

async fn feishu_command_scope_scenario() {
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new("thr_commands", "Command scope", "/work"))
        .await;
    let api = MockFeishuApi::start().await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let timestamp = now();
    let shutdown = CancellationToken::new();
    let stack = run_stack(client, adapter(&api), shutdown.clone()).await;
    let root = open_feishu_topic(&api, &timestamp).await;

    for (index, (command, in_topic)) in [
        ("/sessions", true),
        ("/sessions codex", true),
        ("/current", true),
        ("/last", true),
        ("/current", false),
        ("/last", false),
    ]
    .into_iter()
    .enumerate()
    {
        let offset = api.requests().await.len();
        let id = format!("command-scope-{index}");
        let event = if in_topic {
            topic_message(&id, &timestamp, command, &root)
        } else {
            feishu_message(&id, &timestamp, command)
        };
        api.push_event(event).await;
        let response = wait_for_value(|| async {
            api.requests()
                .await
                .into_iter()
                .skip(offset)
                .find(|request| {
                    request.method == "POST"
                        && request.target.starts_with("/open-apis/im/v1/messages")
                })
        })
        .await;
        assert_eq!(
            card(&response)["header"]["title"]["content"],
            "Invalid command",
            "{command} in_topic={in_topic}"
        );
        if in_topic {
            assert_eq!(
                response.target,
                format!("/open-apis/im/v1/messages/{root}/reply")
            );
            assert_eq!(payload(&response)["reply_in_thread"], true);
        } else {
            assert_eq!(payload(&response)["receive_id"], "oc_mock_chat");
        }
    }

    shutdown.cancel();
    join_stack(stack).await;
}

#[test]
fn feishu_replaces_the_topic_root_title_after_codex_metadata_arrives() {
    with_feishu_sdk_stack(feishu_delayed_title_scenario());
}

async fn feishu_delayed_title_scenario() {
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new("thr_late", "", "/work"))
        .await;
    let api = MockFeishuApi::start().await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let timestamp = now();
    let shutdown = CancellationToken::new();
    let stack = run_stack(client, adapter(&api), shutdown.clone()).await;
    api.push_event(feishu_group_sessions("initial-picker", &timestamp))
        .await;
    let root = select_feishu_topic(&api, &timestamp).await;
    let requests = api.requests().await;
    let initial_root = requests
        .iter()
        .find(|request| request.sent_message_id.as_deref() == Some(&root))
        .unwrap();
    assert_eq!(card(initial_root)["header"]["title"]["content"], "thr_late");

    codex
        .add_thread(MockThread::new("thr_late", "Late session title", "/work"))
        .await;
    let mut status = topic_message("title-metadata", &timestamp, "/status", &root);
    status["event"]["message"]["chat_type"] = "group".into();
    api.push_event(status).await;
    let root_target = format!("/open-apis/im/v1/messages/{root}");
    let is_root_title_update = |request: &feishu_support::CapturedRequest| {
        request.method == "PATCH" && request.target == root_target
    };
    wait_until(|| async { api.requests().await.iter().any(is_root_title_update) }).await;

    let picker_offset = api.requests().await.len();
    api.push_event(feishu_group_sessions("reopen-picker", &timestamp))
        .await;
    feishu_picker_button(&api, picker_offset, "POST", "Open topic").await;
    shutdown.cancel();
    join_stack(stack).await;
    let title_updates: Vec<_> = api
        .requests()
        .await
        .into_iter()
        .filter(is_root_title_update)
        .collect();
    assert_eq!(title_updates.len(), 1);
    assert_eq!(
        card(&title_updates[0])["header"]["title"]["content"],
        "Late session title"
    );
    assert_eq!(card(&title_updates[0])["body"], card(initial_root)["body"]);
}

#[test]
fn feishu_repairs_a_saved_topic_root_on_startup_without_an_attachment() {
    with_feishu_sdk_stack(feishu_saved_topic_title_scenario());
}

async fn feishu_saved_topic_title_scenario() {
    let native_id = SessionId::new("01a22c4a-0000-7000-8000-000000000001");
    let session = SessionRef::new(AgentKind::Codex, native_id.clone()).encode();
    let name = "Group session messages into topics";
    let body = "Session resumed";
    let parent = ConversationRef::new(ChannelKind::Feishu, "oc_p2p");
    let root = "om_saved_root";
    let api = MockFeishuApi::start().await;
    set_remote_root(&api, &parent, root, native_id.short(), body).await;
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new(native_id.as_str(), name, "/work"))
        .await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let registry = AgentRegistry::new(vec![(AgentKind::Codex, client)]).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("agentix.sqlite3");
    let state = SqliteState::open(&path).await.unwrap();
    state
        .reconcile_channel_identity(ChannelKind::Feishu, "mock-app")
        .await
        .unwrap();
    state
        .save_session_topic(&parent, &session, root)
        .await
        .unwrap();
    drop(state);

    let state = SqliteState::open(&path).await.unwrap();
    let engine = Engine::new(Arc::new(registry), state.clone(), vec![adapter(&api)]);
    assert_eq!(engine.restore_bindings().await.unwrap(), 0);
    wait_until(|| async {
        state
            .session_topics_for_session(&session)
            .await
            .unwrap()
            .first()
            .is_some_and(|topic| topic.rendered_title.is_some())
    })
    .await;

    let topics = state.session_topics_for_session(&session).await.unwrap();
    assert_eq!(topics.len(), 1);
    assert_eq!(topics[0].root, root);
    assert_eq!(topics[0].rendered_title.as_deref(), Some(name));
    assert_eq!(topics[0].rendered_body.as_deref(), Some(body));
    assert!(state.list_bindings().await.unwrap().is_empty());

    let root_target = format!("/open-apis/im/v1/messages/{root}");
    let raw_card_target = format!("{root_target}?card_msg_content_type=user_card_content");
    let requests = api.requests().await;
    let message_requests: Vec<_> = requests
        .iter()
        .filter(|request| request.target.starts_with("/open-apis/im/v1/messages"))
        .collect();
    assert_eq!(message_requests.len(), 2);
    assert_eq!(message_requests[0].method, "GET");
    assert_eq!(message_requests[0].target, raw_card_target);
    assert_eq!(message_requests[1].method, "PATCH");
    assert_eq!(message_requests[1].target, root_target);
    let updated = card(message_requests[1]);
    assert_eq!(updated["header"]["title"]["content"], name);
    assert_eq!(updated["config"]["update_multi"], true);
    let elements = updated["body"]["elements"].as_array().unwrap();
    assert_eq!(elements.len(), 1);
    assert_eq!(elements[0]["tag"], "markdown");
    assert_eq!(elements[0]["content"], body);
}

#[test]
fn feishu_sessions_repairs_the_remote_title_when_the_cached_title_already_matches() {
    with_feishu_sdk_stack(feishu_sessions_title_reconciliation_scenario());
}

async fn feishu_sessions_title_reconciliation_scenario() {
    let session = SessionId::new("01a22c4a-0000-7000-8000-000000000001");
    let name = "Group session messages into topics";
    let previous_title = format!("Codex · {} · {name}", session.short());
    let body = "Session resumed";
    let parent = ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat");
    let root = "om_drifted_root";
    let root_target = format!("/open-apis/im/v1/messages/{root}");
    let raw_card_target = format!("{root_target}?card_msg_content_type=user_card_content");
    let api = MockFeishuApi::start().await;
    set_remote_root(&api, &parent, root, &previous_title, body).await;

    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new(session.as_str(), name, "/work"))
        .await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let state = SqliteState::in_memory().await.unwrap();
    state
        .save_session_topic(&parent, &session, root)
        .await
        .unwrap();
    let topics = state.session_topics_for_session(&session).await.unwrap();
    assert!(
        state
            .mark_topic_rendered(&topics[0], &session, name, "Cached body")
            .await
            .unwrap()
    );
    let channel = adapter(&api);
    let engine = Arc::new(Engine::new(
        client.clone(),
        state.clone(),
        vec![channel.clone()],
    ));
    let shutdown = CancellationToken::new();
    let stack = spawn_channel_stack(client, channel, shutdown.clone(), engine);
    let timestamp = now();
    let is_read = |request: &feishu_support::CapturedRequest| {
        request.method == "GET" && request.target == raw_card_target
    };
    let is_edit = |request: &feishu_support::CapturedRequest| {
        request.method == "PATCH" && request.target == root_target
    };

    assert_existing_topic_picker(&api, "stale-title-picker", &timestamp, root).await;
    let repaired =
        wait_for_value(|| async { api.requests().await.into_iter().find(is_edit) }).await;
    assert_eq!(card(&repaired)["header"]["title"]["content"], name);
    assert_eq!(card(&repaired)["body"]["elements"][0]["content"], body);
    assert!(api.requests().await.iter().any(is_read));

    wait_until(|| async {
        state.session_topics_for_session(&session).await.unwrap()[0]
            .rendered_body
            .as_deref()
            == Some(body)
    })
    .await;
    assert!(
        state
            .mark_topic_rendered(&topics[0], &session, "Stale cached title", body)
            .await
            .unwrap()
    );
    let offset = assert_existing_topic_picker(&api, "aligned-title-picker", &timestamp, root).await;
    wait_until(|| async {
        state.session_topics_for_session(&session).await.unwrap()[0]
            .rendered_title
            .as_deref()
            == Some(name)
    })
    .await;
    let requests = api.requests().await;
    assert!(requests.iter().skip(offset).any(is_read));
    assert!(
        !requests.iter().skip(offset).any(is_edit),
        "an aligned remote title should not be edited"
    );
    shutdown.cancel();
    join_stack(stack).await;

    assert!(
        api.requests().await.iter().all(|request| {
            request.method != "POST"
                || (!request.body.contains("Topic reference:")
                    && !request.target.ends_with("/reply"))
        }),
        "title reconciliation should reuse the existing topic without posting to it"
    );
}

async fn assert_existing_topic_picker(
    api: &MockFeishuApi,
    event_id: &str,
    timestamp: &str,
    root: &str,
) -> usize {
    let offset = api.requests().await.len();
    api.push_event(feishu_message(event_id, timestamp, "/sessions"))
        .await;
    let button = feishu_picker_button(api, offset, "POST", "Open topic").await;
    assert_feishu_topic_button(&button, root);
    offset
}

async fn set_remote_root(
    api: &MockFeishuApi,
    parent: &ConversationRef,
    root: &str,
    title: &str,
    body: &str,
) {
    let card = serde_json::json!({
        "schema": "2.0",
        "header": {"title": {"tag": "plain_text", "content": title}},
        "body": {"elements": [{"tag": "markdown", "content": body, "element_id": "_2"}]}
    });
    api.set_message(
        root,
        serde_json::json!({
            "message_id": root,
            "chat_id": parent.conversation_id,
            "msg_type": "interactive",
            "sender": {"id": "mock-app", "id_type": "app_id", "sender_type": "app"},
            "body": {"content": card.to_string()}
        }),
    )
    .await;
}

fn now() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string()
}

fn adapter(api: &MockFeishuApi) -> Arc<FeishuAdapter> {
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(api.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    Arc::new(FeishuAdapter::with_client(client, ["ou_owner"]))
}

fn group_help(timestamp: &str) -> Value {
    let mut event = feishu_group_sessions("group-help", timestamp);
    event["event"]["message"]["content"] = serde_json::json!({"text":"@_user_1 /help"})
        .to_string()
        .into();
    event
}

fn payload(request: &feishu_support::CapturedRequest) -> Value {
    serde_json::from_str(&request.body).unwrap_or_default()
}

fn card(request: &feishu_support::CapturedRequest) -> Value {
    payload(request)["content"]
        .as_str()
        .and_then(|content| serde_json::from_str(content).ok())
        .unwrap_or_default()
}
