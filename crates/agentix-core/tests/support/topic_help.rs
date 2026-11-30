use super::*;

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
            "current",
            "history",
            "last",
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
        for command in ["attach", "detach", "dashboard", "help", "rmux", "sessions"] {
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
