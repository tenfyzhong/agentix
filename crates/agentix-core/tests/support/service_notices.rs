use super::*;

#[tokio::test]
async fn serve_sends_one_status_per_direct_chat_and_restores_all_topic_bindings() {
    let state = SqliteState::in_memory().await.unwrap();
    let kind = ChannelKind::Feishu;
    let dm = ConversationRef::new(kind, "oc_direct");
    let legacy_dm = ConversationRef::new(kind, "oc_legacy_direct");
    let group = ConversationRef::new(kind, "oc_group");
    let unbound_dm = ConversationRef::new(kind, "oc_unbound_direct");
    let revoked_dm = ConversationRef::new(kind, "oc_removed_owner");
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(kind),
        legacy_direct_chats: HashSet::from([legacy_dm.clone()]),
        removed_lifecycle_owners: HashSet::from(["removed-owner".into()]),
        ..Default::default()
    });
    let agent = Arc::new(FakeAgent::new());
    let before_restart = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    for (chat, owner) in [
        (&dm, "owner"),
        (&unbound_dm, "owner"),
        (&revoked_dm, "removed-owner"),
    ] {
        before_restart
            .handle_inbound(
                InboundEnvelope::text(&chat.conversation_id, chat.clone(), owner, "/help")
                    .with_direct_chat(true),
            )
            .await
            .unwrap();
    }
    let mut bindings = Vec::new();
    for (parent, root, session) in [
        (&dm, "dm-root-a", "thr_a"),
        (&dm, "dm-root-b", "thr_b"),
        (&group, "group-root", "thr_group"),
        (&legacy_dm, "legacy-root", "thr_legacy"),
    ] {
        let topic = parent.with_topic_root(root);
        let session = SessionId::new(session);
        state.attach(&topic, &session).await.unwrap();
        state
            .save_conversation_owner(&topic, "owner")
            .await
            .unwrap();
        bindings.push((topic, session));
    }
    let engine = Engine::new(agent, state.clone(), vec![channel.clone()]);
    assert_eq!(engine.restore_bindings().await.unwrap(), bindings.len());
    assert_status_destinations(
        &channel,
        "Online",
        &[dm.clone(), legacy_dm.clone(), unbound_dm.clone()],
    );

    for notification in engine.prepare_shutdown_notifications().await.unwrap() {
        engine
            .send_shutdown_notification(notification)
            .await
            .unwrap();
    }
    assert_status_destinations(&channel, "Offline", &[dm, legacy_dm, unbound_dm]);
    for (topic, session) in bindings {
        assert_eq!(state.current_session(&topic).await.unwrap(), Some(session));
    }
}

fn assert_status_destinations(channel: &FakeChannel, status: &str, expected: &[ConversationRef]) {
    let notices: Vec<_> = channel
        .sent()
        .into_iter()
        .filter(|(_, view)| {
            view.title == "Agentix serve"
                && view
                    .subtitle
                    .as_deref()
                    .is_some_and(|subtitle| subtitle.starts_with(status))
        })
        .collect();
    assert_eq!(notices.len(), expected.len(), "{status}: {notices:?}");
    let expected_body = format!("Agentix serve is {}.", status.to_ascii_lowercase());
    for destination in expected {
        let (_, notice) = notices
            .iter()
            .find(|(chat, _)| chat == destination)
            .unwrap_or_else(|| panic!("{status}: {notices:?}"));
        assert_eq!(notice.subtitle.as_deref(), Some(status));
        assert_eq!(notice.body, expected_body);
    }
}
