use super::*;

async fn show_panes(engine: &Engine, channel: &FakeChannel, chat: &ConversationRef) {
    engine
        .handle_inbound(InboundEnvelope::text(
            "browse",
            chat.clone(),
            "owner",
            "/rmux",
        ))
        .await
        .unwrap();
    for event in ["choose-mux-session", "choose-mux-window"] {
        let view = channel.sent().pop().unwrap().1;
        let token = &view
            .actions
            .iter()
            .find(|action| action.label == "Select")
            .unwrap()
            .token;
        engine
            .handle_inbound(InboundEnvelope::action(event, chat.clone(), "owner", token))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn workspace_pane_opens_existing_topics_and_creates_missing_topics_in_place() {
    for (kind, chat_id) in [
        (ChannelKind::Slack, "T:C"),
        (ChannelKind::Feishu, "oc_room"),
    ] {
        for existing in [true, false] {
            let chat = ConversationRef::new(kind, chat_id);
            let session = SessionId::new("thr_a");
            let state = SqliteState::in_memory().await.unwrap();
            if existing {
                state
                    .save_session_topic(&chat, &session, "saved-root")
                    .await
                    .unwrap();
            }
            let channel = Arc::new(FakeChannel {
                topic_channel: Some(kind),
                ..Default::default()
            });
            let engine = Engine::new(
                Arc::new(FakeAgent::new()),
                state.clone(),
                vec![channel.clone()],
            );
            show_panes(&engine, &channel, &chat).await;
            let (message, mut picker) = channel
                .messages
                .lock()
                .unwrap()
                .iter()
                .find(|(_, view)| view.title == "rmux · agentix · codex:agentix")
                .map(|(message, view)| (message.clone(), view.clone()))
                .unwrap();

            if !existing {
                assert!(
                    state
                        .session_topic(&chat, &session)
                        .await
                        .unwrap()
                        .is_none()
                );
                let create = picker
                    .actions
                    .iter()
                    .find(|action| action.label == "Create topic")
                    .unwrap();
                let message_count = channel.messages.lock().unwrap().len();
                engine
                    .handle_inbound(InboundEnvelope::action_from_message(
                        "create-topic",
                        chat.clone(),
                        "owner",
                        &create.token,
                        message.clone(),
                    ))
                    .await
                    .unwrap();
                let messages = channel.messages.lock().unwrap();
                assert_eq!(
                    messages.len(),
                    message_count + 1,
                    "creating a topic only sends its root"
                );
                assert!(messages.keys().all(|m| m.conversation == chat));
                picker = messages[&message].clone();
                assert!(
                    !picker
                        .actions
                        .iter()
                        .any(|action| action.label == "Create topic")
                );
            }

            let root = state.session_topic(&chat, &session).await.unwrap().unwrap();
            let open = picker
                .actions
                .iter()
                .find(|action| action.label == "Open topic")
                .unwrap();
            assert_eq!(
                open.url.as_deref(),
                Some(format!("https://example.test/topic/{root}").as_str())
            );
            assert!(picker.sections[0].action_tokens.contains(&open.token));
            assert!(
                picker
                    .actions
                    .iter()
                    .any(|action| action.label == "Run agent")
            );
            assert!(
                state
                    .current_session(&chat.with_topic_root(&root))
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }
}
