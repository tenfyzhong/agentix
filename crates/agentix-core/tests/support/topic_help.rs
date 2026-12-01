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
        (ChannelKind::Telegram, "42"),
    ] {
        let (_dir, service, _) = task_fixture().await;
        let state = SqliteState::in_memory().await.unwrap();
        let parent = ConversationRef::new(kind, chat_id);
        let topic = parent.with_topic_root("31");
        state
            .save_session_topic(&parent, &SessionId::new("thr_a"), "31")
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
            ("unmapped-help", parent.with_topic_root("32")),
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
        (ChannelKind::Telegram, "42"),
    ] {
        let state = SqliteState::in_memory().await.unwrap();
        let parent = ConversationRef::new(kind, chat_id);
        let topic = parent.with_topic_root("31");
        state
            .save_session_topic(&parent, &SessionId::new("thr_a"), "31")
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
            "/attach thr_b",
            "/detach",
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
            for hidden in ["sessions", "attach", "detach", "current", "last"] {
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
        for hidden in ["sessions", "attach", "detach", "current", "last"] {
            assert!(!menu.commands.iter().any(|command| command.name == hidden));
        }
    }
}

#[tokio::test]
async fn telegram_parent_help_menu_and_typed_commands_follow_topic_mode() {
    for topic_mode in [true, false] {
        let state = SqliteState::in_memory().await.unwrap();
        let chat = ConversationRef::new(ChannelKind::Telegram, "42");
        let session = SessionId::new("thr_a");
        let channel = Arc::new(FakeChannel {
            topic_channel: topic_mode.then_some(ChannelKind::Telegram),
            ..FakeChannel::default()
        });
        let engine = Engine::new(
            Arc::new(FakeAgent::new()),
            state.clone(),
            vec![channel.clone()],
        );
        if topic_mode {
            // A chat can already have a binding when its topic mode is enabled.
            state.attach(&chat, &session).await.unwrap();
            assert_eq!(engine.restore_bindings().await.unwrap(), 1);
        } else {
            engine
                .handle_inbound(inbound("42", "/attach thr_a"))
                .await
                .unwrap();
        }
        assert_eq!(
            state.current_session(&chat).await.unwrap(),
            Some(session.clone())
        );
        {
            let menus = channel.synced_menus.lock().unwrap();
            let menu = menus.last().unwrap();
            for command in ["detach", "current", "last"] {
                assert_eq!(
                    menu.commands.iter().any(|entry| entry.name == command),
                    !topic_mode,
                    "native menu {command} with topic mode {topic_mode}"
                );
            }
            assert!(menu.commands.iter().any(|entry| entry.name == "sessions"));
        }
        engine.handle_inbound(inbound("42", "/help")).await.unwrap();
        let help = channel.sent().pop().unwrap().1;
        for command in ["attach", "detach", "current", "last"] {
            assert_eq!(
                has_command(&help.body, command),
                !topic_mode,
                "{command}: {}",
                help.body
            );
        }

        let commands: &[(&str, &str)] = if topic_mode {
            &[
                ("/attach thr_b", "Invalid command"),
                ("/current", "Invalid command"),
                ("/last", "Invalid command"),
                ("/detach", "Invalid command"),
            ]
        } else {
            &[
                ("/current", "Codex · thr_a · Parser cleanup"),
                ("/last", "Codex · thr_a · Parser cleanup"),
                ("/detach", "Agentix"),
            ]
        };
        for (command, title) in commands {
            engine.handle_inbound(inbound("42", command)).await.unwrap();
            let sent = channel.sent();
            let (_, view) = sent.last().unwrap();
            assert_eq!(view.title, *title, "{command}");
            if !topic_mode && *command == "/last" {
                assert!(view.body.contains("previous answer"));
            }
        }
        assert_eq!(
            state.current_session(&chat).await.unwrap(),
            topic_mode.then_some(session)
        );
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

#[tokio::test]
async fn feishu_topic_reports_resume_after_agentix_restarts_while_session_is_exited() {
    assert_topic_reports_resume_after_restart(ChannelKind::Feishu, "oc_chat").await;
}

#[tokio::test]
async fn slack_topic_reports_resume_after_agentix_restarts_while_session_is_exited() {
    assert_topic_reports_resume_after_restart(ChannelKind::Slack, "T:C").await;
}

async fn assert_topic_reports_resume_after_restart(kind: ChannelKind, chat_id: &str) {
    let parent = ConversationRef::new(kind, chat_id);
    let topic = parent.with_topic_root("root");
    let session = SessionId::new("thr_a");
    let state = SqliteState::in_memory().await.unwrap();
    state
        .save_session_topic(&parent, &session, "root")
        .await
        .unwrap();
    state.attach(&topic, &session).await.unwrap();
    let channel = Arc::new(FakeChannel {
        topic_channel: Some(kind),
        legacy_direct_chats: HashSet::from([parent.clone()]),
        ..Default::default()
    });
    let agent = Arc::new(FakeAgent::new());
    let engine = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    assert_eq!(engine.restore_bindings().await.unwrap(), 1);
    let before_exit = channel.sent().len();
    for _ in 0..2 {
        engine
            .handle_agent_event(AgentEvent::SessionExited {
                session_id: session.to_string(),
            })
            .await
            .unwrap();
    }
    let sent = channel.sent();
    assert!(matches!(&sent[before_exit..], [(dest, notice)]
        if dest == &topic && notice.title == "Codex session exited"));
    assert!(state.topic_exited(&parent, "root").await.unwrap());

    for notification in engine.prepare_shutdown_notifications().await.unwrap() {
        engine
            .send_shutdown_notification(notification)
            .await
            .unwrap();
    }
    drop(engine);
    agent
        .unavailable_attachments
        .lock()
        .unwrap()
        .push(session.clone());
    let restarted = Engine::new(agent.clone(), state.clone(), vec![channel.clone()]);
    assert_eq!(restarted.restore_bindings().await.unwrap(), 1);
    let after_restart = channel.sent();
    let presence: Vec<_> = after_restart[sent.len()..]
        .iter()
        .map(|(dest, notice)| (dest, notice.title.as_str(), notice.subtitle.as_deref()))
        .collect();
    assert_eq!(
        presence,
        [
            (&parent, "Agentix serve", Some("Offline")),
            (&parent, "Agentix serve", Some("Online"))
        ]
    );
    assert!(state.topic_exited(&parent, "root").await.unwrap());

    agent.unavailable_attachments.lock().unwrap().clear();
    restarted
        .handle_agent_event(AgentEvent::SessionAvailable {
            session_id: session.to_string(),
        })
        .await
        .unwrap();
    assert_eq!(channel.sent().len(), after_restart.len());
    assert!(state.topic_exited(&parent, "root").await.unwrap());

    for _ in 0..2 {
        restarted
            .handle_agent_event(AgentEvent::SessionResumed {
                session_id: session.to_string(),
            })
            .await
            .unwrap();
    }
    assert!(!state.topic_exited(&parent, "root").await.unwrap());
    let sent = channel.sent();
    let resumed = &sent[after_restart.len()..];
    assert!(
        matches!(resumed, [(dest, notice)] if dest == &topic && notice.title == "Codex session resumed"),
        "expected one resume notice in the existing topic, got {resumed:?}"
    );
}

#[tokio::test]
async fn existing_unbound_feishu_and_slack_topics_receive_session_status() {
    let state = SqliteState::in_memory().await.unwrap();
    let session = SessionId::new("thr_a");
    let feishu = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Feishu),
        ..Default::default()
    });
    let slack = Arc::new(FakeChannel {
        topic_channel: Some(ChannelKind::Slack),
        ..Default::default()
    });
    let topics = [
        (
            ConversationRef::new(ChannelKind::Feishu, "oc_chat"),
            &feishu,
        ),
        (ConversationRef::new(ChannelKind::Slack, "T:C"), &slack),
    ];
    for (parent, _) in &topics {
        state
            .save_session_topic(parent, &session, "root")
            .await
            .unwrap();
    }
    let engine = Engine::new(
        Arc::new(FakeAgent::new()),
        state.clone(),
        vec![feishu.clone(), slack.clone()],
    );
    assert_eq!(engine.restore_bindings().await.unwrap(), 0);

    for session_id in ["thr_a", "thr_b"] {
        for event in [
            AgentEvent::SessionExited {
                session_id: session_id.into(),
            },
            AgentEvent::SessionResumed {
                session_id: session_id.into(),
            },
        ] {
            engine.handle_agent_event(event.clone()).await.unwrap();
            engine.handle_agent_event(event).await.unwrap();
        }
    }

    for (parent, channel) in topics {
        let topic = parent.with_topic_root("root");
        let sent = channel.sent();
        let notices: Vec<_> = sent
            .iter()
            .map(|(dest, view)| (dest, view.title.as_str(), view.status))
            .collect();
        assert_eq!(
            notices,
            [
                (
                    &topic,
                    "Codex session exited",
                    agentix_core::ViewStatus::Warning
                ),
                (
                    &topic,
                    "Codex session resumed",
                    agentix_core::ViewStatus::Success
                )
            ],
        );
        assert_eq!(state.current_session(&topic).await.unwrap(), None);
        assert!(!state.topic_exited(&parent, "root").await.unwrap());
        assert_eq!(
            state
                .session_topic(&parent, &session)
                .await
                .unwrap()
                .as_deref(),
            Some("root")
        );
    }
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
