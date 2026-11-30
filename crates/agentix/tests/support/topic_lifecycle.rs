use super::*;
use agentix_core::SessionId;
use serde_json::Value;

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
    let mut current = topic_message("title-metadata", &timestamp, "/current", &root);
    current["event"]["message"]["chat_type"] = "group".into();
    api.push_event(current).await;
    let root_target = format!("/open-apis/im/v1/messages/{root}");
    let is_root_title_update = |request: &feishu_support::CapturedRequest| {
        request.method == "PATCH"
            && request.target == root_target
            && card(request)["header"]["title"]["content"] == "Late session title"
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
    assert_eq!(card(&title_updates[0])["body"], card(initial_root)["body"]);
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
