// These end-to-end fixtures use Codex's Unix-domain socket transport.
#![cfg(unix)]

#[path = "../../agentix-bridge/tests/support/control.rs"]
mod bridge_control;

#[path = "../../agentix-codex/tests/support/mod.rs"]
#[allow(dead_code)]
mod codex_support;
#[path = "../../agentix-feishu/tests/support/mod.rs"]
#[allow(dead_code)]
mod feishu_support;
#[path = "../../agentix-telegram/tests/support/mod.rs"]
#[allow(dead_code)]
mod telegram_support;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use agentix_codex::CodexClient;
use agentix_core::{
    AgentAdapter, ChannelAdapter, ChannelKind, ConversationRef, Engine, SqliteState,
};
use agentix_feishu::FeishuAdapter;
use agentix_telegram::{TelegramAdapter, TelegramPolicy};
use codex_support::{MockCodexAppServer, MockThread};
use feishu_support::MockFeishuApi;
use larksuite_oapi_sdk_rs::LarkClient;
use telegram_support::MockTelegramApi;
use teloxide::Bot;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

// Multi-message round trips must allow Telegram's 1.1-second per-chat pacing.
const ROUND_TRIP_TIMEOUT: Duration = Duration::from_secs(10);

#[tokio::test]
async fn telegram_retires_a_legacy_private_binding_and_opens_the_session_from_general() {
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new(
            "thr_telegram_e2e",
            "Telegram integration",
            "/work/telegram",
        ))
        .await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let api = MockTelegramApi::start().await;
    let bot = Bot::new("test-token").set_api_url(api.api_url().parse().unwrap());
    let channel = Arc::new(TelegramAdapter::with_bot(bot, TelegramPolicy::new([42])));
    let state = SqliteState::in_memory().await.unwrap();
    let parent = ConversationRef::new(ChannelKind::Telegram, "42");
    let session = agentix_core::SessionId::new("thr_telegram_e2e");
    state
        .reconcile_channel_identity(ChannelKind::Telegram, "9001")
        .await
        .unwrap();
    state.attach(&parent, &session).await.unwrap();
    let engine = Arc::new(Engine::new(
        client.clone(),
        state.clone(),
        vec![channel.clone()],
    ));
    channel.apply_connection_settings().await.unwrap();
    let restored = engine.restore_bindings_deferred().await.unwrap();
    assert_eq!(restored.restored_count(), 0);
    assert_eq!(state.current_session(&parent).await.unwrap(), None);
    engine.notify_restored_bindings(restored).await.unwrap();
    let menu = wait_for_telegram_request(&api, "setmycommands", ["scope", "sessions"]).await;
    let commands = menu["commands"].as_array().unwrap();
    for name in ["attach", "detach", "last", "current"] {
        assert!(
            !commands.iter().any(|entry| entry["command"] == name),
            "{name}"
        );
    }

    let shutdown = CancellationToken::new();
    let tasks = spawn_channel_stack(client.clone(), channel, shutdown.clone(), engine);
    api.push_updates(vec![telegram_message(100, 10, "prompt in General")])
        .await;
    let guidance = wait_for_telegram_request(&api, "sendmessage", ["reply inside its topic"]).await;
    assert!(guidance.get("message_thread_id").is_none());
    assert!(codex.latest_turn_id("thr_telegram_e2e").await.is_none());

    open_telegram_session_topic(&api, "Telegram integration", 101).await;
    api.push_updates(vec![telegram_topic_message(
        103,
        11,
        31,
        "run the integration",
    )])
    .await;
    let turn_id = wait_for_value(|| codex.latest_turn_id("thr_telegram_e2e")).await;
    codex
        .complete_turn("thr_telegram_e2e", &turn_id, "telegram integration answer")
        .await;
    wait_for_telegram_request(&api, "editmessagetext", ["telegram integration answer"]).await;
    verify_telegram_command_menu(&api).await;
    shutdown.cancel();
    join_stack(tasks).await;
}

#[tokio::test]
async fn telegram_private_sessions_create_reuse_and_deliver_to_independent_topics() {
    let codex = MockCodexAppServer::start();
    let expected = [
        ("thr_telegram_parser", "Parser cleanup", "parser answer"),
        ("thr_telegram_daemon", "Daemon startup", "daemon answer"),
    ];
    for (session, title, _) in expected {
        codex
            .add_thread(MockThread::new(session, title, "/work/telegram"))
            .await;
    }
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let api = MockTelegramApi::start().await;
    let bot = Bot::new("test-token").set_api_url(api.api_url().parse().unwrap());
    let channel = Arc::new(TelegramAdapter::with_bot(bot, TelegramPolicy::new([42])));
    let shutdown = CancellationToken::new();
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Arc::new(Engine::new(
        client.clone(),
        state.clone(),
        vec![channel.clone()],
    ));
    let tasks = spawn_channel_stack(client, channel, shutdown.clone(), engine);
    let parent = ConversationRef::new(ChannelKind::Telegram, "42");
    let settings = wait_for_telegram_request(&api, "setmysettings", ["has_topics_enabled"]).await;
    assert_eq!(settings, serde_json::json!({"has_topics_enabled": true}));
    let picker_thread = 90;
    api.push_updates(vec![telegram_topic_message(
        300,
        10,
        picker_thread,
        "/sessions",
    )])
    .await;

    for (index, (session, title, _)) in expected.into_iter().enumerate() {
        let thread = 31 + i32::try_from(index).unwrap();
        create_telegram_picker_topic(&api, title, Some(picker_thread), thread, 301 + index).await;
        let session = agentix_core::SessionId::new(session);
        let root = thread.to_string();
        assert_eq!(
            state.session_topic(&parent, &session).await.unwrap(),
            Some(root.clone())
        );
        assert_eq!(
            state
                .current_session(&parent.with_topic_root(&root))
                .await
                .unwrap(),
            None
        );
    }

    api.push_updates(vec![
        telegram_topic_message(303, 11, 31, "work on parser"),
        telegram_topic_message(304, 12, 32, "work on daemon"),
    ])
    .await;
    for (index, (session, _, answer)) in expected.into_iter().enumerate() {
        let turn = wait_for_value(|| codex.latest_turn_id(session)).await;
        let prompt = ["work on parser", "work on daemon"][index];
        let sent = wait_for_telegram_request(&api, "sendmessage", [prompt]).await;
        assert_eq!(
            sent["message_thread_id"],
            31 + i32::try_from(index).unwrap()
        );
        codex.complete_turn(session, &turn, answer).await;
        wait_for_telegram_request(&api, "editmessagetext", [answer, prompt]).await;
    }

    api.push_updates(vec![telegram_topic_message(
        305,
        13,
        picker_thread,
        "/sessions",
    )])
    .await;
    for thread in [31, 32] {
        let link = format!("https://t.me/agentix_bot/{thread}/{thread}");
        let picker = wait_for_telegram_request(&api, "sendmessage", ["Open topic", &link]).await;
        assert_eq!(picker["reply_markup"]["inline_keyboard"][0][0]["url"], link);
    }
    assert_eq!(
        api.requests()
            .await
            .iter()
            .filter(|r| r.target.to_ascii_lowercase().ends_with("/createforumtopic"))
            .count(),
        2
    );
    verify_telegram_command_menu(&api).await;
    verify_telegram_topic_lifecycle(&api, &tasks.engine).await;
    verify_telegram_background_topic(&api, &codex, &tasks.engine).await;
    shutdown.cancel();
    join_stack(tasks).await;
}

async fn verify_telegram_command_menu(api: &MockTelegramApi) {
    let menu =
        wait_for_telegram_request(api, "setmycommands", [r#""command":"history""#, "scope"]).await;
    let commands = menu["commands"].as_array().unwrap();
    assert!(commands.iter().any(|entry| entry["command"] == "sessions"));
    assert!(!commands.iter().any(|entry| entry["command"] == "attach"));
    for name in ["current", "last", "detach"] {
        assert!(
            !commands.iter().any(|entry| entry["command"] == name),
            "{name}"
        );
    }
}

async fn verify_telegram_topic_lifecycle(api: &MockTelegramApi, engine: &Engine) {
    engine
        .handle_agent_event(agentix_core::AgentEvent::SessionTitleChanged {
            session_id: "thr_telegram_parser".into(),
            title: "Updated parser title".into(),
        })
        .await
        .unwrap();
    let rename = wait_for_telegram_request(api, "editforumtopic", ["Updated parser title"]).await;
    assert_eq!(rename["message_thread_id"], 31);
    engine
        .handle_agent_event(agentix_core::AgentEvent::SessionExited {
            session_id: "thr_telegram_daemon".into(),
        })
        .await
        .unwrap();
    let exit =
        wait_for_telegram_request(api, "sendmessage", ["session exited", "Daemon startup"]).await;
    assert_eq!(exit["message_thread_id"], 32);
    engine
        .handle_agent_event(agentix_core::AgentEvent::SessionResumed {
            session_id: "thr_telegram_daemon".into(),
        })
        .await
        .unwrap();
    let resume = wait_for_telegram_request(api, "sendmessage", ["session resumed"]).await;
    assert_eq!(resume["message_thread_id"], 32);
}

async fn verify_telegram_background_topic(
    api: &MockTelegramApi,
    codex: &MockCodexAppServer,
    engine: &Engine,
) {
    let session = "thr_telegram_background";
    let turn = "turn_background";
    codex
        .add_thread(
            MockThread::new(session, "Background session", "/work/telegram").with_turn(
                codex_support::MockTurn::completed(turn, "background prompt", "background answer"),
            ),
        )
        .await;
    engine
        .handle_agent_event(agentix_core::AgentEvent::TurnCompleted {
            session_id: session.into(),
            turn_id: turn.into(),
            status: agentix_core::TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    let notice = wait_for_telegram_request(api, "sendmessage", ["Turn turn", "Completed"]).await;
    assert_eq!(notice["message_thread_id"], 33);
    assert!(notice.get("reply_markup").is_none());
    assert!(!notice["text"].as_str().unwrap().contains("⚫ Background"));
    if !notice["text"]
        .as_str()
        .unwrap()
        .contains("background answer")
    {
        wait_for_telegram_request(api, "editmessagetext", ["background answer"]).await;
    }
}

async fn open_telegram_session_topic(api: &MockTelegramApi, title: &str, update_id: u64) {
    api.push_updates(vec![telegram_message(
        update_id,
        i32::try_from(update_id).unwrap(),
        "/sessions",
    )])
    .await;
    create_telegram_picker_topic(
        api,
        title,
        None,
        31,
        usize::try_from(update_id + 1).unwrap(),
    )
    .await;
}

async fn create_telegram_picker_topic(
    api: &MockTelegramApi,
    title: &str,
    picker_thread: Option<i32>,
    thread: i32,
    update_id: usize,
) {
    let picker = wait_for_telegram_request(api, "sendmessage", [title, "Create topic"]).await;
    assert_eq!(
        picker["message_thread_id"].as_i64(),
        picker_thread.map(i64::from)
    );
    let token = &picker["reply_markup"]["inline_keyboard"][0][0]["callback_data"];
    assert!(token.is_string());
    let message = picker_thread.map_or_else(
        || telegram_message(0, 77, "Session picker"),
        |thread| telegram_topic_message(0, 77, thread, "Session picker"),
    );
    api.push_updates(vec![serde_json::json!({
        "update_id": update_id,
        "callback_query": {
            "id": format!("create-topic-{update_id}"),
            "from": {"id":42,"is_bot":false,"first_name":"Owner"},
            "chat_instance": "mock-chat",
            "message": message["message"],
            "data": token
        }
    })])
    .await;

    let link = format!("https://t.me/agentix_bot/{thread}/{thread}");
    let picker = wait_for_telegram_request(api, "editmessagetext", [title, &link]).await;
    assert_eq!(
        picker["reply_markup"]["inline_keyboard"][0][0]["text"],
        "Open topic"
    );
    assert_eq!(picker["reply_markup"]["inline_keyboard"][0][0]["url"], link);
    if !title.is_empty() {
        let created = telegram_request(api, "createforumtopic", [title])
            .await
            .unwrap();
        assert_eq!(created["name"], title);
    }
}

async fn wait_for_telegram_request<const N: usize>(
    api: &MockTelegramApi,
    method: &str,
    fragments: [&str; N],
) -> serde_json::Value {
    let result = tokio::time::timeout(ROUND_TRIP_TIMEOUT, async {
        loop {
            if let Some(response) = telegram_request(api, method, fragments).await {
                return response;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let Ok(response) = result else {
        let requests: Vec<_> = api
            .requests()
            .await
            .into_iter()
            .rev()
            .filter(|request| {
                let method = request.target.to_ascii_lowercase();
                !method.ends_with("getupdates") && !method.ends_with("setmycommands")
            })
            .take(8)
            .collect();
        panic!("missing {method} with {fragments:?}, requests: {requests:?}");
    };
    response
}

async fn telegram_request<const N: usize>(
    api: &MockTelegramApi,
    method: &str,
    fragments: [&str; N],
) -> Option<serde_json::Value> {
    api.requests().await.iter().find_map(|request| {
        (request.target.to_ascii_lowercase().ends_with(method)
            && fragments
                .iter()
                .all(|fragment| request.body.contains(fragment)))
        .then(|| serde_json::from_str(&request.body).unwrap())
    })
}

fn telegram_topic_message(
    update_id: u64,
    message_id: i32,
    thread: i32,
    text: &str,
) -> serde_json::Value {
    let mut update = telegram_message(update_id, message_id, text);
    update["message"]["message_thread_id"] = thread.into();
    update["message"]["is_topic_message"] = true.into();
    update
}

#[test]
fn feishu_message_traverses_channel_engine_and_codex_then_updates_feishu() {
    with_feishu_sdk_stack(
        feishu_message_traverses_channel_engine_and_codex_then_updates_feishu_scenario,
    );
}

async fn feishu_message_traverses_channel_engine_and_codex_then_updates_feishu_scenario() {
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(
            MockThread::new("thr_feishu_e2e", "Feishu integration", "/work/feishu").with_turn(
                codex_support::MockTurn::completed(
                    "turn_local",
                    "previous local prompt",
                    "previous local answer",
                ),
            ),
        )
        .await;
    let (start_entered, release_start) = codex.hold_next_request("turn/start").await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let feishu = MockFeishuApi::start().await;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    let lark = LarkClient::builder("mock-app", "mock-secret")
        .base_url(feishu.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let channel = Arc::new(FeishuAdapter::with_client(lark, ["ou_owner"]));
    let shutdown = CancellationToken::new();
    let tasks = run_stack(client.clone(), channel, shutdown.clone()).await;
    let root = open_feishu_group_topic(&feishu, &timestamp).await;
    let local_card = feishu_local_completion_card(&feishu, &tasks.engine).await;
    let history_reads = codex.request_params("thread/turns/list").await.len();
    let mut input = topic_message("om_prompt", &timestamp, "run the integration", &root);
    input["event"]["message"]["chat_type"] = "group".into();
    feishu.push_event(input).await;

    tokio::time::timeout(ROUND_TRIP_TIMEOUT, start_entered)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            if feishu.requests().await.iter().any(|request| {
                request.body.contains("Sending") && request.body.contains("run the integration")
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("pending input must reach Feishu before Codex acknowledges it");
    assert_eq!(
        codex.request_params("thread/turns/list").await.len(),
        history_reads
    );
    release_start.send(()).unwrap();
    let turn_id = wait_for_value(|| async {
        codex
            .latest_turn_id("thr_feishu_e2e")
            .await
            .filter(|id| id != "turn_local")
    })
    .await;
    codex
        .complete_turn("thr_feishu_e2e", &turn_id, "feishu integration answer")
        .await;
    let completed = wait_for_value(|| async {
        feishu.requests().await.into_iter().find(|request| {
            request.body.contains("feishu integration answer") && request.body.contains("Completed")
        })
    })
    .await;
    feishu.wait_for_acknowledgements(2).await;

    shutdown.cancel();
    join_stack(tasks).await;
    let requests = feishu.requests().await;
    assert!(!requests.iter().any(|r| r.body.contains("Attached")));
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.body.contains("previous local answer"))
            .count(),
        1
    );
    let turn_requests: Vec<_> = requests
        .iter()
        .filter(|r| r.body.contains("run the integration"))
        .collect();
    assert_eq!(
        turn_requests.iter().filter(|r| r.method == "POST").count(),
        1
    );
    assert_eq!(completed.method, "PATCH");
    let card = parse_feishu_card(&completed.body);
    assert_eq!(card["header"]["title"]["content"], "Feishu integration");
    assert_eq!(card["header"]["template"], "green");
    assert_eq!(local_card["header"]["template"], card["header"]["template"]);
}

async fn feishu_local_completion_card(
    feishu: &MockFeishuApi,
    engine: &Engine,
) -> serde_json::Value {
    engine
        .handle_agent_event(agentix_core::AgentEvent::TurnCompleted {
            session_id: "thr_feishu_e2e".into(),
            turn_id: "turn_local".into(),
            status: agentix_core::TurnStatus::Completed,
            error: None,
        })
        .await
        .unwrap();
    let request = wait_for_value(|| async {
        feishu.requests().await.into_iter().find(|request| {
            request.body.contains("previous local answer") && request.body.contains("Completed")
        })
    })
    .await;
    parse_feishu_card(&request.body)
}

fn parse_feishu_card(body: &str) -> serde_json::Value {
    let payload: serde_json::Value = serde_json::from_str(body).unwrap();
    serde_json::from_str(payload["content"].as_str().unwrap()).unwrap()
}

#[test]
fn feishu_detach_does_not_wait_for_pending_turn_start() {
    with_feishu_sdk_stack(feishu_detach_does_not_wait_for_pending_turn_start_scenario);
}

async fn feishu_detach_does_not_wait_for_pending_turn_start_scenario() {
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new(
            "thr_pending_detach",
            "Pending detach",
            "/work/detach",
        ))
        .await;
    let (start_entered, release_start) = codex.hold_next_request("turn/start").await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let feishu = MockFeishuApi::start().await;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    let lark = LarkClient::builder("mock-app", "mock-secret")
        .base_url(feishu.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let channel = Arc::new(FeishuAdapter::with_client(lark, ["ou_owner"]));
    channel.register_flat_chat(&ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat"));
    let shutdown = CancellationToken::new();
    let tasks = run_stack(client, channel, shutdown.clone()).await;
    feishu
        .push_event(feishu_message(
            "attach",
            &timestamp,
            "/attach thr_pending_detach",
        ))
        .await;
    wait_until(|| async {
        feishu
            .requests()
            .await
            .iter()
            .any(|r| r.body.contains("Attached"))
    })
    .await;
    feishu
        .push_event(feishu_message(
            "om_prompt",
            &timestamp,
            "start work before detaching",
        ))
        .await;
    tokio::time::timeout(ROUND_TRIP_TIMEOUT, start_entered)
        .await
        .unwrap()
        .unwrap();
    feishu
        .push_event(feishu_message("om_detach", &timestamp, "/detach"))
        .await;
    let detached_before_ack = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            if feishu
                .requests()
                .await
                .iter()
                .any(|request| request.body.contains("Detached from"))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .is_ok();
    // Always release the mutation and shut down the stack, including a red run.
    release_start.send(()).unwrap();
    wait_until(|| async {
        feishu
            .requests()
            .await
            .iter()
            .any(|request| request.body.contains("Detached from"))
    })
    .await;
    shutdown.cancel();
    join_stack(tasks).await;
    assert!(
        detached_before_ack,
        "detach must finish before turn/start is acknowledged"
    );
}

async fn native_bridge(
    kind: agentix_core::AgentKind,
) -> (
    tempfile::TempDir,
    tokio::process::Child,
    Arc<dyn AgentAdapter>,
    bridge_control::TestControl,
) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let directory = tempfile::tempdir().unwrap();
    let server = bridge_control::TestControl::bind(directory.path()).unwrap();
    let claude = kind == agentix_core::AgentKind::Claude;
    let antigravity = kind == agentix_core::AgentKind::Antigravity;
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(if claude {
        "../../plugins/agentix-bridge/tests/claude-host.mjs"
    } else if antigravity {
        "../../plugins/agentix-bridge/tests/antigravity-host.mjs"
    } else {
        "../../plugins/agentix-bridge/tests/host.mjs"
    });
    let mut host = tokio::process::Command::new("node")
        .arg(fixture)
        .arg(&server.endpoint)
        .arg(if claude || antigravity {
            directory.path().as_os_str()
        } else {
            std::ffi::OsStr::new(kind.as_str())
        })
        .args(if antigravity {
            vec!["--empty-draft"]
        } else {
            vec![]
        })
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(host.stdout.take().unwrap()).lines();
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("ready"));
    let bridge = Arc::new(agentix_bridge::BridgeAdapter::new(
        kind,
        server.hub.clone(),
        if claude || antigravity {
            directory.path()
        } else {
            std::path::Path::new("/tmp")
        },
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        while bridge
            .list_sessions(None, 10)
            .await
            .unwrap()
            .sessions
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let registry = agentix_core::AgentRegistry::new(vec![(kind, bridge)]).unwrap();
    (directory, host, Arc::new(registry), server)
}

#[tokio::test]
async fn telegram_round_trip_reaches_original_native_bridges() {
    for kind in [
        agentix_core::AgentKind::Pi,
        agentix_core::AgentKind::Omp,
        agentix_core::AgentKind::Claude,
        agentix_core::AgentKind::Antigravity,
    ] {
        let answer = match kind {
            agentix_core::AgentKind::Claude => "Claude reply",
            agentix_core::AgentKind::Antigravity => "Antigravity reply",
            _ => "bridge answer",
        };
        let (_directory, mut host, client, _server) = native_bridge(kind).await;
        let api = MockTelegramApi::start().await;
        let bot = Bot::new("test-token").set_api_url(api.api_url().parse().unwrap());
        let channel = Arc::new(TelegramAdapter::with_bot(bot, TelegramPolicy::new([42])));
        let shutdown = CancellationToken::new();
        let stack = run_stack(client, channel, shutdown.clone()).await;
        open_telegram_session_topic(&api, "", 100).await;
        api.push_updates(vec![telegram_topic_message(
            102,
            11,
            31,
            "bridge integration",
        )])
        .await;
        wait_until(|| async { api.requests().await.iter().any(|r| r.body.contains(answer)) }).await;
        api.push_updates(vec![
            telegram_topic_message(103, 12, 31, "/status"),
            telegram_topic_message(104, 13, 31, "/queue"),
            telegram_topic_message(105, 14, 31, "/fork"),
        ])
        .await;
        wait_until(|| async {
            api.requests()
                .await
                .iter()
                .any(|r| r.body.contains("This command is not supported"))
        })
        .await;
        let requests = api.requests().await;
        assert!(requests.iter().any(|r| r.body.contains("Workspace:")));
        assert!(
            requests
                .iter()
                .any(|r| r.body.contains("The queue is empty"))
        );
        assert!(host.try_wait().unwrap().is_none());
        shutdown.cancel();
        join_stack(stack).await;
        tokio::process::Command::new("kill")
            .args(["-TERM", &host.id().unwrap().to_string()])
            .status()
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), host.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn feishu_round_trip_reaches_original_native_bridges() {
    for kind in [
        agentix_core::AgentKind::Pi,
        agentix_core::AgentKind::Omp,
        agentix_core::AgentKind::Claude,
        agentix_core::AgentKind::Antigravity,
    ] {
        let answer = match kind {
            agentix_core::AgentKind::Claude => "Claude reply",
            agentix_core::AgentKind::Antigravity => "Antigravity reply",
            _ => "bridge answer",
        };
        let (_directory, mut host, client, _server) = native_bridge(kind).await;
        let api = MockFeishuApi::start().await;
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis()
            .to_string();
        let lark = LarkClient::builder("mock-app", "mock-secret")
            .base_url(api.base_url())
            .max_retries(1)
            .build()
            .unwrap();
        let channel = Arc::new(FeishuAdapter::with_client(lark, ["ou_owner"]));
        let shutdown = CancellationToken::new();
        let stack = run_stack(client, channel, shutdown.clone()).await;
        let root = open_feishu_topic(&api, &timestamp).await;
        api.push_event(topic_message(
            "bridge_prompt",
            &timestamp,
            "bridge integration",
            &root,
        ))
        .await;
        wait_until(|| async { api.requests().await.iter().any(|r| r.body.contains(answer)) }).await;
        for (id, command) in [
            ("bridge_status", "/status"),
            ("bridge_queue", "/queue"),
            ("bridge_unsupported", "/fork"),
        ] {
            api.push_event(topic_message(id, &timestamp, command, &root))
                .await;
        }
        wait_until(|| async {
            api.requests()
                .await
                .iter()
                .any(|r| r.body.contains("This command is not supported"))
        })
        .await;
        let requests = api.requests().await;
        assert!(requests.iter().any(|r| r.body.contains("Workspace:")));
        assert!(
            requests
                .iter()
                .any(|r| r.body.contains("The queue is empty"))
        );
        assert!(host.try_wait().unwrap().is_none());
        shutdown.cancel();
        join_stack(stack).await;
        tokio::process::Command::new("kill")
            .args(["-TERM", &host.id().unwrap().to_string()])
            .status()
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), host.wait())
            .await
            .unwrap()
            .unwrap();
    }
}

struct StackTasks {
    engine: Arc<Engine>,
    channel: tokio::task::JoinHandle<Result<(), agentix_core::ChannelError>>,
    runtime: tokio::task::JoinHandle<()>,
}

async fn run_stack<C>(
    client: Arc<dyn AgentAdapter>,
    channel: Arc<C>,
    shutdown: CancellationToken,
) -> StackTasks
where
    C: ChannelAdapter + 'static,
{
    run_stack_with_tasks(client, channel, shutdown, None).await
}

async fn run_stack_with_tasks<C>(
    client: Arc<dyn AgentAdapter>,
    channel: Arc<C>,
    shutdown: CancellationToken,
    task_board: Option<Arc<agentix_task::Service>>,
) -> StackTasks
where
    C: ChannelAdapter + 'static,
{
    let channel_for_engine: Arc<dyn ChannelAdapter> = channel.clone();
    let mut engine = Engine::new(
        client.clone(),
        SqliteState::in_memory().await.unwrap(),
        vec![channel_for_engine],
    );
    if let Some(service) = task_board {
        engine = engine.with_task_board(service);
    }
    spawn_channel_stack(client, channel, shutdown, Arc::new(engine))
}

fn spawn_channel_stack<C>(
    client: Arc<dyn AgentAdapter>,
    channel: Arc<C>,
    shutdown: CancellationToken,
    engine: Arc<Engine>,
) -> StackTasks
where
    C: ChannelAdapter + 'static,
{
    let (inbound_tx, inbound_rx) = mpsc::channel(32);
    let channel_task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { channel.run(inbound_tx, shutdown).await }
    });
    let runtime = tokio::spawn(agentix::run_engine_loop(
        engine.clone(),
        client,
        inbound_rx,
        shutdown,
    ));
    StackTasks {
        engine,
        channel: channel_task,
        runtime,
    }
}

async fn task_board_fixture() -> (tempfile::TempDir, Arc<agentix_task::Service>, String) {
    use agentix_task::{Config, DocumentConfig, Service, StorageConfig, WriteOptions};
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".obsidian")).unwrap();
    let service = Arc::new(
        Service::open(Config {
            tracking: agentix_task::TrackingConfig::default(),
            schema_version: 1,
            storage: StorageConfig {
                path: dir.path().join("tasks.sqlite3"),
            },
            documents: DocumentConfig {
                root: dir.path().to_owned(),
                directory: "docs".into(),
                archive_directory: "Archived Projects".into(),
            },
        })
        .await
        .unwrap(),
    );
    let project = service
        .execute(
            json!({"command":"project.register","root":dir.path(),"name":"Channel tests"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let job = service
        .execute(
            json!({"command":"job.create","project":project["id"],"title":"IM integration"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let task = service
        .execute(
            json!({"command":"task.add","job":job["id"],"title":"Channel task"}),
            WriteOptions::default(),
        )
        .await
        .unwrap()
        .result;
    let id = task["id"].as_str().unwrap().to_owned();
    let claim = service.execute(json!({"command":"task.claim","task":id,"executor":"agent:codex","session":"thr_tasks"}),WriteOptions::default()).await.unwrap().result;
    let options = WriteOptions {
        session_ref: Some("thr_tasks".into()),
        lease_token: claim["lease"]["token"].as_str().map(str::to_owned),
        ..WriteOptions::default()
    };
    service
        .execute(
            json!({"command":"plan.create","task":id,"body":"# Plan"}),
            options.clone(),
        )
        .await
        .unwrap();
    service
        .execute(json!({"command":"task.start","task":id}), options)
        .await
        .unwrap();
    (dir, service, id)
}

fn task_button_token(value: &serde_json::Value) -> Option<String> {
    if value["text"] == "Wait" {
        return value["callback_data"].as_str().map(str::to_owned);
    }
    if value["text"]["content"] == "Wait" {
        return value["behaviors"][0]["value"]["token"]
            .as_str()
            .map(str::to_owned);
    }
    match value {
        serde_json::Value::Object(values) => values.values().find_map(task_button_token),
        serde_json::Value::Array(values) => values.iter().find_map(task_button_token),
        serde_json::Value::String(value) => {
            serde_json::from_str(value)
                .ok()
                .and_then(|value: serde_json::Value| {
                    if value.is_object() {
                        task_button_token(&value)
                    } else {
                        None
                    }
                })
        }
        _ => None,
    }
}

#[tokio::test]
async fn telegram_task_button_reason_database_projection_and_notification_round_trip() {
    let (_dir, service, id) = task_board_fixture().await;
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new(
            "thr_tasks",
            "Task integration",
            "/work/tasks",
        ))
        .await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let server = MockTelegramApi::start().await;
    let channel = Arc::new(TelegramAdapter::with_bot(
        Bot::new("test-token").set_api_url(server.api_url().parse().unwrap()),
        TelegramPolicy::new([42]),
    ));
    let shutdown = CancellationToken::new();
    let stack =
        run_stack_with_tasks(client, channel, shutdown.clone(), Some(service.clone())).await;
    open_telegram_session_topic(&server, "Task integration", 300).await;
    server
        .push_updates(vec![
            telegram_topic_message(302, 31, 31, "/status"),
            telegram_topic_message(303, 32, 31, &format!("/task {id}")),
        ])
        .await;
    let token = wait_for_value(|| async {
        server
            .requests()
            .await
            .iter()
            .filter_map(|r| serde_json::from_str(&r.body).ok())
            .find_map(|v| task_button_token(&v))
    })
    .await;
    server.push_updates(vec![serde_json::json!({
        "update_id":304,
        "callback_query":{
            "id":"task-callback","from":{"id":42,"is_bot":false,"first_name":"Owner"},
            "chat_instance":"mock-chat","message":telegram_topic_message(0,77,31,"Task")["message"],
            "data":token
        }
    })]).await;
    wait_for_telegram_request(&server, "sendmessage", ["Task reason"]).await;
    server
        .push_updates(vec![telegram_topic_message(
            305,
            33,
            31,
            "Task channel reason",
        )])
        .await;
    wait_until(|| async {
        service.store().snapshot().await.unwrap().tasks[0].status
            == agentix_task::TaskStatus::WaitingUser
    })
    .await;
    stack.engine.refresh_task_board().await.unwrap();
    wait_until(|| async {
        server.requests().await.iter().any(|r| {
            r.body.contains("Task update")
                && r.body.contains("In progress → Waiting user")
                && r.body.contains("Task channel reason")
        })
    })
    .await;
    let requests = server.requests().await;
    assert!(requests.iter().any(|r| r.body.contains("task-callback")));
    assert_task_projection(&service, "Task channel reason").await;
    shutdown.cancel();
    join_stack(stack).await;
}

#[test]
fn feishu_task_card_reason_database_projection_and_notification_round_trip() {
    // The unoptimized Feishu SDK HTTP/token stack exceeds the harness's 2 MiB
    // thread stack on Linux. Keep this full transport test on a bounded 4 MiB stack.
    std::thread::Builder::new()
        .name("feishu_task_card_round_trip".into())
        .stack_size(4 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(feishu_task_card_round_trip());
        })
        .unwrap()
        .join()
        .unwrap();
}

async fn feishu_task_card_round_trip() {
    let (_dir, service, id) = task_board_fixture().await;
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new(
            "thr_tasks",
            "Task integration",
            "/work/tasks",
        ))
        .await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let server = MockFeishuApi::start().await;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    let lark = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let channel = Arc::new(FeishuAdapter::with_client(lark, ["ou_owner"]));
    let shutdown = CancellationToken::new();
    let stack =
        run_stack_with_tasks(client, channel, shutdown.clone(), Some(service.clone())).await;
    let root = open_feishu_topic(&server, &timestamp).await;
    server
        .push_event(topic_message("first_status", &timestamp, "/status", &root))
        .await;
    server
        .push_event(topic_message(
            "task_show",
            &timestamp,
            &format!("/task {id}"),
            &root,
        ))
        .await;
    let token = wait_for_value(|| async {
        server
            .requests()
            .await
            .iter()
            .filter_map(|r| serde_json::from_str(&r.body).ok())
            .find_map(|v| task_button_token(&v))
    })
    .await;
    server.push_event(serde_json::json!({"schema":"2.0","header":{"event_id":"task_action","event_type":"card.action.trigger","app_id":"mock-app","tenant_key":"tenant","create_time":timestamp},"event":{"operator":{"open_id":"ou_owner","user_id":"owner_user","tenant_key":"tenant"},"context":{"open_message_id":"om_mock_message","open_chat_id":"oc_mock_chat"},"action":{"tag":"button","name":"wait","value":{"token":token,"topic_root":root}},"token":"verification-token","host":"feishu","delivery_type":"push"}})).await;
    server
        .push_event(topic_message(
            "task_reason",
            &timestamp,
            "Task channel reason",
            &root,
        ))
        .await;
    wait_until(|| async {
        service.store().snapshot().await.unwrap().tasks[0].status
            == agentix_task::TaskStatus::WaitingUser
    })
    .await;
    stack.engine.refresh_task_board().await.unwrap();
    wait_until(|| async {
        server.requests().await.iter().any(|r| {
            r.body.contains("Task update")
                && r.body.contains("In progress → Waiting user")
                && r.body.contains("Task channel reason")
        })
    })
    .await;
    server.wait_for_acknowledgements(4).await;
    assert_task_projection(&service, "Task channel reason").await;
    shutdown.cancel();
    join_stack(stack).await;
}

async fn assert_task_projection(service: &agentix_task::Service, reason: &str) {
    let state = service.store().snapshot().await.unwrap();
    assert!(state.leases.is_empty());
    assert_eq!(state.tasks[0].reason.as_deref(), Some(reason));
    service.sync().await.unwrap();
    let body = std::fs::read_to_string(
        service
            .config()
            .output_dir()
            .join(&state.jobs[0].document_path),
    )
    .unwrap();
    assert_eq!(state.tasks[0].status, agentix_task::TaskStatus::WaitingUser);
    let board = body
        .split_once("```base\n")
        .unwrap()
        .1
        .split_once("\n```")
        .unwrap()
        .0;
    assert!(board.contains("type: kanban"));
    assert!(board.contains(&format!("job_id == \"{}\"", state.jobs[0].id)));
    let note = service.plan(&state.tasks[0].id).await.unwrap();
    assert_eq!(note["properties"]["id"], state.tasks[0].id);
    assert_eq!(note["properties"]["job_id"], state.jobs[0].id);
    assert_eq!(note["properties"]["status"], "WAITING_USER");
}

async fn join_stack(tasks: StackTasks) {
    tokio::time::timeout(Duration::from_secs(2), tasks.channel)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tasks.runtime.await.unwrap();
}

async fn wait_for_value<T, F, Fut>(mut read: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    tokio::time::timeout(ROUND_TRIP_TIMEOUT, async {
        loop {
            if let Some(value) = read().await {
                return value;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}

async fn wait_until<F, Fut>(mut predicate: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    tokio::time::timeout(ROUND_TRIP_TIMEOUT, async {
        loop {
            if predicate().await {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

fn telegram_message(update_id: u64, message_id: i32, text: &str) -> serde_json::Value {
    serde_json::json!({
        "update_id": update_id,
        "message": {
            "message_id": message_id,
            "date": 1,
            "chat": {"id": 42, "type": "private", "first_name": "Owner"},
            "from": {"id": 42, "is_bot": false, "first_name": "Owner"},
            "text": text
        }
    })
}

const FEISHU_THREAD_ID: &str = "omt_topic";

async fn feishu_picker_button(
    api: &MockFeishuApi,
    offset: usize,
    method: &str,
    label: &str,
) -> serde_json::Value {
    wait_for_value(|| async {
        api.requests()
            .await
            .iter()
            .skip(offset)
            .filter(|r| r.method == method)
            .filter_map(|r| serde_json::from_str::<serde_json::Value>(&r.body).ok())
            .filter_map(|v| serde_json::from_str::<serde_json::Value>(v["content"].as_str()?).ok())
            .find_map(|card| {
                card["body"]["elements"]
                    .as_array()?
                    .iter()
                    .find(|element| {
                        element["tag"] == "button" && element["text"]["content"] == label
                    })
                    .cloned()
            })
    })
    .await
}

fn assert_feishu_topic_button(button: &serde_json::Value, destination: &str) {
    let behavior = &button["behaviors"][0];
    assert_eq!(behavior["type"], "open_url");
    let url = reqwest::Url::parse(behavior["default_url"].as_str().unwrap()).unwrap();
    assert_eq!(url.host_str(), Some("applink.feishu.cn"));
    assert_eq!(url.path(), "/client/thread/open");
    assert!(
        url.query_pairs()
            .any(|(key, value)| key == "open_thread_id" && value == destination)
    );
    assert!(
        url.query_pairs()
            .any(|(key, value)| key == "open_chat_id" && value == "oc_mock_chat")
    );
}

async fn select_feishu_topic(api: &MockFeishuApi, timestamp: &str) -> String {
    let button = feishu_picker_button(api, 0, "POST", "Create topic").await;
    let token = button["behaviors"][0]["value"]["token"].as_str().unwrap();
    let picker = wait_for_value(|| async {
        api.requests().await.into_iter().find_map(|request| {
            request
                .sent_message_id
                .filter(|_| request.body.contains("Create topic"))
        })
    })
    .await;
    api.push_event(serde_json::json!({"schema":"2.0","header":{"event_id":"create_topic","event_type":"card.action.trigger","app_id":"mock-app","tenant_key":"tenant","create_time":timestamp},"event":{"operator":{"open_id":"ou_owner","user_id":"owner_user","tenant_key":"tenant"},"context":{"open_message_id":picker,"open_chat_id":"oc_mock_chat"},"action":{"tag":"button","name":"create","value":{"token":token}},"token":"verification-token","host":"feishu","delivery_type":"push"}})).await;
    let button = feishu_picker_button(api, 0, "PATCH", "Open topic").await;
    let requests = api.requests().await;
    let root = requests
        .iter()
        .find_map(|request| {
            request
                .sent_message_id
                .as_ref()
                .filter(|_| request.body.contains("Topic reference:"))
        })
        .unwrap();
    assert_feishu_topic_button(&button, root);
    assert!(api.requests().await.iter().any(|r| r.method == "PATCH"
        && r.target == format!("/open-apis/im/v1/messages/{picker}")
        && r.body.contains("Open topic")));
    root.clone()
}

async fn open_feishu_topic(api: &MockFeishuApi, timestamp: &str) -> String {
    api.push_event(feishu_message("picker", timestamp, "/sessions"))
        .await;
    select_feishu_topic(api, timestamp).await
}

fn feishu_group_sessions(id: &str, timestamp: &str) -> serde_json::Value {
    let mut event = feishu_message(id, timestamp, "@_user_1 /sessions");
    let message = &mut event["event"]["message"];
    message["chat_type"] = "group".into();
    message["mentions"] = serde_json::json!([{"key":"@_user_1", "id":{"open_id":"ou_mock_bot"}, "name":"Mock Bot","tenant_key":"tenant"}]);
    event
}

async fn open_feishu_group_topic(api: &MockFeishuApi, timestamp: &str) -> String {
    api.push_event(feishu_group_sessions("group-picker", timestamp))
        .await;
    let root = select_feishu_topic(api, timestamp).await;
    let picker_request_count = api.requests().await.len();
    api.set_message(
        &root,
        serde_json::json!({
            "message_id": root,
            "chat_id": "oc_mock_chat",
            "msg_type": "interactive",
            "thread_id": FEISHU_THREAD_ID,
        }),
    )
    .await;
    api.set_message(
        "om_latest_reply",
        serde_json::json!({
            "message_id": "om_latest_reply",
            "root_id": root,
            "chat_id": "oc_mock_chat",
            "msg_type": "text",
            "thread_id": FEISHU_THREAD_ID,
            "create_time": timestamp,
            "thread_message_position": "17",
        }),
    )
    .await;
    api.push_event(feishu_group_sessions("reopen-picker", timestamp))
        .await;
    let button = feishu_picker_button(api, picker_request_count, "POST", "Open topic").await;
    assert_feishu_topic_button(&button, FEISHU_THREAD_ID);
    let link = button["behaviors"][0]["default_url"].as_str().unwrap();
    assert!(
        reqwest::Url::parse(link)
            .unwrap()
            .query_pairs()
            .any(|(key, value)| key == "thread_position" && value == "17"),
        "expected the latest reply's position in the topic link, got {link}"
    );
    let navigation_requests = api.requests().await;
    assert_eq!(
        navigation_requests
            .iter()
            .filter(|r| r.body.contains("Topic reference:"))
            .count(),
        1,
        "the picker should reuse the existing topic root"
    );
    assert!(
        navigation_requests
            .iter()
            .all(|r| !r.target.ends_with("/reply")),
        "opening a topic should not send a welcome card"
    );
    assert!(
        navigation_requests
            .iter()
            .all(|r| !r.body.contains("Session topic")),
        "opening a topic should not post the destination as a separate card"
    );
    root
}

fn topic_message(id: &str, timestamp: &str, text: &str, root: &str) -> serde_json::Value {
    let mut event = feishu_message(id, timestamp, text);
    event["event"]["message"]["root_id"] = root.into();
    event["event"]["message"]["thread_id"] = FEISHU_THREAD_ID.into();
    event
}

fn feishu_message(message_id: &str, timestamp: &str, text: &str) -> serde_json::Value {
    serde_json::json!({
        "schema": "2.0",
        "header": {
            "event_id": format!("ev_{message_id}"),
            "event_type": "im.message.receive_v1",
            "app_id": "mock-app",
            "tenant_key": "tenant",
            "create_time": timestamp
        },
        "event": {
            "sender": {
                "sender_id": {"open_id": "ou_owner", "user_id": "owner_user"},
                "sender_type": "user",
                "tenant_key": "tenant"
            },
            "message": {
                "message_id": message_id,
                "chat_id": "oc_mock_chat",
                "chat_type": "p2p",
                "message_type": "text",
                "content": serde_json::json!({"text": text}).to_string(),
                "create_time": timestamp
            }
        }
    })
}

#[path = "support/task_browse.rs"]
mod task_browse;

#[path = "support/slack_e2e.rs"]
mod slack_e2e;
#[path = "../../agentix-slack/tests/support/mod.rs"]
#[allow(dead_code)]
mod slack_support;

#[path = "support/topic_lifecycle.rs"]
mod topic_lifecycle;

// The SDK's unoptimized WebSocket endpoint/HTTP future has a deep poll chain.
// Give these full-stack fixtures a deterministic budget across nextest platforms
// without changing production task scheduling or allocating on message paths.
fn with_feishu_sdk_stack<F: std::future::Future<Output = ()>>(
    scenario: impl FnOnce() -> F + Send + 'static,
) {
    std::thread::Builder::new()
        .name("feishu-sdk-e2e".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(scenario());
        })
        .unwrap()
        .join()
        .unwrap();
}
