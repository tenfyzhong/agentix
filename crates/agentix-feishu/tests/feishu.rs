#[path = "feishu/capacity.rs"]
mod capacity;
mod support;

use std::sync::{Arc, Mutex};

use agentix_domain::{
    ActionButton, ActionStyle, ChannelAdapter, ChannelCommand, ChannelError, ChannelKind,
    CommandMenu, ConversationRef, MessageRef, OutboundView, ViewStatus,
};
use agentix_feishu::{
    FeishuAdapter, FeishuOwnerClaimer, FeishuPolicy, render_card, strip_bot_mentions,
};
use async_trait::async_trait;
use larksuite_oapi_sdk_rs::LarkClient;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use support::MockFeishuApi;

#[tokio::test]
async fn issue_controls_send_opaque_tokens_through_the_feishu_adapter() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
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
            &ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat"),
            &view,
        )
        .await
        .unwrap();
    let requests = server.requests().await;
    let request = requests
        .iter()
        .find(|r| r.target.starts_with("/open-apis/im/v1/messages?"))
        .unwrap();
    let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
    let content: serde_json::Value =
        serde_json::from_str(body["content"].as_str().unwrap()).unwrap();
    let serialized = content.to_string();
    for n in 0..9 {
        assert!(serialized.contains(&format!("issue-token-{n}")));
    }
    assert!(serialized.contains("Acceptance criteria"));
    assert!(!serialized.contains("issue_id"));
}

fn authorization_header(request: &support::CapturedRequest) -> &str {
    request
        .headers
        .lines()
        .find(|line| line.to_ascii_lowercase().starts_with("authorization:"))
        .expect("request must include an authorization header")
}

#[derive(Default)]
struct RecordingOwnerClaimer {
    claims: Mutex<Vec<(String, String)>>,
}

#[async_trait]
impl FeishuOwnerClaimer for RecordingOwnerClaimer {
    async fn claim(&self, code: &str, owner_open_id: &str) -> Result<bool, String> {
        self.claims
            .lock()
            .unwrap()
            .push((code.into(), owner_open_id.into()));
        Ok(true)
    }
}

#[test]
fn policy_accepts_only_owners_and_requires_group_mentions() {
    let policy = FeishuPolicy::new(["ou_owner"]);

    assert!(policy.accept("ou_owner", true, false));
    assert!(policy.accept("ou_owner", false, true));
    assert!(!policy.accept("ou_owner", false, false));
    assert!(!policy.accept("ou_stranger", true, true));
}

#[test]
fn card_uses_v2_shared_schema_and_opaque_callback_tokens() {
    let view = OutboundView {
        sections: Vec::new(),
        title: "Codex · 12345678".into(),
        subtitle: Some("Turn turn-7 · running".into()),
        body: "Compiling the workspace".into(),
        status: ViewStatus::Running,
        actions: vec![ActionButton {
            url: None,
            disabled: false,
            label: "Stop".into(),
            token: "opaque-token".into(),
            style: ActionStyle::Danger,
        }],
    };

    let card = render_card(&view).unwrap();
    let value = card.card().to_json().into_value();

    assert_eq!(value["schema"], "2.0");
    assert_eq!(value["config"]["update_multi"], true);
    assert_eq!(value["header"]["title"]["content"], "Codex · 12345678");
    assert_eq!(
        value["header"]["subtitle"]["content"],
        "Turn turn-7 · running"
    );
    assert_eq!(value["header"]["template"], "blue");
    assert_eq!(value["body"]["elements"][0]["tag"], "markdown");
    assert_eq!(value["body"]["elements"][1]["tag"], "button");
    assert_eq!(
        value["body"]["elements"][1]["behaviors"][0]["value"],
        serde_json::json!({"token": "opaque-token"})
    );
    assert!(value.to_string().contains("Compiling the workspace"));
}

#[test]
fn strips_feishu_bot_placeholders_before_forwarding_prompts() {
    assert_eq!(
        strip_bot_mentions("@_user_1 please run tests", ["@_user_1"]),
        "please run tests"
    );
}

#[tokio::test]
async fn feishu_send_and_update_use_the_mock_openapi() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let conversation = ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat");
    let initial = OutboundView {
        sections: Vec::new(),
        title: "Approval".into(),
        subtitle: Some("Waiting".into()),
        body: "Allow **cargo test**?".into(),
        status: ViewStatus::Waiting,
        actions: vec![ActionButton {
            url: None,
            disabled: false,
            label: "Allow once".into(),
            token: "opaque-token".into(),
            style: ActionStyle::Primary,
        }],
    };

    let message = adapter.send(&conversation, &initial).await.unwrap();
    assert_eq!(message.message_id, "om_mock_message");
    adapter.disable_actions(&message).await.unwrap();
    adapter
        .update(
            &conversation,
            &MessageRef::new(conversation.clone(), "om_mock_message"),
            &OutboundView::text("Approval", "Selected: Allow once"),
        )
        .await
        .unwrap();

    let requests = server.requests().await;
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[0].method, "POST");
    assert!(
        requests[0]
            .target
            .starts_with("/open-apis/auth/v3/tenant_access_token/internal")
    );
    assert_eq!(requests[1].method, "POST");
    assert!(
        requests[1]
            .target
            .starts_with("/open-apis/im/v1/messages?receive_id_type=chat_id")
    );
    assert!(
        requests[1]
            .headers
            .contains("authorization: Bearer mock-tenant-token-1")
    );
    let sent: serde_json::Value = serde_json::from_str(&requests[1].body).unwrap();
    assert_eq!(sent["receive_id"], "oc_mock_chat");
    assert_eq!(sent["msg_type"], "interactive");
    let sent_card: serde_json::Value =
        serde_json::from_str(sent["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        sent_card["body"]["elements"][1]["behaviors"][0]["value"]["token"],
        "opaque-token"
    );
    assert_eq!(requests[2].method, "PATCH");
    assert_eq!(
        requests[2].target,
        "/open-apis/im/v1/messages/om_mock_message"
    );
    let disabled: serde_json::Value = serde_json::from_str(&requests[2].body).unwrap();
    let disabled_card: serde_json::Value =
        serde_json::from_str(disabled["content"].as_str().unwrap()).unwrap();
    assert_eq!(disabled_card["body"]["elements"][1]["disabled"], true);
    assert_eq!(requests[3].method, "PATCH");
    assert_eq!(
        requests[3].target,
        "/open-apis/im/v1/messages/om_mock_message"
    );
    let updated: serde_json::Value = serde_json::from_str(&requests[3].body).unwrap();
    let updated_card: serde_json::Value =
        serde_json::from_str(updated["content"].as_str().unwrap()).unwrap();
    assert!(!updated_card.to_string().contains("opaque-token"));
}

#[tokio::test]
async fn feishu_command_menu_is_sent_once_and_updated_for_attached_sessions() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-menu-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let conversation = ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat");
    let detached = CommandMenu::new(vec![ChannelCommand::new(
        "sessions",
        "Browse running sessions",
    )]);
    let attached = CommandMenu::new(vec![
        ChannelCommand::new("sessions", "Browse running sessions"),
        ChannelCommand::new("status", "Show detailed session status").contextual(),
        ChannelCommand::new("stop", "Stop the active turn").contextual(),
    ]);

    adapter
        .sync_command_menu(&conversation, &attached)
        .await
        .unwrap();
    assert!(server.requests().await.is_empty());

    adapter
        .set_command_menu(&conversation, &detached)
        .await
        .unwrap();
    adapter
        .set_command_menu(&conversation, &attached)
        .await
        .unwrap();

    let requests = server.requests().await;
    let sent = requests
        .iter()
        .find(|request| request.method == "POST" && request.target.contains("/im/v1/messages?"))
        .unwrap();
    let sent_body: serde_json::Value = serde_json::from_str(&sent.body).unwrap();
    let sent_card: serde_json::Value =
        serde_json::from_str(sent_body["content"].as_str().unwrap()).unwrap();
    assert_eq!(sent_card["header"]["title"]["content"], "Agentix commands");
    assert_eq!(
        sent_card["body"]["elements"][1]["behaviors"][0]["value"],
        serde_json::json!({"command": "/sessions"})
    );

    let updated = requests
        .iter()
        .find(|request| request.method == "PATCH")
        .unwrap();
    assert_eq!(updated.target, "/open-apis/im/v1/messages/om_mock_message");
    let updated_body: serde_json::Value = serde_json::from_str(&updated.body).unwrap();
    let updated_card: serde_json::Value =
        serde_json::from_str(updated_body["content"].as_str().unwrap()).unwrap();
    assert_eq!(
        updated_card["body"]["elements"][2]["text"]["content"],
        "✌️ /status"
    );
    assert_eq!(
        updated_card["body"]["elements"][2]["behaviors"][0]["value"],
        serde_json::json!({"command": "/status"})
    );
    assert_eq!(
        updated_card["body"]["elements"].as_array().unwrap().len(),
        3
    );
}

#[tokio::test]
async fn feishu_mock_api_errors_are_definite_rejections() {
    let server = MockFeishuApi::start().await;
    server
        .fail_next("/open-apis/im/v1/messages", 230_001, "mock send failure")
        .await;
    let client = LarkClient::builder("mock-error-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);

    let error = adapter
        .send(
            &ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat"),
            &OutboundView::text("Failure", "Expected"),
        )
        .await
        .unwrap_err();

    assert!(
        matches!(error, ChannelError::Rejected(message) if message.contains("mock send failure"))
    );
    let requests = server.requests().await;
    assert_eq!(
        requests
            .iter()
            .filter(|request| request
                .target
                .starts_with("/open-apis/auth/v3/tenant_access_token/internal"))
            .count(),
        1,
        "non-token errors must not refresh the tenant token"
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
            .count(),
        1,
        "non-token errors must not retry the message"
    );
}

#[tokio::test]
async fn feishu_invalid_tenant_token_is_refreshed_and_the_request_is_retried_once() {
    let server = MockFeishuApi::start().await;
    server
        .fail_next(
            "/open-apis/im/v1/messages",
            99_991_663,
            "Invalid access token for authorization.",
        )
        .await;
    let client = LarkClient::builder("mock-refresh-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);

    let message = adapter
        .send(
            &ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat"),
            &OutboundView::text("Working", "Working 0s"),
        )
        .await
        .unwrap();

    assert_eq!(message.message_id, "om_mock_message");
    let requests = server.requests().await;
    assert_eq!(
        requests
            .iter()
            .filter(|request| request
                .target
                .starts_with("/open-apis/auth/v3/tenant_access_token/internal"))
            .count(),
        2
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
            .count(),
        2
    );
    let sends = requests
        .iter()
        .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
        .collect::<Vec<_>>();
    assert!(
        sends[0]
            .headers
            .contains("authorization: Bearer mock-tenant-token-1")
    );
    assert!(
        sends[1]
            .headers
            .contains("authorization: Bearer mock-tenant-token-2")
    );
    assert_eq!(server.successful_message_deliveries(), 1);
}

#[tokio::test]
async fn feishu_invalid_tenant_token_is_not_retried_more_than_once() {
    let server = MockFeishuApi::start().await;
    for _ in 0..2 {
        server
            .fail_next(
                "/open-apis/im/v1/messages",
                99_991_663,
                "Invalid access token for authorization.",
            )
            .await;
    }
    let client = LarkClient::builder("mock-refresh-limit-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);

    let error = adapter
        .send(
            &ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat"),
            &OutboundView::text("Working", "Working 0s"),
        )
        .await
        .unwrap_err();

    assert!(matches!(error, ChannelError::Rejected(message) if message.contains("99991663")));
    let requests = server.requests().await;
    assert_eq!(
        requests
            .iter()
            .filter(|request| request
                .target
                .starts_with("/open-apis/auth/v3/tenant_access_token/internal"))
            .count(),
        2
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
            .count(),
        2
    );
    let sends = requests
        .iter()
        .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
        .collect::<Vec<_>>();
    assert!(
        sends[0]
            .headers
            .contains("authorization: Bearer mock-tenant-token-1")
    );
    assert!(
        sends[1]
            .headers
            .contains("authorization: Bearer mock-tenant-token-2")
    );
    assert_eq!(server.successful_message_deliveries(), 0);
}

#[tokio::test]
async fn feishu_failed_token_refresh_does_not_replay_the_message() {
    let server = MockFeishuApi::start().await;
    server
        .fail_next(
            "/open-apis/im/v1/messages",
            99_991_663,
            "Invalid access token for authorization.",
        )
        .await;
    server
        .fail_next(
            "/open-apis/auth/v3/tenant_access_token/internal",
            99_991_664,
            "mock token refresh failure",
        )
        .await;
    let client = LarkClient::builder("mock-refresh-failure-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);

    let error = adapter
        .send(
            &ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat"),
            &OutboundView::text("Working", "Working 0s"),
        )
        .await
        .unwrap_err();

    assert!(
        matches!(error, ChannelError::Transport(message) if message.contains("mock token refresh failure"))
    );
    let requests = server.requests().await;
    assert_eq!(
        requests
            .iter()
            .filter(|request| request
                .target
                .starts_with("/open-apis/auth/v3/tenant_access_token/internal"))
            .count(),
        2
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
            .count(),
        1,
        "a failed refresh must not replay the message with no fresh token"
    );
    assert_eq!(server.successful_message_deliveries(), 0);
}

#[tokio::test]
async fn feishu_invalid_tenant_token_refreshes_all_outbound_mutations() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-mutations-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let conversation = ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat");
    let actionable = OutboundView {
        status: ViewStatus::Waiting,
        actions: vec![ActionButton {
            url: None,
            disabled: false,
            label: "Allow".into(),
            token: "allow-token".into(),
            style: ActionStyle::Primary,
        }],
        ..OutboundView::text("Approval", "Allow?")
    };
    let message = adapter.send(&conversation, &actionable).await.unwrap();

    server
        .fail_next(
            "/open-apis/im/v1/messages/om_mock_message",
            99_991_663,
            "Invalid access token for authorization.",
        )
        .await;
    adapter.disable_actions(&message).await.unwrap();

    server
        .fail_next(
            "/open-apis/im/v1/messages/om_mock_message",
            99_991_663,
            "Invalid access token for authorization.",
        )
        .await;
    adapter
        .update(
            &conversation,
            &message,
            &OutboundView::text("Approval", "Selected: Allow"),
        )
        .await
        .unwrap();

    let detached = CommandMenu::new(vec![ChannelCommand::new(
        "sessions",
        "Browse running sessions",
    )]);
    server
        .fail_next(
            "/open-apis/im/v1/messages",
            99_991_663,
            "Invalid access token for authorization.",
        )
        .await;
    adapter
        .set_command_menu(&conversation, &detached)
        .await
        .unwrap();

    let attached = CommandMenu::new(vec![
        ChannelCommand::new("sessions", "Browse running sessions"),
        ChannelCommand::new("status", "Show detailed session status").contextual(),
    ]);
    server
        .fail_next(
            "/open-apis/im/v1/messages/om_mock_message",
            99_991_663,
            "Invalid access token for authorization.",
        )
        .await;
    adapter
        .set_command_menu(&conversation, &attached)
        .await
        .unwrap();

    let requests = server.requests().await;
    assert_eq!(
        requests
            .iter()
            .filter(|request| request
                .target
                .starts_with("/open-apis/auth/v3/tenant_access_token/internal"))
            .count(),
        5
    );
    let mutations = requests
        .iter()
        .filter(|request| request.target.starts_with("/open-apis/im/v1/messages"))
        .collect::<Vec<_>>();
    assert_eq!(mutations.len(), 9);
    let expected_tokens = [1, 1, 2, 2, 3, 3, 4, 4, 5];
    for (request, token) in mutations.iter().zip(expected_tokens) {
        assert!(
            request
                .headers
                .contains(&format!("authorization: Bearer mock-tenant-token-{token}")),
            "unexpected authorization header for {} {}",
            request.method,
            request.target
        );
    }
}

fn message_event(timestamp: &str) -> serde_json::Value {
    message_event_from("om_inbound", timestamp, "ou_owner", "/sessions", "p2p")
}

fn message_event_from(
    message_id: &str,
    timestamp: &str,
    owner_open_id: &str,
    text: &str,
    chat_type: &str,
) -> serde_json::Value {
    serde_json::json!({
        "schema": "2.0",
        "header": {
            "event_id": "ev_message",
            "event_type": "im.message.receive_v1",
            "app_id": "mock-app",
            "tenant_key": "tenant",
            "create_time": timestamp
        },
        "event": {
            "sender": {
                "sender_id": {"open_id": owner_open_id, "user_id": "owner_user"},
                "sender_type": "user",
                "tenant_key": "tenant"
            },
            "message": {
                "message_id": message_id,
                "chat_id": "oc_mock_chat",
                "chat_type": chat_type,
                "message_type": "text",
                "content": serde_json::json!({"text": text}).to_string(),
                "create_time": timestamp
            }
        }
    })
}

#[tokio::test]
async fn private_claim_persists_the_owner_and_authorizes_follow_up_messages() {
    let server = MockFeishuApi::start().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    server
        .push_event(message_event_from(
            "om_claim",
            &now,
            "ou_claimed",
            "/claim TEST-CODE",
            "p2p",
        ))
        .await;
    server
        .push_event(message_event_from(
            "om_second_claim",
            &now,
            "ou_second",
            "/claim TEST-CODE",
            "p2p",
        ))
        .await;
    server
        .push_event(message_event_from(
            "om_after_claim",
            &now,
            "ou_claimed",
            "/sessions",
            "p2p",
        ))
        .await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let claimer = Arc::new(RecordingOwnerClaimer::default());
    let adapter = FeishuAdapter::with_client(client, std::iter::empty::<String>())
        .with_owner_claimer(claimer.clone());
    let shutdown = CancellationToken::new();
    let (sender, mut receiver) = mpsc::channel(4);
    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { adapter.run(sender, shutdown).await }
    });

    let message = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(message.event_id, "om_after_claim");
    assert_eq!(message.owner_id, "ou_claimed");
    assert_eq!(
        message.payload,
        agentix_domain::InboundPayload::Text("/sessions".into())
    );
    server.wait_for_acknowledgements(3).await;
    assert_eq!(
        claimer.claims.lock().unwrap().as_slice(),
        [("TEST-CODE".into(), "ou_claimed".into())]
    );

    let requests = server.requests().await;
    let confirmations = requests
        .iter()
        .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
        .collect::<Vec<_>>();
    assert_eq!(confirmations.len(), 1, "claim must be single-use");
    let body: serde_json::Value = serde_json::from_str(&confirmations[0].body).unwrap();
    assert_eq!(body["msg_type"], "text");
    assert!(body["content"].as_str().unwrap().contains("Owner claimed"));

    shutdown.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn feishu_claim_response_refreshes_an_invalid_tenant_token() {
    let server = MockFeishuApi::start().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    server
        .push_event(message_event_from(
            "om_claim_refresh",
            &now,
            "ou_claimed",
            "/claim TEST-CODE",
            "p2p",
        ))
        .await;
    server
        .fail_next(
            "/open-apis/im/v1/messages",
            99_991_663,
            "Invalid access token for authorization.",
        )
        .await;
    let client = LarkClient::builder("mock-claim-refresh-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let claimer = Arc::new(RecordingOwnerClaimer::default());
    let adapter = FeishuAdapter::with_client(client, std::iter::empty::<String>())
        .with_owner_claimer(claimer.clone());
    let shutdown = CancellationToken::new();
    let (sender, _receiver) = mpsc::channel(1);
    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { adapter.run(sender, shutdown).await }
    });

    server.wait_for_acknowledgements(1).await;
    assert_eq!(
        claimer.claims.lock().unwrap().as_slice(),
        [("TEST-CODE".into(), "ou_claimed".into())]
    );
    let requests = server.requests().await;
    let confirmations = requests
        .iter()
        .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
        .collect::<Vec<_>>();
    assert_eq!(confirmations.len(), 2);
    assert_ne!(
        authorization_header(confirmations[0]),
        authorization_header(confirmations[1])
    );

    shutdown.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

fn card_action_event() -> serde_json::Value {
    serde_json::json!({
        "schema": "2.0",
        "header": {
            "event_id": "ev_action",
            "event_type": "card.action.trigger",
            "app_id": "mock-app",
            "tenant_key": "tenant",
            "create_time": "2"
        },
        "event": {
            "operator": {
                "open_id": "ou_owner",
                "user_id": "owner_user",
                "tenant_key": "tenant"
            },
            "context": {
                "open_message_id": "om_card",
                "open_chat_id": "oc_mock_chat"
            },
            "action": {
                "tag": "button",
                "name": "approve",
                "value": {"token": "opaque-action-token"}
            },
            "token": "verification-token",
            "host": "feishu",
            "delivery_type": "push"
        }
    })
}

fn card_command_event() -> serde_json::Value {
    serde_json::json!({
        "schema": "2.0",
        "header": {
            "event_id": "ev_command",
            "event_type": "card.action.trigger",
            "app_id": "mock-app",
            "tenant_key": "tenant",
            "create_time": "3"
        },
        "event": {
            "operator": {
                "open_id": "ou_owner",
                "user_id": "owner_user",
                "tenant_key": "tenant"
            },
            "context": {
                "open_message_id": "om_menu",
                "open_chat_id": "oc_mock_chat"
            },
            "action": {
                "tag": "button",
                "name": "command",
                "value": {"command": "/status"}
            },
            "token": "verification-token",
            "host": "feishu",
            "delivery_type": "push"
        }
    })
}

#[tokio::test]
async fn feishu_reply_message_is_included_as_quoted_prompt_context() {
    let server = MockFeishuApi::start().await;
    server
        .set_message(
            "om_parent",
            serde_json::json!({
                "message_id": "om_parent",
                "msg_type": "text",
                "chat_id": "oc_mock_chat",
                "body": {"content": serde_json::json!({"text": "earlier line\nsecond line"}).to_string()}
            }),
        )
        .await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    let mut event = message_event_from("om_reply", &now, "ou_owner", "continue with this", "p2p");
    event["event"]["message"]["parent_id"] = serde_json::json!("om_parent");
    server.push_event(event).await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let shutdown = CancellationToken::new();
    let (sender, mut receiver) = mpsc::channel(1);
    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { adapter.run(sender, shutdown).await }
    });

    let message = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        message.payload,
        agentix_domain::InboundPayload::Text(
            "**Quoted message**\n\n> earlier line\n> second line\n\ncontinue with this".into()
        )
    );
    assert!(server.requests().await.iter().any(|request| {
        request.method == "GET"
            && request
                .target
                .starts_with("/open-apis/im/v1/messages/om_parent")
    }));

    shutdown.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn feishu_reply_lookup_refreshes_an_invalid_tenant_token() {
    let server = MockFeishuApi::start().await;
    server
        .set_message(
            "om_parent_refresh",
            serde_json::json!({
                "message_id": "om_parent_refresh",
                "msg_type": "text",
                "chat_id": "oc_mock_chat",
                "body": {"content": serde_json::json!({"text": "fresh context"}).to_string()}
            }),
        )
        .await;
    server
        .fail_next(
            "/open-apis/im/v1/messages/om_parent_refresh",
            99_991_663,
            "Invalid access token for authorization.",
        )
        .await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    let mut event = message_event_from("om_reply_refresh", &now, "ou_owner", "continue", "p2p");
    event["event"]["message"]["parent_id"] = serde_json::json!("om_parent_refresh");
    server.push_event(event).await;
    let client = LarkClient::builder("mock-reply-refresh-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let shutdown = CancellationToken::new();
    let (sender, mut receiver) = mpsc::channel(1);
    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { adapter.run(sender, shutdown).await }
    });

    let message = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        message.payload,
        agentix_domain::InboundPayload::Text(
            "**Quoted message**\n\n> fresh context\n\ncontinue".into()
        )
    );
    let requests = server.requests().await;
    let lookups = requests
        .iter()
        .filter(|request| {
            request
                .target
                .starts_with("/open-apis/im/v1/messages/om_parent_refresh")
        })
        .collect::<Vec<_>>();
    assert_eq!(lookups.len(), 2);
    assert_ne!(
        authorization_header(lookups[0]),
        authorization_header(lookups[1])
    );

    shutdown.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn feishu_reply_lookup_failure_keeps_the_new_prompt() {
    let server = MockFeishuApi::start().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    let mut event = message_event_from("om_reply", &now, "ou_owner", "keep going", "p2p");
    event["event"]["message"]["parent_id"] = serde_json::json!("om_missing");
    server.push_event(event).await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let shutdown = CancellationToken::new();
    let (sender, mut receiver) = mpsc::channel(1);
    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { adapter.run(sender, shutdown).await }
    });

    let message = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        message.payload,
        agentix_domain::InboundPayload::Text("keep going".into())
    );

    shutdown.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn feishu_reply_to_card_quotes_visible_text_without_button_labels() {
    let server = MockFeishuApi::start().await;
    server
        .set_message(
            "om_parent_card",
            serde_json::json!({
                "message_id": "om_parent_card",
                "msg_type": "interactive",
                "chat_id": "oc_mock_chat",
                "body": {"content": serde_json::json!({
                    "title": "Codex · session",
                    "elements": [
                        [{"tag": "text", "text": "Agent output"}],
                        [{"tag": "button", "text": "Stop", "type": "danger"}]
                    ]
                }).to_string()}
            }),
        )
        .await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    let mut event = message_event_from("om_reply", &now, "ou_owner", "continue", "p2p");
    event["event"]["message"]["parent_id"] = serde_json::json!("om_parent_card");
    server.push_event(event).await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let shutdown = CancellationToken::new();
    let (sender, mut receiver) = mpsc::channel(1);
    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { adapter.run(sender, shutdown).await }
    });

    let message = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        message.payload,
        agentix_domain::InboundPayload::Text(
            "**Quoted message**\n\n> Codex · session\n> Agent output\n\ncontinue".into()
        )
    );

    shutdown.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn feishu_slash_commands_ignore_reply_context() {
    let server = MockFeishuApi::start().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    let mut event = message_event_from("om_reply", &now, "ou_owner", "/status", "p2p");
    event["event"]["message"]["parent_id"] = serde_json::json!("om_parent");
    server.push_event(event).await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let shutdown = CancellationToken::new();
    let (sender, mut receiver) = mpsc::channel(1);
    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { adapter.run(sender, shutdown).await }
    });

    let message = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        message.payload,
        agentix_domain::InboundPayload::Text("/status".into())
    );
    assert!(!server.requests().await.iter().any(|request| {
        request.method == "GET" && request.target.contains("/im/v1/messages/om_parent")
    }));

    shutdown.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn feishu_mock_long_connection_forwards_messages_and_card_actions() {
    let server = MockFeishuApi::start().await;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        .to_string();
    server.push_event(message_event(&now)).await;
    server.push_event(card_action_event()).await;
    server.push_event(card_command_event()).await;
    let mut stop_button = card_command_event();
    stop_button["header"]["event_id"] = serde_json::json!("ev_stop_command");
    stop_button["event"]["action"]["value"]["command"] = serde_json::json!("/stop");
    server.push_event(stop_button).await;
    server
        .push_event(message_event_from(
            "om_stop", &now, "ou_owner", "/stop", "p2p",
        ))
        .await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let shutdown = CancellationToken::new();
    let (sender, mut receiver) = mpsc::channel(4);
    let task = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { adapter.run(sender, shutdown).await }
    });

    let message = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(message.event_id, "om_inbound");
    assert!(message.direct_chat);
    assert_eq!(message.owner_id, "ou_owner");
    assert_eq!(
        message.payload,
        agentix_domain::InboundPayload::Text("/sessions".into())
    );
    let action = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(action.event_id, "card:om_card:opaque-action-token");
    assert_eq!(
        action.payload,
        agentix_domain::InboundPayload::Action {
            token: "opaque-action-token".into(),
            message: Some(MessageRef::new(
                ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat"),
                "om_card"
            ))
        }
    );
    let command = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(command.event_id, "card:om_menu:/status");
    assert_eq!(
        command.payload,
        agentix_domain::InboundPayload::Text("/status".into())
    );
    let typed_stop = tokio::time::timeout(std::time::Duration::from_secs(2), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(typed_stop.event_id, "om_stop");
    assert_eq!(
        typed_stop.payload,
        agentix_domain::InboundPayload::Text("/stop".into())
    );
    server.wait_for_acknowledgements(5).await;
    assert!(receiver.try_recv().is_err());

    shutdown.cancel();
    tokio::time::timeout(std::time::Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let targets = server
        .requests()
        .await
        .into_iter()
        .map(|request| request.target)
        .collect::<Vec<_>>();
    assert!(
        targets
            .iter()
            .any(|target| target == "/callback/ws/endpoint")
    );
    assert!(
        targets
            .iter()
            .any(|target| target.starts_with("/open-apis/bot/v3/info"))
    );
}

#[test]
fn background_turn_cards_use_supported_background_style_and_keep_actions() {
    let view = OutboundView {
        sections: Vec::new(),
        title: "Codex · Background task".into(),
        subtitle: Some("Background turn 12345678 · Completed".into()),
        body: "**👤 You**\n\n> Run checks\n\n**🤖 Codex**\n\n> All checks passed".into(),
        status: serde_json::from_str("\"background\"").unwrap(),
        actions: vec![ActionButton {
            url: None,
            disabled: false,
            label: "Attach".into(),
            token: "attach-token".into(),
            style: ActionStyle::Primary,
        }],
    };
    let value = render_card(&view).unwrap().card().to_json().into_value();
    assert_eq!(value["header"]["template"], "purple");
    let quote = &value["body"]["elements"][0]["columns"][0];
    assert_eq!(quote["background_style"], "grey");
    assert!(
        quote["elements"][0]["content"]
            .as_str()
            .unwrap()
            .contains("> All checks passed")
    );
    assert_eq!(value["body"]["elements"][1]["text"]["content"], "Attach");
}

#[tokio::test]
async fn feishu_rate_limited_head_preserves_same_conversation_order() {
    let server = MockFeishuApi::start().await;
    server.rate_limit_next("/open-apis/im/v1/messages?").await;
    server.rate_limit_next("/open-apis/im/v1/messages?").await;
    let client = LarkClient::builder("mock-fifo-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let sender = adapter.clone();
    let started = std::time::Instant::now();
    let head = tokio::spawn(async move {
        sender
            .send(
                &ConversationRef::new(ChannelKind::Feishu, "oc_first"),
                &OutboundView::text("First", "Head of the queue"),
            )
            .await
    });
    wait_for_feishu_message_request(&server).await;
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        adapter
            .set_command_menu(
                &ConversationRef::new(ChannelKind::Feishu, "oc_first"),
                &CommandMenu::default(),
            )
            .await
            .unwrap();
        head.await.unwrap().unwrap();
    })
    .await
    .unwrap();
    assert!(started.elapsed() >= std::time::Duration::from_secs(3));
    let requests = server.requests().await;
    let destinations = requests
        .iter()
        .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
        .map(|request| {
            serde_json::from_str::<serde_json::Value>(&request.body).unwrap()["receive_id"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        destinations,
        ["oc_first", "oc_first", "oc_first", "oc_first"]
    );
    let contents = requests
        .iter()
        .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
        .map(|request| {
            serde_json::from_str::<serde_json::Value>(&request.body).unwrap()["content"].clone()
        })
        .collect::<Vec<_>>();
    assert_eq!(contents[0], contents[1]);
    assert_eq!(contents[1], contents[2]);
    assert_ne!(
        contents[2], contents[3],
        "menu follows successful delivery of the retried card"
    );
}

async fn wait_for_feishu_message_request(server: &MockFeishuApi) {
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if server
                .requests()
                .await
                .iter()
                .any(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
            {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn slow_feishu_send_or_menu_does_not_block_another_conversation() {
    for menu in [false, true] {
        let server = MockFeishuApi::start().await;
        let release = server.hold_next("/open-apis/im/v1/messages?").await;
        let client = LarkClient::builder("mock-isolation-app", "mock-secret")
            .base_url(server.base_url())
            .max_retries(1)
            .build()
            .unwrap();
        let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
        let slow_adapter = adapter.clone();
        let slow = tokio::spawn(async move {
            let conversation = ConversationRef::new(ChannelKind::Feishu, "slow");
            if menu {
                slow_adapter
                    .set_command_menu(&conversation, &CommandMenu::default())
                    .await
            } else {
                slow_adapter
                    .send(&conversation, &OutboundView::text("Slow", "waiting"))
                    .await
                    .map(|_| ())
            }
        });
        wait_for_feishu_message_request(&server).await;
        let other = ConversationRef::new(ChannelKind::Feishu, "other");
        let independent = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            if menu {
                adapter
                    .set_command_menu(&other, &CommandMenu::default())
                    .await
            } else {
                adapter
                    .send(&other, &OutboundView::text("Other", "independent"))
                    .await
                    .map(|_| ())
            }
        })
        .await;
        assert!(!slow.is_finished());
        release.send(()).unwrap();
        slow.await.unwrap().unwrap();
        independent
            .expect("another conversation must not wait for the slow Feishu response")
            .unwrap();
    }
}

#[tokio::test]
async fn stale_invalid_token_response_does_not_discard_a_concurrently_refreshed_token() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-token-race", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let view = OutboundView::text("Token", "test");
    adapter
        .send(&ConversationRef::new(ChannelKind::Feishu, "warmup"), &view)
        .await
        .unwrap();
    let release = server.hold_invalid_token_response().await;
    let first = tokio::spawn({
        let adapter = adapter.clone();
        let view = view.clone();
        async move {
            adapter
                .send(&ConversationRef::new(ChannelKind::Feishu, "first"), &view)
                .await
        }
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while server
            .requests()
            .await
            .iter()
            .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
            .count()
            < 2
        {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    server
        .fail_next(
            "/open-apis/im/v1/messages?",
            99_991_663,
            "Invalid tenant_access_token",
        )
        .await;
    let refreshed = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        adapter.send(&ConversationRef::new(ChannelKind::Feishu, "second"), &view),
    )
    .await;
    release.send(()).unwrap();
    first.await.unwrap().unwrap();
    refreshed
        .expect("refresh proceeds without the older HTTP response")
        .unwrap();
    assert_eq!(
        server
            .requests()
            .await
            .iter()
            .filter(|request| request
                .target
                .starts_with("/open-apis/auth/v3/tenant_access_token/internal"))
            .count(),
        2,
        "a late error for the old token must reuse the already refreshed token"
    );
}

#[tokio::test]
async fn identity_tracks_feishu_app_not_secret() {
    for secret in ["old-secret", "rotated-secret"] {
        let adapter = FeishuAdapter::new("app-a", secret, ["owner"]).unwrap();
        assert_eq!(adapter.identity().await.unwrap().as_deref(), Some("app-a"));
    }
    let other = FeishuAdapter::new("app-b", "secret", ["owner"]).unwrap();
    assert_eq!(other.identity().await.unwrap().as_deref(), Some("app-b"));
}

#[test]
fn turn_sections_render_as_independent_collapsible_process_panels() {
    let sections = serde_json::json!([
        {"title":"👤 You", "body":"Question\n🧠 Reasoning is user text", "collapsible":false},
        {"title":"🧠 Reasoning", "body":"I will check\nFirst thought", "collapsible":true},
        {"title":"🔨 Tool Call", "body":"commandExecution\nFirst result", "collapsible":true},
        {"title":"🧠 Reasoning", "body":"Second thought", "collapsible":true},
        {"title":"🔨 Tool Call", "body":"Second result", "collapsible":true},
        {"title":"🤖 Codex", "body":"Final answer", "collapsible":false}
    ]);
    let view: OutboundView = serde_json::from_value(serde_json::json!({
        "title":"Codex", "subtitle":null, "body":"Text fallback", "status":"success",
        "actions":[], "sections":sections
    }))
    .unwrap();
    let card = serde_json::to_value(render_card(&view).unwrap().card()).unwrap();
    let elements = card["body"]["elements"].as_array().unwrap();
    assert_eq!(elements.len(), 6);
    for (index, section) in sections.as_array().unwrap().iter().enumerate() {
        let element = &elements[index];
        if section["collapsible"] == true {
            assert_eq!(element["tag"], "collapsible_panel");
            assert_eq!(element["expanded"], false);
            assert_eq!(
                element["header"]["icon"]["token"],
                "right-small-ccm_outlined"
            );
            assert_eq!(element["header"]["icon_position"], "left");
            assert_eq!(element["header"]["icon_expanded_angle"], "90");
            assert_eq!(element["header"]["title"]["content"], section["title"]);
            assert_eq!(element["elements"][0]["content"], section["body"]);
        } else {
            assert_eq!(element["tag"], "markdown");
            assert_eq!(
                element["content"],
                format!(
                    "**{}**\n{}",
                    section["title"].as_str().unwrap(),
                    section["body"].as_str().unwrap()
                )
            );
        }
    }
}

fn process_view() -> OutboundView {
    let mut view = OutboundView::text("Codex", "Fallback");
    view.sections = vec![
        agentix_domain::ViewSection {
            action_tokens: Vec::new(),
            title: "👤 You".into(),
            body: "Question".into(),
            collapsible: false,
            expanded: None,
        },
        agentix_domain::ViewSection {
            action_tokens: Vec::new(),
            title: "🧠 Reasoning".into(),
            body: "Checking".into(),
            collapsible: true,
            expanded: None,
        },
        agentix_domain::ViewSection {
            action_tokens: Vec::new(),
            title: "🔨 Tool Call".into(),
            body: "cargo test".into(),
            collapsible: true,
            expanded: None,
        },
    ];
    view.actions.push(ActionButton {
        url: None,
        disabled: false,
        label: "Cancel".into(),
        token: "cancel-token".into(),
        style: ActionStyle::Primary,
    });
    view
}

#[tokio::test]
async fn structured_cards_survive_send_update_and_action_disabling() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let conversation = ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat");
    let mut view = process_view();
    let message = adapter.send(&conversation, &view).await.unwrap();
    view.sections.push(agentix_domain::ViewSection {
        action_tokens: Vec::new(),
        title: "🤖 Codex".into(),
        body: "Answer".into(),
        collapsible: false,
        expanded: None,
    });
    adapter
        .update(&conversation, &message, &view)
        .await
        .unwrap();
    adapter.disable_actions(&message).await.unwrap();
    let requests = server.requests().await;
    let cards: Vec<serde_json::Value> = requests
        .iter()
        .skip(1)
        .map(|request| {
            let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
            serde_json::from_str(body["content"].as_str().unwrap()).unwrap()
        })
        .collect();
    assert_eq!(cards.len(), 3);
    for card in &cards {
        for panel in card["body"]["elements"].as_array().unwrap() {
            if panel["tag"] == "collapsible_panel" {
                assert_eq!(panel["header"]["icon_expanded_angle"], 90);
            }
        }
    }
    for card in &cards[1..] {
        for index in 0..3 {
            let mut expected = cards[0]["body"]["elements"][index].clone();
            if expected["tag"] == "collapsible_panel" {
                expected["expanded"] = serde_json::json!(false);
            }
            assert_eq!(card["body"]["elements"][index], expected);
        }
        assert_eq!(
            card["body"]["elements"][3]["content"],
            "**🤖 Codex**\nAnswer"
        );
    }
    assert_eq!(cards[2]["body"]["elements"][4]["disabled"], true);
    assert_eq!(
        cards[1]["body"]["elements"][4]["behaviors"][0]["value"]["token"],
        "cancel-token"
    );
}

#[test]
fn background_sections_keep_panels_and_actions() {
    let mut view = process_view();
    view.status = ViewStatus::Background;
    let card = serde_json::to_value(render_card(&view).unwrap().card()).unwrap();
    let quote = &card["body"]["elements"][0]["columns"][0];
    assert_eq!(quote["background_style"], "grey");
    assert_eq!(quote["elements"][1]["tag"], "collapsible_panel");
    assert_eq!(quote["elements"][1]["expanded"], false);
    assert_eq!(quote["elements"][2]["elements"][0]["content"], "cargo test");
    assert_eq!(card["body"]["elements"][1]["tag"], "button");
}

#[test]
fn long_unicode_sections_and_many_panels_retain_the_final_answer() {
    for count in [1, 40] {
        let mut view = OutboundView::text("Codex", "Fallback");
        for index in 0..count {
            view.sections.push(agentix_domain::ViewSection {
                action_tokens: Vec::new(),
                title: format!("🧠 Reasoning {index}"),
                body: "中文🧠\n".repeat(10_000),
                collapsible: true,
                expanded: None,
            });
        }
        view.sections.push(agentix_domain::ViewSection {
            action_tokens: Vec::new(),
            title: "🤖 Codex".into(),
            body: "Final answer".into(),
            collapsible: false,
            expanded: None,
        });
        let cards = agentix_feishu::render_cards(&view).unwrap();
        assert!(cards.len() > 1);
        let mut recovered = std::collections::HashMap::<String, String>::new();
        for card in &cards {
            let card = serde_json::to_value(card.card()).unwrap();
            assert!(serde_json::to_string(&card).unwrap().len() < 25_000);
            let mut ids = std::collections::HashSet::new();
            for element in card["body"]["elements"].as_array().unwrap() {
                if element["tag"] == "collapsible_panel" {
                    assert!(ids.insert(element["element_id"].as_str().unwrap()));
                    assert_eq!(element["expanded"], false);
                    recovered
                        .entry(
                            element["header"]["title"]["content"]
                                .as_str()
                                .unwrap()
                                .to_owned(),
                        )
                        .or_default()
                        .push_str(element["elements"][0]["content"].as_str().unwrap());
                }
            }
        }
        for section in &view.sections[..count] {
            assert_eq!(recovered.get(&section.title), Some(&section.body));
        }
        let last = serde_json::to_value(cards.last().unwrap().card()).unwrap();
        assert_eq!(
            last["body"]["elements"].as_array().unwrap().last().unwrap()["content"],
            "**🤖 Codex**\nFinal answer"
        );
    }
}

#[test]
fn legacy_views_without_sections_still_render_plain_markdown() {
    let view: OutboundView = serde_json::from_value(serde_json::json!({
        "title":"Legacy", "subtitle":null, "body":"**Reasoning**\n\nLiteral text",
        "status":"success", "actions":[]
    }))
    .unwrap();
    assert!(view.sections.is_empty());
    let card = serde_json::to_value(render_card(&view).unwrap().card()).unwrap();
    assert_eq!(card["body"]["elements"][0]["content"], view.body);
    assert_eq!(card["body"]["elements"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn reload_preflight_validates_rotated_secret_before_switching() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "rotated-secret")
        .base_url(server.base_url())
        .max_retries(0)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    server
        .fail_next(
            "/open-apis/auth/v3/tenant_access_token/internal",
            10003,
            "invalid secret",
        )
        .await;
    assert!(adapter.prepare_connection().await.is_err());
    adapter.prepare_connection().await.unwrap();
    assert_eq!(
        server
            .requests()
            .await
            .iter()
            .filter(|r| r
                .target
                .starts_with("/open-apis/auth/v3/tenant_access_token/internal"))
            .count(),
        2
    );
}

#[test]
fn current_process_panel_expands_until_the_next_block_arrives() {
    for status in [
        ViewStatus::Running,
        ViewStatus::Background,
        ViewStatus::Success,
    ] {
        let mut view = OutboundView::text("Codex", "Fallback");
        view.status = status;
        for (title, collapsible) in [
            ("👤 You", false),
            ("🧠 Reasoning", true),
            ("🔨 Tool Call", true),
            ("🧠 Reasoning", true),
            ("🤖 Codex", false),
            ("🔨 Tool Call", true),
        ] {
            view.sections.push(agentix_domain::ViewSection {
                action_tokens: Vec::new(),
                title: title.into(),
                body: "Content".into(),
                collapsible,
                expanded: None,
            });
            let card = serde_json::to_value(render_card(&view).unwrap().card()).unwrap();
            let elements = if view.status == ViewStatus::Background {
                &card["body"]["elements"][0]["columns"][0]["elements"]
            } else {
                &card["body"]["elements"]
            };
            for (index, element) in elements.as_array().unwrap().iter().enumerate() {
                if view.sections[index].collapsible {
                    assert_eq!(element["expanded"], index + 1 == view.sections.len());
                    assert_eq!(element["element_id"], format!("turn_section_{index}"));
                }
            }
        }
    }
}

#[test]
fn explicit_process_expansion_overrides_section_position() {
    for expanded in [false, true] {
        let view: OutboundView = serde_json::from_value(serde_json::json!({
            "title":"Pi", "subtitle":null, "body":"Fallback", "status":"running", "actions":[],
            "sections":[
                {"title":"Agent", "body":"Answer", "collapsible":false},
                {"title":"Tool", "body":"Result", "collapsible":true, "expanded":expanded}
            ]
        }))
        .unwrap();
        let card = serde_json::to_value(render_card(&view).unwrap().card()).unwrap();
        assert_eq!(card["body"]["elements"][1]["expanded"], expanded);
    }
}

#[test]
fn session_section_buttons_follow_their_descriptions() {
    let mut view = OutboundView::text("Sessions", "Fallback");
    view.sections = serde_json::from_value(serde_json::json!([
        {"title":"First", "body":"Workspace A", "collapsible":false, "action_tokens":["attach-a"]},
        {"title":"Current", "body":"Workspace B", "collapsible":false},
        {"title":"Third", "body":"Workspace C", "collapsible":false, "action_tokens":["attach-c"]}
    ]))
    .unwrap();
    for token in ["attach-a", "attach-c", "refresh"] {
        view.actions.push(ActionButton {
            url: None,
            disabled: false,
            label: token.into(),
            token: token.into(),
            style: ActionStyle::Default,
        });
    }
    let card = serde_json::to_value(render_card(&view).unwrap().card()).unwrap();
    let elements = card["body"]["elements"].as_array().unwrap();
    assert_eq!(elements.len(), 6);
    assert_eq!(elements[0]["content"], "**First**\nWorkspace A");
    assert_eq!(elements[1]["tag"], "button");
    assert_eq!(elements[1]["behaviors"][0]["value"]["token"], "attach-a");
    assert_eq!(elements[2]["content"], "**Current**\nWorkspace B");
    assert_eq!(elements[3]["content"], "**Third**\nWorkspace C");
    assert_eq!(elements[4]["behaviors"][0]["value"]["token"], "attach-c");
    assert_eq!(elements[5]["behaviors"][0]["value"]["token"], "refresh");
}

#[tokio::test]
async fn session_section_buttons_remain_inline_when_disabled() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let conversation = ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat");
    let mut view = OutboundView::text("Sessions", "Fallback");
    view.sections = serde_json::from_value(serde_json::json!([
        {"title":"", "body":"> First session", "collapsible":false, "action_tokens":["attach-a"]},
        {"title":"", "body":"> Current session", "collapsible":false, "action_tokens":["current"]}
    ]))
    .unwrap();
    view.actions.push(ActionButton {
        url: None,
        disabled: false,
        label: "Attach".into(),
        token: "attach-a".into(),
        style: ActionStyle::Default,
    });
    view.actions.push(ActionButton {
        url: None,
        disabled: true,
        label: "Attached".into(),
        token: "current".into(),
        style: ActionStyle::Default,
    });
    let message = adapter.send(&conversation, &view).await.unwrap();
    adapter
        .update(&conversation, &message, &view)
        .await
        .unwrap();
    adapter.disable_actions(&message).await.unwrap();
    let requests = server.requests().await;
    let cards: Vec<serde_json::Value> = requests
        .iter()
        .skip(1)
        .map(|request| {
            let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
            serde_json::from_str(body["content"].as_str().unwrap()).unwrap()
        })
        .collect();
    assert_eq!(cards.len(), 3);
    for (index, card) in cards.iter().enumerate() {
        let elements = card["body"]["elements"].as_array().unwrap();
        assert_eq!(elements.len(), 4);
        assert_eq!(elements[0]["content"], "> First session");
        assert_eq!(elements[1]["tag"], "button");
        assert_eq!(
            elements[1]["disabled"].as_bool().unwrap_or(false),
            index == 2
        );
        assert_eq!(elements[2]["content"], "> Current session");
        assert_eq!(elements[3]["text"]["content"], "Attached");
        assert_eq!(elements[3]["disabled"], true);
        assert_eq!(elements[3]["behaviors"][0]["value"], serde_json::json!({}));
    }
}

#[test]
fn attached_button_is_disabled_without_an_action_token() {
    let mut view = OutboundView::text("Sessions", "Current session");
    view.actions = serde_json::from_value(serde_json::json!([
        {"label":"Attached", "token":"display-only", "style":"default", "disabled":true}
    ]))
    .unwrap();
    let card = serde_json::to_value(render_card(&view).unwrap().card()).unwrap();
    let button = &card["body"]["elements"][1];
    assert_eq!(button["text"]["content"], "Attached");
    assert_eq!(button["disabled"], true);
    assert_eq!(button["behaviors"][0]["value"], serde_json::json!({}));
}

#[tokio::test]
async fn background_panel_rotation_is_numeric_on_all_outbound_paths() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let conversation = ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat");
    let mut view = process_view();
    view.status = ViewStatus::Background;
    let message = adapter.send(&conversation, &view).await.unwrap();
    adapter
        .update(&conversation, &message, &view)
        .await
        .unwrap();
    adapter.disable_actions(&message).await.unwrap();
    let requests = server.requests().await;
    assert_eq!(requests.len(), 4);
    for request in &requests[1..] {
        let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
        let card: serde_json::Value =
            serde_json::from_str(body["content"].as_str().unwrap()).unwrap();
        let panels = card["body"]["elements"][0]["columns"][0]["elements"]
            .as_array()
            .unwrap();
        for panel in &panels[1..3] {
            assert_eq!(panel["tag"], "collapsible_panel");
            assert_eq!(panel["header"]["icon_expanded_angle"], 90);
        }
    }
}

#[tokio::test]
async fn rejected_disable_preserves_card_for_retry() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let conversation = ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat");
    let message = adapter.send(&conversation, &process_view()).await.unwrap();
    server
        .fail_next("/open-apis/im/v1/messages/", 230_001, "rejected")
        .await;
    assert!(adapter.disable_actions(&message).await.is_err());
    let before = server.requests().await.len();
    adapter.disable_actions(&message).await.unwrap();
    assert_eq!(server.requests().await.len(), before + 1);
}

#[tokio::test]
async fn background_content_notices_survive_actual_wire_serialization() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["ou_owner"]);
    let conversation = ConversationRef::new(ChannelKind::Feishu, "oc_mock_chat");
    let mut view = OutboundView::text("Background", "Fallback body");
    view.status = ViewStatus::Background;
    view.sections.push(agentix_domain::ViewSection {
        title: "You".into(),
        body: "Question".into(),
        ..agentix_domain::ViewSection::default()
    });
    view.sections.push(agentix_domain::ViewSection {
        body: "Loading turn content…".into(),
        ..agentix_domain::ViewSection::default()
    });
    let message = adapter.send(&conversation, &view).await.unwrap();
    view.sections[1].body = "Additional turn content is unavailable.".into();
    adapter
        .update(&conversation, &message, &view)
        .await
        .unwrap();
    let requests = server.requests().await;
    let cards: Vec<serde_json::Value> = requests
        .iter()
        .filter(|request| request.target.contains("/im/v1/messages"))
        .map(|request| {
            let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
            serde_json::from_str(body["content"].as_str().unwrap()).unwrap()
        })
        .collect();
    assert_eq!(cards.len(), 2);
    for (card, notice) in cards.iter().zip([
        "Loading turn content…",
        "Additional turn content is unavailable.",
    ]) {
        let elements = &card["body"]["elements"][0]["columns"][0]["elements"];
        assert_eq!(elements[0]["content"], "**You**\nQuestion");
        assert_eq!(elements[1]["tag"], "markdown");
        assert_eq!(elements[1]["content"], notice);
    }
    assert!(!cards[1].to_string().contains("Loading turn content"));
}

#[test]
fn task_board_sections_keep_each_button_next_to_its_description_and_style_footer() {
    let mut view = OutboundView::text("Jobs", "Flat fallback");
    for (label, token, style) in [
        ("First", "a", ActionStyle::Default),
        ("Second", "b", ActionStyle::Default),
        ("ACTIVE", "active", ActionStyle::Primary),
        ("CANCELLED", "cancelled", ActionStyle::Danger),
    ] {
        view.actions.push(ActionButton {
            url: None,
            disabled: false,
            label: label.into(),
            token: token.into(),
            style,
        });
        view.sections.push(agentix_domain::ViewSection {
            title: label.into(),
            body: format!("Description {label}"),
            action_tokens: vec![token.into()],
            ..Default::default()
        });
    }
    let card = agentix_feishu::render_card(&view).unwrap();
    let value = serde_json::to_value(card.card()).unwrap();
    let elements = value["body"]["elements"].as_array().unwrap();
    assert_eq!(elements.len(), 8);
    for (index, token) in ["a", "b", "active", "cancelled"].into_iter().enumerate() {
        assert_eq!(elements[index * 2]["tag"], "markdown");
        assert_eq!(
            elements[index * 2 + 1]["behaviors"][0]["value"]["token"],
            token
        );
    }
    assert_eq!(elements[5]["type"], "primary");
    assert_eq!(elements[7]["type"], "danger");
}

#[tokio::test]
async fn topic_cards_reply_to_the_root() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .build()
        .unwrap();
    let adapter = FeishuAdapter::with_client(client, ["owner"]);
    let topic = ConversationRef::new(ChannelKind::Feishu, "oc_chat:om_root");
    adapter
        .send(&topic, &OutboundView::text("Session", "Output"))
        .await
        .unwrap();
    assert!(server.requests().await.iter().any(|req| req.target
        == "/open-apis/im/v1/messages/om_root/reply"
        && serde_json::from_str::<serde_json::Value>(&req.body).unwrap()["reply_in_thread"]
            == true));
}

#[test]
fn topic_navigation_uses_a_native_feishu_url_button() {
    let url =
        "https://applink.feishu.cn/client/thread/open?openchatid=oc_chat&openthreadid=omt_topic";
    let view: OutboundView = serde_json::from_value(serde_json::json!({
        "title":"Sessions", "body":"Choose a session.", "status":"info",
        "actions":[{"label":"Open topic","token":"topic","style":"primary","url":url}],
        "sections":[{"title":"Session","body":"Active","collapsible":false,"action_tokens":["topic"]}]
    }))
    .unwrap();
    let card = render_card(&view).unwrap().card().to_json().into_value();
    let button = &card["body"]["elements"].as_array().unwrap().last().unwrap();
    assert_eq!(
        button["behaviors"],
        serde_json::json!([{"type":"open_url","default_url":url}])
    );
}

#[tokio::test]
async fn reads_only_the_bots_session_topic_root_for_title_repair() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .build()
        .unwrap();
    let channel = FeishuAdapter::with_client(client, ["ou_owner"]);
    let parent = ConversationRef::new(ChannelKind::Feishu, "oc_chat");
    let body = "Session thr_a\n\nTopic reference: 30fd684e-cf1f-4717-89bd-b28d82379c2d";
    let view = OutboundView::text("Provisional", body);
    let raw = render_card(&view).unwrap().card().to_json().into_value();
    let raw_resumed = serde_json::json!({
        "schema": "2.0",
        "header": {"title":{"tag":"plain_text","content":"01a22c4a"}},
        "body": {"elements":[{"tag":"markdown","content":"Session resumed","element_id":"_2"}]}
    });
    let received =
        serde_json::json!({"title": "Provisional", "elements": [[{"tag":"text","text":body}]]});
    let cases = [
        (
            "mock-app",
            "oc_chat",
            "om_root",
            raw.clone(),
            Some(view.clone()),
        ),
        (
            "mock-app",
            "oc_chat",
            "om_root",
            raw_resumed,
            Some(OutboundView::text("01a22c4a", "Session resumed")),
        ),
        ("mock-app", "oc_chat", "om_root", received, Some(view)),
        ("another-app", "oc_chat", "om_root", raw.clone(), None),
        ("mock-app", "another-chat", "om_root", raw.clone(), None),
        ("mock-app", "oc_chat", "om_other", raw, None),
        (
            "mock-app",
            "oc_chat",
            "om_root",
            serde_json::json!({"title":"Report","elements":[[{"tag":"text","text":"unrelated"}]]}),
            None,
        ),
    ];
    let expected_requests = cases.len();
    for (sender, chat, message_id, content, expected) in cases {
        server
            .set_message(
                "om_root",
                serde_json::json!({
                    "chat_id":chat, "message_id":message_id,"msg_type":"interactive",
                    "sender":{"id_type":"app_id","id":sender,"sender_type":"app"},
                    "body":{"content":content.to_string()}
                }),
            )
            .await;
        assert_eq!(
            channel
                .existing_topic_root(&parent, "om_root")
                .await
                .unwrap(),
            expected
        );
    }
    let targets: Vec<_> = server
        .requests()
        .await
        .into_iter()
        .filter(|request| request.method == "GET")
        .map(|request| request.target)
        .collect();
    assert_eq!(
        targets,
        ["/open-apis/im/v1/messages/om_root?card_msg_content_type=user_card_content"]
            .repeat(expected_requests)
    );
}

#[tokio::test]
async fn topic_applink_uses_thread_metadata_when_available_and_root_before_first_reply() {
    let server = support::MockFeishuApi::start().await;
    let client = larksuite_oapi_sdk_rs::LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .build()
        .unwrap();
    let channel = FeishuAdapter::with_client(client, ["ou_owner"]);
    for (root, metadata, expected) in [
        (
            "om_root",
            serde_json::json!({"thread_id":"omt_topic"}),
            "omt_topic",
        ),
        ("om_new", serde_json::json!({}), "om_new"),
    ] {
        server.set_message(root, metadata).await;
        let topic = ConversationRef::new(ChannelKind::Feishu, format!("oc_chat:{root}"));
        let link = channel.topic_link(&topic).await.unwrap().unwrap();
        assert_eq!(
            link,
            format!(
                "https://applink.feishu.cn/client/thread/open?openthreadid={expected}&openchatid=oc_chat&open_thread_id={expected}&open_chat_id=oc_chat&thread_position=-1"
            )
        );
    }
    let history_requests: Vec<_> = server
        .requests()
        .await
        .into_iter()
        .filter(|request| request.target.starts_with("/open-apis/im/v1/messages?"))
        .collect();
    assert_eq!(history_requests.len(), 1);
    assert!(
        history_requests[0]
            .target
            .contains("container_id=omt_topic")
    );
}

#[tokio::test]
async fn topic_applink_locates_the_latest_reply_in_the_requested_thread() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .build()
        .unwrap();
    let channel = FeishuAdapter::with_client(client, ["ou_owner"]);
    server
        .set_message("om_root", serde_json::json!({"thread_id": "omt_topic"}))
        .await;
    for (id, thread, time, position) in [
        ("om_older", "omt_topic", "1000", "2"),
        ("om_latest", "omt_topic", "2000", "3"),
        ("om_other", "omt_other", "3000", "9"),
    ] {
        server
            .set_message(
                id,
                serde_json::json!({
                    "message_id": id,
                    "thread_id": thread,
                    "root_id": "om_root",
                    "create_time": time,
                    "thread_message_position": position,
                }),
            )
            .await;
    }
    let topic = ConversationRef::new(ChannelKind::Feishu, "oc_chat:om_root");
    let link = channel.topic_link(&topic).await.unwrap().unwrap();
    let url = url::Url::parse(&link).unwrap();
    assert_eq!(url.host_str(), Some("applink.feishu.cn"));
    assert_eq!(url.path(), "/client/thread/open");
    assert!(
        url.query_pairs()
            .any(|(key, value)| key == "thread_position" && value == "3"),
        "expected the position of the newest reply in the selected topic, got {link}"
    );
    let request = server
        .requests()
        .await
        .into_iter()
        .find(|request| {
            request.method == "GET" && request.target.starts_with("/open-apis/im/v1/messages?")
        })
        .expect("expected one topic history request");
    let query = request.target.split_once('?').unwrap().1;
    for pair in [
        "container_id_type=thread",
        "container_id=omt_topic",
        "sort_type=ByCreateTimeDesc",
        "page_size=1",
    ] {
        assert!(query.split('&').any(|actual| actual == pair));
    }
}

#[tokio::test]
async fn topic_applink_uses_the_reply_applink_position_and_falls_back_on_history_denial() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .build()
        .unwrap();
    let channel = FeishuAdapter::with_client(client, ["ou_owner"]);
    server
        .set_message("om_root", serde_json::json!({"thread_id": "omt_topic"}))
        .await;
    server
        .set_message(
            "om_latest",
            serde_json::json!({
                "message_id": "om_latest",
                "thread_id": "omt_topic",
                "root_id": "om_root",
                "create_time": "2000",
                "message_app_link": "https://applink.feishu.cn/client/thread/open?chatid=oc_chat&threadid=omt_topic&thread_position=7",
            }),
        )
        .await;
    let topic = ConversationRef::new(ChannelKind::Feishu, "oc_chat:om_root");
    let link = channel.topic_link(&topic).await.unwrap().unwrap();
    assert!(
        url::Url::parse(&link)
            .unwrap()
            .query_pairs()
            .any(|(key, value)| key == "thread_position" && value == "7"),
        "expected the API-provided reply position, got {link}"
    );

    server
        .fail_next(
            "/open-apis/im/v1/messages?",
            230_027,
            "Missing read permission",
        )
        .await;
    let link = channel.topic_link(&topic).await.unwrap().unwrap();
    assert_eq!(
        link,
        "https://applink.feishu.cn/client/thread/open?openthreadid=omt_topic&openchatid=oc_chat&open_thread_id=omt_topic&open_chat_id=oc_chat&thread_position=-1"
    );
}

#[tokio::test]
async fn lifecycle_contact_requires_feishu_p2p_chat_mode() {
    let server = MockFeishuApi::start().await;
    let client = LarkClient::builder("mock-app", "mock-secret")
        .base_url(server.base_url())
        .max_retries(1)
        .build()
        .unwrap();
    let channel = FeishuAdapter::with_client(client, ["ou_owner"]);
    for (address, owner, expected) in [
        ("oc_p2p", Some("ou_owner"), true),
        ("oc_group", Some("ou_owner"), false),
        ("oc_topic", Some("ou_owner"), false),
        ("oc_unknown", Some("ou_owner"), false),
        ("oc_p2p", Some("ou_removed"), false),
        ("oc_p2p", None, false),
        ("oc_p2p:om_root", Some("ou_owner"), false),
    ] {
        let conversation = ConversationRef::new(ChannelKind::Feishu, address);
        assert_eq!(
            channel.is_direct_chat(&conversation, owner).await.unwrap(),
            expected,
            "{address}"
        );
    }
    assert_eq!(
        server
            .requests()
            .await
            .iter()
            .filter(|request| request.target.starts_with("/open-apis/im/v1/chats/"))
            .count(),
        4
    );
    server
        .fail_next("/open-apis/im/v1/chats/oc_p2p", 230_027, "forbidden")
        .await;
    let conversation = ConversationRef::new(ChannelKind::Feishu, "oc_p2p");
    assert!(
        channel
            .is_direct_chat(&conversation, Some("ou_owner"))
            .await
            .is_err()
    );
}
