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

fn has_command(body: &str, command: &str) -> bool {
    body.lines().any(|line| {
        line.strip_prefix("**/")
            .and_then(|usage| usage.split([' ', '*']).next())
            == Some(command)
    })
}
