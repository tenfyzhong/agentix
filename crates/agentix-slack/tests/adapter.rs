mod support;
use agentix_domain::{
    ActionButton, ActionStyle, ChannelAdapter, ChannelKind, ConversationRef, OutboundView,
};
use agentix_slack::SlackAdapter;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use support::Server;
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use tokio_util::sync::CancellationToken;

fn adapter(server: &Server) -> SlackAdapter {
    SlackAdapter::with_client(
        reqwest::Client::builder().no_proxy().build().unwrap(),
        server.url.parse().unwrap(),
        "xoxb-test",
        "xapp-test",
        vec!["U1".into()],
    )
    .unwrap()
}

#[tokio::test]
async fn issue_controls_send_opaque_tokens_through_the_slack_adapter() {
    let mut server = Server::new(|_| (200, vec![], json!({"ok":true,"ts":"3.000001"}))).await;
    let adapter = adapter(&server);
    let mut view = OutboundView::text(
        "Login Issue",
        "Requirement: passkey login\nAcceptance criteria: users can log in\nIssue remains Active",
    );
    for (n, label) in [
        "Start",
        "Continue",
        "Open Issue",
        "Edit requirement",
        "Milestone",
        "Submit",
        "Accept",
        "Reject",
        "Cancel",
    ]
    .iter()
    .enumerate()
    {
        view.actions.push(ActionButton {
            url: None,
            label: (*label).into(),
            token: format!("issue-token-{n}"),
            style: if *label == "Cancel" {
                ActionStyle::Danger
            } else {
                ActionStyle::Primary
            },
            disabled: false,
        });
    }
    adapter
        .send_sectioned(
            &ConversationRef::new(ChannelKind::Slack, "T1:C1:1.000001"),
            &view,
        )
        .await
        .unwrap();
    let request = server.requests.recv().await.unwrap();
    assert_eq!(request.body["thread_ts"], "1.000001");
    let tokens = request.body["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["type"] == "actions")
        .flat_map(|b| b["elements"].as_array().unwrap())
        .map(|b| b["value"].as_str().unwrap())
        .collect::<Vec<_>>();
    for n in 0..9 {
        assert!(tokens.contains(&format!("issue-token-{n}").as_str()));
    }
    assert!(
        request.body["text"]
            .as_str()
            .unwrap()
            .contains("Acceptance criteria")
    );
}

#[tokio::test]
async fn send_update_and_disable_use_bot_token_and_preserve_thread() {
    let mut server = Server::new(|_| (200, vec![], json!({"ok":true,"ts":"3.000001"}))).await;
    let adapter = adapter(&server);
    let conversation = ConversationRef::new(ChannelKind::Slack, "T1:C1:1.000001");
    let mut view = OutboundView::text("Title", "Body");
    view.actions.push(ActionButton {
        url: None,
        disabled: false,
        label: "Go".into(),
        token: "token".into(),
        style: ActionStyle::Primary,
    });
    let message = adapter.send(&conversation, &view).await.unwrap();
    let request = server.requests.recv().await.unwrap();
    assert_eq!(request.path, "/api/chat.postMessage");
    assert_eq!(request.authorization, "Bearer xoxb-test");
    assert_eq!(request.body["channel"], "C1");
    assert_eq!(request.body["thread_ts"], "1.000001");
    view.body = "Updated".into();
    adapter
        .update(&conversation, &message, &view)
        .await
        .unwrap();
    let request = server.requests.recv().await.unwrap();
    assert_eq!(request.path, "/api/chat.update");
    assert_eq!(request.body["ts"], "3.000001");
    adapter.disable_actions(&message).await.unwrap();
    let request = server.requests.recv().await.unwrap();
    assert_eq!(request.path, "/api/chat.update");
    assert!(
        !request.body["blocks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["type"] == "actions")
    );
    assert!(request.body["text"].as_str().unwrap().contains("Updated"));
    let wrong = ConversationRef::new(ChannelKind::Slack, "T1:C2");
    assert!(adapter.update(&wrong, &message, &view).await.is_err());
}

#[tokio::test]
async fn retries_rate_limits_but_reports_api_rejections_without_tokens() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let server = Server::new(move |_| {
        if count.fetch_add(1, Ordering::SeqCst) == 0 {
            (
                429,
                vec![("Retry-After".into(), "0".into())],
                json!({"ok":false,"error":"ratelimited"}),
            )
        } else {
            (200, vec![], json!({"ok":true,"ts":"1.1"}))
        }
    })
    .await;
    let adapter = adapter(&server);
    adapter
        .send(
            &ConversationRef::new(ChannelKind::Slack, "T1:D1"),
            &OutboundView::text("a", "b"),
        )
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    let server = Server::new(|_| (200, vec![], json!({"ok":false,"error":"invalid_auth"}))).await;
    let error = crate::adapter(&server)
        .send(
            &ConversationRef::new(ChannelKind::Slack, "T1:D1"),
            &OutboundView::text("a", "b"),
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("invalid_auth"));
    assert!(!error.contains("xoxb"));
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // Exercise ACKs, native commands, and reconnect in one socket lifecycle.
async fn socket_mode_authenticates_acks_delivers_and_reconnects() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let mut server = Server::new(move |request| {
        (
            200,
            vec![],
            match request.path.as_str() {
                "/api/auth.test" => json!({"ok":true,"user_id":"BOT","team_id":"T1"}),
                "/api/apps.connections.open" => json!({"ok":true,"url":ws_url}),
                _ => panic!("unexpected request"),
            },
        )
    })
    .await;
    let adapter = adapter(&server);
    let (tx, mut rx) = mpsc::channel(8);
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let run = tokio::spawn(async move { adapter.run(tx, stop).await });
    let (stream, _) = timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    socket.send(json!({"type":"events_api","envelope_id":"env","payload":{"team_id":"T1","event":{"type":"message","channel":"D1","channel_type":"im","user":"U1","text":"/sessions","ts":"1.000001"}}}).to_string().into()).await.unwrap();
    let ack = timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&ack).unwrap()["envelope_id"],
        "env"
    );
    assert_eq!(
        timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
            .owner_id,
        "U1"
    );
    assert_eq!(
        server.requests.recv().await.unwrap().authorization,
        "Bearer xoxb-test"
    );
    assert_eq!(
        server.requests.recv().await.unwrap().authorization,
        "Bearer xapp-test"
    );
    socket
        .send(
            json!({"type":"slash_commands","envelope_id":"native-sessions",
        "payload":{"team_id":"T1","user_id":"U1","channel_id":"D1",
            "command":"/sessions","text":""}})
            .to_string()
            .into(),
        )
        .await
        .unwrap();
    let ack = timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&ack).unwrap()["envelope_id"],
        "native-sessions"
    );
    let input = timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        input.payload,
        agentix_domain::InboundPayload::Text("/sessions".into())
    );
    socket
        .send(
            json!({"type":"disconnect","reason":"refresh_requested"})
                .to_string()
                .into(),
        )
        .await
        .unwrap();
    let (stream, _) = timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    // Fill the engine-facing queue without draining it. ACKs must stay responsive.
    for index in 0..24 {
        socket.send(json!({"type":"events_api","envelope_id":format!("backpressure-{index}"),"payload":{"team_id":"T1","event":{"type":"message","channel":"D1","user":"U1","text":"hello","ts":format!("{index}.000002")}}}).to_string().into()).await.unwrap();
        timeout(Duration::from_secs(2), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
    shutdown.cancel();
    timeout(Duration::from_secs(2), run)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

struct Claimer(AtomicUsize);
#[async_trait::async_trait]
impl agentix_slack::SlackOwnerClaimer for Claimer {
    async fn claim(&self, code: &str, owner: &str) -> Result<bool, String> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(code == "VALID" && owner == "U1")
    }
}

#[tokio::test]
async fn owner_bootstrap_accepts_only_private_claim_and_enables_owner_once() {
    check_owner_bootstrap(false).await;
}

#[tokio::test]
async fn native_claim_bootstrap_accepts_code_and_enables_owner_once() {
    check_owner_bootstrap(true).await;
}

async fn check_owner_bootstrap(native: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let server = Server::new(move |request| {
        (
            200,
            vec![],
            match request.path.as_str() {
                "/api/auth.test" => json!({"ok":true,"user_id":"BOT","team_id":"T1"}),
                "/api/apps.connections.open" => json!({"ok":true,"url":ws_url}),
                _ => json!({"ok":true,"ts":"5.1"}),
            },
        )
    })
    .await;
    let claimer = Arc::new(Claimer(AtomicUsize::new(0)));
    let adapter = SlackAdapter::with_client(
        reqwest::Client::builder().no_proxy().build().unwrap(),
        server.url.parse().unwrap(),
        "bot",
        "app",
        vec![],
    )
    .unwrap()
    .with_owner_claimer(claimer.clone());
    let (tx, mut rx) = mpsc::channel(8);
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let run = tokio::spawn(async move { adapter.run(tx, stop).await });
    let (stream, _) = timeout(Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
    for (index, channel, text) in [
        (0, "C1", "<@BOT> /claim VALID"),
        (1, "D1", "/claim WRONG"),
        (2, "D1", "/claim VALID"),
        (3, "D1", "/claim VALID"),
        (4, "D1", "/sessions"),
    ] {
        let event = if index == 2 || index == 3 {
            json!({"type":"slash_commands","envelope_id":index.to_string(),"payload":{"team_id":"T1","user_id":"U1","channel_id":channel,"command":if native {"/claim"} else {"/agentix"},"text":if native {text.strip_prefix("/claim ").unwrap()} else {text}}})
        } else {
            json!({"type":"events_api","envelope_id":index.to_string(),"payload":{"team_id":"T1","event":{"type":"message","channel":channel,"user":"U1","text":text,"ts":format!("{index}.000001")}}})
        };
        socket.send(event.to_string().into()).await.unwrap();
        timeout(Duration::from_secs(2), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
    let input = timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        input.payload,
        agentix_domain::InboundPayload::Text("/sessions".into())
    );
    assert_eq!(claimer.0.load(Ordering::SeqCst), 2);
    shutdown.cancel();
    run.await.unwrap().unwrap();
}

#[tokio::test]
async fn command_menu_reuses_one_message_and_skips_unchanged_updates() {
    use agentix_domain::{ChannelCommand, CommandMenu};
    let mut server = Server::new(|_| (200, vec![], json!({"ok":true,"ts":"1.000001"}))).await;
    let adapter = adapter(&server);
    let conversation = ConversationRef::new(ChannelKind::Slack, "T1:D1");
    let menu = CommandMenu::new(vec![ChannelCommand::new("sessions", "List sessions")]);
    adapter
        .sync_command_menu(&conversation, &menu)
        .await
        .unwrap();
    assert!(server.requests.try_recv().is_err());
    adapter
        .set_command_menu(&conversation, &menu)
        .await
        .unwrap();
    assert_eq!(
        server.requests.recv().await.unwrap().path,
        "/api/chat.postMessage"
    );
    adapter
        .set_command_menu(&conversation, &menu)
        .await
        .unwrap();
    assert!(server.requests.try_recv().is_err());
    let menu = CommandMenu::new(vec![ChannelCommand::new("cancel", "Stop")]);
    adapter
        .set_command_menu(&conversation, &menu)
        .await
        .unwrap();
    let request = server.requests.recv().await.unwrap();
    assert_eq!(request.path, "/api/chat.update");
    assert_eq!(request.body["ts"], "1.000001");
    assert!(
        request.body["text"]
            .as_str()
            .unwrap()
            .contains("/agentix /cancel")
    );
}

#[tokio::test]
async fn posts_share_channel_budget_across_threads_without_blocking_other_channels() {
    let server = Server::new(|_| (200, vec![], json!({"ok":true,"ts":"1.000001"}))).await;
    let adapter = adapter(&server);
    let first = ConversationRef::new(ChannelKind::Slack, "T1:C1:1.000001");
    let sibling = ConversationRef::new(ChannelKind::Slack, "T1:C1:2.000001");
    let other = ConversationRef::new(ChannelKind::Slack, "T1:C2");
    let view = OutboundView::text("Title", "Body");
    adapter.send(&first, &view).await.unwrap();
    assert!(
        timeout(Duration::from_millis(150), adapter.send(&sibling, &view))
            .await
            .is_err()
    );
    timeout(Duration::from_millis(500), adapter.send(&other, &view))
        .await
        .unwrap()
        .unwrap();
    // Cancellation of the waiting sibling must not erase the first send's budget.
    assert!(
        timeout(Duration::from_millis(150), adapter.send(&first, &view))
            .await
            .is_err()
    );
    timeout(Duration::from_secs(2), adapter.send(&sibling, &view))
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn cancelled_retry_preserves_method_cooldown_for_other_conversations() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let server = Server::new(move |_| {
        if count.fetch_add(1, Ordering::SeqCst) == 0 {
            (
                429,
                vec![("Retry-After".into(), "1".into())],
                json!({"ok":false}),
            )
        } else {
            (200, vec![], json!({"ok":true,"ts":"1.000001"}))
        }
    })
    .await;
    let adapter = adapter(&server);
    let view = OutboundView::text("Title", "Body");
    let first = ConversationRef::new(ChannelKind::Slack, "T1:C1");
    assert!(
        timeout(Duration::from_millis(100), adapter.send(&first, &view))
            .await
            .is_err()
    );
    assert!(
        timeout(
            Duration::from_millis(100),
            adapter.send(&ConversationRef::new(ChannelKind::Slack, "T1:C2"), &view)
        )
        .await
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn cooldown_started_during_post_pacing_is_rechecked_before_sending() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let server = Server::new(move |request| {
        count.fetch_add(1, Ordering::SeqCst);
        if request.body["channel"] == "C2" {
            (
                429,
                vec![("Retry-After".into(), "2".into())],
                json!({"ok":false}),
            )
        } else {
            (200, vec![], json!({"ok":true,"ts":"1.1"}))
        }
    })
    .await;
    let adapter = adapter(&server);
    let view = OutboundView::text("Title", "Body");
    let first = ConversationRef::new(ChannelKind::Slack, "T1:C1");
    adapter.send(&first, &view).await.unwrap();
    let pending = tokio::spawn({
        let adapter = adapter.clone();
        let view = view.clone();
        async move { adapter.send(&first, &view).await }
    });
    tokio::task::yield_now().await;
    assert!(
        timeout(
            Duration::from_millis(100),
            adapter.send(&ConversationRef::new(ChannelKind::Slack, "T1:C2"), &view)
        )
        .await
        .is_err()
    );
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(
        !pending.is_finished(),
        "a newer method cooldown must override an older channel wait"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    pending.abort();
    let _ = pending.await;
}

#[tokio::test]
#[allow(clippy::result_large_err)] // The tungstenite handshake callback fixes the error type.
async fn socket_upgrade_uses_the_supplied_http_proxy() {
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
    let server = Server::new(|request| {
        (
            200,
            vec![],
            match request.path.as_str() {
                "/api/auth.test" => json!({"ok":true,"team_id":"T1","user_id":"BOT"}),
                "/api/apps.connections.open" => json!({"ok":true,"url":"ws://127.0.0.1:1/socket"}),
                _ => panic!("unexpected request"),
            },
        )
    })
    .await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(reqwest::Proxy::custom(move |url| {
            (url.port() == Some(1)).then(|| proxy_url.clone())
        }))
        .build()
        .unwrap();
    let adapter = SlackAdapter::with_client(
        client,
        server.url.parse().unwrap(),
        "bot",
        "app",
        vec!["U1".into()],
    )
    .unwrap();
    let shutdown = CancellationToken::new();
    let stop = shutdown.clone();
    let (tx, mut rx) = mpsc::channel(8);
    let run = tokio::spawn(async move { adapter.run(tx, stop).await });
    let (stream, _) = timeout(Duration::from_secs(5), proxy.accept())
        .await
        .unwrap()
        .unwrap();
    let mut socket = tokio_tungstenite::accept_hdr_async(
        stream,
        |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
            assert_eq!(request.uri().to_string(), "http://127.0.0.1:1/socket");
            assert!(request.headers().get("authorization").is_none());
            Ok(response)
        },
    )
    .await
    .unwrap();
    socket.send(json!({"type":"events_api","envelope_id":"proxy","payload":{"team_id":"T1","event":{"type":"message","channel":"D1","user":"U1","text":"hello","ts":"1.1"}}}).to_string().into()).await.unwrap();
    timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .unwrap()
            .owner_id,
        "U1"
    );
    shutdown.cancel();
    run.await.unwrap().unwrap();
}

#[tokio::test]
async fn identity_uses_authenticated_workspace_and_bot_user() {
    let server = Server::new(|_| {
        (
            200,
            vec![],
            json!({"ok":true,"team_id":"T1","user_id":"BOT1"}),
        )
    })
    .await;
    assert_eq!(
        adapter(&server).identity().await.unwrap().as_deref(),
        Some("T1:BOT1")
    );
    let invalid = Server::new(|_| (200, vec![], json!({"ok":true}))).await;
    assert!(adapter(&invalid).identity().await.is_err());
}

#[tokio::test]
async fn reload_preflight_checks_the_app_token() {
    let mut server = support::Server::new(|request| {
        if request.path.ends_with("auth.test") {
            (
                200,
                vec![],
                serde_json::json!({"ok":true,"team_id":"T","user_id":"U"}),
            )
        } else {
            (
                200,
                vec![],
                serde_json::json!({"ok":false,"error":"invalid_auth"}),
            )
        }
    })
    .await;
    let adapter = agentix_slack::SlackAdapter::with_client(
        reqwest::Client::new(),
        server.url.parse().unwrap(),
        "bot",
        "bad-app",
        vec![],
    )
    .unwrap();
    assert!(adapter.prepare_connection().await.is_err());
    assert!(
        server
            .requests
            .recv()
            .await
            .unwrap()
            .path
            .ends_with("auth.test")
    );
    let socket = server.requests.recv().await.unwrap();
    assert!(socket.path.ends_with("apps.connections.open"));
    assert_eq!(socket.authorization, "Bearer bad-app");
}

#[tokio::test]
async fn delivery_attempt_allows_slack_retry_after_longer_than_wire_budget() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let server = Server::new(move |_| {
        if count.fetch_add(1, Ordering::SeqCst) == 0 {
            (
                429,
                vec![("Retry-After".into(), "6".into())],
                json!({"ok":false,"error":"ratelimited"}),
            )
        } else {
            (200, vec![], json!({"ok":true,"ts":"1.1"}))
        }
    })
    .await;
    let adapter = adapter(&server);
    agentix_domain::DeliveryAttempt::default()
        .run(adapter.send(
            &ConversationRef::new(ChannelKind::Slack, "T1:D1"),
            &OutboundView::text("a", "b"),
        ))
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn malformed_success_response_is_not_a_definite_rejection() {
    let server = Server::new(|_| (200, vec![], json!({}))).await;
    let error = adapter(&server)
        .send(
            &ConversationRef::new(ChannelKind::Slack, "T1:D1"),
            &OutboundView::text("a", "b"),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, agentix_domain::ChannelError::Transport(_)));
}

#[tokio::test]
async fn topic_permalink_uses_the_root_timestamp_for_lookup_and_navigation() {
    let mut server = Server::new(|_| {
        (
            200,
            vec![],
            json!({"ok":true, "permalink":"https://workspace.slack.com/archives/C1/p1000001"}),
        )
    })
    .await;
    let link = adapter(&server)
        .topic_link(&ConversationRef::new(ChannelKind::Slack, "T1:C1:1.000001"))
        .await
        .unwrap();
    assert_eq!(
        link.as_deref(),
        Some("https://workspace.slack.com/archives/C1/p1000001?thread_ts=1.000001&cid=C1")
    );
    let request = server.requests.recv().await.unwrap();
    assert!(request.path.starts_with("/api/chat.getPermalink?"));
    assert!(request.path.contains("channel=C1"));
    assert!(request.path.contains("message_ts=1.000001"));
    assert!(request.body.is_null());
}

#[tokio::test]
async fn topic_title_comparison_matches_the_visible_slack_header() {
    let server = Server::new(|_| unreachable!("comparing titles does not call Slack")).await;
    let adapter = adapter(&server);
    let short = "Codex · 01a22c4a · Current title";
    assert!(adapter.topic_root_title_matches(short, short));
    assert!(!adapter.topic_root_title_matches("Codex · 01a22c4a", short));

    let title = format!("Codex · 01a22c4a · {}字", "话".repeat(150));
    let view = OutboundView::text(&title, "Session resumed");
    let payload = agentix_slack::render_view(&view).unwrap();
    let header = payload["blocks"][0]["text"]["text"].as_str().unwrap();
    assert_eq!(header.chars().count(), 150);
    assert!(adapter.topic_root_title_matches(header, &title));

    let stale_header = format!("{}异", header.chars().take(149).collect::<String>());
    assert!(!adapter.topic_root_title_matches(&stale_header, &title));
    let incomplete_header = header.chars().take(149).collect::<String>();
    assert!(!adapter.topic_root_title_matches(&incomplete_header, &title));
}

#[tokio::test]
async fn legacy_topic_lookup_checks_timestamp_author_and_message_kind() {
    const ROOT: &str = "1.000001";
    const BODY: &str = "Session thr_a · Reply in this topic to continue.

Topic reference: 55cd0f00-dbe4-4ae4-8323-65b26b1f10f9";
    for (timestamp, user, bot, body, expected) in [
        (ROOT, Some("BOT"), Some("B1"), BODY, true),
        (ROOT, None, Some("B1"), "Session exited", true),
        (
            ROOT,
            Some("BOT"),
            None,
            "Session a&<>b

Topic reference: 55cd0f00-dbe4-4ae4-8323-65b26b1f10f9",
            true,
        ),
        (ROOT, Some("U1"), None, BODY, false),
        (ROOT, Some("BOT"), Some("B2"), BODY, false),
        (ROOT, Some("BOT"), Some("B1"), "Turn completed", false),
        ("0.000001", Some("BOT"), Some("B1"), BODY, false),
    ] {
        let mut server = Server::new(move |request| {
            let result = if request.path == "/api/auth.test" {
                json!({"ok":true,"user_id":"BOT","bot_id":"B1","team_id":"T1"})
            } else if request.path.starts_with("/api/conversations.history?") {
                let view = OutboundView::text("Preview & context", body);
                let mut message = agentix_slack::render_view(&view).unwrap();
                message["ts"] = json!(timestamp);
                message["user"] = json!(user);
                message["bot_id"] = json!(bot);
                json!({"ok":true,"messages":[message]})
            } else {
                panic!("unexpected request {}", request.path);
            };
            (200, vec![], result)
        })
        .await;
        let result = adapter(&server)
            .existing_topic_root(&ConversationRef::new(ChannelKind::Slack, "T1:C1"), ROOT)
            .await
            .unwrap();
        assert_eq!(
            result,
            expected.then(|| OutboundView::text("Preview & context", body))
        );
        let first = server.requests.recv().await.unwrap();
        let second = server.requests.recv().await.unwrap();
        let history = [first, second]
            .into_iter()
            .find(|request| request.path.starts_with("/api/conversations.history?"))
            .unwrap();
        assert_eq!(history.authorization, "Bearer xoxb-test");
        assert!(history.path.contains("channel=C1"));
        assert!(history.path.contains("latest=1.000001"));
        assert!(history.path.contains("inclusive=true"));
        assert!(history.path.contains("limit=1"));
    }
}

#[tokio::test]
async fn lifecycle_contact_is_a_saved_dm_for_a_configured_owner() {
    let server = Server::new(|_| (200, vec![], json!({}))).await;
    let channel = adapter(&server);
    for (address, owner, expected) in [
        ("T1:D1", Some("U1"), true),
        ("T1:D1", Some("U2"), false),
        ("T1:D1", None, false),
        ("T1:D1:1.000001", Some("U1"), false),
        ("T1:C1", Some("U1"), false),
        ("T1:G1", Some("U1"), false),
        ("D1", Some("U1"), false),
    ] {
        let conversation = ConversationRef::new(ChannelKind::Slack, address);
        assert_eq!(
            channel.is_direct_chat(&conversation, owner).await.unwrap(),
            expected,
            "{address}"
        );
    }
}
