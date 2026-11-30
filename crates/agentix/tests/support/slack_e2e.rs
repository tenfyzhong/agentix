use super::{
    codex_support::{MockCodexAppServer, MockThread},
    join_stack, run_stack, slack_support, wait_for_value,
};
use agentix_codex::CodexClient;
use agentix_slack::SlackAdapter;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_tungstenite::WebSocketStream;
use tokio_util::sync::CancellationToken;

async fn deliver(socket: &mut WebSocketStream<TcpStream>, event: Value) {
    let id = event["envelope_id"].clone();
    socket.send(event.to_string().into()).await.unwrap();
    let ack = timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&ack).unwrap()["envelope_id"],
        id
    );
}

fn message(channel: &str, id: &str, text: &str) -> Value {
    json!({"type":"events_api","envelope_id":id,"payload":{"team_id":"T1","event":{"type":"message","channel":channel,"user":"U1","ts":format!("{id}.000001"),"text":text}}})
}

async fn next_request(
    server: &mut slack_support::Server,
    predicate: impl Fn(&slack_support::Request) -> bool,
) -> slack_support::Request {
    timeout(Duration::from_secs(10), async {
        loop {
            let request = server.requests.recv().await.unwrap();
            if predicate(&request) {
                return request;
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn slack_socket_engine_codex_streaming_and_approval() {
    slack_round_trip("D1").await;
}

#[tokio::test]
async fn slack_group_topic_accepts_owner_reply_without_mention() {
    slack_round_trip("C1").await;
}

async fn slack_round_trip(chat: &str) {
    let codex = MockCodexAppServer::start();
    codex
        .add_thread(MockThread::new(
            "thr_slack_e2e",
            "Slack integration",
            "/work/slack",
        ))
        .await;
    let client = Arc::new(CodexClient::connect(codex.endpoint()).await.unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let counter = AtomicUsize::new(100);
    let approval_message = Arc::new(std::sync::Mutex::new(None));
    let captured = approval_message.clone();
    let messages = Arc::new(std::sync::Mutex::new(Vec::new()));
    let posted = messages.clone();
    let mut server = slack_support::Server::new(move |request| {
        if request.path == "/api/chat.postMessage" {
            posted.lock().unwrap().push(request.body.clone());
        }
        let body = match request.path.as_str() {
            path if path.starts_with("/api/chat.getPermalink?") => permalink_response(path),
            "/api/auth.test" => json!({"ok":true,"team_id":"T1","user_id":"BOT"}),
            "/api/apps.connections.open" => json!({"ok":true,"url":ws_url}),
            _ => {
                let ts = format!("{}.000001", counter.fetch_add(1, Ordering::SeqCst));
                if request.path == "/api/chat.postMessage"
                    && request.body.to_string().contains("cargo test")
                {
                    *captured.lock().unwrap() = Some(ts.clone());
                }
                json!({"ok":true,"ts":ts})
            }
        };
        (200, vec![], body)
    })
    .await;
    let channel = Arc::new(
        SlackAdapter::with_client(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            server.url.parse().unwrap(),
            "bot-token",
            "app-token",
            vec!["U1".into()],
        )
        .unwrap(),
    );
    let shutdown = CancellationToken::new();
    let tasks = run_stack(client, channel, shutdown.clone()).await;
    let (stream, _) = timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    let root = open_topic(chat, &mut socket, &mut server, &messages).await;
    assert_scoped_commands(chat, &root, &mut socket, &mut server).await;
    let mut input = message(chat, "2", "run the integration");
    input["payload"]["event"]["thread_ts"] = root.clone();
    deliver(&mut socket, input).await;
    let turn = wait_for_value(|| codex.latest_turn_id("thr_slack_e2e")).await;
    let approval = codex
        .request_command_approval("thr_slack_e2e", &turn, "item_slack", "cargo test")
        .await;
    let request = next_request(&mut server, |request| {
        request.body.to_string().contains("cargo test")
            && request.body["blocks"]
                .as_array()
                .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "actions"))
    })
    .await;
    let button = request.body["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|block| block["type"] == "actions")
        .unwrap()["elements"][0]
        .clone();
    deliver(&mut socket,json!({"type":"interactive","envelope_id":"approval","payload":{"type":"block_actions","team":{"id":"T1"},"user":{"id":"U1"},"channel":{"id":chat},"message":{"thread_ts":root,"ts":approval_message.lock().unwrap().clone().unwrap()},"actions":[button]}})).await;
    let answer = timeout(Duration::from_secs(5), approval)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer["decision"], "accept");
    codex
        .complete_turn("thr_slack_e2e", &turn, "slack integration answer")
        .await;
    let response = next_request(&mut server, |request| {
        request.path == "/api/chat.update"
            && request
                .body
                .to_string()
                .contains("slack integration answer")
    })
    .await;
    assert_eq!(response.body["channel"], chat);
    assert_eq!(response.authorization, "Bearer bot-token");
    shutdown.cancel();
    join_stack(tasks).await;
}

async fn assert_scoped_commands(
    chat: &str,
    root: &Value,
    socket: &mut WebSocketStream<TcpStream>,
    server: &mut slack_support::Server,
) {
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
        let text = if in_topic {
            command.to_owned()
        } else {
            format!("<@BOT> {command}")
        };
        let mut input = message(chat, &(index + 10).to_string(), &text);
        if in_topic {
            input["payload"]["event"]["thread_ts"] = root.clone();
        }
        deliver(socket, input).await;
        let response =
            next_request(server, |request| request.path == "/api/chat.postMessage").await;
        assert!(
            response.body.to_string().contains("Invalid command"),
            "{command} in_topic={in_topic}: {}",
            response.body
        );
        assert_eq!(
            response.body.get("thread_ts"),
            in_topic.then_some(root),
            "{command} in_topic={in_topic}"
        );
    }
}

fn permalink_response(path: &str) -> Value {
    let url = reqwest::Url::parse(&format!("https://test.invalid{path}")).unwrap();
    let channel = url
        .query_pairs()
        .find(|(key, _)| key == "channel")
        .unwrap()
        .1;
    let root = url
        .query_pairs()
        .find(|(key, _)| key == "message_ts")
        .unwrap()
        .1;
    let compact_ts = root.replace('.', "");
    json!({"ok":true, "permalink":format!("https://test.slack.com/archives/{channel}/p{compact_ts}")})
}

async fn open_topic(
    chat: &str,
    socket: &mut WebSocketStream<TcpStream>,
    server: &mut slack_support::Server,
    messages: &std::sync::Mutex<Vec<Value>>,
) -> Value {
    deliver(socket, message(chat, "1", "<@BOT> /sessions")).await;
    let picker = next_request(server, |req| req.body.to_string().contains("Create topic")).await;
    let button = picker_button(&picker.body);
    assert_eq!(button["text"]["text"], "Create topic");
    deliver(socket,json!({"type":"interactive","envelope_id":"create","payload":{"type":"block_actions","team":{"id":"T1"},"user":{"id":"U1"},"channel":{"id":chat},"message":{"ts":"100.000001"},"actions":[button]}})).await;
    let ready = next_request(server, |req| {
        req.path == "/api/chat.update" && req.body.to_string().contains("Open topic")
    })
    .await;
    assert_eq!(
        ready.body["ts"], "100.000001",
        "creation should edit the original picker"
    );
    let root = topic_button_root(chat, picker_button(&ready.body));
    deliver(socket, message(chat, "3", "<@BOT> /sessions")).await;
    let picker = next_request(server, |r| {
        r.path == "/api/chat.postMessage" && r.body.to_string().contains("Open topic")
    })
    .await;
    assert_eq!(topic_button_root(chat, picker_button(&picker.body)), root);
    {
        let messages = messages.lock().unwrap();
        let roots: Vec<_> = messages
            .iter()
            .filter(|message| message.to_string().contains("Topic reference:"))
            .collect();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0]["blocks"][0]["text"]["text"], "Slack integration");
        assert!(
            messages
                .iter()
                .all(|message| message.get("thread_ts").is_none()),
            "opening a topic should not send a welcome card"
        );
        assert!(
            messages
                .iter()
                .all(|message| !message.to_string().contains("Session topic")),
            "opening a topic should not post the destination as a separate card"
        );
    }
    root
}

fn picker_button(picker: &Value) -> &Value {
    picker["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|block| {
            block
                .get("accessory")
                .or_else(|| block.get("elements").and_then(|items| items.get(0)))
                .filter(|value| value["type"] == "button")
        })
        .unwrap()
}

fn topic_button_root(chat: &str, button: &Value) -> Value {
    assert_eq!(button["text"]["text"], "Open topic");
    assert!(button.get("value").is_none());
    let url = reqwest::Url::parse(button["url"].as_str().unwrap()).unwrap();
    assert_eq!(url.host_str(), Some("test.slack.com"));
    let root = url
        .query_pairs()
        .find(|(key, _)| key == "thread_ts")
        .unwrap()
        .1;
    assert_eq!(
        url.path(),
        format!("/archives/{chat}/p{}", root.replace('.', ""))
    );
    assert!(
        url.query_pairs()
            .any(|(key, value)| key == "cid" && value == chat)
    );
    json!(root)
}
