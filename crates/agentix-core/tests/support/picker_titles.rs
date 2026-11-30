use super::*;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

async fn store_root(
    state: &SqliteState,
    session: &SessionId,
    message: &MessageRef,
    cached_title: &str,
    cached_body: &str,
) {
    state
        .save_session_topic(&message.conversation, session, &message.message_id)
        .await
        .unwrap();
    let topic = state
        .session_topics_for_session(session)
        .await
        .unwrap()
        .into_iter()
        .find(|topic| topic.parent == message.conversation)
        .unwrap();
    assert!(
        state
            .mark_topic_rendered(&topic, session, cached_title, cached_body)
            .await
            .unwrap()
    );
}

async fn list(engine: &Engine, parent: &ConversationRef, event: &str) {
    engine
        .handle_inbound(InboundEnvelope::text(
            event,
            parent.clone(),
            "owner",
            "/sessions",
        ))
        .await
        .unwrap();
}

fn remote_card(channel: &FakeChannel, message: &MessageRef, title: &str, body: &str) {
    channel
        .messages
        .lock()
        .unwrap()
        .insert(message.clone(), OutboundView::text(title, body));
}

#[tokio::test]
async fn sessions_picker_repairs_actual_title_in_its_chat_only() {
    let session = SessionId::new("thr_a");
    let expected = "Parser cleanup";
    let old_title = "Codex · thr_a · Parser cleanup";
    for (kind, chat_id) in [
        (ChannelKind::Slack, "T:C"),
        (ChannelKind::Feishu, "oc_room"),
    ] {
        let state = SqliteState::in_memory().await.unwrap();
        let parent = ConversationRef::new(kind, chat_id);
        let root = MessageRef::new(parent.clone(), "existing-root");
        let other_parent = ConversationRef::new(kind, format!("{chat_id}-other"));
        let other_root = MessageRef::new(other_parent, "outside-root");
        let channel = Arc::new(FakeChannel {
            topic_channel: Some(kind),
            ..Default::default()
        });
        let engine = Engine::new(
            Arc::new(FakeAgent::new()),
            state.clone(),
            vec![channel.clone()],
        );
        store_root(&state, &session, &root, expected, "Cached body").await;
        store_root(&state, &session, &other_root, expected, "Outside body").await;
        remote_card(&channel, &root, old_title, "Remote body");
        remote_card(&channel, &other_root, "Outside title", "Outside body");

        let entered = CancellationToken::new();
        let release = CancellationToken::new();
        *channel.next_topic_root_read_gate.lock().unwrap() =
            Some((entered.clone(), release.clone()));
        tokio::time::timeout(
            Duration::from_secs(2),
            list(&engine, &parent, "check-drift"),
        )
        .await
        .expect("the picker must respond before the root lookup completes");
        tokio::time::timeout(Duration::from_secs(2), entered.cancelled())
            .await
            .expect("the picker must start the root lookup");
        assert_eq!(channel.messages.lock().unwrap()[&root].title, old_title);
        assert!(channel.sent().iter().any(|(_, view)| {
            view.actions
                .iter()
                .any(|action| action.label == "Open topic")
        }));
        release.cancel();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if channel
                    .updated()
                    .iter()
                    .any(|(message, _)| message == &root)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("listing should repair the existing card despite the aligned cached title");
        assert_eq!(
            channel.updated(),
            vec![(root.clone(), OutboundView::text(expected, "Remote body"))]
        );
        assert_eq!(
            channel.messages.lock().unwrap()[&other_root].title,
            "Outside title"
        );
        assert_eq!(
            *channel.topic_root_reads.lock().unwrap(),
            vec![root.clone()]
        );
        assert_eq!(channel.messages.lock().unwrap().len(), 3);
    }
}

#[tokio::test]
async fn sessions_picker_recaches_matching_remote_title_without_an_edit() {
    let state = SqliteState::in_memory().await.unwrap();
    let parent = ConversationRef::new(ChannelKind::Feishu, "oc_room");
    let root = MessageRef::new(parent.clone(), "existing-root");
    let session = SessionId::new("thr_a");
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Feishu),
        ..Default::default()
    });
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        state.clone(),
        vec![channel.clone()],
    );
    let title = "Parser cleanup";
    let body = "Session exited";
    store_root(
        &state,
        &session,
        &root,
        "Stale cached title",
        "Session resumed",
    )
    .await;
    remote_card(&channel, &root, title, body);

    list(&engine, &parent, "check-matching-remote").await;
    let (view, _) = await_root_title(&state, &session, &channel, &root, title).await;
    assert_eq!(view.body, body);
    assert_eq!(*channel.topic_root_reads.lock().unwrap(), vec![root]);
    assert!(channel.updated().is_empty());
}

#[tokio::test]
async fn sessions_picker_waits_for_a_verified_root_and_skips_unnamed_sessions() {
    let parent = ConversationRef::new(ChannelKind::Slack, "T:C");
    let named_root = MessageRef::new(parent.clone(), "named-root");
    let unnamed_root = MessageRef::new(parent.clone(), "unnamed-root");
    let named = SessionId::new("thr_a");
    let unnamed = SessionId::new("thr_b");
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let agent = Arc::new(FakeAgent::new());
    {
        let mut sessions = agent.sessions.lock().unwrap();
        let summary = sessions
            .iter_mut()
            .find(|summary| summary.id == unnamed)
            .unwrap();
        summary.name = None;
        summary.preview = Some("Fallback preview".into());
    }
    let state = SqliteState::in_memory().await.unwrap();
    let engine = Engine::new(agent, state.clone(), vec![channel.clone()]);
    let title = "Parser cleanup";
    store_root(&state, &named, &named_root, "Unknown title", "Cached body").await;
    store_root(&state, &unnamed, &unnamed_root, "Unnamed", "Unnamed body").await;
    remote_card(&channel, &unnamed_root, "Unnamed", "Unnamed body");

    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    *channel.next_topic_root_read_gate.lock().unwrap() = Some((entered.clone(), release.clone()));
    list(&engine, &parent, "root-not-returned").await;
    tokio::time::timeout(Duration::from_secs(2), entered.cancelled())
        .await
        .expect("the picker must verify the named root");
    assert!(channel.updated().is_empty());
    assert!(!channel.messages.lock().unwrap().contains_key(&named_root));
    assert_eq!(
        *channel.topic_root_reads.lock().unwrap(),
        vec![named_root.clone()]
    );

    remote_card(&channel, &named_root, "Found title", "Found body");
    list(&engine, &parent, "root-available").await;
    release.cancel();
    let (view, _) = await_root_title(&state, &named, &channel, &named_root, title).await;
    assert_eq!(view.body, "Found body");
    assert_eq!(channel.updated(), vec![(named_root.clone(), view)]);
    assert_eq!(
        *channel.topic_root_reads.lock().unwrap(),
        vec![named_root.clone(), named_root]
    );
}
