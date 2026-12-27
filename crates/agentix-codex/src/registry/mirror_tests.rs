use super::*;
use serde_json::json;
use tokio::net::UnixStream;
use tokio::task::JoinHandle;

struct MirrorConnection {
    serving: JoinHandle<anyhow::Result<()>>,
    following: JoinHandle<anyhow::Result<()>>,
}

impl MirrorConnection {
    async fn start(source: &ClientRegistry, mirror: &ClientRegistry) -> Self {
        let (server, peer) = UnixStream::pair().unwrap();
        let source = source.clone();
        let serving = tokio::spawn(async move { source.serve_mirror(server).await });
        let following = tokio::spawn({
            let mirror = mirror.clone();
            async move { mirror.follow_mirror(peer).await }
        });
        tokio::time::timeout(Duration::from_secs(2), mirror.mirror_ready())
            .await
            .unwrap();
        Self { serving, following }
    }

    async fn disconnect(self) {
        self.serving.abort();
        tokio::time::timeout(Duration::from_secs(2), self.following)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}

fn add_session(registry: &ClientRegistry, pid: Option<u32>, id: &str) -> u64 {
    let connection = registry.connect(pid);
    registry.client_message(
        connection,
        &json!({"id":0,"method":"initialize","params":{"clientInfo":{"name":"codex-tui"}}}),
    );
    registry.client_message(
        connection,
        &json!({"id":1,"method":"thread/resume","params":{"threadId":id}}),
    );
    registry.server_message(connection, &json!({"id":1,"result":{"thread":{"id":id}}}));
    connection
}

fn question(registry: &ClientRegistry, connection: u64, thread: &str, id: u32) {
    registry.server_frame(
        connection,
        &json!({"id":id,"method":"item/tool/requestUserInput","params":{"threadId":thread,"turnId":"turn","itemId":"question","questions":[]}}).to_string(),
    );
}

async fn wait_until(mut ready: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn snapshot_and_updates_preserve_sessions_questions_and_prompt_routing() {
    let source = ClientRegistry::default();
    let mirror = ClientRegistry::mirror();
    let original = add_session(&source, Some(std::process::id()), "first");
    question(&source, original, "first", 91);
    let link = MirrorConnection::start(&source, &mirror).await;
    let binding = &mirror.snapshot()[0];
    assert_eq!(binding.pid, Some(std::process::id()));
    assert_eq!(binding.client_id, source.snapshot()[0].client_id);
    assert_eq!(binding.client_name.as_deref(), Some("codex-tui"));
    assert_eq!(binding.sessions, ["first"]);
    assert!(mirror.question_is_pending(&json!(91)));
    assert!(matches!(
        mirror.lifecycle_since(0).last(),
        Some((_, AgentEvent::InteractionRequested(request))) if request.rpc_id == json!(91)
    ));

    let mut prompts = mirror.subscribe_prompts();
    let second = add_session(&source, None, "second");
    source.server_frame(second, &json!({
        "method":"item/completed","params":{"threadId":"second","turnId":"turn","item":{"id":"input","type":"userMessage","content":[{"type":"text","text":"hello"}]}}
    }).to_string());
    source.server_frame(
        second,
        &json!({
            "method":"turn/completed","params":{"threadId":"second","turn":{"id":"turn"}}
        })
        .to_string(),
    );
    let user = tokio::time::timeout(Duration::from_secs(2), prompts.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(user, AgentEvent::UserMessage { session_id, text, .. } if session_id == "second" && text == "hello")
    );
    assert!(mirror.has_session("second"));
    wait_until(|| {
        mirror
            .content_versions()
            .get("second")
            .is_some_and(|(_content, background)| *background > 0)
    })
    .await;
    assert!(mirror.has_session("second"));

    mirror.complete_question_on_source(&json!(91)).await;
    assert!(!source.question_is_pending(&json!(91)));
    wait_until(|| mirror.question_was_resolved(&json!(91))).await;
    question(&source, second, "second", 92);
    wait_until(|| mirror.question_is_pending(&json!(92))).await;
    link.disconnect().await;
    assert!(mirror.snapshot().is_empty());
    assert!(mirror.content_versions().is_empty());
    assert!(!mirror.question_is_pending(&json!(92)));
}

#[tokio::test]
async fn acknowledged_switch_and_disconnected_replacement_are_reconciled_once() {
    let source = ClientRegistry::default();
    let mirror = ClientRegistry::mirror();
    let cli = add_session(&source, None, "old");
    let link = MirrorConnection::start(&source, &mirror).await;
    let owner = mirror.snapshot()[0].client_id.clone();
    assert!(!mirror.request_switch("old", "wrong", true).await);
    assert!(mirror.request_switch("old", &owner, true).await);
    link.disconnect().await;
    assert!(!mirror.request_switch("old", &owner, false).await);

    source.client_message(cli, &json!({"id":2,"method":"thread/start","params":{}}));
    source.server_message(cli, &json!({"id":2,"result":{"thread":{"id":"new"}}}));
    let link = MirrorConnection::start(&source, &mirror).await;
    assert!(mirror.has_session("new"));
    assert!(!mirror.has_session("old"));
    assert!(matches!(
        mirror.lifecycle_since(0).as_slice(),
        [(_, AgentEvent::SessionSwitchStarted { .. }), (_, AgentEvent::SessionReplaced { session_id, replacement_session_id, client_id })]
            if session_id == "old" && replacement_session_id == "new" && client_id == &owner
    ));

    link.disconnect().await;
    let link = MirrorConnection::start(&source, &mirror).await;
    assert_eq!(mirror.lifecycle_since(0).len(), 2);
    link.disconnect().await;
}

#[tokio::test]
async fn replacement_proxy_clears_previous_question_resolutions() {
    let source = ClientRegistry::default();
    let mirror = ClientRegistry::mirror();
    let cli = add_session(&source, None, "old");
    question(&source, cli, "old", 17);
    source.complete_question(&json!(17));
    let old_link = MirrorConnection::start(&source, &mirror).await;
    assert!(mirror.question_was_resolved(&json!(17)));
    old_link.disconnect().await;

    let replacement = ClientRegistry::default();
    let cli = add_session(&replacement, None, "fresh");
    question(&replacement, cli, "fresh", 17);
    let new_link = MirrorConnection::start(&replacement, &mirror).await;
    assert!(!mirror.question_was_resolved(&json!(17)));
    assert!(mirror.question_is_pending(&json!(17)));
    assert_eq!(mirror.snapshot()[0].sessions, ["fresh"]);
    new_link.disconnect().await;
}

#[tokio::test]
async fn cancelled_follower_releases_state_and_rejects_concurrent_followers() {
    let source = ClientRegistry::default();
    let mirror = ClientRegistry::mirror();
    add_session(&source, None, "old");
    let MirrorConnection { serving, following } = MirrorConnection::start(&source, &mirror).await;
    let (_server, peer) = UnixStream::pair().unwrap();
    assert!(
        mirror
            .follow_mirror(peer)
            .await
            .unwrap_err()
            .to_string()
            .contains("already active")
    );
    assert!(mirror.has_session("old"));

    following.abort();
    assert!(following.await.unwrap_err().is_cancelled());
    assert!(!mirror.mirror_is_ready());
    assert!(mirror.snapshot().is_empty());
    serving.abort();
    MirrorConnection::start(&source, &mirror)
        .await
        .disconnect()
        .await;
}
