use super::*;

#[tokio::test]
async fn topic_watch_starts_when_the_topic_is_created_without_binding() {
    let state = SqliteState::in_memory().await.unwrap();
    let parent = ConversationRef::new(ChannelKind::Slack, "T:C");
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let agent = Arc::new(FakeAgent::new());
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    let session = SessionId::new("thr_a");

    engine
        .handle_inbound(InboundEnvelope::text(
            "list",
            parent.clone(),
            "owner",
            "/sessions",
        ))
        .await
        .unwrap();
    let picker = channel.sent().pop().unwrap().1;
    let action = &picker.actions[0];
    assert_eq!(action.label, "Create topic");
    engine
        .handle_inbound(InboundEnvelope::action(
            "create",
            parent.clone(),
            "owner",
            &action.token,
        ))
        .await
        .unwrap();

    let root = state
        .session_topic(&parent, &session)
        .await
        .unwrap()
        .unwrap();
    assert!(
        state
            .current_session(&parent.with_topic_root(&root))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(*agent.lifecycle_watches.lock().unwrap(), [(session, false)]);
    assert!(!agent.calls().iter().any(|call| call.starts_with("attach:")));
}

#[tokio::test]
async fn topic_watch_restores_one_persisted_state_per_session_including_legacy_topics() {
    let state = SqliteState::in_memory().await.unwrap();
    let feishu = ConversationRef::new(ChannelKind::Feishu, "oc_topic_chat");
    let slack = ConversationRef::new(ChannelKind::Slack, "T:C");
    let exited_session = SessionId::new("thr_a");
    let legacy_session = SessionId::new("thr_b");
    state
        .save_session_topic(&feishu, &exited_session, "feishu-root")
        .await
        .unwrap();
    state
        .save_session_topic(&slack, &exited_session, "slack-root")
        .await
        .unwrap();
    state
        .update_topic_lifecycle(&exited_session, true)
        .await
        .unwrap();
    state
        .attach(&feishu.with_topic_root("legacy-root"), &legacy_session)
        .await
        .unwrap();
    let agent = Arc::new(FakeAgent::new());
    let engine = Engine::new(
        agent.clone(),
        state,
        vec![
            Arc::new(FakeChannel {
                topic_channel: Some(ChannelKind::Feishu),
                ..Default::default()
            }),
            Arc::new(FakeChannel {
                topic_channel: Some(ChannelKind::Slack),
                ..Default::default()
            }),
        ],
    );

    assert_eq!(engine.restore_bindings().await.unwrap(), 1);
    let mut watches = agent.lifecycle_watches.lock().unwrap().clone();
    watches.sort_by(|(left, _), (right, _)| left.as_str().cmp(right.as_str()));
    assert_eq!(watches, [(exited_session, true), (legacy_session, false)]);
    assert!(!agent.calls().iter().any(|call| call == "attach:thr_a"));
}
