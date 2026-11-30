use super::*;

#[tokio::test]
async fn session_topic_recovery_sends_users_to_the_parent_chat_for_session_discovery() {
    let (_dir, service, _) = task_fixture().await;
    let state = SqliteState::in_memory().await.unwrap();
    let session = SessionId::new("thr_a");
    let parent = ConversationRef::new(ChannelKind::Feishu, "oc_chat");
    let topic = parent.with_topic_root("root");
    state
        .save_session_topic(&parent, &session, "root")
        .await
        .unwrap();
    let agent = Arc::new(FakeAgent::new());
    agent.unavailable_attachments.lock().unwrap().push(session);
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Feishu),
        ..Default::default()
    });
    let engine = Engine::new(agent, state, vec![channel.clone()]).with_task_board(service);

    for (event, command) in [("session-history", "/history"), ("session-board", "/board")] {
        engine
            .handle_inbound(InboundEnvelope::text(
                event,
                topic.clone(),
                "owner",
                command,
            ))
            .await
            .unwrap();
        let sent = channel.sent();
        let (destination, view) = sent.last().unwrap();
        assert_eq!(destination, &topic);
        assert!(
            view.body.contains("/sessions in the main chat"),
            "{}",
            view.body
        );
        assert!(!view.body.contains("/attach"), "{}", view.body);
    }
}

#[tokio::test]
async fn session_topic_help_lists_secondary_and_project_commands_before_attachment() {
    for (kind, chat_id) in [
        (ChannelKind::Feishu, "oc_chat"),
        (ChannelKind::Slack, "T:C"),
    ] {
        let (_dir, service, _) = task_fixture().await;
        let state = SqliteState::in_memory().await.unwrap();
        let parent = ConversationRef::new(kind, chat_id);
        let topic = parent.with_topic_root("root");
        state
            .save_session_topic(&parent, &SessionId::new("thr_a"), "root")
            .await
            .unwrap();
        let channel = Arc::new(FakeChannel {
            topic_channel: Some(kind),
            ..Default::default()
        });
        let mut agent = FakeAgent::new();
        agent.read_only = kind == ChannelKind::Slack;
        let agent = Arc::new(agent);
        let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()])
            .with_task_board(service);

        engine
            .handle_inbound(InboundEnvelope::text(
                "topic-help",
                topic.clone(),
                "owner",
                "/help",
            ))
            .await
            .unwrap();

        let sent = channel.sent();
        let (destination, view) = sent.last().unwrap();
        assert_eq!(destination, &topic);
        assert!(view.body.starts_with("**Second-level commands**\n"));
        for command in [
            "cancel",
            "history",
            "board",
            "jobs",
            "task",
            "tasks",
            "issue",
            "issues",
            "milestones",
        ] {
            assert!(
                has_command(&view.body, command),
                "missing {command}: {}",
                view.body
            );
        }
        for command in [
            "attach",
            "detach",
            "dashboard",
            "help",
            "rmux",
            "sessions",
            "current",
            "last",
        ] {
            assert!(
                !has_command(&view.body, command),
                "unexpected {command}: {}",
                view.body
            );
        }
        assert_eq!(has_command(&view.body, "model"), !agent.read_only);
        assert_eq!(
            view.body.contains("This session is connected read-only."),
            agent.read_only
        );
        assert!(state.current_session(&topic).await.unwrap().is_none());

        for (event, conversation) in [
            ("parent-help", parent.clone()),
            ("unmapped-help", parent.with_topic_root("unmapped")),
        ] {
            engine
                .handle_inbound(InboundEnvelope::text(
                    event,
                    conversation.clone(),
                    "owner",
                    "/help",
                ))
                .await
                .unwrap();

            let sent = channel.sent();
            let (destination, view) = sent.last().unwrap();
            assert_eq!(destination, &conversation);
            assert!(view.body.starts_with("**First-level commands**\n"));
            assert!(has_command(&view.body, "sessions"));
            assert!(has_command(&view.body, "dashboard"));
            assert!(!has_command(&view.body, "current"));
        }
    }
}

#[tokio::test]
async fn session_topic_rejects_discovery_and_inspection_without_attaching() {
    for (kind, chat_id) in [
        (ChannelKind::Feishu, "oc_chat"),
        (ChannelKind::Slack, "T:C"),
    ] {
        let state = SqliteState::in_memory().await.unwrap();
        let parent = ConversationRef::new(kind, chat_id);
        let topic = parent.with_topic_root("root");
        state
            .save_session_topic(&parent, &SessionId::new("thr_a"), "root")
            .await
            .unwrap();
        let channel = Arc::new(FakeChannel {
            topic_channel: Some(kind),
            ..FakeChannel::default()
        });
        let agent = Arc::new(FakeAgent::new());
        let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
        for command in [
            "/sessions",
            "/sessions codex",
            "/sessions@agentix invalid-backend",
            "/current",
            "/last@agentix",
        ] {
            engine
                .handle_inbound(InboundEnvelope::text(
                    command,
                    topic.clone(),
                    "owner",
                    command,
                ))
                .await
                .unwrap();
            let sent = channel.sent();
            let (destination, view) = sent.last().unwrap();
            assert_eq!(destination, &topic);
            assert_eq!(view.title, "Invalid command", "{command}");
            assert!(view.actions.is_empty());
            for hidden in ["sessions", "current", "last"] {
                assert!(!has_command(&view.body, hidden), "unexpected {hidden}");
            }
        }
        assert!(
            agent
                .calls()
                .iter()
                .all(|call| call.starts_with("supports_command:"))
        );
        assert!(state.current_session(&topic).await.unwrap().is_none());
        engine
            .handle_inbound(InboundEnvelope::text(
                "parent-picker",
                parent.clone(),
                "owner",
                "/sessions",
            ))
            .await
            .unwrap();
        let sent = channel.sent();
        let (destination, view) = sent.last().unwrap();
        assert_eq!(destination, &parent);
        assert!(
            view.actions
                .iter()
                .any(|action| action.label == "Create topic")
        );

        engine
            .handle_inbound(InboundEnvelope::text(
                "history",
                topic.clone(),
                "owner",
                "/history",
            ))
            .await
            .unwrap();
        assert_eq!(
            state.current_session(&topic).await.unwrap(),
            Some(SessionId::new("thr_a"))
        );
        let menus = channel.synced_menus.lock().unwrap();
        let menu = menus.last().unwrap();
        for hidden in ["sessions", "current", "last"] {
            assert!(!menu.commands.iter().any(|command| command.name == hidden));
        }
    }
}

#[tokio::test]
async fn feishu_and_slack_omit_inspection_commands_even_in_existing_flat_bindings() {
    for kind in [ChannelKind::Feishu, ChannelKind::Slack] {
        let state = SqliteState::in_memory().await.unwrap();
        let chat = ConversationRef::new(kind, "chat-a");
        let session = SessionId::new("thr_a");
        state.attach(&chat, &session).await.unwrap();
        let channel = Arc::new(FakeChannel {
            channel_kind: Some(kind),
            ..FakeChannel::default()
        });
        let agent = Arc::new(FakeAgent::new());
        let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
        assert_eq!(engine.restore_bindings().await.unwrap(), 1);
        {
            let menus = channel.synced_menus.lock().unwrap();
            let menu = menus.last().unwrap();
            for hidden in ["current", "last"] {
                assert!(!menu.commands.iter().any(|command| command.name == hidden));
            }
            assert!(
                menu.commands
                    .iter()
                    .any(|command| command.name == "sessions")
            );
            assert!(
                menu.commands
                    .iter()
                    .any(|command| command.name == "history")
            );
        }
        let before = agent.calls().len();
        for command in ["/help", "/current ignored", "/last"] {
            engine
                .handle_inbound(InboundEnvelope::text(
                    command,
                    chat.clone(),
                    "owner",
                    command,
                ))
                .await
                .unwrap();
            let sent = channel.sent();
            let (_, view) = sent.last().unwrap();
            let title = if command == "/help" {
                "Agentix commands"
            } else {
                "Invalid command"
            };
            assert_eq!(view.title, title);
            for hidden in ["current", "last"] {
                assert!(!has_command(&view.body, hidden));
            }
            assert!(has_command(&view.body, "sessions"));
            assert!(has_command(&view.body, "history"));
        }
        assert!(
            agent.calls()[before..]
                .iter()
                .all(|call| call.starts_with("supports_command:"))
        );
        assert_eq!(state.current_session(&chat).await.unwrap(), Some(session));
    }
}

#[tokio::test]
async fn feishu_topic_exit_and_resume_only_post_status() {
    assert_topic_exit_and_resume_only_post_status(ChannelKind::Feishu, "oc_chat").await;
}

#[tokio::test]
async fn slack_topic_exit_and_resume_only_post_status() {
    assert_topic_exit_and_resume_only_post_status(ChannelKind::Slack, "T:C").await;
}

async fn assert_topic_exit_and_resume_only_post_status(kind: ChannelKind, chat_id: &str) {
    let state = SqliteState::in_memory().await.unwrap();
    let parent = ConversationRef::new(kind, chat_id);
    let topic = parent.with_topic_root("root");
    let session = SessionId::new("thr_a");
    state
        .save_session_topic(&parent, &session, "root")
        .await
        .unwrap();
    state.attach(&topic, &session).await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(kind),
        skip_native_menu_sync: true,
        ..Default::default()
    });
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        state.clone(),
        vec![channel.clone()],
    );
    assert_eq!(engine.restore_bindings().await.unwrap(), 1);
    let before = channel.sent().len();

    engine
        .handle_agent_event(AgentEvent::SessionExited {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    assert!(state.topic_exited(&parent, "root").await.unwrap());
    engine
        .handle_agent_event(AgentEvent::SessionResumed {
            session_id: "thr_a".into(),
        })
        .await
        .unwrap();
    assert!(!state.topic_exited(&parent, "root").await.unwrap());
    assert_eq!(state.current_session(&topic).await.unwrap(), Some(session));

    let sent = channel.sent();
    let topic_titles: Vec<_> = sent[before..]
        .iter()
        .filter(|(destination, _)| destination == &topic)
        .map(|(_, view)| view.title.as_str())
        .collect();
    assert_eq!(
        topic_titles,
        ["Codex session exited", "Codex session resumed"]
    );
    assert_eq!(channel.session_commands(), vec![]);

    engine
        .handle_inbound(InboundEnvelope::text(
            "help",
            topic.clone(),
            "owner",
            "/help",
        ))
        .await
        .unwrap();
    let sent = channel.sent();
    let (destination, help) = sent.last().unwrap();
    assert_eq!(destination, &topic);
    assert!(help.body.starts_with("**Second-level commands**"));
}

fn has_command(body: &str, command: &str) -> bool {
    body.lines().any(|line| {
        line.strip_prefix("**/")
            .and_then(|usage| usage.split([' ', '*']).next())
            == Some(command)
    })
}
